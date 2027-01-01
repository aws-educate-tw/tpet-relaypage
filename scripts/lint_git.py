"""Check branch and Conventional Commit subjects against a GitHub issue."""
import re
import subprocess
import sys

branch, revisions = sys.argv[1:]
match = re.fullmatch(
    r"(?:feature|bugfix|hotfix|refactor|docs|test|chore|ci|build|perf|style|revert)/"
    r"([1-9][0-9]*)-[a-z0-9]+(?:-[a-z0-9]+)*", branch
)
if not match:
    sys.exit("Use a branch such as feature/1-publish-links")
subjects = subprocess.check_output(
    ["git", "log", "--no-merges", "--format=%s", revisions], text=True
)
for subject in subjects.splitlines():
    if not re.fullmatch(
        r"(?:feat|fix|refactor|docs|test|chore|ci|build|perf|style|revert)"
        r"\([a-z0-9-]+\)!?: \S.* \(#" + match[1] + r"\)", subject
    ):
        sys.exit(f"Invalid subject for issue #{match[1]}")
