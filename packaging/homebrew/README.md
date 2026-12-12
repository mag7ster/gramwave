# Check Gramwave release archives locally

Use a machine with the same OS and architecture as the archive. Linux builds
use the Linuxbrew prefix and a glibc 2.39 build baseline. On Linux, install the
runtime dependencies declared by the tap, including its TDLib 1.8.61 package.

Download a CI rehearsal archive from the Gramwave repository:

```sh
case "$(uname -s):$(uname -m)" in
  Linux:x86_64) artifact=homebrew-x86_64_linux; platform=linux-x86_64 ;;
  Linux:aarch64) artifact=homebrew-arm64_linux; platform=linux-aarch64 ;;
  Darwin:arm64) artifact=homebrew-arm64_sequoia; platform=macos-arm64 ;;
  *) exit 1 ;;
esac
check_dir=$(mktemp -d)
gh run download RUN_ID -n "$artifact" -D "$check_dir"
tar -xzf "$check_dir/gramwave-$platform.tar.gz" -C "$check_dir"
```

With the tap's runtime dependencies installed, check the Linux binary:

```sh
ldd "$check_dir/bin/gramwave"
"$check_dir/bin/gramwave" --version
"$check_dir/bin/gramwave" --demo
```

On macOS, install `openssl@3` through Homebrew and run:

```sh
codesign --verify --deep --strict "$check_dir/gramwave/Gramwave.app"
"$check_dir/gramwave/Gramwave.app/Contents/MacOS/gramwave" --version
"$check_dir/gramwave/Gramwave.app/Contents/MacOS/gramwave" --demo
```

To check a Linux rehearsal installation before publishing, run the same Homebrew
check in a disposable container. Run from the Gramwave checkout used for the
rehearsal. It uses that run's tap snapshot to install TDLib and other dependencies.

```sh
chmod 755 "$check_dir"
mkdir "$check_dir/dist"
mv "$check_dir/gramwave-$platform.tar.gz" "$check_dir/dist/"
gh run download RUN_ID -n prepared-tap -D "$check_dir"
git clone --branch main "$check_dir/tap.bundle" "$check_dir/tap"
docker run --detach --rm --name gramwave-homebrew -e HOMEBREW_NO_AUTO_UPDATE=1 \
  -v "$check_dir:/work:ro" -v "$check_dir/dist:/work/dist:ro" \
  ghcr.io/homebrew/brew:7.0.16@sha256:af4248b6688e954119fc2f61fbd8a26ea85d309df91ac065913d423c57a04549 \
  sleep infinity
WORK="$check_dir" TAG=vX.Y.Z ARCHIVE_MODE=verify ARCHIVE_PLATFORM="$platform" \
  ansible-playbook -i localhost, packaging/homebrew/archives.yml
docker rm -f gramwave-homebrew
```

Replace `X.Y.Z` with the app version used by the rehearsal.

A rehearsal uses a test Telegram API pair. Use the published build for sign-in tests.
After the release and tap update are public, verify the standard installation:

```sh
brew tap mag7ster/gramwave
brew trust --tap mag7ster/gramwave
brew update
brew install mag7ster/gramwave/gramwave
brew test mag7ster/gramwave/gramwave
gramwave --demo
```

Use `brew upgrade mag7ster/gramwave/gramwave` if an older version is installed.
