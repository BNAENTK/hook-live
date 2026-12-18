//! OBS 플러그인·스크립트 호환.
//!
//! 엔진(`studio_engine::plugins`, `frontend`, 스크립트)이 하는 일을 화면에 내놓고, 플러그인과 스크립트가
//! 프런트엔드 API 로 시킨 일(장면 바꾸기, 방송 시작 같은 것)을 받아 엔진에 시킨다.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::anyhow;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use studio_engine::frontend::{self, DockInfo, DockMode, Request};
use studio_engine::{plugins, Engine, Layout, PluginInfo, PropsDto, ScriptDto, VideoSpec};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::settings::{Settings, Target};
use crate::{autosave, install_prefs, library, prefs_of, win, with_engine, with_settings, AppState, Reply};

// sl-browser가 별도 프로세스에서 HooK에 들어 있는 Qt와 CEF를 찾도록 한다.
// 앱이 스레드를 만들기 전에 이 프로세스의 검색 경로만 설정한다.
pub fn prepare_streamlabs(home: &Path) {
    let bin = plugins::dir(home).join("sl-browser-plugin/bin/64bit");
    if !bin.join("sl-browser-plugin.dll").is_file() { return; }
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(app) = exe.parent() else { return };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = [app.to_path_buf(), app.join("obs-plugins/64bit")];
    if let Ok(value) = std::env::join_paths(dirs.into_iter().chain(std::env::split_paths(&path))) {
        std::env::set_var("PATH", value);
    }
}

#[tauri::command]
pub fn streamlabs_available() -> bool {
    frontend::streamlabs_loaded() && crate::streamlabs_panel::installed()
}

#[tauri::command]
pub async fn streamlabs_install(state: State<'_, AppState>) -> Reply<()> {
    use std::os::windows::process::CommandExt;
    if streamlabs_available() || with_engine(&state, |e| Ok(e.streaming()))? {
        return Err("송출을 종료하고 설치 상태를 확인하세요.".into());
    }
    let home = state.dirs.home.clone();
    crate::blocking(move || {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let runtime = exe.parent().ok_or("실행 폴더가 없습니다.")?;
        let installer = runtime.join("install-streamlabs.ps1");
        let expected = include_str!("../../../scripts/install-streamlabs.ps1");
        let source = std::fs::read_to_string(&installer).map_err(|_| "최신 HooK Live 설치 파일로 다시 설치하세요.")?;
        if source.replace("\r\n", "\n") != expected.replace("\r\n", "\n") {
            return Err("설치 도구가 변경됐습니다. HooK Live를 다시 설치하세요.".into());
        }
        let shell = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows 경로를 확인하세요.")?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let result = std::process::Command::new(shell)
            .args(["-NoProfile", "-NonInteractive", "-File"]).arg(installer)
            .arg("-Runtime").arg(runtime).arg("-HookHome").arg(home)
            .creation_flags(0x08000000).output().map_err(|_| "Windows PowerShell을 시작하지 못했습니다.")?;
        if !result.status.success() {
            return Err("설치 실패. 인터넷 연결, PowerShell 실행 정책과 기존 플러그인 버전을 확인하세요. 기존 파일은 유지했습니다.".into());
        }
        Ok(())
    }).await
}

pub(crate) fn request_streamlabs_panel(app: &AppHandle) -> Reply<()> {
    let main = app.get_webview_window("main").ok_or("HooK Live 창을 찾지 못했습니다.")?;
    main.show().map_err(|e| e.to_string())?;
    main.unminimize().map_err(|e| e.to_string())?;
    main.set_focus().map_err(|e| e.to_string())?;
    main.emit("streamlabs-show", ()).map_err(|e| e.to_string())
}

pub(crate) fn offer_streamlabs(state: &AppState) -> Reply<bool> {
    if !streamlabs_available() { return Ok(false); }
    let settings = state.settings.lock().map_err(|_| "설정을 읽을 수 없습니다.")?;
    Ok(!settings.targets.iter().any(|t| t.enabled))
}

#[tauri::command]
pub async fn streamlabs_open(state: State<'_, AppState>) -> Reply<()> {
    if !crate::streamlabs_panel::visible() {
        return Err("TikTok 패널을 먼저 열어 주세요.".into());
    }
    if with_engine(&state, |e| Ok(e.streaming()))? {
        return Err("송출 중에는 TikTok 설정을 열 수 없습니다.".into());
    }
    crate::blocking(frontend::open_streamlabs).await
}

/// 설정 파일에 적어 두는 스크립트 하나: 파일 경로와 그 스크립트의 설정 값.
#[derive(Serialize, Deserialize, Clone)]
pub struct ScriptEntry {
    pub path: String,
    #[serde(default)]
    pub settings: Value,
}

