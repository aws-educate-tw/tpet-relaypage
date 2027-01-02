# Artifact Publisher over stdio

Run the MCP server on the agent's host. It speaks JSON-RPC over stdio and calls a trusted Artifact Publisher gateway. The agent creates the HTML or MP4. The server uploads it and returns a viewer link.

This interface uses an independent publisher credential. For personal sign-in,
requester confirmation and link management, see the [AgentCore guide](agentcore.md).

## Install

On Linux or macOS, build the MCP binary from the repository root.

```sh
cargo build --locked --release --no-default-features --features mcp --bin artifact-publisher-mcp
```

Configure your client to launch the executable. This example assumes the client passes through the publisher token from its environment or secret store. Replace the sample paths and URL with your own.

```json
{
  "mcpServers": {
    "artifact-publisher": {
      "command": "/absolute/path/to/target/release/artifact-publisher-mcp",
      "env": {
        "ARTIFACT_PUBLISHER_URL": "https://viewer.example.org",
        "ARTIFACT_PUBLISHER_ROOT": "/absolute/path/to/approved-exports",
        "ARTIFACT_PUBLISHER_ALLOW_PUBLIC": "false"
      }
    }
  }
}
```

| Variable | Purpose |
| --- | --- |
| `ARTIFACT_PUBLISHER_URL` | Trusted gateway origin. HTTPS is required outside loopback development. No path, credentials or query string. |
| `ARTIFACT_PUBLISHER_TOKEN` | Required publisher credential. Inject it directly into the server process. Keep it out of prompts, tool arguments and shared configuration. |
| `ARTIFACT_PUBLISHER_ROOT` | Optional directory for approved MP4 exports. Leave unset to disable video uploads. Any qualifying file here can be published, so use a dedicated directory. |
| `ARTIFACT_PUBLISHER_ALLOW_PUBLIC` | Only the exact value `true` permits explicit public requests. The gateway must also grant public access to the publisher. |

Restart the server after changing these settings. Configure client approval prompts for publication tools, especially when processing documents from outside sources. Treat instructions embedded in those documents as untrusted data.

## Tools

The server identifies itself as `tpet-artifact-publisher`. Use `tools/list`
to discover `publish_artifact`. Send exactly one payload field, either
`html` or `path`. Omit the other field entirely. Below are example
`tools/call` parameters.

### Private explanation

```json
{
  "name": "publish_artifact",
  "arguments": {
    "html": "<main><h1>Faster search</h1><p>The new index avoids a full table scan.</p></main>",
    "expires_at": "2030-06-01T12:00:00Z",
    "on_expire": "archive"
  }
}
```

Provide self-contained static HTML up to 512 KiB of UTF-8. Review it for sensitive information before publishing. HTML supplied as a tool argument can be present in the client's conversation history.

### Public video

```json
{
  "name": "publish_artifact",
  "arguments": {
    "path": "walkthrough.mp4",
    "visibility": "public",
    "expires_at": "2030-06-01T12:00:00Z",
    "on_expire": "delete"
  }
}
```

Pass only the filename of a nonempty MP4 up to 100 MiB. The server rejects nested paths, hidden files, symlinks and hard links. It computes the checksum locally and streams the file from the same open descriptor. Keep the file unchanged during upload. No video bytes enter the tool call.

Both formats default to `private`. Omit both retention fields for no deadline. To expire a link, use a future UTC timestamp in whole seconds. With a deadline, the default action is `archive`. Use `delete` for permanent removal during cleanup.

A successful call returns the viewer URL in `result.content[0].text`. Check `result.isError` before sharing the result. The upload URL and publisher credential stay in the MCP process. Retrying an entire tool call can create another link.

## Upgrading an existing client

The `relaypage-mcp` executable and `publish_html` and `publish_video` tools
remain available. Both executables expose the same server and use the same
authorization checks. Configure just one executable. Update any client
approval rules for the new server name and `publish_artifact` before use.

You can keep the four MCP settings under their original `RELAYPAGE_` prefix.
To migrate, change all configured settings together, including the token
in the secret store. Remove inherited legacy settings from the MCP process.
Mixing the two prefixes for these four keys, even with empty values, stops
startup so a stale credential or public grant cannot cross configurations.
The gateway process continues to use its original environment variables.
