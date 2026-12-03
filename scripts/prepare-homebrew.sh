#!/usr/bin/env bash
set -euo pipefail

tag=$1
version=${tag#v}
tap_name=mag7ster/gramwave
tap_url="https://github.com/mag7ster/homebrew-gramwave.git"
formula="$tap_name/gramwave"
tdlib="$tap_name/gramwave-tdlib"
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_FROM_API=1

brew tap "$tap_name" "$tap_url"
brew trust --tap "$tap_name"
tap=$(brew --repository "$tap_name")
if ! git -C "$tap" cat-file -e "$TAP_BASE^{commit}"; then
  git -C "$tap" fetch origin "$TAP_BASE"
fi
git -C "$tap" checkout -B main "$TAP_BASE"

current=$(brew info --json=v2 "$formula" | jq -er '.formulae[0].versions.stable')
newer=$(jq -n --arg version "$version" --arg current "$current" '
  def parts: split(".") | map(tonumber);
  ($version | parts) > ($current | parts)')
if [[ "$newer" != true && ( "$DRY_RUN" != true || "$version" != "$current" ) ]]; then
  echo "$tag must be newer than the tap version v$current" >&2
  exit 1
fi

url="https://github.com/mag7ster/gramwave/archive/refs/tags/$tag.tar.gz"
if [[ -n "$CANDIDATE_COMMIT" ]]; then
  url="https://github.com/mag7ster/gramwave/archive/$CANDIDATE_COMMIT.tar.gz"
fi
curl --fail --silent --show-error --location --retry 3 --output /work/source.tar.gz "$url"
sha=$(sha256sum /work/source.tar.gz | cut -d ' ' -f1)

formula_version=$version
# A rehearsal of the current release needs a distinct Homebrew package version.
if [[ "$newer" == false ]]; then
  formula_version="$version.1"
fi
brew bump-formula-pr --write-only --no-audit --url="$url" --sha256="$sha" --version="$formula_version" "$formula"

build_tdlib=false
if [[ "$BUILD_LINUX" == true ]]; then
  tdlib_info=$(brew info --json=v2 "$tdlib")
  if ! jq -e --slurpfile targets /repo/packaging/homebrew-targets.json '
    .formulae[0].bottle.stable.files as $bottles |
    all($targets[0][] | select(has("platform")); $bottles[.arch] != null)
  ' <<< "$tdlib_info" >/dev/null; then
    brew bump-revision --write-only --remove-bottle-block "$tdlib"
    build_tdlib=true
  fi
fi
printf '%s\n' "$build_tdlib" > /work/tdlib-bottles

git -C "$tap" add -- Formula
git -C "$tap" -c user.name=github-actions[bot] \
  -c user.email=41898282+github-actions[bot]@users.noreply.github.com \
  commit --allow-empty -qm "Package Gramwave $version"
git -C "$tap" bundle create /work/tap.bundle main
