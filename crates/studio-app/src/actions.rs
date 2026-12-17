//! 단축키로 부르는 동작의 표.
//!
//! 단축키가 할 수 있는 일은 모두 [`DEFS`] 한 곳에 있다. 한 줄이 동작 하나다:
//! 이름(`id`), 화면에 보일 글자(`label`), 묶음(`group`), 대상의 종류(`target`),
//! 지금 해당되는지(`ready`), 할 일(`run`).
//!
//! **동작을 더하려면** [`DEFS`] 에 한 줄을 더하고 `run` 에 넣을 함수를 이 파일에 쓰면 된다.
//! 설정 화면의 단축키 목록, 저장, 키 걸기, 겹침 표시는 표를 보고 저절로 따라온다.
//! 대상마다 하나씩 생기는 동작(장면마다, 소리 소스마다)은 `target` 을 그 종류로 적는다. 그러면
//! 저장되는 이름이 `<id>:<대상의 고유값>` 이 되고, `run` 은 `:` 뒤의 값을 `args` 로 받는다.
//!
//! OBS 처럼 한 키에 걸린 동작들 가운데 **지금 해당되는 것만** 실행한다. 그래서 "녹화 시작"과
//! "녹화 중지"에 같은 키를 주면 그 키가 토글이 된다. 해당 여부는 한 키에 걸린 동작을 실행하기 전에
//! 한꺼번에 가린다(시작을 실행한 뒤에 중지가 "이제 해당된다"며 따라 실행되면 안 된다).
//! 화면 단추와 달리 단축키는 묻지 않고 바로 한다(OBS 와 같다).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use serde::Serialize;
use serde_json::json;
use studio_engine::{Engine, HotkeyStatus, HotkeyTargets, Layout};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::settings::Combos;
use crate::{autosave, change, edit, prefs_of, with_engine, AppState, Reply};

/// 동작이 무엇에 걸리는지. `None` 이 아니면 대상마다 동작이 하나씩 생긴다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    None,
    /// 장면. `args` = [장면 uuid]
    Scene,
    /// 장면에 놓인 항목. `args` = [장면 uuid, 항목 번호]
    Item,
    /// 소리가 나는 소스. `args` = [소스 uuid]
    Audio,
    /// 필터. `args` = [소스 uuid, 필터 uuid]
    Filter,
    /// 재생을 조작할 수 있는 소스. `args` = [소스 uuid]
    Media,
    /// 빠른 전환 단추. `args` = [빠른 전환 번호]
    Quick,
}

/// `ready` 가 보는 것. 엔진을 한 번 잠근 채로 한 키에 걸린 동작을 모두 가린다.
pub struct Probe<'a> {
    pub engine: &'a Engine,
    pub status: HotkeyStatus,
    /// 미리보기가 켜져 있는지.
    pub preview: bool,
    pub args: &'a [&'a str],
}

/// `run` 이 받는 것.
pub struct Call<'a> {
    pub app: &'a AppHandle,
    pub state: &'a AppState,
    pub args: &'a [&'a str],
}

/// 동작이 끝난 뒤 화면 알림 줄에 보일 것.
#[derive(Default)]
pub struct Done {
    pub message: String,
    /// "폴더 열기" 단추로 열 폴더.
    pub folder: Option<String>,
}

fn say(message: impl Into<String>) -> Reply<Done> {
    Ok(Done { message: message.into(), folder: None })
}

pub struct Def {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub target: Target,
    /// 지금 해당되는 동작인지. 아니면 키를 눌러도 아무 일도 하지 않는다.
    pub ready: fn(&Probe) -> bool,
    pub run: fn(&Call) -> Reply<Done>,
}

const OUTPUT: &str = "방송·녹화";
const SCREEN: &str = "화면";
const SCENES: &str = "장면 바로 가기";
const AUDIO: &str = "소리";
const ITEMS: &str = "소스 보이기 / 숨기기";
const FILTERS: &str = "필터";
const MEDIA: &str = "영상·음악 재생";

fn always(_: &Probe) -> bool {
    true
}

