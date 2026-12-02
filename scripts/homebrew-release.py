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
    emit_source(tag, commit)


def check_candidate(ref):
    if not re.fullmatch(r"[a-f0-9]{40}", ref):
        raise SystemExit("Candidate must be a full commit SHA")
    if ref != output("git", "rev-parse", "HEAD"):
        run("git", "merge-base", "--is-ancestor", ref, "origin/main")
    manifest = tomllib.loads(output("git", "show", f"{ref}:Cargo.toml"))
    tag = f"v{manifest['package']['version']}"
    version(tag)
    emit_source(tag, ref)


def emit_source(tag, commit):
    tap_base = os.environ.get("CHECK_TAP_COMMIT")
    if tap_base:
        if os.environ["GITHUB_EVENT_NAME"] != "workflow_dispatch" or not re.fullmatch(r"[a-f0-9]{40}", tap_base):
            raise SystemExit("A tap override requires a manual run and a full commit SHA")
    else:
        tap_base = output("git", "ls-remote", "--exit-code", f"https://github.com/{TAP}.git",
                          "refs/heads/main").split()[0]
    with Path(os.environ["GITHUB_OUTPUT"]).open("a") as target:
        print(f"tag={tag}\ncommit={commit}\ntap={tap_base}", file=target)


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
    if base := os.environ.get("TAP_BASE"):
        if subprocess.run(["git", "-C", tap, "cat-file", "-e", f"{base}^{{commit}}"]).returncode:
            tap_git(tap, "fetch", "origin", base)
        tap_git(tap, "checkout", "-B", "main", base)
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
    candidate = os.environ.get("CANDIDATE_COMMIT")
    archive_url = (f"{SOURCE_URL}/archive/{candidate}.tar.gz" if candidate else
                   f"{SOURCE_URL}/archive/refs/tags/{tag}.tar.gz")
    archive = work / "source.tar.gz"
    run("curl", "--fail", "--silent", "--show-error", "--location", "--retry", "3",
        "--output", str(archive), archive_url)
    formula = re.sub(r"^  bottle do\n.*?^  end\n", "", formula, flags=re.M | re.S)
    if version(tag) > current:
        formula = re.sub(r"^  revision [0-9]+\n", "", formula, flags=re.M)
    formula = replace_line(r'^  url "[^"]+"$', f'  url "{archive_url}"', formula)
    formula = replace_line(r'^  sha256 "[a-f0-9]{64}"$', f'  sha256 "{digest(archive)}"', formula)
    if candidate:
        formula = replace_line(r'^  sha256 "([a-f0-9]{64})"$',
                               rf'  version "{tag[1:]}"\n  sha256 "\1"', formula)
    formula_path.write_text(formula)

    dependency = tap / "Formula/gramwave-tdlib.rb"
    tdlib = dependency.read_text()
    if not re.search(r"^    sha256[ \t]+(?:cellar:[^\n]+,[ \t]+)?arm64_linux:", tdlib, re.M):
        tdlib = re.sub(r"^  bottle do\n.*?^  end\n", "", tdlib, flags=re.M | re.S)
        tdlib, count = re.subn(r"^  revision ([0-9]+)$",
                              lambda match: f"  revision {int(match[1]) + 1}", tdlib, flags=re.M)
        if not count:
            tdlib = tdlib.replace('  license "BSL-1.0"\n', '  license "BSL-1.0"\n  revision 1\n')
        dependency.write_text(tdlib)
    commit_formulae(tap, tag)
    shutil.copyfile(Path(__file__).with_name("homebrew-bottle.sh"), work / "homebrew-bottle.sh")



