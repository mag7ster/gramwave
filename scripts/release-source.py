"""Resolve the source and tap commits for a release or rehearsal."""

import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

TAP = "mag7ster/homebrew-gramwave"
VERSION = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def require_version(tag):
    if not VERSION.fullmatch(tag):
        raise SystemExit(f"Expected a tag in vX.Y.Z format, got {tag!r}")


def check_source(tag):
    commit = output("git", "rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}")
    subprocess.check_call(("git", "merge-base", "--is-ancestor", commit, "origin/main"))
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
        subprocess.check_call(("git", "merge-base", "--is-ancestor", ref, "origin/main"))
    manifest = tomllib.loads(output("git", "show", f"{ref}:Cargo.toml"))
    tag = f"v{manifest['package']['version']}"
    require_version(tag)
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


if __name__ == "__main__":
    command, ref = sys.argv[1:]
    if command == "candidate":
        check_candidate(ref)
    elif command == "source":
        require_version(ref)
        check_source(ref)
    else:
        raise SystemExit(f"Unknown source mode {command!r}")
