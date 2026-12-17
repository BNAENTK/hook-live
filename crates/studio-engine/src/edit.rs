//! 편집 도구: 복사·붙여넣기·복제, 묶음, 장면 안에 장면, 수치로 놓기, 정렬, 맞춤선.

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::items::{box_dto, box_of, group_items, info_of, items_of, place};
use crate::raw::{cs, enum_ids, obs, st, v2, xy, Source};
use crate::{new_scene, unique_name, BoxDto, Engine, Layout, VERTICAL_SUFFIX};

/// 복사해 둔 항목. 소스는 uuid 로만 기억한다(참조를 들고 있으면 지운 소스가 살아남는다).
pub(crate) struct Clip {
    uuid: String,
    info: obs::obs_transform_info,
    crop: obs::obs_sceneitem_crop,
    visible: bool,
    blend: obs::obs_blending_type,
}

const BLENDS: [(&str, obs::obs_blending_type); 7] = [
    ("normal", obs::obs_blending_type_OBS_BLEND_NORMAL),
    ("additive", obs::obs_blending_type_OBS_BLEND_ADDITIVE),
    ("subtract", obs::obs_blending_type_OBS_BLEND_SUBTRACT),
    ("screen", obs::obs_blending_type_OBS_BLEND_SCREEN),
    ("multiply", obs::obs_blending_type_OBS_BLEND_MULTIPLY),
    ("lighten", obs::obs_blending_type_OBS_BLEND_LIGHTEN),
    ("darken", obs::obs_blending_type_OBS_BLEND_DARKEN),
];

pub(crate) fn blend_name(mode: obs::obs_blending_type) -> &'static str {
    BLENDS.iter().find(|(_, m)| *m == mode).map_or("normal", |(name, _)| name)
}

/// 항목의 위치·크기를 숫자로 본 것. 길이는 캔버스 화소, 각도는 도.
#[derive(Serialize)]
pub struct TransformDto {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub rotation: f32,
    pub crop_left: i32,
    pub crop_top: i32,
    pub crop_right: i32,
    pub crop_bottom: i32,
    pub blend: String,
    /// 나타날 때 쓰는 효과의 종류. 없으면 빈 글자.
    pub show_kind: String,
    pub show_ms: u32,
    pub hide_kind: String,
    pub hide_ms: u32,
    pub source_width: u32,
    pub source_height: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct TransformPatch {
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub rotation: Option<f32>,
    pub crop_left: Option<i32>,
    pub crop_top: Option<i32>,
    pub crop_right: Option<i32>,
    pub crop_bottom: Option<i32>,
    pub blend: Option<String>,
    pub show_kind: Option<String>,
    pub show_ms: Option<u32>,
    pub hide_kind: Option<String>,
    pub hide_ms: Option<u32>,
}

/// 항목을 감싸는 반듯한 네모: (왼쪽, 위, 오른쪽, 아래).
unsafe fn bounds_of(item: *mut obs::obs_sceneitem_t) -> (f32, f32, f32, f32) {
    let m = box_of(item);
    let corners = [m.apply(0.0, 0.0), m.apply(1.0, 0.0), m.apply(1.0, 1.0), m.apply(0.0, 1.0)];
    let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
    }
    b
}

/// 네모의 가로·세로 길이(돌려놓은 것도 제 길이대로).
unsafe fn size_of(item: *mut obs::obs_sceneitem_t) -> (f32, f32) {
    let m = box_of(item);
    let (o, r, d) = (m.apply(0.0, 0.0), m.apply(1.0, 0.0), m.apply(0.0, 1.0));
    ((r.0 - o.0).hypot(r.1 - o.1), (d.0 - o.0).hypot(d.1 - o.1))
}

unsafe fn shift(item: *mut obs::obs_sceneitem_t, dx: f32, dy: f32) {
    let mut info = info_of(item);
    let (px, py) = xy(&info.pos);
    info.pos = v2(px + dx, py + dy);
    obs::obs_sceneitem_set_info2(item, &info);
}

unsafe fn transition_of(item: *mut obs::obs_sceneitem_t, show: bool) -> (String, u32) {
    let tr = obs::obs_sceneitem_get_transition(item, show);
    if tr.is_null() {
        return (String::new(), 0);
    }
    (
        st(obs::obs_source_get_unversioned_id(tr)),
        obs::obs_sceneitem_get_transition_duration(item, show),
    )
}

