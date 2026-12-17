//! 여럿 고르기, 끌어 옮기기, 회전 손잡이, 순서·묶음·색 표시, 이미 있는 소스 넣기, 미리보기 확대.
//!
//! 항목 번호는 `items::child_key` 를 따른다. 장면에 바로 놓인 항목은 그 번호 그대로, 묶음 안의 항목은
//! 묶음 번호를 위에 얹은 번호다. `Engine::item` 이 둘 다 찾아 주므로 여기 함수들은 구별하지 않는다.

use std::ffi::c_void;

use anyhow::{anyhow, bail};
use serde::Serialize;
use serde_json::Value;

use crate::edit::{rect_of, Clip, TransformClip};
use crate::filters::FilterClip;
use crate::geom::{self, Rect, SnapOpts, ViewSpec};
use crate::items::{
    box_dto, canvas_box, child_key, find_item, group_items, info_of, items_of, outer_of, place, recentre,
    shift_canvas, source_by_uuid, split_key,
};
use crate::raw::{obs, v2, xy, Data, Source, M4};
use crate::{props, BoxDto, Engine, Layout};

/// 편집 화면이 기억하는 것들. `Engine` 에 칸 하나로 들어간다.
#[derive(Default)]
pub(crate) struct EditState {
    /// 고른 항목들. 대표(`Engine::selected`)가 이 안에 있을 때만 뜻이 있다.
    pub picked: Vec<i64>,
    /// `picked` 를 고른 장면(포인터 값). 항목 번호는 장면마다 따로 세므로 장면이 바뀌면 버린다.
    pub scene: usize,
    /// 복사해 둔 항목들(아래에 있던 것부터).
    pub clips: Vec<Clip>,
    pub transform_clip: Option<TransformClip>,
    pub filter_clip: Option<FilterClip>,
    pub drag: Option<Drag>,
    /// 회전 손잡이를 잡았을 때의 (항목, 각도).
    pub rotate: Option<(i64, f32)>,
    pub view: ViewSpec,
    pub spacing: bool,
    /// 장면 모음을 불러온 횟수. 화면이 이 값이 바뀐 것을 보고 "없는 파일"을 확인한다.
    pub loads: u64,
}

/// 끌어 옮기는 동안 기억하는 것.
pub(crate) struct Drag {
    /// (항목, 끌기 시작할 때의 네모)
    items: Vec<(i64, Rect)>,
    /// 끄는 항목 전체를 감싸는 네모.
    union: Rect,
    /// 붙을 수 있는 다른 항목들의 네모.
    others: Vec<Rect>,
    /// 크기 다시 재기를 미뤄 둔 묶음들.
    groups: Vec<i64>,
}

/// 고르기의 결과.
#[derive(Serialize)]
pub struct PickDto {
    /// 마우스 아래에 있던 항목. 없으면 0.
    pub hit: i64,
    /// 대표로 고른 항목(손잡이가 붙는 것).
    pub primary: i64,
    pub ids: Vec<i64>,
    pub boxes: Vec<BoxDto>,
}

#[derive(Serialize)]
pub struct EditSnap {
    pub selection: Vec<i64>,
    pub loads: u64,
    /// 복사해 둔 항목 수.
    pub clips: usize,
    pub transform_clip: bool,
    pub filter_clip: bool,
    pub view: ViewSpec,
    pub spacing: bool,
}

#[derive(Serialize)]
pub struct ExistingDto {
    pub uuid: String,
    pub name: String,
    pub kind: String,
    /// 이미 지금 장면에 놓여 있는지.
    pub here: bool,
}

#[derive(Serialize)]
pub struct DeinterlaceDto {
    /// 디인터레이스를 쓸 수 있는 소스인지(카메라·미디어처럼 영상이 따로 들어오는 것만 된다).
    pub available: bool,
    pub mode: &'static str,
    pub order: &'static str,
}

#[derive(Serialize)]
pub struct ViewInfo {
    pub base: (u32, u32),
    pub output: (u32, u32),
}

const DEINTERLACE: [(&str, obs::obs_deinterlace_mode); 9] = [
    ("disable", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_DISABLE),
    ("discard", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_DISCARD),
    ("retro", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_RETRO),
    ("blend", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_BLEND),
    ("blend_2x", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_BLEND_2X),
    ("linear", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_LINEAR),
    ("linear_2x", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_LINEAR_2X),
    ("yadif", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_YADIF),
    ("yadif_2x", obs::obs_deinterlace_mode_OBS_DEINTERLACE_MODE_YADIF_2X),
];

unsafe extern "C" fn collect_source(param: *mut c_void, source: *mut obs::obs_source_t) -> bool {
    if let Some(source) = Source::from_borrowed(source) {
        (*(param as *mut Vec<Source>)).push(source);
    }
    true
}

