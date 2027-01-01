# Operating Relaypage on AWS

The stack uses one HTTP API, two on-demand arm64 Lambda functions, one private S3 bucket and an hourly EventBridge rule. Both functions use the same executable. The gateway handles HTTP requests, including authorization for every new video range. The retention function runs with a separate role and has no HTTP route. The stack expects an existing [Cognito user pool and dedicated public app client](identity.md).

## Check the stack without AWS credentials

Use Terraform 1.16.0. The checked-in lock file pins the AWS provider. Initialization downloads the provider from the registry. Tests use a mock provider, plan-only runs and a local placeholder for the Lambda zip.

```sh
terraform -chdir=terraform fmt -check -recursive
terraform -chdir=terraform init -backend=false -lockfile=readonly
terraform -chdir=terraform validate
terraform -chdir=terraform test
```

## Package the Rust functions

Use the following from the repository root with Rust 1.97 and a disposable
Python virtual environment. The build uses Zig to cross-compile a static
Linux arm64 executable for the Lambda custom runtime. It creates a local
`bootstrap.zip` and never uploads it.

```sh
rustup target add aarch64-unknown-linux-musl
python3 -m pip install cargo-zigbuild==0.25.1 ziglang==0.14.1
scripts/package.sh
```

## Prepare a deployment

