# /// script
# requires-python = ">=3.11"
# dependencies = ["cryptography==51.0.1", "PyJWT==2.15.1"]
# ///
"""Exercise signed envelopes and file handling without a Slack or AWS connection."""
from contextvars import ContextVar
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "hermes"))
from relaypage import host


class Fixture(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(TemporaryDirectory()))
        self.seed = self.folder / "seed"
        self.key = Ed25519PrivateKey.generate()
        self.seed.write_text(self.key.private_bytes_raw().hex())
        self.seed.chmod(0o600)
        self.config = self.folder / "host.json"
        self.config.write_text(json.dumps(dict(
            workspace="TTEAM", agent="Example",
            client_id="demo", seed_file=str(self.seed), exports=str(self.folder),
            viewer_origin="https://viewer.example.org", upload_host="storage.example.org")))
        self.config.chmod(0o600)
        self.values = {}
        for key, value in dict(PLATFORM="slack", USER_ID="UALICE", ACTOR_ID="UALICE",
                               CHAT_ID="CROOM", SCOPE_ID="TTEAM", MESSAGE_ID="100.000200",
                               THREAD_ID=None).items():
            self.values["HERMES_SESSION_" + key] = ContextVar(key, default=value)
            self.values["HERMES_SESSION_" + key].set(value)
        self.values["HERMES_CRON_SESSION"] = ContextVar("cron")
        self.api = Mock()
        self.api.dispatch.side_effect = self.dispatch
        self.enterContext(patch.dict(sys.modules, {
            "gateway.session_context": SimpleNamespace(_VAR_MAP=self.values),
            "tools.registry": SimpleNamespace(registry=self.api),
        }))
        self.connection = self.enterContext(patch.object(
            host.identity, "connection", return_value=("reader", ("slack:TTEAM:UALICE", 1))))
        self.host = host.Host.current(self.config)

    def dispatch(self, name, request, *, gateway_host):
        self.assertEqual(name, "agentcore_gateway")
        gateway_host.setdefault("binding", ("slack:TTEAM:UALICE", 1))
        return {"result": {"content": [{"type": "text", "text": '{"items":[]}'}]}}