unsafe fn transform_dto(item: *mut obs::obs_sceneitem_t) -> TransformDto {
    let info = info_of(item);
    let (x, y) = xy(&info.pos);
    let (width, height) = size_of(item);
    let mut crop: obs::obs_sceneitem_crop = std::mem::zeroed();
    obs::obs_sceneitem_get_crop(item, &mut crop);
    let source = obs::obs_sceneitem_get_source(item);
    let (show_kind, show_ms) = transition_of(item, true);
    let (hide_kind, hide_ms) = transition_of(item, false);
    TransformDto {
        x,
        y,
        width,
        height,
        rotation: info.rot,
        crop_left: crop.left,
        crop_top: crop.top,
        crop_right: crop.right,
        crop_bottom: crop.bottom,
        blend: blend_name(obs::obs_sceneitem_get_blending_mode(item)).to_string(),
        show_kind,
        show_ms,
        hide_kind,
        hide_ms,
        source_width: obs::obs_source_get_width(source),
        source_height: obs::obs_source_get_height(source),
    }
}

impl Engine {
    // ── 복사, 붙여넣기, 복제 ──────────────────────────────────────────

    fn clip_of(&self, id: i64) -> anyhow::Result<Clip> {
        let (_scene, item) = self.item(id)?;
        unsafe {
            let source = Source::from_borrowed(obs::obs_sceneitem_get_source(item))
                .ok_or_else(|| anyhow!("소스를 찾지 못했습니다."))?;
            let mut crop: obs::obs_sceneitem_crop = std::mem::zeroed();
            obs::obs_sceneitem_get_crop(item, &mut crop);
            Ok(Clip {
                uuid: source.uuid(),
                info: info_of(item),
                crop,
                visible: obs::obs_sceneitem_visible(item),
                blend: obs::obs_sceneitem_get_blending_mode(item),
            })
        }
    }

    pub fn copy_item(&mut self, id: i64) -> anyhow::Result<()> {
        self.clipboard = Some(self.clip_of(id)?);
        Ok(())
    }

    /// 복사해 둔 항목을 지금 장면에 놓는다. `duplicate` 면 소스까지 새로 만들고,
    /// 아니면 같은 소스를 한 번 더 놓는다(한쪽 설정을 바꾸면 둘 다 바뀐다).
    pub fn paste_item(&mut self, duplicate: bool) -> anyhow::Result<()> {
        let clip = self
            .clipboard
            .take()
            .ok_or_else(|| anyhow!("복사해 둔 소스가 없습니다."))?;
        let result = self.paste_clip(&clip, duplicate);
        self.clipboard = Some(clip);
        result
    }

    pub fn duplicate_item(&mut self, id: i64) -> anyhow::Result<()> {
        let clip = self.clip_of(id)?;
        self.paste_clip(&clip, true)
    }

