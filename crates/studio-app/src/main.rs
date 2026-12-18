//! 방송 프로그램 화면. 창은 Tauri(웹뷰)가 그리고, 미리보기는 libobs 가 자식 창에 직접 그린다.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod cli;
mod compat;
mod context_menu;
mod editing_more;
mod extra;
mod general_more;
mod hotkeys;
mod http;
mod library;
mod mixer_more;
mod output_more;
mod platforms;
mod settings;
mod fixed;
mod floating;
mod streamlabs_panel;
mod tiktok;
mod update;
mod watch;
mod win;

use std::collections::HashMap;
use std::ffi::c_void;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde::Serialize;
use serde_json::Value;
use studio_engine::{
    BoxDto, Engine, FilterDto, KindDto, Layout, Levels, PreviewRect, PropsDto, RecordOptions,
    Snapshot, TargetSpec,
};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, WindowEvent};

use hotkeys::Hotkeys;
use settings::{Prefs, Settings, Target, DEFAULT_NAME, KEY_MASK};

/// 알림 영역 아이콘의 이름.
const TRAY: &str = "main";

/// 설정과 장면 묶음을 두는 곳: `%APPDATA%\HooK Live`.
pub(crate) struct Dirs {
    /// `%APPDATA%\HooK Live`. 설정, 장면, 플러그인 설정, 기록이 모두 이 안에 있다.
    pub home: PathBuf,
    pub settings: PathBuf,
    /// 장면 묶음 파일(`<이름>.json`)을 두는 폴더.
    pub collections: PathBuf,
    /// 프로필 파일(`<이름>.json`)을 두는 폴더.
    pub profiles: PathBuf,
    /// 내려받은 스티커를 두는 폴더.
    pub stickers: PathBuf,
}

impl Dirs {
    fn new() -> anyhow::Result<Self> {
        let base = std::env::var_os("APPDATA").ok_or_else(|| anyhow!("APPDATA 를 찾을 수 없습니다."))?;
        let dir = PathBuf::from(base).join("HooK Live");
        std::fs::create_dir_all(&dir)?;
        let dirs = Self {
            settings: dir.join("settings.json"),
            collections: dir.join("collections"),
            profiles: dir.join("profiles"),
            stickers: dir.join("stickers"),
            home: dir,
        };
        std::fs::create_dir_all(&dirs.collections)?;
        std::fs::create_dir_all(&dirs.profiles)?;
        // 장면 묶음이 하나뿐이던 때의 파일을 새 자리로 옮긴다.
        let old = dirs.home.join("scenes.json");
        let first = dirs.collection(DEFAULT_NAME);
        if old.exists() && !first.exists() {
            if let Err(e) = std::fs::rename(&old, &first) {
                log::warn!("예전 장면 묶음 파일을 옮기지 못했다: {e}");
            }
        }
        Ok(dirs)
    }

    pub fn collection(&self, name: &str) -> PathBuf {
        self.collections.join(format!("{name}.json"))
    }

    pub fn profile(&self, name: &str) -> PathBuf {
        self.profiles.join(format!("{name}.json"))
    }
}

pub(crate) struct AppState {
    /// 엔진은 창이 닫힐 때 먼저 내려놓아야 해서 `Option` 으로 둔다.
    pub engine: Mutex<Option<Engine>>,
    levels: OnceLock<Arc<Levels>>,
    pub settings: Mutex<Settings>,
    hotkeys: Mutex<Option<Hotkeys>>,
    /// 닫는 중이면 true. 엔진을 내리는 동안 닫기가 또 와도 한 번만 처리한다.
    pub closing: AtomicBool,
    pub dirs: Dirs,
    /// 지금 쓰는 장면 묶음 파일. 잠깐만 잡고, 다른 잠금을 잡은 채로 기다리지 않는다.
    pub scenes: Mutex<PathBuf>,
    /// 눌러서 말하기 키(`watch::pack`). 0 이면 안 쓴다.
    pub ptt_key: AtomicU32,
    /// 맨 앞에 나온 창을 화면에 알릴지.
    pub foreground: AtomicBool,
    /// 최소화하면 알림 영역으로 보낼지.
    tray_minimize: AtomicBool,
}

pub(crate) type Reply<T> = Result<T, String>;

pub(crate) fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// 엔진 잠금을 잡는다. 다른 스레드가 쥐고 있어 기다려야 하면, 기다리는 동안 이 스레드의 창으로 "보내고 답을
/// 기다리는" 메시지를 받아 준다. 플러그인의 독이 본 창 안에 붙어 있을 때, 잠금을 쥔 스레드가 플러그인 화면의
/// 답을 기다리고 그 화면은 본 창의 답을 기다리는 일이 있어서다. 받아 주지 않으면 셋이 서로 기다리다 굳는다.
fn lock_engine(state: &AppState) -> Reply<std::sync::MutexGuard<'_, Option<Engine>>> {
    loop {
        match state.engine.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(_)) => return Err("엔진 잠금이 깨졌습니다.".to_string()),
            Err(std::sync::TryLockError::WouldBlock) => {
                studio_engine::serve_sent_messages();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

pub(crate) fn with_engine<T>(state: &AppState, f: impl FnOnce(&mut Engine) -> anyhow::Result<T>) -> Reply<T> {
    let mut guard = lock_engine(state)?;
    let engine = guard.as_mut().ok_or("엔진이 꺼져 있습니다.")?;
    f(engine).map_err(text)
}

/// 엔진을 바꾸고, 장면 묶음을 저장한 뒤, 새 상태를 돌려준다.
pub(crate) fn edit(state: &AppState, f: impl FnOnce(&mut Engine) -> anyhow::Result<()>) -> Reply<Snapshot> {
    with_engine(state, |engine| {
        f(engine)?;
        autosave(engine, state);
        Ok(engine.snapshot())
    })
}

/// 되돌릴 지점을 남기고 엔진을 바꾼다. 실패하면 남긴 지점을 버린다.
/// `key` 가 같은 일이 바로 이어지면(끌기, 숫자 올리기) 한 번으로 친다.
pub(crate) fn marked<T>(
    engine: &mut Engine,
    label: &str,
    key: &str,
    f: impl FnOnce(&mut Engine) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let fresh = engine.mark(label, key);
    let out = f(engine);
    if out.is_err() && fresh {
        engine.unmark();
    }
    out
}

/// [`edit`] 와 같되 실행 취소로 되돌릴 수 있다.
pub(crate) fn change(
    state: &AppState,
    label: &str,
    key: &str,
    f: impl FnOnce(&mut Engine) -> anyhow::Result<()>,
) -> Reply<Snapshot> {
    edit(state, |e| marked(e, label, key, f))
}

pub(crate) fn autosave(engine: &Engine, state: &AppState) {
    // 플러그인이 "여러 가지를 고치는 중이니 저장을 미뤄라"고 했으면 건너뛴다. 다 고치면 플러그인이 저장을
    // 시킨다. 프로그램을 끝낼 때는 미루지 않는다.
    if studio_engine::frontend::saves_deferred() && !state.closing.load(Ordering::SeqCst) {
        return;
    }
    let Ok(path) = state.scenes.lock().map(|p| p.clone()) else {
        return;
    };
    if let Err(e) = engine.save_collection(&path) {
        log::warn!("장면 묶음을 저장하지 못했다: {e:#}");
    }
}

pub(crate) fn with_settings<T>(state: &AppState, f: impl FnOnce(&mut Settings) -> anyhow::Result<T>) -> Reply<T> {
    let mut guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    let out = f(&mut guard).map_err(text)?;
    guard.save(&state.dirs.settings).map_err(text)?;
    Ok(out)
}

pub(crate) fn prefs_of(state: &AppState) -> Reply<Prefs> {
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    Ok(guard.prefs.clone())
}

/// 오래 걸리는 일(인터넷 요청, 파일 옮겨 담기)을 화면이 멈추지 않게 다른 스레드에서 한다.
pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Reply<T> + Send + 'static) -> Reply<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| "작업이 중단됐습니다.".to_string())?
}

