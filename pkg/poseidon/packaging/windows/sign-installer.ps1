$ErrorActionPreference = 'Stop'

if ($env:GITHUB_ACTIONS -ne 'true') { throw 'Run signing on a disposable GitHub runner' }
$version = $env:YACH_PACKAGE_VERSION
if (-not $version) { throw 'Set YACH_PACKAGE_VERSION' }
if (-not $env:WINDOWS_SIGNING_PFX -or -not $env:WINDOWS_SIGNING_PASSWORD) {
  throw 'Set WINDOWS_SIGNING_PFX and WINDOWS_SIGNING_PASSWORD'
}
$installer = Join-Path $PWD "dist\yach-$version-windows-x86_64.exe"
$sdkBin = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$signtool = Get-ChildItem "$sdkBin\*\x64\signtool.exe" | Sort-Object FullName -Descending | Select-Object -First 1
if (-not $signtool) { throw 'Windows SDK SignTool not found' }

$pfx = Join-Path $env:RUNNER_TEMP "yach-$([guid]::NewGuid()).pfx"
$certificate = $null
$public = $null
$store = [System.Security.Cryptography.X509Certificates.X509Store]::new('Root', 'CurrentUser')
try {
  [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WINDOWS_SIGNING_PFX))
  $password = ConvertTo-SecureString $env:WINDOWS_SIGNING_PASSWORD -AsPlainText -Force
  $certificate = Import-PfxCertificate -FilePath $pfx -CertStoreLocation Cert:\CurrentUser\My -Password $password
  & $signtool.FullName sign /fd SHA256 /sha1 $certificate.Thumbprint /tr http://timestamp.digicert.com /td SHA256 $installer
  if ($LASTEXITCODE -ne 0) { throw 'Installer signing failed' }

  # Trust the public certificate only on this disposable runner, for verification.
  $store.Open('ReadWrite')
  $public = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new($certificate.RawData)
  $store.Add($public)
  & $signtool.FullName verify /pa $installer
  if ($LASTEXITCODE -ne 0) { throw 'Installer signature verification failed' }
  if ((Get-AuthenticodeSignature $installer).SignerCertificate.Thumbprint -ne $certificate.Thumbprint) {
    throw 'Installer signer does not match the Yach signing certificate'
  }
} finally {
  if ($public) { $store.Remove($public) }
  $store.Dispose()
  if ($certificate) { Remove-Item "Cert:\CurrentUser\My\$($certificate.Thumbprint)" -DeleteKey }
  if (Test-Path $pfx) { Remove-Item $pfx }
}
