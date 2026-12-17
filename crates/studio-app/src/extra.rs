//! 편집(실행 취소, 복사, 묶음, 정렬, 프로젝터), 출력·소리 세부, 꾸미기(템플릿, 스티커,
//! 배경음악, 워터마크) 명령.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use anyhow::{anyhow, bail};
use serde::Serialize;
use serde_json::{json, Value};
use studio_engine::{
    BgmState, BoxDto, KindDto, MediaDto, MonitorDto, PropsDto, Snapshot, TransformDto,
    TransformPatch, TransitionDto, WatermarkSpec,
};
use tauri::{AppHandle, Manager, State};

use crate::{
    add_source, autosave, blocking, change, edit, http, marked, prefs_of, text, watch, win,
    with_engine, with_settings, Added, AppState, Reply,
};

/// 스티커 한 장의 최대 크기.
const STICKER_LIMIT: usize = 25 * 1024 * 1024;

// ── 실행 취소, 복사, 묶음 ─────────────────────────────────────────────

#[tauri::command]
pub fn undo(state: State<AppState>) -> Reply<Snapshot> {
    edit(&state, |e| e.undo())
}

#[tauri::command]
pub fn redo(state: State<AppState>) -> Reply<Snapshot> {
    edit(&state, |e| e.redo())
}

#[tauri::command]
pub fn item_copy(state: State<AppState>, id: i64) -> Reply<()> {
    with_engine(&state, |e| e.copy_item(id))
}

/// `duplicate` 가 참이면 같은 소스를 가리키는 대신 소스까지 새로 만든다.
#[tauri::command]
pub fn item_paste(state: State<AppState>, duplicate: Option<bool>) -> Reply<Snapshot> {
    change(&state, "붙여넣기", "paste", |e| e.paste_item(duplicate.unwrap_or(false)))
}

#[tauri::command]
pub fn item_duplicate(state: State<AppState>, id: i64) -> Reply<Snapshot> {
    change(&state, "복제", "paste", |e| e.duplicate_item(id))
}

#[tauri::command]
pub fn scene_duplicate(state: State<AppState>, idx: usize, name: Option<String>) -> Reply<Snapshot> {
    change(&state, "장면 복제", "scene", |e| e.duplicate_scene(idx, name.as_deref()))
}

/// 장면이 멀티뷰에 나오는지(OBS 장면 차림표의 "멀티뷰에 표시").
#[tauri::command]
pub fn scene_multiview(state: State<AppState>, idx: usize) -> Reply<bool> {
    with_engine(&state, |e| e.scene_in_multiview(idx))
}

#[tauri::command]
pub fn scene_multiview_set(state: State<AppState>, idx: usize, on: bool) -> Reply<Snapshot> {
    change(&state, "멀티뷰에 표시", "scene-multiview", |e| e.set_scene_in_multiview(idx, on))
}

#[tauri::command]
pub fn scene_move(state: State<AppState>, idx: usize, up: bool) -> Reply<Snapshot> {
    change(&state, "장면 순서", &format!("scene-move:{idx}"), |e| e.move_scene(idx, up))
}

/// `idx` 장면을 지금 장면 안에 소스로 넣는다.
#[tauri::command]
pub fn scene_source_add(state: State<AppState>, idx: usize) -> Reply<Snapshot> {
    change(&state, "장면 넣기", "add", |e| e.add_scene_source(idx))
}

#[tauri::command]
pub fn item_group(state: State<AppState>, ids: Vec<i64>, name: String) -> Reply<Snapshot> {
    change(&state, "묶기", "group", |e| e.group_items(&ids, &name))
}

#[tauri::command]
pub fn item_ungroup(state: State<AppState>, id: i64) -> Reply<Snapshot> {
    change(&state, "묶음 풀기", "group", |e| e.ungroup_item(id))
}

#[tauri::command]
pub fn child_visible(state: State<AppState>, group: i64, id: i64, on: bool) -> Reply<Snapshot> {
    change(&state, "보이기 바꾸기", "visible", |e| e.set_child_visible(group, id, on))
}

// ── 놓는 자리 ─────────────────────────────────────────────────────────

#[tauri::command]
pub fn item_transform(state: State<AppState>, id: i64) -> Reply<TransformDto> {
    with_engine(&state, |e| e.item_transform(id))
}

#[tauri::command]
pub fn item_transform_set(state: State<AppState>, id: i64, patch: TransformPatch) -> Reply<TransformDto> {
    with_engine(&state, |e| {
        let out = marked(e, "변형", &format!("transform:{id}"), |e| e.set_item_transform(id, &patch))?;
        autosave(e, &state);
        Ok(out)
    })
}

