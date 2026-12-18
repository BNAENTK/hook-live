# HooK Live 에 들어 있는 다른 사람의 프로그램

HooK Live 는 GNU General Public License 3판 또는 그 뒤 판(GPL-3.0-or-later)으로 내놓는 자유 소프트웨어다.
라이선스 전문은 같은 폴더의 `COPYING` 파일에 있다. 보증은 없다.

- HooK Live 소스 코드: https://github.com/BNAENTK/hook-live

설치 폴더에 포함된 프로그램은 각자의 라이선스를 따른다.

## 방송 엔진

HooK Live는 [OBS Studio 32.1.0 원본](https://github.com/obsproject/obs-studio/tree/5533a277e4400203b50114c993f89878d50a27b9)의 `libobs/obs.c`에서 마지막 데이터 경로를 지울 때 배열도 해제하도록 수정했다(2026-12-18). 설치 폴더에 `obs-32.1.0-empty-data-paths.patch`를 함께 제공한다. 해당 HooK Live 버전의 소스에서 `scripts/build-libobs.ps1`과 README의 빌드 절차를 확인할 수 있다.

| 이름 | 판 | 라이선스 | 소스 코드 |
| --- | --- | --- | --- |
| OBS Studio (libobs 와 플러그인) | 32.1.0 | GPL-2.0-or-later | https://github.com/obsproject/obs-studio (태그 32.1.0) |
| obs-browser | OBS 32.1.0 에 든 것 | GPL-2.0 | https://github.com/obsproject/obs-browser |
| obs-websocket | OBS 32.1.0 에 든 것 | GPL-2.0-or-later | https://github.com/obsproject/obs-websocket |
| Chromium Embedded Framework (CEF) | 127 | BSD-3-Clause | https://github.com/chromiumembedded/cef |
| FFmpeg | OBS 32.1.0 에 든 것 | GPL-2.0-or-later 로 빌드됨 | https://github.com/obsproject/obs-deps |
| x264 | OBS 32.1.0 에 든 것 | GPL-2.0-or-later | https://code.videolan.org/videolan/x264 |
| Qt 6 (Core, Gui, Widgets) | OBS 32.1.0 에 든 것 | LGPL-3.0 | https://code.qt.io |
| SRT, librist, libdatachannel, libcurl, zlib, LuaJIT 등 | OBS 32.1.0 에 든 것 | 각 프로젝트의 라이선스 | https://github.com/obsproject/obs-deps |

OBS Studio 를 만든 사람들의 이름은 `data\obs-studio\authors\AUTHORS` 에 있다.
OBS 는 OBS Project 의 상표다. HooK Live 는 OBS Project 와 관계가 없고, 그쪽에서 보증하지 않는다.

## 화면과 연결 코드

| 이름 | 라이선스 | 소스 코드 |
| --- | --- | --- |
| libobs-rs (libobs, libobs-wrapper) | GPL-3.0 | https://github.com/libobs-rs/libobs-rs |
| obs-sl-browser r144-hook1 (선택 기능, HooK Live 수정본) | GNU GPL v2, 수정 소스 및 라이선스는 HooK-Live-Streamlabs-r144-hook1.zip에 포함 | https://github.com/streamlabs/obs-sl-browser |
| Tauri | MIT 또는 Apache-2.0 | https://github.com/tauri-apps/tauri |
| Pretendard 글꼴 | SIL Open Font License 1.1 (전문은 `Pretendard-OFL.txt`) | https://github.com/orioncactus/pretendard |
| Microsoft Visual C++ 런타임 | Microsoft 재배포 조건 | — |

화면은 Windows 에 들어 있는 Microsoft Edge WebView2 로 그린다(설치 파일에는 들어 있지 않다).

## Rust 꾸러미

아래 목록은 설치 파일을 만들 때 `cargo tree` 로 뽑아 붙인다. 형식은 `이름 판 | 라이선스` 다.
