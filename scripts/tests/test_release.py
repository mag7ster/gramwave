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
            work = Path(directory)
            (work / "tap/Formula").mkdir(parents=True)
            files = {
                "homebrew-x86_64_linux": "gramwave-linux-x86_64.tar.gz",
                "homebrew-arm64_linux": "gramwave-linux-aarch64.tar.gz",
                "homebrew-arm64_sequoia": "gramwave-macos-arm64.tar.gz",
                "windows-x64": "gramwave-windows-x64.exe",
                "windows-arm64": "gramwave-windows-arm64.exe",
            }
            paths = [work / "inputs" / artifact / filename for artifact, filename in files.items()]
            command = ["ansible-playbook", "-i", "localhost,", "packaging/release/assemble.yml"]
            env = {**os.environ, "WORK": directory, "TAG": "v1.0.0", "GITHUB_REPOSITORY": "owner/repo"}
            for path in paths:
                path.parent.mkdir(parents=True)
                path.write_bytes(path.name.encode())
            result = subprocess.run(command, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            recipe = (work / "tap/Formula/gramwave.rb").read_text()
            for path in paths[:3]:
                self.assertIn(f"https://github.com/owner/repo/releases/download/v1.0.0/{path.name}", recipe)
                self.assertIn(hashlib.sha256(path.read_bytes()).hexdigest(), recipe)
            paths[1].unlink()
            result = subprocess.run(command, env=env, capture_output=True)
            self.assertNotEqual(result.returncode, 0)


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