def merge_bottles(inputs, dist):
    arches = ("x86_64_linux", "arm64_linux", "arm64_sequoia")
    sources = [inputs / f"homebrew-{arch}" for arch in arches]
    for source in sources:
        subprocess.run(["sha256sum", "--check", "SHA256SUMS"], cwd=source, check=True)
    dist.mkdir()
    (dist / "Formula").mkdir()
    bases = {(source / "base").read_text() for source in sources}
    if len(bases) != 1:
        raise SystemExit("The Linux builds used different tap snapshots")
    (dist / "base").write_text(bases.pop())
    for name in ("gramwave", "gramwave-tdlib"):
        targets = list(zip(arches, sources, strict=True))
        if name == "gramwave-tdlib":
            targets = [(arch, source) for arch, source in targets if arch.endswith("_linux")]
        paths = [source / "Formula" / f"{name}.rb" for _, source in targets]
        if name == "gramwave-tdlib" and not any(path.exists() for path in paths):
            continue
        bodies = []
        rows = []
        for (arch, source), path in zip(targets, paths, strict=True):
            formula = path.read_text()
            pattern = rf"^    sha256[ \t]+(?:cellar:[^\n]+,[ \t]+)?{arch}:[ \t]+.*$"
            row = re.findall(pattern, formula, flags=re.M)
            if len(row) != 1:
                raise SystemExit(f"Expected one {name} bottle for {arch}")
            rows.extend(row)
            bodies.append(re.sub(pattern, "    BOTTLE_CHECKSUM", formula, flags=re.M))
            assets = list(source.glob(f"{name}-*.{arch}.bottle*.tar.gz"))
            if name == "gramwave":
                assets = [asset for asset in assets if not asset.name.startswith("gramwave-tdlib-")]
            if len(assets) != 1:
                raise SystemExit(f"Expected one {name} bottle asset for {arch}")
            shutil.copyfile(assets[0], dist / assets[0].name)
        if any(body != bodies[0] for body in bodies[1:]):
            raise SystemExit(f"Cannot merge different {name} formulae")
        (dist / "Formula" / f"{name}.rb").write_text(
            bodies[0].replace("    BOTTLE_CHECKSUM", "\n".join(rows))
        )
    for arch in ("x64", "arm64"):
        exe = f"gramwave-windows-{arch}.exe"
        shutil.copyfile(inputs / f"windows-{arch}" / exe, dist / exe)
    write_checksums(dist)


def write_checksums(dist):
    files = sorted(path for path in dist.iterdir()
                   if path.name.endswith((".bottle.tar.gz", ".exe")))
    with (dist / "SHA256SUMS").open("w") as sums:
        for path in files:
            print(f"{digest(path)}  {path.name}", file=sums)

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
    if tap_git(tap, "diff", "--name-only", base, "HEAD", "--", "Formula"):
        raise SystemExit("A formula changed in the tap after the build started")
    for formula in formulae:
        shutil.copyfile(formula, tap / "Formula" / formula.name)
    commit_formulae(tap, tag)


def find_release(tag):
    # The authenticated listing includes drafts; lookup by tag serves published releases.
    return output("gh", "api", "--paginate", f"repos/{SOURCE}/releases?per_page=100",
                  "--jq", f'.[] | select(.tag_name == "{tag}")')


def release(tag, dist, *, promote):
    files = sorted(dist.glob("*.bottle.tar.gz")) + sorted(dist.glob("*.exe")) + [dist / "SHA256SUMS"]
    result = find_release(tag)
    if not result:
        if promote:
            raise SystemExit(f"GitHub pre-release {tag} does not exist")
        run("gh", "release", "create", tag, "--repo", SOURCE, "--verify-tag",
            "--draft", "--prerelease", "--generate-notes", "--title", f"Gramwave {tag[1:]}")
        result = find_release(tag)

    existing = json.loads(result)
    if promote and existing["draft"]:
        raise SystemExit(f"GitHub pre-release {tag} has not been published")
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
        run("gh", "release", "edit", tag, "--draft=false", "--prerelease", "--latest=false", "--repo", SOURCE)
    for path in files:
        run("curl", "--fail", "--silent", "--show-error", "--location", "--head",
            "--retry", "3", "--output", os.devnull,
            f"{SOURCE_URL}/releases/download/{tag}/{path.name}")
    if promote and existing["prerelease"]:
        run("gh", "release", "edit", tag, "--prerelease=false", "--latest", "--repo", SOURCE)


def main():
    command, tag = sys.argv[1:]
    if command == "candidate":
        check_candidate(tag)
        return
    version(tag)
    if command == "source":
        check_source(tag)
        return

    work = Path(os.environ["WORK"])
    tap, dist = work / "tap", work / "dist"
    if command == "merge":
        merge_bottles(work / "inputs", dist)
    elif command == "prepare":
        prepare(tag, work, tap, dist)
    elif command == "stage":
        stage(tag, tap, dist)
    elif command in ("prerelease", "promote"):
        release(tag, dist, promote=command == "promote")
    else:
        raise SystemExit(f"Unknown release step {command!r}")


if __name__ == "__main__":
    main()
