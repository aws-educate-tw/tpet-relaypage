"""Hermes tools and private Slack confirmations. The model never receives links or proofs."""
import asyncio
from copy import deepcopy
from hashlib import sha256
import json
import os
import re
import secrets
from threading import Lock, Timer
from time import monotonic

from .host import Host, event, on_failure, require
from .identity import wire

PRODUCT = "Artifact Publisher"
TOOL = "publish_artifact"
CONFIRM, CANCEL = "relaypage_confirm", "relaypage_cancel"
FIELDS = {
    "get_artifact": {"id"}, "list_my_artifacts": set(), "list_artifacts": set(),
    "publish_html": {"title", "html"}, "publish_video": {"title", "path"},
    "revoke_artifact": {"id", "revision"}, "update_expiration": {"id", "revision", "expires_at"},
}
_pending = {}
_lock = Lock()


def slack():
    from slack_sdk import WebClient
    return WebClient(token=os.environ["SLACK_BOT_TOKEN"], timeout=8, retry_handlers=[])


def private(api, host, text, buttons=None):
    origin = host.origin
    require(0 < len(text) <= 35000)
    blocks = [{"type": "header", "text": {"type": "plain_text", "text": PRODUCT}}]
    blocks.extend({"type": "section", "text": {"type": "plain_text", "emoji": False,
                   "text": text[i:i+2500]}} for i in range(0, len(text), 2500))
    if buttons:
        blocks.append({"type": "actions", "elements": buttons})
    sent = api.chat_postEphemeral(channel=origin["channel"], user=origin["user"],
                                  thread_ts=origin["thread"], text=PRODUCT, blocks=blocks)
    require(sent.get("ok"))


def summarize(result):
    fields = ("title", "id", "status", "kind", "visibility", "created", "revision", "legacy", "caller",
              "expires_at", "on_expire", "owner", "agent", "user", "channel", "thread", "message")
    row = {**result, **(result.get("source") or {})}
    lines = [f"{key}: {row[key]}" for key in fields if key in row]
    require(lines)
    return "\n".join(lines)


def deliver(api, host, result):
    if "items" in result:
        text = "\n\n".join(summarize(r) for r in result["items"]) or "No results."
        if result.get("cursor"):
            text += "\nNext cursor: " + result["cursor"]
    else:
        text = summarize(result)
        source = result.get("source") or {}
        if source.get("workspace") == host.origin["workspace"] and source.get("user"):
            try:
                user = api.users_info(user=source["user"])["user"]
                if user["id"] == source["user"] and user["team_id"] == source["workspace"]:
                    name = user["profile"].get("display_name") or user["name"]
                    if name.isprintable() and len(name) <= 120:
                        text += "\nRequester (current Slack name): " + name
            except Exception:
                pass  # The immutable Slack user ID is already in the receipt.
    buttons = None
    if result.get("url") and result.get("status") == "active":
        root = host.config["viewer_origin"]
        require(re.fullmatch(r"https://[a-z0-9.-]+", root) and re.fullmatch("[a-z0-9]{43}", result["id"]))
        require(result["url"] == root + "/v/" + result["id"])
        buttons = [{"type": "button", "action_id": "relaypage_open", "url": result["url"],
                    "text": {"type": "plain_text", "text": "Open artifact"}}]
        text += "\n" + result["url"]
    private(api, host, text, buttons)


def drop(key):
    with _lock:
        _pending.pop(key, None)


def preview(api, host, action, args, config_file):
    name = None
    if action.startswith("publish_"):
        args.setdefault("visibility", "private")
        row = args
        require(row["title"].strip() and row["title"].isprintable() and len(row["title"]) <= 120)
        if action == "publish_video":
            name = args.pop("path")
            args.update(host.video(name))
        display = dict(args, file=name)
        if name is None:
            data = args["html"].encode()
            require(0 < len(data) <= 512 * 1024)
            display.update(size=len(data), sha256=sha256(data).hexdigest())
            if len(json.dumps(args["html"], ensure_ascii=False)) > 30000:
                display["html"] = args["html"][:4000]
                display["warning"] = "Partial preview. Check the full source before confirming."
        text = json.dumps(display, ensure_ascii=False, indent=2)
    else:
        row = host.call("get_artifact", {"id": args["id"]})
        require(row["id"] == args["id"] and row["revision"] == args["revision"])
        text = summarize(row) + "\nRequested change\n" + json.dumps(args)
    require(row["visibility"] in ("public", "private"))
    public = row["visibility"] == "public"
    revoke = action == "revoke_artifact"
    if public and not revoke:
        require(host.config.get("public_enabled") is True)
    access = ("Public. Anyone with the link can read this without signing in." if public
              else "Private. Only authorized signed-in viewers can read this.")
    expiry = args.get("expires_at", row.get("expires_at")) or "No expiration"
    if revoke:
        access += " Revoking stops access and deletes the content."
    text = f"{access}\nTitle: {row['title']}\nExpiry: {expiry}\nCancel discards this request.\n\n{text}"
    caption = "Revoke and delete" if revoke else ("Confirm public access" if public else "Confirm")
    key = secrets.token_hex(16)
    timer = Timer(600, drop, args=(key,))
    timer.daemon = True
    with _lock:
        require(len(_pending) < 64 and not any(p[0].origin == host.origin for p in _pending.values()))
        _pending[key] = (host, action, args, name, config_file, monotonic() + 600, timer)
    try:
        timer.start()
        buttons = [{"type": "button", "action_id": code, "value": key,
                    "text": {"type": "plain_text", "text": title}}
                   for code, title in [(CONFIRM, caption), (CANCEL, "Cancel")]]
        buttons[0]["style"] = "danger" if public or revoke else "primary"
        private(api, host, action + " · Confirm once within 10 minutes\n" + text, buttons)
        event("preview_sent")
    except Exception:
        drop(key)
        timer.cancel()
        raise


