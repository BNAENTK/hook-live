# release 빌드를 설치 파일 하나로 묶는다.
#
# 먼저 해 둘 것:
#   cargo build --release -p studio-app
#   .\scripts\prepare-obs.ps1 -ObsDir <OBS zip 을 푼 폴더> -OutDir <target\release> -LibobsDll <수정한 obs.dll>
#
# 사용: .\scripts\package.ps1 -ReleaseDir <target\release> -OutDir <결과 폴더> [-MakeNsis <makensis.exe>]
#
# 결과: <OutDir>\HooK-Live-Setup-<판>.exe, 그리고 설치될 파일을 모은 <OutDir>\stage.
# 경로에 한글이 있으면 makensis 가 못 읽을 수 있어서 OutDir 은 영문 경로로 준다.
param(
    [Parameter(Mandatory = $true)][string]$ReleaseDir,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [string]$MakeNsis,
    # Visual C++ 런타임 DLL 이 있는 폴더. 안 주면 설치된 Visual Studio 에서 찾는다.
    [string]$CrtDir,
    [ValidatePattern('^[A-Fa-f0-9]{40}$')][string]$SigningThumbprint,
    [ValidatePattern('^https?://')][string]$TimestampServer
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
if ($SigningThumbprint) {
    $certificate = Get-ChildItem Cert:\CurrentUser\My,Cert:\LocalMachine\My -CodeSigningCert |
        Where-Object { $_.Thumbprint -eq $SigningThumbprint -and $_.HasPrivateKey -and
            $_.NotBefore -le (Get-Date) -and $_.NotAfter -gt (Get-Date) } | Select-Object -First 1
    if (-not $certificate) { throw '지정한 코드 서명 인증서 또는 개인 키가 없습니다.' }
} elseif ($TimestampServer) { throw '타임스탬프 서버를 지정할 때는 서명 인증서도 필요합니다.' }

function Set-HookLiveSignature([string]$File) {
    if (-not $SigningThumbprint) { return }
    $options = @{ FilePath=$File; Certificate=$certificate; HashAlgorithm='SHA256' }
    if ($TimestampServer) { $options.TimeStampServer = $TimestampServer }
    $result = Set-AuthenticodeSignature @options
    $check = Get-AuthenticodeSignature -LiteralPath $File
    if ($result.Status -ne 'Valid' -or $check.Status -ne 'Valid' -or
        $check.SignerCertificate.Thumbprint -ne $SigningThumbprint -or
        ($TimestampServer -and -not $check.TimeStamperCertificate)) {
        throw "서명 검증 실패: $File ($($check.Status))"
    }
}
$utf8 = New-Object Text.UTF8Encoding($true)

foreach ($f in 'studio-app.exe', 'obs.dll', 'data', 'obs-plugins') {
    if (-not (Test-Path (Join-Path $ReleaseDir $f))) { throw "release 폴더에 $f 가 없다. 빌드와 prepare-obs.ps1 을 먼저 돌린다: $ReleaseDir" }
}
if (-not $MakeNsis) { $MakeNsis = (Get-Command makensis -ErrorAction SilentlyContinue).Source }
if (-not $MakeNsis -or -not (Test-Path $MakeNsis)) { throw 'makensis.exe 를 찾지 못했다. -MakeNsis 로 경로를 준다.' }
$version = (Get-Content (Join-Path $root 'crates\studio-app\tauri.conf.json') -Raw -Encoding UTF8 | ConvertFrom-Json).version
$workspace = (& cargo metadata --offline --locked --no-deps --format-version 1 --manifest-path "$root\Cargo.toml" | ConvertFrom-Json)
$apps = @($workspace.packages | Where-Object name -in @('studio-app','studio-engine'))
if ($apps.Count -ne 2 -or ($apps | Where-Object version -ne $version)) { throw 'Cargo and Tauri versions differ.' }

# 1. 설치될 파일을 한 폴더에 모은다. cargo 가 만든 중간 파일은 뺀다.
$stage = Join-Path $OutDir 'stage'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $stage | Out-Null
foreach ($folder in 'data','obs-plugins','platforms','styles','imageformats','iconengines') {
    if (!(Test-Path "$ReleaseDir\$folder")) { throw "Missing runtime directory: $folder" }
    & robocopy "$ReleaseDir\$folder" "$stage\$folder" /E /XJ /NFL /NDL /NJH /NJS /NP /XD rtmp-services /XF rtmp-services.dll *.pdb *.log *.dmp *.bak *.tmp *.dpapi .env* | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "복사 실패($LASTEXITCODE)" }
}
Get-ChildItem -LiteralPath $ReleaseDir -File | Where-Object { $_.Extension -eq '.dll' -or $_.Name -in @('obs-amf-test.exe','obs-ffmpeg-mux.exe','obs-nvenc-test.exe','obs-qsv-test.exe') } | Copy-Item -Destination $stage
Copy-Item "$PSScriptRoot\install-streamlabs.ps1" $stage
Set-HookLiveSignature (Join-Path $stage 'obs.dll')
& python -I "$root\tests\obs-data-paths.py" $stage
if ($LASTEXITCODE) { throw 'OBS shutdown check failed. Rebuild obs.dll with scripts/build-libobs.ps1.' }
Copy-Item "$root\patches\obs-32.1.0-empty-data-paths.patch" $stage
# The compatibility DLL comes with source and notices. The browser helpers
# remain an optional download directly from Streamlabs.
$addon = 'HooK-Live-Streamlabs-r144-hook1.zip'
$addonPath = Join-Path $ReleaseDir $addon
if (!(Test-Path -LiteralPath $addonPath)) {
    throw "Download $addon from the HooK Live v0.2.0 release into $ReleaseDir before packaging."
}
$pin = (Select-String -Path "$PSScriptRoot\install-streamlabs.ps1" -Pattern '^\$archiveHash = ''([A-Fa-f0-9]{64})''').Matches.Groups[1].Value
if (!$pin -or (Get-FileHash -LiteralPath $addonPath).Hash -ne $pin) { throw 'HooK add-on hash mismatch.' }
Copy-Item -LiteralPath $addonPath -Destination $stage
Copy-Item (Join-Path $ReleaseDir 'studio-app.exe') (Join-Path $stage 'HooK Live.exe')
Set-HookLiveSignature (Join-Path $stage 'HooK Live.exe')

