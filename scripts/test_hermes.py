# /// script
# requires-python = ">=3.11"
# dependencies = ["cryptography==51.0.1", "PyJWT==2.15.1"]
# ///
"""Requester-only previews, confirmations and receipts with offline fakes."""
import asyncio
from hashlib import sha256
import json
import logging
import unittest
from unittest.mock import AsyncMock, Mock, patch

from test_hermes_host import Fixture
import relaypage as plugin


class Slack(Fixture):
    def setUp(self):
        super().setUp()
        self.slack = Mock()
        self.slack.users_info.return_value = {"user": {"id": "UALICE", "team_id": "TTEAM"}}
        self.enterContext(patch.object(plugin, "slack", return_value=self.slack))
        self.enterContext(patch.object(plugin, "_pending", {}))
        self.addCleanup(lambda: [row[-1].cancel() for row in plugin._pending.values()])
        self.body = {"type": "block_actions", "channel": {"id": "CROOM"},
                     "user": {"id": "UALICE"}, "team": {"id": "TTEAM"}}
        self.publish = dict(action="publish_html", title="Demo", html="<p>Private</p>")
        self.id = "9999999999m" + "a" * 32
        self.url = "https://viewer.example.org/v/" + self.id
        self.record = dict(id=self.id, revision=1, title="Demo", status="active", visibility="private", url=self.url)
        self.writes = []

    def dispatch(self, name, request, *, gateway_host):
        result = super().dispatch(name, request, gateway_host=gateway_host)
        data = json.loads(request["arguments"]["payload"])
        if data["tool"] == "list_my_artifacts":
            return result
        if data["confirmed"]:
            self.writes.append(data)
        return {"result": {"structuredContent": self.record}}

    def request(self, **args):
        return json.loads(plugin.run(self.config, args))

    def click(self, key, code=plugin.CONFIRM, **overrides):
        ack = AsyncMock()
        body = {**self.body, **overrides}
        asyncio.run(plugin.respond(ack, body, {"value": key, "action_id": code}))
        ack.assert_awaited_once()

    def check_click(self, key, *outcomes, **kwargs):
        with self.assertLogs("artifact_publisher") as logs:
            self.click(key, **kwargs)
        prefix = "WARNING:artifact_publisher:artifact_publisher "
        self.assertEqual(logs.output, [prefix + event for event in ("click_received", *outcomes)])

    def test_html_callback_events_and_replay(self):
        self.request(**self.publish)
        key, = plugin._pending
        for field in ("user", "team", "channel"):
            self.check_click(key, "requester_failed", **{field: {"id": "OTHER"}})
        self.api.dispatch.assert_not_called()
        self.check_click(key, "write_returned", "complete")
        self.check_click(key, "pending_missing")
        self.api.dispatch.assert_called_once()

    def test_callback_stops_before_gateway(self):
        for event, change in [
            ("deadline_failed", patch.object(plugin, "monotonic", return_value=float("inf"))),
            ("session_failed", patch.object(plugin.identity, "connection", side_effect=ValueError("private"))),
            ("session_failed", patch.object(plugin.identity, "connection", return_value=("other", self.connection.return_value[1]))),
            ("session_failed", patch.object(plugin.identity, "connection", return_value=("reader", ("slack:TTEAM:UALICE", 2)))),
            ("session_failed", patch.object(self.slack, "users_info", side_effect=ValueError("private"))),
        ]:
            with self.subTest(event=event):
                self.request(**self.publish)
                key, = plugin._pending
                with change:
                    self.check_click(key, event, "outcome_unknown")
                self.check_click(key, "pending_missing")
        self.request(**self.publish)
        self.seed.write_text("invalid")
        self.check_click(next(iter(plugin._pending)), "sign_failed", "outcome_unknown")
        self.api.dispatch.assert_not_called()

    def test_gateway_callback_failures_do_not_retry(self):
        for event, outcome in [
            ("gateway_send_failed", TimeoutError("private")),
            ("gateway_rejected", {"error": "private"}),
            ("tool_error", {"result": {"structuredContent": {"error": "private"}}}),
        ]:
            with self.subTest(event=event):
                self.request(**self.publish)
                key, = plugin._pending
                self.api.dispatch.reset_mock()
                self.api.dispatch.side_effect = [outcome]
                self.check_click(key, event, "outcome_unknown")
                self.check_click(key, "pending_missing")
                self.api.dispatch.assert_called_once()

    def test_receipt_failure_does_not_repeat_write_or_message(self):
        self.request(**self.publish)
        key, = plugin._pending
        self.slack.chat_postEphemeral.reset_mock()
        self.slack.chat_postEphemeral.side_effect = RuntimeError(self.url)
        self.check_click(key, "write_returned", "receipt_failed")
        self.check_click(key, "pending_missing")
        self.slack.chat_postEphemeral.assert_called_once()
        self.api.dispatch.assert_called_once()
        self.assertEqual(len(self.writes), 1)

    def test_logging_failure_keeps_successful_receipt(self):
        self.request(**self.publish)
        with patch.object(logging.getLogger("artifact_publisher"), "warning", side_effect=RuntimeError("private")):
            self.click(next(iter(plugin._pending)))
        self.assertEqual(len(self.writes), 1)
        self.assertIn(self.url, str(self.slack.chat_postEphemeral.call_args))

    def test_one_member_tool_and_unchanged_signed_route(self):
        ctx = Mock()
        ctx.get_config.return_value = self.config
        plugin.register(ctx)
        ctx.register_tool.assert_called_once()
        tool = ctx.register_tool.call_args.kwargs
        self.assertEqual(tool["name"], "publish_artifact")
        self.assertEqual(tool["schema"]["name"], tool["name"])
        self.assertIn("Artifact Publisher", tool["schema"]["description"])
        self.assertEqual(tool["toolset"], "agentcore")
        actions = tool["schema"]["parameters"]["properties"]["action"]["enum"]
        self.assertCountEqual(actions, ["publish_html", "publish_video", "get_artifact",
                                      "list_my_artifacts", "list_artifacts", "update_expiration",
                                      "revoke_artifact"])
        reply = tool["handler"]({"action": "list_my_artifacts"})
        self.assertIn("Results sent privately", reply)
        self.assertEqual(self.api.dispatch.call_args.args[1]["tool"], "Relaypage___list_my_artifacts")
        self.assert_publisher_message()

    def assert_publisher_message(self):
        message = self.slack.chat_postEphemeral.call_args.kwargs
        self.assertEqual(message["text"], "Artifact Publisher")
        self.assertEqual(message["blocks"][0], {
            "type": "header", "text": {"type": "plain_text", "text": "Artifact Publisher"}})

    def test_preview_and_single_use(self):
        reply = self.request(**self.publish)
        self.assert_publisher_message()
        self.assertNotIn("Private</p>", reply["message"])
        for phrase in ("Title: Demo", "Expiry: No expiration", "Only authorized signed-in", "Cancel discards"):
            self.assertIn(phrase, str(self.slack.chat_postEphemeral.call_args))
        self.assertEqual(self.writes, [])
        self.assertIn("error", self.request(**self.publish))
        key, = plugin._pending
        for field in ("user", "team", "channel"):
            self.click(key, **{field: {"id": "OTHER"}})
        self.assertFalse(self.writes)
        self.click(key)
        self.click(key)
        self.assertEqual(len(self.writes), 1)
        self.assertEqual(self.writes[0]["args"]["visibility"], "private")
        self.assert_publisher_message()
        self.assertIn(self.url, str(self.slack.chat_postEphemeral.call_args))
        self.slack.chat_postMessage.assert_not_called()

    def test_fail_closed(self):
        for field in ("actor_sub", "request_id", "confirmed", "payload", "signature", "upload_id"):
            self.assertIn("error", self.request(**self.publish, **{field: "x"}))
        self.assertIn("error", self.request(**self.publish, visibility="public"))
        self.api.dispatch.side_effect = lambda *a, **kw: {"result": {"structuredContent": {"error": "denied"}}}
        self.assertIn("error", self.request(action="list_artifacts"))
        self.assertIn("error", self.request(action="begin_video"))
        self.assertFalse(self.writes)
        self.slack.chat_postEphemeral.assert_not_called()

    def test_cancel_expiry_and_recheck(self):
        self.request(**self.publish)
        key, = plugin._pending
        self.check_click(key, "cancelled", code=plugin.CANCEL)
        self.assertIn("Request discarded", str(self.slack.chat_postEphemeral.call_args))
        self.click(key)
        self.request(**self.publish)
        key, = plugin._pending
        with patch.object(plugin, "monotonic", return_value=float("inf")):
            self.click(key)
        self.request(**self.publish)
        key, = plugin._pending
        self.slack.users_info.return_value["user"]["deleted"] = True
        self.click(key)
        self.assertFalse(self.writes)

    def test_reads_are_private_and_updates_are_versioned(self):
        reply = self.request(action="get_artifact", id=self.id)
        self.assertNotIn(self.url, str(reply))
        self.assertIn(self.url, str(self.slack.chat_postEphemeral.call_args))
        edit = {"action": "update_expiration", "id": self.id, "expires_at": None}
        self.assertIn("error", self.request(**edit, revision=2))
        self.request(**edit, revision=1)
        key, = plugin._pending
        self.assertFalse(self.writes)
        self.click(key)
        self.assertEqual(self.writes[0]["args"]["revision"], 1)
        self.request(action="revoke_artifact", id=self.id, revision=1)
        key, = plugin._pending
        self.click(key)
        self.assertEqual(self.writes[1]["tool"], "revoke_artifact")
        receipt = str(self.slack.chat_postEphemeral.call_args)
        self.assertNotIn(self.url, receipt)
        self.assertNotIn("relaypage_open", receipt)

    def test_exact_viewer_url_or_id_only(self):
        for url in (self.url + "?x", self.url + "#", self.url.replace(".org", ".org.invalid"),
                    self.url.replace("https://", "http://"), self.url + "/.."):
            self.assertIn("error", self.request(action="get_artifact", id=url))
        self.api.dispatch.assert_not_called()
        self.assertIn("message", self.request(action="get_artifact", id=self.url))
        raw = self.api.dispatch.call_args.args[1]["arguments"]["payload"]
        self.assertEqual(json.loads(raw)["args"], {"id": self.id})
        legacy = self.id.replace("9999999999m", "2000000000d")
        self.assertIn("message", self.request(action="get_artifact", id=self.url.replace(self.id, legacy)))
        self.assertIn("error", self.request(action="get_artifact", id=legacy.upper()))
        self.assertIn("error", self.request(action="revoke_artifact", id=legacy, revision=1))
        self.assertIn("error", self.request(action="update_expiration", id=legacy, expires_at=None, revision=1))
        self.assertEqual(self.api.dispatch.call_count, 2)

    def test_large_page_only_shortens_the_preview(self):
        html = "示" * 174762 + "ok"
        self.assertIn("error", self.request(**dict(self.publish, html=html + "!")))
        self.request(**dict(self.publish, html=html))
        preview = str(self.slack.chat_postEphemeral.call_args)
        self.assertRegex(preview, "524288.*" + sha256(html.encode()).hexdigest() + ".*Partial preview")
        self.assertNotIn(html, preview)
        self.click(next(iter(plugin._pending)))
        self.assertEqual(self.writes[0]["args"]["html"], html)

    def test_login_instructions(self):
        self.connection.side_effect = ValueError("hidden")
        error = self.request(**self.publish)["error"]
        self.assertRegex(error, "Slack app Home.*Sign in")
        self.assertNotIn("hidden", error)
        self.api.dispatch.assert_not_called()

    def test_public_approval_and_uncertain_call(self):
        options = json.loads(self.config.read_text())
        self.config.write_text(json.dumps({**options, "public_enabled": True}))
        self.request(**self.publish, visibility="public", expires_at="2030-06-10T00:00:00Z")
        self.assertIn("Anyone with the link can read", str(self.slack.chat_postEphemeral.call_args))
        self.assertIn("Expiry: 2030-06-10T00:00:00Z", str(self.slack.chat_postEphemeral.call_args))
        self.assertIn("Confirm public access", str(self.slack.chat_postEphemeral.call_args))
        key, = plugin._pending
        self.api.dispatch.side_effect = TimeoutError("private example")
        self.api.dispatch.reset_mock()
        self.click(key)
        self.click(key)
        self.api.dispatch.assert_called_once()
        self.assertNotIn("private example", str(self.slack.chat_postEphemeral.call_args))

    def test_login_change_blocks_confirmation(self):
        self.request(**self.publish)
        key, = plugin._pending
        self.connection.return_value = ("reader", ("slack:TTEAM:UALICE", 2))
        self.click(key)
        self.api.dispatch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
