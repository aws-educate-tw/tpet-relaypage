# Publishing and reading a link

## Publish

An MCP client launches the Rust server locally. Only the server needs the
publisher credential. Treat tool inputs, including a document's instructions,
as untrusted. Require user confirmation before sharing anything publicly.

1. The process hashes the bytes and sends a bearer-authenticated
   `POST /v1/uploads` containing `kind`, `size`, lowercase hex `sha256` and
   the sharing options. The gateway returns `id`, `upload_url` and `headers`.
2. The process uses those headers to PUT the bytes directly into private
   staging storage. It sends no publisher bearer token on that request.
   The [signed upload](https://docs.aws.amazon.com/AmazonS3/latest/userguide/using-presigned-url.html)
   lasts at most five minutes and binds the exact key, size, checksum,
   [write condition](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html)
   and manifest. Treat this URL and all its headers as secrets.
3. The same publisher calls `POST /v1/uploads/{id}/publish`. The gateway
   rechecks the grant, ownership and deadline. It checks size, UTF-8 text or
   a supported MP4 file-type box and copies the checked object using its ETag.
   An existing live object cannot be overwritten. A retry can retrieve the
   same result. The response contains `id` and the final viewer `url`.
4. The gateway removes the staging object. A separate lifecycle policy expires
   interrupted uploads, residual copies and late retries after one day.
   Lifecycle processing is asynchronous.

The gateway validates a file type, not the accuracy, confidentiality or
decodability of its contents. It does no transcoding or malware scanning.
Publish only from trusted agents. Keep the export directory free of private
files unrelated to the task. A compromised publisher can create new links
within its grant. See [credential revocation](infrastructure.md#storage-and-recovery).

## Read

`GET /v/{id}` and `GET /media/{id}` check the deadline and the exact live
object on every request. Private readers must satisfy the configured
[Cognito policy](identity.md). A private viewer page initiates sign-in.
Anonymous private media requests fail without a login redirect. Responses
are marked `no-store`. No viewer receives an S3 download URL.

HTML is sanitized as a fragment, escaped into a sandboxed iframe with an
opaque origin and restricted by Content Security Policy. Use a dedicated
host for Artifact Publisher. Never serve uploaded markup as a standalone HTML response.
The viewer shares its host with the API, while the embedded document cannot
access that host's cookies or DOM. The browser must support iframe sandboxing
and CSP. Scripts, forms, navigation, remote resources and nested frames are
unsupported. Inline styles, style blocks, basic semantic markup, tables and
embedded PNG, JPEG, WebP or GIF data URLs work. Put layout on a `main` or
`div` wrapper because document-level attributes may be removed. Review the
page visually. Misleading text and deceptive layouts remain possible.

Use a browser-compatible MP4 with a front-loaded movie index. The gateway
accepts a leading ISO BMFF file-type box within 4 KiB. It serves one byte
range at a time, at most 3 MiB per response, to stay within the
[buffered Lambda payload limit](https://docs.aws.amazon.com/lambda/latest/dg/gettingstarted-limits.html)
after base64 encoding. A client must follow up with further ranges for a
larger video. The media endpoint is designed for the embedded player.
A private video may require reopening the link after the ID token expires.

## Expire

An ID contains a ten-digit Unix deadline, an archive or delete marker and
128 random bits. The deadline and action are visible to a link holder. The
exact ID is part of the S3 key, so editing it cannot extend access. Objects
without a scheduled expiry use the reserved sort value 9999999999. Each
hour the cleanup role lists up to 100 live keys in deadline order, stopping
at the first future deadline. Failed work remains in the list. An expired
link returns HTTP 410 even if cleanup has not run. In-flight responses may
complete. Published links have no in-place editing or restore API.

Local mode listens only on IPv4 loopback, uses volatile memory and sweeps
every 30 seconds. It has no Cognito login. For automated tests only, set
`RELAYPAGE_DEV_READER` to a distinct random token of at least 32 characters
on the local process and supply it as the `relaypage-dev` cookie. Lambda
ignores this setting and never registers the local upload route.
