#!/usr/bin/env bash
set -euo pipefail

case "$1" in
    linux-aarch64) hash=1c9ef54dd34ca5a4053e22853aad763eda80b4188e5a2b22beaa1fa715efbc0a ;;
    macos-aarch64) hash=6600d1fbc6ebf7a3df669b9ae84d48265a28f3c7456a2b64cfd0327aceb88620 ;;
    *) exit 2 ;;
esac
work=$(mktemp -d "$RUNNER_TEMP/tdlib-XXXXXX")
cd "$work"
curl --fail --location --retry 3 --output tdlib.zip \
    "https://github.com/FedericoBruzzone/tdlib-rs/releases/download/v1.4.0/tdlib-1.8.61-$1.zip"
printf '%s  tdlib.zip\n' "$hash" | shasum -a 256 --check
unzip -q tdlib.zip
printf 'GRAMWAVE_TDLIB_DIR=%s/tdlib\n' "$work" >> "$GITHUB_ENV"
