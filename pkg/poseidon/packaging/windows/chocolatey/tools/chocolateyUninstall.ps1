$ErrorActionPreference = 'Stop'

$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Yach'
if (-not (Test-Path -LiteralPath $key)) { return }

$location = Get-ItemPropertyValue -LiteralPath $key -Name InstallLocation
$uninstaller = Join-Path $location 'uninstall.exe'
if (-not (Test-Path -LiteralPath $uninstaller -PathType Leaf)) {
    throw "Yach uninstaller not found: $uninstaller"
}

Uninstall-ChocolateyPackage -PackageName $env:ChocolateyPackageName -FileType 'exe' `
    -SilentArgs '/S' -File $uninstaller -ValidExitCodes @(0)
