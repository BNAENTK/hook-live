//! 편집 명령 가운데 OBS 에 맞춰 뒤에 더한 것들: 여럿 고르기, 끌어 옮기기와 붙기, 회전 손잡이, 변형·필터
//! 복사, 묶음 안 항목, 색 표시, 이미 있는 소스 넣기, 없는 파일 찾기, 미리보기 확대, 편집 설정.
//!
//! 단축키는 여기서 걸지 않는다. 명령만 만들어 두고 화면과 단축키 쪽이 부른다.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use studio_engine::geom::{SnapOpts, ViewSpec};
use studio_engine::{
    BoxDto, DeinterlaceDto, ExistingDto, MissingDto, MissingFix, PickDto, PropsDto, Snapshot, ViewInfo,
};
use tauri::State;

use crate::{autosave, change, edit, marked, prefs_of, with_engine, with_settings, AppState, Reply};

/// 편집 화면의 설정. `Prefs` 안에 들어가 설정 파일에 같이 저장된다.
/// 이 칸이 없는 옛 설정 파일은 기본값으로 읽힌다(기본값은 OBS 와 같다).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EditPrefs {
    /// 끌 때 가장자리에 붙일지.
    pub snap: bool,
    /// 붙는 거리(화면 화소).
    pub snap_distance: f32,
    /// 화면 가장자리에 붙이기.
    pub snap_screen: bool,
    /// 다른 소스에 붙이기.
    pub snap_sources: bool,
    /// 화면의 가로·세로 가운데에 붙이기.
    pub snap_center: bool,
    /// 고른 소스와 화면 가장자리 사이의 거리 보여 주기.
    pub spacing: bool,
    /// 미리보기 잠금(미리보기에서 소스를 고르거나 옮기지 못하게).
    pub preview_locked: bool,
}

impl Default for EditPrefs {
    fn default() -> Self {
        Self {
            snap: true,
            snap_distance: 10.0,
            snap_screen: true,
            snap_sources: true,
            snap_center: false,
            spacing: true,
            preview_locked: false,
        }
    }
}

impl EditPrefs {
    pub fn cleaned(mut self) -> Self {
        if !self.snap_distance.is_finite() {
            self.snap_distance = 10.0;
        }
        self.snap_distance = self.snap_distance.clamp(1.0, 100.0);
        self
    }
}

// ── 고르기 ────────────────────────────────────────────────────────────

/// 항목 여럿을 고른다. `primary` 는 손잡이가 붙는 대표 항목.
#[tauri::command]
pub fn items_select(state: State<AppState>, ids: Vec<i64>, primary: i64) -> Reply<PickDto> {
    with_engine(&state, |e| Ok(e.select_items(&ids, primary)))
}

/// 미리보기를 눌러 고른다. `mode`: replace, toggle, keep, probe.
#[tauri::command]
pub fn preview_pick_multi(state: State<AppState>, x: f32, y: f32, mode: String) -> Reply<PickDto> {
    with_engine(&state, |e| Ok(e.pick_with(x, y, &mode)))
}

/// 빈 곳에서 끌어 그린 네모에 걸친 것을 모두 고른다. `base` 는 끌기 전에 골라 둔 것.
#[tauri::command]
pub fn preview_band(state: State<AppState>, x0: f32, y0: f32, x1: f32, y1: f32, base: Vec<i64>) -> Reply<PickDto> {
    with_engine(&state, |e| Ok(e.select_band(x0, y0, x1, y1, &base)))
}

#[tauri::command]
pub fn preview_band_end(state: State<AppState>) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.end_band();
        Ok(e.snapshot())
    })
}

#[tauri::command]
pub fn selection_boxes(state: State<AppState>) -> Reply<PickDto> {
    with_engine(&state, |e| Ok(e.selection_boxes()))
}

// ── 끌어 옮기기, 크기, 회전 ───────────────────────────────────────────

#[tauri::command]
pub fn drag_begin(state: State<AppState>, ids: Vec<i64>) -> Reply<()> {
    with_engine(&state, |e| e.drag_begin(&ids))
}

/// 끌기 시작한 자리에서 `(dx, dy)`(캔버스 화소)만큼 옮긴 곳에 놓는다. 저장은 `drag_end` 에서 한다.
#[tauri::command]
pub fn drag_move(state: State<AppState>, dx: f32, dy: f32, snap: Option<SnapOpts>) -> Reply<PickDto> {
    with_engine(&state, |e| {
        marked(e, "옮기기", "drag", |e| e.drag_move(dx, dy, &snap.unwrap_or_default()))
    })
}