#[tauri::command]
pub fn item_align(state: State<AppState>, id: i64, how: String) -> Reply<BoxDto> {
    with_engine(&state, |e| {
        let out = marked(e, "정렬", "align", |e| e.align_item(id, &how))?;
        autosave(e, &state);
        Ok(out)
    })
}

#[tauri::command]
pub fn items_distribute(state: State<AppState>, horizontal: bool) -> Reply<Snapshot> {
    change(&state, "균등 배치", "align", |e| e.distribute_items(horizontal))
}

/// 끌어 옮긴다. `snap`(화소) 안쪽에 가장자리나 가운데가 있으면 거기에 붙는다.
/// 저장은 손을 뗐을 때 `commit` 으로 한다.
#[tauri::command]
pub fn item_move_to(state: State<AppState>, id: i64, x: f32, y: f32, snap: Option<f32>) -> Reply<BoxDto> {
    with_engine(&state, |e| {
        marked(e, "옮기기", &format!("move:{id}"), |e| e.move_item_to(id, x, y, snap.unwrap_or(0.0)))
    })
}

#[tauri::command]
pub fn safe_area(state: State<AppState>, on: bool) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.set_safe_area(on);
        Ok(e.snapshot())
    })
}

// ── 영상 재생, 화면 찍기, 프로젝터 ────────────────────────────────────

#[tauri::command]
pub fn media_state(state: State<AppState>, uuid: String) -> Reply<MediaDto> {
    with_engine(&state, |e| e.media_state(&uuid))
}

/// `action`: play, pause, restart, stop, seek(`value` 는 밀리초).
#[tauri::command]
pub fn media_action(state: State<AppState>, uuid: String, action: String, value: Option<i64>) -> Reply<MediaDto> {
    with_engine(&state, |e| e.media_action(&uuid, &action, value.unwrap_or(0)))
}

/// 지금 방송 화면을 녹화 폴더에 PNG 로 남기고 경로를 돌려준다.
#[tauri::command]
pub fn screenshot(state: State<AppState>) -> Reply<String> {
    take_screenshot(&state)
}

pub(crate) fn take_screenshot(state: &AppState) -> Reply<String> {
    let dir = PathBuf::from(prefs_of(state)?.record_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("녹화 폴더를 만들지 못했습니다: {e}"))?;
    let name = chrono::Local::now().format("Screenshot %Y-%m-%d %H-%M-%S%.3f.png").to_string();
    let path = dir.join(name);
    with_engine(state, |e| e.screenshot(&path))?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub fn monitors() -> Vec<MonitorDto> {
    studio_engine::monitors()
}

/// `kind`: program, preview, vertical, scene, multiview. `monitor` 가 0 이상이면 그 모니터를
/// 가득 채우고, 음수면 창으로 띄운다.
#[tauri::command]
pub fn projector_open(state: State<AppState>, kind: String, monitor: Option<i32>, scene: Option<usize>) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.open_projector(&kind, monitor.unwrap_or(-1), scene.unwrap_or(0))?;
        Ok(e.snapshot())
    })
}

/// 소스 하나를 따로 띄운다. `interact` 면 그 창에서 소스를 조작할 수 있다(웹 페이지 소스의 단추 누르기 등).
#[tauri::command]
pub fn source_view(state: State<AppState>, uuid: String, monitor: Option<i32>, interact: bool) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.open_source_view(&uuid, monitor.unwrap_or(-1), interact)?;
        Ok(e.snapshot())
    })
}

#[derive(Serialize)]
pub struct SourceCaps {
    /// 화면이 있어 따로 띄울 수 있다.
    video: bool,
    /// 마우스·키보드를 받는다.
    interactive: bool,
    /// 설정 칸에 고칠 것이 있다. 없으면 OBS 처럼 차림표의 "속성"을 흐리게 둔다.
    configurable: bool,
}

#[tauri::command]
pub fn source_caps(state: State<AppState>, uuid: String) -> Reply<SourceCaps> {
    with_engine(&state, |e| {
        let (video, interactive) = e.source_caps(&uuid);
        Ok(SourceCaps { video, interactive, configurable: e.source_configurable(&uuid) })
    })
}