#[derive(Serialize)]
pub struct CompatView {
    plugins: Vec<PluginInfo>,
    plugin_dir: String,
    /// OBS 의 플러그인 폴더도 볼지. 바꾸면 다음에 켤 때부터 먹는다.
    obs_plugins: bool,
    /// 플러그인이 "도구" 메뉴에 넣어 달라고 한 항목.
    tools: Vec<String>,
    /// 플러그인이 맡긴 창(OBS 의 독).
    docks: Vec<DockInfo>,
    /// 사용자가 만든 브라우저 독. `docks` 에도 들어 있다(같은 id).
    browser_docks: Vec<BrowserDock>,
    dock_locked: bool,
    dock_side: bool,
    /// Qt 화면이 떠 있는지. 떠 있어야 OBS 화면에 붙는 플러그인을 불러온다.
    qt: bool,
    scripts: Vec<ScriptDto>,
    python_dir: String,
    python_ready: bool,
}

/// 마지막으로 본 독의 모습.
static LAST_DOCKS: std::sync::Mutex<Vec<DockInfo>> = std::sync::Mutex::new(Vec::new());

fn view(state: &AppState) -> Reply<CompatView> {
    let (obs_plugins, python_dir, browser_docks, dock_locked, dock_side) = {
        let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
        (guard.obs_plugins, guard.python_dir.clone(), guard.browser_docks.clone(), guard.dock_locked, guard.dock_side)
    };
    // 독의 모습은 화면 스레드에 묻는다. 엔진 잠금을 쥐지 않은 채로 묻는다. 화면 스레드가 바빠 답이 늦으면
    // 지난번에 본 모습을 그대로 준다(빈 목록을 주면 화면에서 독이 사라진 것처럼 보인다).
    let docks = match frontend::docks() {
        Some(docks) => {
            if let Ok(mut last) = LAST_DOCKS.lock() {
                *last = docks.clone();
            }
            docks
        }
        None => LAST_DOCKS.lock().map(|last| last.clone()).unwrap_or_default(),
    };
    with_engine(state, |e| {
        Ok(CompatView {
            plugins: e.plugins(),
            plugin_dir: plugins::dir(&state.dirs.home).display().to_string(),
            obs_plugins,
            tools: frontend::tools(),
            docks,
            browser_docks,
            dock_locked,
            dock_side,
            qt: studio_engine::qt_ready(),
            scripts: e.scripts(),
            python_dir,
            python_ready: e.python_ready(),
        })
    })
}

/// 켤 때: 따로 넣은 플러그인을 불러온다. 장면 묶음을 불러오기 전에 불러야 그 소스가 살아난다.
pub fn load_plugins(engine: &mut Engine, settings: &Settings, home: &Path) {
    engine.load_plugins(home, settings.obs_plugins);
}

/// 켤 때: 넣어 둔 스크립트를 다시 올린다.
pub fn restore_scripts(engine: &mut Engine, settings: &Settings) {
    if !settings.python_dir.is_empty() {
        if let Err(e) = engine.enable_python(&settings.python_dir) {
            log::warn!("Python 을 켜지 못했다: {e:#}");
        }
    }
    for script in &settings.scripts {
        let saved = script.settings.is_object().then_some(&script.settings);
        if let Err(e) = engine.script_add(&script.path, saved) {
            log::warn!("스크립트 '{}' 를 올리지 못했다: {e:#}", script.path);
        }
    }
}

/// 지금 올라와 있는 스크립트와 그 설정을 설정 파일에 적는다.
fn store_scripts(state: &AppState) -> Reply<()> {
    let saved = with_engine(state, |e| Ok(e.scripts_saved()))?;
    with_settings(state, |s| {
        s.scripts = saved.into_iter().map(|(path, settings)| ScriptEntry { path, settings }).collect();
        Ok(())
    })
}

#[tauri::command]
pub fn compat_state(state: State<AppState>) -> Reply<CompatView> {
    view(&state)
}

#[tauri::command]
pub fn plugins_open(state: State<AppState>) -> Reply<()> {
    let dir = plugins::dir(&state.dirs.home);
    std::fs::create_dir_all(&dir).map_err(|e| format!("플러그인 폴더를 만들지 못했습니다: {e}"))?;
    win::open(&dir);
    Ok(())
}

#[tauri::command]
pub fn plugin_unblock(state: State<AppState>, name: String) -> Reply<CompatView> {
    plugins::unblock(&state.dirs.home, &name);
    view(&state)
}

#[tauri::command]
pub fn plugins_obs(state: State<AppState>, on: bool) -> Reply<CompatView> {
    with_settings(&state, |s| {
        s.obs_plugins = on;
        Ok(())
    })?;
    view(&state)
}

#[tauri::command]
pub fn tool_run(idx: usize) -> Reply<()> {
    if frontend::run_tool(idx) {
        Ok(())
    } else {
        Err("그런 항목이 없습니다.".into())
    }
}