1. Build the cloud gateway for Linux arm64 with the `cloud` feature. Put the executable named `bootstrap` at the root of `bootstrap.zip` in the repository root. Override `lambda_zip` for another path relative to `terraform/`.
2. Create an independent, high-entropy token for each trusted publisher, using at least 32 random bytes. Store each token in the corresponding [agent's secret store](mcp.md). The private Terraform input takes only the lowercase SHA-256 hex digest of the exact token string, with no trailing newline. For an already injected token, compute the digest with `printf '%s' "$RELAYPAGE_TOKEN" | openssl dgst -sha256` in a private shell with tracing disabled.
3. Prepare a private variables file outside the repository. Replace the fictional values below. Add entries to `publishers` using the form `"<digest>" = false` for private-only access. Set a grant to `true` only for publishers approved to share publicly. Up to 32 entries are supported to keep the configuration within [Lambda's environment size limit](https://docs.aws.amazon.com/lambda/latest/dg/configuration-envvars.html). Keep the group restriction when the pool allows outside users to register.
4. Use separate protected state for each environment. The default local backend writes sensitive data to disk. Keep state, plans, inputs and diagnostic logs private. Use a protected, encrypted backend with locking for shared deployments.

```hcl
aws_region     = "us-west-2"
environment    = "test"
issuer         = "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_Example"
cognito_domain = "https://login.example.org"
client_id      = "exampleclient"
group          = "readers"
publishers     = {}
public_enabled = false
```

Verify the target account and Region with the deployment identity. Review the saved plan before any authorized apply. From the repository root, with `PRIVATE_DIR` set to an absolute protected directory, use the following commands.

```sh
aws sts get-caller-identity
terraform -chdir=terraform init -lockfile=readonly
terraform -chdir=terraform plan -var-file="$PRIVATE_DIR/relaypage.tfvars" -out="$PRIVATE_DIR/relaypage.tfplan"
terraform -chdir=terraform show "$PRIVATE_DIR/relaypage.tfplan"
```

Check the artifact hash, five default tags, IAM permissions, retention rules, target Region and any replacements or deletions. Apply only the approved plan using `terraform -chdir=terraform apply "$PRIVATE_DIR/relaypage.tfplan"`. Register the exact `callback_url` output with the dedicated app client. Use the `url` output as the MCP gateway origin. The stack does not edit Cognito.

## Storage and recovery

| Prefix | Access and retention |
| --- | --- |
| `stage/` | The agent uploads with a short-lived signed PUT. The gateway can inspect and remove staged objects. Lifecycle expiration after one day handles abandoned data. |
| `live/` | The gateway publishes and reads. The cleanup role can list, read and delete. Every new viewer request is subject to expiry even during a cleanup outage. |
| `archive/` | The cleanup role writes a copy before removing the live object. Neither Lambda can read archived bytes. An authorized operator can retrieve and review a copy and publish it under a new ID. |

The gateway has [bucket listing permission for missing-object responses](https://docs.aws.amazon.com/AmazonS3/latest/API/API_HeadObject.html), so it can enumerate object keys. Restrict the bucket to this application. Public access is blocked, ACLs are disabled and transport requires TLS. The bucket uses SSE-S3 and remains unversioned so deletion removes the object permanently. Enabling versioning, replication or backups changes that guarantee.

Archives use S3 Standard and remain until manually deleted by default. Set `archive_retention_days = 30` to opt into expiration 30 days after the archive copy. A shorter policy also affects existing copies. [Lifecycle removal is asynchronous](https://docs.aws.amazon.com/AmazonS3/latest/userguide/lifecycle-expire-general-considerations.html). The bucket refuses forced emptying on destroy. Before retiring the stack, remove the callback registration and decide how to retain or dispose of remaining objects.

- **Cleanup failure.** Check the cleanup function's Errors, Duration and Throttles, plus EventBridge FailedInvocations. Each run inspects up to 100 oldest live keys. An incomplete retirement leaves the expired live key for retry. Correct the permissions or service problem, then let the next run retry. For an authorized backlog drain, invoke the `cleanup_function` output with an empty JSON object, one run at a time. Check that the oldest due keys advance. A persistent error or more than 100 expirations per hour can delay physical removal. Already delivered bytes cannot be recalled.
- **Publisher revocation.** Remove the digest, apply the reviewed update and verify that fresh upload and publish requests fail. A previously issued upload ticket may still stage bytes until it expires. Removing a publisher leaves existing links intact.
- **Emergency public pause.** Set `public_enabled = false`, review and apply the configuration, then verify denial on an existing public link and a new public publish. This switch affects every public link. Re-enabling it can expose previously published, unexpired links again. Resolve unwanted publications before restoring access.
- **Code rollback.** Rebuild a known-good revision, plan with that zip and the current access and retention settings, then review before applying. Verify both functions. A code rollback cannot recover deleted data.

### Take down one link

Use an authorized storage operator role. The two runtime roles cannot perform
this procedure. The bucket is unversioned. Removing the live object is
irreversible unless a separate copy exists.

1. Confirm the account, Region, environment and bucket against the approved
   deployment. Extract only the 43-character ID after `/v/` in the reported URL.
   Keep it in a private shell. Verify the exact live key and owner with the
   publisher. Never run a recursive prefix deletion.
2. If the publisher credential is suspect, revoke it first. For an urgent
   public incident, pause public access while investigating. A recently
   issued staging grant can outlive the original upload. Confirm any
   outstanding upload and publication requests have finished.
3. If policy requires preservation, copy the exact object to the restricted
   archive prefix and verify the copy before removal. Skip preservation if
   deletion is required. An early manual removal bypasses scheduled archival.
4. With the approved bucket and ID in `BUCKET` and `ID`, an operator can
   remove the two exact keys below. Keep command output private.

```bash
[[ "$ID" =~ ^[0-9]{10}[ad][a-f0-9]{32}$ ]] || exit 1
aws s3api head-object --bucket "$BUCKET" --key "live/$ID" --query ContentLength
# After confirming the object and any required preservation
aws s3api delete-object --bucket "$BUCKET" --key "stage/$ID"
aws s3api delete-object --bucket "$BUCKET" --key "live/$ID"
```

Check that both keys are absent and that a previously authorized reader
gets 404 or 410 on the viewer and media paths. Repeat after the maximum
five-minute upload window and any in-flight transfers. Check separately
for existing archive copies if the request requires complete erasure.
Existing downloads cannot be recalled. To restore an approved archive,
review the content and publish it under a new link.

## Cost controls

There is no provisioned concurrency, dedicated server, NAT gateway or required custom domain. With no viewers or uploads, a 30-day month still has about 720 scheduled cleanup invocations and S3 list requests, plus retained storage and logs. Track the following billing units for the target Region.

| Service | Budget inputs |
| --- | --- |
| [API Gateway](https://aws.amazon.com/api-gateway/pricing/) and [Lambda](https://aws.amazon.com/lambda/pricing/) | HTTP requests, transfer out, invocation count and duration at 512 MiB. Seeks and replays increase requests. |
| [S3](https://aws.amazon.com/s3/pricing/) | Stored GB-months across all three prefixes, PUT, COPY, LIST, HEAD and range GET requests. |
| [Cognito](https://aws.amazon.com/cognito/pricing/) | Monthly active readers, federation and any configured messaging features. |
| [EventBridge](https://aws.amazon.com/eventbridge/pricing/) and [CloudWatch](https://aws.amazon.com/cloudwatch/pricing/) | Schedule activity, retries and log ingestion. Function logs have seven-day retention. API access logs are disabled. |

For example, 10,000 complete plays of a 50 MiB video transfer about **488 GiB** before replays and protocol overhead. Multiply by applicable regional transfer rates and add request, storage and compute charges. Each video response carries up to 3 MiB, so a complete 100 MiB play needs at least 34 media GETs.

All public and private videos share the `GET /media/{id}` throttle of 4 requests per second with burst 40. This allows a single full-size video to buffer rapidly under light load. Other requests, including page views, sign-in and media HEAD requests, use the default target of 10 per second with burst 20. Adjust `media_throttle = { rate = 4, burst = 40 }` in private Terraform inputs after checking transfer costs, HTTP 429 responses and playback under expected concurrency. Both routes still share Lambda capacity and the account's regional API Gateway quotas. [Throttles are best effort](https://docs.aws.amazon.com/apigateway/latest/developerguide/http-api-throttling.html). There is no per-publisher quota or hard spending cap. Configure budget alerts before enabling public sharing.

## Live acceptance in a separately authorized environment

Use synthetic content. Report the revision, UTC test window, status codes and pass or fail outcomes only.

- Check [Cognito login and denial cases](identity.md) and verify public access with a clean browser profile. Verify private HTML isolation and MP4 seeking in a browser.
- Verify an explicitly denied publisher cannot publish publicly. Verify an incomplete upload has no viewer content. Confirm anonymous object reads fail for all three prefixes.
- Publish short-lived archive and delete examples. At the deadline, check a fresh viewer request and a new range request before the next scheduled run. Both must deny access. After cleanup, verify only the archive example has retained bytes. Repeat cleanup and verify the same result.
- Test the public pause, token revocation and restoration procedures. Check function logs for unexpected sensitive data and record any gaps separately from local test results.