#[tauri::command]
pub fn drag_end(state: State<AppState>) -> Reply<Snapshot> {
    edit(&state, |e| {
        e.drag_end();
        e.rotate_end();
        Ok(())
    })
}

/// 화살표 키로 옮기기.
#[tauri::command]
pub fn items_nudge(state: State<AppState>, ids: Vec<i64>, dx: f32, dy: f32) -> Reply<PickDto> {
    with_engine(&state, |e| marked(e, "옮기기", "nudge", |e| e.nudge_items(&ids, dx, dy)))
}

/// 손잡이로 크기를 바꾼다. `shift` 는 Shift 키(경계 상자가 없으면 자유롭게, 있으면 비율 지키기).
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn item_resize_snap(
    state: State<AppState>,
    id: i64,
    hx: f32,
    hy: f32,
    px: f32,
    py: f32,
    shift: bool,
    snap: Option<SnapOpts>,
) -> Reply<BoxDto> {
    with_engine(&state, |e| {
        marked(e, "크기 바꾸기", &format!("resize:{id}"), |e| {
            e.resize_item_snap(id, hx, hy, px, py, shift, &snap.unwrap_or_default())
        })
    })
}

#[tauri::command]
pub fn rotate_begin(state: State<AppState>, id: i64) -> Reply<()> {
    with_engine(&state, |e| e.rotate_begin(id))
}

/// 회전 손잡이를 `(px, py)`(캔버스 좌표)로 끌었다. Shift 는 15도씩, Ctrl 은 달라붙지 않기.
#[tauri::command]
pub fn rotate_to(state: State<AppState>, id: i64, px: f32, py: f32, shift: bool, ctrl: bool) -> Reply<BoxDto> {
    with_engine(&state, |e| {
        marked(e, "돌리기", &format!("rotate:{id}"), |e| e.rotate_to(id, px, py, shift, ctrl))
    })
}

// ── 여럿에 한꺼번에 ───────────────────────────────────────────────────

#[tauri::command]
pub fn items_remove(state: State<AppState>, ids: Vec<i64>) -> Reply<Snapshot> {
    change(&state, "소스 지우기", "remove", |e| e.remove_items(&ids))
}

/// `how`: up, down, top, bottom
#[tauri::command]
pub fn items_order(state: State<AppState>, ids: Vec<i64>, how: String) -> Reply<Snapshot> {
    change(&state, "순서 바꾸기", &format!("order:{how}"), |e| e.reorder_items(&ids, &how))
}

#[tauri::command]
pub fn items_visible(state: State<AppState>, ids: Vec<i64>, on: bool) -> Reply<Snapshot> {
    change(&state, "보이기 바꾸기", "visible", |e| {
        for &id in &ids {
            e.set_item_visible(id, on)?;
        }
        Ok(())
    })
}

#[tauri::command]
pub fn items_locked(state: State<AppState>, ids: Vec<i64>, on: bool) -> Reply<Snapshot> {
    change(&state, "잠금 바꾸기", "locked", |e| {
        for &id in &ids {
            e.set_item_locked(id, on)?;
        }
        Ok(())
    })
}

/// `how`: fit, fill, stretch, center, center_h, center_v, rot_cw, rot_ccw, rot_180, flip_h, flip_v, reset
#[tauri::command]
pub fn items_arrange(state: State<AppState>, ids: Vec<i64>, how: String) -> Reply<Snapshot> {
    change(&state, "맞추기", "arrange", |e| {
        for &id in &ids {
            e.arrange_item(id, &how)?;
        }
        Ok(())
    })
}

/// `how`: left, hcenter, right, top, vcenter, bottom
#[tauri::command]
pub fn items_align(state: State<AppState>, ids: Vec<i64>, how: String) -> Reply<Snapshot> {
    change(&state, "정렬", "align", |e| {
        for &id in &ids {
            e.align_item(id, &how)?;
        }
        Ok(())
    })
}

/// 고른 것이 셋 이상이면 그것들만, 아니면 보이는 소스 전부의 사이를 같게 벌린다.
#[tauri::command]
pub fn items_distribute_some(state: State<AppState>, ids: Vec<i64>, horizontal: bool) -> Reply<Snapshot> {
    change(&state, "균등 배치", "align", |e| e.distribute_some(&ids, horizontal))
}

#[tauri::command]
pub fn items_copy(state: State<AppState>, ids: Vec<i64>) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.copy_items(&ids)?;
        Ok(e.snapshot())
    })
}

