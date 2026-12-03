"""Reconcile draft assets and verify public release downloads."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


def gh(*args):
    return subprocess.check_output(("gh", *args), text=True).strip()


def find_release(repo, tag):
    # The authenticated listing includes drafts; lookup by tag serves published releases.
    result = gh("api", "--paginate", f"repos/{repo}/releases?per_page=100",
                "--jq", f'.[] | select(.tag_name == {json.dumps(tag)})')
    return json.loads(result) if result else None


def state(release):
    if release is None:
        return "missing"
    if release["draft"]:
        return "draft"
    return "prerelease" if release["prerelease"] else "stable"


def check_assets(repo, tag, dist, release, *, upload):
    if release is None or (not upload and release["draft"]):
        raise SystemExit(f"GitHub Release {tag} has not been published")
    subprocess.run(["sha256sum", "--check", "SHA256SUMS"], cwd=dist, check=True)
    files = sorted(dist.glob("*.bottle.tar.gz")) + sorted(dist.glob("*.exe")) + [dist / "SHA256SUMS"]
    assets = {asset["name"]: asset for asset in release["assets"]}
    for path in files:
        asset = assets.get(path.name)
        if asset and asset["state"] == "uploaded":
            with path.open("rb") as stream:
                expected = hashlib.file_digest(stream, "sha256").hexdigest()
            if asset["digest"] != f"sha256:{expected}":
                raise SystemExit(f"GitHub Release checksum mismatch for {path.name}")
            continue
        if not upload or not release["draft"]:
            raise SystemExit(f"Published release is missing {path.name}")
        if asset:
            gh("api", "--method", "DELETE", f"repos/{repo}/releases/assets/{asset['id']}")
        gh("release", "upload", tag, str(path), "--repo", repo)
    if not upload:
        for path in files:
            subprocess.run(
                ["curl", "--fail", "--silent", "--show-error", "--location", "--head",
                 "--retry", "3", "--output", os.devnull,
                 f"https://github.com/{repo}/releases/download/{tag}/{path.name}"],
                check=True,
            )


if __name__ == "__main__":
    command, tag = sys.argv[1:]
    repo = os.environ["GITHUB_REPOSITORY"]
    release = find_release(repo, tag)
    if command == "state":
        print(state(release))
    elif command in ("upload", "verify"):
        check_assets(repo, tag, Path(os.environ["WORK"]) / "dist", release, upload=command == "upload")
    else:
        raise SystemExit(f"Unknown release asset command {command!r}")
