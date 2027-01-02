"""Resolve only the verified subject of the current Slack member's personal login."""
import re

import jwt


_slack_app = None


def wire(app, adapter):
    # The Home adapter may register later. Never overwrite another extension's callbacks.
    global _slack_app
    if _slack_app is not None and _slack_app is not app:
        raise RuntimeError("Only one Slack app is supported")
    _slack_app = app


def verified_subject(backend, token, config):
    issuer = config["issuer"]
    pattern = r"https://cognito-idp\.([a-z]{2}(?:-gov)?-[a-z]+-\d+)\.amazonaws\.com/\1_[A-Za-z0-9]+"
    if not re.fullmatch(pattern, issuer):
        raise ValueError("Expected a regional Cognito issuer")
    key_id = jwt.get_unverified_header(token)["kid"]
    # Only the public key request leaves the host. Never use a token-provided key URL.
    response = backend.http.get(issuer + "/.well-known/jwks.json", follow_redirects=False)
    response.raise_for_status()
    key, = (k for k in response.json()["keys"]
            if k.get("kid") == key_id and k.get("alg") == "RS256" and k.get("use") == "sig")
    claims = jwt.decode(token, key=jwt.PyJWK.from_dict(key).key, algorithms=["RS256"], issuer=issuer,
                        options={"require": ["sub", "iss", "iat", "exp", "client_id", "token_use"]})
    if claims["token_use"] != "access" or claims["client_id"] != config["client_id"] or not claims["sub"]:
        raise ValueError("Expected a personal Gateway access token")
    return claims["sub"]


def connection(config, workspace, user):
    ui = _slack_app.agentcore_home
    if "Relaypage" not in ui.settings.get("gateway_host_targets", ()):
        raise ValueError("Reserve Relaypage for host calls first")
    identity = ui.host_identity(workspace, user)
    runtime = ui.runtime

    def resolve():
        # The connection store serializes this operation with local sign-out.
        provider = runtime.providers["gateway"]
        result = runtime.backend.token(identity, provider)
        return verified_subject(runtime.backend, result["accessToken"], config)

    with runtime.lock:
        current = runtime.store.status(identity, "gateway")
        if current.state != "connected":
            raise ValueError("Sign in from Slack Home")
        actor = runtime.store.dispatch(identity, "gateway", current.generation, resolve)
        return actor, (identity.subject, current.generation)
