# HooK Live

OBS 엔진(`libobs`)으로 돌아가는 Windows 용 방송 송출 프로그램이다. 화면은 Rust(Tauri 2)로 새로 만들었다.

아직 초기 판(0.2.1)이다. 실제 방송에 쓰기 전에 충분히 시험해 보기 바란다.

## 할 수 있는 것

- 장면과 소스: 모니터, 프로그램 창, 게임, 웹캠·캡처 카드, 웹 페이지, 그림, 영상, 글자 등 13가지
- 미리보기 위에서 직접 옮기기, 크기 바꾸기, 자르기(Alt + 끌기), 회전
- 소스 설정과 필터(OBS 의 것을 그대로 쓴다), 장면 전환 효과
- 오디오 믹서에서 음량·음소거·레벨·모니터링과 소스별 싱크 보정
- 스튜디오 모드에서 대기 장면을 준비한 뒤 현재 출력으로 전환
- 녹화(mp4, mkv)와 RTMP 송출. 여러 곳에 동시에 보낼 수 있다
- 가로·세로 화면을 서로 다른 비트레이트로 동시 송출하고 두 방향을 개별 파일에 동시 녹화
- 다시보기 버퍼로 최근 장면 저장, OBS Virtual Camera로 기본 화면 전달
- 송출 전 화면·소리·대상 점검, 방송 중 경과 시간·누락 프레임·연결 상태 확인
- 전역 단축키, 장면 묶음 내보내기·가져오기, OBS 장면 모음 가져오기
- 편집: 실행 취소·다시 실행, 복사·붙여넣기·복제, 묶음, 장면 안에 장면, 맞춤선·안전 영역, 정렬, 수치 입력 변형, 혼합 모드
- 스크린샷, 프로젝터·멀티뷰, 영상 소스 재생 조작, 장면 묶음과 프로필 여러 개
- 인코더 세부 설정(CBR·VBR·CQP, 키프레임, 출력 크기), 파일 나누기, mkv→mp4 옮겨 담기, 오디오 트랙, 송출 지연
- 좌우 균형, 모노, 눌러서 말하기, 스팅어·장면별 전환, 통계 창, 자동 장면 전환
- 유튜브·트위치·치지직 계정 연동(제목·카테고리·스트림 키), 채팅 창
- 장면 템플릿, 글자 꾸밈, GIPHY 스티커, 배경음악, 워터마크

서버 주소와 스트림 키를 직접 넣을 수 있다. 수동으로 저장한 스트림 키는 Windows DPAPI로 암호화한다. Streamlabs 플러그인이 설치된 경우 TikTok은 스트림 키를 입력할 필요가 없다.

## TikTok 로그인 송출

1. **방송 → 송출 대상 → 틱톡**을 누른다. 처음 연결할 때는 이 경로로 들어가야 로그인 단추가 먼저 보인다.
2. **TikTok LIVE** 패널의 **Log In & Get Started**를 눌러 브라우저에서 Streamlabs에 로그인한다. HooK Live로 돌아와 **방송 설정**에서 TikTok을 연결한다. 계정별 LIVE 권한이 필요하다. 이미 연결했고 켜 둔 수동 대상이 없으면 메인 화면의 **TikTok 송출 설정**으로 바로 들어갈 수 있다. v0.2.0에서 처음에 **No destinations connected**가 나오면 **Close**로 설정 창을 닫아 로그인 버튼을 표시한다.
3. 기본 출력 영상과 오디오를 확인한다. TikTok만 선택하고 **Title**에 제목을 쓴다. **Category**에서 카테고리를 검색해 고른 뒤 **Audience Type**을 확인한다. **Everyone**은 전체 공개다. **Confirm & Go Live**를 누르면 실제 방송이 시작된다.
4. HooK Live에서 **송출 중지**를 누른다. 이 경로는 HooK에 저장된 다른 채널을 함께 송출하지 않는다.