/// 같은 장면에 번호가 같은 항목이 생겼으면 새 번호를 준다.
///
/// 항목 번호는 장면마다 따로 세는데, 묶음에 넣고 빼면 항목이 번호를 그대로 들고 다른 장면(묶음도 장면이다)
/// 으로 옮겨 간다. 묶음을 복제한 뒤에는 번호가 겹칠 수 있다.
unsafe fn fix_id(item: *mut obs::obs_sceneitem_t, siblings: &[*mut obs::obs_sceneitem_t]) {
    let own = obs::obs_sceneitem_get_id(item);
    let clash = siblings.iter().any(|&other| other != item && obs::obs_sceneitem_get_id(other) == own);
    if clash {
        let top = siblings.iter().map(|&other| obs::obs_sceneitem_get_id(other)).max().unwrap_or(0);
        // 장면이 다음에 줄 번호와도 겹치지 않게 넉넉히 띄운다.
        obs::obs_sceneitem_set_id(item, top + 100_000);
    }
}

/// 묶음에 막 넣은 항목을, 넣기 전에 화면에 보이던 자리·크기·회전 그대로 둔다.
///
/// `canvas` 는 넣기 전(장면에 바로 놓여 있을 때)의 값이다. libobs 32.1 의 `obs_sceneitem_group_add_item` 은
/// 자리를 묶음 안쪽 값으로 바꿔 주지 않아, 묶음이 놓인 만큼 항목이 밀려 보였다(실제로 겪었다). 그래서
/// 묶음의 지금 변환을 거꾸로 풀어 직접 맞춘다.
unsafe fn keep_place(group: *mut obs::obs_sceneitem_t, item: *mut obs::obs_sceneitem_t, canvas: &obs::obs_transform_info) {
    let mut outer = M4::default();
    obs::obs_sceneitem_get_draw_transform(group, outer.as_obs());
    let (px, py) = xy(&canvas.pos);
    let Some((x, y)) = outer.invert(px, py) else {
        return;
    };
    let (sx, sy) = (outer.x[0].hypot(outer.x[1]), outer.y[0].hypot(outer.y[1]));
    if sx < 1e-6 || sy < 1e-6 {
        return;
    }
    let (cx, cy) = xy(&canvas.scale);
    let mut info = info_of(item);
    info.pos = v2(x, y);
    info.rot = canvas.rot - outer.x[1].atan2(outer.x[0]).to_degrees();
    info.scale = v2(cx / sx, cy / sy);
    obs::obs_sceneitem_set_info2(item, &info);
}

impl Engine {
    /// 고른 항목들을 적어 둔다. 대표는 따로 `selected` 에 둔다.
    pub(crate) fn pick_many(&mut self, ids: Vec<i64>) {
        self.edits.scene = self.edit_scene().map_or(0, |s| s.ptr() as usize);
        self.edits.picked = ids;
    }

    /// 지금 고른 항목 전부. 하나만 골랐으면 그것 하나다.
    pub fn selection(&self) -> Vec<i64> {
        if self.selected == 0 {
            return Vec::new();
        }
        let Some(scene) = self.edit_scene() else {
            return Vec::new();
        };
        if self.edits.scene != scene.ptr() as usize || !self.edits.picked.contains(&self.selected) {
            return vec![self.selected];
        }
        self.edits
            .picked
            .iter()
            .copied()
            .filter(|&id| unsafe { !find_item(&scene, id).is_null() })
            .collect()
    }

    /// 지울 항목을 고른 것에서 뺀다. 묶음을 지우면 그 안에서 고른 것도 같이 뺀다.
    pub(crate) fn forget_selected(&mut self, id: i64) {
        let gone = |key: i64| key == id || split_key(key).0 == id;
        self.edits.picked.retain(|&key| !gone(key));
        if gone(self.selected) {
            self.selected = self.edits.picked.last().copied().unwrap_or(0);
        }
        self.sync_shared();
    }

    fn pick_dto(&self, hit: i64) -> PickDto {
        let ids = self.selection();
        let boxes = match self.edit_scene() {
            Some(scene) => ids
                .iter()
                .filter_map(|&id| unsafe {
                    let item = find_item(&scene, id);
                    (!item.is_null()).then(|| box_dto(&scene, item))
                })
                .collect(),
            None => Vec::new(),
        };
        PickDto { hit, primary: self.selected, ids, boxes }
    }

    /// 고른 항목들의 네모. 화면이 1초마다 다시 읽는다.
    pub fn selection_boxes(&self) -> PickDto {
        self.pick_dto(0)
    }

    /// 항목들을 고른다. `primary` 가 그 안에 없으면 마지막 것이 대표가 된다.
    pub fn select_items(&mut self, ids: &[i64], primary: i64) -> PickDto {
        let mut kept: Vec<i64> = Vec::new();
        if let Some(scene) = self.edit_scene() {
            for &id in ids {
                if !kept.contains(&id) && unsafe { !find_item(&scene, id).is_null() } {
                    kept.push(id);
                }
            }
        }
        self.selected = if kept.contains(&primary) { primary } else { kept.last().copied().unwrap_or(0) };
        self.pick_many(kept);
        self.sync_shared();
        self.pick_dto(0)
    }