    fn paste_clip(&mut self, clip: &Clip, duplicate: bool) -> anyhow::Result<()> {
        let original = Source::by_uuid(&clip.uuid)
            .ok_or_else(|| anyhow!("복사해 둔 소스가 지워졌습니다."))?;
        let scene_like = matches!(original.id().as_str(), "scene" | "group");
        if original.id() == "group" {
            bail!("묶음은 복사할 수 없습니다. 묶음을 풀고 안의 소스를 복사해 주세요.");
        }
        let can_copy = !scene_like && original.flags() & obs::OBS_SOURCE_DO_NOT_DUPLICATE == 0;
        let source = if duplicate && can_copy {
            let name = unique_name(&format!("{} 복사", original.name()));
            unsafe {
                Source::from_owned(obs::obs_source_duplicate(original.ptr(), cs(&name).as_ptr(), false))
            }
            .ok_or_else(|| anyhow!("소스를 복제하지 못했습니다."))?
        } else {
            original
        };

        let scene = self.edit_scene_or_err()?;
        let wanted = match self.layout {
            Layout::Main => source.clone(),
            Layout::Vertical => self.vertical_twin(source.ptr()).unwrap_or_else(|| source.clone()),
        };
        let id = unsafe {
            let item = obs::obs_scene_add(obs::obs_scene_from_source(scene.ptr()), wanted.ptr());
            if item.is_null() {
                bail!("이 장면에는 넣을 수 없습니다(장면이 자기 자신을 품게 됩니다).");
            }
            // 값만 든 C 구조체라 그대로 베껴도 된다(바인딩이 Copy 를 붙여 주지 않았을 뿐이다).
            let mut info = std::ptr::read(&clip.info);
            let (px, py) = xy(&info.pos);
            info.pos = v2(px + 24.0, py + 24.0);
            obs::obs_sceneitem_set_info2(item, &info);
            obs::obs_sceneitem_set_crop(item, &clip.crop);
            obs::obs_sceneitem_set_visible(item, clip.visible);
            obs::obs_sceneitem_set_blending_mode(item, clip.blend);
            obs::obs_sceneitem_get_id(item)
        };
        // 가로 화면에 넣은 것은 세로 짝에도 따라 들어간다(새 소스를 추가할 때와 같다).
        // 같은 소스를 한 번 더 놓는 경우도 있어서 "없으면 넣기"가 아니라 그대로 하나 더 넣는다.
        if self.layout == Layout::Main && self.vertical.is_some() {
            if let Some(pair) = self.vertical_scene(self.current) {
                let twin = self.vertical_twin(source.ptr()).unwrap_or_else(|| source.clone());
                let size = self.canvas_size(Layout::Vertical);
                unsafe {
                    let item = obs::obs_scene_add(obs::obs_scene_from_source(pair.ptr()), twin.ptr());
                    if !item.is_null() {
                        place(item, &source.kind(), Layout::Vertical, size);
                        obs::obs_sceneitem_set_visible(item, clip.visible);
                    }
                }
            }
        }
        self.selected = id;
        self.sync_shared();
        Ok(())
    }

    // ── 장면 ──────────────────────────────────────────────────────────

    /// 장면을 복제해 바로 아래에 놓는다. 안의 소스는 같은 것을 가리킨다.
    pub fn duplicate_scene(&mut self, idx: usize) -> anyhow::Result<()> {
        let scene = self.scene_at(idx)?.clone();
        let name = unique_name(&format!("{} 복사", scene.name()));
        let copy = |from: &Source, name: &str| -> anyhow::Result<Source> {
            unsafe {
                let made = obs::obs_scene_duplicate(
                    obs::obs_scene_from_source(from.ptr()),
                    cs(name).as_ptr(),
                    obs::obs_scene_duplicate_type_OBS_SCENE_DUP_REFS,
                );
                if made.is_null() {
                    bail!("장면을 복제하지 못했습니다.");
                }
                Source::from_owned(obs::obs_scene_get_source(made))
                    .ok_or_else(|| anyhow!("장면을 복제하지 못했습니다."))
            }
        };
        let made = copy(&scene, &name)?;
        if let (Some(pair), Some(canvas)) =
            (self.vertical_scene(idx), self.vertical.as_ref().map(|v| v.canvas))
        {
            let twin = copy(&pair, &format!("{name}{VERTICAL_SUFFIX}"))?;
            unsafe { obs::obs_canvas_move_scene(obs::obs_scene_from_source(twin.ptr()), canvas) };
            self.held.push(twin);
        }
        self.scenes.insert(idx + 1, made);
        if let Some(program) = &mut self.program {
            if *program > idx {
                *program += 1;
            }
        }
        self.current = idx + 1;
        self.selected = 0;
        self.selection_changed();
        Ok(())
    }

    /// 장면 목록에서 한 칸 위나 아래로 옮긴다.
    pub fn move_scene(&mut self, idx: usize, up: bool) -> anyhow::Result<()> {
        self.scene_at(idx)?;
        let other = match up {
            true if idx > 0 => idx - 1,
            false if idx + 1 < self.scenes.len() => idx + 1,
            _ => return Ok(()),
        };
        self.scenes.swap(idx, other);
        let follow = |value: usize| match value {
            v if v == idx => other,
            v if v == other => idx,
            v => v,
        };
        self.current = follow(self.current);
        self.program = self.program.map(follow);
        Ok(())
    }

