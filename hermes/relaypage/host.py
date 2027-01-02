"""Trusted Slack context and host-only AgentCore calls for Artifact Publisher."""
from contextvars import copy_context
from dataclasses import dataclass
import hashlib
from http.client import HTTPSConnection
import json
import os
import re
import secrets
import stat
from tempfile import TemporaryFile
import time
from urllib.parse import urlsplit

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from . import identity

READS = {"get_artifact", "list_my_artifacts", "list_artifacts"}
WRITES = {"publish_html", "begin_video", "publish_video", "revoke_artifact", "update_expiration"}


def require(condition):
    if not condition:
        raise ValueError("Artifact Publisher request refused")


def protected(path):
    require(os.path.isabs(path))
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)) as source:
        info = os.fstat(source.fileno())
        require(stat.S_ISREG(info.st_mode) and not (info.st_mode & 0o077))
        return source.read().strip()


def response(raw):
    result = (json.loads(raw) if isinstance(raw, str) else raw)["result"]
    require(not result.get("isError"))
    data = result.get("structuredContent")
    if data is None:
        parts = result["content"]
        require(len(parts) == 1 and parts[0]["type"] == "text")
        data = json.loads(parts[0]["text"])
        if isinstance(data, str):
            data = json.loads(data)
    require(isinstance(data, dict) and "error" not in data)
    return data


@dataclass(repr=False)
class Host:
    config: dict
    origin: dict
    session: object
    binding: dict

    @classmethod
    def current(cls, config_file):
        from gateway.session_context import _VAR_MAP

        config = json.loads(protected(config_file))
        session = copy_context()

        def value(name):
            return session.get(_VAR_MAP["HERMES_SESSION_" + name])

        require(value("PLATFORM") == "slack" and session.get(_VAR_MAP["HERMES_CRON_SESSION"]) != "1")
        workspace, user = value("SCOPE_ID"), value("USER_ID")
        require(workspace == config["workspace"] and re.fullmatch("[UW][A-Z0-9]+", user))
        if "HERMES_SESSION_ACTOR_ID" in _VAR_MAP:
            require(value("ACTOR_ID") == user)
        message = value("MESSAGE_ID")
        actor, binding = identity.connection(config, workspace, user)
        origin = dict(workspace=workspace, user=user, channel=value("CHAT_ID"),
                      thread=value("THREAD_ID") or message, message=message,
                      actor_sub=actor, agent=config["agent"], client_id=config["client_id"])
        require(all(isinstance(v, str) and v.strip() for v in origin.values()))
        require(binding[0] == f"slack:{workspace}:{user}")
        return cls(config, origin, session, {"binding": binding})

    def member(self, client):
        user = self.origin["user"]
        info = client.users_info(user=user)["user"]
        require(info["team_id"] == self.origin["workspace"] and info["id"] == user)
        require(not any(info.get(k) for k in ("deleted", "is_bot", "is_app_user", "is_stranger",
                                              "is_restricted", "is_ultra_restricted")))

    def call(self, tool, args, *, confirmed=False):
        from tools.registry import registry

        require(tool in (WRITES if confirmed else READS))
        user = self.origin["user"]
        if args.get("visibility", "private") != "private":
            require(args["visibility"] == "public" and self.config.get("public_enabled") is True)
        data = dict(self.origin, tool=tool, confirmed=confirmed, args=args,
                    issued_at=int(time.time()), request_id=secrets.token_hex(16))
        payload = json.dumps(data, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
        seed = bytes.fromhex(protected(self.config["seed_file"]))
        signature = Ed25519PrivateKey.from_private_bytes(seed).sign(payload.encode()).hex()
        envelope = dict(actor_sub=self.origin["actor_sub"], payload=payload, signature=signature)
        request = dict(action="call", tool="Relaypage___" + tool, arguments=envelope)
        result = registry.dispatch("agentcore_gateway", request, gateway_host=self.binding)
        require(self.binding["binding"][0] == f"slack:{self.origin['workspace']}:{user}")
        return response(result)

    def video(self, name, snapshot=None):
        require(re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]{0,118}[.]mp4", name))
        folder = self.config["exports"]
        require(os.path.isabs(folder))
        flags = os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY
        root = os.open(folder, flags)
        try:
            directory = os.open(self.origin["user"], flags, dir_fd=root)
            try:
                fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
            finally:
                os.close(directory)
        finally:
            os.close(root)
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(fd)
            require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1)
            require(0 < info.st_size <= 100 * 1024**2)
            checksum = hashlib.sha256()
            while block := stream.read(1024**2):
                require(stream.tell() <= info.st_size)
                checksum.update(block)
                if snapshot is not None:
                    snapshot.write(block)
            require(stream.tell() == info.st_size)
            return dict(size=info.st_size, sha256=checksum.hexdigest())

    def publish_video(self, name, args):
        with TemporaryFile() as snapshot:
            require(self.video(name, snapshot).items() <= args.items())
            ticket = self.call("begin_video", args, confirmed=True)
            snapshot.seek(0)
            put(self.config["upload_host"], ticket, snapshot, args["size"])
        return self.call("publish_video", {"upload_id": ticket["upload_id"]}, confirmed=True)


def put(expected, ticket, stream, size):
    url = urlsplit(ticket["upload_url"])
    require(url.scheme == "https" and url.netloc == expected and url.hostname == expected)
    require(url.path.startswith("/") and url.query and not url.fragment)
    headers = {k.lower(): v for k, v in ticket["headers"].items()}
    require(len(headers) == len(ticket["headers"]))
    require(headers.pop("host", expected) == expected)
    require(headers.pop("content-length", str(size)) == str(size))
    require(all(k in {"content-type", "if-none-match"} or k.startswith("x-amz-") for k in headers))
    headers["content-length"] = str(size)
    conn = HTTPSConnection(expected, timeout=45)
    try:
        conn.request("PUT", url.path + "?" + url.query, body=stream, headers=headers)
        require(conn.getresponse().status == 200)
    finally:
        conn.close()