/// 출력 크기를 이 항목의 소스 크기로 바꾼다(OBS 의 "출력 크기를 소스 크기로").
/// 캔버스와 송출·녹화 크기를 함께 바꾸고, 그 항목을 화면에 맞춘다. 내보내는 중에는 바꾸지 않는다.
#[tauri::command]
pub fn resize_to_source(app: AppHandle, state: State<AppState>, id: i64) -> Reply<Snapshot> {
    let (width, height) = with_engine(&state, |e| {
        let s = e.snapshot();
        if s.streaming || s.recording || s.camera_active || s.replay_seconds.is_some() {
            bail!("송출·녹화·가상 카메라·다시보기 버퍼를 모두 멈춘 뒤에 바꿀 수 있습니다.");
        }
        let t = e.item_transform(id)?;
        Ok((t.source_width, t.source_height))
    })?;
    if width < 32 || height < 32 {
        return Err("소스가 너무 작습니다. 가로·세로 32 화소 이상이어야 합니다.".into());
    }
    let mut prefs = prefs_of(&state)?;
    prefs.video.width = width;
    prefs.video.height = height;
    // 송출·녹화 크기도 캔버스와 같게 한다(줄이지 않음).
    prefs.output.video.out_width = 0;
    prefs.output.video.out_height = 0;
    let prefs = prefs.cleaned().map_err(text)?;
    crate::install_prefs(&app, prefs, |_| {}, |s, prefs| s.prefs = prefs.clone())?;
    let _ = tauri::Emitter::emit(&app, "prefs-changed", ());
    change(&state, "출력 크기를 소스 크기로", "arrange", |e| e.arrange_item(id, "fit").map(|_| ()))
}

#[tauri::command]
pub fn projector_close(state: State<AppState>) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.close_projectors();
        Ok(e.snapshot())
    })
}

// ── 출력과 소리 ───────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct Choice {
    id: &'static str,
    name: &'static str,
}

/// 이 PC 에서 쓸 수 있는 영상 인코더.
#[tauri::command]
pub fn encoders() -> Vec<Choice> {
    studio_engine::encoder_choices()
        .into_iter()
        .map(|(id, name)| Choice { id, name })
        .collect()
}

/// mkv 녹화 파일을 다시 인코딩하지 않고 mp4 로 옮겨 담는다. 새 파일 경로를 돌려준다.
#[tauri::command]
pub async fn remux(path: String) -> Reply<String> {
    blocking(move || {
        studio_engine::remux(Path::new(&path))
            .map(|made| made.display().to_string())
            .map_err(text)
    })
    .await
}

/// 슬라이더를 끄는 동안 계속 온다. 저장은 손을 뗐을 때 `commit` 으로 한다.
#[tauri::command]
pub fn audio_balance(state: State<AppState>, uuid: String, value: f32) -> Reply<()> {
    with_engine(&state, |e| e.set_balance(&uuid, value))
}

#[tauri::command]
pub fn audio_mono(state: State<AppState>, uuid: String, on: bool) -> Reply<Snapshot> {
    edit(&state, |e| e.set_mono(&uuid, on))
}

#[tauri::command]
pub fn audio_tracks(state: State<AppState>, uuid: String, mask: u32) -> Reply<Snapshot> {
    edit(&state, |e| e.set_tracks(&uuid, mask))
}

#[tauri::command]
pub fn audio_ptt(state: State<AppState>, uuid: String, on: bool) -> Reply<Snapshot> {
    edit(&state, |e| e.set_push_to_talk(&uuid, on))
}

#[tauri::command]
pub fn transition_props(state: State<AppState>, kind: String) -> Reply<PropsDto> {
    with_engine(&state, |e| e.transition_props(&kind))
}

#[tauri::command]
pub fn transition_update(state: State<AppState>, kind: String, patch: Value) -> Reply<PropsDto> {
    let (props, saved) = with_engine(&state, |e| e.update_transition(&kind, &patch))?;
    with_settings(&state, |s| {
        s.prefs.transition_settings.insert(kind, saved);
        Ok(())
    })?;
    Ok(props)
}

#[tauri::command]
pub fn scene_transition_get(state: State<AppState>, idx: usize) -> Reply<Option<TransitionDto>> {
    with_engine(&state, |e| e.scene_transition(idx))
}

/// `kind` 가 없으면 이 장면만의 전환을 지우고 기본 전환을 쓴다.
#[tauri::command]
pub fn scene_transition_set(state: State<AppState>, idx: usize, kind: Option<String>, ms: Option<u32>) -> Reply<Snapshot> {
    edit(&state, |e| e.set_scene_transition(idx, kind.as_deref(), ms.unwrap_or(300)))
}

/// 맨 앞에 나온 창이 바뀔 때마다 `foreground` 이벤트를 보낼지 정한다.
#[tauri::command]
pub fn foreground_watch(app: AppHandle, state: State<AppState>, on: bool) {
    state.foreground.store(on, Ordering::Relaxed);
    if on {
        watch::emit_foreground(&app);
    }
}