    /// `idx` 번 장면을 지금 장면 안에 소스로 넣는다(장면 안에 장면).
    pub fn add_scene_source(&mut self, idx: usize) -> anyhow::Result<()> {
        if idx == self.current {
            bail!("장면을 자기 자신 안에 넣을 수는 없습니다.");
        }
        let inner = self.scene_at(idx)?.clone();
        let outer = self.scene_at(self.current)?.clone();
        let id = unsafe {
            let item = obs::obs_scene_add(obs::obs_scene_from_source(outer.ptr()), inner.ptr());
            if item.is_null() {
                bail!("넣을 수 없습니다. 두 장면이 서로를 품게 됩니다.");
            }
            place(item, "scene", Layout::Main, self.canvas_size(Layout::Main));
            let mut info = info_of(item);
            info.pos = v2(0.0, 0.0);
            obs::obs_sceneitem_set_info2(item, &info);
            obs::obs_sceneitem_get_id(item)
        };
        if self.vertical.is_some() {
            self.ensure_vertical_scene(self.current)?;
            // 세로 짝에서도 화면 왼쪽 위에 딱 맞게 놓는다.
            if let (Some(pair), Some(twin)) = (self.vertical_scene(self.current), self.vertical_scene(idx)) {
                for item in items_of(&pair) {
                    unsafe {
                        if obs::obs_sceneitem_get_source(item) == twin.ptr() {
                            let mut info = info_of(item);
                            info.pos = v2(0.0, 0.0);
                            obs::obs_sceneitem_set_info2(item, &info);
                        }
                    }
                }
            }
        }
        self.selected = if self.layout == Layout::Main { id } else { 0 };
        self.sync_shared();
        Ok(())
    }

    // ── 묶음 ──────────────────────────────────────────────────────────

    /// 지금 장면의 항목 여럿을 한 묶음으로 만든다. 묶음은 하나처럼 옮기고 크기를 바꿀 수 있다.
    pub fn group_items(&mut self, ids: &[i64], name: &str) -> anyhow::Result<()> {
        if ids.is_empty() {
            bail!("묶을 소스를 골라 주세요.");
        }
        let scene = self.edit_scene_or_err()?;
        let mut picked: Vec<*mut obs::obs_sceneitem_t> = items_of(&scene)
            .into_iter()
            .filter(|&item| ids.contains(&unsafe { obs::obs_sceneitem_get_id(item) }))
            .collect();
        if picked.len() != ids.len() {
            bail!("고른 소스 가운데 이 장면에 없는 것이 있습니다.");
        }
        if picked.iter().any(|&item| unsafe { obs::obs_sceneitem_is_group(item) }) {
            bail!("묶음 안에 묶음을 넣을 수는 없습니다.");
        }
        let name = unique_name(if name.trim().is_empty() { "묶음" } else { name });
        self.selected = 0;
        self.sync_shared();
        let id = unsafe {
            let group = obs::obs_scene_insert_group(
                obs::obs_scene_from_source(scene.ptr()),
                cs(&name).as_ptr(),
                picked.as_mut_ptr(),
                picked.len(),
            );
            if group.is_null() {
                bail!("묶음을 만들지 못했습니다.");
            }
            obs::obs_sceneitem_get_id(group)
        };
        self.selected = id;
        self.sync_shared();
        Ok(())
    }

    pub fn ungroup_item(&mut self, id: i64) -> anyhow::Result<()> {
        let (_scene, item) = self.item(id)?;
        if !unsafe { obs::obs_sceneitem_is_group(item) } {
            bail!("묶음이 아닙니다.");
        }
        self.selected = 0;
        self.sync_shared();
        unsafe { obs::obs_sceneitem_group_ungroup(item) };
        Ok(())
    }

    pub fn set_child_visible(&mut self, group: i64, id: i64, on: bool) -> anyhow::Result<()> {
        let (_scene, item) = self.item(group)?;
        let child = group_items(item)
            .into_iter()
            .find(|&child| unsafe { obs::obs_sceneitem_get_id(child) } == id)
            .ok_or_else(|| anyhow!("묶음 안에 그 소스가 없습니다."))?;
        unsafe { obs::obs_sceneitem_set_visible(child, on) };
        Ok(())
    }

    // ── 수치로 놓기, 혼합 모드, 나타나기·사라지기 효과 ────────────────

    pub fn item_transform(&self, id: i64) -> anyhow::Result<TransformDto> {
        let (_scene, item) = self.item(id)?;
        Ok(unsafe { transform_dto(item) })
    }