/// 단축키로 할 수 있는 일 전부. 순서가 설정 화면에 보이는 순서다.
pub const DEFS: &[Def] = &[
    // ── OBS 의 프런트엔드 단축키 ──
    Def { id: "stream_start", label: "송출 시작", group: OUTPUT, target: Target::None, ready: |p| !p.status.streaming, run: stream_start },
    Def { id: "stream_stop", label: "송출 중지", group: OUTPUT, target: Target::None, ready: |p| p.status.streaming, run: stream_stop },
    Def { id: "stream_force_stop", label: "송출 강제 중지 (송출 지연에 쌓인 화면 버리기)", group: OUTPUT, target: Target::None, ready: |p| p.status.streaming, run: stream_force_stop },
    Def { id: "record_start", label: "녹화 시작", group: OUTPUT, target: Target::None, ready: |p| !p.status.recording, run: record_start },
    Def { id: "record_stop", label: "녹화 중지", group: OUTPUT, target: Target::None, ready: |p| p.status.recording, run: record_stop },
    Def { id: "record_pause", label: "녹화 일시 정지", group: OUTPUT, target: Target::None, ready: |p| p.status.recording && !p.status.paused, run: |c| record_pause(c, true) },
    Def { id: "record_resume", label: "녹화 다시 시작", group: OUTPUT, target: Target::None, ready: |p| p.status.recording && p.status.paused, run: |c| record_pause(c, false) },
    Def { id: "record_split", label: "녹화 파일 나누기", group: OUTPUT, target: Target::None, ready: |p| p.status.recording, run: record_split },
    Def { id: "record_chapter", label: "녹화에 챕터 추가", group: OUTPUT, target: Target::None, ready: |p| p.status.recording, run: record_chapter },
    Def { id: "replay_start", label: "다시보기 버퍼 시작", group: OUTPUT, target: Target::None, ready: |p| !p.status.replay, run: |c| replay(c, true) },
    Def { id: "replay_stop", label: "다시보기 버퍼 중지", group: OUTPUT, target: Target::None, ready: |p| p.status.replay, run: |c| replay(c, false) },
    Def { id: "replay_save", label: "다시보기 클립 저장", group: OUTPUT, target: Target::None, ready: |p| p.status.replay, run: replay_save },
    Def { id: "camera_start", label: "가상 카메라 시작", group: OUTPUT, target: Target::None, ready: |p| !p.status.camera, run: |c| camera(c, true) },
    Def { id: "camera_stop", label: "가상 카메라 중지", group: OUTPUT, target: Target::None, ready: |p| p.status.camera, run: |c| camera(c, false) },
    Def { id: "studio_on", label: "스튜디오 모드 켜기", group: SCREEN, target: Target::None, ready: |p| !p.status.studio, run: |c| studio(c, true) },
    Def { id: "studio_off", label: "스튜디오 모드 끄기", group: SCREEN, target: Target::None, ready: |p| p.status.studio, run: |c| studio(c, false) },
    Def { id: "transition", label: "전환 (대기 장면을 출력으로, 스튜디오 모드)", group: SCREEN, target: Target::None, ready: |p| p.status.studio, run: transition },
    Def { id: "preview_on", label: "미리보기 켜기", group: SCREEN, target: Target::None, ready: |p| !p.preview, run: |c| preview(c, true) },
    Def { id: "preview_off", label: "미리보기 끄기", group: SCREEN, target: Target::None, ready: |p| p.preview, run: |c| preview(c, false) },
    Def { id: "screenshot", label: "스크린샷 찍기 (출력 화면)", group: SCREEN, target: Target::None, ready: always, run: screenshot },
    Def { id: "screenshot_source", label: "고른 소스 스크린샷 찍기", group: SCREEN, target: Target::None, ready: always, run: screenshot_source },
    Def { id: "stats_reset", label: "통계 초기화", group: SCREEN, target: Target::None, ready: always, run: stats_reset },
    // ── 대상마다 하나씩 ──
    Def { id: "scene", label: "장면으로 전환", group: SCENES, target: Target::Scene, ready: always, run: scene },
    Def { id: "audio_mute", label: "음소거", group: AUDIO, target: Target::Audio, ready: |p| p.engine.source_muted(arg(p.args, 0)) == Some(false), run: |c| mute(c, true) },
    Def { id: "audio_unmute", label: "음소거 해제", group: AUDIO, target: Target::Audio, ready: |p| p.engine.source_muted(arg(p.args, 0)) == Some(true), run: |c| mute(c, false) },
    Def { id: "item_show", label: "보이기", group: ITEMS, target: Target::Item, ready: |p| item_visible(p) == Some(false), run: |c| item(c, true) },
    Def { id: "item_hide", label: "숨기기", group: ITEMS, target: Target::Item, ready: |p| item_visible(p) == Some(true), run: |c| item(c, false) },
    Def { id: "filter_on", label: "켜기", group: FILTERS, target: Target::Filter, ready: |p| p.engine.filter_enabled(arg(p.args, 0), arg(p.args, 1)) == Some(false), run: |c| filter(c, true) },
    Def { id: "filter_off", label: "끄기", group: FILTERS, target: Target::Filter, ready: |p| p.engine.filter_enabled(arg(p.args, 0), arg(p.args, 1)) == Some(true), run: |c| filter(c, false) },
    Def { id: "media_play", label: "재생", group: MEDIA, target: Target::Media, ready: |p| !media_playing(p), run: |c| media(c, "play") },
    Def { id: "media_pause", label: "일시 정지", group: MEDIA, target: Target::Media, ready: media_playing, run: |c| media(c, "pause") },
    Def { id: "media_restart", label: "처음부터 다시", group: MEDIA, target: Target::Media, ready: always, run: |c| media(c, "restart") },
    Def { id: "media_stop", label: "정지", group: MEDIA, target: Target::Media, ready: always, run: |c| media(c, "stop") },
    Def { id: "media_next", label: "다음", group: MEDIA, target: Target::Media, ready: always, run: |c| media_skip(c, true) },
    Def { id: "media_previous", label: "이전", group: MEDIA, target: Target::Media, ready: always, run: |c| media_skip(c, false) },
    Def { id: "quick", label: "빠른 전환", group: SCREEN, target: Target::Quick, ready: |p| p.status.studio, run: quick },
    // ── 예전 판에서 저장한 단축키. 설정 화면이 새 이름으로 옮겨 주기 전까지 그대로 돌게 둔다. ──
    // (목록에는 나오지 않는다. `scene:<순번>`, `mute:<uuid>`(토글), `vis:<이름>`(지금 장면에서 토글))
    Def { id: "mute", label: "", group: "", target: Target::Audio, ready: always, run: legacy_mute },
    Def { id: "vis", label: "", group: "", target: Target::None, ready: always, run: legacy_vis },
];

