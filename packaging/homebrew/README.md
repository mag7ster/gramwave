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
codesign --verify --deep --strict "$check_dir/Gramwave.app"
"$check_dir/Gramwave.app/Contents/MacOS/gramwave" --version
"$check_dir/Gramwave.app/Contents/MacOS/gramwave" --demo
```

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
