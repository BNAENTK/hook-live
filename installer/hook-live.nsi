; HooK Live 설치 파일 (NSIS 3).
;
; scripts\package.ps1 이 부른다. 직접 부를 때는 아래 값을 /D 로 준다.
;   STAGE    설치할 파일을 모아 둔 폴더
;   OUTFILE  만들 설치 파일 경로
;   ICON     아이콘(.ico)
;   VERSION  판 번호
;   SIZEKB   설치 뒤 크기(KB). "프로그램 추가/제거"에 보인다.
;
; 관리자 권한 없이 사용자 폴더에 설치한다. 설정과 장면(%APPDATA%\HooK Live)은 지울 때 남긴다.
;
; 자동 업데이트는 프로그램이 이 설치 파일을 "/S /RUN /D=<설치된 폴더>" 로 돌린 뒤 꺼진다
; (crates\studio-app\src\update.rs). 그래서 조용한 설치(/S)에서는 프로그램이 꺼질 때까지
; 기다렸다가 덮어쓰고, /RUN 이 있으면 끝난 뒤 프로그램을 다시 켠다.

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"

!ifndef STAGE
  !error "STAGE 를 주어야 한다"
!endif
!ifndef OUTFILE
  !define OUTFILE "HooK-Live-Setup.exe"
!endif
!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef SIZEKB
  !define SIZEKB 0
!endif

!define APP "HooK Live"
!define EXE "HooK Live.exe"
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\HooK Live"
!define WEBVIEW2 "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Name "${APP}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "Software\${APP}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "${APP} ${VERSION}"

!ifdef ICON
  !define MUI_ICON "${ICON}"
  !define MUI_UNICON "${ICON}"
!endif
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGE}\COPYING.txt"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Korean"

Function .onInit
  ; 화면을 그리는 WebView2 가 있는지 본다. Windows 11 과 요즘 Windows 10 에는 들어 있다.
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WEBVIEW2}" "pv"
  StrCmp $0 "" 0 found
  ReadRegStr $0 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW2}" "pv"
  StrCmp $0 "" 0 found
  ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW2}" "pv"
  StrCmp $0 "" 0 found
  IfSilent found
  MessageBox MB_OK|MB_ICONINFORMATION "이 PC 에 Microsoft Edge WebView2 런타임이 보이지 않습니다.$\r$\n설치는 계속되지만, 프로그램이 켜지지 않으면 Microsoft 사이트에서 WebView2 런타임을 받아 설치하세요."
  found:
FunctionEnd

; 스택에 놓인 파일을 쓸 수 있는지 본다. 결과를 스택에 남긴다: "0" 쓸 수 있다(또는 파일이 없다), "1" 잠겨 있다.
; 조용한 설치에서는 풀릴 때까지 최대 60초 기다린다(업데이트할 때 프로그램이 꺼지는 중이다).
Function WaitFree
  Exch $0
  Push $1
  Push $2
  StrCpy $2 0
  IfFileExists "$0" 0 wf_free
  wf_try:
    ClearErrors
    FileOpen $1 "$0" a
    IfErrors wf_busy
    FileClose $1
    Goto wf_free
  wf_busy:
    IfSilent 0 wf_locked
    IntOp $2 $2 + 1
    IntCmp $2 120 wf_locked 0 wf_locked
    Sleep 500
    Goto wf_try
  wf_locked:
    StrCpy $0 1
    Goto wf_end
  wf_free:
    StrCpy $0 0
  wf_end:
  Pop $2
  Pop $1
  Exch $0
FunctionEnd

Section "HooK Live"
  SectionIn RO

  ; 덮어 설치할 때 프로그램이 켜져 있으면 파일이 잠겨 있다.
  inst_check:
    Push "$INSTDIR\${EXE}"
    Call WaitFree
    Pop $0
    StrCmp $0 0 inst_free
    IfSilent inst_abort
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "HooK Live 가 켜져 있습니다. 끄고 '다시 시도'를 누르세요." IDRETRY inst_check
  inst_abort:
    Abort "HooK Live 가 켜져 있어 설치하지 못했습니다."
  inst_free:
  ; 웹 페이지 소스의 도우미 프로세스는 프로그램이 꺼진 뒤 1~2초 더 살아 있다. 그동안 이 파일들이 잠겨 있다.
  ; 조용한 설치에서는 물어볼 수 없으니 풀릴 때까지 기다린다. 화면이 있을 때는 설치 프로그램이 묻는다.
  IfSilent 0 inst_copy
  Push "$INSTDIR\obs-plugins\64bit\obs-browser-page.exe"
  Call WaitFree
  Pop $0
  StrCmp $0 0 0 inst_abort
  Push "$INSTDIR\obs-plugins\64bit\libcef.dll"
  Call WaitFree
  Pop $0
  StrCmp $0 0 0 inst_abort
  Push "$INSTDIR\obs.dll"
  Call WaitFree
  Pop $0
  StrCmp $0 0 0 inst_abort
  inst_copy:

  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*.*"
  ; Only upgrade a known existing r144 installation. Never download on silent update.
  IfFileExists "$APPDATA\HooK Live\plugins\sl-browser-plugin\bin\64bit\sl-browser-plugin.dll" 0 sl_upgrade_done
  nsExec::ExecToStack '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -File "$INSTDIR\install-streamlabs.ps1" -Runtime "$INSTDIR" -UpgradeOnly'
  Pop $0
  Pop $1
  StrCmp $0 "0" sl_upgrade_done
  DetailPrint "Streamlabs 업데이트 보류. 기존 플러그인을 유지합니다."
  IfSilent sl_upgrade_done
  MessageBox MB_OK|MB_ICONEXCLAMATION "Streamlabs를 갱신하지 못했습니다. HooK Live와 관련 프로그램을 완전히 종료하고 다시 설치하세요."
  sl_upgrade_done:
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}"
  CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\${EXE}"

  WriteRegStr HKCU "Software\${APP}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST}" "EstimatedSize" ${SIZEKB}
  WriteRegDWORD HKCU "${UNINST}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST}" "NoRepair" 1

  ; 업데이트로 돌린 것이면(/RUN) 프로그램을 다시 켠다. 조용한 설치에서는 마침 화면이 없어서 여기서 한다.
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/RUN" $R1
  IfErrors inst_done
  Exec '"$INSTDIR\${EXE}"'
  inst_done:
SectionEnd

Section /o "TikTok LIVE · Streamlabs 공식 서버에서 다운로드 (선택)" SecStreamlabs
  IfSilent sl_done
  DetailPrint "Streamlabs r144 다운로드 및 파일 검증 중..."
  nsExec::ExecToStack '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -File "$INSTDIR\install-streamlabs.ps1" -Runtime "$INSTDIR"'
  Pop $0
  Pop $1
  StrCmp $0 "0" sl_done
  MessageBox MB_OK|MB_ICONEXCLAMATION "HooK Live 설치는 완료됐습니다. Streamlabs 다운로드 또는 검증에 실패했습니다. 틱톡 연결 화면에서 다시 시도하세요."
  sl_done:
SectionEnd

Section "Uninstall"
  ; 설치할 때 넣은 것만 지운다. 폴더를 통째로 지우지 않으니, 사용자가 엉뚱한 폴더를
  ; 설치 위치로 골랐더라도 그 안의 다른 파일은 남는다.
  ; 켜져 있으면 실행 파일이 지워지지 않는다. 방금 껐다면 잠깐 기다리면 풀린다.
  StrCpy $1 0
  un_check:
    ClearErrors
    Delete "$INSTDIR\${EXE}"
    IfErrors 0 un_free
    IntOp $1 $1 + 1
    IntCmp $1 10 un_busy 0 un_busy
    Sleep 500
    Goto un_check
  un_busy:
    IfSilent un_abort
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "HooK Live 가 켜져 있습니다. 끄고 '다시 시도'를 누르세요." IDRETRY un_again
  un_abort:
    Abort "HooK Live 가 켜져 있어 지우지 못했습니다."
  un_again:
    StrCpy $1 0
    Goto un_check
  un_free:

  ; 웹 페이지 소스의 도우미 프로세스는 프로그램이 꺼진 뒤 1~2초 더 살아 있어서, 그동안은
  ; 파일 몇 개가 잠겨 있다. 다 지워질 때까지 몇 번 되풀이한다.
  StrCpy $1 0
  un_clean:
    RMDir /r "$INSTDIR\data"
    RMDir /r "$INSTDIR\obs-plugins"
    Delete "$INSTDIR\*.dll"
    Delete "$INSTDIR\*.exe"
    Delete "$INSTDIR\platforms\qminimal.dll"
    Delete "$INSTDIR\platforms\qwindows.dll"
    RMDir "$INSTDIR\platforms"
    Delete "$INSTDIR\styles\qmodernwindowsstyle.dll"
    RMDir "$INSTDIR\styles"
    Delete "$INSTDIR\imageformats\qgif.dll"
    Delete "$INSTDIR\imageformats\qicns.dll"
    Delete "$INSTDIR\imageformats\qico.dll"
    Delete "$INSTDIR\imageformats\qjpeg.dll"
    Delete "$INSTDIR\imageformats\qsvg.dll"
    Delete "$INSTDIR\imageformats\qtga.dll"
    Delete "$INSTDIR\imageformats\qtiff.dll"
    Delete "$INSTDIR\imageformats\qwbmp.dll"
    Delete "$INSTDIR\imageformats\qwebp.dll"
    RMDir "$INSTDIR\imageformats"
    Delete "$INSTDIR\iconengines\qsvgicon.dll"
    RMDir "$INSTDIR\iconengines"
    Delete "$INSTDIR\COPYING.txt"
    Delete "$INSTDIR\install-streamlabs.ps1"
    Delete "$INSTDIR\HooK-Live-Streamlabs-r144-hook1.zip"
    Delete "$INSTDIR\THIRD-PARTY.txt"
    Delete "$INSTDIR\obs-32.1.0-empty-data-paths.patch"
    Delete "$INSTDIR\Pretendard-OFL.txt"
    IfFileExists "$INSTDIR\obs-plugins\*.*" un_wait
    IfFileExists "$INSTDIR\data\*.*" un_wait
    IfFileExists "$INSTDIR\*.dll" un_wait
    IfFileExists "$INSTDIR\*.exe" un_wait
    Goto un_done
  un_wait:
    IntOp $1 $1 + 1
    IntCmp $1 10 un_done 0 un_done
    Sleep 1000
    Goto un_clean
  un_done:
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$DESKTOP\${APP}.lnk"
  DeleteRegKey HKCU "${UNINST}"
  DeleteRegKey HKCU "Software\${APP}"
  ; 설정과 장면, 기록(%APPDATA%\HooK Live)은 남긴다. 다시 설치하면 그대로 이어 쓴다.
SectionEnd
