//! 장면에 놓인 소스(항목)와 그 위치·크기, 필터.

use std::ffi::c_void;

use anyhow::{anyhow, bail};
use serde::Serialize;
use serde_json::Value;

use crate::raw::{cs, enum_ids, obs, v2, xy, Data, Source, M4};
use crate::{display_name, latest_input_id, props, unique_name, Engine, KindDto, Layout, SOURCE_KINDS};

#[derive(Serialize)]
pub struct ItemDto {
    pub id: i64,
    pub name: String,
    pub uuid: String,
    pub kind: String,
    pub visible: bool,
    pub locked: bool,
    pub video: bool,
    pub audio: bool,
    /// 여러 소스를 한데 묶은 것인지.
    pub group: bool,
    /// 묶음 안에 든 것들. 위에 그려지는 것부터.
    pub children: Vec<ChildDto>,
    /// 아래 화면과 섞는 방식(normal, additive, ...).
    pub blend: String,
}

#[derive(Serialize)]
pub struct ChildDto {
    pub id: i64,
    pub name: String,
    pub uuid: String,
    pub kind: String,
    pub visible: bool,
}

/// 묶음 안에 든 항목들. 맨 아래 것부터 나온다.
pub(crate) fn group_items(group: *mut obs::obs_sceneitem_t) -> Vec<*mut obs::obs_sceneitem_t> {
    let mut out: Vec<*mut obs::obs_sceneitem_t> = Vec::new();
    unsafe {
        if obs::obs_sceneitem_is_group(group) {
            obs::obs_sceneitem_group_enum_items(
                group,
                Some(collect_item),
                &mut out as *mut Vec<_> as *mut c_void,
            );
        }
    }
    out
}

/// 항목이 화면에서 차지하는 네모. 꼭짓점은 캔버스 좌표로 왼쪽 위부터 시계 방향이다.
#[derive(Serialize)]
pub struct BoxDto {
    pub id: i64,
    pub corners: [[f32; 2]; 4],
    pub locked: bool,
}

#[derive(Serialize)]
pub struct FilterDto {
    pub uuid: String,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
}

/// 추가하면 화면에 꽉 맞춰 놓는 종류. 나머지는 제 크기대로 놓는다.
pub(crate) const FIT_KINDS: [&str; 6] = [
    "monitor_capture",
    "window_capture",
    "game_capture",
    "dshow_input",
    "browser_source",
    "ffmpeg_source",
];

pub(crate) const ALIGN_TOP_LEFT: u32 = obs::OBS_ALIGN_LEFT | obs::OBS_ALIGN_TOP;

unsafe extern "C" fn collect_item(
    _scene: *mut obs::obs_scene_t,
    item: *mut obs::obs_sceneitem_t,
    param: *mut c_void,
) -> bool {
    (*(param as *mut Vec<*mut obs::obs_sceneitem_t>)).push(item);
    true
}

/// 장면의 항목들. 맨 아래 것부터 나온다. 포인터는 장면을 건드리기 전까지만 쓴다.
pub(crate) fn items_of(scene: &Source) -> Vec<*mut obs::obs_sceneitem_t> {
    let mut out: Vec<*mut obs::obs_sceneitem_t> = Vec::new();
    unsafe {
        let scene = obs::obs_scene_from_source(scene.ptr());
        if !scene.is_null() {
            obs::obs_scene_enum_items(
                scene,
                Some(collect_item),
                &mut out as *mut Vec<_> as *mut c_void,
            );
        }
    }
    out
}

pub(crate) unsafe fn info_of(item: *mut obs::obs_sceneitem_t) -> obs::obs_transform_info {
    let mut info: obs::obs_transform_info = std::mem::zeroed();
    obs::obs_sceneitem_get_info2(item, &mut info);
    info
}

pub(crate) unsafe fn box_of(item: *mut obs::obs_sceneitem_t) -> M4 {
    let mut m = M4::default();
    obs::obs_sceneitem_get_box_transform(item, m.as_obs());
    m
}

