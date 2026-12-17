//! 프로필과 상관없는 일반 설정, 켜고 끌 때 하는 일(실행 인자, 안전 모드, 비정상 종료 확인),
//! 그리고 도구(기록 보기, 폴더 열기).
//!
//! 여기 설정은 OBS 의 "설정 › 일반·고급·접근성"에 있는 것들이다. 프로필에 담기지 않고
//! `settings.json` 의 `general` 에 한 벌만 있다.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;
use studio_engine::startup::{self, PluginMode};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::cli::Launch;
use crate::settings::{write_json, Prefs, Settings};
use crate::{cli, hotkeys, library, win, with_engine, with_settings, AppState, Dirs, Reply};

/// 접근성 색. 프리셋이 `custom` 일 때만 아래 색 값을 쓴다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Colors {
    /// default(이 프로그램의 기본 색), obs(OBS 기본 색), colorblind(OBS 의 색각 이상 대체 색), custom
    pub preset: String,
    /// 믹서 소리 막대의 보통·주의·넘침 구간 색(`#RRGGBB`).
    pub meter_green: String,
    pub meter_yellow: String,
    pub meter_red: String,
    /// 미리보기에서 고른 항목의 테두리, 자르기 테두리, 마우스를 올린 항목의 테두리 색.
    pub select: String,
    pub crop: String,
    pub hover: String,
}

pub const COLOR_PRESETS: [&str; 4] = ["default", "obs", "colorblind", "custom"];

impl Default for Colors {
    fn default() -> Self {
        Self {
            preset: "default".into(),
            meter_green: "#1B7F4B".into(),
            meter_yellow: "#C48A00".into(),
            meter_red: "#D90038".into(),
            // 지금 미리보기가 쓰는 테두리 색(`preview.rs` 의 EDGE)과 같다.
            select: "#D90038".into(),
            crop: "#00FF00".into(),
            hover: "#007FFF".into(),
        }
    }
}

/// `#RRGGBB` 꼴이면 대문자로 고쳐 돌려준다.
fn clean_color(value: &str) -> Option<String> {
    let value = value.trim();
    let hex = value.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", hex.to_ascii_uppercase()))
}

impl Colors {
    fn cleaned(mut self) -> Self {
        let base = Self::default();
        if !COLOR_PRESETS.contains(&self.preset.as_str()) {
            self.preset = base.preset.clone();
        }
        for (slot, fallback) in [
            (&mut self.meter_green, base.meter_green),
            (&mut self.meter_yellow, base.meter_yellow),
            (&mut self.meter_red, base.meter_red),
            (&mut self.select, base.select),
            (&mut self.crop, base.crop),
            (&mut self.hover, base.hover),
        ] {
            *slot = clean_color(slot).unwrap_or(fallback);
        }
        self
    }
}

/// 프로세스 우선순위. 앞의 이름이 설정에 적는 값이다.
pub const PRIORITIES: [&str; 5] = ["high", "above_normal", "normal", "below_normal", "idle"];

/// 일반 설정. 기본값은 이 설정이 생기기 전의 동작과 같다.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct General {
    /// 송출 시작 단추를 누르면 "송출 전 확인"을 먼저 보여 준다.
    pub confirm_stream_start: bool,
    /// 송출 중지 단추를 누르면 한 번 묻는다.
    pub confirm_stream_stop: bool,
    /// 녹화 중지 단추를 누르면 한 번 묻는다.
    pub confirm_record_stop: bool,
    /// 송출을 시작하면 녹화도 같이 시작한다.
    pub record_with_stream: bool,
    /// (위 설정으로) 같이 시작한 녹화를 송출이 멈춰도 계속한다.
    pub keep_record_after_stream: bool,
    /// 송출을 시작하면 다시보기 버퍼도 같이 켠다.
    pub replay_with_stream: bool,
    /// 송출이 멈춰도 다시보기 버퍼를 켜 둔다.
    pub keep_replay_after_stream: bool,
    /// 켤 때 창을 알림 영역으로 숨긴 채 시작한다.
    pub start_hidden: bool,
    /// 송출·녹화 중에 프로그램을 끄려 하면 경고한다.
    pub warn_exit_active: bool,
    /// 단축키 초점 동작: never(늘 받기), in_focus(이 프로그램이 앞에 있을 때는 끄기),
    /// out_of_focus(이 프로그램이 앞에 없을 때는 끄기)
    pub hotkey_focus: String,
    /// 프로세스 우선순위: high, above_normal, normal, below_normal, idle
    pub priority: String,
    /// 웹 페이지 소스를 그래픽 카드로 그린다. 다음에 켤 때부터 먹는다.
    pub browser_hw_accel: bool,
    pub colors: Colors,
}

