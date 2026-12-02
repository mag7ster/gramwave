param(
    [Parameter(Mandatory)][string]$Target,
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Architecture,
    [Parameter(Mandatory)][string]$Tag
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
    magick -background none assets/gramwave.svg -define icon:auto-resize=256,128,64,48,32,16 "$work/gramwave.ico"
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
$metadata = llvm-readobj --file-headers --coff-imports $exe | Out-String
$machine = if ($Architecture -eq 'arm64') { 'ARM64' } else { 'AMD64' }
if ($metadata -notmatch "IMAGE_FILE_MACHINE_$machine") { throw 'Unexpected PE architecture' }
if ($metadata -notmatch 'IMAGE_SUBSYSTEM_WINDOWS_GUI') { throw 'Expected a GUI executable' }
if ($metadata -match '(?im)^\s*Name:\s*(tdjson|libssl|libcrypto|zlib|vcruntime|msvcp|dxcompiler|dxil)[^\s]*\.dll') {
    throw 'Found a DLL dependency outside the Windows system runtime'
}

$env:PATH = "$env:SystemRoot/System32;$env:SystemRoot"
$startParameters = @{ FilePath = $exe; ArgumentList = '--version'; WorkingDirectory = $dist; RedirectStandardOutput = "$work/version.txt" }
$process = Start-Process @startParameters -Wait -PassThru
if ($process.ExitCode -ne 0 -or (Get-Content "$work/version.txt" -Raw).Trim() -ne "gramwave $($Tag.Substring(1))") {
    throw 'Standalone Gramwave version check failed'
}
"WINDOWS_DIST=$dist" >> $env:GITHUB_ENV
