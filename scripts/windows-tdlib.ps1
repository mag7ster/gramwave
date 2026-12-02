param(
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Architecture
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$sourceCommit = '6d509061574d684117f74133056aa43df89022fc'
$sourceHash = '72ec4d4a0a575a7e836941cc6a7e70c5c770aea4a782739f7c803625b9c04722'
$vcpkgCommit = '19780d9cdf84d0944cf9a318666703b89ab6629c'
$work = Join-Path $env:RUNNER_TEMP 'tdlib-build'
$prefix = Join-Path $env:RUNNER_TEMP 'gramwave-tdlib'
$archive = Join-Path $work 'tdlib.tar.gz'
$triplet = "$Architecture-windows-static"
New-Item -ItemType Directory -Force $work | Out-Null
if (!(Test-Path "$prefix/lib/tdjson_static.lib")) {
    Invoke-WebRequest "https://github.com/tdlib/td/archive/$sourceCommit.tar.gz" -OutFile $archive
    if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $sourceHash) {
        throw 'TDLib source checksum mismatch'
    }
    tar -xf $archive -C $work

    $vcpkg = Join-Path $work 'vcpkg'
    git init $vcpkg
    git -C $vcpkg fetch --depth 1 https://github.com/microsoft/vcpkg.git $vcpkgCommit
    git -C $vcpkg checkout --detach FETCH_HEAD
    & "$vcpkg/bootstrap-vcpkg.bat" -disableMetrics
    & "$vcpkg/vcpkg.exe" install "openssl:$triplet" "zlib:$triplet" 'gperf:x64-windows-static' --disable-metrics
    $env:PATH = "$vcpkg/installed/x64-windows-static/tools/gperf;$env:PATH"
    gperf --version

    New-Item -ItemType Directory -Force "$prefix/lib" | Out-Null
    foreach ($library in @('libssl', 'libcrypto', 'zs')) {
        Copy-Item "$vcpkg/installed/$triplet/lib/$library.lib" "$prefix/lib"
    }

    $build = Join-Path $work 'build'
    $cmakeOptions = @(
        "-DCMAKE_TOOLCHAIN_FILE=$vcpkg/scripts/buildsystems/vcpkg.cmake"
        "-DVCPKG_TARGET_TRIPLET=$triplet"
        "-DCMAKE_INSTALL_PREFIX=$prefix"
        '-DCMAKE_POLICY_DEFAULT_CMP0091=NEW'
        '-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded'
        '-DBUILD_TESTING=OFF'
        '-DTD_ENABLE_LTO=OFF'
        '-DTD_ENABLE_MULTI_PROCESSOR_COMPILATION=ON'
        '-DTD_INSTALL_SHARED_LIBRARIES=OFF'
    )
    cmake -S "$work/td-$sourceCommit" -B $build -A $Architecture @cmakeOptions
    cmake --build $build --config Release --target tdjson_static --parallel 2
    $libraries = @(
        'tdjson_private', 'tdclient', 'tdcore', 'tdapi', 'tdmtproto', 'tdnet',
        'tddb', 'tdactor', 'tdsqlite', 'tde2e', 'tdutils', 'tdjson_static'
    )
    foreach ($library in $libraries) {
        $file = @(Get-ChildItem $build -Recurse -Filter "$library.lib")
        if ($file.Count -ne 1) { throw "Expected one $library.lib" }
        Copy-Item $file[0].FullName "$prefix/lib"
    }
}
"GRAMWAVE_TDLIB_DIR=$prefix" >> $env:GITHUB_ENV