impl Default for General {
    fn default() -> Self {
        Self {
            confirm_stream_start: true,
            confirm_stream_stop: true,
            confirm_record_stop: false,
            record_with_stream: false,
            keep_record_after_stream: false,
            replay_with_stream: false,
            keep_replay_after_stream: false,
            start_hidden: false,
            warn_exit_active: true,
            hotkey_focus: hotkeys::FOCUS_MODES[0].into(),
            priority: "normal".into(),
            // 지금까지 이 값을 엔진에 넘긴 적이 없어 꺼진 채로 돌았다. OBS 의 기본은 켜짐이다.
            browser_hw_accel: false,
            colors: Colors::default(),
        }
    }
}

impl General {
    pub fn cleaned(mut self) -> Self {
        if !hotkeys::FOCUS_MODES.contains(&self.hotkey_focus.as_str()) {
            self.hotkey_focus = hotkeys::FOCUS_MODES[0].into();
        }
        if !PRIORITIES.contains(&self.priority.as_str()) {
            self.priority = "normal".into();
        }
        self.colors = self.colors.cleaned();
        self
    }
}

fn set_priority(name: &str) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, SetPriorityClass, ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS,
        HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    };
    let class = match name {
        "high" => HIGH_PRIORITY_CLASS,
        "above_normal" => ABOVE_NORMAL_PRIORITY_CLASS,
        "below_normal" => BELOW_NORMAL_PRIORITY_CLASS,
        "idle" => IDLE_PRIORITY_CLASS,
        _ => NORMAL_PRIORITY_CLASS,
    };
    if unsafe { SetPriorityClass(GetCurrentProcess(), class) } == 0 {
        log::warn!("프로세스 우선순위를 '{name}' (으)로 바꾸지 못했다");
    }
}

// ── 이번 실행 ─────────────────────────────────────────────────────────

/// 이번 실행이 어떻게 켜졌는지.
struct Run {
    safe: bool,
    bundled_only: bool,
    /// 지난번에 제대로 끝나지 않았는지.
    unclean: bool,
    /// 실행 중 표시 파일. 이 프로세스가 만들었을 때만 있다(끝날 때 지운다).
    mark: Option<PathBuf>,
    /// 웹 페이지 소스 하드웨어 가속을 이번에 어떻게 켰는지.
    hw_accel: bool,
}

static RUN: OnceLock<Run> = OnceLock::new();

/// 켜면서 생긴 일 가운데 화면에 알릴 것(실행 인자의 장면을 찾지 못했다 등).
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// "다시 시작"을 눌렀으면 새로 켤 때 줄 인자.
static RESTART: Mutex<Option<Vec<String>>> = Mutex::new(None);

fn note(text: String) {
    log::warn!("{text}");
    if let Ok(mut notes) = NOTES.lock() {
        notes.push(text);
    }
}

pub fn safe_mode() -> bool {
    RUN.get().is_some_and(|r| r.safe)
}

/// 실행 중 표시 파일. 켤 때 만들고 제대로 끝날 때 지운다. 켤 때 이미 있으면 지난번에
/// 제대로 끝나지 못한 것이다(죽었거나, 전원이 나갔거나, 작업 관리자로 끝냈다).
fn mark_file(home: &Path) -> PathBuf {
    home.join("running")
}

/// 표시 파일의 내용으로 지난번이 비정상 종료였는지 가린다. 파일에는 그 프로세스 번호가 적혀 있다.
/// 그 프로세스가 아직 살아 있으면(프로그램을 하나 더 켠 것) 비정상 종료가 아니다.
fn unclean(mark: Option<&str>, alive: impl Fn(u32) -> bool) -> bool {
    match mark {
        None => false,
        Some(text) => match text.trim().parse::<u32>() {
            Ok(pid) => !alive(pid),
            Err(_) => true,
        },
    }
}