# 2. Visual C++ 런타임. OBS 와 이 프로그램이 쓰는데, 깔려 있지 않은 PC 가 있다.
if (-not $CrtDir) {
    $CrtDir = Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT", `
        "$env:ProgramFiles\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT" -Directory -ErrorAction SilentlyContinue |
        Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
}
if ($CrtDir -and (Test-Path $CrtDir)) { Copy-Item (Join-Path $CrtDir '*.dll') $stage }
else { Write-Warning 'Visual C++ 런타임을 찾지 못해 넣지 않았다. 런타임이 없는 PC 에서는 프로그램이 켜지지 않는다.' }

# 3. 라이선스와 들어 있는 프로그램 목록.
Copy-Item (Join-Path $root 'COPYING') (Join-Path $stage 'COPYING.txt')
Copy-Item (Join-Path $root 'licenses\Pretendard-OFL.txt') $stage
Push-Location $root
try { $crates = & cargo tree --locked -p studio-app --prefix none -e normal --format '{p} | {l}' 2>$null }
finally { Pop-Location }
if ($LASTEXITCODE -ne 0 -or -not $crates) { throw 'cargo tree 로 꾸러미 목록을 뽑지 못했다.' }
# 같은 꾸러미가 여러 번 나오고, 이 저장소의 것은 뒤에 경로가 붙는다.
$crates = $crates | ForEach-Object { ($_ -replace ' \(\*\)$', '' -replace ' \([^)]*\)', '').Trim() } | Where-Object { $_ } | Sort-Object -Unique
$notice = (Get-Content (Join-Path $root 'THIRD-PARTY.md') -Raw -Encoding UTF8).TrimEnd() + "`r`n`r`n" + ($crates -join "`r`n") + "`r`n"
[IO.File]::WriteAllText((Join-Path $stage 'THIRD-PARTY.txt'), $notice, $utf8)

# 4. 설치 파일. 스크립트와 아이콘은 영문 경로로 옮겨서 준다.
$nsi = Join-Path $OutDir 'hook-live.nsi'
$icon = Join-Path $OutDir 'icon.ico'
Copy-Item (Join-Path $root 'installer\hook-live.nsi') $nsi -Force
Copy-Item (Join-Path $root 'crates\studio-app\icons\icon.ico') $icon -Force
$files = Get-ChildItem $stage -Recurse -File -Force
if ($files | Where-Object { $_.Name -match '(?i)\.(log|dmp|bak|tmp|dpapi)$|^\.env|^sl-browser|^tiktok-.*\.md$' }) { throw 'Unexpected private or external file in installer.' }
$sizeKb = [int](($files | Measure-Object Length -Sum).Sum / 1KB)
$setup = Join-Path $OutDir "HooK-Live-Setup-$version.exe"
& $MakeNsis /V2 "/DSTAGE=$stage" "/DOUTFILE=$setup" "/DICON=$icon" "/DVERSION=$version" "/DSIZEKB=$sizeKb" $nsi
if ($LASTEXITCODE -ne 0) { throw "makensis 실패($LASTEXITCODE)" }
Set-HookLiveSignature $setup
Remove-Item $nsi, $icon -Force
"설치 파일: $setup ($([int]((Get-Item $setup).Length / 1MB)) MB, 설치 뒤 $([int]($sizeKb / 1KB)) MB)"
