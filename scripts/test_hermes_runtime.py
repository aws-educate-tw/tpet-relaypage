# /// script
# requires-python = ">=3.11"
# dependencies = ["cryptography==51.0.1", "PyJWT==2.15.1"]
# ///
"""Send an actual host envelope through the Rust Lambda runtime on loopback."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
from queue import Queue
from subprocess import Popen
from threading import Thread
from time import time
import unittest

from test_hermes_host import Fixture


class Runtime(Fixture):
    def test_cross_language_contract(self):
        events, results = Queue(), Queue()
        seen, queries = set(), []

        class Local(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def reply(self, data, status=200, **headers):
                encoded = json.dumps(data).encode()
                self.send_response(status)
                self.send_header("Content-Length", str(len(encoded)))
                for key, value in headers.items():
                    self.send_header("Lambda-Runtime-" + key, str(value))
                self.end_headers()
                self.wfile.write(encoded)

            def do_GET(self):
                event = events.get()
                if event is None:
                    return
                context = {"custom": {"bedrockAgentCoreGatewayId": "example",
                                      "bedrockAgentCoreToolName": event["tool"]}}
                self.reply(event["arguments"], **{
                    "Aws-Request-Id": str(time()), "Client-Context": json.dumps(context),
                    "Deadline-Ms": int(time() * 1000) + 30000, "Invoked-Function-Arn": "example"})

            def do_POST(self):
                data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if self.path.endswith("/response"):
                    results.put(data)
                    self.reply({}, 202)
                elif self.headers.get("X-Amz-Target", "").endswith(".PutItem"):
                    key = data["Item"]["id"]["S"]
                    if key in seen:
                        self.reply({"__type": "ConditionalCheckFailedException"}, 400)
                    else:
                        seen.add(key)
                        self.reply({})
                else:
                    queries.append(data)
                    self.reply({"Items": []})

        server = ThreadingHTTPServer(("127.0.0.1", 0), Local)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        endpoint = "127.0.0.1:" + str(server.server_port)
        settings = dict(issuer="example", gateway_id="example", workspace="TTEAM", client_id="demo",
                        agent="Example", public_key=self.key.public_key().public_bytes_raw().hex(),
                        admins=[], public_enabled=False)
        env = dict(AWS_ACCESS_KEY_ID="test", AWS_SECRET_ACCESS_KEY="example", AWS_REGION="us-east-1",
                   AWS_LAMBDA_FUNCTION_NAME="test", AWS_LAMBDA_FUNCTION_MEMORY_SIZE="512",
                   AWS_LAMBDA_FUNCTION_VERSION="1",
                   AWS_EC2_METADATA_DISABLED="true", AWS_LAMBDA_RUNTIME_API=endpoint,
                   AWS_ENDPOINT_URL="http://" + endpoint, RELAYPAGE_BUCKET="example",
                   RELAYPAGE_URL="https://viewer.example.org", RELAYPAGE_TOOLS=json.dumps(settings),
                   RELAYPAGE_RECEIPTS="receipts", RELAYPAGE_TABLE="records", HOME=str(self.folder))
        binary = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug" / "relaypage"
        process = Popen([binary], env=env)
        self.addCleanup(process.wait, 5)
        self.addCleanup(lambda: events.put(None))
        self.addCleanup(process.terminate)

        self.host.call("list_my_artifacts", {})
        signed = self.api.dispatch.call_args.args[1]
        events.put(signed)
        self.assertEqual(results.get(timeout=10), {"items": [], "cursor": None})
        events.put(signed)
        self.assertIn("error", results.get(timeout=10))
        self.assertEqual(len(seen), 1)
        self.assertEqual(len(queries), 1)
        self.assertEqual(queries[0]["ExpressionAttributeValues"][":user"], {"S": "reader"})


if __name__ == "__main__":
    unittest.main()
