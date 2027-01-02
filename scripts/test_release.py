"""Exercise the release policy with in-memory GitHub responses only."""

from pathlib import Path
import unittest
from unittest.mock import patch

import release


SHA = "a" * 40
OTHER = "b" * 40
TAG = "v0.1.0"
REF = f"refs/tags/{TAG}"


class Publication(unittest.TestCase):
    def setUp(self):
        self.main = SHA
        self.tag = None
        self.record = None
        self.writes = []
        self.enterContext(patch.object(release, "github", self.api))
        self.enterContext(patch("builtins.print"))

    def api(self, path, payload=None, *, paginate=False):
        if payload is not None:
            self.writes.append(path)
        if path == "git/ref/heads/main":
            return {"object": {"sha": self.main}}
        if path == "releases?per_page=100":
            self.assertTrue(paginate)
            return [[], [self.record] if self.record else []]
        if path == f"git/matching-refs/tags/{TAG}":
            refs = [{"ref": REF + "0", "object": {"sha": OTHER}}]
            if self.tag:
                refs.append({"ref": REF, "object": {"sha": self.tag}})
            return refs
        if path == "git/refs":
            self.assertIsNone(self.tag)
            self.assertEqual(payload, {"ref": REF, "sha": SHA})
            self.tag = SHA
            return {}
        if path == "releases":
            self.assertIsNone(self.record)
            self.assertEqual(payload["target_commitish"], SHA)
            self.assertEqual(payload["tag_name"], TAG)
            self.assertEqual(payload["name"], f"Artifact Publisher {TAG}")
            self.assertEqual(self.tag, SHA)
            self.record = {"tag_name": TAG, "draft": False, "prerelease": False}
            return self.record
        if path == f"releases/tags/{TAG}":
            return self.record
        self.fail("Unexpected API request")

    def test_publish_once_and_skip_same_version_on_new_main(self):
        release.publish(SHA, TAG)
        release.publish(SHA, TAG)
        self.main = OTHER
        release.publish(OTHER, TAG)
        self.assertEqual(self.writes, ["git/refs", "releases"])
        self.assertEqual(self.tag, SHA)

    def test_resume_at_same_commit(self):
        self.tag = SHA
        release.publish(SHA, TAG)
        self.assertEqual(self.writes, ["releases"])

    def test_conflict_does_not_move_tag(self):
        self.tag = OTHER
        with self.assertRaises(RuntimeError):
            release.publish(SHA, TAG)
        self.assertEqual(self.writes, [])

    def test_stale_build(self):
        self.main = OTHER
        release.publish(SHA, TAG)
        self.assertEqual(self.writes, [])

    def test_existing_draft_or_prerelease(self):
        self.tag = SHA
        for draft in (True, False):
            self.record = {"tag_name": TAG, "draft": draft, "prerelease": not draft}
            with self.subTest(draft=draft), self.assertRaises(RuntimeError):
                release.publish(SHA, TAG)
        self.assertEqual(self.writes, [])

    def test_cannot_publish_older_version(self):
        self.record = {"tag_name": "v0.10.0", "draft": False, "prerelease": False}
        with self.assertRaises(RuntimeError):
            release.publish(SHA, TAG)
        self.assertEqual(self.writes, [])

    def test_disallow_pr_other_branch_and_fork(self):
        env = {
            "GITHUB_EVENT_NAME": "push",
            "GITHUB_REF": "refs/heads/main",
            "GITHUB_REPOSITORY": release.REPOSITORY,
            "GITHUB_SHA": SHA,
        }
        for key, value in (
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_REF", "refs/heads/dev"),
            ("GITHUB_REPOSITORY", "example/fork"),
        ):
            with (
                self.subTest(key=key),
                patch.dict(release.os.environ, env | {key: value}),
                self.assertRaises(SystemExit),
            ):
                release.main()
        self.assertEqual(self.writes, [])

    def test_moved_main_before_release(self):
        def moved(path, *args, **kwargs):
            result = self.api(path, *args, **kwargs)
            if path == "git/refs":
                self.main = OTHER
            return result

        with patch.object(release, "github", moved), self.assertRaises(RuntimeError):
            release.publish(SHA, TAG)
        self.assertEqual(self.writes, ["git/refs"])

    def test_unverified_publication(self):
        def incomplete(path, *args, **kwargs):
            result = self.api(path, *args, **kwargs)
            if path == "releases":
                self.record["draft"] = True
            return result

        with (
            patch.object(release, "github", incomplete),
            self.assertRaises(RuntimeError),
        ):
            release.publish(SHA, TAG)

    def test_invalid_inputs(self):
        for tag in ("v01.3.0", "v1.2", "v1.2.0-dev", "1.2.3", "v1.2.3+build"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.publish(SHA, tag)
        self.assertEqual(self.writes, [])

    def test_package_and_lock_versions(self):
        self.assertRegex(release.package_tag(), release.VERSION)
        with (
            patch.object(
                Path,
                "read_text",
                side_effect=[
                    '[package]\nname = "example"\nversion = "1.2.3"',
                    '[[package]]\nname = "example"\nversion = "1.2.2"',
                ],
            ),
            self.assertRaises(ValueError),
        ):
            release.package_tag()


if __name__ == "__main__":
    unittest.main()