    /// 캔버스 좌표 `(x, y)` 에 있는 맨 위 항목. 잠근 것과 숨긴 것은 건너뛴다.
    /// OBS 처럼 묶음은 통째로 잡힌다(묶음 안의 항목은 소스 목록에서 고른다).
    fn hit_test(&self, x: f32, y: f32) -> i64 {
        let Some(scene) = self.edit_scene() else {
            return 0;
        };
        items_of(&scene)
            .into_iter()
            .rev()
            .find(|&item| unsafe {
                if !obs::obs_sceneitem_visible(item) || obs::obs_sceneitem_locked(item) {
                    return false;
                }
                match canvas_box(&scene, item).invert(x, y) {
                    Some((u, v)) => (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v),
                    None => false,
                }
            })
            .map_or(0, |item| unsafe { obs::obs_sceneitem_get_id(item) })
    }

    /// `group` 묶음 안에서, 골라 둔(`picked`) 항목 가운데 `(x, y)` 에 놓인 것. 위에 있는 것부터 본다.
    fn picked_child_at(&self, group: i64, x: f32, y: f32, picked: &[i64]) -> Option<i64> {
        if group == 0 || !picked.iter().any(|&key| split_key(key).0 == group) {
            return None;
        }
        let scene = self.edit_scene()?;
        let holder = unsafe { find_item(&scene, group) };
        if holder.is_null() {
            return None;
        }
        group_items(holder).into_iter().rev().find_map(|child| unsafe {
            let key = child_key(group, obs::obs_sceneitem_get_id(child));
            if !picked.contains(&key) || !obs::obs_sceneitem_visible(child) || obs::obs_sceneitem_locked(child) {
                return None;
            }
            let (u, v) = canvas_box(&scene, child).invert(x, y)?;
            ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some(key)
        })
    }

    /// 미리보기를 눌렀을 때 고른다.
    ///
    /// `mode`: `replace` 는 누른 것 하나만 고른다(빈 곳이면 모두 푼다). `toggle` 은 누른 것을 더하거나
    /// 뺀다(Ctrl·Shift 누르고 누르기). `keep` 은 이미 고른 것을 눌렀으면 고른 것들을 그대로 두고 그것을
    /// 대표로 삼는다(여럿을 한꺼번에 끌려고 누를 때). `probe` 는 아무것도 바꾸지 않고 무엇이 있는지만 본다.
    pub fn pick_with(&mut self, x: f32, y: f32, mode: &str) -> PickDto {
        let mut hit = self.hit_test(x, y);
        let mut now = self.selection();
        // 미리보기를 누르면 묶음 안의 항목이 아니라 묶음이 잡힌다. 다만 목록에서 골라 둔 묶음 안 항목 위를
        // 눌러 끌 때는 그 항목을 그대로 끈다(OBS 와 같다).
        if mode == "keep" {
            if let Some(child) = self.picked_child_at(hit, x, y, &now) {
                hit = child;
            }
        }
        match mode {
            "probe" => return self.pick_dto(hit),
            "toggle" => {
                if hit != 0 {
                    if now.contains(&hit) {
                        now.retain(|&id| id != hit);
                        if self.selected == hit {
                            self.selected = now.last().copied().unwrap_or(0);
                        }
                    } else {
                        now.push(hit);
                        self.selected = hit;
                    }
                    self.pick_many(now);
                }
            }
            "keep" if hit != 0 && now.contains(&hit) => {
                self.selected = hit;
                self.pick_many(now);
            }
            _ => {
                self.selected = hit;
                self.pick_many(if hit != 0 { vec![hit] } else { Vec::new() });
            }
        }
        self.sync_shared();
        self.pick_dto(hit)
    }

