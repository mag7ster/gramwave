import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class HomebrewFormulaTests(unittest.TestCase):
    def test_formula_requires_and_pins_every_release_archive(self):
        with tempfile.TemporaryDirectory() as directory:
            targets = ("linux-x86_64", "linux-aarch64", "macos-arm64")
            paths = [Path(directory) / f"gramwave-{target}.tar.gz" for target in targets]
            command = ["bash", "packaging/homebrew/render-formula.sh", directory,
                       "https://example.com/v1.0.0", "1.0.0"]
            for path in paths:
                path.write_bytes(path.name.encode())
            recipe = subprocess.check_output(command, text=True)
            for path in paths:
                self.assertIn(f"https://example.com/v1.0.0/{path.name}", recipe)
                self.assertIn(hashlib.sha256(path.read_bytes()).hexdigest(), recipe)
            paths[1].unlink()
            result = subprocess.run(command, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")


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
        self.assertTrue(self.log.exists(), result.stdout + result.stderr)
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