/// 그 번호의 프로세스가 살아 있고 이 프로그램과 같은 실행 파일인지.
fn same_program_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;
    let mine = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut code = 0u32;
        let running = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE;
        let mut path = vec![0u16; 1024];
        let mut size = path.len() as u32;
        let name = (QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0).then(|| {
            let full = String::from_utf16_lossy(&path[..size as usize]);
            full.rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase()
        });
        CloseHandle(process);
        running && name.is_some() && name == mine
    }
}

/// 다시 시작할 때: 앞선 프로세스가 다 끝날 때까지 잠깐 기다린다. 설정 파일과 웹 화면 자료를
/// 두 프로세스가 같이 쥐지 않게 하려는 것이다.
fn wait_for(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
    const SYNCHRONIZE: u32 = 0x0010_0000;
    unsafe {
        let process = OpenProcess(SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, 15_000);
            CloseHandle(process);
        }
    }
}

fn ask_safe_mode() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO};
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let text = wide(
        "지난번에 HooK Live 가 제대로 끝나지 않았습니다.\n\n\
         안전 모드로 켤까요? 안전 모드에서는 따로 넣은 플러그인, 스크립트, 원격 조종(WebSocket) 없이 켭니다. \
         플러그인 때문에 프로그램이 죽는지 가려낼 때 씁니다.\n\n\
         예: 안전 모드로 켜기\n아니요: 평소대로 켜기",
    );
    let title = wide("HooK Live");
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES
    }
}

/// 엔진을 켜기 전에 하는 일. 실행 인자의 프로필·장면 묶음을 설정에 먹이고, 지난번이 비정상 종료였는지
/// 보고, 플러그인을 어디까지 불러올지와 웹 페이지 소스의 하드웨어 가속을 엔진에 알린다.
pub fn prepare(dirs: &Dirs, settings: &mut Settings, launch: &Launch) {
    if let Some(pid) = launch.after {
        wait_for(pid);
    }
    if !launch.unknown.is_empty() {
        log::info!("알아보지 못한 실행 인자: {:?}", launch.unknown);
    }
    // 예전 판에서 저장한 단축키 이름을 지금 이름으로 옮겨 둔다.
    settings.prefs.hotkeys = crate::actions::migrated(std::mem::take(&mut settings.prefs.hotkeys));
    settings.general = settings.general.clone().cleaned();

    if let Some(wanted) = &launch.profile {
        match library::valid_name(wanted) {
            Ok(name) if name == settings.profile => {}
            Ok(name) => match read_profile(&dirs.profile(&name)) {
                Ok(prefs) => {
                    // 지금 프로필의 값은 제 파일에 적어 두고 옮긴다.
                    if let Err(e) = write_json(&dirs.profile(&settings.profile), &settings.prefs) {
                        log::warn!("프로필을 저장하지 못했다: {e:#}");
                    }
                    settings.prefs = prefs;
                    settings.profile = name;
                }
                Err(e) => note(format!("실행 인자의 프로필 '{name}' 을(를) 쓰지 못했습니다: {e}")),
            },
            Err(e) => note(format!("실행 인자의 프로필 이름을 쓸 수 없습니다: {e:#}")),
        }
    }
    if let Some(wanted) = &launch.collection {
        match library::valid_name(wanted) {
            Ok(name) if dirs.collection(&name).is_file() => settings.collection = name,
            Ok(name) => note(format!("실행 인자의 장면 묶음 '{name}' 이(가) 없습니다.")),
            Err(e) => note(format!("실행 인자의 장면 묶음 이름을 쓸 수 없습니다: {e:#}")),
        }
    }

    let file = mark_file(&dirs.home);
    let found = std::fs::read_to_string(&file).ok();
    // 표시 파일의 프로세스가 살아 있으면 프로그램을 하나 더 켠 것이다. 그때는 표시 파일을 건드리지 않는다.
    let twin = found.as_deref().and_then(|t| t.trim().parse::<u32>().ok()).is_some_and(same_program_alive);
    let was_unclean = unclean(found.as_deref(), same_program_alive);
    let mut safe = launch.safe_mode;
    if was_unclean && !safe && !launch.disable_shutdown_check {
        safe = ask_safe_mode();
    }
    let mark = (!twin).then(|| {
        if let Err(e) = std::fs::write(&file, std::process::id().to_string()) {
            log::warn!("실행 중 표시 파일을 만들지 못했다: {e}");
        }
        file
    });

    startup::set_plugin_mode(if safe {
        PluginMode::Safe
    } else if launch.only_bundled_plugins {
        PluginMode::Bundled
    } else {
        PluginMode::All
    });
    startup::set_browser_hw_accel(settings.general.browser_hw_accel);
    hotkeys::set_focus_mode(&settings.general.hotkey_focus);
    set_priority(&settings.general.priority);
    if safe {
        log::info!("안전 모드로 켠다: 따로 넣은 플러그인, 스크립트, 원격 조종 없이");
    }
    let _ = RUN.set(Run {
        safe,
        bundled_only: launch.only_bundled_plugins,
        unclean: was_unclean,
        mark,
        hw_accel: settings.general.browser_hw_accel,
    });
}