/// 기본 브라우저로 연다. `https://` 주소만 연다.
#[tauri::command]
pub fn open_url(url: String) -> Reply<()> {
    if win::open_url(url.trim()) {
        Ok(())
    } else {
        Err("https:// 로 시작하는 주소만 열 수 있습니다.".into())
    }
}

// ── 템플릿과 글자 꾸밈 ────────────────────────────────────────────────

#[tauri::command]
pub fn templates(state: State<AppState>) -> Reply<Vec<KindDto>> {
    with_engine(&state, |e| Ok(e.templates()))
}

/// 템플릿으로 새 장면을 하나 만든다. 지금 있는 장면은 건드리지 않는다.
#[tauri::command]
pub fn template_apply(state: State<AppState>, id: String) -> Reply<Snapshot> {
    change(&state, "템플릿 장면", "scene", |e| e.apply_template(&id))
}

#[tauri::command]
pub fn text_styles(state: State<AppState>) -> Reply<Vec<KindDto>> {
    with_engine(&state, |e| Ok(e.text_styles()))
}

#[tauri::command]
pub fn text_style_add(state: State<AppState>, id: String, text: Option<String>) -> Reply<Added> {
    with_engine(&state, |e| {
        let body = text.as_deref().unwrap_or_default();
        let uuid = marked(e, "글자 추가", "add", |e| e.add_text_style(&id, body))?;
        autosave(e, &state);
        Ok(Added {
            uuid,
            snap: e.snapshot(),
        })
    })
}

#[tauri::command]
pub fn nvidia_filters(state: State<AppState>) -> Reply<Vec<KindDto>> {
    with_engine(&state, |e| Ok(e.nvidia_filters()))
}

// ── 스티커 ────────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct Sticker {
    id: String,
    title: String,
    preview: String,
    url: String,
}

fn giphy_key(state: &AppState) -> Reply<String> {
    let sealed = prefs_of(state)?.giphy_key;
    if sealed.is_empty() {
        return Err("GIPHY 키를 먼저 넣어 주세요.".into());
    }
    win::unprotect(&sealed).ok_or_else(|| "GIPHY 키를 읽지 못했습니다. 키를 다시 넣어 주세요.".into())
}

/// GIPHY 그림 주소인지. 내려받기와 화면 표시를 이 주소들로만 한다.
fn giphy_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.contains(['@', ':']) && (host == "giphy.com" || host.ends_with(".giphy.com"))
}

/// GIPHY 에서 찾는다. `stickers` 면 배경이 투명한 스티커, 아니면 GIF.
#[tauri::command]
pub async fn giphy_search(app: AppHandle, query: String, stickers: Option<bool>) -> Reply<Vec<Sticker>> {
    blocking(move || {
        let key = giphy_key(&app.state::<AppState>())?;
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let kind = if stickers.unwrap_or(true) { "stickers" } else { "gifs" };
        let url = format!(
            "https://api.giphy.com/v1/{kind}/search?{}",
            http::form(&[("api_key", key.as_str()), ("q", query), ("limit", "24"), ("rating", "g"), ("lang", "ko")])
        );
        let resp = http::get(&url, &[]).map_err(text)?;
        if matches!(resp.status, 401 | 403) {
            return Err("GIPHY 키가 맞지 않습니다.".into());
        }
        if !resp.ok() {
            return Err(format!("GIPHY 가 요청을 받아 주지 않았습니다({}).", resp.status));
        }
        let body = resp.json();
        Ok(body["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| {
                let images = &g["images"];
                let preview = images["fixed_width_small"]["url"].as_str().or(images["fixed_width"]["url"].as_str())?;
                let url = images["original"]["url"].as_str()?;
                (giphy_url(preview) && giphy_url(url)).then(|| Sticker {
                    id: g["id"].as_str().unwrap_or_default().to_string(),
                    title: g["title"].as_str().unwrap_or_default().to_string(),
                    preview: preview.to_string(),
                    url: url.to_string(),
                })
            })
            .collect())
    })
    .await
}

/// 받은 파일이 그림인지 앞머리로 확인하고 확장자를 정한다.
fn image_ext(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("gif")
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if data.len() > 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn download_sticker(dir: &Path, url: &str) -> anyhow::Result<PathBuf> {
    if !giphy_url(url) {
        bail!("GIPHY 그림 주소만 받을 수 있습니다.");
    }
    let resp = http::request("GET", url, &[], None, STICKER_LIMIT)?;
    if !resp.ok() {
        bail!("스티커를 내려받지 못했습니다({}).", resp.status);
    }
    let ext = image_ext(&resp.body).ok_or_else(|| anyhow!("받은 파일이 그림이 아닙니다."))?;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("sticker-{}.{ext}", chrono::Utc::now().timestamp_millis()));
    std::fs::write(&path, &resp.body)?;
    Ok(path)
}

