# HooK Live의 Electron 로그인 확인과 로컬 송출 시험

2026-12-17 · Windows x64 · 디버그 빌드

**TikTok 로그인만으로 방송을 시작하는 기능은 구현되지 않았다.** LIVE Studio에서 추출한 코드는 없다. HooK Live 전용 Electron 로그인 확인 절차를 새로 작성하고 기존 libobs 엔진을 각각 시험했다. 이 시험에서 LIVE Studio나 컴퓨터 유즈를 실행하지 않았고 외부 방송도 시작하지 않았다.

## 실행 결과

| 대상 | 실제로 검증한 결과 |
| --- | --- |
| 런타임 | 로컬 캐시의 Electron 45.5.0 배포 ZIP을 [공개 SHA-256](https://unpkg.com/electron@45.5.0/checksums.json)과 대조하고 디버그 빌드 옆에 설치했다. |
| Rust → Electron | [HooK 실행 코드](../crates/studio-app/src/tiktok.rs)에서 실제 Electron을 시작했다. 설정이 비어 있을 때 로그인 성공 처리 없이 종료했다. |
| Electron → 로컬 콜백 | [별도 시험용 진입점](../tests/electron-callback.cjs)에서 모의 인가 코드를 사용해 루프백 응답과 PKCE 일치를 검증했다. 실제 TikTok 계정은 사용하지 않았다. |
| 인증 서버 | [서버용 코드](../integrations/tiktok/verify.mjs)와 데스크톱의 응답 규격을 모의 응답으로 확인했다. 서버 배포나 실계정 토큰 교환은 하지 않았다. |
| HooK 엔진 → FFmpeg | 실제 libobs에서 360×640 단색 장면을 127.0.0.1로 전송하고 정지했다. 최종 수신 파일은 4.249초, H.264 영상 97프레임과 AAC 오디오 187프레임이었다. 마이크나 화면을 캡처하지 않았다. 오디오는 무음이며 음질 시험은 아니다. |
| 빌드와 회귀 검사 | studio-app과 smoke 빌드, Node 검사 13개, 설치된 Electron을 호출하는 Rust 검사 1개, git diff --check 통과. 실제 앱 창에서의 클릭 검증은 하지 않았다. |

콜백 시험과 송출 시험은 독립적이다. 모의 응답은 제품에 포함되지 않으며 실제 방송을 허용하지 않는다. 기존 [관측 기록](tiktok-studio-observation.md)은 사용자가 LIVE Studio에서 직접 진행한 별개 방송이다.

## 실제 계정 확인에 필요한 설정

- [TikTok 데스크톱 Login Kit](https://developers.tiktok.com/docs/en/login-kit-desktop)에 HooK 앱을 등록하고 콜백을 `http://127.0.0.1:3455/callback/`으로 설정한다. 요청 범위는 `user.info.basic`이다.
- 데스크톱에는 `HOOK_TIKTOK_CLIENT_KEY`와 운영자가 관리하는 HTTPS 인증 서버 주소 `HOOK_TIKTOK_EXCHANGE_URL`이 필요하다. 런타임과 두 설정이 갖춰진 경우에만 **송출 대상 → ＋ → 틱톡**에 로그인 확인 버튼이 보인다. 로그인은 시스템 브라우저에서 진행한다.
- 서버에는 같은 클라이언트 키와 서버 전용 `HOOK_TIKTOK_CLIENT_SECRET`이 필요하다. [서버 핸들러](../integrations/tiktok/verify.mjs)는 표준 Request와 환경 설정을 받아 Response를 반환한다. 실제 배포 시 요청 크기와 빈도를 제한하고 요청 본문·콜백 쿼리를 로그에 기록하지 않는다. [TikTok 코드 교환](https://developers.tiktok.com/docs/en/oauth-get-a-user-access-token) 결과에서 기본 권한을 확인한 뒤 성공 여부와 범위만 반환한다. 토큰이나 계정 식별자를 앱에 전송하지 않는다.
- 이 검사는 일회성이다. 로그인 유지, 계정 관리, 방송방 생성은 제공하지 않는다. [TikTok 공개 권한 목록](https://developers.tiktok.com/docs/en/tiktok-api-scopes)에서 일반 로그인으로 주 방송을 만들고 외부 인코더를 연결할 권한은 확인되지 않았다. 현재 [HooK 송출 코드](../crates/studio-app/src/main.rs#L552)는 기존처럼 서버 주소와 키를 요구한다.

## 재현

OBS가 준비된 이 PC의 프로젝트 루트에서 실행하는 명령이다. Electron ZIP 캐시가 없는 환경에서는 준비 스크립트의 `-Archive` 인자로 동일 버전의 공식 win32-x64 ZIP을 지정한다. 로컬 송출 시험에는 FFmpeg와 ffprobe가 필요하다.

```powershell
$debug = "$env:USERPROFILE/hook-live-build/target/debug"
cargo build --locked -p studio-app -p studio-engine --bin studio-app --bin smoke -j 2
./scripts/prepare-login.ps1 -OutDir $debug
node --test tests/*.test.mjs
$env:Path = "$debug;$env:Path"
cargo test -p studio-app --locked tiktok::tests::electron_rejects_missing_registration -- --ignored --exact
node scripts/check-login-output.mjs "$debug"
```

디버그 실행 파일 옆의 `hook-login` 폴더에만 Electron이 설치됐다. 로그인 소스 변경 후 준비 스크립트를 다시 실행하면 두 스크립트가 갱신된다. 설치 프로그램과 배포본은 변경하지 않았다.