설치 중 **TikTok LIVE · Streamlabs 공식 서버에서 다운로드**를 선택하거나 HooK Live에서 **송출 대상 → 틱톡 → 키 없이 연결 · Streamlabs 설치**를 누른다. 앱에서 설치했다면 완전히 종료한 뒤 다시 연다. 설치 파일에는 메모리 누수를 수정한 [r144-hook1 DLL과 소스](integrations/streamlabs/README.md)가 포함된다. 신규 설치는 Windows PowerShell 5.1로 Streamlabs 공식 서버에서 r144 보조 파일을 받고 OBS 32.1.0 구성과 합쳐 전체 파일의 SHA-256을 검사한다. 자동 업데이트는 이미 설치된 원본 r144가 검증된 경우에만 다운로드 없이 DLL을 갱신한다. 네트워크 오류나 검증 실패 시 기존 파일을 보존한다.

OBS 플러그인과 스크립트의 일반 송출은 저장된 대상을 사용한다. TikTok 설정 패널을 열면 OBS 공용 서비스 변경·시작 콜백은 해당 패널 전용으로 바뀐다. 이때 다른 플러그인에서 동시에 송출을 시작하지 않는다. 패널을 닫으면 일회성 설정은 만료되고 일반 송출 경로가 복원된다.

플랫폼 계정 연동은 각 플랫폼의 공식 API 만 쓴다. 쓰려면 그 플랫폼의 개발자 콘솔에서 앱을 등록해 받은 클라이언트 ID(유튜브·치지직은 시크릿도)를 **연동** 화면에 넣어야 한다. 시크릿과 로그인 토큰도 DPAPI 로 암호화해 이 PC 에만 둔다. 이 기능은 아직 실제 계정으로 충분히 확인하지 못했다. SOOP 은 공식 API 가 없어 채팅 창만 연다.

## 첫 리허설

1. **설정 → 영상 → 세로 화면(9:16)도 함께 출력**을 켠 다음 **두 화면 보기**에서 가로·세로 배치를 확인한다.
2. **스튜디오 모드**를 켜고 현재 출력과 다른 장면을 고른다. 왼쪽에서 준비한 뒤 **출력으로 전환 →**을 누르면 두 방향 모두 바뀐다. 현재 출력 장면 자체나 공유 소스·믹서를 수정하면 즉시 반영된다.
3. **녹화 시작** 옆에서 **가로+세로**를 고른다. 같은 시각 이름의 파일 두 개가 저장되고 세로 파일에는 `vertical`이 붙는다. 두 인코더는 차례로 시작하므로 편집할 때 시작 시점에 약간의 차이가 날 수 있다.
4. **송출 시작**을 눌러 실제 출력 장면, 켜진 대상과 예상 업로드 대역폭을 확인한다. 리허설만 할 때는 이 창에서 취소한다.

[네 방송 프로그램과의 비교 및 로컬 송출 검증 결과](research/studio-comparison.md)

### 클립과 가상 카메라