    pub fn set_item_transform(&mut self, id: i64, patch: &TransformPatch) -> anyhow::Result<TransformDto> {
        let (_scene, item) = self.item(id)?;
        let finite = |v: Option<f32>| v.filter(|v| v.is_finite());
        unsafe {
            if let (Some(l), Some(t), Some(r), Some(b)) = (
                patch.crop_left.or(Some(-1)),
                patch.crop_top.or(Some(-1)),
                patch.crop_right.or(Some(-1)),
                patch.crop_bottom.or(Some(-1)),
            ) {
                let mut crop: obs::obs_sceneitem_crop = std::mem::zeroed();
                obs::obs_sceneitem_get_crop(item, &mut crop);
                let pick = |new: i32, old: i32| if new < 0 { old } else { new.min(16384) };
                crop.left = pick(l, crop.left);
                crop.top = pick(t, crop.top);
                crop.right = pick(r, crop.right);
                crop.bottom = pick(b, crop.bottom);
                obs::obs_sceneitem_set_crop(item, &crop);
            }
            let mut info = info_of(item);
            let (w0, h0) = size_of(item);
            let rx = finite(patch.width).filter(|_| w0 > 1e-3).map_or(1.0, |w| w.clamp(1.0, 32768.0) / w0);
            let ry = finite(patch.height).filter(|_| h0 > 1e-3).map_or(1.0, |h| h.clamp(1.0, 32768.0) / h0);
            if info.bounds_type == obs::obs_bounds_type_OBS_BOUNDS_NONE {
                let (sx, sy) = xy(&info.scale);
                info.scale = v2(sx * rx, sy * ry);
            } else {
                let (bx, by) = xy(&info.bounds);
                info.bounds = v2(bx * rx, by * ry);
            }
            let (px, py) = xy(&info.pos);
            info.pos = v2(finite(patch.x).unwrap_or(px), finite(patch.y).unwrap_or(py));
            if let Some(rot) = finite(patch.rotation) {
                info.rot = rot.rem_euclid(360.0);
            }
            obs::obs_sceneitem_set_info2(item, &info);

            if let Some(name) = &patch.blend {
                let mode = BLENDS
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, m)| *m)
                    .ok_or_else(|| anyhow!("혼합 방식을 알 수 없습니다."))?;
                obs::obs_sceneitem_set_blending_mode(item, mode);
            }
            for (show, kind, ms) in [
                (true, &patch.show_kind, patch.show_ms),
                (false, &patch.hide_kind, patch.hide_ms),
            ] {
                if let Some(kind) = kind {
                    if kind.is_empty() {
                        obs::obs_sceneitem_set_transition(item, show, std::ptr::null_mut());
                    } else if transition_of(item, show).0 != *kind {
                        if !enum_ids(obs::obs_enum_transition_types).iter().any(|id| id == kind) {
                            bail!("그런 효과가 없습니다.");
                        }
                        let label = if show { "나타나기 효과" } else { "사라지기 효과" };
                        let tr = Source::create_private(kind, label, None)
                            .ok_or_else(|| anyhow!("효과를 만들지 못했습니다."))?;
                        obs::obs_sceneitem_set_transition(item, show, tr.ptr());
                    }
                }
                if let Some(ms) = ms {
                    obs::obs_sceneitem_set_transition_duration(item, show, ms.clamp(50, 5000));
                }
            }
            Ok(transform_dto(item))
        }
    }

    // ── 정렬, 균등 배치, 맞춤 ─────────────────────────────────────────

    /// 화면을 기준으로 맞춘다. `how`: left, hcenter, right, top, vcenter, bottom
    pub fn align_item(&mut self, id: i64, how: &str) -> anyhow::Result<BoxDto> {
        let (cw, ch) = self.canvas_size(self.layout);
        let (cw, ch) = (cw as f32, ch as f32);
        let (_scene, item) = self.item(id)?;
        unsafe {
            let (l, t, r, b) = bounds_of(item);
            let (dx, dy) = match how {
                "left" => (-l, 0.0),
                "hcenter" => (cw / 2.0 - (l + r) / 2.0, 0.0),
                "right" => (cw - r, 0.0),
                "top" => (0.0, -t),
                "vcenter" => (0.0, ch / 2.0 - (t + b) / 2.0),
                "bottom" => (0.0, ch - b),
                _ => bail!("정렬 방법을 알 수 없습니다."),
            };
            shift(item, dx, dy);
            Ok(box_dto(item))
        }
    }

    /// 보이고 잠그지 않은 항목들의 사이를 같은 간격으로 벌린다. 양 끝 항목은 그대로 둔다.
    pub fn distribute_items(&mut self, horizontal: bool) -> anyhow::Result<()> {
        let scene = self.edit_scene_or_err()?;
        let centre = |item| unsafe {
            let (l, t, r, b) = bounds_of(item);
            if horizontal { (l + r) / 2.0 } else { (t + b) / 2.0 }
        };
        let mut list: Vec<(*mut obs::obs_sceneitem_t, f32)> = items_of(&scene)
            .into_iter()
            .filter(|&item| unsafe { obs::obs_sceneitem_visible(item) && !obs::obs_sceneitem_locked(item) })
            .map(|item| (item, centre(item)))
            .collect();
        if list.len() < 3 {
            bail!("균등 배치는 잠그지 않은 보이는 소스가 셋 이상 있어야 합니다.");
        }
        list.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (first, last) = (list[0].1, list[list.len() - 1].1);
        let step = (last - first) / (list.len() - 1) as f32;
        for (n, (item, at)) in list.iter().enumerate() {
            let delta = first + step * n as f32 - at;
            unsafe {
                if horizontal { shift(*item, delta, 0.0) } else { shift(*item, 0.0, delta) }
            }
        }
        Ok(())
    }

    /// 항목을 감싸는 네모의 왼쪽 위가 `(x, y)` 에 오도록 옮긴다. `snap` 이 0 보다 크면 그 거리 안의
    /// 화면 가장자리·가운데, 다른 항목의 가장자리·가운데에 붙이고 맞춤선을 보여 준다.
    pub fn move_item_to(&mut self, id: i64, x: f32, y: f32, snap: f32) -> anyhow::Result<BoxDto> {
        let (cw, ch) = self.canvas_size(self.layout);
        let (cw, ch) = (cw as f32, ch as f32);
        let (scene, item) = self.item(id)?;
        let mut guides: Vec<(bool, f32)> = Vec::new();
        let dto = unsafe {
            let (l, t, r, b) = bounds_of(item);
            let (mut dx, mut dy) = (x - l, y - t);
            if snap > 0.0 && dx.is_finite() && dy.is_finite() {
                let mut xs = vec![0.0, cw / 2.0, cw];
                let mut ys = vec![0.0, ch / 2.0, ch];
                for other in items_of(&scene) {
                    if other == item || !obs::obs_sceneitem_visible(other) {
                        continue;
                    }
                    let (ol, ot, or, ob) = bounds_of(other);
                    xs.extend([ol, (ol + or) / 2.0, or]);
                    ys.extend([ot, (ot + ob) / 2.0, ob]);
                }
                let nearest = |own: [f32; 3], targets: &[f32]| -> Option<(f32, f32)> {
                    let mut best: Option<(f32, f32)> = None;
                    for edge in own {
                        for &target in targets {
                            let gap = target - edge;
                            if gap.abs() <= snap && best.map_or(true, |(g, _)| gap.abs() < g.abs()) {
                                best = Some((gap, target));
                            }
                        }
                    }
                    best
                };
                if let Some((gap, at)) = nearest([l + dx, (l + r) / 2.0 + dx, r + dx], &xs) {
                    dx += gap;
                    guides.push((true, at));
                }
                if let Some((gap, at)) = nearest([t + dy, (t + b) / 2.0 + dy, b + dy], &ys) {
                    dy += gap;
                    guides.push((false, at));
                }
            }
            if dx.is_finite() && dy.is_finite() {
                shift(item, dx, dy);
            }
            box_dto(item)
        };
        self.shared.lock().guides = guides;
        Ok(dto)
    }

    /// 끌기가 끝났을 때 맞춤선을 지운다.
    pub fn clear_guides(&mut self) {
        self.shared.lock().guides.clear();
    }

    pub fn set_safe_area(&mut self, on: bool) {
        self.safe_area = on;
        self.sync_shared();
    }

    /// 빈 장면을 새로 만들고 그 장면으로 간다. 템플릿이 쓴다.
    pub(crate) fn fresh_scene(&mut self, name: &str) -> anyhow::Result<()> {
        let name = unique_name(name);
        self.scenes.push(new_scene(&name)?);
        let idx = self.scenes.len() - 1;
        if self.vertical.is_some() {
            self.ensure_vertical_scene(idx)?;
        }
        self.current = idx;
        self.selected = 0;
        self.layout = Layout::Main;
        self.selection_changed();
        Ok(())
    }
}
