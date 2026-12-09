$ErrorActionPreference = 'Stop'

$version = $env:YACH_PACKAGE_VERSION
if (-not $version) { throw 'Set YACH_PACKAGE_VERSION' }
New-Item -ItemType Directory -Force dist | Out-Null
$package = "$PWD\dist\yach-$version-windows-x86_64.exe"
$binary = "$PWD\target\release\yach.exe"
$nsis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
& $nsis /WX "/DOUTPUT=$package" "/DBINARY=$binary" "/DVERSION=$version" pkg/poseidon/packaging/windows/installer.nsi
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$entries = & "$env:ProgramFiles\7-Zip\7z.exe" l -slt $package
if ($LASTEXITCODE -ne 0 -or -not ($entries -match '^Path = (?:.*[\\/])?yach\.exe$')) {
  throw 'Could not inspect the Yach installer payload'
}