class Protocol(Fixture):
    def test_signed_identity_and_login_binding(self):
        opts = {"title": "Demo", "html": "<p>Sample</p>"}
        self.host.call("list_my_artifacts", {})
        self.host.call("publish_html", opts, confirmed=True)
        first, second = self.api.dispatch.call_args_list
        self.assertIs(first.kwargs["gateway_host"], second.kwargs["gateway_host"])
        wire = second.args[1]
        self.assertEqual(wire["tool"], "Relaypage___publish_html")
        args = wire["arguments"]
        self.assertEqual(set(args), {"payload", "signature", "actor_sub"})
        self.key.public_key().verify(bytes.fromhex(args["signature"]), args["payload"].encode())
        payload = json.loads(args["payload"])
        self.assertEqual(payload["user"], "UALICE")
        self.assertEqual(payload["thread"], payload["message"])
        self.assertEqual(payload["actor_sub"], args["actor_sub"])
        self.assertEqual(payload["args"], opts)
        self.assertTrue(payload["confirmed"])
        self.assertRegex(payload["request_id"], "^[a-f0-9]{32}$")

    def test_reject_unverified_context(self):
        for name, value in [("SESSION_ACTOR_ID", "UBOB"), ("SESSION_USER_ID", "UBOB"),
                            ("CRON_SESSION", "1"), ("SESSION_SCOPE_ID", "TOTHER"),
                            ("SESSION_PLATFORM", "cli"), ("SESSION_MESSAGE_ID", None)]:
            var = self.values["HERMES_" + name]
            token = var.set(value)
            with self.assertRaises(ValueError):
                host.Host.current(self.config)
            var.reset(token)

    def test_reject_grants_and_unprotected_key(self):
        for tool, opts, confirmed in [("publish_html", {}, False),
                                      ("publish_html", {"visibility": "public"}, True)]:
            with self.assertRaises(ValueError):
                self.host.call(tool, opts, confirmed=confirmed)
        self.seed.chmod(0o644)
        with self.assertRaises(ValueError):
            self.host.call("list_my_artifacts", {})
        self.api.dispatch.assert_not_called()

    def test_reject_invalid_video_or_change(self):
        folder = self.folder / "UALICE"
        folder.mkdir()
        path = folder / "movie.mp4"
        path.write_bytes(b"original")
        info = self.host.video(path.name)
        path.write_bytes(b"modified")
        with self.assertRaises(ValueError):
            self.host.publish_video(path.name, info)
        (folder / "sym.mp4").symlink_to(path)
        os.link(path, folder / "other.mp4")
        for name in [path.name, "sym.mp4", ".hidden.mp4", "../demo.mp4", "https://example.org/a.mp4"]:
            with self.assertRaises((OSError, ValueError)):
                self.host.video(name)
        self.api.dispatch.assert_not_called()

    @patch.object(host, "HTTPSConnection")
    def test_upload_ticket_and_completion(self, connection):
        folder = self.folder / "UALICE"
        folder.mkdir()
        (folder / "movie.mp4").write_bytes(b"sample")
        ticket = {"upload_id": "ticket", "headers": {},
                  "upload_url": "https://storage.example.org/stage/demo?example=1"}
        conn = connection.return_value
        conn.getresponse.return_value.status = 200
        with patch.object(self.host, "call", side_effect=[ticket, {"id": "done"}]) as call:
            with self.assertLogs("artifact_publisher") as logs:
                answer = self.host.publish_video("movie.mp4", self.host.video("movie.mp4"))
        self.assertEqual(logs.output, [
            "WARNING:artifact_publisher:artifact_publisher begin_received",
            "WARNING:artifact_publisher:artifact_publisher put_ok",
        ])
        self.assertEqual(answer["id"], "done")
        self.assertEqual(call.call_count, 2)
        call.assert_called_with("publish_video", {"upload_id": "ticket"}, confirmed=True)
        self.assertEqual(conn.request.call_args.args, ("PUT", "/stage/demo?example=1"))
        conn.request.assert_called_once()

    @patch.object(host, "HTTPSConnection")
    def test_video_failure_stops_without_disclosing_ticket(self, connection):
        folder = self.folder / "UALICE"
        folder.mkdir()
        (folder / "movie.mp4").write_bytes(b"sample")
        info = self.host.video("movie.mp4")
        ticket = dict(upload_id="private-id", headers={"x-amz-meta-manifest": "private-meta"},
                      upload_url="https://storage.example.org/stage/private-id?token=private")

        def result(data):
            return {"result": {"structuredContent": data}}

        def check(event, reply, *, detail=None, send=None, receive=None, status=200, code=""):
            with self.subTest(event=event):
                self.api.dispatch.reset_mock()
                self.api.dispatch.side_effect = [reply]
                connection.reset_mock()
                conn = connection.return_value = Mock()
                conn.request.side_effect = send
                conn.getresponse.side_effect = receive
                response = conn.getresponse.return_value
                response.status = status
                response.read.return_value = (
                    f"<Error><Code>{code}</Code><Message>private</Message></Error>".encode())
                with self.assertLogs(level="DEBUG") as logs, self.assertRaises(
                        (ValueError, OSError)):
                    self.host.publish_video("movie.mp4", info)
                prefix = "WARNING:artifact_publisher:artifact_publisher "
                expected = [prefix + event]
                if detail:
                    expected.insert(0, prefix + detail)
                if event.startswith(("ticket_", "put_")):
                    expected.insert(0, prefix + "begin_received")
                self.assertEqual(logs.output, expected)
                self.api.dispatch.assert_called_once()
                tool = self.api.dispatch.call_args.args[1]["tool"]
                self.assertEqual(tool, "Relaypage___begin_video")
                attempted = event.startswith("put_")
                self.assertEqual(connection.call_count, int(attempted))
                self.assertEqual(conn.request.call_count, int(attempted))
                self.assertEqual(conn.getresponse.call_count, int(attempted and send is None))
                self.assertEqual(conn.close.call_count, int(attempted))
                if status in (403, 307):
                    response.read.assert_called_once_with(4096)
                else:
                    response.read.assert_not_called()

        check("gateway_send_failed", OSError("private"))
        check("gateway_rejected", {"error": "private"})
        check("tool_error", {"result": {"isError": True, "content": "private"}})
        check("tool_error", result({"error": "private"}))
        check("response_invalid", {"result": {"content": [{"type": "text", "text": "private"}]}})
        check("ticket_invalid", result({}), detail="ticket_empty")
        check("ticket_invalid", result({"result": ticket}), detail="ticket_wrapped")
        check("ticket_invalid", result({k: v for k, v in ticket.items() if k != "upload_id"}),
              detail="ticket_missing_fields")
        check("ticket_invalid", result(dict(ticket, headers="private")), detail="ticket_headers_text")
        bad_url = "https://other.example.org/x?private"
        check("ticket_host_failed", result(dict(ticket, upload_url=bad_url)))
        check("ticket_headers_failed", result(dict(ticket, headers={"authorization": "private"})))
        check("ticket_headers_failed", result(dict(ticket, headers={"X-Amzn-Trace-Id": "private"})))
        check("put_send_failed", result(ticket), send=OSError("private"))
        check("put_response_failed", result(ticket), receive=OSError("private"))
        check("put_rejected 403 AccessDenied", result(ticket), status=403, code="AccessDenied")
        check("put_rejected 307 other", result(ticket), status=307, code="PrivateCode")
        check("put_rejected unknown other", result(ticket), status="private", code="AccessDenied")


if __name__ == "__main__":
    unittest.main()
