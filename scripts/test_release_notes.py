"""Offline checks for the GitHub run summary and the draft-only release path."""
import hashlib
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from ci_matrix import builds, stem, version_tag
import release_notes as notes


class ReleaseNotes(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tag = version_tag()
        cls.sha = "1" * 40
        cls.jobs = builds(tag=cls.tag)

    def test_download_links_cover_each_tagged_file_once_and_beta_is_separate(self):
        body = notes.render(self.tag, self.sha, "owner/repo")
        self.assertNotIn("仅供预览", body)
        self.assertNotIn("$", body)
        self.assertIn(f"owner/repo/releases/download/{self.tag}/SHA256SUMS", body)
        links = re.findall(r"/releases/download/[^/]+/([^/)]+\.zip)\)", body)
        self.assertCountEqual(links, notes.inventory(self.jobs, self.tag).keys())
        for j in self.jobs:
            prefix = f"skyward-{self.tag}-{j['device']}-"
            self.assertEqual(stem(j, self.tag).startswith(prefix), j["track"] == "stable")
            self.assertIn(f"[{j['version']}]", body)
        self.assertIn("仅供预览", notes.render(self.tag, self.sha, "owner/repo", True))

    def test_summary_uses_this_runs_artifacts_not_release_urls(self):
        rows = [{"name": stem(j, self.sha) + ".zip", "id": i, "expired": False,
                 "size_in_bytes": 123, "digest": f"sha256:{i:064x}"} for i, j in enumerate(self.jobs, 1)]
        table, sums = notes.summary(self.jobs, self.sha, [{"name": "tools"}, *reversed(rows)], "test/run")
        self.assertEqual(table.count("test/run/artifacts/"), 10)
        self.assertNotIn("tools", sums)
        self.assertEqual(len(sums.splitlines()), 10)
        for item in rows:
            self.assertIn(item["digest"][7:] + "  " + item["name"], sums)
        for invalid in [rows[1:], rows + [rows[0]], rows + [{"name": "extra.zip"}],
                        [dict(rows[0], expired=True), *rows[1:]], [dict(rows[0], digest=None), *rows[1:]]]:
            with self.assertRaises(ValueError):
                notes.summary(self.jobs, self.sha, invalid, "test/run")

    def test_validation_fails_closed_for_broken_zips(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "phone.zip"
            for members in [[], ["other.img"], ["phone.img", "more.txt"], ["../phone.img"]]:
                with zipfile.ZipFile(path, "w") as archive:
                    for member in members:
                        archive.writestr(member, b"img")
                with self.assertRaises(ValueError):
                    notes.verify_zip(path, 3)
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr("phone.img", b"abc1234")
            with self.assertRaises(ValueError):
                notes.verify_zip(path, 5)
            self.assertEqual(notes.verify_zip(path, 7), hashlib.sha256(path.read_bytes()).hexdigest())
            path.write_bytes(path.read_bytes().replace(b"abc1234", b"abcdefg"))
            with self.assertRaises(ValueError):
                notes.verify_zip(path, 7)

    def test_draft_requires_exact_inventory_and_checksums(self):
        expected = notes.inventory(self.jobs, self.tag)
        with tempfile.TemporaryDirectory() as tmp, patch.object(notes, "verify_zip", return_value="f" * 64):
            folder = Path(tmp)
            sums = folder / "SHA256SUMS"
            sums.write_text(notes.checksum_text(dict.fromkeys(expected, "f" * 64)), encoding="utf-8")
            for name in expected:
                (folder / name).touch()
            self.assertEqual(notes.verify_assets(folder, self.tag), expected)
            extra = folder / "unrelated.zip"
            extra.touch()
            with self.assertRaises(ValueError):
                notes.verify_assets(folder, self.tag)
            extra.unlink()
            sums.write_text("wrong checksum\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                notes.verify_assets(folder, self.tag)
            (folder / next(iter(expected))).unlink()
            with self.assertRaises(ValueError):
                notes.verify_assets(folder, self.tag)

    def test_workflow_never_publishes(self):
        workflow = (notes.ROOT / ".github/workflows/build.yml").read_text(encoding="utf-8")
        release = workflow.split("\n  release:\n", 1)[1]
        self.assertIn("github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')", release)
        self.assertIn("needs: summary", release)
        self.assertEqual(workflow.count("contents: write"), 1)
        self.assertIn("contents: write", release)
        self.assertNotIn("gh release edit", workflow)
        self.assertEqual(workflow.count("gh release create"), 1)
        command = release.split("gh release create", 1)[1].replace("\\\n", " ").splitlines()[0]
        for flag in ("--draft", "--verify-tag", "--prerelease", "--latest=false", "--notes-file"):
            self.assertIn(flag, command)
