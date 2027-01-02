# Artifact Publisher with AgentCore

This optional integration connects an existing Slack host and an existing
Amazon Bedrock AgentCore Gateway to Artifact Publisher. The original HTTP and stdio
publisher paths still use independent tokens. Use personal Gateway publishing
when you need to know who requested a page.

## From Slack

1. Sign in with a personal account in the app's Home tab. Use a workspace
   where your agent is authorized. Ask it to turn a short, fictional review
   into a private page. Include a short title and an optional deadline.
2. Read the ephemeral preview in the request thread. Check the title,
   content, audience and expiry. Confirm within ten minutes or cancel.
   An explicit public request also needs a public grant and the requester's
   own **Confirm public access** click. Anyone with a public link can read
   and redistribute the content.
3. Open the private receipt. Copy the viewer URL only to its intended
   audience. Ask for your recent links or give the agent an exact viewer
   URL to look up. Avoid pasting private URLs in a shared conversation.
4. To change or clear a deadline, or revoke a link, use the current ID and
   revision from the receipt. Review a new confirmation. Revocation blocks
   new requests immediately after the write and schedules permanent deletion.
   It cannot recall bytes already delivered. To replace content, publish a
   new link.

The agent gets a delivery status. Only the requester gets the preview and
receipt. Private responses do not hide the original conversation from other
participants or the model. Use a trusted private channel when appropriate.
Cancel and timeout discard the proposal. A restart drops pending approvals.
After an uncertain result, check your links before requesting a new write.

### Example requests

Mention your agent in a supported Slack conversation. You can use ordinary
language without naming the tool.

- "Turn this fictional review into a private HTML page. Delete it tomorrow."
- "Use Artifact Publisher to publish the approved demo video as a public link."
- "List my artifacts."
- "Who requested this page?" Include the exact viewer URL in a trusted conversation.
- "Extend the deadline for this link by a day." Include the ID and current revision.

## Tool contract

