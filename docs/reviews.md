# Review every proposed merge

Require successful CI and two complete GitHub reviews of the current PR head.
Check the Codex connector's response and the Opus review from GitHub Actions.
Follow the review link to verify the workflow, commit, coverage and findings.
Resolve every blocker before merging. Recheck both reviews after each push.
A skip, reaction, partial review or unavailable reviewer leaves the PR waiting.
These are maintainer instructions. This workflow alone cannot enforce a merge gate.

## Enrollment

Review stays off until the repository owner approves access and usage charges.

1. Add this repository to the existing Codex GitHub App installation and enable
   code review. Use either automatic reviews or one `@codex review` request per
   revision. Check for existing activity before requesting a review.
2. Have an administrator review AWS OIDC trust for the immutable repository ID,
   the `review.yml` workflow on `main`, the `workflow_run` event and STS audience.
   Grant a dedicated role only `bedrock:InvokeModel` for the
   [pinned reviewer's](https://github.com/aws-educate-tw/.github/blob/d9b0af842e82a153622f49cadd98fccfe6db5ab1/delivery/review.py)
   Japan Opus profile and its two target models. Check other OIDC clients before
   changing any subject template. Allow review comments only in the report job.
3. Store the role ARN in the `OPUS_REVIEW_ROLE` Actions secret. Set `OPUS_REGION`
   to the approved region. Enable with the repository variable `RELAYPAGE_OPUS=enabled`.
   Clear the variable and cancel active runs to pause reviews.

The handler runs from the default branch and cannot review its own introduction.
Arrange a separate trusted GitHub Opus review of the bootstrap commit and obtain
Codex's result before merging it. Keep it open if either reviewer is unavailable.

## Coverage and cost

A successful Validate run for a same-repository PR can trigger one billed Bedrock
request for redacted public patches. Only the first attempt of a single
validation run for each head is eligible. Reruns and duplicate validations
cannot trigger a second inference, even if reporting failed. Stop on an
incomplete review and investigate before preparing a new revision. Check for
accidental sensitive content before pushing. Redaction is only a precaution.
The review job never runs code from the PR. A separate job comments on the
reviewed SHA without AWS access. Neither job approves, merges or deploys.

Use at most 10 files, 400 changed lines and 32,000 patch bytes per PR. Split larger
changes. Forks, renames, missing patches and stale or draft PRs require separate
review. Inspect the run summary for findings in the order of the PR files.

## Renaming the repository

The trusted review and release workflows and the release helper use the
same exact repository name. Keep the existing review opt-in variable.
Before a rename, freeze unrelated merges and have both reviewers check a
transition PR that sets all three guards to the destination name. Leave
the package version unchanged. Publication skips the old repository
name after that merge.

Rename the existing repository in place and verify its immutable ID and
main commit. Replace the review role's exact workflow reference and SHA
in one reviewed update. Keep the audience, event and model grants fixed.
Verify both reviewers on the next PR before resuming releases.
