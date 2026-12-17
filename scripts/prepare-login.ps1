param(
    [Parameter(Mandatory = $true)][string]$OutDir,
    [string]$Archive
)
$ErrorActionPreference = 'Stop'
$version = '45.5.0'
$name = "electron-v$version-win32-x64.zip"
$hash = '20155c8b8aa5b1f575f3757bdf21490e0bac2f19a65a26ce9ba99bcf9f2c69bd'
if (!$Archive) {
    $cache = Join-Path $env:LOCALAPPDATA 'electron/Cache'
    $Archive = Get-ChildItem -LiteralPath $cache -Filter $name -Recurse -File -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty FullName
}
if (!$Archive) { throw "Provide -Archive from https://github.com/electron/electron/releases/download/v$version/$name" }
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $Archive).Hash -ne $hash) { throw 'Electron archive checksum mismatch.' }
$dest = Join-Path $OutDir 'hook-login'
if (!(Test-Path -LiteralPath $dest)) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory((Resolve-Path -LiteralPath $Archive).Path, $dest)
} elseif (!(Test-Path -LiteralPath "$dest/version") -or (Get-Content -Raw -LiteralPath "$dest/version").Trim() -ne $version) {
    throw 'Use a fresh output directory for a different Electron version.'
}
$appDir = Join-Path $dest 'login'
New-Item -ItemType Directory -Path $appDir -Force | Out-Null
foreach ($file in 'main.cjs', 'login.cjs') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot "../crates/studio-app/login/$file") -Destination $appDir
}
Write-Output "HooK login runtime ready ($version)"
