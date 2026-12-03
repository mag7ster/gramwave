#!/usr/bin/env bash
set -euo pipefail

mode=$1
tag=$2
arch=${3:-}
tap_name=mag7ster/gramwave
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_MAKE_JOBS=4
work=${WORK:-/work}
dist=${DIST:-/dist}

git config --global --add safe.directory "$work/tap/.git"
if ! brew tap | grep -Fx "$tap_name" > /dev/null; then
  brew tap "$tap_name" "file://$work/tap"
fi
brew trust --tap "$tap_name"
tap=$(brew --repository "$tap_name")

test_gramwave() {
  local formula="$tap_name/gramwave"
  local version=${tag#v}
  local package_version
  package_version=$(brew info --json=v2 "$formula" | jq -er '.formulae[0].versions.stable')
  if [[ "$package_version" == "$version" ]]; then
    brew test "$formula"
  else
    # Historical tap revisions test against the package version, including the rehearsal suffix.
    test "$package_version" = "$version.1"
    local prefix
    prefix=$(brew --prefix "$formula")
    test "$("$prefix/bin/gramwave" --version)" = "gramwave $version"
  fi
}

if [[ "$mode" == merge ]]; then
  brew bottle --merge --write --no-commit --no-all-checks "$work"/metadata/*.json
  git -C "$tap" add -- Formula
  git -C "$tap" -c user.name=github-actions[bot] \
    -c user.email=41898282+github-actions[bot]@users.noreply.github.com \
    commit --amend --no-edit
  git -C "$tap" bundle create "$dist/tap.bundle" -1 main
  exit
fi

case "$arch" in
  x86_64_linux) test "$(uname -m)" = x86_64 ;;
  arm64_linux) test "$(uname -m)" = aarch64 ;;
  arm64_sequoia)
    test "$(uname -m)" = arm64
    test "$(sw_vers -productVersion | cut -d. -f1)" = 15
    ;;
  *) exit 2 ;;
esac
formulae=(gramwave-tdlib gramwave)
if [[ "$arch" == arm64_sequoia ]]; then
  formulae=(gramwave)
  export MACOSX_DEPLOYMENT_TARGET=15.0
else
  test "$(getconf GNU_LIBC_VERSION)" = "glibc 2.39"
fi

if [[ "$mode" == build ]]; then
  umask 077
  config=$(mktemp)
  trap 'rm -f "$config"' EXIT
  cat > "$config"
  umask 022

  cd "$dist"
  for name in "${formulae[@]}"; do
    formula="$tap_name/$name"
    if [[ "$name" == gramwave-tdlib && $(cat "$work/tdlib-bottles") == false ]]; then
      brew install "$formula"
    else
      HOMEBREW_GRAMWAVE_TELEGRAM_CONFIG="$config" brew install --build-bottle "$formula"
      brew bottle --no-rebuild --json \
        --root-url="https://github.com/mag7ster/gramwave/releases/download/$tag" "$formula"
      metadata=("$name"--*.bottle.json)
      test "${#metadata[@]}" -eq 1
      bottle=$(jq -e --arg arch "$arch" 'to_entries | if length == 1 then .[0].value.bottle.tags[$arch] else error("expected one bottle") end' "${metadata[0]}")
      local_name=$(jq -er '.local_filename' <<< "$bottle")
      asset_name=$(jq -er '.filename' <<< "$bottle")
      mv -- "$local_name" "$asset_name"
    fi
  done
  exit
fi

test "$mode" = verify
metadata=$(mktemp -d)
trap 'rm -rf "$metadata"' EXIT
for bottle in "$dist"/*.bottle.json; do
  jq --arg url "file://$dist" 'map_values(.bottle.root_url = $url)' \
    "$bottle" > "$metadata/${bottle##*/}"
done
brew bottle --merge --write --no-commit --no-all-checks "$metadata"/*.json

if [[ "$arch" == arm64_sequoia ]]; then
  formula="$tap_name/gramwave"
  brew uninstall --force "$formula"
  brew install "$formula"
  prefix=$(brew --prefix "$formula")
  jq -e '.poured_from_bottle' "$prefix/INSTALL_RECEIPT.json"
  brew linkage --test "$formula"
  test_gramwave
  executable="$prefix/libexec/Gramwave.app/Contents/MacOS/gramwave"
  test "$(lipo -archs "$executable")" = arm64
  exit
fi

cellar=$(brew --cellar)
mkdir -p "$cellar"
baseline=$(du -sB1 "$cellar" | cut -f1)
brew info --json=v2 --installed > "$metadata/before.json"

brew install "$tap_name/gramwave"
brew info --json=v2 --installed | jq --slurpfile before "$metadata/before.json" '
  ($before[0].formulae | map(.full_name)) as $existing |
  .formulae[] |
  select(.full_name as $name | $existing | index($name) == null) |
  if (.installed | length == 1 and .[0].poured_from_bottle == true)
  then .full_name
  else error("Expected one poured bottle for \(.full_name)")
  end
'
brew linkage --test "$tap_name/gramwave"
test_gramwave
brew linkage --test "$tap_name/gramwave-tdlib"
brew test "$tap_name/gramwave-tdlib"

deps=$(brew deps --full-name "$tap_name/gramwave")
if grep -Eq '(^|/)(llvm(@[^/]+)?|mesa|ffmpeg(@[^/]+)?|mpv|gramwave-mpv)$' <<< "$deps"; then
  echo "Unexpected dependency in Gramwave runtime tree" >&2
  exit 1
fi
bytes=$(( $(du -sB1 "$cellar" | cut -f1) - baseline ))
echo "Added to Cellar: $bytes bytes"
test "$bytes" -le 1342177280

gramwave=$(brew --prefix "$tap_name/gramwave")/bin/gramwave
linkage=$(ldd "$gramwave")
printf '%s\n' "$linkage"
grep -E 'libasound[.]so[.]2 => /' <<< "$linkage"
grep -E 'libtdjson[.]so[.]1[.]8[.]61 => .*/(opt|Cellar)/gramwave-tdlib/' <<< "$linkage"
if grep -Eq 'lib(mpv|avcodec|avformat|avutil|swresample|swscale)[.]so' <<< "$linkage"; then
  echo "Unexpected media library in Gramwave linkage" >&2
  exit 1
fi
test -x "$(brew --prefix glib)/bin/gio"