def run(config_file, inputs):
    try:
        host = Host.current(config_file)
    except Exception:
        return '{"error":"Open Slack app Home, then select Sign in under Gateway Connections. Do not retry automatically."}'
    try:
        args = deepcopy(inputs)
        action = args.pop("action")
        required = FIELDS[action]
        optional = set()
        if action.startswith("publish_"):
            optional = {"visibility", "expires_at", "on_expire"}
        elif action.startswith("list_"):
            optional = {"cursor"}
        elif action == "update_expiration":
            optional = {"on_expire"}
        require(required <= args.keys() <= required | optional)
        require(all((isinstance(v, str) and k != "revision") or (k == "revision" and type(v) is int)
                    or (k == "expires_at" and v is None) for k, v in args.items()))
        require("on_expire" not in args or (args.get("expires_at") and args["on_expire"] in ("archive", "delete")))
        if args.get("expires_at") is not None:
            require(re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z", args["expires_at"]))
        if action == "get_artifact":
            root = host.config["viewer_origin"]
            require(re.fullmatch(r"https://[a-z0-9.-]+", root))
            args["id"] = args["id"].removeprefix(root + "/v/")
            require(re.fullmatch("(?:9999999999m|[0-9]{10}[ad])[a-f0-9]{32}", args["id"]))
        elif "id" in args:
            require(re.fullmatch("9999999999m[a-f0-9]{32}", args["id"]))
        api = slack()
        host.member(api)
        if action.startswith(("list_", "get_")):
            deliver(api, host, host.call(action, args))
            return '{"message":"Results sent privately. Do not repeat details."}'
        preview(api, host, action, args, config_file)
        return '{"message":"Private preview sent. Awaiting confirmation. Do not repeat details or retry."}'
    except Exception:
        return '{"error":"Request unavailable. Check personal sign-in, permissions and input. Do not retry."}'


def commit(host, operation, args, name, config_file, deadline, timer):
    timer.cancel()
    api = slack()
    try:
        with on_failure("session_failed"):
            current = Host.current(config_file)
            require(current.origin == host.origin and current.config == host.config and current.binding == host.binding)
            host.member(api)
        with on_failure("deadline_failed"):
            require(monotonic() < deadline)
        result = (host.publish_video(name, args) if name
                  else host.call(operation, args, confirmed=True))
    except Exception:
        event("outcome_unknown")
        private(api, host, "Outcome unconfirmed. Check your artifacts first. If signed out, sign in from Slack app Home.")
        return
    event("write_returned")
    if operation == "revoke_artifact":
        result.pop("url", None)
    try:
        deliver(api, host, result)
    except Exception:
        event("receipt_failed")
        return
    event("complete")


async def respond(ack, body, action):
    await ack()
    event("click_received")
    key, code = action.get("value"), action.get("action_id")
    with _lock:
        row = _pending.get(key)
        if not row or body.get("type") != "block_actions" or code not in (CONFIRM, CANCEL):
            event("pending_missing")
            return
        host = row[0]
        if any(body.get(k, {}).get("id") != host.origin[v] for k, v in
               [("team", "workspace"), ("channel", "channel"), ("user", "user")]):
            event("requester_failed")
            return
        del _pending[key]
    try:
        if code == CONFIRM:
            await asyncio.to_thread(host.session.run, commit, *row)
        else:
            row[-1].cancel()
            event("cancelled")
            await asyncio.to_thread(private, slack(), host, "Request discarded. Nothing changed.")
    except Exception:
        event("callback_failed")


async def opened(ack, **kwargs):
    await ack()


def register(ctx):
    ctx.register_platform_handler("slack", wire)
    config = ctx.get_config("config_file")
    properties = {key: {"type": "string"} for key in ("title", "html", "id", "cursor")}
    properties.update(
        action={"type": "string", "enum": sorted(FIELDS)},
        revision={"type": "integer", "minimum": 1},
        path={"type": "string", "description": "One approved MP4 basename in your export directory."},
        visibility={"type": "string", "enum": ["private", "public"]},
        expires_at={"type": ["string", "null"], "description": "UTC whole seconds or null to clear."},
        on_expire={"type": "string", "enum": ["archive", "delete"]})
    ctx.register_tool(name=TOOL, toolset="agentcore", handler=lambda args, **kw: run(config, args),
                      schema={"name": TOOL, "description": (
                          "Artifact Publisher for the current Slack member. Use for requests in English or "
                          "Chinese to share a page or video by link, even without a product name. "
                          "Use publish_html with title and html or publish_video with title and path. "
                          "Default private. Require an explicit public request. Use list_my_artifacts for "
                          "personal links or list_artifacts for an administrator's global list. Find the "
                          "requester via get_artifact with an ID or exact viewer URL in id. Legacy lookup "
                          "is admin-only. Use update_expiration or revoke_artifact with id and current "
                          "revision. Set expires_at to null to clear a deadline. All writes need the "
                          "requester's private confirmation. Never repeat results in the thread or retry "
                          "an uncertain write."),
                          "parameters": {"type": "object", "additionalProperties": False,
                                         "properties": properties, "required": ["action"]}})
    for action in (CONFIRM, CANCEL):
        ctx.register_slack_action_handler(action, respond)
    ctx.register_slack_action_handler("relaypage_open", opened)