fn arg<'a>(args: &'a [&'a str], idx: usize) -> &'a str {
    args.get(idx).copied().unwrap_or_default()
}

/// 저장된 이름에서 표의 줄과 `:` 뒤의 값을 찾는다.
pub fn find(action: &str) -> Option<(&'static Def, Vec<&str>)> {
    let (head, rest) = match action.split_once(':') {
        Some((head, rest)) => (head, Some(rest)),
        None => (action, None),
    };
    let def = DEFS.iter().find(|d| d.id == head)?;
    // `vis:<이름>` 은 대상 목록에 없는 "이름"을 받는 예전 동작이다. 이름에 `:` 가 들어 있을 수 있어 나누지 않는다.
    let by_name = def.id == "vis";
    let args: Vec<&str> = match (def.target, rest) {
        (Target::None, Some(rest)) if by_name => vec![rest],
        (Target::None, None) if !by_name => Vec::new(),
        (Target::None, _) | (_, None) => return None,
        (Target::Item | Target::Filter, Some(rest)) => rest.splitn(2, ':').collect(),
        (_, Some(rest)) => vec![rest],
    };
    let needed = match def.target {
        Target::Item | Target::Filter => 2,
        Target::None => usize::from(by_name),
        _ => 1,
    };
    (args.len() >= needed && args.iter().all(|a| !a.is_empty())).then_some((def, args))
}

// ── 예전 이름 옮기기 ──────────────────────────────────────────────────

/// 예전 판의 토글 동작이 지금은 어느 쌍인지. 같은 키를 쌍의 양쪽에 걸면 토글과 똑같이 움직인다.
const RENAMED: &[(&str, &[&str])] = &[
    ("toggle_stream", &["stream_start", "stream_stop"]),
    ("toggle_record", &["record_start", "record_stop"]),
    ("replay_toggle", &["replay_start", "replay_stop"]),
    ("camera_toggle", &["camera_start", "camera_stop"]),
    ("take_scene", &["transition"]),
];

/// 저장된 단축키를 지금 이름으로 옮기고 다듬는다. 예전 토글 동작은 시작·중지 쌍으로 나누고,
/// `scene_3` 은 `scene:3` 으로 고친다. 빈 조합과 조합이 없는 동작은 지운다.
/// 대상이 있어야 옮길 수 있는 것(`scene:<순번>`, `mute:<uuid>`)은 설정 화면이 목록을 받은 뒤에 옮긴다.
pub fn migrated(saved: BTreeMap<String, Combos>) -> BTreeMap<String, Combos> {
    let mut out: BTreeMap<String, Combos> = BTreeMap::new();
    let put = |out: &mut BTreeMap<String, Combos>, action: String, combos: &Combos| {
        let slot = out.entry(action).or_default();
        slot.0.extend(combos.0.iter().cloned());
    };
    for (action, combos) in saved {
        if let Some((_, now)) = RENAMED.iter().find(|(old, _)| *old == action) {
            for name in *now {
                put(&mut out, (*name).to_string(), &combos);
            }
        } else if let Some(n) = action.strip_prefix("scene_").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            put(&mut out, format!("scene:{n}"), &combos);
        } else {
            put(&mut out, action, &combos);
        }
    }
    out.into_iter()
        .map(|(action, combos)| (action, combos.tidy()))
        .filter(|(_, combos)| !combos.0.is_empty())
        .collect()
}