/// 플러그인이 맡긴 독을 본 창에 붙이거나(`docked`), 따로 띄우거나(`floating`), 닫는다(`closed`).
/// 다른 스레드에서 돈다: 독이 본 창 안에 있어서, 본 창의 스레드를 세워 두면 안 된다.
#[tauri::command]
pub async fn dock_set(app: AppHandle, id: String, mode: String) -> Reply<CompatView> {
    let mode = match mode.as_str() {
        "docked" => DockMode::Docked,
        "floating" => DockMode::Floating,
        "closed" => DockMode::Closed,
        _ => return Err("그런 방식이 없습니다.".into()),
    };
    crate::blocking(move || {
        if !frontend::dock_set(&id, mode) {
            return Err("그런 창이 없습니다.".into());
        }
        // 독은 화면 스레드에서 움직인다. 움직인 뒤의 모습을 돌려주려고 잠깐 기다린다.
        std::thread::sleep(Duration::from_millis(120));
        view(&app.state::<AppState>())
    })
    .await
}

/// 독이 차지한 폭(실제 화소). 본 화면은 이만큼 안으로 들어가 그린다.
#[derive(Serialize, Clone, Copy)]
pub struct DockInsets {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl From<(i32, i32, i32, i32)> for DockInsets {
    fn from((left, top, right, bottom): (i32, i32, i32, i32)) -> Self {
        Self { left, top, right, bottom }
    }
}

/// 본 화면이 준비됐음을 알린다. 독은 본 창 안쪽의 네 변에 붙는다(크기는 엔진이 본 창에서 직접 읽는다).
/// `on` 이 false 면(화면에 크기가 없을 때) 독 자리를 숨긴다. 지금 독이 차지한 폭을 돌려준다.
#[tauri::command]
pub fn dock_area(on: bool) -> DockInsets {
    frontend::dock_area(on).into()
}

/// 독을 잠그거나 푼다. 잠그면 끌어서 옮기거나, 떼거나, 닫을 수 없다.
#[tauri::command]
pub fn docks_lock(state: State<AppState>, locked: bool) -> Reply<()> {
    frontend::docks_lock(locked);
    with_settings(&state, |s| {
        s.dock_locked = locked;
        Ok(())
    })
}

/// 옆(왼쪽·오른쪽) 독이 창의 높이를 다 쓰게 할지.
#[tauri::command]
pub fn docks_side(state: State<AppState>, on: bool) -> Reply<()> {
    frontend::docks_side(on);
    with_settings(&state, |s| {
        s.dock_side = on;
        Ok(())
    })
}

/// 독 배치를 처음으로 돌린다: 모든 독을 떼어서 닫고, 적어 둔 배치를 지운다.
#[tauri::command]
pub async fn docks_reset(app: AppHandle) -> Reply<CompatView> {
    crate::blocking(move || {
        let state = app.state::<AppState>();
        frontend::docks_reset();
        with_settings(&state, |s| {
            s.dock_state.clear();
            Ok(())
        })?;
        // 독은 화면 스레드에서 움직인다. 움직인 뒤의 모습을 돌려주려고 잠깐 기다린다.
        std::thread::sleep(Duration::from_millis(120));
        view(&state)
    })
    .await
}

/// 사용자가 만든 브라우저 독 하나: 웹 주소를 독으로 띄운다(OBS 의 "사용자 지정 브라우저 독").
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct BrowserDock {
    pub id: String,
    pub title: String,
    pub url: String,
}

/// 적어 둔 브라우저 독을 띄운다. 플러그인을 다 불러온 뒤, 다른 스레드에서 부른다(브라우저가 켜질 때까지 기다린다).
pub fn restore_browser_docks(state: &AppState) {
    let docks = state.settings.lock().map(|s| s.browser_docks.clone()).unwrap_or_default();
    for dock in docks {
        if let Err(e) = frontend::browser_dock_add(&dock.id, &dock.title, &dock.url) {
            log::warn!("브라우저 독 '{}' 를 띄우지 못했다: {e:#}", dock.title);
        }
    }
    // 독이 다 생겼으니 미뤄 둔 배치 되살리기를 푼다([`init_docks`]).
    frontend::release_dock_restore();
}

#[tauri::command]
pub fn browser_docks(state: State<AppState>) -> Reply<Vec<BrowserDock>> {
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    Ok(guard.browser_docks.clone())
}

/// 브라우저 독을 새로 만든다. 주소는 http(s) 만 받는다.
#[tauri::command]
pub async fn browser_dock_add(app: AppHandle, title: String, url: String) -> Reply<CompatView> {
    crate::blocking(move || {
        let state = app.state::<AppState>();
        let (title, url) = (title.trim().to_string(), url.trim().to_string());
        if title.is_empty() {
            return Err("독의 이름을 적어 주세요.".into());
        }
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err("주소는 http:// 나 https:// 로 시작해야 합니다.".into());
        }
        let dock = BrowserDock {
            id: format!("hooklive-browser-{}", chrono::Utc::now().timestamp_millis()),
            title,
            url,
        };
        frontend::browser_dock_add(&dock.id, &dock.title, &dock.url).map_err(|e| format!("{e:#}"))?;
        // 새로 만든 독은 바로 보이게 띄운다.
        frontend::dock_set(&dock.id, DockMode::Floating);
        with_settings(&state, |s| {
            s.browser_docks.push(dock);
            Ok(())
        })?;
        std::thread::sleep(Duration::from_millis(120));
        view(&state)
    })
    .await
}