fn owner(window: &WebviewWindow) -> *mut c_void {
    window.hwnd().map(|h| h.0 as *mut c_void).unwrap_or(std::ptr::null_mut())
}

// ── 상태 ──────────────────────────────────────────────────────────────

#[tauri::command]
fn snapshot(state: State<AppState>) -> Reply<Snapshot> {
    with_engine(&state, |engine| Ok(engine.snapshot()))
}

/// 소리 크기. 자주 불리므로 엔진 잠금을 잡지 않는다.
#[tauri::command]
fn levels(state: State<AppState>) -> HashMap<String, f32> {
    state.levels.get().map(|l| l.read()).unwrap_or_default()
}

/// 바뀐 것을 저장만 한다. 끌기처럼 잦은 조작이 끝났을 때 화면이 부른다.
#[tauri::command]
fn commit(state: State<AppState>) -> Reply<Snapshot> {
    edit(&state, |e| {
        e.clear_guides();
        Ok(())
    })
}

// ── 미리보기 ──────────────────────────────────────────────────────────

/// 화면이 미리보기 자리(실제 화소 단위)를 알려 준다. 창 크기가 바뀔 때마다 온다.
#[tauri::command]
fn set_preview_rect(
    window: WebviewWindow,
    state: State<AppState>,
    monitor: Option<bool>,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Reply<()> {
    let hwnd = owner(&window);
    if hwnd.is_null() {
        return Err("창을 찾지 못했습니다.".into());
    }
    with_engine(&state, |engine| {
        // SAFETY: `hwnd` 는 지금 이 명령을 받은 살아 있는 창이다. 창이 닫히기 전에
        // `on_window_event` 가 엔진을 내려놓아 미리보기를 먼저 없앤다.
        let rect = PreviewRect { x, y, width, height };
        unsafe {
            if monitor.unwrap_or(false) {
                engine.place_monitor(hwnd, rect)
            } else {
                engine.place_preview(hwnd, rect)
            }
        }
    })
}

#[tauri::command]
fn show_preview(state: State<AppState>, on: bool) -> Reply<()> {
    with_engine(&state, |engine| {
        engine.show_preview(on);
        Ok(())
    })
}

#[tauri::command]
fn broadcast_layout(state: State<AppState>, layout: Layout, ids: Vec<String>) -> Reply<(Snapshot, Vec<TargetView>)> {
    let snap = with_engine(&state, |e| {
        if e.streaming() { bail!("송출을 멈춘 뒤 방송 방향을 바꿔 주세요."); }
        if layout == Layout::Vertical { e.set_vertical(true)?; }
        e.set_layout(layout);
        autosave(e, &state);
        Ok(e.snapshot())
    })?;
    let targets = with_settings(&state, |s| {
        if layout == Layout::Vertical { s.prefs.vertical = true; }
        for t in &mut s.targets {
            if t.enabled && !fixed::protected(t) && ids.contains(&t.id) { t.layout = layout; }
        }
        Ok(target_views(s))
    })?;
    Ok((snap, targets))
}

#[tauri::command]
fn layout_set(state: State<AppState>, layout: Layout) -> Reply<Snapshot> {
    with_engine(&state, |engine| {
        engine.set_layout(layout);
        Ok(engine.snapshot())
    })
}

// ── 장면 ──────────────────────────────────────────────────────────────

#[tauri::command]
fn scene_add(state: State<AppState>, name: String) -> Reply<Snapshot> {
    change(&state, "장면 추가", "scene", |e| e.add_scene(&name))
}

#[tauri::command]
fn scene_rename(state: State<AppState>, idx: usize, name: String) -> Reply<Snapshot> {
    change(&state, "장면 이름 바꾸기", "scene", |e| e.rename_scene(idx, &name))
}

#[tauri::command]
fn scene_remove(state: State<AppState>, idx: usize) -> Reply<Snapshot> {
    change(&state, "장면 지우기", "scene", |e| e.remove_scene(idx))
}

#[tauri::command]
fn scene_select(state: State<AppState>, idx: usize) -> Reply<Snapshot> {
    edit(&state, |e| e.select_scene(idx))
}

#[tauri::command]
fn studio_mode(state: State<AppState>, on: bool) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.studio_mode(on);
        Ok(e.snapshot())
    })
}

#[tauri::command]
fn take_scene(state: State<AppState>) -> Reply<Snapshot> {
    edit(&state, Engine::take_scene)
}

#[tauri::command]
fn transition_kinds(state: State<AppState>) -> Reply<Vec<KindDto>> {
    with_engine(&state, |e| Ok(e.transition_kinds()))
}

#[tauri::command]
fn transition_set(state: State<AppState>, kind: String, ms: u32) -> Reply<Snapshot> {
    let snap = with_engine(&state, |e| {
        e.set_transition(&kind, ms)?;
        Ok(e.snapshot())
    })?;
    with_settings(&state, |s| {
        s.prefs.transition_kind = snap.transition.kind.clone();
        s.prefs.transition_ms = snap.transition.ms;
        Ok(())
    })?;
    Ok(snap)
}

// ── 소스와 배치 ───────────────────────────────────────────────────────

#[tauri::command]
fn source_kinds(state: State<AppState>) -> Reply<Vec<KindDto>> {
    with_engine(&state, |e| Ok(e.source_kinds()))
}

#[derive(Serialize)]
pub(crate) struct Added {
    pub uuid: String,
    pub snap: Snapshot,
}

/// 소스를 지금 장면에 넣는다. 실행 취소로 되돌릴 수 있다.
pub(crate) fn add_source(state: &AppState, kind: &str, name: &str, settings: Option<&Value>) -> Reply<Added> {
    with_engine(state, |e| {
        let uuid = marked(e, "소스 추가", "add", |e| e.add_source(kind, name, settings))?;
        autosave(e, state);
        Ok(Added {
            uuid,
            snap: e.snapshot(),
        })
    })
}

#[tauri::command]
fn source_add(
    state: State<AppState>,
    kind: String,
    name: String,
    settings: Option<Value>,
) -> Reply<Added> {
    add_source(&state, &kind, &name, settings.as_ref())
}

#[tauri::command]
fn source_rename(state: State<AppState>, uuid: String, name: String) -> Reply<Snapshot> {
    change(&state, "소스 이름 바꾸기", "rename", |e| e.rename_source(&uuid, &name))
}

#[tauri::command]
fn item_remove(state: State<AppState>, id: i64) -> Reply<Snapshot> {
    change(&state, "소스 지우기", "remove", |e| e.remove_item(id))
}

#[tauri::command]
fn item_order(state: State<AppState>, id: i64, how: String) -> Reply<Snapshot> {
    change(&state, "순서 바꾸기", &format!("order:{id}"), |e| e.reorder_item(id, &how))
}

