$ErrorActionPreference = 'Stop'

if (-not [Environment]::Is64BitOperatingSystem) {
    throw 'Yach requires 64-bit Windows.'
}

$package = @{
    PackageName   = $env:ChocolateyPackageName
    FileType      = 'exe'
    Url64bit      = 'https://github.com/yach-rs/yach/releases/download/@TAG@/yach-@VERSION@-windows-x86_64.exe'
    Checksum64    = '@INSTALLER_SHA256@'
    ChecksumType64 = 'sha256'
    SilentArgs    = '/S'
    ValidExitCodes = @(0)
}
Install-ChocolateyPackage @package
