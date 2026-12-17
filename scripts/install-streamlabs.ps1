#Requires -Version 5.1
# r144 / OBS 32.1.0. Only the official archive and matching OBS resources.
[CmdletBinding(DefaultParameterSetName='Local')]
param(
    [Parameter(Mandatory,ParameterSetName='Local')][string]$Bin,
    [Parameter(Mandatory,ParameterSetName='Online')][string]$Runtime,
    [Parameter(ParameterSetName='Online')][switch]$UpgradeOnly,
    [string]$HookHome = (Join-Path $env:APPDATA 'HooK Live')
)
$ErrorActionPreference = 'Stop'
function Get-StreamlabsFileDigest([string]$Path) {
    # A packaged app can inherit a PSModulePath without Get-FileHash.
    $sha = [Security.Cryptography.SHA256]::Create()
    $stream = $null
    try {
        $stream = [IO.File]::OpenRead($Path)
        return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '')
    } finally {
        if ($stream) { $stream.Dispose() }
        $sha.Dispose()
    }
}
function Get-StreamlabsTreeDigest([string]$Root) {
    $folder = (Get-Item -LiteralPath $Root).FullName.TrimEnd('\')
    $rows = @(Get-ChildItem -LiteralPath $folder -Recurse -File -Force | ForEach-Object {
        "$($_.FullName.Substring($folder.Length + 1)) $(Get-StreamlabsFileDigest $_.FullName)"
    })
    [array]::Sort($rows, [StringComparer]::Ordinal)
    $bytes = [Text.Encoding]::UTF8.GetBytes(($rows -join [char]10))
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $digest = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '') }
    finally { $sha.Dispose() }
    return $digest
}
$original = 'BDF4D1685C28C264E461E22A918ACEADEA06A357E758AA0BE7E92404B6CA1F51'
$corrected = '1510A890CB94F16C5BE4C56A631B3B3D4C8B1090A2917D20A96FC7E9FFD092EA'
$fixHash = 'CA9A28A43C45DC7B8277D6A624A35783A8D2120FAE18221116E1DB96437EF4EF'
$addon = 'HooK-Live-Streamlabs-r144-hook1.zip'
$archiveHash = '51724CECDE87DA12ED91EBC71C7716FB4F6C1284050195D4AF7840CED4993B7D'
$moduleName = 'sl-browser-plugin.dll'
$dest = Join-Path $HookHome 'plugins\sl-browser-plugin'
$upgrade = $false
if (Test-Path -LiteralPath $dest) {
    $installed = Join-Path $dest 'bin\64bit'
    $digest = Get-StreamlabsTreeDigest $installed
    if ($digest -eq $corrected) { return }
    if ($digest -ne $original) {
        if ($UpgradeOnly) { return }
        throw 'Existing Streamlabs installation preserved. Check the version before continuing.'
    }
    $upgrade = $true
} elseif ($UpgradeOnly) { return }
$stage = Join-Path $HookHome ('.streamlabs-' + [Guid]::NewGuid().ToString('N'))
$target = Join-Path $stage 'bin\64bit'
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    New-Item -ItemType Directory -Path "$stage\bin","$stage\data","$HookHome\plugins" -Force | Out-Null
    if ($upgrade) {
        Copy-Item -LiteralPath $installed -Destination $target -Recurse
    } elseif ($PSCmdlet.ParameterSetName -eq 'Local') {
        if ((Get-StreamlabsTreeDigest $Bin) -notin @($original,$corrected)) { throw 'Unexpected local r144 files.' }
        Copy-Item -LiteralPath $Bin -Destination $target -Recurse
    } else {
        $archive = Join-Path $stage 'plugin.zip'
        $url = 'https://slobs-cdn.streamlabs.com/obsplugin/package/slplugin-32.1.0-3436ea4da61b3fda2779420b636a72c4680b3f59-signed.zip'
        $ProgressPreference = 'SilentlyContinue'
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $archive -TimeoutSec 60 -MaximumRedirection 0
        if ((Get-StreamlabsFileDigest $archive) -ne 'B9797363EBB5D96AD7FBAE9FB819F775D5FABD2005C05D5E642C32F245CD447A') {
            throw 'Streamlabs archive verification failed.'
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory($archive, $target)
        Remove-Item -LiteralPath $archive
        $cef = Join-Path $Runtime 'obs-plugins\64bit'
        foreach ($file in 'chrome_100_percent.pak','chrome_200_percent.pak','icudtl.dat','resources.pak','v8_context_snapshot.bin','locales') {
            Copy-Item -LiteralPath (Join-Path $cef $file) -Destination $target -Recurse
        }
        New-Item -ItemType Directory -Path "$target\platforms" | Out-Null
        foreach ($file in 'qwindows.dll','qminimal.dll') {
            Copy-Item -LiteralPath "$Runtime\platforms\$file" -Destination "$target\platforms"
        }
    }
    $digest = Get-StreamlabsTreeDigest $target
    if ($digest -eq $original) {
        $bundle = Join-Path $PSScriptRoot $addon
        if (!(Test-Path -LiteralPath $bundle)) {
            if ($UpgradeOnly) { throw 'Missing offline update package.' }
            $bundle = Join-Path $stage 'fix.zip'
            $ProgressPreference = 'SilentlyContinue'
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
            Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/BNAENTK/hook-live/releases/download/v0.2.0/$addon" -OutFile $bundle -TimeoutSec 60
        }
        if ((Get-StreamlabsFileDigest $bundle) -ne $archiveHash) { throw 'HooK add-on verification failed.' }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($bundle)
        try {
            [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry($moduleName), "$target\$moduleName", $true)
        } finally { $zip.Dispose() }
        if ($bundle -eq "$stage\fix.zip") { Remove-Item -LiteralPath $bundle }
    }
    if ((Get-StreamlabsTreeDigest $target) -ne $corrected -or (Get-StreamlabsFileDigest "$target\$moduleName") -ne $fixHash) {
        throw 'Unexpected plugin or OBS runtime. Expected r144-hook1 with OBS 32.1.0.'
    }
    if ($upgrade) {
        if ((Get-StreamlabsTreeDigest $installed) -ne $original) { throw 'Plugin changed during update.' }
        [IO.File]::Replace("$target\$moduleName", "$installed\$moduleName", "$stage\original.dll")
    } else {
        [IO.Directory]::Move($stage, $dest)
    }
} finally {
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
}
Write-Output 'HooK Live Streamlabs r144-hook1 installed.'