fn read_profile(file: &Path) -> Result<Prefs, String> {
    let raw = std::fs::read_to_string(file).map_err(|_| "그런 프로필이 없습니다.".to_string())?;
    serde_json::from_str::<Prefs>(&raw)
        .map_err(|e| format!("파일을 읽지 못했습니다({e})."))?
        .cleaned()
        .map_err(crate::text)
}

/// 창을 알림 영역으로 숨긴다. 꺼낼 길이 있어야 하므로 아이콘은 설정과 상관없이 보인다.
fn hide_to_tray(app: &AppHandle) {
    studio_engine::frontend::tray_show(true);
    if let Some(tray) = app.tray_by_id(crate::TRAY) {
        let _ = tray.set_visible(true);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    studio_engine::frontend::tray_refresh();
}

/// 엔진과 창이 다 뜬 뒤에 하는 일: 실행 인자의 장면·스튜디오 모드·출력 시작, 숨긴 채 시작,
/// 안전 모드 표시, 그리고 송출에 맞춰 녹화와 다시보기를 켜고 끄는 감시.
pub fn after_start(app: &AppHandle) {
    let state: State<AppState> = app.state();
    let launch = cli::get();
    if safe_mode() {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.set_title("HooK Live (안전 모드)");
        }
    }
    let started = with_engine(&state, |e| {
        if let Some(name) = &launch.scene {
            match e.scene_index(name) {
                Some(idx) => e.set_program_scene(idx)?,
                None => note(format!("실행 인자의 장면 '{name}' 이(가) 없습니다.")),
            }
        }
        if launch.studio_mode {
            e.studio_mode(true);
        }
        Ok(())
    });
    if let Err(e) = started {
        note(format!("실행 인자를 다 먹이지 못했습니다: {e}"));
    }
    let hidden = state.settings.lock().map(|s| s.general.start_hidden).unwrap_or(false);
    if launch.minimize_to_tray || hidden {
        hide_to_tray(app);
    }
    if launch.start_streaming || launch.start_recording || launch.start_virtualcam || launch.start_replaybuffer {
        let app = app.clone();
        // 송출은 서버가 받아 줄 때까지 기다리므로 창이 뜨는 것을 막지 않게 다른 스레드에서 한다.
        std::thread::spawn(move || {
            let state: State<AppState> = app.state();
            let tell = |what: &str, result: Reply<()>| {
                if let Err(e) = result {
                    note(format!("실행 인자대로 {what} 못했습니다: {e}"));
                    let _ = app.emit("hotkey-done", json!({ "action": "launch", "message": format!("{what} 못했습니다: {e}"), "folder": null, "error": true }));
                }
            };
            if launch.start_streaming {
                tell("송출을 시작하지", crate::start_stream(&state).map(drop));
            }
            if launch.start_recording {
                tell("녹화를 시작하지", crate::start_record(&state, None, false));
            }
            if launch.start_replaybuffer {
                tell("다시보기 버퍼를 켜지", crate::set_replay(&state, true));
            }
            if launch.start_virtualcam {
                tell("가상 카메라를 켜지", with_engine(&state, |e| e.camera(true)));
            }
            let _ = app.emit("engine-changed", ());
        });
    }
    follow_stream(app.clone());
}

