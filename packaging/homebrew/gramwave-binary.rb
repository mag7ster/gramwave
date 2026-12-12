class Gramwave < Formula
  desc "Read-only Telegram music player"
  homepage "https://github.com/mag7ster/gramwave"
  version "@VERSION@"
  license "MIT"

  on_linux do
    on_intel do
      url "@BASE@/gramwave-linux-x86_64.tar.gz"
      sha256 "@LINUX_X64@"
    end
    on_arm do
      url "@BASE@/gramwave-linux-aarch64.tar.gz"
      sha256 "@LINUX_ARM@"
    end
    depends_on "alsa-lib"
    depends_on "glib"
    depends_on "mag7ster/gramwave/gramwave-tdlib"
    depends_on "openssl@3"
    depends_on "pipewire"
    depends_on "wayland"
  end

  on_macos do
    url "@BASE@/gramwave-macos-arm64.tar.gz"
    sha256 "@MACOS_ARM@"
    depends_on arch: :arm64
    depends_on macos: :sequoia
    depends_on "openssl@3"
  end

  def install
    if OS.mac?
      libexec.install "Gramwave.app"
      bin.write_exec_script libexec/"Gramwave.app/Contents/MacOS/gramwave"
    else
      bin.install "bin/gramwave"
      share.install Dir["share/*"]
    end
  end

  test do
    assert_path_exists HOMEBREW_PREFIX/"lib/alsa-lib/libasound_module_pcm_pipewire.so" if OS.linux?
    assert_equal "gramwave #{version}", shell_output("#{bin}/gramwave --version").strip
  end
end
