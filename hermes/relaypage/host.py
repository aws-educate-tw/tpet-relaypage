"""Trusted Slack context and host-only AgentCore calls for Artifact Publisher."""
from contextlib import contextmanager
from contextvars import copy_context
from dataclasses import dataclass
import hashlib
from http.client import HTTPSConnection
import json
import logging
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
LOG = logging.getLogger("artifact_publisher")


def event(code):
    # Only fixed stage names and bounded HTTP outcomes. Never include exception context.
    try:
        LOG.warning("artifact_publisher %s", code)
    except Exception:
        pass  # Observability must not change a decision or repeat an operation.


@contextmanager
def on_failure(code):
    try:
        yield
    except Exception:
        event(code)
        raise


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
    with on_failure("response_invalid"):
        envelope = json.loads(raw) if isinstance(raw, str) else raw
        require(isinstance(envelope, dict))
    with on_failure("gateway_rejected"):
        require("error" not in envelope and isinstance(envelope.get("result"), dict))
        result = envelope["result"]
    with on_failure("tool_error"):
        require(not result.get("isError"))
    with on_failure("response_invalid"):
        data = result.get("structuredContent")
        if data is None:
            parts = result["content"]
            require(len(parts) == 1 and parts[0]["type"] == "text")
            data = json.loads(parts[0]["text"])
            if isinstance(data, str):
                data = json.loads(data)
        require(isinstance(data, dict))
    with on_failure("tool_error"):
        require("error" not in data)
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
        with on_failure("sign_failed"):
            seed = bytes.fromhex(protected(self.config["seed_file"]))
            signature = Ed25519PrivateKey.from_private_bytes(seed).sign(payload.encode()).hex()
        envelope = dict(actor_sub=self.origin["actor_sub"], payload=payload, signature=signature)
        request = dict(action="call", tool="Relaypage___" + tool, arguments=envelope)
        with on_failure("gateway_send_failed"):
            result = registry.dispatch("agentcore_gateway", request, gateway_host=self.binding)
        with on_failure("binding_failed"):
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
            with on_failure("snapshot_failed"):
                require(self.video(name, snapshot).items() <= args.items())
            ticket = self.call("begin_video", args, confirmed=True)
            event("begin_received")
            snapshot.seek(0)
            put(self.config["upload_host"], ticket, snapshot, args["size"])
        return self.call("publish_video", {"upload_id": ticket["upload_id"]}, confirmed=True)


def rejection(reply):
    status = reply.status
    if type(status) is not int or not 100 <= status <= 599:
        return "unknown other"
    try:
        body = reply.read(4096)
        for code in ("AccessDenied", "SignatureDoesNotMatch", "ExpiredToken", "BadDigest",
                     "InvalidRequest", "InvalidArgument", "PreconditionFailed", "RequestTimeTooSkewed"):
            if f"<Code>{code}</Code>".encode() in body:
                return f"{status} {code}"
    except Exception:
        pass
    return f"{status} other"


def put(expected, ticket, stream, size):
    with on_failure("ticket_invalid"):
        fields_ok = all(isinstance(ticket.get(k), str) and ticket[k] for k in ("upload_id", "upload_url"))
        if not ticket:
            event("ticket_empty")
        elif not fields_ok and "result" in ticket:
            event("ticket_wrapped")
        elif not fields_ok:
            event("ticket_missing_fields")
        elif isinstance(ticket.get("headers"), str):
            event("ticket_headers_text")
        require(fields_ok and isinstance(ticket.get("headers"), dict))
    with on_failure("ticket_host_failed"):
        url = urlsplit(ticket["upload_url"])
        require(url.scheme == "https" and url.netloc == expected and url.hostname == expected)
        require(url.path.startswith("/") and url.query and not url.fragment)
    with on_failure("ticket_headers_failed"):
        headers = {k.lower(): v for k, v in ticket["headers"].items()}
        require(len(headers) == len(ticket["headers"]) and all(isinstance(v, str) for v in headers.values()))
        require(headers.pop("host", expected) == expected)
        require(headers.pop("content-length", str(size)) == str(size))
        require(all(k in {"content-type", "if-none-match"} or k.startswith("x-amz-") for k in headers))
        headers["content-length"] = str(size)
    conn = HTTPSConnection(expected, timeout=45)
    try:
        with on_failure("put_send_failed"):
            conn.request("PUT", url.path + "?" + url.query, body=stream, headers=headers)
        with on_failure("put_response_failed"):
            reply = conn.getresponse()
        if reply.status != 200:
            event("put_rejected " + rejection(reply))
            raise ValueError("Upload rejected")
        event("put_ok")
    finally:
        conn.close()