#[tauri::command]
fn item_visible(state: State<AppState>, id: i64, on: bool) -> Reply<Snapshot> {
    change(&state, "보이기 바꾸기", "visible", |e| e.set_item_visible(id, on))
}

#[tauri::command]
fn item_locked(state: State<AppState>, id: i64, on: bool) -> Reply<Snapshot> {
    change(&state, "잠금 바꾸기", "locked", |e| e.set_item_locked(id, on))
}

#[tauri::command]
fn item_select(state: State<AppState>, id: i64) -> Reply<Option<BoxDto>> {
    with_engine(&state, |e| Ok(e.select_item(id)))
}

#[tauri::command]
fn preview_pick(state: State<AppState>, x: f32, y: f32) -> Reply<Option<BoxDto>> {
    with_engine(&state, |e| Ok(e.pick(x, y)))
}

#[tauri::command]
fn item_box(state: State<AppState>, id: i64) -> Reply<BoxDto> {
    with_engine(&state, |e| e.item_box(id))
}

#[tauri::command]
fn item_move(state: State<AppState>, id: i64, dx: f32, dy: f32) -> Reply<BoxDto> {
    with_engine(&state, |e| marked(e, "옮기기", &format!("move:{id}"), |e| e.move_item(id, dx, dy)))
}

#[tauri::command]
fn item_resize(
    state: State<AppState>,
    id: i64,
    hx: f32,
    hy: f32,
    px: f32,
    py: f32,
    free: bool,
) -> Reply<BoxDto> {
    with_engine(&state, |e| {
        marked(e, "크기 바꾸기", &format!("resize:{id}"), |e| e.resize_item(id, hx, hy, px, py, free))
    })
}

#[tauri::command]
fn item_crop(state: State<AppState>, id: i64, hx: f32, hy: f32, px: f32, py: f32) -> Reply<BoxDto> {
    with_engine(&state, |e| marked(e, "자르기", &format!("crop:{id}"), |e| e.crop_item(id, hx, hy, px, py)))
}

#[tauri::command]
fn item_arrange(state: State<AppState>, id: i64, how: String) -> Reply<BoxDto> {
    with_engine(&state, |e| {
        let b = marked(e, "맞추기", "arrange", |e| e.arrange_item(id, &how))?;
        autosave(e, &state);
        Ok(b)
    })
}

// ── 설정 항목과 필터 ──────────────────────────────────────────────────

#[tauri::command]
fn source_props(state: State<AppState>, uuid: String) -> Reply<PropsDto> {
    with_engine(&state, |e| e.source_props(&uuid))
}

#[tauri::command]
fn source_update(state: State<AppState>, uuid: String, patch: Value) -> Reply<PropsDto> {
    with_engine(&state, |e| {
        let props = marked(e, "소스 설정", &format!("props:{uuid}"), |e| e.update_source(&uuid, &patch))?;
        autosave(e, &state);
        Ok(props)
    })
}

#[tauri::command]
fn source_button(state: State<AppState>, uuid: String, name: String) -> Reply<PropsDto> {
    with_engine(&state, |e| e.click_source_button(&uuid, &name))
}

#[tauri::command]
fn filters(state: State<AppState>, uuid: String) -> Reply<Vec<FilterDto>> {
    with_engine(&state, |e| e.filters(&uuid))
}

#[tauri::command]
fn filter_kinds(state: State<AppState>, uuid: String) -> Reply<Vec<KindDto>> {
    with_engine(&state, |e| e.filter_kinds(&uuid))
}

#[tauri::command]
fn filter_add(state: State<AppState>, uuid: String, kind: String) -> Reply<String> {
    with_engine(&state, |e| {
        let id = marked(e, "필터 추가", "filter-add", |e| e.add_filter(&uuid, &kind))?;
        autosave(e, &state);
        Ok(id)
    })
}

#[tauri::command]
fn filter_remove(state: State<AppState>, uuid: String, filter: String) -> Reply<Snapshot> {
    change(&state, "필터 지우기", "filter-remove", |e| e.remove_filter(&uuid, &filter))
}

#[tauri::command]
fn filter_move(state: State<AppState>, uuid: String, filter: String, up: bool) -> Reply<Snapshot> {
    change(&state, "필터 순서", &format!("filter-move:{filter}"), |e| e.move_filter(&uuid, &filter, up))
}

#[tauri::command]
fn filter_enable(state: State<AppState>, uuid: String, filter: String, on: bool) -> Reply<Snapshot> {
    change(&state, "필터 켜고 끄기", &format!("filter-enable:{filter}"), |e| {
        e.set_filter_enabled(&uuid, &filter, on)
    })
}

#[tauri::command]
fn filter_props(state: State<AppState>, uuid: String, filter: String) -> Reply<PropsDto> {
    with_engine(&state, |e| e.filter_props(&uuid, &filter))
}

#[tauri::command]
fn filter_update(
    state: State<AppState>,
    uuid: String,
    filter: String,
    patch: Value,
) -> Reply<PropsDto> {
    with_engine(&state, |e| {
        let props = marked(e, "필터 설정", &format!("fprops:{filter}"), |e| e.update_filter(&uuid, &filter, &patch))?;
        autosave(e, &state);
        Ok(props)
    })
}

// ── 소리 ──────────────────────────────────────────────────────────────

/// 슬라이더를 끄는 동안 계속 온다. 저장은 손을 뗐을 때 `commit` 으로 한다.
#[tauri::command]
fn audio_volume(state: State<AppState>, uuid: String, db: f32) -> Reply<()> {
    with_engine(&state, |e| e.set_volume(&uuid, db))
}

#[tauri::command]
fn audio_mute(state: State<AppState>, uuid: String, muted: bool) -> Reply<Snapshot> {
    edit(&state, |e| e.set_muted(&uuid, muted))
}

#[tauri::command]
fn audio_monitor(state: State<AppState>, uuid: String, mode: i32) -> Reply<Snapshot> {
    edit(&state, |e| e.set_monitoring(&uuid, mode))
}

#[tauri::command]
fn audio_sync(state: State<AppState>, uuid: String, ms: i64) -> Reply<Snapshot> {
    edit(&state, |e| e.set_audio_sync(&uuid, ms))
}

#[tauri::command]
fn audio_add(state: State<AppState>, mic: bool) -> Reply<Added> {
    with_engine(&state, |e| {
        let uuid = e.add_audio_device(mic)?;
        autosave(e, &state);
        Ok(Added {
            uuid,
            snap: e.snapshot(),
        })
    })
}

#[tauri::command]
fn audio_remove(state: State<AppState>, uuid: String) -> Reply<Snapshot> {
    edit(&state, |e| e.remove_audio_device(&uuid))
}

// ── 송출 대상 ─────────────────────────────────────────────────────────

/// 화면에 보내는 송출 대상. 키 자체는 보내지 않고 있는지만 알린다.
#[derive(Serialize)]
pub(crate) struct TargetView {
    fixed: bool,
    id: String,
    name: String,
    server: String,
    has_key: bool,
    /// 키가 있어야 보낼 수 있는 방식인지(RTMP). SRT·RIST·WHIP 은 키 없이도 보낸다.
    needs_key: bool,
    layout: Layout,
    enabled: bool,
    platform: String,
}

/// RTMP 는 스트림 키가 있어야 한다. SRT 의 stream id, RIST 의 암호문, WHIP 의 토큰은 받는 쪽에 따라 비워도 된다.
fn needs_key(server: &str) -> bool {
    use studio_engine::Protocol;
    matches!(Protocol::parse(server), Some(Protocol::Rtmp | Protocol::Rtmps) | None)
}

