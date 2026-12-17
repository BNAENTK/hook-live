# Windows용 HooK Live Login Kit 시험

[TikTok 개발자 포털](https://developers.tiktok.com/)에서 시험용 Desktop 앱의 Sandbox를 만든다. Login Kit의 Desktop 콜백은 `http://127.0.0.1:3455/callback/`, 기본 권한은 `user.info.basic`이다. 계정 인증이 가능한지 일회성으로 확인한다. 스트림 키 발급이나 방송 시작은 포함하지 않는다.

## 실행 전

- [공식 Sandbox 안내](https://developers.tiktok.com/docs/en/add-a-sandbox)에 따라 Target users에서 본인 TikTok 계정을 추가한다. 본인 인증 시도 제한이 표시되면 재전송이나 입력을 반복하지 않는다. 사용자 등록이 끝나면 목록에서 계정을 확인한다.
- 개발 전용 빌드와 Node.js 24, Windows PowerShell 5.1과 .NET Framework 4.8이 필요하다. PowerShell 7 설치 여부나 PATH와 무관하게 시스템 PowerShell을 사용한다. 빌드 폴더에 studio-app.exe, OBS, scripts/prepare-login.ps1로 구성한 hook-login이 있어야 한다. 일반 사용자용 설치본에 이 시험 서버를 포함하지 않는다.
- 다음 명령은 hook-live에서 실행한다. 첫 번째는 모의 응답으로 시험하고, 두 번째는 실제 계정 확인용으로 실행한다.

```powershell
$build = "$env:USERPROFILE\hook-live-build\qa-plus\login-kit-20261217\app"
node integrations/tiktok/sandbox.mjs --self-test $build
node integrations/tiktok/sandbox.mjs "$build\studio-app.exe"
```

## Windows 로그인 유지 시험

기본 명령은 이전과 같은 일회성 검증이다. 개발판에서 로그인 유지를 쓰려면 실행할 프로세스에만 `HOOK_SANDBOX_PUBLIC_KEY`를 해당 Sandbox의 공개 Client key로 지정하고 아래와 같이 실행한다. 빌드에는 최신 Rust 앱과 `scripts/prepare-login.ps1`로 복사한 Electron 모듈이 모두 필요하다.

```powershell
node integrations/tiktok/sandbox.mjs "$build\studio-app.exe" --remember
```

1. ②에 같은 Sandbox의 Client secret을 입력한다. 이 개발용 키를 다음에도 쓰려면 저장 선택란을 체크한다. 체크하지 않으면 다시 실행할 때 개발용 키를 입력해야 한다. 개발용 키 저장과 크리에이터의 로그인 유지는 별개다.
2. 방송 → 틱톡 → TikTok 로그인에서 승인한다. ‘로그인 유지 중’ 표시를 확인한 뒤 창을 닫고 같은 실행 명령으로 재실행한다. 저장된 세션이 유효하면 브라우저 로그인 없이 상태가 복원된다. 시험용 앱 프로필은 매번 독립적이다.
3. ‘계정 연결 해제’는 계정 토큰을 로컬에서 삭제하고 TikTok에 권한 취소를 요청한다. 원격 해제 실패 안내가 나오면 TikTok 앱에서도 연결을 삭제한다. 수동 송출 대상과 개발용 키는 별도로 관리한다. 앱을 닫은 뒤 저장한 개발용 키만 지우려면 실행 명령 끝에 `--forget-developer`를 추가한다.

저장 위치는 Windows의 로컬 앱 데이터 아래 HooK Live/TikTokSandbox다. 계정 식별자와 액세스·갱신 토큰 및 만료 시간, 선택한 개발용 키를 서로 다른 DPAPI 레코드에 저장한다. 앱별로 구분하며 새 값은 임시 파일에 암호화한 뒤 교체한다. 토큰 자체를 화면에 보내지 않는다. 동일한 Windows 계정으로 실행되는 다른 프로그램까지 격리하는 방식은 아니다.

유지 모드는 앱 종료 시 서버도 닫는다. 실행별 인증 값과 해당 실행에 한정된 TLS 인증서를 사용한다. 시작 시, 상태 조회 시, 실행 중 4분마다 만료를 검사한다. 만료까지 5분 이하이면 공식 토큰 API에서 갱신하고 새 갱신 토큰을 저장한다. 통신 실패 시 기존 레코드는 유지한다. 검증 서버는 현재 Windows 개발용이며 공개 배포 전에 앱 키 보관, 사용자 분리, 권한 회수 및 보유 기간을 관리하는 운영 서버가 필요하다.

테스트는 `node --test tests/tiktok-login.test.mjs tests/tiktok-session.test.mjs`로 실행한다. Windows에서 `HOOK_TEST_APP_DIR`에 빌드 경로를 지정하면 Electron 상태 확인도 시험한다. 모의 시험은 임의의 앱 키와 임시 폴더만 사용한다.

## 일회성 실제 인증

1. 해당 Sandbox의 Credentials에서 눈 아이콘을 눌러 실제 값을 확인한다. 로컬 입력 창의 ①에는 왼쪽 Client key를, ②에는 오른쪽 Client secret을 붙여 넣는다. 공개 앱 키를 `HOOK_SANDBOX_PUBLIC_KEY`로 미리 지정했다면 ②만 입력한다. 비밀 키는 환경 변수나 명령줄에 넣지 않는다. 개발자 포털 비밀번호, 휴대폰 코드 또는 Production 값은 입력하지 않는다. 로그와 채팅으로 값을 전달하지 않는다.
2. 별도 프로필로 실행된 앱에서 방송 → 틱톡 → TikTok 로그인 확인을 선택한다. 기본 브라우저의 공식 TikTok 승인 화면에서 등록한 테스트 계정과 앱 이름, 권한을 확인한다.
3. 2분 안에 승인 후 HooK Live로 돌아간다. 앱의 로그인 확인 완료 표시와 검증 서버의 SANDBOX verification HTTP 200을 모두 확인한다. 브라우저가 돌아온 것만으로는 인증 완료가 아니다.
4. 앱을 닫으면 검증 서버가 종료된다. 15분이 지나면 검증 서버가 만료된다. 앱 설정은 별도 임시 폴더에 저장한다. 토큰은 보관하지 않으며 연결 해제는 필요한 경우 TikTok 앱의 연결 앱 권한에서 처리한다.

## 일회성 검증의 범위

검증 서버는 127.0.0.1 임의 포트에서 동작한다. 실행 중 발급한 인증서는 이 서버 연결에만 사용하고 Windows 인증서 저장소에는 설치하지 않는다. 시크릿은 입력 창에서 비공개 파이프로 검증 프로세스에 전달한다. 검증 서버만 TikTok의 공식 토큰 엔드포인트에 교환 요청을 하며 데스크톱 앱에는 성공 여부와 권한 이름만 전달한다. 서버는 실행당 최대 6회의 로컬 검증 요청을 허용한다. 인증 실패 시 자동 재시도하지 않는다.

## 인증 실패 진단

검증 서버의 `403`은 계정 확인 실패를 뜻한다. TikTok 응답이 HTTP 200이어도 본문에 OAuth 오류가 있으면 실패로 처리한다. 콘솔에는 상태 코드와 정해진 오류 분류만 표시한다. `invalid_client`가 나오면 같은 Sandbox의 키 쌍인지 확인한다.

2026-12-18 테스트에서 Node의 기본 폼 전송 형식에 `charset=UTF-8`이 붙으면 TikTok이 `invalid_request`를 반환했다. [공식 토큰 요청 형식](https://developers.tiktok.com/docs/en/oauth-get-a-user-access-token)에 따라 Content-Type을 `application/x-www-form-urlencoded`로 명시했다. `node --test tests/tiktok-login.test.mjs`에서 실제 요청으로 변환한 헤더와 본문을 검사한다.

## 실제 검증 결과

2026-12-18 Windows 격리 개발 빌드에서 로그인 유지 모드로 실제 인증 코드 교환과 저장을 검증했다. 앱과 로컬 서버를 종료한 뒤 Start-HooK-Login.cmd를 실행했다. 추가 로그인 없이 시작 시와 틱톡 연결창에서 모두 connected HTTP 200이 반환됐고 화면에 ‘로그인 유지 중’이 표시됐다. 토큰 만료 후 갱신과 원격 해제는 모의 응답으로 검증했다. 실제 연결은 유지했다.

개발용 키가 아직 없을 때만 별도 설정 화면을 열 수 있다. Windows 개발용 명령에 `--remember --setup-local`을 함께 지정하면 127.0.0.1의 임의 포트에 최대 5분간 입력 화면을 연다. 같은 출처에서 제출한 1회성 요청으로만 새 키를 설정한다. 기존 키를 조회하거나 덮어쓰는 기능은 없다.

2026-12-18 HooK Desktop Login Sandbox의 Target users에 테스트 계정 1개가 등록된 것을 확인했다. Windows 개발 빌드에서 일반 Chrome으로 Login Kit 인증을 진행했다. 콜백과 인증 코드 교환을 거쳐 검증 서버가 액세스 토큰, open_id, user.info.basic 권한을 확인했다. 서버의 `SANDBOX verification HTTP 200`과 앱의 ‘로그인 확인 완료’ 표시를 모두 확인했다. 로그인 유지, LIVE 송출 권한, 방송 시작, Production 심사는 이 시험에 포함하지 않았다.
