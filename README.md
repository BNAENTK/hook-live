# HooK Live

OBS 엔진(`libobs`)으로 돌아가는 Windows 용 방송 송출 프로그램이다. 화면은 Rust(Tauri 2)로 새로 만들었다.

아직 초기 판(0.1.0)이다. 실제 방송에 쓰기 전에 충분히 시험해 보기 바란다.

## 할 수 있는 것

- 장면과 소스: 모니터, 프로그램 창, 게임, 웹캠·캡처 카드, 웹 페이지, 그림, 영상, 글자 등 13가지
- 미리보기 위에서 직접 옮기기, 크기 바꾸기, 자르기(Alt + 끌기), 회전
- 소스 설정과 필터(OBS 의 것을 그대로 쓴다), 장면 전환 효과
- 오디오 믹서: 음량, 음소거, 레벨, 모니터링
- 녹화(mp4, mkv)와 RTMP 송출. 여러 곳에 동시에 보낼 수 있다
- 가로 화면과 세로 화면을 따로 꾸며 동시에 내보내기
- 전역 단축키, 장면 묶음 내보내기·가져오기, OBS 장면 모음 가져오기

송출은 서버 주소와 스트림 키를 붙여 넣는 방식이다. 스트림 키는 Windows DPAPI 로 암호화해 이 PC 에만 둔다.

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

### 설치 파일

[NSIS 3](https://nsis.sourceforge.io) 이 필요하다.

```powershell
cargo build --release -p studio-app
.\scripts\prepare-obs.ps1 -ObsDir <zip 을 푼 폴더> -OutDir .\target\release
.\scripts\package.ps1 -ReleaseDir .\target\release -OutDir <결과 폴더>
```

## 자료가 놓이는 곳

- 설정과 장면: `%APPDATA%\HooK Live`
- 기록: `%APPDATA%\HooK Live\logs`
- 녹화: `%USERPROFILE%\Videos\HooK Live`

## 라이선스

GNU General Public License 3판 또는 그 뒤 판이다. 전문은 [COPYING](COPYING) 에 있다. 보증은 없다.

같이 쓰는 프로그램과 그 라이선스는 [THIRD-PARTY.md](THIRD-PARTY.md) 에 적었다.

OBS 는 OBS Project 의 상표다. HooK Live 는 OBS Project 와 관계가 없고, 그쪽에서 보증하지 않는다.