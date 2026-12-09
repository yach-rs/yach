$ErrorActionPreference = 'Stop'

$version = $env:YACH_PACKAGE_VERSION
$tag = $env:RELEASE_TAG
$hash = (Get-FileHash "installer/yach-$version-windows-x86_64.exe" -Algorithm SHA256).Hash
New-Item -ItemType Directory -Force dist | Out-Null
$dist = (Resolve-Path dist).Path
$source = 'pkg/poseidon/packaging/windows/chocolatey'
$stage = Join-Path $env:RUNNER_TEMP 'yach-chocolatey'
New-Item -ItemType Directory -Force "$stage/tools" | Out-Null
foreach ($file in @('yach.nuspec', 'tools/chocolateyInstall.ps1', 'tools/chocolateyUninstall.ps1')) {
  $template = Get-Content -LiteralPath "$source/$file" -Raw
  $template.Replace('@VERSION@', $version).Replace('@TAG@', $tag).Replace('@INSTALLER_SHA256@', $hash) |
    Set-Content -LiteralPath "$stage/$file" -Encoding utf8
}
choco pack "$stage/yach.nuspec" --output-directory "$dist"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
if (-not (Test-Path -LiteralPath "$dist/yach.$version.nupkg" -PathType Leaf)) {
  throw 'Chocolatey package was not created'
}
