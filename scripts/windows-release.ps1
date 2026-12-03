param(
    [Parameter(Mandatory)][string]$Target,
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Architecture
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$work = Join-Path $env:RUNNER_TEMP 'gramwave-release'
$dist = Join-Path $work 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$env:RUSTFLAGS = '-C target-feature=+crt-static'
$env:GRAMWAVE_TELEGRAM_CONFIG = Join-Path $work 'telegram.conf'
if ($env:DRY_RUN -eq 'true') {
    $env:TELEGRAM_CONFIG = "1" + [Environment]::NewLine + ('0' * 32)
}
if (!$env:TELEGRAM_CONFIG) { throw 'Set TELEGRAM_CONFIG in release-build' }

try {
    Set-Content -LiteralPath $env:GRAMWAVE_TELEGRAM_CONFIG -Value $env:TELEGRAM_CONFIG -Encoding ascii
    Remove-Item Env:TELEGRAM_CONFIG
    Copy-Item -LiteralPath assets/gramwave.ico -Destination "$work/gramwave.ico"
    '1 ICON "gramwave.ico"' | Set-Content "$work/gramwave.rc" -Encoding ascii
    Push-Location $work
    try {
        llvm-rc /fo gramwave.res gramwave.rc
    } finally {
        Pop-Location
    }
    $cargoOptions = @('--no-default-features', '--features', 'audio,webm-emoji,telegram,dx12,release-branding')
    cargo +stable rustc --release --locked --target $Target --bin gramwave-dev @cargoOptions -- "-Clink-arg=$work/gramwave.res"
} finally {
    Remove-Item -Force $env:GRAMWAVE_TELEGRAM_CONFIG -ErrorAction SilentlyContinue
}

$exe = Join-Path $dist "gramwave-windows-$Architecture.exe"
Copy-Item "target/$Target/release/gramwave-dev.exe" $exe
"WINDOWS_DIST=$dist" >> $env:GITHUB_ENV
