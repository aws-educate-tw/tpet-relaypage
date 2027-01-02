# Private Slack approvals for Artifact Publisher

This optional directory plugin adds a single `publish_artifact` tool to an existing
Hermes Slack installation. Personal sign-in and active membership are required.
The model receives a status. Only the requester sees previews, links, list
results and provenance in ephemeral messages in the original conversation.

Ask your agent to "Publish a private page explaining this example" or
"List my artifacts". See [all seven actions](../docs/agentcore.md#tool-contract).

## Upgrade from v0.2.0

1. Replace the old tool name `relaypage` in agent instructions and tool
   allowlists with `publish_artifact`. Keep the same `action` arguments.
   There is one model-facing tool. Existing viewer links remain valid
   under their original access and expiry rules.
2. Keep the internal plugin ID and directory `relaypage` and the reserved
   Gateway target `Relaypage`. Existing host settings, signing keys and
   Slack interaction IDs stay in place.
3. Allow pending approvals to finish or expire. Back up the current four
   plugin files outside the plugin directory. Replace them with the reviewed
   files from this release, restart Hermes and refresh tool discovery.
4. Verify a single `publish_artifact` tool, a successful personal lookup
   and an Artifact Publisher heading in a private preview. Cancel the
   preview. To roll back this upgrade, restore the prior files and tool
   allowlists, then restart and verify discovery again.

## Prerequisites

- Run one trusted Hermes process with Python 3.11+, Slack Bolt and Slack SDK,
  PyJWT with RSA support and cryptography with Ed25519 support. Pin and review
  host dependencies. See the test scripts for versions used offline.
- Use authenticated Slack interactions, strict mentions and task-local session
  context. Require platform, scope, user, channel, thread and original message
  timestamp ContextVars, plus the cron marker. Check actor equality where
  Hermes supplies an actor ID. Do not grant shell access, arbitrary file tools
  or dynamic code execution to agents sharing this process.
- Install an AgentCore directory plugin that exposes `app.agentcore_home`,
  `host_identity`, personal Gateway connections and a host-only registry
  dispatch bound to the current sign-in generation. Reserve target `Relaypage`
  in its `gateway_host_targets` list. Verify that the ordinary catalog hides
  this target before enabling production access.
- Require the Gateway policy to compare `actor_sub` to the authenticated
  principal. Configure the service with the matching issuer, workspace, client,
  agent and public verification key. Enroll administrator subjects at the
  service only. Grant Slack access to read member status and send private
  messages. Review any added permissions and usage charges before enabling.

## Render and review

Provision the following JSON outside the repository. Use one approved agent
identity per signing key. Keep the JSON and raw 32-byte Ed25519 seed encoded
as 64 hex characters in separate owner-only files under a protected directory.
Use read-only mounts. Do not log tool bodies, Slack blocks or upload tickets.

```json
{
  "workspace": "TDEMO",
  "agent": "Assistant",
  "client_id": "example",
  "issuer": "https://cognito-idp.zz-test-1.amazonaws.com/zz-test-1_Fake",
  "viewer_origin": "https://viewer.example.org",
  "seed_file": "/run/demo/signer.hex",
  "public_enabled": false,
  "exports": "/run/demo/exports",
  "upload_host": "storage.example.org"
}
```

Use the exact regional Cognito issuer and viewer origin without trailing
slashes. The upload host is the exact regional S3 hostname used for presigned
PUT requests. Omit both video fields to disable local exports.

From a reviewed checkout, render copies into a new, private directory. Repeat
`--settings` for each uniquely named source template and rendered settings file.
The output can contain private host data. Keep it out of CI and source control.

```sh
uv run hermes/install.py --home /srv/hermes \
  --settings /etc/demo/gateway.toml --config-file /run/demo/relaypage.json \
  --output /run/demo/review
```

Inspect changes privately. Back up the current configuration. Install the
reserved target settings into the host's source of truth and active configuration.
Place only the four bundled plugin files in `plugins/relaypage`, activate
`config.yaml` and restart Hermes. Confirm existing tools still work. To roll back,
disable the target first, restore the prior configuration and plugin directory,
restart, and remove the signer mount. Rotate the key if exposure is suspected.

## Checks

Build the Lambda binary with `cargo build --locked --features cloud --bin relaypage`.
Run each `scripts/test_hermes*.py` with `uv run` for isolated fixtures. Then use
an authorized personal login and synthetic content. Never create a test user
in a shared pool. Check these outcomes before declaring the integration live.

1. Ask for a short HTML page. The preview shows the full source with private
   visibility. Cancel once, then confirm a new preview. Only the requester
   receives a link. An anonymous viewer must sign in. Confirm an explicit
   public preview only if both server and host permit public access.
2. List your artifacts, get the current revision, update expiration using UTC
   whole seconds, then revoke. Check attribution and denied access across
   owners. Admin lists require a separately enrolled subject.
3. For video, have a trusted export process place a regular MP4 in
   `exports/<Slack user ID>/` on a read-only mount. Request only its basename.
   Verify the approved size and SHA-256 before upload. The host caps video at
   100 MiB. Links, remote files and replacement content are rejected.
4. Verify sign-out and a new login invalidate outstanding approvals. Previews
   expire after ten minutes or on restart. Large HTML previews show an excerpt, byte
   count and SHA-256. Verify the full source separately before confirming.
   Check your list if a private receipt fails.

The host obtains the subject in process from an existing personal session.
It verifies the token against issuer keys, then dispatches through the existing
Gateway client. No token is forwarded to Artifact Publisher. Each preview and click
may incur personal credential and public key lookups. Writes have no automatic
retry. Video publication uses a single HTTPS PUT and separate Gateway calls
to begin and finalize the upload.

## Investigating an incomplete publication

Check the host's existing logs for `artifact_publisher` events during one
controlled request. A preview and a click are separate events. A missing
pending request can indicate a duplicate click, timeout or restart. Check
the personal list before asking for another preview. Never replay a write.

For video, `begin_received` precedes ticket validation. An incomplete ticket
stops before sending any bytes. `put_rejected` includes only the HTTP status
and a recognized storage error category. `put_ok` precedes finalization.
`write_returned` and `receipt_failed` together mean the host got a result but
could not deliver it privately. Verify the catalog before taking action.
Events have no request identifiers, so concurrent requests can interleave.

Keep HTTP debugging off. Never collect raw responses, URLs or headers.
These events use the existing log sink and may add a few lines of ingestion
per request. No new infrastructure, permissions or retention changes are
required. Restore the previous plugin files and restart to roll back.
Outstanding previews must be requested again after a restart.
