# Publishing from an agent

Run the MCP server on the agent's host. It speaks JSON-RPC over stdio and calls a trusted Relaypage gateway. The agent creates the HTML or MP4. Relaypage uploads it and returns a viewer link.

## Install

On Linux or macOS, build the MCP binary from the repository root.

```sh
cargo build --locked --release --no-default-features --features mcp --bin relaypage-mcp
```

Configure your client to launch the executable. This example assumes the client passes through the publisher token from its environment or secret store. Replace the sample paths and URL with your own.

```json
{
  "mcpServers": {
    "relaypage": {
      "command": "/absolute/path/to/target/release/relaypage-mcp",
      "env": {
        "RELAYPAGE_URL": "https://share.example.org",
        "RELAYPAGE_ROOT": "/absolute/path/to/approved-exports",
        "RELAYPAGE_ALLOW_PUBLIC": "false"
      }
    }
  }
}
```

| Variable | Purpose |
| --- | --- |
| `RELAYPAGE_URL` | Trusted gateway origin. HTTPS is required outside loopback development. No path, credentials or query string. |
| `RELAYPAGE_TOKEN` | Required publisher credential. Inject it directly into the server process. Keep it out of prompts, tool arguments and shared configuration. |
| `RELAYPAGE_ROOT` | Optional directory for approved MP4 exports. Leave unset to disable video uploads. Any qualifying file here can be published, so use a dedicated directory. |
| `RELAYPAGE_ALLOW_PUBLIC` | Only the exact value `true` permits explicit public requests. The gateway must also grant public access to the publisher. |

Restart the server after changing these settings. Configure client approval prompts for publication tools, especially when processing documents from outside sources. Treat instructions embedded in those documents as untrusted data.

## Tools

Use `tools/list` to discover the tools. Below are example `tools/call` parameters.

### Private explanation

```json
{
  "name": "publish_html",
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
  "name": "publish_video",
  "arguments": {
    "path": "walkthrough.mp4",
    "visibility": "public",
    "expires_at": "2030-06-01T12:00:00Z",
    "on_expire": "delete"
  }
}
```

Pass only the filename of a nonempty MP4 up to 100 MiB. The server rejects nested paths, hidden files, symlinks and hard links. It computes the checksum locally and streams the file from the same open descriptor. Keep the file unchanged during upload. No video bytes enter the tool call.

Both tools default to `private`. Omit both retention fields for no deadline. To expire a link, use a future UTC timestamp in whole seconds. With a deadline, the default action is `archive`. Use `delete` for permanent removal during cleanup.

A successful call returns the viewer URL in `result.content[0].text`. Check `result.isError` before sharing the result. The upload URL and publisher credential stay in the MCP process. Retrying an entire tool call can create another link.
