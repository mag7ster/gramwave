#!/usr/bin/env bash
set -euo pipefail

directory=$1
base=$2
version=$3
shift 3
digest() {
  shasum -a 256 "$directory/gramwave-$1.tar.gz" | cut -d ' ' -f 1
}
# During installation checks only the archive for the current host exists.
if (( $# == 0 )); then set -- linux-x86_64 linux-aarch64 macos-arm64; fi
for platform in "$@"; do
    case "$platform" in
      linux-x86_64) x64=$(digest "$platform");;
      linux-aarch64) arm=$(digest "$platform");;
      macos-arm64) mac=$(digest "$platform");;
      *) exit 1;;
    esac
done
placeholder=$(printf '%064d' 0)
sed -e "s|@BASE@|$base|g" -e "s|@VERSION@|$version|g" \
    -e "s|@LINUX_X64@|${x64:-$placeholder}|g" -e "s|@LINUX_ARM@|${arm:-$placeholder}|g" \
    -e "s|@MACOS_ARM@|${mac:-$placeholder}|g" "$(dirname "$0")/gramwave-binary.rb"