// ── 설정 화면에 보일 목록 ─────────────────────────────────────────────

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Row {
    /// 저장되는 이름.
    pub id: String,
    pub label: String,
    pub group: String,
}

/// 표와 지금 있는 대상으로 단축키 목록을 만든다. 장면은 전부 나온다.
pub fn catalog(targets: &HotkeyTargets) -> Vec<Row> {
    let mut rows = Vec::new();
    let row = |id: String, label: String, group: &str| Row { id, label, group: group.to_string() };
    for def in DEFS.iter().filter(|d| !d.label.is_empty() && d.target == Target::None) {
        rows.push(row(def.id.to_string(), def.label.to_string(), def.group));
    }
    let of = |target: Target| DEFS.iter().filter(move |d| !d.label.is_empty() && d.target == target);
    for (idx, scene) in targets.scenes.iter().enumerate() {
        for def in of(Target::Scene) {
            rows.push(row(format!("{}:{}", def.id, scene.uuid), format!("장면 {} · {}", idx + 1, scene.name), def.group));
        }
    }
    for source in &targets.audio {
        for def in of(Target::Audio) {
            rows.push(row(format!("{}:{}", def.id, source.uuid), format!("{} · {}", source.name, def.label), def.group));
        }
    }
    for scene in &targets.scenes {
        let group = format!("{ITEMS} · 장면 '{}'", scene.name);
        for item in &scene.items {
            for def in of(Target::Item) {
                rows.push(row(format!("{}:{}:{}", def.id, scene.uuid, item.id), format!("{} · {}", item.name, def.label), &group));
            }
        }
    }
    for f in &targets.filters {
        for def in of(Target::Filter) {
            rows.push(row(
                format!("{}:{}:{}", def.id, f.source, f.uuid),
                format!("{} › {} · {}", f.source_name, f.name, def.label),
                def.group,
            ));
        }
    }
    for source in &targets.media {
        for def in of(Target::Media) {
            rows.push(row(format!("{}:{}", def.id, source.uuid), format!("{} · {}", source.name, def.label), def.group));
        }
    }
    rows
}

#[derive(Serialize)]
pub struct Catalog {
    rows: Vec<Row>,
    /// 예전 판의 `scene:<순번>` 을 새 이름으로 옮길 때 쓰는 장면 순서.
    scenes: Vec<String>,
}

#[tauri::command]
pub fn hotkey_catalog(state: State<AppState>) -> Reply<Catalog> {
    let (targets, quick) = with_engine(&state, |e| Ok((e.hotkey_targets(), e.quick_transitions())))?;
    let mut rows = catalog(&targets);
    // 빠른 전환 단추마다 하나씩(OBS 도 빠른 전환마다 단축키를 둔다).
    for def in DEFS.iter().filter(|d| d.target == Target::Quick) {
        for q in &quick {
            let what = if q.fade_to_black { "검은 화면으로".to_string() } else { q.name.clone() };
            rows.push(Row {
                id: format!("{}:{}", def.id, q.id),
                label: format!("{} · {} ({}ms)", def.label, what, q.ms),
                group: def.group.to_string(),
            });
        }
    }
    Ok(Catalog {
        rows,
        scenes: targets.scenes.iter().map(|s| s.uuid.clone()).collect(),
    })
}

/// 조합 글자를 견줄 수 있게 고른다: 조합 키를 Ctrl, Alt, Shift, Win 순서로 놓는다.
/// (같은 키가 여러 동작에 걸렸는지는 설정 화면이 찾아 표시한다: `ui/hotkey-logic.js` 의 `overlapsOf`.)
pub fn canonical(combo: &str) -> String {
    let mut mods = [false; 4];
    let mut key = "";
    for part in combo.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part {
            "Ctrl" => mods[0] = true,
            "Alt" => mods[1] = true,
            "Shift" => mods[2] = true,
            "Win" => mods[3] = true,
            other => key = other,
        }
    }
    if key.is_empty() {
        return String::new();
    }
    let mut out: Vec<&str> = ["Ctrl", "Alt", "Shift", "Win"].into_iter().zip(mods).filter(|(_, on)| *on).map(|(name, _)| name).collect();
    out.push(key);
    out.join("+")
}

// ── 실행 ──────────────────────────────────────────────────────────────

/// 미리보기가 켜져 있는지. 단축키로 끄면 팝업을 닫아도 다시 켜지지 않는다.
static PREVIEW: AtomicBool = AtomicBool::new(true);

