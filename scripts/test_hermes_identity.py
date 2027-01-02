# /// script
# requires-python = ">=3.11"
# dependencies = ["cryptography==51.0.1", "PyJWT==2.15.1"]
# ///
"""Simulate the native Home session provider. No real login, tokens or API requests."""
from pathlib import Path
from types import SimpleNamespace
import sys
from threading import RLock
import time
import unittest
from unittest.mock import Mock, patch

import jwt
from cryptography.hazmat.primitives.asymmetric.rsa import generate_private_key

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "integrations" / "hermes"))
from relaypage import identity


class Home(unittest.TestCase):
    def setUp(self):
        self.config = dict(issuer="https://cognito-idp.zz-test-1.amazonaws.com/zz-test-1_Fake",
                           client_id="demo")
        ui = Mock(settings={"gateway_host_targets": ["Relaypage"]})
        self.enterContext(patch.object(identity, "_slack_app", None))
        app = SimpleNamespace()
        identity.wire(app, None)
        app.agentcore_home = self.ui = ui
        ui.host_identity.return_value = SimpleNamespace(subject="slack:TTEAM:UALICE")
        r = self.runtime = ui.runtime
        r.lock = RLock()
        r.providers = {"gateway": object()}
        r.backend.region = "zz-other-1"  # Gateway and issuer may be in different regions.
        r.store.status.return_value = SimpleNamespace(generation=7, state="connected")
        r.store.dispatch.side_effect = lambda actor, app, generation, cb: cb()
        self.key = generate_private_key(public_exponent=65537, key_size=2048)
        jwk = jwt.algorithms.RSAAlgorithm.to_jwk(self.key.public_key(), as_dict=True)
        r.backend.http.get.return_value.json.return_value = {
            "keys": [{**jwk, "kid": "fixture", "alg": "RS256", "use": "sig"}]}

    def resolve(self, **overrides):
        stamp = int(time.time())
        claims = dict(iss=self.config["issuer"], sub="alice", client_id="demo",
                      token_use="access", exp=stamp+600, iat=stamp)
        token = jwt.encode({**claims, **overrides}, self.key, algorithm="RS256", headers={"kid": "fixture"})
        self.runtime.backend.token.return_value = {"accessToken": token}
        return identity.connection(self.config, "TTEAM", "UALICE")

    def test_bound_current_subject(self):
        self.assertEqual(self.resolve(), ("alice", ("slack:TTEAM:UALICE", 7)))
        self.ui.host_identity.assert_called_once_with("TTEAM", "UALICE")
        self.runtime.backend.http.get.assert_called_once_with(
            self.config["issuer"] + "/.well-known/jwks.json", follow_redirects=False)
        self.assertEqual(self.runtime.store.dispatch.call_args.args[2], 7)

    def test_wrong_login_or_expiry(self):
        for change in ({"exp": 1}, {"client_id": "other"}, {"token_use": "id"}, {"iss": "other"}):
            with self.assertRaises((ValueError, jwt.InvalidTokenError)):
                self.resolve(**change)

    def test_reject_inconsistent_pool_issuer_before_request(self):
        self.config["issuer"] = self.config["issuer"].replace("zz-test-1_Fake", "zz-other-1_Fake")
        with self.assertRaises(ValueError):
            self.resolve()
        self.runtime.backend.http.get.assert_not_called()

    def test_unreserved_or_signed_out(self):
        self.runtime.store.status.return_value.state = "disconnected"
        with self.assertRaises(ValueError):
            self.resolve()
        self.ui.settings.clear()
        with self.assertRaises(ValueError):
            self.resolve()
        self.runtime.backend.token.assert_not_called()


if __name__ == "__main__":
    unittest.main()
