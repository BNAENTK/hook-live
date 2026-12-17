//! 엔진을 켜기 전에 정해 두는 것들: 플러그인을 어디까지 불러올지, 웹 페이지 소스의 하드웨어 가속,
//! 그리고 기록 파일이 놓이는 자리.
//!
//! 이 값들은 [`crate::Engine::start`] 보다 먼저 정해야 한다. libobs 가 켜지면서 딸린 플러그인을 바로
//! 불러오기 때문에, 켜진 뒤에 바꾸면 이미 늦다.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;

use crate::raw::obs;

/// 플러그인을 어디까지 불러올지. OBS 의 실행 인자와 같은 뜻이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginMode {
    /// 딸려 온 것과 따로 넣은 것을 모두 불러온다.
    All,
    /// 딸려 온 것만 불러온다(`--only-bundled-plugins`). 원격 조종(obs-websocket)과 스크립트는 그대로 돈다.
    Bundled,
    /// 안전 모드(`--safe-mode`). 따로 넣은 플러그인, 스크립트, 원격 조종(obs-websocket) 없이 켠다.
    Safe,
}

static MODE: AtomicU8 = AtomicU8::new(0);

pub fn set_plugin_mode(mode: PluginMode) {
    let value = match mode {
        PluginMode::All => 0,
        PluginMode::Bundled => 1,
        PluginMode::Safe => 2,
    };
    MODE.store(value, Ordering::SeqCst);
}

pub fn plugin_mode() -> PluginMode {
    match MODE.load(Ordering::SeqCst) {
        1 => PluginMode::Bundled,
        2 => PluginMode::Safe,
        _ => PluginMode::All,
    }
}

pub fn safe_mode() -> bool {
    plugin_mode() == PluginMode::Safe
}

/// 안전 모드에서 빼는 딸린 플러그인. OBS 도 이 둘을 "안전하지 않은 딸린 플러그인"으로 친다:
/// frontend-tools 는 스크립트를 돌리고, obs-websocket 은 바깥에서 프로그램을 조종하게 한다.
pub(crate) const UNSAFE_BUNDLED: [&str; 2] = ["frontend-tools", "obs-websocket"];

/// 이 플러그인을 지금 방식에서 불러와도 되는지. `origin` 은 [`crate::PluginInfo::origin`] 과 같다.
pub(crate) fn allows(mode: PluginMode, origin: &str, name: &str) -> bool {
    match mode {
        PluginMode::All => true,
        PluginMode::Bundled => origin == "builtin",
        PluginMode::Safe => origin == "builtin" && !UNSAFE_BUNDLED.contains(&name.to_lowercase().as_str()),
    }
}

// ── 웹 페이지 소스의 하드웨어 가속 ────────────────────────────────────

static HW_ACCEL: AtomicBool = AtomicBool::new(false);
static HW_ACCEL_TOLD: AtomicBool = AtomicBool::new(false);

/// 웹 페이지 소스(obs-browser)가 그래픽 카드로 그릴지. 다음에 엔진을 켤 때 먹는다.
///
/// obs-browser 는 불려 올라올 때 libobs 의 숨은 설정(`obs_get_private_data`)에서 `BrowserHWAccel` 을 읽는다
/// (OBS 화면 프로그램이 제 설정 파일의 같은 이름 값을 거기에 옮겨 적는다). 아무도 적지 않으면 꺼짐이다.
pub fn set_browser_hw_accel(on: bool) {
    HW_ACCEL.store(on, Ordering::SeqCst);
}

/// 하드웨어 가속 값을 libobs 에 실제로 넘겼는지. 넘기지 못했으면 꺼진 채로 돈다.
pub fn browser_hw_accel_told() -> bool {
    HW_ACCEL_TOLD.load(Ordering::SeqCst)
}

/// libobs 가 켜진 뒤, 딸린 플러그인을 불러오기 직전에 한 번 불린다([`crate::logfile`] 이 부른다).
///
/// libobs-wrapper 는 켜기와 플러그인 불러오기를 한 번에 해 버려서 그 사이에 끼어들 자리를 주지 않는다.
/// 다만 그 사이에 기록을 한 줄 남기므로, 그 줄을 받을 때 이 함수를 부른다. 이때는 기록 잠금을 쥔
/// 채라서 **기록을 남기는 libobs 함수를 부르면 안 된다**(같은 잠금을 다시 잡으려다 굳는다).
/// 여기서 부르는 `obs_data_*` 와 `obs_apply_private_data` 는 기록을 남기지 않는다.
pub(crate) fn before_modules() {
    if HW_ACCEL_TOLD.swap(true, Ordering::SeqCst) {
        return;
    }
    unsafe {
        let data = obs::obs_data_create();
        if data.is_null() {
            HW_ACCEL_TOLD.store(false, Ordering::SeqCst);
            return;
        }
        obs::obs_data_set_bool(data, c"BrowserHWAccel".as_ptr(), HW_ACCEL.load(Ordering::SeqCst));
        obs::obs_apply_private_data(data);
        obs::obs_data_release(data);
    }
}

// ── 기록 파일 ─────────────────────────────────────────────────────────

static CURRENT_LOG: Mutex<Option<PathBuf>> = Mutex::new(None);

/// 기록 폴더. 엔진 기록(`hook-live-<시각>.log`), 프로그램 기록(`app.log`), 충돌 기록(`crash.log`)이 있다.
pub fn logs_dir(home: &Path) -> PathBuf {
    home.join("logs")
}

/// 충돌 기록 파일. 엔진이나 플러그인이 죽을 때마다 뒤에 이어 적힌다.
pub fn crash_log(home: &Path) -> PathBuf {
    logs_dir(home).join(CRASH_LOG)
}

pub const CRASH_LOG: &str = "crash.log";

pub(crate) fn set_current_log(path: PathBuf) {
    *CURRENT_LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

/// 이번에 켠 엔진이 적고 있는 기록 파일.
pub fn current_log() -> Option<PathBuf> {
    CURRENT_LOG.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_mode_keeps_only_safe_bundled_plugins() {
        assert!(allows(PluginMode::All, "hook", "move-transition"));
        assert!(allows(PluginMode::All, "builtin", "obs-websocket"));
        assert!(!allows(PluginMode::Bundled, "hook", "move-transition"));
        assert!(!allows(PluginMode::Bundled, "obs", "move-transition"));
        assert!(allows(PluginMode::Bundled, "builtin", "obs-websocket"));
        assert!(allows(PluginMode::Bundled, "builtin", "frontend-tools"));
        assert!(!allows(PluginMode::Safe, "hook", "move-transition"));
        assert!(!allows(PluginMode::Safe, "builtin", "obs-websocket"));
        assert!(!allows(PluginMode::Safe, "builtin", "Frontend-Tools"));
        assert!(allows(PluginMode::Safe, "builtin", "obs-vst"));
    }
}