#[tauri::command]
pub async fn browser_dock_remove(app: AppHandle, id: String) -> Reply<CompatView> {
    crate::blocking(move || {
        let state = app.state::<AppState>();
        frontend::browser_dock_remove(&id);
        with_settings(&state, |s| {
            s.browser_docks.retain(|d| d.id != id);
            Ok(())
        })?;
        view(&state)
    })
    .await
}

/// 화면의 색(어두운 색인지)을 알린다. 독과 플러그인 창의 색을 맞춘다.
#[tauri::command]
pub fn theme_set(dark: bool) {
    frontend::set_theme(dark);
}

/// 독이 붙어 있지 않을 때 본 창이 줄어들 수 있는 가장 작은 크기. `tauri.conf.json` 의 값과 같다.
const WINDOW_MIN: (f64, f64) = (960.0, 620.0);

/// 지난번 독 배치를 엔진에 맡기고, 독 자리의 크기가 바뀌면 화면에 알리게 한다. 엔진을 켠 뒤 한 번 부른다.
pub fn init_docks(app: &AppHandle, state: &AppState) {
    let handle = app.clone();
    frontend::on_dock_insets(move |metrics| {
        let _ = handle.emit("dock-insets", DockInsets::from(metrics.insets));
        // 독이 붙어 있으면 본 창을 그만큼 덜 줄어들게 한다. 그러지 않으면 창을 줄였을 때 독과 본 화면이
        // 들어갈 자리가 모자라 서로 겹친다.
        // Qt 스레드에서 scale_factor를 동기 호출하면 엔진을 기다리는 Tauri와 맞물릴 수 있다.
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if let Some(window) = app.get_webview_window("main") {
                let scale = window.scale_factor().unwrap_or(1.0).max(0.1);
                let width = WINDOW_MIN.0.max(f64::from(metrics.min.0) / scale);
                let height = WINDOW_MIN.1.max(f64::from(metrics.min.1) / scale);
                let _ = window.set_min_size(Some(tauri::LogicalSize::new(width, height)));
            }
        });
    });
    let handle = app.clone();
    frontend::on_dock_key(move |key, ctrl, shift| {
        let _ = handle.emit("dock-key", serde_json::json!({ "key": key, "ctrl": ctrl, "shift": shift }));
    });
    let (saved, locked, side, browser) = state
        .settings
        .lock()
        .map(|s| (s.dock_state.clone(), s.dock_locked, s.dock_side, !s.browser_docks.is_empty()))
        .unwrap_or_default();
    // 브라우저 독은 조금 뒤에 생긴다([`restore_browser_docks`]). 그때까지 배치 되살리기를 미룬다.
    if browser {
        frontend::hold_dock_restore();
    }
    if let Some(bytes) = from_hex(&saved) {
        frontend::restore_docks(bytes);
    }
    if locked {
        frontend::docks_lock(true);
    }
    if side {
        frontend::docks_side(true);
    }
}

/// 지금 독 배치를 설정에 적는다(파일에 쓰는 것은 부른 쪽이 한다). 독이 없으면 적어 둔 것을 그대로 둔다.
pub fn keep_docks(state: &AppState) {
    let Some(bytes) = frontend::dock_state() else {
        return;
    };
    if let Ok(mut settings) = state.settings.lock() {
        settings.dock_state = bytes.iter().map(|b| format!("{b:02x}")).collect();
    }
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok()).collect()
}

#[tauri::command]
pub fn python_set(state: State<AppState>, dir: String) -> Reply<CompatView> {
    let dir = dir.trim().to_string();
    if !dir.is_empty() {
        with_engine(&state, |e| e.enable_python(&dir))?;
    }
    with_settings(&state, |s| {
        s.python_dir = dir;
        Ok(())
    })?;
    view(&state)
}

#[tauri::command]
pub fn script_add(state: State<AppState>, path: String) -> Reply<CompatView> {
    with_engine(&state, |e| e.script_add(&path, None))?;
    store_scripts(&state)?;
    view(&state)
}

#[tauri::command]
pub fn script_remove(state: State<AppState>, idx: usize) -> Reply<CompatView> {
    with_engine(&state, |e| e.script_remove(idx))?;
    store_scripts(&state)?;
    view(&state)
}

#[tauri::command]
pub fn script_reload(state: State<AppState>, idx: usize) -> Reply<CompatView> {
    with_engine(&state, |e| e.script_reload(idx))?;
    view(&state)
}

#[tauri::command]
pub fn script_props(state: State<AppState>, idx: usize) -> Reply<PropsDto> {
    with_engine(&state, |e| e.script_props(idx))
}

