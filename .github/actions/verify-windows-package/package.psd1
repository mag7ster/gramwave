@{
    Architecture = @{
        x64 = 'IMAGE_FILE_MACHINE_AMD64'
        arm64 = 'IMAGE_FILE_MACHINE_ARM64'
    }
    Required = @{
        'Windows GUI subsystem' = 'IMAGE_SUBSYSTEM_WINDOWS_GUI'
        'embedded application icon' = 'Type: GROUP_ICON \(ID 14\)'
    }
    ForbiddenDllPrefixes = @(
        'tdjson'
        'libssl'
        'libcrypto'
        'zlib'
        'vcruntime'
        'msvcp'
        'dxcompiler'
        'dxil'
    )
}