pub(crate) fn target_views(settings: &Settings) -> Vec<TargetView> {
    settings
        .targets
        .iter()
        .map(|t| TargetView {
            fixed: fixed::protected(t),
            id: t.id.clone(),
            name: t.name.clone(),
            server: t.server.clone(),
            has_key: !t.key.is_empty(),
            needs_key: needs_key(&t.server),
            layout: t.layout,
            enabled: t.enabled,
            platform: t.platform.clone(),
        })
        .collect()
}

#[tauri::command]
fn targets_get(state: State<AppState>) -> Reply<Vec<TargetView>> {
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    Ok(target_views(&guard))
}

/// 새로 만들거나 고친다. `key` 가 비어 있으면 넣어 둔 키를 그대로 둔다.
#[tauri::command]
fn target_save(
    state: State<AppState>,
    id: Option<String>,
    name: String,
    server: String,
    key: Option<String>,
    layout: Layout,
    enabled: bool,
    platform: Option<String>,
) -> Reply<Vec<TargetView>> {
    let platform = platform.unwrap_or_default();
    with_settings(&state, |s| {
        let name = name.trim();
        let server = server.trim();
        if name.is_empty() {
            bail!("이름을 넣어 주세요.");
        }
        if studio_engine::Protocol::parse(server).is_none() {
            bail!("서버 주소는 {} 가운데 하나로 시작해야 합니다.", studio_engine::ADDRESS_HELP);
        }
        let key = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
        let sealed = match &key {
            Some(k) => Some(win::protect(k).ok_or_else(|| anyhow!("스트림 키를 안전하게 저장하지 못했습니다."))?),
            None => None,
        };
        match id.and_then(|id| s.targets.iter_mut().find(|t| t.id == id)) {
            Some(t) => {
                t.name = name.into();
                t.server = server.into();
                t.layout = layout;
                t.enabled = enabled;
                if let Some(sealed) = sealed {
                    t.key = sealed;
                }
            }
            None => s.targets.push(Target {
                id: format!("t{}", chrono::Utc::now().timestamp_millis()),
                name: name.into(),
                server: server.into(),
                key: sealed.unwrap_or_default(),
                layout,
                enabled,
                platform,
            }),
        }
        Ok(target_views(s))
    })
}

#[tauri::command]
fn target_enable(state: State<AppState>, id: String, on: bool) -> Reply<Vec<TargetView>> {
    with_settings(&state, |s| {
        if let Some(t) = s.targets.iter_mut().find(|t| t.id == id) {
            t.enabled = on;
        }
        Ok(target_views(s))
    })
}

#[tauri::command]
fn target_remove(state: State<AppState>, id: String) -> Reply<Vec<TargetView>> {
    with_settings(&state, |s| {
        s.targets.retain(|t| t.id != id);
        Ok(target_views(s))
    })
}

// ── 송출과 녹화 ───────────────────────────────────────────────────────

#[derive(Serialize)]
pub(crate) struct TargetResult {
    id: String,
    name: String,
    error: Option<String>,
}

#[derive(Serialize)]
struct StreamStarted {
    results: Vec<TargetResult>,
    snap: Snapshot,
}

#[tauri::command]
fn stream_start(state: State<AppState>) -> Reply<StreamStarted> {
    let results = start_stream(&state)?;
    let snap = with_engine(&state, |e| Ok(e.snapshot()))?;
    Ok(StreamStarted { results, snap })
}

/// 켜 둔 송출 대상으로 송출을 시작한다. 화면 단추와 플러그인·스크립트가 같이 쓴다.
pub(crate) fn start_stream(state: &AppState) -> Reply<Vec<TargetResult>> {
    start_stream_to(state, None)
}

fn stream_specs(saved: &[Target], session: Option<TargetSpec>) -> Reply<Vec<TargetSpec>> {
    // 플러그인 송출 때는 다른 채널의 키를 풀지도 않는다.
    if let Some(spec) = session { return Ok(vec![spec]); }
    saved.iter().filter(|t| t.enabled).map(|t| {
        let key = if !t.key.is_empty() {
            win::unprotect(&t.key).ok_or_else(|| {
                format!("'{}' 의 스트림 키를 읽지 못했습니다. 키를 다시 넣어 주세요.", t.name)
            })?
        } else if needs_key(&t.server) {
            return Err(format!("'{}' 에 스트림 키가 없습니다. 송출 대상을 눌러 키를 넣어 주세요.", t.name));
        } else {
            String::new()
        };
        let fixed = fixed::protected(t);
        Ok(TargetSpec {
            fixed,
            id: t.id.clone(),
            name: t.name.clone(),
            server: t.server.clone(),
            key,
            layout: if fixed { Layout::Main } else { t.layout },
        })
    }).collect()
}

#[test]
fn streamlabs_never_opens_another_saved_target() {
    let saved = [Target {
        id: "manual".into(), name: "Manual".into(), server: "rtmp://example.test/live".into(),
        key: String::new(), layout: Layout::Main, enabled: true, platform: String::new(),
    }];
    assert!(stream_specs(&saved, None).is_err());
    let single = TargetSpec {
        fixed: true,
        id: "streamlabs-session".into(), name: "Streamlabs".into(), server: "rtmps://example.test/live".into(),
        key: "synthetic".into(), layout: Layout::Main,
    };
    let specs = stream_specs(&saved, Some(single)).unwrap();
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].id, "streamlabs-session");
    assert!(saved[0].key.is_empty());
}

fn start_stream_to(state: &AppState, session: Option<(TargetSpec, Vec<Target>)>) -> Reply<Vec<TargetResult>> {
    if std::env::var_os("HOOK_LIVE_STREAMLABS_PREFLIGHT").is_some() {
        return Err("Streamlabs 연결 시험 중에는 실제 송출을 시작하지 않습니다.".into());
    }
    let (specs, encode, vertical_kbps, delay) = {
        let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
        let specs = match session {
            Some((spec, extra)) => fixed::session_specs(&guard.targets, spec, &extra)?,
            None => stream_specs(&guard.targets, None)?,
        };
        let encode = guard.prefs.stream_encode();
        (
            specs,
            encode,
            guard.prefs.vertical_video_kbps.unwrap_or(encode.video_kbps),
            guard.prefs.stream_delay,
        )
    };
    // 인코더별 설정, 네트워크 옵션, 대상의 사용자 이름·암호를 엔진에 먼저 넣어 둔다.
    output_more::arm(state)?;
    with_engine(state, |engine| {
        let names: HashMap<String, String> =
            specs.iter().map(|t| (t.id.clone(), t.name.clone())).collect();
        let report = engine.start_dual_stream(&specs, encode, vertical_kbps, delay)?;
        if specs.iter().any(|t| t.fixed) && report.iter().any(|(_, err)| err.is_some()) {
            engine.stop_stream()?;
            bail!("일부 대상에 연결되지 않아 동시송출을 중지했습니다. 송출 설정을 확인하세요.");
        }
        Ok(report
            .into_iter()
            .map(|(id, error)| TargetResult {
                name: names.get(&id).cloned().unwrap_or_default(),
                id,
                error,
            })
            .collect())
    })
}

#[tauri::command]
fn stream_stop(state: State<AppState>) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.stop_stream()?;
        Ok(e.snapshot())
    })
}