#[tauri::command]
pub fn script_update(state: State<AppState>, idx: usize, patch: Value) -> Reply<PropsDto> {
    let props = with_engine(&state, |e| {
        e.script_update(idx, &patch)?;
        e.script_props(idx)
    })?;
    store_scripts(&state)?;
    Ok(props)
}

#[tauri::command]
pub fn script_button(state: State<AppState>, idx: usize, name: String) -> Reply<PropsDto> {
    let props = with_engine(&state, |e| {
        e.script_click(idx, &name)?;
        e.script_props(idx)
    })?;
    store_scripts(&state)?;
    Ok(props)
}

#[tauri::command]
pub fn script_log(state: State<AppState>, idx: usize) -> Reply<Vec<String>> {
    with_engine(&state, |e| e.script_log(idx))
}

// ── 플러그인·스크립트가 시킨 일 ───────────────────────────────────────

fn scene(engine: &Engine, name: &str) -> anyhow::Result<usize> {
    engine.scene_index(name).ok_or_else(|| anyhow!("'{name}' 장면이 없습니다."))
}

// OBS의 서비스 변경과 시작은 서로 다른 콜백이다. 전용 세션은 짧게만 보관하고
// 시작 요청에서 소비한다. 실패하거나 만료돼도 저장된 다른 채널로 대체하지 않는다.
#[derive(Default)]
struct StreamlabsSession(Option<(std::time::Instant, studio_engine::TargetSpec)>, u64);

impl StreamlabsSession {
    fn for_panel(&mut self, generation: u64) -> Reply<&mut Self> {
        if self.1 != generation || frontend::panel_generation() != Some(generation) {
            return Err("이전 TikTok 설정이 취소됐습니다.".into());
        }
        Ok(self)
    }

    fn set(&mut self, server: String, key: String) -> Reply<()> {
        self.0 = None;
        let server = server.trim();
        use studio_engine::Protocol;
        if !matches!(Protocol::parse(server), Some(Protocol::Rtmp | Protocol::Rtmps)) || key.trim().is_empty() {
            return Err("Streamlabs 송출 정보가 올바르지 않습니다.".into());
        }
        self.0 = Some((std::time::Instant::now(), studio_engine::TargetSpec {
            fixed: true,
            id: "streamlabs-session".into(),
            name: "Streamlabs".into(),
            server: server.into(),
            key,
            layout: Layout::Main,
        }));
        Ok(())
    }

    fn expire(&mut self) {
        if self.0.as_ref().is_some_and(|(at, _)| at.elapsed() >= Duration::from_secs(30)) {
            self.0 = None;
        }
    }

    fn take(&mut self) -> Reply<studio_engine::TargetSpec> {
        self.expire();
        self.0.take().map(|(_, spec)| spec).ok_or_else(|| "Streamlabs에서 송출 대상을 다시 확인해 주세요.".into())
    }
}

#[test]
fn streamlabs_sessions_are_single_use_and_fail_closed() {
    let mut s = StreamlabsSession::default();
    let fill = |s: &mut StreamlabsSession| s.set("rtmps://example.test/live".into(), "sample".into()).unwrap();
    assert!(s.take().is_err());
    fill(&mut s);
    assert!(s.for_panel(7).is_err());
    assert_eq!(s.take().unwrap().id, "streamlabs-session");
    assert!(s.take().is_err());
    fill(&mut s);
    s.0.as_mut().unwrap().0 -= Duration::from_secs(31);
    assert!(s.take().is_err());
    fill(&mut s);
    assert!(s.set("https://example.test".into(), "sample".into()).is_err());
    assert!(s.take().is_err());
    assert!(s.set("rtmp://example.test/live".into(), String::new()).is_err());
}