/// 스티커를 내려받아 지금 장면에 그림 소스로 넣는다.
#[tauri::command]
pub async fn sticker_add(app: AppHandle, url: String, name: Option<String>) -> Reply<Added> {
    blocking(move || {
        let state = app.state::<AppState>();
        let path = download_sticker(&state.dirs.stickers, url.trim()).map_err(text)?;
        let name: String = name.as_deref().unwrap_or_default().trim().chars().take(40).collect();
        let name = if name.is_empty() { "스티커".to_string() } else { name };
        let file = path.display().to_string().replace('\\', "/");
        let added = add_source(&state, "image_source", &name, Some(&json!({ "file": file })));
        if added.is_err() {
            // 장면에 넣지 못했으면 받은 파일을 남기지 않는다.
            let _ = std::fs::remove_file(&path);
        }
        added
    })
    .await
}

// ── 배경음악과 워터마크 ───────────────────────────────────────────────

#[tauri::command]
pub fn bgm_state(state: State<AppState>) -> Reply<BgmState> {
    with_engine(&state, |e| Ok(e.bgm_state()))
}

#[tauri::command]
pub fn bgm_set(state: State<AppState>, files: Vec<String>, shuffle: Option<bool>) -> Reply<BgmState> {
    let shuffle = shuffle.unwrap_or(false);
    let out = with_engine(&state, |e| Ok(e.set_bgm(files, shuffle)))?;
    with_settings(&state, |s| {
        s.prefs.bgm_files = out.files.clone();
        s.prefs.bgm_shuffle = shuffle;
        Ok(())
    })?;
    Ok(out)
}

#[tauri::command]
pub fn bgm_play(state: State<AppState>, index: Option<usize>) -> Reply<BgmState> {
    with_engine(&state, |e| e.play_bgm(index.unwrap_or(0)))
}

#[tauri::command]
pub fn bgm_stop(state: State<AppState>) -> Reply<BgmState> {
    with_engine(&state, |e| {
        e.stop_bgm();
        Ok(e.bgm_state())
    })
}

#[tauri::command]
pub fn bgm_next(state: State<AppState>) -> Reply<BgmState> {
    with_engine(&state, |e| e.next_bgm())
}

/// 슬라이더를 끄는 동안 계속 온다. 값은 기억만 해 두고, 설정 파일에는 다음 저장 때나
/// 프로그램을 닫을 때 적는다.
#[tauri::command]
pub fn bgm_volume(state: State<AppState>, db: f32) -> Reply<()> {
    let db = if db.is_finite() { db.clamp(-60.0, 0.0) } else { -12.0 };
    with_engine(&state, |e| {
        e.set_bgm_volume(db);
        Ok(())
    })?;
    let mut guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    guard.prefs.bgm_volume = db;
    Ok(())
}

/// 모든 장면 위에 늘 떠 있는 그림. `spec` 이 없거나 경로가 비어 있으면 뗀다.
#[tauri::command]
pub fn watermark_set(state: State<AppState>, spec: Option<WatermarkSpec>) -> Reply<Snapshot> {
    let spec = spec.filter(|s| !s.path.trim().is_empty());
    let snap = with_engine(&state, |e| {
        e.set_watermark(spec.clone())?;
        Ok(e.snapshot())
    })?;
    with_settings(&state, |s| {
        s.prefs.watermark = spec;
        Ok(())
    })?;
    Ok(snap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_giphy_hosts() {
        assert!(giphy_url("https://media2.giphy.com/media/abc/giphy.gif?cid=1"));
        assert!(giphy_url("https://giphy.com/x.gif"));
        assert!(!giphy_url("http://media.giphy.com/x.gif"));
        assert!(!giphy_url("https://giphy.com.evil.example/x.gif"));
        assert!(!giphy_url("https://evilgiphy.com/x.gif"));
        assert!(!giphy_url("https://user@media.giphy.com/x.gif"));
    }

    #[test]
    fn knows_images_by_their_first_bytes() {
        assert_eq!(image_ext(b"GIF89a...."), Some("gif"));
        assert_eq!(image_ext(b"\x89PNG\r\n\x1a\n...."), Some("png"));
        assert_eq!(image_ext(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(image_ext(b"<html>"), None);
    }
}
