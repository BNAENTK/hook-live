//! One-time Login Kit verification. No credentials or stream targets cross this boundary.
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static LOGIN: Mutex<()> = Mutex::new(());

#[tauri::command]
pub fn tiktok_login_available() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(root) = exe.parent() else {
        return false;
    };
    root.join("hook-login/electron.exe").is_file()
        && root.join("hook-login/login/main.cjs").is_file()
        && root.join("hook-login/login/login.cjs").is_file()
        && std::env::var("HOOK_TIKTOK_CLIENT_KEY").is_ok_and(|s| !s.trim().is_empty())
        && std::env::var("HOOK_TIKTOK_EXCHANGE_URL").is_ok_and(|s| s.starts_with("https://"))
}

fn run(dir: &Path) -> Result<(), String> {
    let _lock = LOGIN
        .try_lock()
        .map_err(|_| "이미 TikTok 로그인을 확인 중입니다.")?;
    let runtime = dir.join("hook-login");
    let entry = runtime.join("login/main.cjs");
    let exe = runtime.join("electron.exe");
    if !entry.is_file() || !exe.is_file() {
        return Err("이 빌드에 로그인 모듈이 없습니다. LIVE 센터는 사용할 수 있습니다.".into());
    }
    let mut process = Command::new(exe);
    // Never open a user's real browser from the offline test binary.
    #[cfg(test)]
    process
        .env_remove("HOOK_TIKTOK_CLIENT_KEY")
        .env_remove("HOOK_TIKTOK_EXCHANGE_URL");
    let mut child = process
        .arg(entry)
        .current_dir(runtime)
        .env_remove("ELECTRON_RUN_AS_NODE")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .env_remove("HOOK_TIKTOK_CLIENT_SECRET")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "로그인 모듈을 실행할 수 없습니다.")?;
    let until = Instant::now() + Duration::from_secs(150);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return match status.code() {
                    Some(20) => Ok(()),
                    Some(10) => {
                        Err("HooK의 TikTok 앱 등록값과 인증 서버 설정이 필요합니다.".into())
                    }
                    Some(11) => Err("로그인을 취소했거나 동의하지 않았습니다.".into()),
                    Some(12) => Err("로그인 대기 시간이 지났습니다.".into()),
                    Some(13) => Err("인증 서버가 계정 연결을 확인하지 못했습니다.".into()),
                    Some(15) => Err("다른 프로그램이 로그인 응답 포트를 사용 중입니다.".into()),
                    _ => Err("TikTok 로그인 확인을 마치지 못했습니다.".into()),
                }
            }
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(150)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("로그인 모듈의 응답이 없습니다.".into());
            }
        }
    }
}

#[tauri::command]
pub async fn tiktok_login() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        let exe = std::env::current_exe().map_err(|_| "앱 위치를 확인하지 못했습니다.")?;
        run(exe.parent().ok_or("앱 폴더가 없습니다.")?)
    })
    .await
    .map_err(|_| "로그인 확인 작업이 중단됐습니다.")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "run scripts/prepare-login.ps1 first"]
    fn electron_rejects_missing_registration() {
        let exe = std::env::current_exe().unwrap();
        let debug = exe.parent().unwrap().parent().unwrap();
        assert_eq!(
            run(debug).unwrap_err(),
            "HooK의 TikTok 앱 등록값과 인증 서버 설정이 필요합니다."
        );
    }
}
