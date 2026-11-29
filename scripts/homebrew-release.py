"""Prepare the Homebrew release inputs and publish the verified outputs."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tomllib

SOURCE = "mag7ster/gramwave"
TAP = "mag7ster/homebrew-gramwave"
SOURCE_URL = f"https://github.com/{SOURCE}"
FORMULA = Path("Formula/gramwave.rb")
VERSION = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
ARCHIVE_URL = re.compile(r'^  url "' + re.escape(SOURCE_URL) + r'/archive/refs/tags/(v[0-9.]+)\.tar\.gz"$', re.M)


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def run(*args):
    subprocess.run(args, check=True)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def version(tag):
    match = VERSION.fullmatch(tag)
    if not match:
        raise SystemExit(f"Expected a tag in vX.Y.Z format, got {tag!r}")
    return tuple(map(int, match.groups()))


def check_source(tag):
    commit = output("git", "rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}")
    run("git", "merge-base", "--is-ancestor", commit, "origin/main")
    manifest = tomllib.loads(output("git", "show", f"{commit}:Cargo.toml"))
    if manifest["package"]["version"] != tag[1:]:
        raise SystemExit(f"Cargo.toml does not match {tag}")
    if os.environ["GITHUB_EVENT_NAME"] == "push" and commit != output("git", "rev-parse", "HEAD"):
        raise SystemExit(f"{tag} moved after the workflow was triggered")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a") as target:
        print(f"tag={tag}\ncommit={commit}", file=target)


def tap_git(tap, *args):
    return output("git", "-C", str(tap), *args)


def clone_tap(tap):
    run("git", "clone", "--quiet", "--branch", "main", f"https://github.com/{TAP}.git", str(tap))


def commit_formulae(tap, tag):
    tap_git(tap, "add", "--", "Formula")
    tap_git(tap, "-c", "user.name=github-actions[bot]", "-c",
            "user.email=41898282+github-actions[bot]@users.noreply.github.com",
            "commit", "-qm", f"Package Gramwave {tag[1:]}")


def replace_line(pattern, replacement, formula):
    result, count = re.subn(pattern, replacement, formula, flags=re.M)
    if count != 1:
        raise SystemExit(f"Expected exactly one formula line matching {pattern!r}")
    return result


def prepare(tag, work, tap, dist):
    work.mkdir(exist_ok=True)
    clone_tap(tap)
    formula_path = tap / FORMULA
    formula = formula_path.read_text()
    published = ARCHIVE_URL.search(formula)
    if not published:
        raise SystemExit("Cannot determine the version in the tap formula")
    current = version(published[1])
    dry_run = os.environ["DRY_RUN"] == "true"
    if version(tag) < current or (version(tag) == current and not dry_run):
        raise SystemExit(f"{tag} must be newer than the tap version {published[1]}")

    dist.mkdir()
    (dist / "base").write_text(tap_git(tap, "rev-parse", "HEAD") + "\n")
    archive_url = f"{SOURCE_URL}/archive/refs/tags/{tag}.tar.gz"
    archive = work / "source.tar.gz"
    run("curl", "--fail", "--silent", "--show-error", "--location", "--retry", "3",
        "--output", str(archive), archive_url)
    formula = re.sub(r"^  bottle do\n.*?^  end\n", "", formula, flags=re.M | re.S)
    if version(tag) > current:
        formula = re.sub(r"^  revision [0-9]+\n", "", formula, flags=re.M)
    formula = replace_line(r'^  url "[^"]+"$', f'  url "{archive_url}"', formula)
    formula = replace_line(r'^  sha256 "[a-f0-9]{64}"$', f'  sha256 "{digest(archive)}"', formula)
    formula_path.write_text(formula)
    commit_formulae(tap, tag)
    shutil.copyfile(Path(__file__).with_name("homebrew-bottle.sh"), work / "homebrew-bottle.sh")


def stage(tag, tap, dist):
    subprocess.run(["sha256sum", "--check", "SHA256SUMS"], cwd=dist, check=True)
    clone_tap(tap)
    formulae = sorted((dist / "Formula").glob("*.rb"))
    if not formulae or not (dist / FORMULA).is_file():
        raise SystemExit("Missing Gramwave formula in the verified artifact")
    if all((tap / "Formula" / formula.name).read_bytes() == formula.read_bytes()
           for formula in formulae):
        return
    base = (dist / "base").read_text().strip()
    paths = [f"Formula/{formula.name}" for formula in formulae]
    if tap_git(tap, "diff", "--name-only", base, "HEAD", "--", *paths):
        raise SystemExit("A formula changed in the tap after the build started")
    for formula in formulae:
        shutil.copyfile(formula, tap / "Formula" / formula.name)
    commit_formulae(tap, tag)


def release(tag, dist):
    files = sorted(dist.glob("*.bottle.tar.gz")) + [dist / "SHA256SUMS"]
    result = output("gh", "api", "--paginate", f"repos/{SOURCE}/releases?per_page=100",
                    "--jq", f'.[] | select(.tag_name == "{tag}")')
    if not result:
        run("gh", "release", "create", tag, "--repo", SOURCE, "--verify-tag",
            "--generate-notes", "--title", f"Gramwave {tag[1:]}", *map(str, files))
        result = output("gh", "api", f"repos/{SOURCE}/releases/tags/{tag}")

    existing = json.loads(result)
    assets = {asset["name"]: asset for asset in existing["assets"]}
    for path in files:
        asset = assets.get(path.name)
        if asset and asset["state"] == "uploaded":
            if asset["digest"] != f"sha256:{digest(path)}":
                raise SystemExit(f"GitHub Release checksum mismatch for {path.name}")
            continue
        if not existing["draft"]:
            raise SystemExit(f"Published release is missing {path.name}")
        if asset:
            run("gh", "api", "--method", "DELETE", f"repos/{SOURCE}/releases/assets/{asset['id']}")
        run("gh", "release", "upload", tag, str(path), "--repo", SOURCE)
    if existing["draft"]:
        run("gh", "release", "edit", tag, "--draft=false", "--repo", SOURCE)
    for path in files:
        run("curl", "--fail", "--silent", "--show-error", "--location", "--head",
            "--retry", "3", "--output", os.devnull,
            f"{SOURCE_URL}/releases/download/{tag}/{path.name}")


def main():
    command, tag = sys.argv[1:]
    version(tag)
    if command == "source":
        check_source(tag)
        return

    work = Path(os.environ["WORK"])
    tap, dist = work / "tap", work / "dist"
    if command == "prepare":
        prepare(tag, work, tap, dist)
    elif command == "stage":
        stage(tag, tap, dist)
    elif command == "release":
        release(tag, dist)
    else:
        raise SystemExit(f"Unknown release step {command!r}")


if __name__ == "__main__":
    main()