fn handle(app: &AppHandle, state: &AppState, request: Request, mut session: Option<&mut StreamlabsSession>) -> Reply<()> {
    if matches!(request, Request::StreamStop | Request::StreamStopNow) {
        if let Some(session) = session.as_deref_mut() { session.0 = None; }
    }
    match request {
        Request::PanelService { generation, server, key } => {
            let session = session.ok_or("TikTok 패널이 닫혔습니다.")?;
            let session = session.for_panel(generation)?;
            if std::env::var_os("HOOK_LIVE_STREAMLABS_PREFLIGHT").is_some() { return Ok(()); }
            session.set(server, key.0)
        }
        Request::PanelStart(generation) => {
            if frontend::panel_generation() != Some(generation) || !crate::streamlabs_panel::visible() {
                return Err("TikTok 패널이 닫혔습니다.".into());
            }
            let spec = session.ok_or("TikTok 설정이 만료됐습니다.")?.for_panel(generation)?.take()?;
            crate::start_stream_to(state, Some((spec, crate::fixed::companions(generation)?))).map(drop)
        }
        Request::StreamStart | Request::Service { .. } if frontend::panel_generation().is_some() =>
            Err("TikTok 설정을 닫고 다시 시도하세요.".into()),
        Request::Scene(name) => with_engine(state, |e| {
            e.set_program_scene(scene(e, &name)?)?;
            autosave(e, state);
            Ok(())
        }),
        Request::PreviewScene(name) => with_engine(state, |e| {
            e.select_scene(scene(e, &name)?)?;
            autosave(e, state);
            Ok(())
        }),
        Request::Transition(kind) => set_transition(state, Some(kind), None),
        Request::TransitionNamed(name) => set_transition_named(state, &name),
        Request::TransitionMs(ms) => set_transition(state, None, Some(ms)),
        Request::Tbar(position) => set_tbar(state, Some(position)),
        Request::TbarRelease => set_tbar(state, None),
        Request::TrayStreamStart if offer_streamlabs(state)? => request_streamlabs_panel(app),
        Request::TrayStreamStart | Request::StreamStart => crate::start_stream(state).map(drop),
        Request::StreamStop => with_engine(state, Engine::stop_stream),
        Request::StreamStopNow => stop_stream_now(state),
        Request::RecordStart => crate::start_record(state, None, false),
        Request::RecordStop => crate::stop_record(app, state).map(drop),
        Request::ReplayStart => crate::set_replay(state, true),
        Request::ReplayStop => crate::set_replay(state, false),
        Request::ReplaySave => with_engine(state, Engine::save_replay),
        Request::CameraStart => with_engine(state, |e| e.camera(true)),
        Request::CameraStop => with_engine(state, |e| e.camera(false)),
        Request::Studio(on) => with_engine(state, |e| {
            e.studio_mode(on);
            Ok(())
        }),
        Request::Take => with_engine(state, Engine::take_scene),
        Request::Screenshot => crate::extra::take_screenshot(state).map(drop),
        Request::Save => with_engine(state, |e| {
            autosave(e, state);
            Ok(())
        }),
        Request::RecordPause(pause) => with_engine(state, |e| e.pause_recording(pause)),
        Request::RecordSplit => with_engine(state, Engine::split_recording),
        Request::RecordChapter(name) => with_engine(state, |e| e.add_chapter(&name)),
        Request::Collection(name) => library::collection_switch(app.state(), name).map(drop),
        Request::CollectionNew(name) => library::collection_new(app.state(), name).map(drop),
        Request::Profile(name) => library::profile_switch(app.clone(), app.state(), name).map(drop),
        Request::ProfileNew(name) => profile_new(app, name, false),
        Request::ProfileCopy(name) => profile_new(app, name, true),
        Request::ProfileRemove(name) => library::profile_remove(app.state(), name).map(drop),
        Request::Projector { kind, monitor, name, rect } => {
            // OBS 가 쓰는 이름을 이 프로그램의 이름으로 바꾼다.
            let kind = match kind.as_str() {
                "Preview" => "preview",
                "StudioProgram" => "program",
                "Multiview" => "multiview",
                "Scene" => "scene",
                "Source" => "source",
                other => return Err(format!("'{other}' 프로젝터는 없습니다.")),
            };
            with_engine(state, |e| {
                match kind {
                    "source" => e.open_source_view_named(&name, monitor),
                    "scene" => e.open_projector(kind, monitor, scene(e, &name)?),
                    _ => e.open_projector(kind, monitor, 0),
                }?;
                // 플러그인이 창의 자리를 적어 넘겼으면 그 자리에 놓는다.
                if let Some(rect) = rect {
                    e.place_last_projector(rect);
                }
                Ok(())
            })
        }
        // 상호작용은 OBS 처럼 그 소스를 조작하는 창을 띄운다. 나머지는 화면의 설정 칸으로 연다.
        Request::Open { what: "interaction", uuid, .. } => with_engine(state, |e| e.open_source_view(&uuid, -1, true)),
        Request::Open { what, uuid, item } => app
            .emit("compat-open", serde_json::json!({ "what": what, "uuid": uuid, "item": item }))
            .map_err(|e| e.to_string()),
        Request::SourceScreenshot(uuid) => {
            let dir = PathBuf::from(prefs_of(state)?.record_dir);
            std::fs::create_dir_all(&dir).map_err(|e| format!("녹화 폴더를 만들지 못했습니다: {e}"))?;
            let name = chrono::Local::now().format("Screenshot %Y-%m-%d %H-%M-%S%.3f.png").to_string();
            with_engine(state, |e| e.screenshot_source(&uuid, &dir.join(name)))
        }
        Request::PreviewEnabled(on) => with_engine(state, |e| {
            e.show_preview(on);
            frontend::set_preview_enabled(on);
            crate::actions::note_preview(on);
            Ok(())
        }),
        Request::ResetVideo => {
            let (width, height, fps) =
                frontend::video_config().ok_or("플러그인이 적어 둔 영상 설정을 읽지 못했습니다.")?;
            let mut prefs = prefs_of(state)?;
            let video = VideoSpec { width, height, fps };
            if prefs.video == video {
                return Ok(());
            }
            prefs.video = video;
            install_prefs(app, prefs, |_| {}, |s, prefs| s.prefs = prefs.clone())?;
            app.emit("prefs-changed", ()).map_err(|e| e.to_string())
        }
        Request::Service { server, key } => set_service(app, state, &server, &key.0),
        Request::WindowToggle => {
            if let Some(window) = app.get_webview_window("main") {
                let shown = window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false);
                if shown {
                    let _ = window.hide();
                } else {
                    crate::show_main(app);
                }
            }
            frontend::tray_refresh();
            Ok(())
        }
        Request::Quit => {
            // 닫기 단추와 같은 길로 끝낸다(방송 중이면 묻고, 엔진을 내린 뒤에 끝난다).
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.close();
            }
            Ok(())
        }
    }
}

