# Private links with Amazon Cognito

A private link admits readers of one configured user pool. An optional group narrows access across **all** private links. A reader who meets this policy can open any private link they obtain. Use a restricted group if the pool allows self-registration or includes users outside the intended audience. Publisher credentials grant no reader access.

## Configure a dedicated app client

1. In the existing pool, configure a public app client without a client secret. Enable only the [authorization code grant](https://docs.aws.amazon.com/cognito/latest/developerguide/authorization-endpoint.html) and the required identity providers. Enable the `openid` scope. Minimize readable attributes and set a short ID-token lifetime, such as 5–15 minutes.
2. Supply the following configuration privately. The Terraform stack uses an existing app client and leaves the pool and other applications unchanged.
3. After an authorized deployment, register the exact `callback_url` Terraform output with the app client. This is the HTTPS viewer origin plus `/callback`. Use a dedicated origin and remove obsolete callback URLs before retiring it.

| Terraform | Environment | Value |
| --- | --- | --- |
| `issuer` | `RELAYPAGE_ISSUER` | Exact pool issuer, including the pool ID |
| `cognito_domain` | `RELAYPAGE_COGNITO_DOMAIN` | Managed login origin such as `https://login.example.org` |
| `client_id` | `RELAYPAGE_CLIENT_ID` | Public app client ID |
| `group` | `RELAYPAGE_GROUP` | Exact, case-sensitive group name. Empty permits all authenticated pool members |
| Generated `url` | `RELAYPAGE_URL` | HTTPS viewer origin |

## Session behavior

The gateway uses PKCE with S256. A host-only cookie holds the state, nonce, verifier and local destination for five minutes. Finish one sign-in at a time in each browser. The callback exchanges the code with [Cognito](https://docs.aws.amazon.com/cognito/latest/developerguide/token-endpoint.html) and checks the nonce before redirecting to the original viewer path. A new sign-in replaces an unfinished attempt.

The browser stores the signed ID token in a `Secure`, `HttpOnly`, `SameSite=Lax`, host-only cookie. Access and refresh tokens are discarded. Limit ID tokens to 3,800 bytes. Every private request checks the [signature and claims](https://docs.aws.amazon.com/cognito/latest/developerguide/amazon-cognito-user-pools-using-tokens-verifying-a-jwt.html), including issuer, client, expiration and any required group. Each process caches issuer signing keys for 15 minutes and limits refresh attempts to once per 30 seconds. A missing provider, rejected token or key-fetch failure denies access.

Group changes and user revocation can take until [ID-token expiry](https://docs.aws.amazon.com/cognito/latest/developerguide/amazon-cognito-user-pools-using-the-id-token.html) to affect an existing cookie. Cognito managed login may still have its own session and allow sign-in without prompting again. To end a session on a shared device, clear the viewer cookies and sign out of Cognito and any federated provider.

## Diagnose callback failures

The gateway emits one `viewer_callback_denied` event with a fixed reason per rejected callback. The client receives the same generic denial in every case. Existing gateway log retention and ingestion charges apply. No additional permissions are needed.

- Check the browser flow and callback origin for missing, invalid or expired flow, state or parameter errors. Start again from the original link.
- For exchange failures, check endpoint reachability and the public client configuration. For key or token failures, verify the issuer, audience, signing key availability, claims and expiry.
- For `MissingGroup`, check that the intended reader belongs to the configured group. Keep the restriction enabled.

Roll back to the previous reviewed image to remove these diagnostics. Never log error objects, callback parameters or identity data.

## Verify in a test environment

- Use synthetic content. An anonymous private-link request should redirect to the configured login origin without returning page text, the link ID in the redirect URL, or media bytes.
- Complete sign-in with an allowed reader and verify the original link opens. Try another reader outside the group in a separate browser profile and expect HTTP 403.
- After removing a test reader from the group, wait for token expiry and verify denial on fresh sign-in. Confirm anonymous public links still open.
- Keep codes, tokens, cookies, private URLs, and raw browser or network captures out of logs and issues. Report only sanitized status codes and outcomes.
