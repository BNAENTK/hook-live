# HooK Live용 Streamlabs OBS 플러그인 r144-hook1

2026-12-18 HooK Live 수정본. Streamlabs가 서명한 원본 DLL과 구분하기 위해 빌드 식별자에 `-hook1`을 붙였다.

- [원본 소스](https://github.com/streamlabs/obs-sl-browser/tree/3436ea4da61b3fda2779420b636a72c4680b3f59)의 `sl-browser-plugin.cpp`에서 로그 경로를 복사한 뒤 원본 메모리를 반환하도록 OBS의 `BPtr<char>`를 사용한다. [상위 프로젝트의 변경](https://github.com/streamlabs/obs-sl-browser/commit/5df482d0c1363de6377b458574d59119c7944669)과 같은 소유권 처리다. 경로의 길이는 Windows 계정마다 다를 수 있다.
- 배포 파일 `HooK-Live-Streamlabs-r144-hook1.zip`에는 수정된 DLL 하나와 해당 버전의 전체 소스, 빌드 설정, 라이선스와 의존성 고지가 포함된다. 원본 프로젝트의 GNU GPL v2를 따른다. 별도 다운로드하는 Streamlabs 브라우저 실행 파일은 수정하지 않는다.
- 새 설치에서는 공식 r144 ZIP의 SHA-256을 먼저 검사한다. HooK 수정 패키지, 교체할 DLL과 최종 66개 파일도 검사한다. 기존 r144 업데이트는 이미 검증한 원본 구성에서 DLL 하나만 교체한다. 사용자 설정과 다른 버전의 플러그인은 건드리지 않는다.

## 수정본 빌드

Windows x64, Visual Studio 2022 C++ Build Tools, SDK 10.0.26100.0, CMake 3.31과 7-Zip을 사용했다. 짧은 영문 경로에서 다음 명령을 실행한다. ZIP의 `source` 폴더는 CMake 빌드 정의와 변경 사항이 반영된 상태다.

```powershell
git clone --depth 1 --branch 32.1.0 --recurse-submodules https://github.com/obsproject/obs-studio.git obs
Copy-Item ./source ./obs/plugins/obs-sl-browser -Recurse
& ./source/CI/register_plugin.ps1 -ObsDir ./obs
curl.exe -fsSL https://obs-studio-deployment.s3-us-west-2.amazonaws.com/grpc-release-static-v1.58.0.7z -o grpc.7z
if ((Get-FileHash grpc.7z).Hash -ne '05DA08C01EBBF807950035375D622ED2100CC7E7A5F4D8E5EFD30290737B9ACC') { throw 'gRPC checksum mismatch' }
7z x grpc.7z -ogrpc_dist
$g = (Resolve-Path grpc_dist).Path
Set-Location obs
cmake -B build_ship --preset windows-x64 -A 'x64,version=10.0.26100.0' -DCMAKE_COMPILE_WARNING_AS_ERROR=OFF "-DProtobuf_DIR=$g/cmake" "-Dabsl_DIR=$g/lib/cmake/absl" "-DgRPC_DIR=$g/lib/cmake/grpc" "-Dutf8_range_DIR=$g/lib/cmake/utf8_range"
cmake --build build_ship --config RelWithDebInfo --target sl-browser-plugin --parallel 4
```

결과는 `build_ship/plugins/obs-sl-browser/RelWithDebInfo/sl-browser-plugin.dll`이다. 로컬 빌드는 도구 버전과 경로 등에 따라 해시가 바뀐다. 독자 빌드를 재배포할 때는 검증한 출력물의 DLL, ZIP, 전체 구성 해시를 `scripts/install-streamlabs.ps1`에 함께 갱신하고 본체도 다시 빌드한다.