#[tauri::command]
pub fn items_duplicate(state: State<AppState>, ids: Vec<i64>) -> Reply<Snapshot> {
    change(&state, "복제", "paste", |e| e.duplicate_items(&ids))
}

/// 소스 목록에서 끌어다 놓기. `index` 는 위에서부터 센 자리.
#[tauri::command]
pub fn item_index(state: State<AppState>, id: i64, index: usize) -> Reply<Snapshot> {
    change(&state, "순서 바꾸기", &format!("index:{id}"), |e| e.set_item_index(id, index))
}

/// 장면 목록에서 끌어다 놓기.
#[tauri::command]
pub fn scene_move_to(state: State<AppState>, from: usize, to: usize) -> Reply<Snapshot> {
    change(&state, "장면 순서", "scene-move-to", |e| e.move_scene_to(from, to))
}

#[tauri::command]
pub fn transform_copy(state: State<AppState>, id: i64) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.copy_transform(id)?;
        Ok(e.snapshot())
    })
}

#[tauri::command]
pub fn transform_paste(state: State<AppState>, ids: Vec<i64>) -> Reply<Snapshot> {
    change(&state, "변형 붙여넣기", "transform-paste", |e| e.paste_transform(&ids))
}

// ── 묶음, 색 표시 ─────────────────────────────────────────────────────

#[tauri::command]
pub fn group_add(state: State<AppState>, group: i64, ids: Vec<i64>) -> Reply<Snapshot> {
    change(&state, "묶음에 넣기", "group", |e| e.group_add(group, &ids))
}

#[tauri::command]
pub fn group_remove(state: State<AppState>, ids: Vec<i64>) -> Reply<Snapshot> {
    change(&state, "묶음에서 꺼내기", "group", |e| e.group_remove(&ids))
}

#[tauri::command]
pub fn group_collapsed(state: State<AppState>, id: i64, on: bool) -> Reply<Snapshot> {
    edit(&state, |e| e.set_group_collapsed(id, on))
}

/// `preset`: 0 없음, 1 직접 고른 색, 2~9 미리 정한 색.
#[tauri::command]
pub fn items_color(state: State<AppState>, ids: Vec<i64>, preset: i64, color: Option<String>) -> Reply<Snapshot> {
    change(&state, "색 표시", "color", |e| e.set_item_color(&ids, preset, color.as_deref().unwrap_or("")))
}

// ── 이미 있는 소스, 디인터레이스, 효과 세부 설정 ──────────────────────

#[tauri::command]
pub fn existing_sources(state: State<AppState>) -> Reply<Vec<ExistingDto>> {
    with_engine(&state, |e| Ok(e.existing_sources()))
}

#[tauri::command]
pub fn existing_add(state: State<AppState>, uuid: String) -> Reply<Snapshot> {
    change(&state, "소스 넣기", "add", |e| e.add_existing(&uuid))
}

#[tauri::command]
pub fn source_deinterlace(state: State<AppState>, uuid: String) -> Reply<DeinterlaceDto> {
    with_engine(&state, |e| e.source_deinterlace(&uuid))
}

#[tauri::command]
pub fn source_deinterlace_set(state: State<AppState>, uuid: String, mode: String, order: String) -> Reply<DeinterlaceDto> {
    with_engine(&state, |e| {
        let out = marked(e, "디인터레이스", "deinterlace", |e| e.set_source_deinterlace(&uuid, &mode, &order))?;
        autosave(e, &state);
        Ok(out)
    })
}

#[tauri::command]
pub fn item_transition_props(state: State<AppState>, id: i64, show: bool) -> Reply<PropsDto> {
    with_engine(&state, |e| e.item_transition_props(id, show))
}

#[tauri::command]
pub fn item_transition_update(state: State<AppState>, id: i64, show: bool, patch: Value) -> Reply<PropsDto> {
    with_engine(&state, |e| {
        let out = marked(e, "효과 설정", &format!("item-transition:{id}:{show}"), |e| {
            e.update_item_transition(id, show, &patch)
        })?;
        autosave(e, &state);
        Ok(out)
    })
}

// ── 필터 ──────────────────────────────────────────────────────────────

#[tauri::command]
pub fn filter_rename(state: State<AppState>, uuid: String, filter: String, name: String) -> Reply<Snapshot> {
    change(&state, "필터 이름 바꾸기", "filter-rename", |e| e.rename_filter(&uuid, &filter, &name))
}