#[tauri::command]
fn record_start(state: State<AppState>, layout: Option<Layout>, both: Option<bool>) -> Reply<Snapshot> {
    start_record(&state, layout, both.unwrap_or(false))?;
    with_engine(&state, |e| Ok(e.snapshot()))
}

pub(crate) fn start_record(state: &AppState, layout: Option<Layout>, both: bool) -> Reply<()> {
    let prefs = prefs_of(state)?;
    let (dir, format, encode) = (PathBuf::from(&prefs.record_dir), prefs.record_format.clone(), prefs.record_encode());
    let options = RecordOptions {
        split_minutes: prefs.record_split_min,
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("녹화 폴더를 만들지 못했습니다: {e}"))?;
    let layout = layout.unwrap_or(Layout::Main);
    // 파일 이름 형식·형식별 확장자·덮어쓰기는 `output_more` 가 정한다. 형식을 정하지 않았으면 예전 이름 그대로다.
    let (path, vertical) = output_more::record_paths(&prefs, layout == Layout::Vertical);
    output_more::arm(state)?;
    with_engine(state, |e| {
        if both {
            e.record_pair(&path, &vertical, &format, encode, options)?;
        } else {
            e.record_layout(&path, &format, encode, layout, options)?;
        }
        Ok(())
    })
}

#[tauri::command]
fn replay_toggle(state: State<AppState>, enabled: bool) -> Reply<Snapshot> {
    set_replay(&state, enabled)?;
    with_engine(&state, |e| Ok(e.snapshot()))
}

pub(crate) fn set_replay(state: &AppState, enabled: bool) -> Reply<()> {
    let prefs = prefs_of(state)?;
    if enabled {
        output_more::arm(state)?;
    }
    with_engine(state, |e| {
        if enabled {
            let dir = Path::new(&prefs.record_dir);
            std::fs::create_dir_all(dir)?;
            e.start_replay(dir, prefs.replay_seconds, prefs.record_encode())?;
        } else {
            e.stop_replay()?;
        }
        Ok(())
    })
}

#[tauri::command]
fn replay_save(state: State<AppState>) -> Reply<Snapshot> {
    with_engine(&state, |e| { e.save_replay()?; Ok(e.snapshot()) })
}

#[tauri::command]
fn camera_toggle(state: State<AppState>, enabled: bool) -> Reply<Snapshot> {
    with_engine(&state, |e| { e.camera(enabled)?; Ok(e.snapshot()) })
}

#[tauri::command]
fn tiktok_center() {
    win::open(Path::new("https://livecenter.tiktok.com/activity/obs_onboarding"));
}

#[derive(Serialize)]
struct RecordStopped {
    path: String,
    snap: Snapshot,
}

#[tauri::command]
fn record_stop(app: AppHandle, state: State<AppState>) -> Reply<RecordStopped> {
    let path = stop_record(&app, &state)?;
    let snap = with_engine(&state, |e| Ok(e.snapshot()))?;
    Ok(RecordStopped {
        path: path.display().to_string(),
        snap,
    })
}

pub(crate) fn stop_record(app: &AppHandle, state: &AppState) -> Reply<PathBuf> {
    let remux = prefs_of(state)?.record_remux;
    let path = with_engine(state, |e| e.stop_recording())?;
    let app = app.clone();
    // mkv 로 녹화했으면 뒤에서 mp4 로 옮겨 담는다. 끝나면 화면에 알린다.
    if remux && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("mkv")) {
        let from = path.clone();
        std::thread::spawn(move || {
            let payload = match studio_engine::remux(&from) {
                Ok(made) => serde_json::json!({ "path": made.display().to_string(), "error": null }),
                Err(e) => {
                    log::warn!("녹화 파일을 mp4 로 옮겨 담지 못했다: {e:#}");
                    serde_json::json!({ "path": from.display().to_string(), "error": format!("{e:#}") })
                }
            };
            let _ = app.emit("remux-done", payload);
        });
    }
    Ok(path)
}

// ── 설정 ──────────────────────────────────────────────────────────────

#[tauri::command]
fn prefs_get(state: State<AppState>) -> Reply<Prefs> {
    Ok(prefs_of(&state)?.masked())
}

#[derive(Serialize)]
pub(crate) struct PrefsSaved {
    prefs: Prefs,
    /// 다른 프로그램이 이미 쓰고 있어 잡지 못한 단축키의 동작 이름.
    failed_hotkeys: Vec<String>,
    snap: Snapshot,
}

/// 새 설정을 엔진과 단축키, 알림 영역에 먹인다. 영상 설정은 엔진이 받아 줘야 한다
/// (녹화·송출 중에는 거절된다). 그 뒤에야 `store` 로 설정 파일에 적는다.
pub(crate) fn install_prefs(
    app: &AppHandle,
    prefs: Prefs,
    also: impl FnOnce(&mut Engine),
    store: impl FnOnce(&mut Settings, &Prefs),
) -> Reply<PrefsSaved> {
    let state = app.state::<AppState>();
    let snap = with_engine(&state, |e| {
        // 출력(축소) 크기, 분수 fps, 색 형식까지 같이 먹인다. 달라진 것이 없으면 엔진이 건드리지 않는다.
        e.set_video_full(prefs.video, &prefs.output.video)?;
        e.set_vertical(prefs.vertical)?;
        e.set_stats_dir(Path::new(&prefs.record_dir));
        e.set_output_more(prefs.output_more());
        also(e);
        autosave(e, &state);
        Ok(e.snapshot())
    })?;
    let failed_hotkeys = bind_hotkeys(&state, &prefs);
    with_settings(&state, |s| {
        store(s, &prefs);
        Ok(())
    })?;
    follow_prefs(app, &prefs);
    output_more::follow(&prefs);
    Ok(PrefsSaved {
        prefs: prefs.masked(),
        failed_hotkeys,
        snap,
    })
}

/// 설정에서 바로 읽어 쓰는 값들을 새 설정에 맞춘다.
fn follow_prefs(app: &AppHandle, prefs: &Prefs) {
    let state = app.state::<AppState>();
    state.ptt_key.store(watch::pack(&prefs.ptt_key), Ordering::Relaxed);
    state.tray_minimize.store(prefs.tray_minimize, Ordering::Relaxed);
    // 최소화하면 알림 영역으로 숨기는 설정을 켰으면, 꺼낼 길이 있어야 하므로 아이콘을 늘 보인다.
    let visible = prefs.tray_icon || prefs.tray_minimize;
    studio_engine::frontend::tray_show(visible);
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_visible(visible);
    }
}

#[tauri::command]
fn prefs_save(app: AppHandle, state: State<AppState>, prefs: Prefs) -> Reply<PrefsSaved> {
    let mut prefs = prefs.cleaned().map_err(text)?;
    // 따로 저장하는 값(전환, 워터마크, 배경음악)과 가려서 보낸 키는 넣어 둔 것을 그대로 쓴다.
    let old = prefs_of(&state)?;
    prefs.transition_kind = old.transition_kind;
    prefs.transition_ms = old.transition_ms;
    prefs.transition_settings = old.transition_settings;
    prefs.watermark = old.watermark;
    prefs.bgm_files = old.bgm_files;
    prefs.bgm_volume = old.bgm_volume;
    prefs.bgm_shuffle = old.bgm_shuffle;
    prefs.studio = old.studio;
    prefs.giphy_key = match prefs.giphy_key.trim() {
        "" => String::new(),
        KEY_MASK => old.giphy_key,
        key => win::protect(key).ok_or("GIPHY 키를 안전하게 저장하지 못했습니다.")?,
    };
    install_prefs(&app, prefs, |_| {}, |s, prefs| s.prefs = prefs.clone())
}

