# Working agreements

- Use GitHub Issues exclusively. Check open and closed issues before filing one.
  Link each pull request to its issue and describe observable results and evidence.
- Use English. Keep examples fictional. Keep endpoints, identifiers, secrets,
  logs, state and plans out of commits and public discussions.
- Name branches like `feature/1-publish-links`. Use Conventional Commits with
  a scope and issue number, for example `feat(viewer): serve byte ranges (#1)`.
- Keep private sharing the default. Treat every upload as untrusted.
  Document changes to permissions, retention, cloud costs and recovery.
- Keep infrastructure serverless and usage-based. Group Terraform by AWS service.
  Review a saved plan before applying. Never deploy from a contributor workflow.
- Run local checks before pushing. Distinguish local results from live evidence.
  A pull request does not authorize deployment or changes to identity settings.

## Development and review

- Prefer Rust for the gateway and the MCP server. Run helper scripts through
  `uv run`. Use recent stable releases, check upstream support before upgrading,
  commit dependency locks and pin CI actions to reviewed commit hashes.
- Agree on scope, observable outcomes and verification with the project owner
  and designated review partner. Record only public-safe decisions on GitHub.
  Use GitHub Issues for all work, including infrastructure and release checks.
- Validate the proposed Conventional Commit subject before committing. Before
  pushing, run `uv run scripts/lint_git.py "$(git branch --show-current)" origin/main..HEAD`
  and the relevant checks in the README.
- Wait for both GitHub reviewers, Claude Opus and Codex, on the latest commit
  before every merge. Require successful CI, full coverage and resolution of
  findings. A reaction, a skipped review or a local review cannot satisfy this
  requirement. Recheck after every push. See [review setup](docs/reviews.md).
- Ask the owner before enabling an app, expanding permissions or turning on
  paid integrations. Never let a reviewer merge, deploy or execute PR code.

## AWS delivery

- Check current AWS feature support, regional availability, auth boundaries and
  idle costs. Prefer on-demand serverless services and arm64. Document a concrete
  compatibility or measured performance reason before using x86_64.
- Use the Terraform AWS Lambda module for container functions. A normal
  `terraform apply` must build with the local Docker provider and push to
  private ECR. Use a single Linux architecture, rebuild on input changes and
  deploy by digest. Keep secrets and state out of the build context. Avoid a
  separate packaging script, shell provisioners and manual push steps.
- Verify caller and Region. Review the saved plan, tags, replacements, IAM,
  costs and rollback before an authorized apply. Preserve existing viewer URLs,
  Cognito callbacks and stored content. Isolate cleanup permissions.
- Use synthetic pages and media. Test both visibility modes, seeking, expiry,
  archive and deletion. Keep login checks with the authorized reader. Record
  any unverified steps and never request passwords, cookies or login codes.

## Agent skills

Follow the working agreements above when using engineering skills.

- Before you create, read or change an issue or PR, read
  [the issue tracker guide](docs/agents/issue-tracker.md).
- Before you apply a triage label, read
  [the label mapping](docs/agents/triage-labels.md).
- Before you name a domain concept, read
  [the domain guide](docs/agents/domain.md).