/// 화면의 "녹화할 출력 화면" 고르기: 0 기본, 1 세로, 2 둘 다. 단축키로 녹화를 시작할 때도 이 값을 따른다.
static RECORD_MODE: AtomicU8 = AtomicU8::new(0);

/// 화면에서 녹화할 화면을 고르면 알려 준다(main, vertical, both).
#[tauri::command]
pub fn record_mode_set(mode: String) {
    let value = match mode.as_str() {
        "vertical" => 1,
        "both" => 2,
        _ => 0,
    };
    RECORD_MODE.store(value, Ordering::Relaxed);
}

/// 플러그인·원격 조종이 미리보기를 켜고 껐을 때 적어 둔다. 단축키의 켜기·끄기 판정이 이 값을 본다.
pub fn note_preview(on: bool) {
    PREVIEW.store(on, Ordering::Relaxed);
}

/// 화면이 켜질 때 미리보기가 꺼져 있는지 묻는다.
#[tauri::command]
pub fn preview_enabled() -> bool {
    PREVIEW.load(Ordering::Relaxed)
}

/// 미리보기를 켜고 끈다. 오른쪽 단추 차림표의 "미리보기 켜기"가 부른다(단축키와 같은 길).
#[tauri::command]
pub fn preview_set(app: AppHandle, state: State<AppState>, on: bool) -> Reply<()> {
    preview(&Call { app: &app, state: &state, args: &[] }, on).map(|_| ())
}

