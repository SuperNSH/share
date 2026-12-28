$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$sdk = (Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" |
    Sort-Object FullName | Select-Object -Last 1).DirectoryName
$work = Join-Path $env:RUNNER_TEMP 'share-target'
$app = Join-Path $work 'app'
New-Item -ItemType Directory -Force (Join-Path $app 'Assets') | Out-Null
Copy-Item "$env:WINDIR\System32\where.exe" (Join-Path $app 'App.exe')
$png = [Convert]::FromBase64String('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==')
foreach ($logo in 'Square150x150Logo.png', 'Square44x44Logo.png', 'StoreLogo.png') {
    [IO.File]::WriteAllBytes((Join-Path $app "Assets\$logo"), $png)
}
Set-Content -Encoding UTF8 (Join-Path $app 'AppxManifest.xml') @'
<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10" xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10" xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities" IgnorableNamespaces="uap rescap">
  <Identity Name="SuperNSH.ShareTargetTest" Publisher="CN=ShareTargetTest" Version="1.0.0.0" ProcessorArchitecture="x64"/>
  <Properties>
    <DisplayName>Share target test</DisplayName>
    <PublisherDisplayName>Share target test</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
  </Properties>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.17763.0" MaxVersionTested="10.0.26100.0"/>
  </Dependencies>
  <Resources>
    <Resource Language="en-us"/>
  </Resources>
  <Applications>
    <Application Id="App" Executable="App.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="Share target test" Description="Share target test" BackgroundColor="transparent" Square150x150Logo="Assets\Square150x150Logo.png" Square44x44Logo="Assets\Square44x44Logo.png"/>
    </Application>
  </Applications>
  <Capabilities>
    <rescap:Capability Name="runFullTrust"/>
  </Capabilities>
</Package>
'@

$plain = Join-Path $work 'plain.msix'
$shared = Join-Path $work 'shared.msix'
& "$sdk\makeappx.exe" pack /o /d $app /p $plain | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makeappx pack failed: $LASTEXITCODE" }
& (Join-Path $root 'templates\windows\add-share-target.ps1') -Package $plain -Out $shared

$certificate = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=ShareTargetTest' -CertStoreLocation Cert:\CurrentUser\My
$public = Join-Path $work 'test.cer'
Export-Certificate -Cert $certificate -FilePath $public | Out-Null
Import-Certificate -FilePath $public -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
& "$sdk\signtool.exe" sign /fd SHA256 /sha1 $certificate.Thumbprint $shared
if ($LASTEXITCODE -ne 0) { throw "signtool failed: $LASTEXITCODE" }

Add-AppxPackage -Path $shared
try {
    $name = (Get-AppxPackage -Name 'SuperNSH.ShareTargetTest').PackageFullName
    $installed = Get-AppxPackageManifest -Package $name
    $categories = $installed.Package.Applications.Application.Extensions.Extension.Category
    if ($categories -notcontains 'windows.shareTarget') { throw "no share target: $categories" }
    Write-Output 'Windows registered the share target'
}
finally {
    Get-AppxPackage -Name 'SuperNSH.ShareTargetTest' | Remove-AppxPackage
}
