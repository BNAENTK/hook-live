# Build only the HooK Live obs.dll from a clean export. Leave the checkout untouched.
param(
    [Parameter(Mandatory = $true)][string]$ObsSource,
    [Parameter(Mandatory = $true)][string]$WorkDir,
    [string]$CMake = 'cmake'
)
$ErrorActionPreference = 'Stop'
$revision = '5533a277e4400203b50114c993f89878d50a27b9' # OBS 32.1.0
$patch = Join-Path $PSScriptRoot '..\patches\obs-32.1.0-empty-data-paths.patch'
if (Test-Path -LiteralPath $WorkDir) { throw 'Specify a new, short build directory outside the source tree.' }
$work = (New-Item -ItemType Directory -Path $WorkDir).FullName
$src = Join-Path $work 'src'
New-Item -ItemType Directory -Path "$src\.deps" -Force | Out-Null
& git -C $ObsSource archive --format=tar "--output=$work\obs.tar" $revision
if ($LASTEXITCODE) { throw 'OBS 32.1.0 source commit required.' }
# Skip Unix-only links (Windows tar cannot create them without extra privileges).
& tar -xf "$work\obs.tar" -C $src --exclude .github --exclude build-aux
if ($LASTEXITCODE) { throw 'OBS source extraction failed.' }
& git -C $src apply --whitespace=error $patch
if ($LASTEXITCODE) { throw 'OBS data path patch failed.' }

# Reuse verified dependency archives when available. CMake fetches missing ones.
$presets = (Get-Content "$src\CMakePresets.json" -Raw -Encoding UTF8 | ConvertFrom-Json).configurePresets
$deps = ($presets | Where-Object name -eq 'dependencies').vendor.'obsproject.com/obs-studio'.dependencies
foreach ($arch in 'x86','x64','qt6-x64') {
    $file = "windows-deps-2025-08-23-$arch.zip"
    $hash = $deps.prebuilt.hashes."windows-$arch"
    if ($arch -eq 'qt6-x64') {
        $file = 'windows-deps-qt6-2025-08-23-x64.zip'
        $hash = $deps.qt6.hashes.'windows-x64'
    }
    $zip = Join-Path $ObsSource ".deps\$file"
    if (Test-Path -LiteralPath $zip) {
        if ((Get-FileHash -LiteralPath $zip).Hash -ne $hash) { throw "Bad cached dependency: $file" }
        Copy-Item -LiteralPath $zip -Destination "$src\.deps"
    }
}
Push-Location -LiteralPath $work
try {
    & $CMake -S $src -B "$work\build" -G 'Visual Studio 17 2022' -A x64 '-DOBS_VERSION_OVERRIDE=32.1.0' '-DENABLE_PLUGINS=OFF' '-DENABLE_FRONTEND=OFF' '-DENABLE_SCRIPTING=OFF' '-DENABLE_UI=OFF'
    if ($LASTEXITCODE) { throw "OBS configure failed ($LASTEXITCODE)." }
    & $CMake --build "$work\build" --config RelWithDebInfo --target libobs --parallel 4
    if ($LASTEXITCODE) { throw "OBS build failed ($LASTEXITCODE)." }
} finally {
    Pop-Location
}
Copy-Item -LiteralPath "$work\build\libobs\RelWithDebInfo\obs.dll" -Destination $work
Get-FileHash -LiteralPath "$work\obs.dll"