/// 필터 설정 화면의 단추를 누른다.
#[tauri::command]
pub fn filter_button(state: State<AppState>, uuid: String, filter: String, name: String) -> Reply<PropsDto> {
    with_engine(&state, |e| e.click_filter_button(&uuid, &filter, &name))
}

/// 소스의 설정을 기본값으로.
#[tauri::command]
pub fn source_defaults(state: State<AppState>, uuid: String) -> Reply<PropsDto> {
    with_engine(&state, |e| {
        let out = marked(e, "기본값으로", "defaults", |e| e.reset_source(&uuid))?;
        autosave(e, &state);
        Ok(out)
    })
}

/// 필터의 설정을 기본값으로.
#[tauri::command]
pub fn filter_defaults(state: State<AppState>, uuid: String, filter: String) -> Reply<PropsDto> {
    with_engine(&state, |e| {
        let out = marked(e, "기본값으로", "defaults", |e| e.reset_filter(&uuid, &filter))?;
        autosave(e, &state);
        Ok(out)
    })
}

/// 필터를 복사해 둔다. `filter` 가 없으면 그 소스의 필터 전부.
#[tauri::command]
pub fn filters_copy(state: State<AppState>, uuid: String, filter: Option<String>) -> Reply<Snapshot> {
    with_engine(&state, |e| {
        e.copy_filters(&uuid, filter.as_deref())?;
        Ok(e.snapshot())
    })
}

/// 복사해 둔 필터를 붙인다(소스에도, 장면에도). 붙은 수를 돌려준다.
#[tauri::command]
pub fn filters_paste(state: State<AppState>, uuid: String) -> Reply<usize> {
    with_engine(&state, |e| {
        let added = marked(e, "필터 붙여넣기", "filter-paste", |e| e.paste_filters(&uuid))?;
        autosave(e, &state);
        Ok(added)
    })
}

#[tauri::command]
pub fn filter_index(state: State<AppState>, uuid: String, filter: String, index: usize) -> Reply<Snapshot> {
    change(&state, "필터 순서", "filter-index", |e| e.set_filter_index(&uuid, &filter, index))
}

/// 장면의 uuid. 장면에 필터를 걸 때 소스처럼 다루려고 쓴다.
#[tauri::command]
pub fn scene_uuid(state: State<AppState>, idx: usize) -> Reply<String> {
    with_engine(&state, |e| e.scene_uuid(idx))
}

// ── 없는 파일 ─────────────────────────────────────────────────────────

#[tauri::command]
pub fn missing_files(state: State<AppState>) -> Reply<Vec<MissingDto>> {
    with_engine(&state, |e| Ok(e.missing_files()))
}

#[tauri::command]
pub fn missing_replace(state: State<AppState>, fixes: Vec<MissingFix>) -> Reply<Snapshot> {
    edit(&state, |e| {
        e.replace_missing(&fixes);
        Ok(())
    })
}

#[derive(Serialize)]
pub struct Found {
    path: String,
    new_path: String,
}

/// `folder` 에서 이름이 같은 파일을 찾는다. 없는 파일 여러 개가 한 폴더로 옮겨졌을 때 한 번에 찾으려는 것이다.
/// 바로 아래 폴더까지만 본다(큰 폴더를 통째로 뒤지면 오래 걸린다).
#[tauri::command]
pub fn missing_search(folder: String, paths: Vec<String>) -> Vec<Found> {
    find_in_folder(Path::new(&folder), &paths)
}

fn file_name(path: &str) -> Option<&str> {
    path.rsplit(['/', '\\']).next().filter(|name| !name.is_empty())
}

fn find_in_folder(folder: &Path, paths: &[String]) -> Vec<Found> {
    let mut dirs: Vec<PathBuf> = vec![folder.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(folder) {
        dirs.extend(entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).take(200));
    }
    paths
        .iter()
        .filter_map(|path| {
            let name = file_name(path)?;
            let hit = dirs.iter().map(|dir| dir.join(name)).find(|candidate| candidate.is_file())?;
            Some(Found { path: path.clone(), new_path: hit.display().to_string() })
        })
        .collect()
}

// ── 글꼴, 미리보기 보기 방식, 편집 설정 ───────────────────────────────

/// 이 컴퓨터에 깔린 글꼴 이름. 한 번 읽어 두고 다시 쓴다.
#[tauri::command]
pub fn font_list() -> Vec<String> {
    static FONTS: OnceLock<Vec<String>> = OnceLock::new();
    FONTS.get_or_init(studio_engine::installed_fonts).clone()
}

