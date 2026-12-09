$ErrorActionPreference = 'Stop'

$version = $env:YACH_PACKAGE_VERSION
$tag = $env:RELEASE_TAG
if ($tag -notmatch '^v?\d+\.\d+\.\d+$') { throw "Invalid release tag: $tag" }
$installerHash = (Get-FileHash "installer/yach-$version-windows-x86_64.exe" -Algorithm SHA256).Hash
$stage = Join-Path $env:RUNNER_TEMP 'yach-winget'
New-Item -ItemType Directory -Force $stage, dist | Out-Null
foreach ($template in Get-ChildItem 'pkg/poseidon/packaging/windows/winget/*.yaml') {
  $manifest = Get-Content -LiteralPath $template.FullName -Raw
  $manifest.Replace('@VERSION@', $version).Replace('@TAG@', $tag).Replace('@INSTALLER_SHA256@', $installerHash) |
    Set-Content -LiteralPath "$stage/$($template.Name)" -Encoding utf8
}
Compress-Archive -Path "$stage/*.yaml" -DestinationPath "dist/yach-$version-winget.zip"