/// 한 키에 걸린 동작들을 실행한다. 지금 해당되는 것만 한다.
pub fn fire(app: &AppHandle, actions: &[String]) {
    let state: State<AppState> = app.state();
    let found: Vec<(&String, &'static Def, Vec<&str>)> = actions
        .iter()
        .filter_map(|action| find(action).map(|(def, args)| (action, def, args)))
        .collect();
    if found.is_empty() {
        return;
    }
    // 실행하기 전에 한꺼번에 가린다(파일 머리말 참고).
    let preview = PREVIEW.load(Ordering::Relaxed);
    let ready = with_engine(&state, |engine| {
        let engine: &Engine = engine;
        let status = engine.hotkey_status();
        Ok(found
            .iter()
            .map(|(_, def, args)| (def.ready)(&Probe { engine, status, preview, args }))
            .collect::<Vec<bool>>())
    });
    let Ok(ready) = ready else {
        return;
    };
    let mut ran = false;
    for ((action, def, args), _) in found.iter().zip(ready).filter(|(_, ready)| *ready) {
        ran = true;
        let payload = match (def.run)(&Call { app, state: &state, args }) {
            Ok(done) => json!({ "action": action, "message": done.message, "folder": done.folder, "error": false }),
            Err(e) => {
                log::warn!("단축키 '{action}' 을(를) 하지 못했다: {e}");
                json!({ "action": action, "message": e, "folder": null, "error": true })
            }
        };
        let _ = app.emit("hotkey-done", payload);
    }
    if ran {
        let _ = app.emit("engine-changed", ());
    }
}

fn stream_start(c: &Call) -> Reply<Done> {
    if crate::compat::offer_streamlabs(c.state)? {
        crate::compat::request_streamlabs_panel(c.app)?;
        return say("Streamlabs에서 TikTok 송출 설정을 확인하세요.");
    }
    // 서버가 받아 줄 때까지 몇 초 걸리므로 먼저 알린다.
    let _ = c.app.emit("hotkey-done", json!({ "action": "stream_start", "message": "서버에 연결하는 중…", "folder": null, "error": false }));
    let results = crate::start_stream(c.state)?;
    let bad = results.iter().filter(|r| r.error.is_some()).count();
    if bad > 0 {
        return Err(format!("송출을 시작했지만 {bad}곳은 연결하지 못했습니다. 송출 대상을 확인해 주세요."));
    }
    say(format!("송출을 시작했습니다({}곳).", results.len()))
}

fn stream_stop(c: &Call) -> Reply<Done> {
    with_engine(c.state, Engine::stop_stream)?;
    say("송출을 멈췄습니다.")
}

fn stream_force_stop(c: &Call) -> Reply<Done> {
    with_engine(c.state, Engine::force_stop_stream)?;
    say("송출을 바로 끊었습니다. 송출 지연에 쌓여 있던 화면은 버렸습니다.")
}

fn record_start(c: &Call) -> Reply<Done> {
    let mode = RECORD_MODE.load(Ordering::Relaxed);
    // 세로 화면이 꺼져 있으면 고른 값이 남아 있어도 기본 화면을 녹화한다.
    let vertical = prefs_of(c.state)?.vertical;
    let (layout, both) = match (mode, vertical) {
        (1, true) => (Layout::Vertical, false),
        (2, true) => (Layout::Main, true),
        _ => (Layout::Main, false),
    };
    crate::start_record(c.state, Some(layout), both)?;
    say(if both { "가로·세로를 두 파일로 녹화합니다." } else { "녹화를 시작했습니다." })
}

fn record_stop(c: &Call) -> Reply<Done> {
    let path = crate::stop_record(c.app, c.state)?;
    Ok(Done {
        message: format!("녹화 저장 완료 · {}", path.display()),
        folder: path.parent().map(|p| p.display().to_string()),
    })
}

fn record_pause(c: &Call, pause: bool) -> Reply<Done> {
    with_engine(c.state, |e| e.pause_recording(pause))?;
    say(if pause { "녹화를 잠깐 멈췄습니다." } else { "녹화를 다시 이어 갑니다." })
}

fn record_split(c: &Call) -> Reply<Done> {
    with_engine(c.state, Engine::split_recording)?;
    say("녹화 파일을 나눴습니다.")
}

fn record_chapter(c: &Call) -> Reply<Done> {
    with_engine(c.state, |e| e.add_chapter(""))?;
    say("녹화에 챕터를 넣었습니다.")
}

fn replay(c: &Call, on: bool) -> Reply<Done> {
    crate::set_replay(c.state, on)?;
    say(if on { "다시보기 버퍼를 켰습니다." } else { "다시보기 버퍼를 껐습니다." })
}

fn replay_save(c: &Call) -> Reply<Done> {
    with_engine(c.state, Engine::save_replay)?;
    say("최근 영상을 저장하고 있습니다.")
}

fn camera(c: &Call, on: bool) -> Reply<Done> {
    with_engine(c.state, |e| e.camera(on))?;
    say(if on { "가상 카메라를 켰습니다." } else { "가상 카메라를 껐습니다." })
}

fn studio(c: &Call, on: bool) -> Reply<Done> {
    with_engine(c.state, |e| {
        e.studio_mode(on);
        Ok(())
    })?;
    say(if on { "스튜디오 모드를 켰습니다." } else { "스튜디오 모드를 껐습니다." })
}

fn transition(c: &Call) -> Reply<Done> {
    edit(c.state, Engine::take_scene)?;
    say("")
}

fn preview(c: &Call, on: bool) -> Reply<Done> {
    PREVIEW.store(on, Ordering::Relaxed);
    studio_engine::frontend::set_preview_enabled(on);
    if !on {
        with_engine(c.state, |e| {
            e.show_preview(false);
            Ok(())
        })?;
    }
    // 켜는 것은 화면이 한다. 팝업이 떠 있거나 다른 화면을 보는 중이면 미리보기를 꺼내면 안 되기 때문이다.
    let _ = c.app.emit("preview-enabled", on);
    say(if on { "미리보기를 켰습니다." } else { "미리보기를 껐습니다. 방송과 녹화에는 그대로 나갑니다." })
}

fn shot_path(state: &AppState) -> Reply<PathBuf> {
    let dir = PathBuf::from(prefs_of(state)?.record_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("녹화 폴더를 만들지 못했습니다: {e}"))?;
    Ok(dir.join(chrono::Local::now().format("Screenshot %Y-%m-%d %H-%M-%S%.3f.png").to_string()))
}

fn shot_done(path: &Path) -> Reply<Done> {
    Ok(Done {
        message: format!("스크린샷 저장 · {}", path.file_name().and_then(|n| n.to_str()).unwrap_or_default()),
        folder: path.parent().map(|p| p.display().to_string()),
    })
}

fn screenshot(c: &Call) -> Reply<Done> {
    let path = crate::extra::take_screenshot(c.state)?;
    shot_done(Path::new(&path))
}

fn screenshot_source(c: &Call) -> Reply<Done> {
    let path = shot_path(c.state)?;
    with_engine(c.state, |e| {
        let uuid = e.selected_source().ok_or_else(|| anyhow::anyhow!("고른 소스가 없습니다. 미리보기에서 소스를 먼저 고르세요."))?;
        e.screenshot_source(&uuid, &path)
    })?;
    shot_done(&path)
}

fn stats_reset(c: &Call) -> Reply<Done> {
    // 누적 값의 기준은 엔진이 잡는다. 통계 창이 떠 있으면 바로 다시 그리게 알린다.
    with_engine(c.state, |e| {
        e.reset_stats();
        Ok(())
    })?;
    let _ = c.app.emit("stats-reset", ());
    say("통계를 초기화했습니다.")
}

/// 빠른 전환 단추 하나를 누른 것과 같다(스튜디오 모드).
fn quick(c: &Call) -> Reply<Done> {
    let id: u32 = arg(c.args, 0).parse().map_err(|_| "빠른 전환 번호가 올바르지 않습니다.".to_string())?;
    edit(c.state, |e| e.trigger_quick_transition(id))?;
    say("")
}

fn scene(c: &Call) -> Reply<Done> {
    let target = arg(c.args, 0);
    edit(c.state, |e| {
        // 예전 판은 장면을 순번(1부터)으로 적었다.
        let idx = match target.parse::<usize>() {
            Ok(n) if target.len() <= 3 => n.checked_sub(1),
            _ => e.scene_index_by_uuid(target),
        };
        e.select_scene(idx.ok_or_else(|| anyhow::anyhow!("단축키에 걸린 장면이 없습니다."))?)
    })?;
    say("")
}

fn mute(c: &Call, muted: bool) -> Reply<Done> {
    let uuid = arg(c.args, 0);
    edit(c.state, |e| e.set_muted(uuid, muted))?;
    say("")
}

fn item_visible(p: &Probe) -> Option<bool> {
    p.engine.scene_item_visible(arg(p.args, 0), arg(p.args, 1).parse().ok()?)
}

fn item(c: &Call, on: bool) -> Reply<Done> {
    let id: i64 = arg(c.args, 1).parse().map_err(|_| "단축키에 걸린 소스를 읽지 못했습니다.".to_string())?;
    change(c.state, "보이기 바꾸기", "visible", |e| e.set_scene_item_visible(arg(c.args, 0), id, on).map(drop))?;
    say("")
}

fn filter(c: &Call, on: bool) -> Reply<Done> {
    edit(c.state, |e| e.set_filter_enabled(arg(c.args, 0), arg(c.args, 1), on))?;
    say("")
}

fn media_playing(p: &Probe) -> bool {
    p.engine.media_state(arg(p.args, 0)).is_ok_and(|m| matches!(m.state, "playing" | "opening" | "buffering"))
}

fn media(c: &Call, action: &str) -> Reply<Done> {
    with_engine(c.state, |e| e.media_action(arg(c.args, 0), action, 0).map(drop))?;
    say("")
}

fn media_skip(c: &Call, next: bool) -> Reply<Done> {
    with_engine(c.state, |e| e.media_skip(arg(c.args, 0), next))?;
    say("")
}

fn legacy_mute(c: &Call) -> Reply<Done> {
    let uuid = arg(c.args, 0);
    edit(c.state, |e| {
        let muted = e.source_muted(uuid).ok_or_else(|| anyhow::anyhow!("단축키에 걸린 소리 소스가 없습니다."))?;
        e.set_muted(uuid, !muted)
    })?;
    say("")
}

fn legacy_vis(c: &Call) -> Reply<Done> {
    let name = arg(c.args, 0);
    with_engine(c.state, |e| {
        if crate::marked(e, "보이기 바꾸기", "visible", |e| e.toggle_items_named(name))? > 0 {
            autosave(e, c.state);
        }
        Ok(())
    })?;
    say("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_engine::{FilterTarget, ItemTarget, NamedTarget, SceneTarget};

    fn combos(list: &[&str]) -> Combos {
        Combos(list.iter().map(|c| c.to_string()).collect())
    }

    fn map(list: &[(&str, &[&str])]) -> BTreeMap<String, Combos> {
        list.iter().map(|(action, keys)| (action.to_string(), combos(keys))).collect()
    }

    #[test]
    fn table_ids_are_unique_and_plain() {
        for (i, def) in DEFS.iter().enumerate() {
            assert!(!def.id.contains(':'), "{} 에 ':' 가 있으면 대상 값과 헷갈린다", def.id);
            assert!(DEFS.iter().skip(i + 1).all(|other| other.id != def.id), "{} 이(가) 두 번 나온다", def.id);
        }
    }

    #[test]
    fn finds_static_and_targeted_actions() {
        let (def, args) = find("record_start").unwrap();
        assert_eq!((def.id, args.len()), ("record_start", 0));
        let (def, args) = find("scene:abc-123").unwrap();
        assert_eq!((def.id, args), ("scene", vec!["abc-123"]));
        let (def, args) = find("item_show:scene-uuid:42").unwrap();
        assert_eq!((def.id, args), ("item_show", vec!["scene-uuid", "42"]));
        let (def, args) = find("filter_off:src:flt").unwrap();
        assert_eq!((def.id, args), ("filter_off", vec!["src", "flt"]));
        // 예전 방식: 이름에 ':' 가 들어 있어도 통째로 받는다.
        let (def, args) = find("vis:채팅: 왼쪽").unwrap();
        assert_eq!((def.id, args), ("vis", vec!["채팅: 왼쪽"]));
        for bad in ["", "없는동작", "record_start:x", "scene", "scene:", "item_show:only-scene", "toggle_stream"] {
            assert!(find(bad).is_none(), "{bad:?} 는 받지 않는다");
        }
    }

    #[test]
    fn old_toggles_become_pairs_on_the_same_key() {
        let got = migrated(map(&[
            ("toggle_stream", &["Ctrl+F9"]),
            ("toggle_record", &["Ctrl+F10"]),
            ("replay_toggle", &["F7"]),
            ("camera_toggle", &["F6"]),
            ("take_scene", &["F5"]),
            ("screenshot", &["F12"]),
            ("scene_3", &["Ctrl+3"]),
            ("mute:uuid-1", &["Ctrl+M"]),
        ]));
        assert_eq!(got["stream_start"], combos(&["Ctrl+F9"]));
        assert_eq!(got["stream_stop"], combos(&["Ctrl+F9"]));
        assert_eq!(got["record_start"], got["record_stop"]);
        assert_eq!(got["replay_start"], combos(&["F7"]));
        assert_eq!(got["camera_stop"], combos(&["F6"]));
        assert_eq!(got["transition"], combos(&["F5"]));
        assert_eq!(got["screenshot"], combos(&["F12"]));
        assert_eq!(got["scene:3"], combos(&["Ctrl+3"]));
        assert_eq!(got["mute:uuid-1"], combos(&["Ctrl+M"]));
        assert!(!got.contains_key("toggle_stream") && !got.contains_key("scene_3"));
        // 한 번 더 돌려도 그대로다.
        assert_eq!(migrated(got.clone()), got);
    }

    #[test]
    fn migration_merges_and_drops_empty() {
        let got = migrated(map(&[
            ("toggle_record", &["F9"]),
            ("record_start", &["F8", " F9 ", ""]),
            ("replay_save", &["", "  "]),
        ]));
        assert_eq!(got["record_start"], combos(&["F8", "F9"]));
        assert_eq!(got["record_stop"], combos(&["F9"]));
        assert!(!got.contains_key("replay_save"));
    }

    #[test]
    fn canonical_ignores_modifier_order() {
        assert_eq!(canonical("Win+Shift+Alt+Ctrl+K"), "Ctrl+Alt+Shift+Win+K");
        assert_eq!(canonical("Shift+Ctrl+R"), canonical("Ctrl+Shift+R"));
        assert_eq!(canonical(" F9 "), "F9");
        assert_eq!(canonical("Ctrl+"), "");
        assert_eq!(canonical(""), "");
    }

    #[test]
    fn catalog_lists_every_scene_and_target() {
        let scenes: Vec<SceneTarget> = (1..=12)
            .map(|n| SceneTarget {
                uuid: format!("scene-{n}"),
                name: format!("장면{n}"),
                items: if n == 1 { vec![ItemTarget { id: 7, name: "카메라".into() }] } else { Vec::new() },
            })
            .collect();
        let targets = HotkeyTargets {
            scenes,
            audio: vec![NamedTarget { uuid: "mic".into(), name: "마이크".into() }],
            filters: vec![FilterTarget { source: "mic".into(), source_name: "마이크".into(), uuid: "gate".into(), name: "노이즈 게이트".into() }],
            media: vec![NamedTarget { uuid: "clip".into(), name: "영상".into() }],
        };
        let rows = catalog(&targets);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        // 장면은 아홉 개에서 끊기지 않고 전부 나온다.
        assert_eq!(ids.iter().filter(|id| id.starts_with("scene:")).count(), 12);
        for want in [
            "stream_start", "stream_force_stop", "record_chapter", "preview_off", "screenshot_source", "stats_reset",
            "scene:scene-12", "audio_mute:mic", "audio_unmute:mic", "item_show:scene-1:7", "item_hide:scene-1:7",
            "filter_on:mic:gate", "filter_off:mic:gate", "media_next:clip", "media_previous:clip",
        ] {
            assert!(ids.contains(&want), "{want} 가 목록에 없다");
        }
        // 목록의 이름은 모두 표에서 다시 찾을 수 있어야 한다. 예전 방식 동작은 목록에 나오지 않는다.
        assert!(rows.iter().all(|r| find(&r.id).is_some() && !r.label.is_empty()));
        assert!(!ids.iter().any(|id| id.starts_with("mute:") || id.starts_with("vis")));
        // 겹치는 이름이 없어야 저장이 섞이지 않는다.
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
    }
}
