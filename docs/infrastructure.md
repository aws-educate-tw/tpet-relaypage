# Operating Artifact Publisher on AWS

## Upgrading from Relaypage

Keep your backend, environment, hostname, callbacks and existing resource
names. The repository and ownership tags change. The `relaypage` resource
prefix, Lambda executable, gateway environment variables, edge header,
cookies and reserved `Relaypage` target remain stable. Do not rename state
entries or create a new target. Check for in-place tag and image updates,
then verify the old URLs, sign-in redirects and expiration behavior. Stop
if a plan would replace any deployed AWS resource.

## Base stack

The base stack uses one HTTP API, two on-demand arm64 Lambda functions, one private S3 bucket and an hourly EventBridge rule. Both functions use the same executable. The gateway handles HTTP requests, including authorization for every new video range. The retention function runs with a separate role and has no HTTP route. The stack expects an existing [Cognito user pool and dedicated public app client](identity.md).

## Optional managed catalog

Set `agentcore` in private tfvars only for an existing member-only Gateway.
Match the viewer group to the Gateway. This restricts old private links too.
A non-null object provisions two on-demand DynamoDB tables and a third arm64
Lambda. Stage with `enabled = false` to block invocations at zero concurrency.
Keep the seed on the host. Verify all image digests, tables and indexes
before enabling on-demand invocations. Test with synthetic links.

The viewer can read catalog items. Cleanup can read and update them and query
the due index. The tools role can publish to S3, remove staging objects,
read and write catalog items, scan for administrator lists, query the owner
index and insert single-use receipts. It cannot delete live objects.
Restrict catalog access and backups. Records include personal identifiers,
origin references, title, digest, deadlines and change history.

Budget for receipt writes, catalog and index writes, storage, owner queries,
administrator scans, consistent reads per managed page or range, hourly due
queries, Lambda requests and duration, Gateway calls and logs. Receipts have
a ten-minute TTL. Retired metadata is hidden after 180 days and scheduled
for TTL deletion. DynamoDB removes expired items asynchronously. S3 archive
retention is separate. Monitor failed cleanup runs and the due backlog.

To suspend the integration, stop host calls, keep `agentcore` populated and
set `enabled = false`. Review the plan for unchanged tables and viewer group.
**Removing the object or setting it to null requests table destruction**
and detaches catalog access. Deletion protection alone cannot prevent partial
changes. Preserve permissions and restore a compatible image with the same
catalog. Verify revoked links stay blocked and cleanup resumes before enabling.

### Register an existing AgentCore Gateway

Use a Gateway in the same account and region. Verify its invocation role,
enforced policy engine, JWT issuer, required scopes, client and member claim
before enabling the target. Confirm the role trusts only the intended
Gateway and has no unrelated invocation grant. Check for overlapping
permits. Do not expose a new target on a default-allow Gateway. Keep
`Relaypage` reserved for the trusted host. Exclude tool arguments and
responses from request logging and traces.

After staging, set `agentcore.enabled = true` in private tfvars and review a
new plan. Expect the tools Lambda to return to unreserved concurrency.
Only the configured Gateway role gains invocation of the dedicated function.
The target accepts signed envelopes. Conditional permits precede guards
so strict service validation sees an allowed case for each action. Cedar
guards and permits bind calls to the configured OAuth client and subject
and restrict the global list to administrators. With no administrators the
target omits the global listing tool and its policies. Lambda checks signatures,
freshness, ownership and publication grants independently.

Verify each target and policy is active and test an authorized call through
the host. Confirm cross-member and unauthenticated requests are denied.
Monitor Gateway requests, policy evaluation, logs and Lambda usage. On
failure stop host calls and review a disabled plan. It should remove only
this integration's permits, guards, target and dedicated invocation grant,
and throttle the tools function to zero while preserving the catalog.

## Check the stack without AWS credentials

Use Terraform 1.17.3. The checked-in lock file pins the providers. Initialization downloads providers and the Lambda module. Plan-only tests use mocked AWS and Docker providers.

```sh
terraform -chdir=terraform fmt -check -recursive
terraform -chdir=terraform init -backend=false -lockfile=readonly
terraform -chdir=terraform validate
terraform -chdir=terraform test
```

## Optional custom domain

By default the viewer and MCP publisher use the generated HTTP API endpoint.
To use your own hostname, copy [the example](../terraform/domain.tfvars.example)
into your private deployment tfvars. Use the same file for each plan. Never
commit your real hostname, zone or certificate ARN.

