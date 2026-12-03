param(
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Architecture,
    [Parameter(Mandatory)][string]$Tag
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$dist = $env:WINDOWS_DIST
$work = Split-Path -Parent $dist
$exe = Join-Path $dist "gramwave-windows-$Architecture.exe"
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