/// 정렬 값에서 기준점이 네모의 어디쯤인지(0=왼쪽·위, 0.5=가운데, 1=오른쪽·아래).
pub(crate) fn align_frac(alignment: u32) -> (f32, f32) {
    let x = if alignment & obs::OBS_ALIGN_LEFT != 0 {
        0.0
    } else if alignment & obs::OBS_ALIGN_RIGHT != 0 {
        1.0
    } else {
        0.5
    };
    let y = if alignment & obs::OBS_ALIGN_TOP != 0 {
        0.0
    } else if alignment & obs::OBS_ALIGN_BOTTOM != 0 {
        1.0
    } else {
        0.5
    };
    (x, y)
}

/// 새 항목을 처음 놓는 자리.
pub(crate) unsafe fn place(
    item: *mut obs::obs_sceneitem_t,
    kind: &str,
    layout: Layout,
    canvas: (u32, u32),
) {
    let mut info = info_of(item);
    info.rot = 0.0;
    info.scale = v2(1.0, 1.0);
    info.alignment = ALIGN_TOP_LEFT;
    if FIT_KINDS.contains(&kind) {
        info.pos = v2(0.0, 0.0);
        // 세로 화면에서는 캡처 화면을 꽉 채운다(양옆이 잘린다). 브라우저는 잘리면 안 되니 안쪽에 맞춘다.
        info.bounds_type = if layout == Layout::Vertical && kind != "browser_source" {
            obs::obs_bounds_type_OBS_BOUNDS_SCALE_OUTER
        } else {
            obs::obs_bounds_type_OBS_BOUNDS_SCALE_INNER
        };
        info.bounds_alignment = obs::OBS_ALIGN_CENTER;
        info.bounds = v2(canvas.0 as f32, canvas.1 as f32);
    } else {
        info.pos = v2(40.0, 40.0);
        info.bounds_type = obs::obs_bounds_type_OBS_BOUNDS_NONE;
    }
    obs::obs_sceneitem_set_info2(item, &info);
}

pub(crate) unsafe fn box_dto(item: *mut obs::obs_sceneitem_t) -> BoxDto {
    let m = box_of(item);
    let corner = |x, y| {
        let (cx, cy) = m.apply(x, y);
        [cx, cy]
    };
    BoxDto {
        id: obs::obs_sceneitem_get_id(item),
        corners: [
            corner(0.0, 0.0),
            corner(1.0, 0.0),
            corner(1.0, 1.0),
            corner(0.0, 1.0),
        ],
        locked: obs::obs_sceneitem_locked(item),
    }
}

/// 네모의 가운데가 `target` 에 오도록 옮긴다.
pub(crate) unsafe fn recentre(item: *mut obs::obs_sceneitem_t, target: (f32, f32)) {
    let centre = box_of(item).apply(0.5, 0.5);
    let mut info = info_of(item);
    let (px, py) = xy(&info.pos);
    info.pos = v2(px + target.0 - centre.0, py + target.1 - centre.1);
    obs::obs_sceneitem_set_info2(item, &info);
}

unsafe extern "C" fn collect_filter(
    _parent: *mut obs::obs_source_t,
    child: *mut obs::obs_source_t,
    param: *mut c_void,
) {
    if let Some(source) = Source::from_borrowed(child) {
        (*(param as *mut Vec<Source>)).push(source);
    }
}

fn filters_of(source: &Source) -> Vec<Source> {
    let mut out: Vec<Source> = Vec::new();
    unsafe {
        obs::obs_source_enum_filters(
            source.ptr(),
            Some(collect_filter),
            &mut out as *mut Vec<_> as *mut c_void,
        );
    }
    out
}

impl Engine {
    pub(crate) fn edit_scene_or_err(&self) -> anyhow::Result<Source> {
        self.edit_scene()
            .ok_or_else(|| anyhow!("편집할 장면이 없습니다."))
    }

