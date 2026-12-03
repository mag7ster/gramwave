import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


def load_script(name):
    path = Path(__file__).resolve().parents[1] / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


assemble = load_script("assemble-release")
github = load_script("github-release-assets")


class ReleaseAssemblyTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.work = Path(directory.name)
        (self.work / "tdlib-bottles").write_text("false\n")
        for arch in ("x86_64_linux", "arm64_linux", "arm64_sequoia"):
            source = self.work / "inputs" / f"homebrew-{arch}"
            source.mkdir(parents=True)
            filename = f"gramwave-1.0.0.{arch}.bottle.tar.gz"
            bottle = source / filename
            bottle.write_bytes(arch.encode())
            recipe = {"mag7ster/gramwave/gramwave": {
                "formula": {
                    "path": "Library/Taps/mag7ster/homebrew-gramwave/Formula/gramwave.rb",
                    "tap_git_revision": "prepared",
                },
                "bottle": {
                    "root_url": "https://github.com/mag7ster/gramwave/releases/download/v1.0.0",
                    "rebuild": 0,
                    "tags": {arch: {"filename": filename, "sha256": assemble.digest(bottle)}},
                },
            }}
            (source / f"gramwave--1.0.0.{arch}.bottle.json").write_text(json.dumps(recipe))
        for arch in ("x64", "arm64"):
            source = self.work / "inputs" / f"windows-{arch}"
            source.mkdir()
            (source / f"gramwave-windows-{arch}.exe").write_bytes(arch.encode())

    def test_artifacts_are_collected_with_checksums_and_original_metadata(self):
        assemble.assemble(self.work, "v1.0.0", "base", "prepared")
        sums = (self.work / "dist/SHA256SUMS").read_text().splitlines()
        self.assertEqual(len(sums), 5)
        self.assertTrue(any(line.endswith("gramwave-windows-arm64.exe") for line in sums))
        self.assertEqual((self.work / "dist/base").read_text(), "base\n")
        self.assertEqual(len(list((self.work / "metadata").glob("*.json"))), 3)

    def test_differing_snapshot_fails_assembly(self):
        with self.assertRaisesRegex(SystemExit, "Unexpected gramwave bottle metadata"):
            assemble.assemble(self.work, "v1.0.0", "base", "other")

    def test_bad_checksum_fails_assembly(self):
        bottle = next((self.work / "inputs/homebrew-arm64_linux").glob("*.tar.gz"))
        bottle.write_bytes(b"corrupt")
        with self.assertRaisesRegex(SystemExit, "Bottle checksum mismatch"):
            assemble.assemble(self.work, "v1.0.0", "base", "prepared")

    def test_requested_tdlib_bottles_must_exist(self):
        (self.work / "tdlib-bottles").write_text("true\n")
        with self.assertRaisesRegex(SystemExit, "Expected one gramwave-tdlib bottle"):
            assemble.assemble(self.work, "v1.0.0", "base", "prepared")


class GitHubReleaseTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.dist = Path(directory.name)
        self.exe = self.dist / "gramwave-windows-x64.exe"
        self.exe.write_bytes(b"binary")
        self.digest = hashlib.sha256(self.exe.read_bytes()).hexdigest()
        self.sums = self.dist / "SHA256SUMS"
        self.sums.write_text(f"{self.digest}  {self.exe.name}\n")

    def test_retry_uploads_only_missing_draft_assets(self):
        asset = {"name": self.exe.name, "state": "uploaded", "digest": f"sha256:{self.digest}"}
        release = {"draft": True, "assets": [asset]}
        with patch.object(github, "gh") as gh:
            github.check_assets("owner/repo", "v1.0.0", self.dist, release, upload=True)
        gh.assert_called_once_with("release", "upload", "v1.0.0", str(self.sums),
                                   "--repo", "owner/repo")

    def test_draft_retry_rejects_different_bytes(self):
        asset = {"name": self.exe.name, "state": "uploaded", "digest": "sha256:incorrect"}
        release = {"draft": True, "assets": [asset]}
        with patch.object(github, "gh") as gh:
            with self.assertRaisesRegex(SystemExit, "checksum mismatch"):
                github.check_assets("owner/repo", "v1.0.0", self.dist, release, upload=True)
        gh.assert_not_called()

    def test_promotion_verifies_public_assets_without_uploading(self):
        release = {"draft": False, "assets": [
            {"name": path.name, "state": "uploaded",
             "digest": f"sha256:{hashlib.sha256(path.read_bytes()).hexdigest()}"}
            for path in (self.exe, self.sums)
        ]}
        with patch.object(github, "gh") as gh, patch.object(github.subprocess, "run") as run:
            github.check_assets("owner/repo", "v1.0.0", self.dist, release, upload=False)
        self.assertEqual(run.call_count, 3)
        gh.assert_not_called()