1. Choose a dedicated hostname and an issued [ACM certificate in us-east-1](https://docs.aws.amazon.com/AmazonCloudFront/latest/DeveloperGuide/cnames-and-https-requirements.html)
   that covers it. Keep its validation records for renewal. Use your own
   certificate lifecycle and DNS account.
2. Set `stage_custom_domain = true` for the first authorized apply. Terraform
   creates a CloudFront distribution while the original links stay active.
   Supply `route53_zone_name` to create A and AAAA aliases in an existing public
   zone without overwriting records. For external DNS, omit it and point a
   subdomain CNAME at the `cloudfront_domain_name` output. Check DNS and TLS.
3. Add `https://share.example.org/callback` with your actual hostname to the
   dedicated Cognito app client. Keep the previous callback during transition.
   Complete any runtime migration separately before switching viewer hosts.
4. Pause publishers, set `stage_custom_domain = false` and review the new plan.
   After an authorized apply, set the MCP origin to the `url` output and
   restart the client. Use `ARTIFACT_PUBLISHER_URL` or keep `RELAYPAGE_URL`
   for a [legacy configuration](mcp.md#upgrading-an-existing-client). Migrate
   all configured MCP settings together. A mismatched client can report
   failure after publication. Test new links, old links and login before
   resuming publishers.

Old viewer links redirect to the configured hostname before sign-in. The
host-only cookie and callback must share that origin. Reopen the original
link if a login was in progress during cutover. The forwarding marker selects
the redirect behavior only. The gateway still verifies every request.
The distribution forwards cookies, query strings and authorization to the
HTTP API. Shared caching is disabled, including error caching. Account for
[CloudFront requests and transfer](https://aws.amazon.com/cloudfront/pricing/pay-as-you-go/)
and applicable DNS charges. The private bucket remains inaccessible to viewers.

To roll back, pause publishers, restore staging mode and switch the MCP clients
back to the previous endpoint. Retain both callbacks and verify existing links
before removing any DNS records. Keep the custom hostname under your control
for the lifetime of any links you shared.

## Build with Docker during apply

Use a clean, reviewed checkout with Docker Engine and Buildx running locally.
Prefer a native arm64 builder. Other hosts need working Linux ARM emulation.
Check `docker buildx inspect --bootstrap` for `linux/arm64`. The runtime image
contains the Rust executable and CA certificates. The container runs as a
non-root user. CI uses the Lambda runtime interface emulator without AWS access.

The [Docker provider](https://registry.terraform.io/providers/kreuzwerker/docker/4.7.0/docs/resources/image)
builds one Linux arm64 image when the Dockerfile, context rules, Rust manifests,
lockfile or included source files change. Terraform pushes it to a private
immutable ECR repository in the deployment Region. Each release gets a fresh
tag, even on a source revert. Both [Lambda modules](https://registry.terraform.io/modules/terraform-aws-modules/lambda/aws/8.13.4)
use the registry digest. The deployer needs ECR authorization and image upload
access. An [ephemeral ECR token](https://registry.terraform.io/providers/hashicorp/aws/latest/docs/ephemeral-resources/ecr_authorization_token)
keeps Docker credentials out of state and saved plans.

Use the same checkout, path and Docker context for plan and apply. Pin the
reviewed commit and check for untracked or ignored files in the build inputs.
Terraform reads the context at apply time. Discard a plan if any input changes.
The new digest becomes known after the push. Verify that all deployed functions report
the same `Code.ResolvedImageUri` and the expected architecture. Keep this
evidence private. A second plan with the same inputs and local image should be empty.

### Upgrading existing functions

AWS [requires new functions when changing package type](https://docs.aws.amazon.com/lambda/latest/dg/images-create.html).
The image functions have distinct names. For a first migration, retain the old
function definitions and their original artifact in a private deployment overlay.
Keep the old permission resources at their original addresses alongside the new pair.
During staging, override only the integration URI and the schedule target ARN
to keep traffic on the old pair. Verify the saved plan preserves the existing
API, bucket, login callback, roles and old functions. Stop on unexpected deletes.

Test the new pair directly with synthetic events. Review a second plan that
removes the two routing overrides. Verify the same viewer links, login flow
and exactly one cleanup target. Rehearse switching back by restoring the
overrides. Retire old functions only in a separately approved cleanup after
acceptance. Keep private deployment inputs outside the Docker context.

### Runtime choices

The [Lambda Web Functions runtime list](https://docs.aws.amazon.com/lambda/latest/dg/web-functions-runtimes.html)
does not include Rust. Event Functions support this image and preserve the
HTTP API. [HTTP APIs](https://docs.aws.amazon.com/apigateway/latest/developerguide/http-api-vs-rest.html)
buffer responses. Each MP4 range still gets a fresh access and expiry check.
Measure cold starts before enabling [SnapStart](https://docs.aws.amazon.com/lambda/latest/dg/snapstart.html).
Budget for cache and restore charges and verify snapshot-safe initialization.
A [customer-managed runtime](https://aws.amazon.com/about-aws/whats-new/2026/11/aws-lambda-customer-managed-runtimes/)
is useful for a fleet with shared runtime updates. Here both functions run the same binary.

## Prepare a deployment

1. Start Docker and verify the clean source revision and intended AWS Region. Use an isolated working directory for each environment.
2. Create an independent, high-entropy token for each trusted publisher, using at least 32 random bytes. Store each token in the corresponding [agent's secret store](mcp.md). The private Terraform input takes only the lowercase SHA-256 hex digest of the exact token string, with no trailing newline. In a private shell with tracing disabled, check the injected value before hashing it. For the current MCP configuration, use `(set -eu && test -n "$ARTIFACT_PUBLISHER_TOKEN" && printf '%s' "$ARTIFACT_PUBLISHER_TOKEN" | openssl dgst -sha256)`. Use `RELAYPAGE_TOKEN` instead if the entire client configuration still uses the old prefix.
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
terraform -chdir=terraform plan -var-file="$PRIVATE_DIR/artifact-publisher.tfvars" -out="$PRIVATE_DIR/artifact-publisher.tfplan"
terraform -chdir=terraform show "$PRIVATE_DIR/artifact-publisher.tfplan"
```

Check the build inputs and source hash, five default tags, IAM permissions, retention rules, target Region and any replacements or deletions. Apply only the approved plan using `terraform -chdir=terraform apply "$PRIVATE_DIR/artifact-publisher.tfplan"`. Register the exact `callback_url` output with the dedicated app client. Use the `url` output as the MCP gateway origin. The stack does not edit Cognito.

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
- **Code rollback.** Restore a known-good source revision, preserve the current access and retention settings and review the new build and routing plan. Keep the previous digest available in ECR for a direct rollback via a reviewed Terraform image URI override. Verify all deployed functions. A code rollback cannot recover deleted data.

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
| [ECR](https://aws.amazon.com/ecr/pricing/) | Stored image layers and applicable scan charges. Retain deployed and rollback digests. Remove obsolete images only after checking all consumers. |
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