    /// 편집 중인 장면에서 항목을 찾는다. 돌려준 장면을 들고 있는 동안 포인터가 유효하다.
    pub(crate) fn item(&self, id: i64) -> anyhow::Result<(Source, *mut obs::obs_sceneitem_t)> {
        let scene = self.edit_scene_or_err()?;
        let item = unsafe {
            let ptr = obs::obs_scene_from_source(scene.ptr());
            if ptr.is_null() {
                std::ptr::null_mut()
            } else {
                obs::obs_scene_find_sceneitem_by_id(ptr, id)
            }
        };
        if item.is_null() {
            bail!("그 소스는 이 장면에 없습니다.");
        }
        Ok((scene, item))
    }

    /// 편집 중인 장면의 항목 목록. 화면에서 맨 위에 그려지는 것부터 나온다.
    pub fn items(&self) -> Vec<ItemDto> {
        let Some(scene) = self.edit_scene() else {
            return Vec::new();
        };
        let mut out: Vec<ItemDto> = items_of(&scene)
            .into_iter()
            .filter_map(|item| unsafe {
                let source = Source::from_borrowed(obs::obs_sceneitem_get_source(item))?;
                let mut children: Vec<ChildDto> = group_items(item)
                    .into_iter()
                    .filter_map(|child| {
                        let source = Source::from_borrowed(obs::obs_sceneitem_get_source(child))?;
                        Some(ChildDto {
                            id: obs::obs_sceneitem_get_id(child),
                            name: source.name(),
                            uuid: source.uuid(),
                            kind: source.kind(),
                            visible: obs::obs_sceneitem_visible(child),
                        })
                    })
                    .collect();
                children.reverse();
                Some(ItemDto {
                    id: obs::obs_sceneitem_get_id(item),
                    name: source.name(),
                    uuid: source.uuid(),
                    kind: source.kind(),
                    visible: obs::obs_sceneitem_visible(item),
                    locked: obs::obs_sceneitem_locked(item),
                    video: source.has_video(),
                    audio: source.has_audio(),
                    group: obs::obs_sceneitem_is_group(item),
                    children,
                    blend: crate::edit::blend_name(obs::obs_sceneitem_get_blending_mode(item)).to_string(),
                })
            })
            .collect();
        out.reverse();
        out
    }

