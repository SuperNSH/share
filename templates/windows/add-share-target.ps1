param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = 'Stop'
$makeappx = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" |
    Sort-Object FullName | Select-Object -Last 1
if (-not $makeappx) { throw 'makeappx.exe not found: install the Windows SDK' }

$work = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
& $makeappx.FullName unpack /o /p $Package /d $work | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makeappx unpack failed: $LASTEXITCODE" }
foreach ($generated in 'AppxBlockMap.xml', '[Content_Types].xml', 'AppxSignature.p7x') {
    $file = Join-Path $work $generated
    if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file }
}

$path = Join-Path $work 'AppxManifest.xml'
$manifest = New-Object Xml
$manifest.Load($path)
$foundation = 'http://schemas.microsoft.com/appx/manifest/foundation/windows10'
$uap = 'http://schemas.microsoft.com/appx/manifest/uap/windows10'
$application = $manifest.Package.Applications.Application
$extensions = $application.ChildNodes | Where-Object { $_.LocalName -eq 'Extensions' }
if (-not $extensions) {
    $extensions = $application.AppendChild($manifest.CreateElement('Extensions', $foundation))
}
if (-not ($extensions.ChildNodes | Where-Object { $_.Category -eq 'windows.shareTarget' })) {
    $extension = $extensions.AppendChild($manifest.CreateElement('uap', 'Extension', $uap))
    $extension.SetAttribute('Category', 'windows.shareTarget')
    $target = $extension.AppendChild($manifest.CreateElement('uap', 'ShareTarget', $uap))
    $types = $target.AppendChild($manifest.CreateElement('uap', 'SupportedFileTypes', $uap))
    [void]$types.AppendChild($manifest.CreateElement('uap', 'SupportsAnyFileType', $uap))
    foreach ($format in 'Text', 'URI', 'StorageItems') {
        $element = $target.AppendChild($manifest.CreateElement('uap', 'DataFormat', $uap))
        $element.InnerText = $format
    }
}
$manifest.Save($path)

& $makeappx.FullName pack /o /d $work /p $Out | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makeappx pack failed: $LASTEXITCODE" }
Remove-Item -Recurse -Force -LiteralPath $work