- **설정 → 녹화 → 다시보기 길이**를 5~120초 사이로 지정한다. **다시보기 켜기**를 누르고 2초가 지난 뒤부터 **클립 저장**이 가능하다. 녹화 폴더에 기본 화면과 소리를 MKV로 저장한다. 기본 길이는 30초이고 메모리 제한은 256MB다. 키프레임과 수집 시간에 따라 길이가 달라진다.
- **가상 카메라 시작**을 누른 뒤 받는 앱에서 **OBS Virtual Camera**를 선택한다. 현재 기본 출력 영상만 전달한다. 소리는 받는 앱에서 별도로 설정한다. 장치가 없다면 [OBS의 Windows 등록 안내](https://obsproject.com/kb/virtual-camera-troubleshooting)를 따른 뒤 HooK Live를 다시 연다.
- **설정 → 단축키**에서 클립 저장, 다시보기 켜기·끄기, 가상 카메라 시작·중지를 지정할 수 있다. 송출을 중지해도 녹화, 다시보기, 가상 카메라는 각자 계속 작동한다.
- 수동으로 연결할 때는 **송출 대상 → 틱톡**에서 **키로 연결**을 선택한다. 플러그인이 없으면 수동 연결창이 바로 열린다. [LIVE 센터](https://livecenter.tiktok.com/activity/obs_onboarding)에서 받은 서버 주소와 키를 입력한다.
- [선택 사항인 TikTok 로그인 확인](research/tiktok-electron-check.md)은 별도 Electron 런타임과 HooK용 Login Kit 설정을 준비한 빌드에서만 표시된다. 계정 확인만 수행하며 자동으로 방송을 시작하지 않는다.

## 구성

```
crates/studio-app     화면. Tauri 2, ui/ 의 순수 HTML·CSS·JS (npm 없음)
crates/studio-engine  libobs 를 감싼 층. 장면·소스·소리·출력·미리보기
installer/            설치 파일(NSIS) 스크립트
scripts/              OBS 파일 놓기, 설치 파일 묶기
```

OBS 엔진과 플러그인은 고치지 않고 OBS Studio 32.1.0 공식 배포본을 그대로 쓴다. 이 저장소에는 들어 있지 않다.

## 빌드

필요한 것: Windows 10/11 64비트, Rust(msvc), Visual Studio Build Tools, Microsoft Edge WebView2.

1. [OBS Studio 32.1.0](https://github.com/obsproject/obs-studio/releases/tag/32.1.0) 의 `OBS-Studio-32.1.0-Windows-x64.zip` 을 받아 푼다.
2. 빌드한다.

   ```powershell
   cargo build -p studio-app
   ```

3. OBS 파일을 실행 폴더에 놓는다(처음 한 번).

   ```powershell
   .\scripts\prepare-obs.ps1 -ObsDir <zip 을 푼 폴더> -OutDir .\target\debug
   ```

4. `target\debug\studio-app.exe` 를 실행한다.

화면 없이 엔진만 시험하려면 `cargo run -p studio-engine --bin smoke` 를 쓴다.

OBS 파일을 준비한 뒤 `cargo run --locked -p studio-engine --bin smoke -- --studio`로 두 단색 장면의 전환·저장·복원, 세로 단독 및 동시 녹화, 클립 저장을 검사한다. 송출 전 점검 로직은 Node.js 24에서 `node --test tests/broadcast.test.mjs`로 시험할 수 있다.

### 설치 파일

[NSIS 3](https://nsis.sourceforge.io)이 필요하다. 패키징 전에 [HooK-Live-Streamlabs-r144-hook1.zip](https://github.com/BNAENTK/hook-live/releases/download/v0.2.0/HooK-Live-Streamlabs-r144-hook1.zip)을 받아 압축을 풀지 않고 아래 명령의 ReleaseDir에 넣는다. 패키징 과정에서 SHA-256을 확인한다.

```powershell
cargo build --release -p studio-app
.\scripts\prepare-obs.ps1 -ObsDir <zip 을 푼 폴더> -OutDir .\target\release
.\scripts\package.ps1 -ReleaseDir .\target\release -OutDir <결과 폴더>
```

Windows 인증서 저장소에 코드 서명 인증서와 개인 키가 있으면 패키지 명령에 `-SigningThumbprint <지문>`과 선택 사항인 `-TimestampServer <주소>`를 지정한다. 실행 파일과 설치 파일에 SHA-256 서명을 적용하고 검증한다. 지문을 지정하지 않으면 서명하지 않는다.

## 자료가 놓이는 곳

- 설정: `%APPDATA%\HooK Live\settings.json`
- 장면 묶음과 프로필: `%APPDATA%\HooK Live\collections`, `profiles` (지운 것은 그 안의 `.trash`)
- 기록: `%APPDATA%\HooK Live\logs`
- 녹화: `%USERPROFILE%\Videos\HooK Live`

## 라이선스

GNU General Public License 3판 또는 그 뒤 판이다. 전문은 [COPYING](COPYING) 에 있다. 보증은 없다.

같이 쓰는 프로그램과 그 라이선스는 [THIRD-PARTY.md](THIRD-PARTY.md) 에 적었다.

OBS 는 OBS Project 의 상표다. HooK Live 는 OBS Project 와 관계가 없고, 그쪽에서 보증하지 않는다.