Hermes exposes one tool named `publish_artifact` with an `action` field.
This replaces the v0.2.0 tool name `relaypage`. Follow the
[host upgrade steps](../hermes/README.md#upgrade-from-v020) to update
agent instructions and refresh discovery. Only the trusted host invokes
the underlying signed tools on the reserved `Relaypage` target.
The [stdio MCP server](mcp.md) has a separate tool contract.

| Action | Arguments | Result for the requester |
| --- | --- | --- |
| `publish_html` | `title`, static `html` | One viewer link after confirmation |
| `publish_video` | `title`, approved MP4 basename in `path` | One viewer link after a host upload |
| `get_artifact` | `id` or canonical viewer URL in `id` | Status, revision, requester, agent and Slack origin |
| `list_my_artifacts` | Optional `cursor` | Up to ten personal records |
| `list_artifacts` | Optional `cursor` | Administrator page across all managed records |
| `update_expiration` | `id`, `revision`, `expires_at`, optional `on_expire` | Updated record at the same URL |
| `revoke_artifact` | `id`, `revision` | Withdrawal receipt |

Both publish actions default to private. They accept `visibility`,
`expires_at` and `on_expire`. Use whole UTC seconds such as
`2030-05-01T12:00:00Z`. Use null to clear a deadline. Select `archive`
or `delete` only with a deadline. Archive is the publication default.
A deadline edit keeps the current action unless you explicitly change it.
Titles are limited to 120 characters. Slack shows an excerpt if the escaped HTML
exceeds 30,000 characters. Check the full source and SHA-256 before
confirming. The host submits the complete approved page up to 512 KiB.
The underlying [storage limits](protocol.md) still apply. Only the host
calls `begin_video`, uploads the approved snapshot and finalizes it with
`publish_video`. Never put a storage ticket in chat.

List pages may be empty and still have a next cursor. The personal index
can lag. Exact lookups and viewer authorization use consistent reads.
A changed revision requires another lookup. Expired and revoked records
cannot be reopened. The edit limit reserves room for revocation.

## Deploy in stages

1. Start with the [base stack](infrastructure.md). Use a dedicated viewer
   origin. On the existing Gateway require JWT authentication, the same
   Cognito issuer and member group as the viewer, the host OAuth client
   and an invocation scope. Require policy enforcement. Check other
   permits, target visibility and any middleware that logs tool arguments.
   Review the [AWS Lambda target contract](https://docs.aws.amazon.com/bedrock-agentcore/latest/devguide/gateway-add-target-lambda.html).
2. Follow the [host guide](../hermes/README.md). Generate a
   dedicated Ed25519 key pair on the trusted host. Keep the seed there.
   Do not share a process or mounted key with arbitrary code execution.
   Keep the signing key, private configuration and state out of Git.
3. In private tfvars set `group` to the member group. Add an `agentcore`
   object with `enabled = false`, `gateway_id`, `gateway_arn`, `role_name`,
   `policy_engine_id`, `client_id`, `workspace`, `agent`, `public_key`
   (lowercase hex), `member_group` and `admins` (verified subject IDs).
   An empty set disables global administration. Enable public publishing
   only if approved at the site, in this object and on the host.
4. Review a saved plan. A normal apply builds the arm64 image locally,
   publishes it to private ECR and deploys its digest. Verify the viewer
   group now applies to **all** private links. A missing catalog must block
   managed reads. Reserve `Relaypage` on the host, restart and verify the
   ordinary Gateway tool cannot list or call these targets directly.
5. Set `agentcore.enabled = true`. Review another plan. The existing
   Gateway role gains permission to invoke the dedicated Lambda only.
   Verify the seven member tools and their scoped policies. The eighth
   tool, the global list, is registered only if administrators are set.
   Confirm the service accepts only the intended OAuth client and the signed
   subject matches the principal. The Lambda checks the Gateway, action,
   host signature, freshness, single-use receipt and ownership.

## Retention, cost and recovery

The catalog stores provenance separately from content. It records a
subject and issuer, client, agent, workspace, user, channel, thread,
message timestamp, title, digest, visibility, revisions and lifecycle
events. Keep titles free of sensitive details. Request nonces have a
ten-minute TTL. Retired metadata has a 180-day TTL and is hidden at
that deadline. DynamoDB removes expired rows asynchronously. S3 archive
retention is independent. Pending uploads are eligible for cleanup after
15 minutes. The hourly worker processes up to 100 due managed items per
run. Monitor failed batches and backlog. The viewer checks deadlines
independently of cleanup.

Plan for on-demand DynamoDB reads and writes including two secondary
indexes, receipt writes, hourly due queries and a consistent read per
managed viewer request including each range. Gateway and Lambda calls,
logs, private image storage, S3, CDN and transfer charges also apply.
No provisioned concurrency or background polling service is needed.

Access and ID tokens can retain old group claims until expiration.
Review both client lifetimes. Signing out of the agent prevents further
personal calls. It does not revoke previously published links. Existing
token-based links retain their encoded expiry and cleanup policy.
An administrator can inspect a live legacy link by exact ID or URL.
The requester is unknown. Legacy links are read-only and excluded from
personal and administrator catalog lists.

To suspend publication, disable the host and set `agentcore.enabled` to
false after reviewing a plan. Keep the object, viewer group and catalog
attached. Removing the object requests resource deletion. The catalog
has deletion protection. Rotate a host key while calls are disabled.
Keep the previous compatible image digest for rollback. Never restore
a viewer that skips group or catalog checks.

## Acceptance checklist

Use synthetic material. Verify the personal and administrator views with
independent authorized participants. Confirm that an unrelated member cannot
look up or edit another member's links and that a nonmember cannot publish or
read private links. Check both a new and a legacy private link. Cancel, expire,
repeat and cross-check approvals. Test public access in a fresh browser,
authenticated video seeking, deadline changes and revocation during playback.
Verify the next cleanup run against the selected archive or deletion policy.
Record only redacted results. Keep pending human checks explicit.