/// 미리보기의 확대·이동. `fixed` 가 거짓이면 창에 맞춘다.
#[tauri::command]
pub fn view_set(state: State<AppState>, spec: ViewSpec) -> Reply<()> {
    with_engine(&state, |e| {
        e.set_view(spec);
        Ok(())
    })
}

#[tauri::command]
pub fn view_info(state: State<AppState>) -> Reply<ViewInfo> {
    with_engine(&state, |e| Ok(e.view_info()))
}

/// 미리보기의 테두리 색(`#RRGGBB`): 고른 항목, 자른 쪽, 마우스를 올린 항목.
/// 설정의 접근성 칸(general.js)이 켤 때와 색을 바꿀 때 부른다.
#[tauri::command]
pub fn preview_colors(state: State<AppState>, select: String, crop: String, hover: String) -> Reply<()> {
    with_engine(&state, |e| e.set_preview_colors(&select, &crop, &hover))
}

/// 마우스가 미리보기의 `(x, y)`(캔버스 좌표)에 있다. 그 아래 항목에 테두리를 보여 주고 번호를 돌려준다.
#[tauri::command]
pub fn preview_hover(state: State<AppState>, x: f32, y: f32) -> Reply<i64> {
    with_engine(&state, |e| Ok(e.hover_at(x, y)))
}

/// 소스 목록의 줄에 마우스를 올렸을 때. 0 이면 테두리를 지운다.
#[tauri::command]
pub fn preview_hover_item(state: State<AppState>, id: i64) -> Reply<()> {
    with_engine(&state, |e| {
        e.set_hover(id);
        Ok(())
    })
}

#[tauri::command]
pub fn edit_prefs_get(state: State<AppState>) -> Reply<EditPrefs> {
    let prefs = prefs_of(&state)?.editing;
    // 프로그램을 켠 뒤 처음 읽을 때 엔진에도 알려 준다.
    with_engine(&state, |e| {
        e.set_spacing(prefs.spacing);
        Ok(())
    })?;
    Ok(prefs)
}

#[tauri::command]
pub fn edit_prefs_set(state: State<AppState>, prefs: EditPrefs) -> Reply<EditPrefs> {
    let prefs = prefs.cleaned();
    let saved = with_settings(&state, |s| {
        s.prefs.editing = prefs.clone();
        Ok(s.prefs.editing.clone())
    })?;
    with_engine(&state, |e| {
        e.set_spacing(saved.spacing);
        Ok(())
    })?;
    Ok(saved)
}

/// 소스 하나의 화면을 녹화 폴더에 PNG 로 남기고 경로를 돌려준다.
#[tauri::command]
pub fn source_screenshot(state: State<AppState>, uuid: String) -> Reply<String> {
    let dir = PathBuf::from(prefs_of(&state)?.record_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("녹화 폴더를 만들지 못했습니다: {e}"))?;
    let name = chrono::Local::now().format("Screenshot %Y-%m-%d %H-%M-%S%.3f.png").to_string();
    let path = dir.join(name);
    with_engine(&state, |e| e.screenshot_source(&uuid, &path))?;
    Ok(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_without_edit_prefs_get_obs_defaults() {
        let prefs: EditPrefs = serde_json::from_str("{}").unwrap();
        assert!(prefs.snap && prefs.snap_screen && prefs.snap_sources && !prefs.snap_center);
        assert_eq!(prefs.snap_distance, 10.0);
        let partial: EditPrefs = serde_json::from_str(r#"{"snap": false}"#).unwrap();
        assert!(!partial.snap && partial.snap_screen);
    }

    #[test]
    fn snap_distance_is_clamped() {
        let wild = EditPrefs { snap_distance: f32::NAN, ..EditPrefs::default() }.cleaned();
        assert_eq!(wild.snap_distance, 10.0);
        let huge = EditPrefs { snap_distance: 5000.0, ..EditPrefs::default() }.cleaned();
        assert_eq!(huge.snap_distance, 100.0);
    }

    #[test]
    fn finds_moved_files_by_name() {
        let root = std::env::temp_dir().join(format!("hook-live-missing-{}", std::process::id()));
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(root.join("a.png"), b"x").unwrap();
        std::fs::write(sub.join("b.mp4"), b"x").unwrap();
        let found = find_in_folder(
            &root,
            &["C:\\old\\a.png".to_string(), "D:/clips/b.mp4".to_string(), "C:\\old\\none.gif".to_string()],
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].path, "C:\\old\\a.png");
        assert!(found[1].new_path.ends_with("b.mp4"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