    /// 새 소스를 만들어 지금 장면에 놓는다. 세로 화면이 켜져 있으면 세로 짝에도 놓는다.
    /// 만든 소스의 uuid 를 돌려준다.
    pub fn add_source(
        &mut self,
        kind: &str,
        name: &str,
        settings: Option<&Value>,
    ) -> anyhow::Result<String> {
        let id =
            latest_input_id(kind).ok_or_else(|| anyhow!("'{kind}' 종류의 소스를 쓸 수 없습니다."))?;
        let main = self.scene_at(self.current)?.clone();
        let fallback = SOURCE_KINDS
            .iter()
            .find(|(k, _, _)| *k == kind)
            .map_or_else(|| display_name(&id), |(_, name, _)| (*name).to_string());
        let name = unique_name(if name.trim().is_empty() { &fallback } else { name });
        let data = match settings {
            Some(value) => {
                Some(Data::from_value(value).ok_or_else(|| anyhow!("설정 값을 읽지 못했습니다."))?)
            }
            None => None,
        };
        let source = Source::create(&id, &name, data.as_ref())
            .ok_or_else(|| anyhow!("소스를 만들지 못했습니다."))?;
        if settings.is_none() {
            // 장치를 고르지 않으면 아무것도 안 나오는 종류는 첫 장치를 골라 둔다.
            let device = match kind {
                "monitor_capture" => Some("monitor_id"),
                "dshow_input" => Some("video_device_id"),
                _ => None,
            };
            if let Some(key) = device {
                if let Some(value) = props::first_choice(&source, key, &["DUMMY"]) {
                    let patch = Data::new();
                    patch.set_str(key, &value);
                    source.update(&patch);
                }
            }
        }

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
            place(item, kind, Layout::Main, self.canvas_size(Layout::Main));
            if self.layout == Layout::Main {
                selected = obs::obs_sceneitem_get_id(item);
            }
            if let Some(scene) = &vertical {
                let item = obs::obs_scene_add(obs::obs_scene_from_source(scene.ptr()), source.ptr());
                if !item.is_null() {
                    place(item, kind, Layout::Vertical, self.canvas_size(Layout::Vertical));
                    if self.layout == Layout::Vertical {
                        selected = obs::obs_sceneitem_get_id(item);
                    }
                }
            }
        }
        self.selected = if source.has_video() { selected } else { 0 };
        self.sync_shared();
        Ok(source.uuid())
    }

    pub fn remove_item(&mut self, id: i64) -> anyhow::Result<()> {
        // 그리기 콜백이 이 항목을 더 찾지 않게 먼저 고른 것을 푼다.
        if self.selected == id {
            self.selected = 0;
            self.sync_shared();
        }
        let (_scene, item) = self.item(id)?;
        unsafe {
            // 가로 화면에서 지우면 세로 짝에서도 같이 지운다. 남겨 두면 어디에도 안 보이는데
            // 소스만 살아서 믹서에 남는다. 세로 화면에서 지울 때는 세로에서만 뺀다.
            if self.layout == Layout::Main {
                if let Some(pair) = self.vertical_scene(self.current) {
                    let source = obs::obs_sceneitem_get_source(item);
                    // 장면 안에 넣은 장면은 세로 짝에 그 장면의 세로 짝으로 들어가 있다.
                    let twin = self
                        .scenes
                        .iter()
                        .position(|s| s.ptr() == source)
                        .and_then(|idx| self.vertical_scene(idx));
                    for other in items_of(&pair) {
                        let theirs = obs::obs_sceneitem_get_source(other);
                        if theirs == source || twin.as_ref().is_some_and(|t| t.ptr() == theirs) {
                            obs::obs_sceneitem_remove(other);
                        }
                    }
                }
            }
            obs::obs_sceneitem_remove(item);
        }
        Ok(())
    }

    /// `how`: up, down, top, bottom
    pub fn reorder_item(&mut self, id: i64, how: &str) -> anyhow::Result<()> {
        let movement = match how {
            "up" => obs::obs_order_movement_OBS_ORDER_MOVE_UP,
            "down" => obs::obs_order_movement_OBS_ORDER_MOVE_DOWN,
            "top" => obs::obs_order_movement_OBS_ORDER_MOVE_TOP,
            "bottom" => obs::obs_order_movement_OBS_ORDER_MOVE_BOTTOM,
            _ => bail!("순서를 바꾸는 방법을 알 수 없습니다."),
        };
        let (_scene, item) = self.item(id)?;
        unsafe { obs::obs_sceneitem_set_order(item, movement) };
        Ok(())
    }

    pub fn set_item_visible(&mut self, id: i64, on: bool) -> anyhow::Result<()> {
        let (_scene, item) = self.item(id)?;
        unsafe { obs::obs_sceneitem_set_visible(item, on) };
        Ok(())
    }

    pub fn set_item_locked(&mut self, id: i64, on: bool) -> anyhow::Result<()> {
        let (_scene, item) = self.item(id)?;
        unsafe { obs::obs_sceneitem_set_locked(item, on) };
        Ok(())
    }

    pub fn rename_source(&mut self, uuid: &str, name: &str) -> anyhow::Result<()> {
        let name = name.trim();
        if name.is_empty() {
            bail!("이름을 넣어 주세요.");
        }
        let source = source_by_uuid(uuid)?;
        if source.name() == name {
            return Ok(());
        }
        if Source::by_name(name).is_some() {
            bail!("'{name}' 이름은 이미 쓰고 있습니다.");
        }
        source.set_name(name);
        Ok(())
    }

    /// 항목을 고른다. 0 이면 고른 것을 푼다.
    pub fn select_item(&mut self, id: i64) -> Option<BoxDto> {
        let found = if id == 0 { None } else { self.item(id).ok() };
        self.selected = if found.is_some() { id } else { 0 };
        self.sync_shared();
        found.map(|(_scene, item)| unsafe { box_dto(item) })
    }

    /// 캔버스 좌표 `(x, y)` 에 있는 맨 위 항목을 고른다. 잠근 것과 숨긴 것은 건너뛴다.
    pub fn pick(&mut self, x: f32, y: f32) -> Option<BoxDto> {
        let scene = self.edit_scene()?;
        let hit = items_of(&scene).into_iter().rev().find(|&item| unsafe {
            if !obs::obs_sceneitem_visible(item) || obs::obs_sceneitem_locked(item) {
                return false;
            }
            match box_of(item).invert(x, y) {
                Some((u, v)) => (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v),
                None => false,
            }
        });
        self.selected = hit.map_or(0, |item| unsafe { obs::obs_sceneitem_get_id(item) });
        self.sync_shared();
        hit.map(|item| unsafe { box_dto(item) })
    }

    pub fn item_box(&self, id: i64) -> anyhow::Result<BoxDto> {
        let (_scene, item) = self.item(id)?;
        Ok(unsafe { box_dto(item) })
    }

    /// 캔버스 좌표로 `(dx, dy)` 만큼 옮긴다.
    pub fn move_item(&mut self, id: i64, dx: f32, dy: f32) -> anyhow::Result<BoxDto> {
        let (_scene, item) = self.item(id)?;
        unsafe {
            let mut info = info_of(item);
            let (px, py) = xy(&info.pos);
            info.pos = v2(px + dx, py + dy);
            obs::obs_sceneitem_set_info2(item, &info);
            Ok(box_dto(item))
        }
    }

    /// 손잡이 `(hx, hy)`(네모 안의 0, 0.5, 1 좌표)를 캔버스 좌표 `(px, py)` 로 끌어 크기를 바꾼다.
    /// 맞은편은 제자리에 둔다. 모서리 손잡이는 `free` 가 아니면 비율을 지킨다.
    pub fn resize_item(
        &mut self,
        id: i64,
        hx: f32,
        hy: f32,
        px: f32,
        py: f32,
        free: bool,
    ) -> anyhow::Result<BoxDto> {
        let (_scene, item) = self.item(id)?;
        unsafe {
            let m = box_of(item);
            let (ax, ay) = (1.0 - hx, 1.0 - hy);
            let anchor = m.apply(ax, ay);
            let origin = m.apply(0.0, 0.0);
            let right = m.apply(1.0, 0.0);
            let down = m.apply(0.0, 1.0);
            let (mut ux, mut uy) = (right.0 - origin.0, right.1 - origin.1);
            let (mut vx, mut vy) = (down.0 - origin.0, down.1 - origin.1);
            let w0 = ux.hypot(uy);
            let h0 = vx.hypot(vy);
            if w0 < 1e-3 || h0 < 1e-3 {
                return Ok(box_dto(item));
            }
            ux /= w0;
            uy /= w0;
            vx /= h0;
            vy /= h0;
            let (dx, dy) = (px - anchor.0, py - anchor.1);
            let (sx, sy) = (hx - ax, hy - ay);
            let mut w1 = if sx != 0.0 { (dx * ux + dy * uy) * sx } else { w0 };
            let mut h1 = if sy != 0.0 { (dx * vx + dy * vy) * sy } else { h0 };
            w1 = w1.max(8.0);
            h1 = h1.max(8.0);
            if sx != 0.0 && sy != 0.0 && !free {
                let factor = (w1 / w0).max(h1 / h0);
                w1 = w0 * factor;
                h1 = h0 * factor;
            }

            let mut info = info_of(item);
            let (rx, ry) = (w1 / w0, h1 / h0);
            if info.bounds_type == obs::obs_bounds_type_OBS_BOUNDS_NONE {
                let (scale_x, scale_y) = xy(&info.scale);
                info.scale = v2(scale_x * rx, scale_y * ry);
            } else {
                let (bx, by) = xy(&info.bounds);
                info.bounds = v2(bx * rx, by * ry);
            }
            // 맞은편(anchor)이 그대로 있도록 기준점을 다시 잡는다.
            let (fx, fy) = align_frac(info.alignment);
            info.pos = v2(
                anchor.0 + (fx - ax) * w1 * ux + (fy - ay) * h1 * vx,
                anchor.1 + (fx - ax) * w1 * uy + (fy - ay) * h1 * vy,
            );
            obs::obs_sceneitem_set_info2(item, &info);
            Ok(box_dto(item))
        }
    }

    /// 손잡이 `(hx, hy)` 쪽 가장자리를 `(px, py)` 까지 잘라 낸다(Alt + 끌기).
    pub fn crop_item(
        &mut self,
        id: i64,
        hx: f32,
        hy: f32,
        px: f32,
        py: f32,
    ) -> anyhow::Result<BoxDto> {
        let (_scene, item) = self.item(id)?;
        unsafe {
            let m = box_of(item);
            let mut draw = M4::default();
            obs::obs_sceneitem_get_draw_transform(item, draw.as_obs());
            // 그리기 변환의 축 길이가 곧 소스 화소 하나가 캔버스에서 차지하는 크기다.
            let eff_x = draw.x[0].hypot(draw.x[1]);
            let eff_y = draw.y[0].hypot(draw.y[1]);
            let origin = m.apply(0.0, 0.0);
            let right = m.apply(1.0, 0.0);
            let down = m.apply(0.0, 1.0);
            let (mut ux, mut uy) = (right.0 - origin.0, right.1 - origin.1);
            let (mut vx, mut vy) = (down.0 - origin.0, down.1 - origin.1);
            let w0 = ux.hypot(uy);
            let h0 = vx.hypot(vy);
            if w0 < 1e-3 || h0 < 1e-3 || eff_x < 1e-6 || eff_y < 1e-6 {
                return Ok(box_dto(item));
            }
            ux /= w0;
            uy /= w0;
            vx /= h0;
            vy /= h0;
            let handle = m.apply(hx, hy);
            let (dx, dy) = (px - handle.0, py - handle.1);
            let along_u = dx * ux + dy * uy;
            let along_v = dx * vx + dy * vy;

            let source = obs::obs_sceneitem_get_source(item);
            let sw = obs::obs_source_get_width(source) as i32;
            let sh = obs::obs_source_get_height(source) as i32;
            let mut crop: obs::obs_sceneitem_crop = std::mem::zeroed();
            obs::obs_sceneitem_get_crop(item, &mut crop);
            let old = crop;
            if hx == 0.0 {
                crop.left += (along_u / eff_x).round() as i32;
            } else if hx == 1.0 {
                crop.right -= (along_u / eff_x).round() as i32;
            }
            if hy == 0.0 {
                crop.top += (along_v / eff_y).round() as i32;
            } else if hy == 1.0 {
                crop.bottom -= (along_v / eff_y).round() as i32;
            }
            crop.left = crop.left.clamp(0, (sw - old.right - 1).max(0));
            crop.right = crop.right.clamp(0, (sw - crop.left - 1).max(0));
            crop.top = crop.top.clamp(0, (sh - old.bottom - 1).max(0));
            crop.bottom = crop.bottom.clamp(0, (sh - crop.top - 1).max(0));

            let mut info = info_of(item);
            if info.bounds_type == obs::obs_bounds_type_OBS_BOUNDS_NONE {
                // 틀이 없는 항목은 자른 만큼 네모가 줄어든다. 자르지 않은 쪽이 제자리에 있도록 옮긴다.
                let (fx, fy) = align_frac(info.alignment);
                let (dl, dr) = ((crop.left - old.left) as f32, (crop.right - old.right) as f32);
                let (dt, db) = ((crop.top - old.top) as f32, (crop.bottom - old.bottom) as f32);
                let shift_u = (dl - fx * (dl + dr)) * eff_x;
                let shift_v = (dt - fy * (dt + db)) * eff_y;
                let (pos_x, pos_y) = xy(&info.pos);
                info.pos = v2(
                    pos_x + shift_u * ux + shift_v * vx,
                    pos_y + shift_u * uy + shift_v * vy,
                );
            }
            obs::obs_sceneitem_set_crop(item, &crop);
            obs::obs_sceneitem_set_info2(item, &info);
            Ok(box_dto(item))
        }
    }

    /// `how`: fit(화면에 맞춤), fill(화면 채움), stretch(늘려 채움), center(가운데로),
    /// rotate(90도 돌리기), reset(처음 상태로)
    pub fn arrange_item(&mut self, id: i64, how: &str) -> anyhow::Result<BoxDto> {
        let (cw, ch) = self.canvas_size(self.layout);
        let (cw, ch) = (cw as f32, ch as f32);
        let (_scene, item) = self.item(id)?;
        unsafe {
            let mut info = info_of(item);
            match how {
                "fit" | "fill" | "stretch" => {
                    info.pos = v2(0.0, 0.0);
                    info.rot = 0.0;
                    info.alignment = ALIGN_TOP_LEFT;
                    info.bounds_type = match how {
                        "fit" => obs::obs_bounds_type_OBS_BOUNDS_SCALE_INNER,
                        "fill" => obs::obs_bounds_type_OBS_BOUNDS_SCALE_OUTER,
                        _ => obs::obs_bounds_type_OBS_BOUNDS_STRETCH,
                    };
                    info.bounds_alignment = obs::OBS_ALIGN_CENTER;
                    info.bounds = v2(cw, ch);
                    obs::obs_sceneitem_set_info2(item, &info);
                }
                "center" => recentre(item, (cw / 2.0, ch / 2.0)),
                "rotate" => {
                    let centre = box_of(item).apply(0.5, 0.5);
                    info.rot = (info.rot + 90.0) % 360.0;
                    obs::obs_sceneitem_set_info2(item, &info);
                    recentre(item, centre);
                }
                "reset" => {
                    info.pos = v2(0.0, 0.0);
                    info.rot = 0.0;
                    info.scale = v2(1.0, 1.0);
                    info.alignment = ALIGN_TOP_LEFT;
                    info.bounds_type = obs::obs_bounds_type_OBS_BOUNDS_NONE;
                    obs::obs_sceneitem_set_info2(item, &info);
                    let crop: obs::obs_sceneitem_crop = std::mem::zeroed();
                    obs::obs_sceneitem_set_crop(item, &crop);
                }
                _ => bail!("배치 방법을 알 수 없습니다."),
            }
            Ok(box_dto(item))
        }
    }

    // ── 설정 항목 ─────────────────────────────────────────────────────

    pub fn source_props(&self, uuid: &str) -> anyhow::Result<props::PropsDto> {
        Ok(props::describe(&source_by_uuid(uuid)?))
    }

    /// 바뀐 값을 적용하고, 그 결과로 달라진 설정 항목을 다시 돌려준다.
    pub fn update_source(&mut self, uuid: &str, patch: &Value) -> anyhow::Result<props::PropsDto> {
        let source = source_by_uuid(uuid)?;
        props::apply(&source, patch)?;
        Ok(props::describe(&source))
    }

    pub fn click_source_button(&mut self, uuid: &str, name: &str) -> anyhow::Result<props::PropsDto> {
        let source = source_by_uuid(uuid)?;
        props::click(&source, name)?;
        Ok(props::describe(&source))
    }

    // ── 필터 ──────────────────────────────────────────────────────────

    pub fn filters(&self, uuid: &str) -> anyhow::Result<Vec<FilterDto>> {
        Ok(filters_of(&source_by_uuid(uuid)?)
            .iter()
            .map(|f| FilterDto {
                uuid: f.uuid(),
                name: f.name(),
                kind: f.kind(),
                enabled: unsafe { obs::obs_source_enabled(f.ptr()) },
            })
            .collect())
    }

    /// 이 소스에 걸 수 있는 필터 종류. 영상 소스에는 영상 필터, 소리 소스에는 소리 필터가 나온다.
    pub fn filter_kinds(&self, uuid: &str) -> anyhow::Result<Vec<KindDto>> {
        let source = source_by_uuid(uuid)?;
        let (video, audio) = (source.has_video(), source.has_audio());
        let hidden = obs::OBS_SOURCE_CAP_DISABLED | obs::OBS_SOURCE_DEPRECATED;
        Ok(enum_ids(obs::obs_enum_filter_types)
            .into_iter()
            .filter_map(|id| {
                let flags = unsafe { obs::obs_get_source_output_flags(cs(&id).as_ptr()) };
                if flags & hidden != 0 {
                    return None;
                }
                let is_video = flags & obs::OBS_SOURCE_VIDEO != 0;
                let is_audio = flags & obs::OBS_SOURCE_AUDIO != 0;
                ((is_video && video) || (is_audio && audio && !is_video)).then(|| KindDto {
                    name: display_name(&id),
                    hint: if is_video { "영상" } else { "소리" }.into(),
                    id,
                })
            })
            .collect())
    }

    /// 필터를 건다. 만든 필터의 uuid 를 돌려준다.
    pub fn add_filter(&mut self, uuid: &str, kind: &str) -> anyhow::Result<String> {
        let source = source_by_uuid(uuid)?;
        let base = display_name(kind);
        let taken = |name: &str| unsafe {
            let found = obs::obs_source_get_filter_by_name(source.ptr(), cs(name).as_ptr());
            if found.is_null() {
                false
            } else {
                obs::obs_source_release(found);
                true
            }
        };
        let name = if taken(&base) {
            (2..)
                .map(|n| format!("{base} {n}"))
                .find(|n| !taken(n))
                .expect("끝없는 번호")
        } else {
            base
        };
        let filter = Source::create(kind, &name, None)
            .ok_or_else(|| anyhow!("필터를 만들지 못했습니다."))?;
        unsafe { obs::obs_source_filter_add(source.ptr(), filter.ptr()) };
        Ok(filter.uuid())
    }

    pub fn remove_filter(&mut self, uuid: &str, filter: &str) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        let filter = find_filter(&source, filter)?;
        unsafe { obs::obs_source_filter_remove(source.ptr(), filter.ptr()) };
        Ok(())
    }

    pub fn move_filter(&mut self, uuid: &str, filter: &str, up: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        let filter = find_filter(&source, filter)?;
        let movement = if up {
            obs::obs_order_movement_OBS_ORDER_MOVE_UP
        } else {
            obs::obs_order_movement_OBS_ORDER_MOVE_DOWN
        };
        unsafe { obs::obs_source_filter_set_order(source.ptr(), filter.ptr(), movement) };
        Ok(())
    }

    pub fn set_filter_enabled(&mut self, uuid: &str, filter: &str, on: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        let filter = find_filter(&source, filter)?;
        unsafe { obs::obs_source_set_enabled(filter.ptr(), on) };
        Ok(())
    }

    pub fn filter_props(&self, uuid: &str, filter: &str) -> anyhow::Result<props::PropsDto> {
        Ok(props::describe(&find_filter(&source_by_uuid(uuid)?, filter)?))
    }

    pub fn update_filter(
        &mut self,
        uuid: &str,
        filter: &str,
        patch: &Value,
    ) -> anyhow::Result<props::PropsDto> {
        let filter = find_filter(&source_by_uuid(uuid)?, filter)?;
        props::apply(&filter, patch)?;
        Ok(props::describe(&filter))
    }
}

pub(crate) fn source_by_uuid(uuid: &str) -> anyhow::Result<Source> {
    Source::by_uuid(uuid).ok_or_else(|| anyhow!("그 소스를 찾지 못했습니다."))
}

fn find_filter(source: &Source, uuid: &str) -> anyhow::Result<Source> {
    filters_of(source)
        .into_iter()
        .find(|f| f.uuid() == uuid)
        .ok_or_else(|| anyhow!("그 필터를 찾지 못했습니다."))
}
