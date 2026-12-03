"""Stage the verified formulae for publication to the Homebrew tap."""

import os
from pathlib import Path
import shutil
import subprocess
import sys

TAP = "mag7ster/homebrew-gramwave"
FORMULA = Path("Formula/gramwave.rb")


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def run(*args):
    subprocess.run(args, check=True)


def tap_git(tap, *args):
    return output("git", "-C", str(tap), *args)


def clone_tap(tap):
    run("git", "clone", "--quiet", "--branch", "main", f"https://github.com/{TAP}.git", str(tap))


def commit_formulae(tap, tag):
    tap_git(tap, "add", "--", "Formula")
    tap_git(tap, "-c", "user.name=github-actions[bot]", "-c",
            "user.email=41898282+github-actions[bot]@users.noreply.github.com",
            "commit", "-qm", f"Package Gramwave {tag[1:]}")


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


if __name__ == "__main__":
    tag, = sys.argv[1:]
    work = Path(os.environ["WORK"])
    stage(tag, work / "tap", work / "dist")