/// 송출이 시작되거나 멈추는 것을 보고 녹화와 다시보기 버퍼를 같이 켜고 끈다. 단추, 단축키,
/// 플러그인 가운데 누가 송출을 시작했든 똑같이 따라가도록 엔진의 상태를 본다.
fn follow_stream(app: AppHandle) {
    std::thread::spawn(move || {
        let mut was = false;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let state: State<AppState> = app.state();
            let Ok(now) = with_engine(&state, |e| Ok(e.streaming())) else {
                // 엔진이 내려갔으면 프로그램이 끝나는 중이다.
                if state.closing.load(Ordering::SeqCst) {
                    return;
                }
                continue;
            };
            if now == was {
                continue;
            }
            was = now;
            let Ok(general) = state.settings.lock().map(|s| s.general.clone()) else {
                continue;
            };
            let said = stream_changed(&app, &state, now, &general);
            if !said.is_empty() {
                let _ = app.emit("engine-changed", ());
                for (message, error) in said {
                    let _ = app.emit("hotkey-done", json!({ "action": "auto", "message": message, "folder": null, "error": error }));
                }
            }
        }
    });
}

/// 송출 상태가 바뀌었을 때 할 일을 한다. 화면에 알릴 말과 그것이 오류인지를 돌려준다.
fn stream_changed(app: &AppHandle, state: &AppState, streaming: bool, general: &General) -> Vec<(String, bool)> {
    let mut said = Vec::new();
    let Ok(status) = with_engine(state, |e| Ok(e.hotkey_status())) else {
        return said;
    };
    let mut tell = |ok: &str, result: Reply<()>| match result {
        Ok(()) => said.push((ok.to_string(), false)),
        Err(e) => said.push((e, true)),
    };
    for step in plan(streaming, status.recording, status.replay, general) {
        match step {
            Step::RecordStart => tell("송출에 맞춰 녹화를 시작했습니다.", crate::start_record(state, None, false)),
            Step::RecordStop => tell("송출이 멈춰 녹화도 멈췄습니다.", crate::stop_record(app, state).map(drop)),
            Step::ReplayStart => tell("송출에 맞춰 다시보기 버퍼를 켰습니다.", crate::set_replay(state, true)),
            Step::ReplayStop => tell("송출이 멈춰 다시보기 버퍼도 껐습니다.", crate::set_replay(state, false)),
        }
    }
    said
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Step {
    RecordStart,
    RecordStop,
    ReplayStart,
    ReplayStop,
}

/// 송출이 방금 시작됐거나(`streaming`) 멈췄을 때 따라 할 일. OBS 와 같은 규칙이다:
/// 멈출 때는 "같이 시작" 설정이 켜져 있고 "계속하기"가 꺼져 있을 때만 같이 멈춘다.
fn plan(streaming: bool, recording: bool, replay: bool, g: &General) -> Vec<Step> {
    let mut out = Vec::new();
    if streaming {
        if g.record_with_stream && !recording {
            out.push(Step::RecordStart);
        }
        if g.replay_with_stream && !replay {
            out.push(Step::ReplayStart);
        }
    } else {
        if g.record_with_stream && !g.keep_record_after_stream && recording {
            out.push(Step::RecordStop);
        }
        if g.replay_with_stream && !g.keep_replay_after_stream && replay {
            out.push(Step::ReplayStop);
        }
    }
    out
}

/// 송출·녹화 중에 끄려 할 때 경고할지.
pub fn warn_on_exit(state: &AppState) -> bool {
    state.settings.lock().map(|s| s.general.warn_exit_active).unwrap_or(true)
}

/// 프로그램이 제대로 끝날 때 부른다(엔진을 다 내린 뒤). 실행 중 표시 파일을 지우고,
/// "다시 시작"을 눌렀으면 새로 켠다.
pub fn on_exit() {
    if let Some(mark) = RUN.get().and_then(|r| r.mark.as_ref()) {
        let _ = std::fs::remove_file(mark);
    }
    let args = RESTART.lock().ok().and_then(|mut slot| slot.take());
    let (Some(args), Ok(exe)) = (args, std::env::current_exe()) else {
        return;
    };
    if let Err(e) = Command::new(exe).args(args).spawn() {
        log::warn!("다시 켜지 못했다: {e}");
    }
}

/// 엔진을 켜지 못하고 끝날 때: 죽은 것이 아니므로 다음에 안전 모드를 묻지 않게 표시 파일을 지운다.
pub fn startup_failed() {
    if let Some(mark) = RUN.get().and_then(|r| r.mark.as_ref()) {
        let _ = std::fs::remove_file(mark);
    }
}

// ── 명령 ──────────────────────────────────────────────────────────────

#[tauri::command]
pub fn general_get(state: State<AppState>) -> Reply<General> {
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    Ok(guard.general.clone())
}

/// 일반 설정을 저장하고 바로 먹일 수 있는 것(단축키 초점, 우선순위)은 바로 먹인다.
/// 웹 페이지 소스의 하드웨어 가속은 다음에 켤 때부터 먹는다.
#[tauri::command]
pub fn general_save(state: State<AppState>, general: General) -> Reply<General> {
    let general = general.cleaned();
    hotkeys::set_focus_mode(&general.hotkey_focus);
    set_priority(&general.priority);
    with_settings(&state, |s| {
        s.general = general.clone();
        Ok(())
    })?;
    Ok(general)
}

#[derive(Serialize)]
pub struct LaunchView {
    safe_mode: bool,
    only_bundled_plugins: bool,
    /// 지난번에 제대로 끝나지 않았는지.
    unclean: bool,
    disable_updater: bool,
    /// 이번 실행에서 웹 페이지 소스가 하드웨어 가속으로 도는지.
    browser_hw_accel: bool,
    /// 하드웨어 가속 값을 엔진에 넘기지 못했다(엔진 부품의 판이 바뀌었을 때). 그러면 늘 꺼진 채로 돈다.
    browser_hw_accel_failed: bool,
    /// 켜면서 생긴 일 가운데 알릴 것. 한 번 읽으면 비운다.
    notes: Vec<String>,
}

#[tauri::command]
pub fn launch_state() -> LaunchView {
    let run = RUN.get();
    let told = startup::browser_hw_accel_told();
    LaunchView {
        safe_mode: run.is_some_and(|r| r.safe),
        only_bundled_plugins: run.is_some_and(|r| r.bundled_only),
        unclean: run.is_some_and(|r| r.unclean),
        disable_updater: cli::get().disable_updater,
        browser_hw_accel: told && run.is_some_and(|r| r.hw_accel),
        browser_hw_accel_failed: !told,
        notes: NOTES.lock().map(|mut n| std::mem::take(&mut *n)).unwrap_or_default(),
    }
}

/// 프로그램을 껐다 다시 켠다. `safe` 면 안전 모드로, 아니면 평소대로 켠다.
#[tauri::command]
pub fn restart_app(app: AppHandle, state: State<AppState>, safe: bool) -> Reply<()> {
    if with_engine(&state, |e| Ok(e.any_output()))? {
        return Err("송출·녹화·다시보기·가상 카메라를 모두 멈춘 뒤 다시 시작해 주세요.".into());
    }
    // 받아 둔 새 판이 있으면 끌 때 설치 파일이 돈다. 그 사이에 다시 켜면 파일을 바꾸지 못한다.
    let update = serde_json::to_value(crate::update::update_state()).unwrap_or_default();
    if update.get("status").and_then(|s| s.as_str()) == Some("downloaded") {
        return Err("받아 둔 새 버전이 있습니다. 프로그램을 끄면 설치되니, 설치가 끝난 뒤에 다시 시도해 주세요.".into());
    }
    let mut args = vec!["--after".to_string(), std::process::id().to_string()];
    if safe {
        args.push("--safe-mode".into());
    }
    *RESTART.lock().map_err(|_| "다시 시작을 준비하지 못했습니다.".to_string())? = Some(args);
    match app.get_webview_window("main") {
        // 닫기 단추와 같은 길로 끝낸다(설정을 저장하고 엔진을 내린 뒤에 끝난다).
        Some(window) => window.close().map_err(|e| e.to_string()),
        None => Err("창을 찾지 못했습니다.".into()),
    }
}

// ── 기록 ──────────────────────────────────────────────────────────────

/// 기록 파일 한 번에 읽는 최대 크기. 넘으면 뒤쪽만 읽는다.
const LOG_LIMIT: u64 = 512 * 1024;

#[derive(Serialize)]
pub struct LogFile {
    name: String,
    /// engine(방송 엔진 기록, 켤 때마다 하나), app(프로그램 기록), crash(충돌 기록)
    kind: &'static str,
    size: u64,
    /// 마지막으로 적힌 때(Unix 초).
    modified: u64,
    /// 이번 실행이 적고 있는 엔진 기록인지.
    current: bool,
}

/// 기록 폴더의 파일 이름이 어떤 기록인지. 기록이 아니면 None.
fn log_kind(name: &str) -> Option<&'static str> {
    if name == startup::CRASH_LOG {
        Some("crash")
    } else if name == "app.log" {
        Some("app")
    } else if name.starts_with("hook-live-") && name.ends_with(".log") {
        Some("engine")
    } else {
        None
    }
}

