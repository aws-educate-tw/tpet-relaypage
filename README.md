# Artifact Publisher

Publish a standalone HTML explanation or an MP4 from an AI agent and share one
link. A private review opens behind Amazon Cognito. A news explainer can open
for anyone with the URL. Each link can expire on its own schedule.

[![Artifact Publisher showing a fictional search performance review](examples/preview.svg)](examples/explainer.html)

The agent writes the page or produces the video. The Rust server publishes it via
the [Model Context Protocol](https://modelcontextprotocol.io/) over stdio.
The hosted gateway runs on AWS Lambda. You bring a Cognito user pool and a
dedicated public app client.

For **per-person attribution and link management**, connect the optional
[AgentCore Gateway target](docs/agentcore.md) to an existing Slack host.
Members sign in once, review a private preview and confirm publication.
They can then ask who requested a link, change its deadline or revoke it.
For example, ask your agent to “Publish a private HTML summary of this
review with Artifact Publisher and delete it on Friday.” Check the date
and audience before confirming in Slack.

**Upgrading from Relaypage?** Change the Git remote to
`https://github.com/aws-educate-tw/tpet-artifact-publisher.git` or its SSH
equivalent. Existing viewer URLs and login settings stay the same.
See the [stdio guide](docs/mcp.md) and [Slack host guide](hermes/README.md)
for client compatibility and setup.

## Try it without AWS

Install [rustup](https://rustup.rs) and [uv](https://docs.astral.sh/uv/) on Linux or macOS. The repository selects Rust 1.101.0 and Python 3.15.3. Run these commands from the repository root.

```sh
cargo build --locked
uv run scripts/smoke.py
```

The smoke test starts both binaries on your machine, discovers the tools,
publishes synthetic content, checks access and waits for a short-lived link
to expire. It stops both processes and discards the data.

To connect your own agent locally, run the following in a private shell with
command tracing off. This example enables public **loopback** links so you can
view [the sample HTML](examples/explainer.html) without a cloud account.

```sh
export ARTIFACT_PUBLISHER_TOKEN="$(openssl rand -hex 32)"
export ARTIFACT_PUBLISHER_URL=http://127.0.0.1:8787
export ARTIFACT_PUBLISHER_ALLOW_PUBLIC=true
RELAYPAGE_TOKEN="$ARTIFACT_PUBLISHER_TOKEN" RELAYPAGE_PUBLIC_ENABLED=true target/debug/relaypage &
gateway_pid=$!
# Launch your MCP client from this shell with target/debug/artifact-publisher-mcp configured.
# Stop the in-memory gateway when finished.
# kill "$gateway_pid"
```

The client must pass the three exported variables to its MCP subprocess. Set
`ARTIFACT_PUBLISHER_ROOT` to a dedicated MP4 export directory for video. Keep the token
out of chat. Private access is denied locally unless you configure the test
reader described in [the protocol guide](docs/protocol.md). Never expose this
in-memory server through a tunnel or reverse proxy.

## What the agent calls

With [stdio MCP](docs/mcp.md), call `publish_artifact` with exactly one
of `html` or `path`. The optional [Slack tool](docs/agentcore.md#tool-contract)
uses the same name with a separate `action` field and a personal session.
The following example is for stdio.

```json
{
  "name": "publish_artifact",
  "arguments": {
    "html": "<main><h1>Review summary</h1><p>Search now uses the product index.</p></main>",
    "expires_at": "2030-06-01T12:00:00Z",
    "on_expire": "delete"
  }
}
```

| Stdio argument | Input | Result |
| --- | --- | --- |
| `html` | A static UTF-8 page up to 512 KiB | A sandboxed page with inline CSS and embedded raster images |
| `path` | An approved MP4 filename up to 100 MiB | A player with byte-range seeking |

The tool returns a viewer URL. The default visibility is `private`. To share
publicly, the deployment must permit public access, the publisher must have a
public grant, the MCP process must opt in and the call must specify
`"visibility": "public"`. Anyone with such a link can copy the content.
Review the material before publishing it.

No deadline is required. Set `expires_at` to a future timestamp in whole
seconds to deny new requests at that instant. The default action at expiry
is `archive`. Use `delete` to discard the stored object during cleanup.
Previously downloaded bytes cannot be recalled.

## Host it on AWS

1. [Configure Cognito](docs/identity.md) for a dedicated viewer origin. A group
   can restrict the audience across all private links.
2. [Review the Terraform plan with local Docker running](docs/infrastructure.md).
   Applying it builds and pushes one Linux arm64 image to private ECR. Two
   on-demand Lambda functions run that digest behind an HTTP API and an hourly
   EventBridge rule. S3 stores the content. Existing installations should read
   the [migration steps](docs/infrastructure.md#upgrading-existing-functions) first.
3. [Connect the MCP process](docs/mcp.md) with an independent publisher token.
4. Run the documented live checks in an authorized environment with synthetic data
   before sharing sensitive material. Local tests do not certify a live deployment.

Video transfer and retained storage can dominate the bill. The hourly sweep
also incurs requests while idle. Read [cost controls and recovery](docs/infrastructure.md#cost-controls)
and [the access and retention model](docs/protocol.md).

## Contributing

Search [GitHub Issues](https://github.com/aws-educate-tw/tpet-artifact-publisher/issues)
before opening a proposal. Follow [the contribution rules](AGENTS.md). Include
only synthetic examples and redacted test evidence.

```sh
cargo fmt --all --check
cargo clippy --locked --all-features --all-targets -- -D warnings
cargo test --locked --all-features
cargo build --locked
uv run scripts/smoke.py
uv run scripts/test_release.py
cargo build --locked --features cloud --bin relaypage
for suite in scripts/test_hermes*.py; do uv run "$suite"; done
```

For a real playback check, install Chrome and FFmpeg with libx264.
Run `uv run --with playwright==1.66.1 scripts/smoke.py --browser`. It generates
a silent test clip locally and checks playback, seeking, iframe isolation,
desktop and mobile layout. It saves a synthetic screenshot to `target/example.png`.
The [infrastructure checks](docs/infrastructure.md#check-the-stack-without-aws-credentials)
use Terraform mock providers.

## Source releases

For a feature or fix, bump the stable package version in `Cargo.toml`, refresh
`Cargo.lock` with Cargo and review both files together. The first release is
`v0.1.0`. Keep the same version for changes that should wait for the next
release. Run `uv run scripts/test_release.py` to check the policy offline.

After both [GitHub reviews](docs/reviews.md), merge through GitHub using a
maintainer account so the push to `main` triggers Validate. Only this repository
publishes automatically. Once the Rust, Terraform and arm64 image checks pass,
a separate job with repository contents write access tags the validated commit
and verifies the GitHub Release. It uses GitHub's source archives. It has no
deployment credentials. Cloud rollout and verification are separate steps.

Publication is serialized. An already published version is skipped. If a run
stops after creating the tag, inspect the tag and rerun the failed job while
the same commit is still on `main`. If `main` advanced, review a version bump
in a new PR. Never move a tag or overwrite an existing release.

## License

[MIT](LICENSE)
