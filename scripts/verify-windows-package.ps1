param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Architecture,
    [Parameter(Mandatory)][string]$Tag
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$exe = (Resolve-Path -LiteralPath $Executable).Path
$metadata = llvm-readobj --file-headers --coff-imports --coff-resources $exe | Out-String
$machine = if ($Architecture -eq 'arm64') { 'ARM64' } else { 'AMD64' }
if ($metadata -notmatch "IMAGE_FILE_MACHINE_$machine") { throw 'Unexpected PE architecture' }
if ($metadata -notmatch 'IMAGE_SUBSYSTEM_WINDOWS_GUI') { throw 'Expected a GUI executable' }
if ($metadata -notmatch 'Type: GROUP_ICON \(ID 14\)') { throw 'Expected an embedded application icon' }
if ($metadata -match '(?im)^\s*Name:\s*(tdjson|libssl|libcrypto|zlib|vcruntime|msvcp|dxcompiler|dxil)[^\s]*\.dll') {
    throw 'Found a DLL dependency outside the Windows system runtime'
}

$env:PATH = "$env:SystemRoot/System32;$env:SystemRoot"
$versionFile = Join-Path $env:RUNNER_TEMP 'gramwave-version.txt'
$startParameters = @{ FilePath = $exe; ArgumentList = '--version'; WorkingDirectory = $env:RUNNER_TEMP; RedirectStandardOutput = $versionFile }
$process = Start-Process @startParameters -Wait -PassThru
if ($process.ExitCode -ne 0 -or (Get-Content $versionFile -Raw).Trim() -ne "gramwave $($Tag.Substring(1))") {
    throw 'Standalone Gramwave version check failed'
}
