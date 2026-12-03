"""Check the package matrix and collect the verified release files."""

import hashlib
import json
from pathlib import Path
import shutil
import sys


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def collect_bottle(directory, name, arch, url, snapshot, dist, metadata):
    files = list(directory.glob(f"{name}--*.bottle.json"))
    if len(files) != 1:
        raise SystemExit(f"Expected one {name} bottle metadata file for {arch}")
    recipe = json.loads(files[0].read_text())
    qualified_name = f"mag7ster/gramwave/{name}"
    if list(recipe) != [qualified_name]:
        raise SystemExit(f"Unexpected formula in {files[0]}")
    entry = recipe[qualified_name]
    formula_path = f"Library/Taps/mag7ster/homebrew-gramwave/Formula/{name}.rb"
    bottle = entry["bottle"]
    if (entry["formula"]["path"] != formula_path
            or entry["formula"]["tap_git_revision"] != snapshot or bottle["root_url"] != url
            or set(bottle["tags"]) != {arch} or bottle["rebuild"] != 0):
        raise SystemExit(f"Unexpected {name} bottle metadata for {arch}")
    tag = bottle["tags"][arch]
    filename = tag["filename"]
    if (Path(filename).name != filename or not filename.startswith(f"{name}-")
            or not filename.endswith(f".{arch}.bottle.tar.gz") or (dist / filename).exists()):
        raise SystemExit(f"Unexpected bottle filename {filename!r}")
    source = directory / filename
    if digest(source) != tag["sha256"]:
        raise SystemExit(f"Bottle checksum mismatch for {filename}")
    shutil.copyfile(source, dist / filename)
    shutil.copyfile(files[0], metadata / f"{name}-{arch}.json")


def assemble(work, tag, base, snapshot):
    inputs, dist, metadata = (work / name for name in ("inputs", "dist", "metadata"))
    build_tdlib = (work / "tdlib-bottles").read_text().strip()
    if build_tdlib not in ("true", "false"):
        raise SystemExit("Invalid TDLib bottle expectation")
    url = f"https://github.com/mag7ster/gramwave/releases/download/{tag}"
    dist.mkdir()
    metadata.mkdir()
    targets = Path(__file__).resolve().parents[1] / "packaging/homebrew-targets.json"
    for target in json.loads(targets.read_text()):
        arch = target["arch"]
        source = inputs / f"homebrew-{arch}"
        collect_bottle(source, "gramwave", arch, url, snapshot, dist, metadata)
        if build_tdlib == "true" and "platform" in target:
            collect_bottle(source, "gramwave-tdlib", arch, url, snapshot, dist, metadata)

    for arch in ("x64", "arm64"):
        name = f"gramwave-windows-{arch}.exe"
        shutil.copyfile(inputs / f"windows-{arch}" / name, dist / name)
    (dist / "base").write_text(base + "\n")
    files = sorted(path for path in dist.iterdir() if path.name != "base")
    with (dist / "SHA256SUMS").open("w") as sums:
        for path in files:
            print(f"{digest(path)}  {path.name}", file=sums)


if __name__ == "__main__":
    work, tag, base, snapshot = sys.argv[1:]
    assemble(Path(work), tag, base, snapshot)
