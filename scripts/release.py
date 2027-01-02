"""Publish a source release for one validated main commit."""

import json
import os
from pathlib import Path
import re
import subprocess
import tomllib


REPOSITORY = "aws-educate-tw/tpet-artifact-publisher"
VERSION = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def package_tag():
    package = tomllib.loads(Path("Cargo.toml").read_text())["package"]
    packages = tomllib.loads(Path("Cargo.lock").read_text())["package"]
    versions = [
        p["version"]
        for p in packages
        if p["name"] == package["name"] and "source" not in p
    ]
    tag = "v" + package["version"]
    if not VERSION.fullmatch(tag) or versions != [package["version"]]:
        raise ValueError("Expected one stable package version matching Cargo.lock")
    return tag


def github(path, payload=None, *, paginate=False):
    args = ["gh", "api", f"repos/{REPOSITORY}/{path}"]
    data = None
    if paginate:
        args += ["--paginate", "--slurp"]
    if payload is not None:
        args += ["--method", "POST", "--input", "-"]
        data = json.dumps(payload).encode()
    return json.loads(subprocess.check_output(args, input=data))


def publish(sha, tag):
    if not re.fullmatch("[0-9a-f]{40}", sha) or not VERSION.fullmatch(tag):
        raise ValueError("Invalid revision or version")
    ref = f"refs/tags/{tag}"

    def current():
        return github("git/ref/heads/main")["object"]["sha"] == sha

    def target():
        refs = github(f"git/matching-refs/tags/{tag}")
        return next((r["object"]["sha"] for r in refs if r["ref"] == ref), None)

    if not current():
        print("A newer main commit superseded this build.")
        return
    pages = github("releases?per_page=100", paginate=True)
    published = []
    for page in pages:
        for previous in page:
            stable = not previous["draft"] and not previous["prerelease"]
            if previous["tag_name"] == tag:
                if not stable or not target():
                    raise RuntimeError("Incomplete release needs maintainer review")
                print(tag, "already published.")
                return
            if stable and (match := VERSION.fullmatch(previous["tag_name"])):
                published.append(tuple(map(int, match.groups())))
    if published and tuple(map(int, tag[1:].split("."))) < max(published):
        raise RuntimeError("Version would roll back an existing release")

    existing = target()
    if existing is None:
        if not current():
            return
        github("git/refs", {"ref": ref, "sha": sha})
    if target() != sha:
        raise RuntimeError("Tag does not point to this commit. Never move it.")
    if not current():
        raise RuntimeError("Main moved before publication. Inspect the pending tag.")

    github(
        "releases",
        {
            "tag_name": tag,
            "target_commitish": sha,
            "name": f"Artifact Publisher {tag}",
            "body": (
                "Source for the Rust MCP publisher, HTML and MP4 gateway, "
                "and Terraform configuration. See the README for setup. "
                "Cloud deployment and live acceptance are tracked separately."
            ),
        },
    )
    release = github(f"releases/tags/{tag}")
    if (
        release["tag_name"] != tag
        or release["draft"]
        or release["prerelease"]
        or target() != sha
    ):
        raise RuntimeError("Could not verify publication")
    print(tag, "published and verified.")


def main():
    if (
        os.environ["GITHUB_EVENT_NAME"] != "push"
        or os.environ["GITHUB_REF"] != "refs/heads/main"
        or os.environ["GITHUB_REPOSITORY"] != REPOSITORY
    ):
        raise SystemExit("Release requires a main push in the source repository")
    publish(os.environ["GITHUB_SHA"], package_tag())


if __name__ == "__main__":
    main()