/// 플러그인이 "지금 송출 서비스"로 보는 송출 대상의 자리: 켜 둔 것 가운데 첫째, 없으면 맨 앞.
fn service_target(settings: &Settings) -> Option<usize> {
    settings.targets.iter().position(|t| t.enabled).or((!settings.targets.is_empty()).then_some(0))
}

/// 그 송출 대상을 엔진에 알려, 플러그인이 물으면 돌려줄 수 있게 한다. 바뀌었을 때만 일한다.
fn follow_service(state: &AppState, last: &mut Option<String>) {
    let (server, sealed) = {
        let Ok(guard) = state.settings.lock() else {
            return;
        };
        service_target(&guard).map(|at| (guard.targets[at].server.clone(), guard.targets[at].key.clone())).unwrap_or_default()
    };
    let sign = format!("{server}\n{sealed}");
    if last.as_deref() == Some(sign.as_str()) {
        return;
    }
    let key = if sealed.is_empty() { String::new() } else { win::unprotect(&sealed).unwrap_or_default() };
    frontend::set_standby_service(&server, &key);
    *last = Some(sign);
}

/// 플러그인이 정해 준 방송 서버와 키를 받는다. OBS 에서처럼 "지금 송출 서비스"를 고치는 것이라,
/// 그 자리의 송출 대상([`service_target`])을 고친다. 송출 대상이 하나도 없으면 새로 만든다.
fn set_service(app: &AppHandle, state: &AppState, server: &str, key: &str) -> Reply<()> {
    if std::env::var_os("HOOK_LIVE_STREAMLABS_PREFLIGHT").is_some() {
        log::info!("Streamlabs 연결 시험 중 송출 대상 변경 요청을 저장하지 않았습니다.");
        return Ok(());
    }
    const PLUGIN: &str = "plugin";
    let server = server.trim();
    if studio_engine::Protocol::parse(server).is_none() {
        return Err(format!("플러그인이 정한 서버 주소가 {} 가운데 어느 것도 아니라 받지 않았습니다.", studio_engine::ADDRESS_HELP));
    }
    let sealed = match key.trim() {
        "" => None,
        key => Some(win::protect(key).ok_or("스트림 키를 안전하게 저장하지 못했습니다.")?),
    };
    with_settings(state, |s| {
        match service_target(s).map(|at| &mut s.targets[at]) {
            Some(t) => {
                t.server = server.into();
                if let Some(sealed) = sealed {
                    t.key = sealed;
                }
            }
            None => s.targets.push(Target {
                id: format!("t{}", chrono::Utc::now().timestamp_millis()),
                name: "플러그인이 정한 서버".into(),
                server: server.into(),
                key: sealed.unwrap_or_default(),
                layout: Layout::Main,
                enabled: true,
                platform: PLUGIN.into(),
            }),
        }
        Ok(())
    })?;
    app.emit("targets-changed", ()).map_err(|e| e.to_string())
}

/// 이름으로 기본 전환을 고른다.
fn set_transition_named(state: &AppState, name: &str) -> Reply<()> {
    with_engine(state, |e| e.set_current_transition(name))
}

/// T 바를 옮기거나(`Some`) 놓는다.
fn set_tbar(state: &AppState, position: Option<i32>) -> Reply<()> {
    with_engine(state, |e| match position {
        Some(position) => e.set_tbar(position.clamp(0, 1023) as u32),
        None => e.release_tbar(),
    })
}

/// 방송을 바로 끊는다.
fn stop_stream_now(state: &AppState) -> Reply<()> {
    with_engine(state, Engine::force_stop_stream)
}

/// 새 프로필을 만든다. `copy` 면 지금 설정을 베끼고, 아니면 기본 설정으로 만든다.
fn profile_new(app: &AppHandle, name: String, copy: bool) -> Reply<()> {
    if copy {
        library::profile_duplicate(app.state(), name).map(drop)
    } else {
        library::profile_create(app.clone(), app.state(), name).map(drop)
    }
}