    /// 끌어서 그린 네모에 걸친 항목을 모두 고른다. `base` 는 끌기 전에 이미 골라 둔 것(Ctrl·Shift 로 더할 때).
    pub fn select_band(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, base: &[i64]) -> PickDto {
        let band = Rect { l: x0.min(x1), t: y0.min(y1), r: x0.max(x1), b: y0.max(y1) };
        let mut ids: Vec<i64> = base.to_vec();
        if let Some(scene) = self.edit_scene() {
            for item in items_of(&scene) {
                unsafe {
                    if !obs::obs_sceneitem_visible(item) || obs::obs_sceneitem_locked(item) {
                        continue;
                    }
                    let own = rect_of(&scene, item);
                    if own.r - own.l < 1e-3 && own.b - own.t < 1e-3 {
                        continue;
                    }
                    let id = obs::obs_sceneitem_get_id(item);
                    // 돌려놓은 항목은 감싸는 네모가 아니라 제 모양으로 따진다(OBS 와 같다).
                    let m = canvas_box(&scene, item);
                    let quad = [m.apply(0.0, 0.0), m.apply(1.0, 0.0), m.apply(1.0, 1.0), m.apply(0.0, 1.0)];
                    if band.touches_quad(&quad) && !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
        self.shared.lock().band = Some([band.l, band.t, band.r, band.b]);
        let primary = ids.last().copied().unwrap_or(0);
        self.select_items(&ids, primary)
    }

    pub fn end_band(&mut self) {
        self.shared.lock().band = None;
    }

    /// 붙을 수 있는 다른 항목들의 네모: 보이는 것 가운데 `exclude` 에 없는 것.
    pub(crate) unsafe fn other_rects(&self, scene: &Source, exclude: &[i64]) -> Vec<Rect> {
        items_of(scene)
            .into_iter()
            .filter(|&item| obs::obs_sceneitem_visible(item) && !exclude.contains(&obs::obs_sceneitem_get_id(item)))
            .map(|item| rect_of(scene, item))
            .filter(|own| own.r - own.l > 1e-3 || own.b - own.t > 1e-3)
            .collect()
    }

    // ── 끌어 옮기기 ───────────────────────────────────────────────────

    /// 끌기를 시작한다. 잠근 항목은 빠진다. 묶음과 그 안의 항목을 같이 골랐으면 묶음만 옮긴다.
    pub fn drag_begin(&mut self, ids: &[i64]) -> anyhow::Result<()> {
        self.drag_end();
        let scene = self.edit_scene_or_err()?;
        let mut items: Vec<(i64, Rect)> = Vec::new();
        let mut groups: Vec<i64> = Vec::new();
        unsafe {
            for &id in ids {
                let (group, _) = split_key(id);
                if group != 0 && ids.contains(&group) {
                    continue;
                }
                let item = find_item(&scene, id);
                if item.is_null() || obs::obs_sceneitem_locked(item) || items.iter().any(|(k, _)| *k == id) {
                    continue;
                }
                items.push((id, rect_of(&scene, item)));
                if group != 0 && !groups.contains(&group) {
                    groups.push(group);
                }
            }
            if items.is_empty() {
                bail!("옮길 수 있는 소스가 없습니다(잠근 소스는 옮기지 않습니다).");
            }
            // 묶음 안의 항목을 끄는 동안에는 묶음이 크기를 다시 재지 않게 한다. 다시 재면 끄는 도중에
            // 묶음의 기준점이 움직여서 항목이 튄다(OBS 도 이렇게 미룬다).
            for &group in &groups {
                let holder = find_item(&scene, group);
                if !holder.is_null() {
                    obs::obs_sceneitem_defer_group_resize_begin(holder);
                }
            }
            let top: Vec<i64> = items.iter().map(|(id, _)| *id).collect();
            let others = self.other_rects(&scene, &top);
            let union = items.iter().skip(1).fold(items[0].1, |all, (_, own)| all.union(*own));
            self.edits.drag = Some(Drag { items, union, others, groups });
        }
        Ok(())
    }

    /// 끌기 시작한 자리에서 캔버스 좌표로 `(dx, dy)` 만큼 옮긴 곳에 놓는다. 전체를 감싸는 네모를 기준으로 붙인다.
    pub fn drag_move(&mut self, dx: f32, dy: f32, snap: &SnapOpts) -> anyhow::Result<PickDto> {
        if !dx.is_finite() || !dy.is_finite() {
            bail!("옮길 거리가 잘못되었습니다.");
        }
        let (cw, ch) = self.canvas_size(self.layout);
        let scene = self.edit_scene_or_err()?;
        let Some(drag) = &self.edits.drag else {
            bail!("끌고 있는 소스가 없습니다.");
        };
        let moved = Rect {
            l: drag.union.l + dx,
            t: drag.union.t + dy,
            r: drag.union.r + dx,
            b: drag.union.b + dy,
        };
        let found = geom::snap_move(moved, (cw as f32, ch as f32), &drag.others, snap);
        unsafe {
            for (id, start) in &drag.items {
                let item = find_item(&scene, *id);
                if item.is_null() {
                    continue;
                }
                let now = rect_of(&scene, item);
                shift_canvas(
                    &scene,
                    item,
                    start.l + dx + found.dx - now.l,
                    start.t + dy + found.dy - now.t,
                );
            }
        }
        self.shared.lock().guides = found.guides;
        Ok(self.pick_dto(0))
    }

    /// 끌기를 끝낸다. 맞춤선을 지우고 미뤄 둔 묶음 크기 재기를 푼다.
    pub fn drag_end(&mut self) {
        if let Some(drag) = self.edits.drag.take() {
            if let Some(scene) = self.edit_scene() {
                for group in drag.groups {
                    unsafe {
                        let holder = find_item(&scene, group);
                        if !holder.is_null() {
                            obs::obs_sceneitem_defer_group_resize_end(holder);
                        }
                    }
                }
            }
        }
        self.shared.lock().guides.clear();
    }

    /// 화살표 키로 옮기기: 고른 것 가운데 잠그지 않은 것을 모두 옮긴다.
    pub fn nudge_items(&mut self, ids: &[i64], dx: f32, dy: f32) -> anyhow::Result<PickDto> {
        let scene = self.edit_scene_or_err()?;
        unsafe {
            for &id in ids {
                let (group, _) = split_key(id);
                if group != 0 && ids.contains(&group) {
                    continue;
                }
                let item = find_item(&scene, id);
                if !item.is_null() && !obs::obs_sceneitem_locked(item) {
                    shift_canvas(&scene, item, dx, dy);
                }
            }
        }
        Ok(self.pick_dto(0))
    }

    // ── 회전 손잡이 ───────────────────────────────────────────────────

    pub fn rotate_begin(&mut self, id: i64) -> anyhow::Result<()> {
        let (_scene, item) = self.item(id)?;
        if unsafe { obs::obs_sceneitem_locked(item) } {
            bail!("잠근 소스는 돌릴 수 없습니다.");
        }
        self.edits.rotate = Some((id, unsafe { info_of(item).rot }));
        Ok(())
    }

    /// 회전 손잡이를 캔버스 좌표 `(px, py)` 로 끌었다. 네모의 가운데는 제자리에 둔다.
    /// `shift` 면 15도씩, 아니면 처음 각도와 45도 단위 근처에서 붙고, `ctrl` 이면 붙지 않는다.
    pub fn rotate_to(&mut self, id: i64, px: f32, py: f32, shift: bool, ctrl: bool) -> anyhow::Result<BoxDto> {
        let (scene, item) = self.item(id)?;
        unsafe {
            let mut info = info_of(item);
            let start = match self.edits.rotate {
                Some((held, start)) if held == id => start,
                _ => info.rot,
            };
            let centre = canvas_box(&scene, item).apply(0.5, 0.5);
            let mut angle = geom::pointer_angle(centre, (px, py));
            // 묶음 안의 항목은 묶음이 돌아간 만큼을 뺀다.
            if let Some(outer) = outer_of(&scene, item) {
                angle -= outer.x[1].atan2(outer.x[0]).to_degrees();
            }
            // 상하로 뒤집은 항목은 손잡이가 달린 "위쪽"이 화면 아래에 있다.
            if xy(&info.scale).1 < 0.0 {
                angle += 180.0;
            }
            info.rot = geom::snap_rotation(angle.rem_euclid(360.0), start, shift, ctrl);
            obs::obs_sceneitem_set_info2(item, &info);
            recentre(&scene, item, centre);
            Ok(box_dto(&scene, item))
        }
    }

    pub fn rotate_end(&mut self) {
        self.edits.rotate = None;
    }

    // ── 여럿에 한꺼번에 ───────────────────────────────────────────────

    /// 여럿을 지운다. 묶음과 그 안의 항목을 같이 골랐으면 묶음만 지우면 된다.
    pub fn remove_items(&mut self, ids: &[i64]) -> anyhow::Result<()> {
        let mut done = 0;
        let mut first_error = None;
        for &id in ids {
            let (group, _) = split_key(id);
            if group != 0 && ids.contains(&group) {
                continue;
            }
            match self.remove_item(id) {
                Ok(()) => done += 1,
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        match (done, first_error) {
            (0, Some(e)) => Err(e),
            (0, None) => bail!("지울 소스를 골라 주세요."),
            _ => Ok(()),
        }
    }

    /// 여럿의 순서를 바꾼다. 서로의 위아래는 그대로 둔다. `how`: up, down, top, bottom
    pub fn reorder_items(&mut self, ids: &[i64], how: &str) -> anyhow::Result<()> {
        let mut ordered = self.bottom_first(ids);
        // 위로 한 칸은 위에 있는 것부터, 맨 아래로는 위에 있는 것부터 옮겨야 서로를 넘지 않는다.
        if matches!(how, "up" | "bottom") {
            ordered.reverse();
        }
        if ordered.is_empty() {
            bail!("순서를 바꿀 소스를 골라 주세요.");
        }
        for id in ordered {
            self.reorder_item(id, how)?;
        }
        Ok(())
    }

    /// 목록에서 끌어다 놓은 자리로 옮긴다. `index` 는 위에서부터 센 자리(같은 장면·같은 묶음 안에서).
    pub fn set_item_index(&mut self, id: i64, index: usize) -> anyhow::Result<()> {
        let (scene, item) = self.item(id)?;
        let (group, _) = split_key(id);
        let count = unsafe {
            if group == 0 {
                items_of(&scene).len()
            } else {
                group_items(find_item(&scene, group)).len()
            }
        };
        if count == 0 {
            return Ok(());
        }
        let from_bottom = (count - 1).saturating_sub(index.min(count - 1));
        unsafe { obs::obs_sceneitem_set_order_position(item, from_bottom as i32) };
        Ok(())
    }

    /// 장면 목록에서 `from` 번을 `to` 번 자리로 옮긴다.
    pub fn move_scene_to(&mut self, from: usize, to: usize) -> anyhow::Result<()> {
        self.scene_at(from)?;
        let to = to.min(self.scenes.len() - 1);
        if from == to {
            return Ok(());
        }
        let follow = |value: usize| -> usize {
            if value == from {
                to
            } else if from < to && value > from && value <= to {
                value - 1
            } else if to < from && value >= to && value < from {
                value + 1
            } else {
                value
            }
        };
        let scene = self.scenes.remove(from);
        self.scenes.insert(to, scene);
        self.current = follow(self.current);
        self.program = self.program.map(follow);
        Ok(())
    }

    pub fn scene_uuid(&self, idx: usize) -> anyhow::Result<String> {
        Ok(self.scene_at(idx)?.uuid())
    }

    // ── 묶음 ──────────────────────────────────────────────────────────

    /// 항목들을 이미 있는 묶음에 넣는다. 다른 묶음에 든 항목은 그 묶음에서 꺼내 넣는다(OBS 와 같다).
    pub fn group_add(&mut self, group: i64, ids: &[i64]) -> anyhow::Result<()> {
        let (scene, holder) = self.item(group)?;
        if split_key(group).0 != 0 || !unsafe { obs::obs_sceneitem_is_group(holder) } {
            bail!("묶음이 아닙니다.");
        }
        let ordered = self.bottom_first(ids);
        self.selected = 0;
        self.edits.picked.clear();
        self.sync_shared();
        let mut moved = Vec::new();
        unsafe {
            for id in ordered {
                let from = split_key(id).0;
                if id == group || from == group {
                    continue;
                }
                let item = find_item(&scene, id);
                if item.is_null() || obs::obs_sceneitem_is_group(item) {
                    continue;
                }
                if from != 0 {
                    // 먼저 장면으로 꺼낸다. 화면에 보이는 자리는 libobs 가 지켜 준다.
                    let old = find_item(&scene, from);
                    if old.is_null() {
                        continue;
                    }
                    obs::obs_sceneitem_group_remove_item(old, item);
                    fix_id(item, &items_of(&scene));
                }
                let before = info_of(item);
                obs::obs_sceneitem_group_add_item(holder, item);
                keep_place(holder, item, &before);
                fix_id(item, &group_items(holder));
                moved.push(child_key(group, obs::obs_sceneitem_get_id(item)));
            }
        }
        if moved.is_empty() {
            bail!("묶음에 넣을 소스를 골라 주세요(묶음 안에 묶음은 넣을 수 없습니다).");
        }
        self.selected = *moved.last().unwrap_or(&0);
        self.pick_many(moved);
        self.sync_shared();
        Ok(())
    }

    /// 묶음 안의 항목들을 묶음 밖(장면)으로 꺼낸다. 화면에 보이는 자리는 그대로다.
    pub fn group_remove(&mut self, keys: &[i64]) -> anyhow::Result<()> {
        let scene = self.edit_scene_or_err()?;
        self.selected = 0;
        self.edits.picked.clear();
        self.sync_shared();
        let mut moved = Vec::new();
        unsafe {
            for &key in keys {
                let (group, _) = split_key(key);
                if group == 0 {
                    continue;
                }
                let holder = find_item(&scene, group);
                let item = find_item(&scene, key);
                if holder.is_null() || item.is_null() {
                    continue;
                }
                obs::obs_sceneitem_group_remove_item(holder, item);
                fix_id(item, &items_of(&scene));
                moved.push(obs::obs_sceneitem_get_id(item));
            }
        }
        if moved.is_empty() {
            bail!("묶음에서 꺼낼 소스를 골라 주세요.");
        }
        self.selected = *moved.last().unwrap_or(&0);
        self.pick_many(moved);
        self.sync_shared();
        Ok(())
    }

    /// 묶음을 목록에서 접거나 편다. OBS 와 같은 자리(항목의 개인 설정 `collapsed`)에 적어 둔다.
    pub fn set_group_collapsed(&mut self, id: i64, on: bool) -> anyhow::Result<()> {
        let (_scene, item) = self.item(id)?;
        let private = unsafe { Data::from_owned(obs::obs_sceneitem_get_private_settings(item)) }
            .ok_or_else(|| anyhow!("항목의 설정을 읽지 못했습니다."))?;
        private.set_bool("collapsed", on);
        Ok(())
    }

    /// 목록의 색 표시. `preset`: 0 없음, 1 직접 고른 색(`color` = `#aarrggbb`), 2~9 미리 정한 색 1~8.
    pub fn set_item_color(&mut self, ids: &[i64], preset: i64, color: &str) -> anyhow::Result<()> {
        if !(0..=9).contains(&preset) {
            bail!("색 표시 값이 잘못되었습니다.");
        }
        for &id in ids {
            let (_scene, item) = self.item(id)?;
            let private = unsafe { Data::from_owned(obs::obs_sceneitem_get_private_settings(item)) }
                .ok_or_else(|| anyhow!("항목의 설정을 읽지 못했습니다."))?;
            private.set_int("color-preset", preset);
            private.set_str("color", if preset == 1 { color } else { "" });
        }
        Ok(())
    }

    // ── 이미 있는 소스 넣기 ───────────────────────────────────────────

    /// 다른 장면에서 만들어 둔 소스들. 고르면 같은 소스를 이 장면에도 놓는다(설정을 같이 쓴다).
    pub fn existing_sources(&self) -> Vec<ExistingDto> {
        let mut found: Vec<Source> = Vec::new();
        unsafe { obs::obs_enum_sources(Some(collect_source), &mut found as *mut Vec<Source> as *mut c_void) };
        let here: Vec<*mut obs::obs_source_t> = match self.edit_scene() {
            Some(scene) => items_of(&scene)
                .into_iter()
                .flat_map(|item| {
                    let mut all = vec![item];
                    all.extend(group_items(item));
                    all
                })
                .map(|item| unsafe { obs::obs_sceneitem_get_source(item) })
                .collect(),
            None => Vec::new(),
        };
        let mut out: Vec<ExistingDto> = found
            .iter()
            .filter(|source| unsafe { !obs::obs_source_is_hidden(source.ptr()) })
            .filter(|source| !matches!(source.id().as_str(), "scene" | "group"))
            .map(|source| ExistingDto {
                uuid: source.uuid(),
                name: source.name(),
                kind: source.kind(),
                here: here.contains(&source.ptr()),
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// 이미 있는 소스를 지금 장면에 놓는다. 세로 화면이 켜져 있으면 새 소스를 넣을 때처럼 세로 짝에도 놓는다.
    pub fn add_existing(&mut self, uuid: &str) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        if matches!(source.id().as_str(), "scene" | "group") {
            bail!("장면과 묶음은 이 방법으로 넣을 수 없습니다.");
        }
        let main = self.scene_at(self.current)?.clone();
        let kind = source.kind();
        let vertical = match self.vertical.is_some() {
            true => self.vertical_scene(self.current),
            false => None,
        };
        let mut selected = 0;
        unsafe {
            let item = obs::obs_scene_add(obs::obs_scene_from_source(main.ptr()), source.ptr());
            if item.is_null() {
                bail!("소스를 장면에 넣지 못했습니다.");
            }
            place(item, &kind, Layout::Main, self.canvas_size(Layout::Main));
            if self.layout == Layout::Main {
                selected = obs::obs_sceneitem_get_id(item);
            }
            if let Some(scene) = &vertical {
                let item = obs::obs_scene_add(obs::obs_scene_from_source(scene.ptr()), source.ptr());
                if !item.is_null() {
                    place(item, &kind, Layout::Vertical, self.canvas_size(Layout::Vertical));
                    if self.layout == Layout::Vertical {
                        selected = obs::obs_sceneitem_get_id(item);
                    }
                }
            }
        }
        self.selected = if source.has_video() { selected } else { 0 };
        self.pick_many(if self.selected != 0 { vec![self.selected] } else { Vec::new() });
        self.sync_shared();
        Ok(())
    }

    // ── 디인터레이스 ──────────────────────────────────────────────────

    pub fn source_deinterlace(&self, uuid: &str) -> anyhow::Result<DeinterlaceDto> {
        let source = source_by_uuid(uuid)?;
        unsafe {
            let mode = obs::obs_source_get_deinterlace_mode(source.ptr());
            let order = obs::obs_source_get_deinterlace_field_order(source.ptr());
            Ok(DeinterlaceDto {
                available: source.flags() & obs::OBS_SOURCE_ASYNC != 0,
                mode: DEINTERLACE.iter().find(|(_, m)| *m == mode).map_or("disable", |(name, _)| name),
                order: if order == obs::obs_deinterlace_field_order_OBS_DEINTERLACE_FIELD_ORDER_BOTTOM {
                    "bottom"
                } else {
                    "top"
                },
            })
        }
    }

    pub fn set_source_deinterlace(&mut self, uuid: &str, mode: &str, order: &str) -> anyhow::Result<DeinterlaceDto> {
        let source = source_by_uuid(uuid)?;
        let value = DEINTERLACE
            .iter()
            .find(|(name, _)| *name == mode)
            .map(|(_, m)| *m)
            .ok_or_else(|| anyhow!("디인터레이스 방식을 알 수 없습니다."))?;
        unsafe {
            obs::obs_source_set_deinterlace_mode(source.ptr(), value);
            obs::obs_source_set_deinterlace_field_order(
                source.ptr(),
                if order == "bottom" {
                    obs::obs_deinterlace_field_order_OBS_DEINTERLACE_FIELD_ORDER_BOTTOM
                } else {
                    obs::obs_deinterlace_field_order_OBS_DEINTERLACE_FIELD_ORDER_TOP
                },
            );
        }
        self.source_deinterlace(uuid)
    }

    // ── 나타나기·사라지기 효과의 세부 설정 ────────────────────────────

    fn item_transition(&self, id: i64, show: bool) -> anyhow::Result<Source> {
        let (_scene, item) = self.item(id)?;
        unsafe { Source::from_borrowed(obs::obs_sceneitem_get_transition(item, show)) }
            .ok_or_else(|| anyhow!("효과를 먼저 골라 주세요."))
    }

    pub fn item_transition_props(&self, id: i64, show: bool) -> anyhow::Result<props::PropsDto> {
        Ok(props::describe(&self.item_transition(id, show)?))
    }

    pub fn update_item_transition(&mut self, id: i64, show: bool, patch: &Value) -> anyhow::Result<props::PropsDto> {
        let transition = self.item_transition(id, show)?;
        props::apply(&transition, patch)?;
        Ok(props::describe(&transition))
    }

    // ── 미리보기 보기 방식 ────────────────────────────────────────────

    /// 미리보기의 확대·이동 상태를 바꾼다. 화면(JS)이 같은 식으로 마우스 좌표를 바꾼다.
    pub fn set_view(&mut self, spec: ViewSpec) {
        let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
        self.edits.view = ViewSpec {
            fixed: spec.fixed,
            zoom: if spec.zoom.is_finite() { spec.zoom.clamp(geom::ZOOM_MIN, geom::ZOOM_MAX) } else { 1.0 },
            sx: clean(spec.sx),
            sy: clean(spec.sy),
        };
        self.sync_shared();
    }

    /// 고른 항목과 화면 가장자리 사이의 거리를 보여 줄지.
    pub fn set_spacing(&mut self, on: bool) {
        self.edits.spacing = on;
        self.sync_shared();
    }

    /// 미리보기의 테두리 색을 바꾼다: 고른 항목, 자른 쪽, 마우스를 올린 항목. 값은 `#RRGGBB`.
    pub fn set_preview_colors(&mut self, select: &str, crop: &str, hover: &str) -> anyhow::Result<()> {
        let read = |hex: &str| {
            crate::preview::parse_color(hex).ok_or_else(|| anyhow!("색은 #RRGGBB 꼴로 넣어 주세요: {hex}"))
        };
        let (select, crop, hover) = (read(select)?, read(crop)?, read(hover)?);
        let mut state = self.shared.lock();
        state.select_color = select;
        state.crop_color = crop;
        state.hover_color = hover;
        Ok(())
    }

    /// 마우스가 캔버스 좌표 `(x, y)` 에 있다. 그 아래의 항목에 테두리를 보여 주고 그 번호를 돌려준다.
    pub fn hover_at(&mut self, x: f32, y: f32) -> i64 {
        let hit = self.hit_test(x, y);
        self.shared.lock().hover = hit;
        hit
    }

    /// 목록의 줄에 마우스를 올렸을 때처럼 항목을 바로 가리킨다. 0 이면 지운다.
    pub fn set_hover(&mut self, id: i64) {
        self.shared.lock().hover = id;
    }

    /// 지금 보고 있는 화면의 캔버스 크기와 출력 크기. "출력 크기로 보기"의 배율을 구할 때 쓴다.
    pub fn view_info(&self) -> ViewInfo {
        let (bw, bh) = self.canvas_size(self.layout);
        let mut ovi: obs::obs_video_info = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            match (self.layout, &self.vertical) {
                (Layout::Vertical, Some(v)) => obs::obs_canvas_get_video_info(v.canvas, &mut ovi),
                _ => obs::obs_get_video_info(&mut ovi),
            }
        };
        let output = if ok && ovi.output_width > 0 { (ovi.output_width, ovi.output_height) } else { (bw, bh) };
        ViewInfo { base: (bw, bh), output }
    }

    pub(crate) fn edit_snap(&self) -> EditSnap {
        EditSnap {
            selection: self.selection(),
            loads: self.edits.loads,
            clips: self.edits.clips.len() + usize::from(self.clipboard.is_some()),
            transform_clip: self.edits.transform_clip.is_some(),
            filter_clip: self.edits.filter_clip.is_some(),
            view: self.edits.view,
            spacing: self.edits.spacing,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::items::{child_key, split_key};

    #[test]
    fn child_keys_round_trip() {
        assert_eq!(split_key(7), (0, 7));
        let key = child_key(3, 12);
        assert_eq!(split_key(key), (3, 12));
        // 화면(JS)의 숫자로도 정확히 오가야 한다.
        assert!(key < (1i64 << 53));
        assert_eq!(split_key(child_key(100_123, 200_456)), (100_123, 200_456));
    }
}
