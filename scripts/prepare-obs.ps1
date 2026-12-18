# OBS 공식 배포본을 실행 폴더(target\debug 등)에 놓는다.
#
# libobs-rs 가 기대하는 배치: 실행 파일 옆에 obs.dll 등(bin\64bit 내용), data\, obs-plugins\.
# OBS 화면 프로그램(obs64.exe)만 빼고 복사한다. Qt 는 같이 놓는다: HooK Live 가 화면 스레드에 Qt 를
# 띄워, OBS 화면에 창을 붙이는 플러그인(obs-websocket, frontend-tools, VST 등)을 받아 준다
# (crates/studio-engine/src/ui.rs).
#
# 사용: .\scripts\prepare-obs.ps1 -ObsDir <zip 을 푼 폴더> -OutDir <실행 폴더> -LibobsDll <수정한 obs.dll>
param(
    [Parameter(Mandatory = $true)][string]$ObsDir,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [Parameter(Mandatory = $true)][string]$LibobsDll,
    # 브라우저 소스(CEF, 약 250MB)를 빼고 싶을 때만 준다.
    [switch]$NoBrowser
)

$ErrorActionPreference = 'Stop'
if (!(Test-Path -LiteralPath $LibobsDll -PathType Leaf)) { throw 'Run scripts/build-libobs.ps1 first.' }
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

# 본체: OBS 화면 실행 파일만 뺀다. Qt DLL 과 Qt 가 찾는 폴더(platforms, styles, imageformats,
# iconengines 등)는 실행 파일 옆에 그대로 있어야 한다.
# obs-frontend-api.dll 과 obs-scripting.dll 도 여기서 같이 복사된다. 플러그인과 스크립트가 프로그램에
# 말을 거는 길이라, HooK Live 가 그 뒤를 받아 준다(crates/studio-engine/src/frontend.rs).
Copy-Tree (Join-Path $ObsDir 'bin\64bit') $OutDir @('obs64.*', '*.pdb', 'obs.dll') @()
Copy-Item -LiteralPath $LibobsDll -Destination (Join-Path $OutDir 'obs.dll') -Force
& python -I "$PSScriptRoot\..\tests\obs-data-paths.py" $OutDir
if ($LASTEXITCODE) { throw 'OBS data path regression. Check the patched obs.dll.' }

# 플러그인은 두 곳에 나눠 놓는다.
#   obs-plugins\64bit  엔진이 켜질 때 libobs-wrapper 가 제 스레드에서 불러온다.
#   obs-plugins\qt     Qt 화면에 붙는 것. HooK Live 가 화면 스레드에서 불러온다(plugins.rs).
#                      Qt 로 만든 창은 만든 스레드에 매이므로 여기 것을 64bit 에 두면 안 된다.
# rtmp-services 는 넣지 않는다. 서비스 목록 대신 직접 넣은 RTMP(S) 주소를 쓴다(context-notes.md).
$qtPlugins = @('frontend-tools', 'obs-websocket', 'obs-vst', 'decklink-output-ui', 'decklink-captions', 'aja-output-ui')
$pluginSkip = @('rtmp-services*', '*.pdb') + ($qtPlugins | ForEach-Object { "$_.dll" })
$pluginSkipDirs = @()
# data\obs-studio 는 OBS 화면 프로그램의 자료다. 플러그인 창이 쓰는 글자(locale)만 아래에서 따로 놓는다.
$dataSkipDirs = @('rtmp-services', 'obs-studio')
if ($NoBrowser) {
    $pluginSkip += @('obs-browser*', 'chrome_*', 'libcef*', 'libEGL*', 'libGLESv2*', 'vk_swiftshader*', 'vulkan-1*',
        '*.pak', '*.bin', '*.dat')
    $pluginSkipDirs += 'locales'
    $dataSkipDirs += 'obs-browser'
}

Copy-Tree (Join-Path $ObsDir 'obs-plugins\64bit') (Join-Path $OutDir 'obs-plugins\64bit') $pluginSkip $pluginSkipDirs
Copy-Tree (Join-Path $ObsDir 'data') (Join-Path $OutDir 'data') @('*.pdb') $dataSkipDirs

$qtDir = Join-Path $OutDir 'obs-plugins\qt'
New-Item -ItemType Directory -Force $qtDir | Out-Null
foreach ($name in $qtPlugins) {
    $dll = Join-Path $ObsDir "obs-plugins\64bit\$name.dll"
    if (Test-Path $dll) { Copy-Item $dll $qtDir -Force }
    # 예전 배치에서 64bit 에 놓였던 것이 남아 있으면 두 번 불려 오므로 지운다.
    $old = Join-Path $OutDir "obs-plugins\64bit\$name.dll"
    if (Test-Path $old) { Remove-Item $old -Force }
}

# 플러그인 창의 "확인", "취소" 같은 글자는 OBS 화면 프로그램의 번역 표에서 나온다.
$locale = Join-Path $OutDir 'data\obs-studio\locale'
New-Item -ItemType Directory -Force $locale | Out-Null
foreach ($f in 'en-US.ini', 'ko-KR.ini') {
    Copy-Item (Join-Path $ObsDir "data\obs-studio\locale\$f") $locale -Force
}

# Lua 스크립트의 `require "obslua"` 는 실행 파일 옆에서 obslua.dll 을 찾는다.
Copy-Item (Join-Path $ObsDir 'data\obs-scripting\64bit\obslua.dll') $OutDir -Force

$global:LASTEXITCODE = 0
"OBS 배치 끝: $OutDir"
