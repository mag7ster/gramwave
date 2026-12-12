#!/usr/bin/env bash
set -euo pipefail

mode=$1
platform=$2
version=$3
work=$4
tap=mag7ster/gramwave
formula=$tap/gramwave
dist=$work/dist
tools=$(cd "$(dirname "$0")" && pwd)

if [[ $platform == linux-* ]]; then
  test "$(uname -m)" = "${platform#linux-}"
  test "$(getconf GNU_LIBC_VERSION)" = 'glibc 2.39'
else
  test "$(uname -m)" = arm64
  [[ $(sw_vers -productVersion) == 15.* ]]
fi

if ! brew tap | grep -Fxq "$tap"; then
  git config --global --add safe.directory "$work/tap/.git"
  brew tap "$tap" "file://$work/tap"
fi
brew trust --tap "$tap"
recipe=$(brew --repository "$tap")/Formula/gramwave.rb
archive=$dist/gramwave-$platform.tar.gz

if [[ $mode == build ]]; then
  brew install --build-from-source "$formula"
  prefix=$(brew --prefix "$formula")
  if [[ $platform == macos-* ]]; then
    stage=$(mktemp -d)
    trap 'rm -rf "$stage"' EXIT
    mkdir "$stage/gramwave"
    cp -R "$prefix/libexec/Gramwave.app" "$stage/gramwave/"
    tar -C "$stage" -czf "$archive" gramwave
  else
    tar -C "$prefix" -czf "$archive" bin/gramwave share
  fi
else
  [[ $mode == verify ]]
  if brew list --versions "$formula" | grep -q .; then brew uninstall "$formula"; fi
  bash "$tools/render-formula.sh" "$dist" "file://$dist" "$version" "$platform" > "$recipe"
  if [[ $platform == linux-* ]]; then
    cellar=$(brew --cellar)
    mkdir -p "$cellar"
    before=$(du -sB1 "$cellar" | cut -f 1)
  fi
  brew install "$formula"
  brew linkage --test "$formula"
  brew test "$formula"
  executable=$(brew --prefix "$formula")/bin/gramwave
  if [[ $platform == linux-* ]]; then
    after=$(du -sB1 "$cellar" | cut -f 1)
    (( after - before <= 1342177280 ))
    dependencies=$(brew deps --full-name "$formula")
    if grep -Eq '(^|/)(llvm(@[^/]+)?|mesa|ffmpeg(@[^/]+)?|mpv|gramwave-mpv)$' <<< "$dependencies"; then
      exit 1
    fi
    linkage=$(ldd "$executable")
    [[ $linkage == *'libasound.so.2 => /'* ]]
    [[ -x $(brew --prefix glib)/bin/gio ]]
    [[ $linkage != *'not found'* ]]
    [[ $linkage =~ libtdjson[.]so[.]1[.]8[.]61.*(/opt/|/Cellar/)gramwave-tdlib/ ]]
    brew linkage --test "$tap/gramwave-tdlib"
  else
    codesign --verify --deep --strict "$(brew --prefix "$formula")/libexec/Gramwave.app"
  fi
fi
