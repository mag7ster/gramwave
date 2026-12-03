import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class ReleaseAssemblyTests(unittest.TestCase):
    snapshot = "a" * 40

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
                    "tap_git_revision": self.snapshot,
                },
                "bottle": {
                    "root_url": "https://github.com/mag7ster/gramwave/releases/download/v1.0.0",
                    "rebuild": 0,
                    "tags": {arch: {"filename": filename, "sha256": hashlib.sha256(bottle.read_bytes()).hexdigest()}},
                },
            }}
            (source / f"gramwave--1.0.0.{arch}.bottle.json").write_text(json.dumps(recipe))
        for arch in ("x64", "arm64"):
            source = self.work / "inputs" / f"windows-{arch}"
            source.mkdir()
            (source / f"gramwave-windows-{arch}.exe").write_bytes(arch.encode())

    def assemble(self, snapshot=None):
        return subprocess.run(
            ["ansible-playbook", "-i", "localhost,", "packaging/release/assemble.yml"],
            cwd=Path(__file__).resolve().parents[2], capture_output=True, text=True,
            env={**os.environ, "WORK": str(self.work), "TAG": "v1.0.0",
                 "TAP_SNAPSHOT": snapshot or self.snapshot, "ANSIBLE_NOCOWS": "1"},
        )

    def assert_rejected(self, error, snapshot=None):
        result = self.assemble(snapshot)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(error, result.stdout + result.stderr)

    def test_artifacts_are_collected_with_original_metadata(self):
        result = self.assemble()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        dist = {file.name for file in (self.work / "dist").iterdir()}
        self.assertEqual(len(dist), 5)
        self.assertIn("gramwave-windows-arm64.exe", dist)
        metadata = self.work / "metadata/gramwave-arm64_linux.json"
        original, = (self.work / "inputs/homebrew-arm64_linux").glob("*.json")
        self.assertEqual(json.loads(metadata.read_text()), json.loads(original.read_text()))

    def test_differing_snapshot_fails_assembly(self):
        self.assert_rejected("tap_git_revision", "b" * 40)

    def test_missing_required_metadata_fails_assembly(self):
        recipe, = (self.work / "inputs/homebrew-arm64_linux").glob("*.json")
        metadata = json.loads(recipe.read_text())
        del metadata["mag7ster/gramwave/gramwave"]["bottle"]["rebuild"]
        recipe.write_text(json.dumps(metadata))
        self.assert_rejected("rebuild")

    def test_bad_checksum_fails_assembly(self):
        bottle, = (self.work / "inputs/homebrew-arm64_linux").glob("*.tar.gz")
        bottle.write_bytes(b"corrupt")
        self.assert_rejected("Checksum mismatch")

    def test_requested_tdlib_bottles_must_exist(self):
        (self.work / "tdlib-bottles").write_text("true\n")
        self.assert_rejected("gramwave-tdlib")


class GitHubReleaseTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.work = Path(directory.name)
        self.dist = self.work / "dist"
        self.dist.mkdir()
        self.exe = self.dist / "gramwave-windows-x64.exe"
        self.exe.write_bytes(b"binary")
        self.sums = self.dist / "SHA256SUMS"
        self.sums.write_text(f"{hashlib.sha256(self.exe.read_bytes()).hexdigest()}  {self.exe.name}\n")
        self.log = self.work / "requests"
        self.output = self.work / "output"
        self.output.touch()
        self.commands = self.work / "bin"
        self.commands.mkdir()
        gh = self.commands / "gh"
        gh.write_text("""#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

name = Path(sys.argv[0]).name
with open(os.environ["REQUEST_LOG"], "a") as log:
    print(json.dumps([name, *sys.argv[1:]]), file=log)
if name == "gh" and "--paginate" in sys.argv:
    print(os.environ["RELEASE_PAGES"])
""")
        gh.chmod(0o755)
        (self.commands / "curl").symlink_to(gh)

    def uploaded(self, path):
        return {"name": path.name, "state": "uploaded",
                "digest": "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()}

    def reconcile(self, mode, assets, draft):
        pages = [[], [{"tag_name": "v1.0.0", "draft": draft, "prerelease": True, "assets": assets}]]
        result = subprocess.run(
            ["ansible-playbook", "-i", "localhost,", "packaging/release/assets.yml"],
            cwd=Path(__file__).resolve().parents[2], capture_output=True, text=True,
            env={**os.environ, "PATH": f"{self.commands}:{os.environ['PATH']}",
                 "ASSET_MODE": mode, "RELEASE_DIRECTORY": str(self.dist), "TAG": "v1.0.0",
                 "GITHUB_REPOSITORY": "owner/repo", "GITHUB_OUTPUT": str(self.output),
                 "REQUEST_LOG": str(self.log), "RELEASE_PAGES": json.dumps(pages),
                 "ANSIBLE_NOCOWS": "1"},
        )
        return result, [json.loads(line) for line in self.log.read_text().splitlines()][1:]

    def test_retry_uploads_only_missing_draft_assets(self):
        result, calls = self.reconcile("upload", [self.uploaded(self.exe)], draft=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(calls, [["gh", "release", "upload", "v1.0.0", str(self.sums), "--repo", "owner/repo"]])
        self.assertEqual(self.output.read_text(), "state=draft\n")

    def test_draft_retry_rejects_different_bytes(self):
        uploaded = {**self.uploaded(self.exe), "digest": "sha256:incorrect"}
        result, calls = self.reconcile("upload", [uploaded], draft=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("checksum mismatch", result.stdout + result.stderr)
        self.assertEqual(calls, [])

    def test_incomplete_upload_is_deleted_before_retry(self):
        starter = {"name": self.sums.name, "id": 123, "state": "starter"}
        result, calls = self.reconcile("upload", [self.uploaded(self.exe), starter], draft=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(calls, [
            ["gh", "api", "--method", "DELETE", "repos/owner/repo/releases/assets/123"],
            ["gh", "release", "upload", "v1.0.0", str(self.sums), "--repo", "owner/repo"],
        ])

    def test_promotion_verifies_public_assets_without_uploading(self):
        result, calls = self.reconcile("verify", [self.uploaded(self.exe), self.uploaded(self.sums)], draft=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual([call[0] for call in calls], ["curl", "curl"])
        self.assertEqual(self.output.read_text(), "state=prerelease\n")
