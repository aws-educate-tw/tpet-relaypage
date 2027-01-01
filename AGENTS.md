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
