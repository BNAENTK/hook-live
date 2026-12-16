# OBS 공식 배포본을 실행 폴더(target\debug 등)에 놓는다.
#
# libobs-rs 가 기대하는 배치: 실행 파일 옆에 obs.dll 등(bin\64bit 내용), data\, obs-plugins\.
# OBS 화면(Qt)용 파일과 OBS 본체 안에서만 도는 플러그인은 빼고 복사한다.
#
# 사용: .\scripts\prepare-obs.ps1 -ObsDir <zip 을 푼 폴더> -OutDir <실행 폴더>
param(
    [Parameter(Mandatory = $true)][string]$ObsDir,
    [Parameter(Mandatory = $true)][string]$OutDir,
    # 브라우저 소스(CEF, 약 250MB)를 빼고 싶을 때만 준다.
    [switch]$NoBrowser
)

$ErrorActionPreference = 'Stop'
foreach ($d in 'bin\64bit', 'data', 'obs-plugins\64bit') {
    if (-not (Test-Path (Join-Path $ObsDir $d))) { throw "OBS 폴더에 $d 가 없다: $ObsDir" }
}
New-Item -ItemType Directory -Force $OutDir | Out-Null

# robocopy 는 복사한 것이 있으면 종료 코드 1~7 을 낸다. 8 이상만 실패다.
function Copy-Tree($from, $to, $xf, $xd) {
    $a = @($from, $to, '/E', '/NFL', '/NDL', '/NJH', '/NJS', '/NP')
    if ($xf) { $a += '/XF'; $a += $xf }
    if ($xd) { $a += '/XD'; $a += $xd }
    & robocopy @a | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "복사 실패($LASTEXITCODE): $from" }
}

# 본체: OBS 화면 실행 파일과 Qt 는 뺀다.
Copy-Tree (Join-Path $ObsDir 'bin\64bit') $OutDir `
    @('obs64.*', 'Qt6*', '*frontend*', 'obs-scripting*', '*.pdb') `
    @('platforms', 'imageformats', 'styles', 'iconengines', 'tls', 'generic', 'networkinformation')

# 브라우저 플러그인(obs-browser.dll)은 이 네 파일이 있어야 불러와진다. Qt 창은 띄우지 않는다.
if (-not $NoBrowser) {
    foreach ($f in 'obs-frontend-api.dll', 'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Widgets.dll') {
        Copy-Item (Join-Path $ObsDir "bin\64bit\$f") $OutDir -Force
    }
}

# 플러그인: OBS 화면에 붙는 것은 뺀다. 브라우저(CEF)는 -NoBrowser 를 줄 때만 뺀다.
$pluginSkip = @('frontend-tools*', 'obs-websocket*', 'decklink*', 'aja*', 'obs-vst*', 'obs-webrtc*', '*.pdb')
$pluginSkipDirs = @()
$dataSkipDirs = @('obs-studio', 'obs-scripting', 'frontend-tools', 'obs-websocket', 'decklink', 'decklink-output-ui',
    'decklink-captions', 'aja', 'aja-output-ui', 'obs-vst', 'obs-webrtc')
if ($NoBrowser) {
    $pluginSkip += @('obs-browser*', 'chrome_*', 'libcef*', 'libEGL*', 'libGLESv2*', 'vk_swiftshader*', 'vulkan-1*',
        '*.pak', '*.bin', '*.dat')
    $pluginSkipDirs += 'locales'
    $dataSkipDirs += 'obs-browser'
}

Copy-Tree (Join-Path $ObsDir 'obs-plugins\64bit') (Join-Path $OutDir 'obs-plugins\64bit') $pluginSkip $pluginSkipDirs
Copy-Tree (Join-Path $ObsDir 'data') (Join-Path $OutDir 'data') @('*.pdb') $dataSkipDirs

$global:LASTEXITCODE = 0
"OBS 배치 끝: $OutDir"