fn set_transition(state: &AppState, kind: Option<String>, ms: Option<u32>) -> Reply<()> {
    let (kind, ms) = with_engine(state, |e| {
        let (now_kind, now_ms) = e.transition();
        e.set_transition(kind.as_deref().unwrap_or(&now_kind), ms.unwrap_or(now_ms))?;
        Ok(e.transition())
    })?;
    with_settings(state, |s| {
        s.prefs.transition_kind = kind;
        s.prefs.transition_ms = ms;
        Ok(())
    })
}

/// 플러그인·스크립트 쪽과 엔진 사이를 잇는 스레드.
/// 시킨 일을 꺼내 처리하고, 엔진 상태를 그쪽에 알려 준다.
pub fn spawn(app: AppHandle) {
    std::thread::spawn(move || {
        let mut round = 0u32;
        let mut service = None;
        let mut session = None;
        let mut generation = None;
        let mut docks = Vec::new();
        loop {
            std::thread::sleep(Duration::from_millis(150));
            let state = app.state::<AppState>();
            if state.closing.load(Ordering::SeqCst) {
                break;
            }
            let current = frontend::panel_generation();
            if current != generation {
                generation = current;
                session = current.map(|id| StreamlabsSession(None, id));
                service = None;
                if current.is_some() { frontend::set_standby_service("", ""); }
            }
            if let Some(s) = &mut session {
                s.expire();
            } else {
                follow_service(&state, &mut service);
            }
            if round % 4 == 0 {
                watch_docks(&app, &mut docks);
            }
            let acted = step(&app, &state, round % 14 == 0, session.as_mut());
            round = if acted { 0 } else { round.wrapping_add(1) };
        }
    });
}

/// 독의 모습이 달라졌으면 화면에 알린다. 사용자가 독을 끌어서 떼거나, 다시 붙이거나, 닫을 수 있고
/// 플러그인이 독을 넣고 뺄 수도 있다. 화면은 이것을 보고 독 자리를 열거나 접는다.
fn watch_docks(app: &AppHandle, last: &mut Vec<DockInfo>) {
    if last.is_empty() && !frontend::has_docks() {
        return;
    }
    let Some(now) = frontend::docks() else {
        return;
    };
    if now != *last {
        let _ = app.emit("docks-changed", &now);
        *last = now;
    }
}

/// 장면 묶음이나 프로필의 목록·지금 것이 바뀌었는지.
static NAMES_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 장면 묶음이나 프로필을 만들었거나, 지웠거나, 이름을 바꿨거나, 갈아탔을 때 부른다. 플러그인에 곧 알린다.
pub fn names_changed() {
    NAMES_DIRTY.store(true, Ordering::SeqCst);
}

/// 장면 묶음과 프로필의 이름 목록, 지금 프로필을 플러그인 쪽에 알린다.
fn tell_names(app: &AppHandle) {
    if let Ok(lib) = library::collections(app.state()) {
        frontend::set_collections(lib.names);
    }
    if let Ok(lib) = library::profiles(app.state()) {
        frontend::set_profiles(lib.names, &lib.current);
    }
}

/// 한 바퀴. `names` 면 장면 묶음과 프로필의 이름 목록도 알려 준다(폴더를 읽으므로 가끔만 한다).
/// 플러그인이 시킨 일이 있었으면 true.
fn step(app: &AppHandle, state: &AppState, names: bool, mut session: Option<&mut StreamlabsSession>) -> bool {
    {
        if let Ok(guard) = state.settings.lock() {
            frontend::set_collection_name(&guard.collection);
        }
        // 묶음이나 프로필을 만들고 지우고 갈아탔으면 다음 바퀴를 기다리지 않고 바로 알린다.
        if names || NAMES_DIRTY.swap(false, Ordering::SeqCst) {
            tell_names(app);
        }
        let requests = frontend::take_requests();
        let acted = !requests.is_empty();
        for request in requests {
            let from_streamlabs = matches!(&request, Request::PanelService { .. } | Request::PanelStart(_));
            let label = match &request {
                Request::Service { .. } | Request::PanelService { .. } => "Service".to_string(),
                _ => format!("{request:?}"),
            };
            if let Err(e) = handle(&app, &state, request, session.as_deref_mut()) {
                if from_streamlabs {
                    log::warn!("Streamlabs 요청 실패 ({label})");
                    let _ = app.emit("streamlabs-error", "송출 실패 · 패널을 닫고 TikTok 화면, 계정 권한과 송출 대상을 다시 확인하세요.");
                } else {
                    log::warn!("플러그인·스크립트가 시킨 일({label})을 하지 못했다: {e}");
                }
            }
        }
        // 시킨 일이 묶음이나 프로필을 바꿨을 수 있다.
        if acted || NAMES_DIRTY.swap(false, Ordering::SeqCst) {
            NAMES_DIRTY.store(false, Ordering::SeqCst);
            tell_names(app);
        }
        // 플러그인이 장면을 만들거나 지웠으면 화면도 다시 그려야 한다.
        let changed = with_engine(state, |e| Ok(e.frontend_sync())).unwrap_or(false);
        if acted || changed {
            let _ = app.emit("engine-changed", ());
        }
        acted
    }
}