/// 화면이 보낸 이름으로 기록 폴더 밖의 파일을 읽지 못하게, 알고 있는 기록 파일 이름만 받는다.
fn log_path(home: &Path, name: &str) -> Reply<PathBuf> {
    if name.contains(['\\', '/', ':']) || name.contains("..") || log_kind(name).is_none() {
        return Err("그런 기록 파일이 없습니다.".into());
    }
    Ok(startup::logs_dir(home).join(name))
}

/// 기록 파일 목록. 지금 기록, 프로그램 기록, 충돌 기록, 지난 엔진 기록(새 것부터) 순서다.
#[tauri::command]
pub fn logs_list(state: State<AppState>) -> Reply<Vec<LogFile>> {
    let dir = startup::logs_dir(&state.dirs.home);
    let current = startup::current_log().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    let mut out: Vec<LogFile> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let kind = log_kind(&name)?;
            let meta = entry.metadata().ok()?;
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            Some(LogFile { current: current.as_deref() == Some(name.as_str()), name, kind, size: meta.len(), modified })
        })
        .collect();
    let rank = |f: &LogFile| match (f.current, f.kind) {
        (true, _) => 0,
        (_, "app") => 1,
        (_, "crash") => 2,
        _ => 3,
    };
    // 엔진 기록의 이름에는 켠 시각이 들어 있어 이름 순서가 곧 시간 순서다.
    out.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| b.name.cmp(&a.name)));
    Ok(out)
}