pub(crate) fn bind_hotkeys(state: &AppState, prefs: &Prefs) -> Vec<String> {
    let binds = hotkeys::binds_of(&prefs.hotkeys);
    match state.hotkeys.lock() {
        Ok(guard) => guard.as_ref().map(|h| h.bind(binds)).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

// ── 파일 창, 장면 묶음, 그 밖 ─────────────────────────────────────────

/// 파일 고르는 창. `filter` 는 OBS 가 쓰는 모양("그림 (*.png *.jpg);;모든 파일 (*.*)")이다.
#[tauri::command]
fn pick_file(
    window: WebviewWindow,
    filter: String,
    save: bool,
    name: String,
    dir: Option<String>,
) -> Option<String> {
    win::pick_file(owner(&window), &filter, save, &name, dir.as_deref())
}

/// OBS 가 장면 모음을 두는 폴더. OBS 를 쓴 적이 없으면 `None`.
#[tauri::command]
fn obs_scenes_dir() -> Option<String> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("obs-studio").join("basic").join("scenes");
    dir.is_dir().then(|| dir.display().to_string())
}

#[tauri::command]
fn pick_folder(window: WebviewWindow, title: String) -> Option<String> {
    win::pick_folder(owner(&window), &title)
}

#[tauri::command]
fn collection_export(state: State<AppState>, path: String) -> Reply<()> {
    with_engine(&state, |e| e.save_collection(Path::new(&path)))
}

/// 파일의 장면 묶음을 지금 묶음 자리에 불러온다. 되돌릴 지점은 모두 버린다.
#[tauri::command]
fn collection_import(state: State<AppState>, path: String) -> Reply<Snapshot> {
    edit(&state, |e| {
        e.load_collection(Path::new(&path))?;
        e.clear_history();
        Ok(())
    })
}

/// 탐색기에서 폴더를 연다. 있는 폴더만 연다.
#[tauri::command]
fn open_folder(path: String) -> Reply<()> {
    let path = PathBuf::from(path);
    if !path.is_dir() {
        return Err("폴더가 없습니다.".into());
    }
    win::open(&path);
    Ok(())
}

#[tauri::command]
fn record_dir(state: State<AppState>) -> Reply<String> {
    Ok(prefs_of(&state)?.record_dir)
}

/// 유케가 켜져 있는지. 유케는 오버레이를 이 포트에서 내준다.
#[tauri::command]
fn yukke_running() -> bool {
    let addr = ([127, 0, 0, 1], 18191).into();
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

// ── 시작과 끝 ─────────────────────────────────────────────────────────

/// 영상 크기 말고 설정에서 엔진으로 넘어가는 것들: 전환, 워터마크, 배경음악.
pub(crate) fn apply_extras(engine: &mut Engine, prefs: &Prefs) {
    // 전환 목록은 이제 장면 묶음 파일에 있다. 설정 파일의 값은 전환 목록이 아직 없는 묶음
    // (예전 판이 저장한 파일)에만 쓴다.
    engine.adopt_legacy_transition(&prefs.transition_kind, prefs.transition_ms, &prefs.transition_settings);
    mixer_more::apply(engine, &prefs.studio);
    engine.set_stats_dir(Path::new(&prefs.record_dir));
    let mark = prefs.watermark.clone().filter(|w| !w.path.is_empty());
    if let Err(e) = engine.set_watermark(mark) {
        log::warn!("워터마크를 되살리지 못했다: {e:#}");
    }
    engine.set_bgm(prefs.bgm_files.clone(), prefs.bgm_shuffle);
    engine.set_bgm_volume(prefs.bgm_volume);
}

fn start_engine(settings: &Settings, dirs: &Dirs, scenes: &Path) -> anyhow::Result<Engine> {
    let prefs = &settings.prefs;
    // "다 불러왔다"는 알림은 스크립트까지 되살린 뒤에 나가게 한다(OBS 와 같은 차례).
    studio_engine::frontend::hold_loading();
    // 렌더러, 샘플레이트, 채널, 색 형식처럼 켤 때만 정할 수 있는 것은 `output_more` 가 설정에서 읽어 넘긴다.
    let mut engine = output_more::start_engine(prefs, dirs)?;
    // 플러그인이 더하는 소스 종류가 있어야 장면 묶음의 그 소스가 살아난다. 그래서 먼저 불러온다.
    compat::load_plugins(&mut engine, settings, &dirs.home);
    if prefs.vertical {
        if let Err(e) = engine.set_vertical(true) {
            log::warn!("세로 화면을 켜지 못했다: {e:#}");
        }
    }
    let loaded = scenes.exists()
        && match engine.load_collection(scenes) {
            Ok(()) => true,
            Err(e) => {
                // 읽지 못한 파일은 지우지 않고 옆에 남겨 둔다.
                log::warn!("장면 묶음을 읽지 못했다: {e:#}");
                let _ = std::fs::copy(scenes, scenes.with_extension("broken.json"));
                false
            }
        };
    if !loaded {
        engine.default_collection()?;
        if let Err(e) = engine.save_collection(scenes) {
            log::warn!("장면 묶음을 저장하지 못했다: {e:#}");
        }
    }
    apply_extras(&mut engine, prefs);
    compat::restore_scripts(&mut engine, settings);
    studio_engine::frontend::finish_loading();
    engine.clear_history();
    Ok(engine)
}

/// 프로그램 자체의 기록을 켠다. 설치해서 쓰는 빌드는 콘솔이 없으므로 파일에 적는다.
/// (OBS 엔진의 기록은 엔진이 같은 폴더에 따로 적는다.)
fn init_log(home: &Path) {
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    if !cfg!(debug_assertions) {
        let logs = home.join("logs");
        let file = std::fs::create_dir_all(&logs).and_then(|()| std::fs::File::create(logs.join("app.log")));
        if let Ok(file) = file {
            builder.target(env_logger::Target::Pipe(Box::new(file)));
        }
    }
    builder.init();
}

/// 알림 영역에서 창을 다시 꺼낸다.
pub(crate) fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// 알림 영역 아이콘을 만든다. OBS 처럼 Qt 의 아이콘을 쓴다(플러그인이 그 아이콘으로 알림을 띄운다).
/// Qt 가 없을 때만 이 프로그램이 직접 만든 아이콘을 쓴다. 둘을 함께 띄우지는 않는다.
fn install_tray(app: &AppHandle, visible: bool) {
    let by_qt = app
        .default_window_icon()
        .is_some_and(|icon| studio_engine::frontend::install_tray(icon.rgba(), icon.width(), icon.height()));
    if by_qt {
        studio_engine::frontend::tray_show(visible);
    } else if let Err(e) = build_tray(app, visible) {
        log::warn!("알림 영역 아이콘을 만들지 못했다: {e}");
    }
}

/// 알림 영역 아이콘. 설정에서 켰을 때만 보인다.
fn build_tray(app: &AppHandle, visible: bool) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "HooK Live 열기", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "끝내기", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("HooK Live")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_main(app),
            "quit" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.close();
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?.set_visible(visible)
}

fn main() {
    let dirs = match Dirs::new() {
        Ok(dirs) => dirs,
        Err(e) => {
            win::alert(&format!("설정 폴더를 만들지 못했습니다.\n{e:#}"));
            return;
        }
    };
    compat::prepare_streamlabs(&dirs.home);
    init_log(&dirs.home);
    let mut settings = Settings::load(&dirs.settings);
    if library::valid_name(&settings.collection).is_err() {
        settings.collection = DEFAULT_NAME.into();
    }
    if library::valid_name(&settings.profile).is_err() {
        settings.profile = DEFAULT_NAME.into();
    }
    // 실행 인자, 안전 모드, 지난번 비정상 종료 확인. 엔진을 켜기 전에 끝나야 한다.
    cli::set(cli::parse(std::env::args().skip(1)));
    general_more::prepare(&dirs, &mut settings, cli::get());
    let scenes = dirs.collection(&settings.collection);

    let result = tauri::Builder::default()
        .manage(AppState {
            engine: Mutex::new(None),
            levels: OnceLock::new(),
            ptt_key: AtomicU32::new(watch::pack(&settings.prefs.ptt_key)),
            tray_minimize: AtomicBool::new(settings.prefs.tray_minimize),
            settings: Mutex::new(settings),
            hotkeys: Mutex::new(None),
            closing: AtomicBool::new(false),
            dirs,
            scenes: Mutex::new(scenes),
            foreground: AtomicBool::new(false),
        })
        .setup(|app| {
            floating::create_main(app)?;
            app.on_menu_event(context_menu::on_event);
            let state: State<AppState> = app.state();
            if let Some(main) = app.get_webview_window("main") {
                streamlabs_panel::install(owner(&main), &state.dirs.home);
            }
            let engine = {
                let settings = state.settings.lock().expect("설정 잠금");
                let scenes = state.scenes.lock().expect("장면 묶음 잠금").clone();
                start_engine(&settings, &state.dirs, &scenes)
            };
            let mut engine = match engine {
                Ok(engine) => engine,
                Err(e) => {
                    win::alert(&format!(
                        "방송 엔진을 시작하지 못했습니다.\n프로그램 폴더의 OBS 파일이 빠졌는지 확인해 주세요.\n\n{e:#}"
                    ));
                    general_more::startup_failed();
                    return Err(e.into());
                }
            };
            // 엔진이 스스로 바뀌었을 때(멀티뷰에서 장면을 눌렀을 때) 화면이 다시 읽게 한다.
            let handle = app.handle().clone();
            engine.set_notify(Arc::new(move || {
                let _ = handle.emit("engine-changed", ());
            }));
            let _ = state.levels.set(engine.levels());
            *state.engine.lock().expect("엔진 잠금") = Some(engine);
            // 지난번에 떠 있던 프로젝터를 되살린다(설정에서 켰을 때만).
            mixer_more::restore_projectors(&state);

            let hotkeys = Hotkeys::spawn(app.handle().clone());
            *state.hotkeys.lock().expect("단축키 잠금") = Some(hotkeys);
            let prefs = state.settings.lock().expect("설정 잠금").prefs.clone();
            bind_hotkeys(&state, &prefs);
            if let Some(window) = app.get_webview_window("main") {
                studio_engine::frontend::set_window(owner(&window));
            }
            install_tray(app.handle(), prefs.tray_icon || prefs.tray_minimize);
            compat::init_docks(app.handle(), &state);
            // 적어 둔 브라우저 독을 띄운다. 브라우저가 켜질 때까지 기다리므로 다른 스레드에서 한다.
            let handle = app.handle().clone();
            std::thread::spawn(move || compat::restore_browser_docks(&handle.state::<AppState>()));
            watch::spawn(app.handle().clone());
            compat::spawn(app.handle().clone());
            update::tidy(&state.dirs.home);
            general_more::after_start(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            // 채팅 창 같은 딸린 창은 그냥 닫힌다.
            if window.label() != "main" {
                floating::on_event(window, event);
                return;
            }
            let state: State<AppState> = window.state();
            match event {
                WindowEvent::Resized(_) => {
                    // 최소화하면 작업 표시줄에서 빼고 알림 영역 아이콘만 남긴다.
                    if state.tray_minimize.load(Ordering::Relaxed) && window.is_minimized().unwrap_or(false) {
                        let _ = window.hide();
                        studio_engine::frontend::tray_refresh();
                    }
                }
                // 닫기를 누르면 창은 바로 감추고, 엔진은 다른 스레드에서 내린 뒤에 프로그램을 끝낸다.
                // 엔진을 내리는 동안에도 창 스레드는 메시지를 계속 돌려야 한다. 미리보기 자식 창을
                // 없애거나 브라우저 소스(CEF)를 닫는 일이 이 스레드의 응답을 기다리기 때문이다.
                WindowEvent::CloseRequested { api, .. } => {
                    if state.closing.swap(true, Ordering::SeqCst) {
                        api.prevent_close();
                        return;
                    }
                    let active = general_more::warn_on_exit(&state)
                        && with_engine(&state, |e| Ok(e.any_output())).unwrap_or(false);
                    if active && !win::confirm_exit(window.hwnd().map_or(std::ptr::null_mut(), |h| h.0 as *mut c_void)) {
                        api.prevent_close();
                        state.closing.store(false, Ordering::SeqCst);
                        return;
                    }
                    floating::shutdown(window.app_handle());
                    streamlabs_panel::shutdown();
                    // 플러그인 독의 배치를 적어 둔다. 다음에 켤 때 그대로 되살린다.
                    compat::keep_docks(&state);
                    // 떠 있는 프로젝터도 적어 둔다.
                    mixer_more::keep_projectors(&state);
                    // 저장을 미뤄 둔 값(배경음악 음량)을 적는다.
                    if let Ok(guard) = state.settings.lock() {
                        if let Err(e) = guard.save(&state.dirs.settings) {
                            log::warn!("설정을 저장하지 못했다: {e:#}");
                        }
                    }
                    // 잠금을 기다리는 동안에도 다른 스레드가 이 창에 보낸 메시지를 받아 준다(`lock_engine`).
                    // 그냥 잠그면 화면 스레드가 이 창의 응답을 기다릴 때 서로 물린다.
                    let engine = lock_engine(&state).ok().and_then(|mut g| g.take());
                    if let Some(engine) = engine {
                        api.prevent_close();
                        autosave(&engine, &state);
                        let _ = window.hide();
                        let app = window.app_handle().clone();
                        std::thread::spawn(move || {
                            drop(engine);
                            // 받아 둔 새 판이 있으면 엔진이 다 내려간 지금 설치 파일을 돌린다.
                            update::on_exit();
                            // 제대로 끝났다고 적고, "다시 시작"을 눌렀으면 새로 켠다.
                            general_more::on_exit();
                            app.exit(0);
                        });
                    } else {
                        general_more::on_exit();
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            floating::dock_window,
            floating::dock_cursor,
            floating::dock_positions,
            snapshot,
            levels,
            commit,
            set_preview_rect,
            show_preview,
            layout_set,
            broadcast_layout,
            scene_add,
            scene_rename,
            scene_remove,
            scene_select,
            studio_mode,
            take_scene,
            transition_kinds,
            transition_set,
            source_kinds,
            source_add,
            source_rename,
            item_remove,
            item_order,
            item_visible,
            item_locked,
            item_select,
            preview_pick,
            item_box,
            item_move,
            item_resize,
            item_crop,
            item_arrange,
            source_props,
            source_update,
            source_button,
            filters,
            filter_kinds,
            filter_add,
            filter_remove,
            filter_move,
            filter_enable,
            filter_props,
            filter_update,
            audio_volume,
            audio_mute,
            audio_monitor,
            audio_sync,
            audio_add,
            audio_remove,
            targets_get,
            target_save,
            target_enable,
            target_remove,
            stream_start,
            stream_stop,
            record_start,
            record_stop,
            replay_toggle,
            replay_save,
            camera_toggle,
            tiktok_center,
            compat::streamlabs_available,
            compat::streamlabs_install,
            compat::streamlabs_open,
            fixed::source_route,
            fixed::fixed_preview,
            fixed::fixed_set,
            streamlabs_panel::streamlabs_panel,
            tiktok::tiktok_login,
            tiktok::tiktok_session,
            tiktok::tiktok_login_available,
            prefs_get,
            prefs_save,
            pick_file,
            obs_scenes_dir,
            pick_folder,
            collection_export,
            collection_import,
            open_folder,
            record_dir,
            yukke_running,
            extra::undo,
            extra::redo,
            extra::item_copy,
            extra::item_paste,
            extra::item_duplicate,
            extra::scene_duplicate,
            extra::scene_multiview,
            extra::scene_multiview_set,
            extra::scene_move,
            extra::scene_source_add,
            extra::item_group,
            extra::item_ungroup,
            extra::child_visible,
            extra::item_transform,
            extra::item_transform_set,
            extra::item_align,
            extra::items_distribute,
            extra::item_move_to,
            extra::safe_area,
            extra::media_state,
            extra::media_action,
            extra::screenshot,
            extra::monitors,
            extra::projector_open,
            extra::source_view,
            extra::source_caps,
            extra::resize_to_source,
            extra::projector_close,
            extra::encoders,
            extra::remux,
            output_more::output_options,
            output_more::ffmpeg_formats,
            output_more::ffmpeg_encoders,
            output_more::encoder_form,
            output_more::file_name_preview,
            output_more::record_state,
            output_more::record_pause,
            output_more::record_split,
            output_more::record_chapter,
            output_more::target_more_get,
            output_more::target_more_save,
            output_more::autoconfig_run,
            output_more::autoconfig_apply,
            extra::audio_balance,
            extra::audio_mono,
            extra::audio_tracks,
            extra::audio_ptt,
            extra::transition_props,
            extra::transition_update,
            mixer_more::levels_detail,
            mixer_more::mixer_hide,
            mixer_more::mixer_show_all,
            mixer_more::mixer_pin,
            mixer_more::volume_lock,
            mixer_more::audio_hold,
            mixer_more::monitoring_devices,
            mixer_more::studio_prefs_get,
            mixer_more::studio_prefs_set,
            mixer_more::transitions_add,
            mixer_more::transitions_rename,
            mixer_more::transitions_remove,
            mixer_more::transitions_select,
            mixer_more::transitions_duration,
            mixer_more::transition_named_props,
            mixer_more::transition_named_update,
            mixer_more::transition_named_click,
            mixer_more::tbar_set,
            mixer_more::tbar_release,
            mixer_more::quick_transition_add,
            mixer_more::quick_transition_remove,
            mixer_more::quick_transition_duration,
            mixer_more::quick_transition_run,
            mixer_more::stats_detail,
            mixer_more::stats_reset,
            extra::scene_transition_get,
            extra::scene_transition_set,
            extra::foreground_watch,
            update::update_state,
            update::update_check,
            update::update_download,
            update::update_install,
            extra::open_url,
            extra::templates,
            extra::template_apply,
            extra::text_styles,
            extra::text_style_add,
            extra::giphy_search,
            extra::sticker_add,
            extra::bgm_state,
            extra::bgm_set,
            extra::bgm_play,
            extra::bgm_stop,
            extra::bgm_next,
            extra::bgm_volume,
            extra::watermark_set,
            extra::nvidia_filters,
            library::collections,
            library::collection_switch,
            library::collection_new,
            library::collection_copy,
            library::collection_rename,
            library::collection_remove,
            library::profiles,
            library::profile_switch,
            library::profile_new,
            library::profile_remove,
            library::profile_create,
            library::profile_duplicate,
            library::profile_rename,
            library::profile_delete,
            library::profile_export,
            library::profile_import,
            hotkeys::hotkeys_pause,
            actions::hotkey_catalog,
            actions::record_mode_set,
            actions::preview_enabled,
            actions::preview_set,
            general_more::general_get,
            general_more::general_save,
            general_more::launch_state,
            general_more::restart_app,
            general_more::logs_list,
            general_more::log_read,
            general_more::folder_open,
            platforms::youtube_broadcasts,
            platforms::platforms,
            platforms::platform_config,
            platforms::platform_login,
            platforms::platform_logout,
            platforms::platform_info,
            platforms::platform_categories,
            platforms::platform_apply,
            platforms::platform_chat,
            platforms::platform_viewers,
            editing_more::items_select,
            editing_more::preview_pick_multi,
            editing_more::preview_band,
            editing_more::preview_band_end,
            editing_more::selection_boxes,
            editing_more::drag_begin,
            editing_more::drag_move,
            editing_more::drag_end,
            editing_more::items_nudge,
            editing_more::item_resize_snap,
            editing_more::rotate_begin,
            editing_more::rotate_to,
            editing_more::items_remove,
            editing_more::items_order,
            editing_more::items_visible,
            editing_more::items_locked,
            editing_more::items_arrange,
            editing_more::items_align,
            editing_more::items_distribute_some,
            editing_more::items_copy,
            editing_more::items_duplicate,
            editing_more::item_index,
            editing_more::scene_move_to,
            editing_more::transform_copy,
            editing_more::transform_paste,
            editing_more::group_add,
            editing_more::group_remove,
            editing_more::group_collapsed,
            editing_more::items_color,
            editing_more::existing_sources,
            editing_more::existing_add,
            editing_more::source_deinterlace,
            editing_more::source_deinterlace_set,
            editing_more::item_transition_props,
            editing_more::item_transition_update,
            editing_more::filter_rename,
            editing_more::filter_button,
            editing_more::source_defaults,
            editing_more::filter_defaults,
            editing_more::filters_copy,
            editing_more::filters_paste,
            editing_more::filter_index,
            editing_more::scene_uuid,
            editing_more::missing_files,
            editing_more::missing_replace,
            editing_more::missing_search,
            editing_more::font_list,
            editing_more::view_set,
            editing_more::view_info,
            editing_more::preview_colors,
            editing_more::preview_hover,
            editing_more::preview_hover_item,
            editing_more::edit_prefs_get,
            editing_more::edit_prefs_set,
            editing_more::source_screenshot,
            compat::compat_state,
            compat::plugins_open,
            compat::plugin_unblock,
            compat::plugins_obs,
            compat::tool_run,
            compat::dock_set,
            compat::dock_area,
            compat::docks_lock,
            compat::docks_side,
            compat::docks_reset,
            compat::theme_set,
            context_menu::context_menu,
            compat::browser_docks,
            compat::browser_dock_add,
            compat::browser_dock_remove,
            compat::python_set,
            compat::script_add,
            compat::script_remove,
            compat::script_reload,
            compat::script_props,
            compat::script_update,
            compat::script_button,
            compat::script_log
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        log::error!("프로그램이 멈췄다: {e}");
        general_more::startup_failed();
    }
}