#[derive(Serialize)]
pub struct LogText {
    name: String,
    text: String,
    /// 파일이 커서 뒤쪽만 읽었는지.
    cut: bool,
}

#[tauri::command]
pub fn log_read(state: State<AppState>, name: String) -> Reply<LogText> {
    use std::io::{Read, Seek, SeekFrom};
    let path = log_path(&state.dirs.home, &name)?;
    let mut file = std::fs::File::open(&path).map_err(|e| format!("기록 파일을 열지 못했습니다: {e}"))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let cut = size > LOG_LIMIT;
    if cut {
        file.seek(SeekFrom::Start(size - LOG_LIMIT)).map_err(|e| e.to_string())?;
    }
    let mut bytes = Vec::new();
    file.take(LOG_LIMIT).read_to_end(&mut bytes).map_err(|e| format!("기록 파일을 읽지 못했습니다: {e}"))?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if cut {
        // 잘린 첫 줄은 버린다.
        if let Some(at) = text.find('\n') {
            text.drain(..=at);
        }
    }
    Ok(LogText { name, text, cut })
}

/// 설정·기록·플러그인 폴더를 탐색기로 연다.
#[tauri::command]
pub fn folder_open(state: State<AppState>, which: String) -> Reply<()> {
    let home = &state.dirs.home;
    let dir = match which.as_str() {
        "settings" => home.clone(),
        "logs" => startup::logs_dir(home),
        "plugins" => studio_engine::plugins::dir(home),
        "profiles" => state.dirs.profiles.clone(),
        "collections" => state.dirs.collections.clone(),
        _ => return Err("그런 폴더가 없습니다.".into()),
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("폴더를 만들지 못했습니다: {e}"))?;
    win::open(&dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_files_get_current_behaviour() {
        // 이 설정이 없던 때의 파일은 `general` 이 통째로 없다. 그때의 동작이 기본값이어야 한다.
        let g: General = serde_json::from_str("{}").unwrap();
        assert!(g.confirm_stream_start && g.confirm_stream_stop && !g.confirm_record_stop);
        assert!(!g.record_with_stream && !g.replay_with_stream && !g.start_hidden);
        assert!(g.warn_exit_active);
        assert_eq!((g.hotkey_focus.as_str(), g.priority.as_str()), ("never", "normal"));
        assert_eq!(g.colors.preset, "default");
        // 일부만 적힌 파일도 읽힌다.
        let g: General = serde_json::from_str(r#"{"confirm_stream_stop":false,"colors":{"preset":"obs"}}"#).unwrap();
        assert!(!g.confirm_stream_stop && g.confirm_stream_start);
        assert_eq!((g.colors.preset.as_str(), g.colors.meter_red.as_str()), ("obs", "#D90038"));
    }

    #[test]
    fn bad_values_fall_back() {
        let mut g = General::default();
        g.hotkey_focus = "sometimes".into();
        g.priority = "realtime".into();
        g.colors.preset = "neon".into();
        g.colors.select = "red".into();
        g.colors.hover = " #a1b2c3 ".into();
        let g = g.cleaned();
        assert_eq!((g.hotkey_focus.as_str(), g.priority.as_str()), ("never", "normal"));
        assert_eq!(g.colors.preset, "default");
        assert_eq!(g.colors.select, Colors::default().select);
        assert_eq!(g.colors.hover, "#A1B2C3");
        assert_eq!(clean_color("#12345"), None);
        assert_eq!(clean_color("#12345G"), None);
        assert_eq!(clean_color("123456"), None);
    }

    #[test]
    fn leftover_mark_means_unclean_unless_that_process_lives() {
        assert!(!unclean(None, |_| false));
        assert!(unclean(Some("1234"), |_| false));
        assert!(!unclean(Some("1234\n"), |pid| pid == 1234));
        // 내용을 읽을 수 없으면 비정상 종료로 본다.
        assert!(unclean(Some(""), |_| true));
        assert!(unclean(Some("abc"), |_| true));
    }

    #[test]
    fn stream_follow_rules_match_obs() {
        let mut g = General::default();
        // 설정이 꺼져 있으면 아무것도 따라 하지 않는다.
        assert!(plan(true, false, false, &g).is_empty());
        assert!(plan(false, true, true, &g).is_empty());

        g.record_with_stream = true;
        g.replay_with_stream = true;
        assert_eq!(plan(true, false, false, &g), [Step::RecordStart, Step::ReplayStart]);
        // 이미 켜져 있으면 다시 켜지 않는다.
        assert!(plan(true, true, true, &g).is_empty());
        assert_eq!(plan(false, true, true, &g), [Step::RecordStop, Step::ReplayStop]);
        assert!(plan(false, false, false, &g).is_empty());

        g.keep_record_after_stream = true;
        assert_eq!(plan(false, true, true, &g), [Step::ReplayStop]);
        g.keep_replay_after_stream = true;
        assert!(plan(false, true, true, &g).is_empty());

        // "계속하기"만 켜고 "같이 시작"을 끄면 멈출 때도 건드리지 않는다.
        g.record_with_stream = false;
        g.keep_record_after_stream = false;
        assert!(plan(false, true, false, &g).is_empty());
    }

    #[test]
    fn only_known_log_names_are_read() {
        let home = Path::new("C:\\home");
        assert_eq!(log_kind("hook-live-2026-01-02-03-04-05.log"), Some("engine"));
        assert_eq!(log_kind("app.log"), Some("app"));
        assert_eq!(log_kind("crash.log"), Some("crash"));
        assert_eq!(log_kind("settings.json"), None);
        assert!(log_path(home, "app.log").unwrap().ends_with("logs\\app.log"));
        for bad in ["..\\settings.json", "../app.log", "C:\\x\\app.log", "hook-live-..\\..\\x.log", "sub/app.log", "", "notes.txt"] {
            assert!(log_path(home, bad).is_err(), "{bad:?} 는 읽지 않는다");
        }
    }
}
