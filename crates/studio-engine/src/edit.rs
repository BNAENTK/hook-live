//! 편집 도구: 복사·붙여넣기·복제, 묶음, 장면 안에 장면, 수치로 놓기, 정렬, 맞춤선.

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::geom::{Rect, SnapOpts};
use crate::items::{
    box_dto, box_of, canvas_box, child_key, group_items, info_of, items_of, place, shift_canvas,
};
use crate::raw::{cs, enum_ids, obs, st, v2, xy, Source};
use crate::{new_scene, unique_name, BoxDto, Engine, Layout, VERTICAL_SUFFIX};

/// 복사해 둔 항목. 소스는 uuid 로만 기억한다(참조를 들고 있으면 지운 소스가 살아남는다).
pub(crate) struct Clip {
    uuid: String,
    info: obs::obs_transform_info,
    crop: obs::obs_sceneitem_crop,
    visible: bool,
    blend: obs::obs_blending_type,
    method: obs::obs_blending_method,
}

/// 복사해 둔 위치·크기(변형). 다른 항목에 그대로 입힌다.
pub(crate) struct TransformClip {
    info: obs::obs_transform_info,
    crop: obs::obs_sceneitem_crop,
}

const BOUNDS: [(&str, obs::obs_bounds_type); 7] = [
    ("none", obs::obs_bounds_type_OBS_BOUNDS_NONE),
    ("stretch", obs::obs_bounds_type_OBS_BOUNDS_STRETCH),
    ("scale_inner", obs::obs_bounds_type_OBS_BOUNDS_SCALE_INNER),
    ("scale_outer", obs::obs_bounds_type_OBS_BOUNDS_SCALE_OUTER),
    ("scale_to_width", obs::obs_bounds_type_OBS_BOUNDS_SCALE_TO_WIDTH),
    ("scale_to_height", obs::obs_bounds_type_OBS_BOUNDS_SCALE_TO_HEIGHT),
    ("max_only", obs::obs_bounds_type_OBS_BOUNDS_MAX_ONLY),
];

const SCALE_FILTERS: [(&str, obs::obs_scale_type); 6] = [
    ("disable", obs::obs_scale_type_OBS_SCALE_DISABLE),
    ("point", obs::obs_scale_type_OBS_SCALE_POINT),
    ("bilinear", obs::obs_scale_type_OBS_SCALE_BILINEAR),
    ("bicubic", obs::obs_scale_type_OBS_SCALE_BICUBIC),
    ("lanczos", obs::obs_scale_type_OBS_SCALE_LANCZOS),
    ("area", obs::obs_scale_type_OBS_SCALE_AREA),
];

const METHODS: [(&str, obs::obs_blending_method); 2] = [
    ("default", obs::obs_blending_method_OBS_BLEND_METHOD_DEFAULT),
    ("srgb_off", obs::obs_blending_method_OBS_BLEND_METHOD_SRGB_OFF),
];

fn name_of<T: PartialEq + Copy>(table: &[(&'static str, T)], value: T) -> &'static str {
    table.iter().find(|(_, v)| *v == value).map_or(table[0].0, |(name, _)| name)
}

fn value_of<T: Copy>(table: &[(&'static str, T)], name: &str) -> Option<T> {
    table.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

/// 기준점 값(OBS_ALIGN_*)에서 뜻 없는 비트를 뗀다. 왼쪽·오른쪽, 위·아래가 같이 켜져 있으면 가운데로 본다.
fn clean_align(value: u32) -> u32 {
    let mut out = value & (obs::OBS_ALIGN_LEFT | obs::OBS_ALIGN_RIGHT | obs::OBS_ALIGN_TOP | obs::OBS_ALIGN_BOTTOM);
    if out & obs::OBS_ALIGN_LEFT != 0 && out & obs::OBS_ALIGN_RIGHT != 0 {
        out &= !(obs::OBS_ALIGN_LEFT | obs::OBS_ALIGN_RIGHT);
    }
    if out & obs::OBS_ALIGN_TOP != 0 && out & obs::OBS_ALIGN_BOTTOM != 0 {
        out &= !(obs::OBS_ALIGN_TOP | obs::OBS_ALIGN_BOTTOM);
    }
    out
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
    /// 위치의 기준점(OBS_ALIGN_*: 왼쪽 1, 오른쪽 2, 위 4, 아래 8, 가운데 0).
    pub align: u32,
    /// 경계 상자: none, stretch, scale_inner, scale_outer, scale_to_width, scale_to_height, max_only
    pub bounds_type: String,
    /// 경계 상자 안에서 소스를 어디에 붙일지(OBS_ALIGN_*).
    pub bounds_align: u32,
    pub bounds_width: f32,
    pub bounds_height: f32,
    /// 경계 상자 밖으로 나가는 부분을 자를지.
    pub crop_to_bounds: bool,
    pub flip_h: bool,
    pub flip_v: bool,
    /// 크기를 바꿀 때의 보간: disable, point, bilinear, bicubic, lanczos, area
    pub scale_filter: String,
    /// 혼합 방식: default, srgb_off
    pub blend_method: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct TransformPatch {
    pub align: Option<u32>,
    pub bounds_type: Option<String>,
    pub bounds_align: Option<u32>,
    pub bounds_width: Option<f32>,
    pub bounds_height: Option<f32>,
    pub crop_to_bounds: Option<bool>,
    pub flip_h: Option<bool>,
    pub flip_v: Option<bool>,
    pub scale_filter: Option<String>,
    pub blend_method: Option<String>,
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

/// 항목을 감싸는 반듯한 네모(캔버스 좌표).
pub(crate) unsafe fn rect_of(scene: &Source, item: *mut obs::obs_sceneitem_t) -> Rect {
    let m = canvas_box(scene, item);
    let corners = [m.apply(0.0, 0.0), m.apply(1.0, 0.0), m.apply(1.0, 1.0), m.apply(0.0, 1.0)];
    Rect::around(&corners).unwrap_or(Rect { l: 0.0, t: 0.0, r: 0.0, b: 0.0 })
}

/// 네모의 가로·세로 길이(돌려놓은 것도 제 길이대로).
unsafe fn size_of(item: *mut obs::obs_sceneitem_t) -> (f32, f32) {
    let m = box_of(item);
    let (o, r, d) = (m.apply(0.0, 0.0), m.apply(1.0, 0.0), m.apply(0.0, 1.0));
    ((r.0 - o.0).hypot(r.1 - o.1), (d.0 - o.0).hypot(d.1 - o.1))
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
    let mut crop: obs::obs_sceneitem_crop = std::mem::zeroed();
    obs::obs_sceneitem_get_crop(item, &mut crop);
    let source = obs::obs_sceneitem_get_source(item);
    // OBS 의 변형 창과 같이 "소스 크기 × 배율"을 크기로 보여 준다(자르기와 경계 상자는 셈하지 않는다).
    let width = obs::obs_source_get_width(source) as f32 * xy(&info.scale).0.abs();
    let height = obs::obs_source_get_height(source) as f32 * xy(&info.scale).1.abs();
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
        align: info.alignment,
        bounds_type: name_of(&BOUNDS, info.bounds_type).to_string(),
        bounds_align: info.bounds_alignment,
        bounds_width: xy(&info.bounds).0,
        bounds_height: xy(&info.bounds).1,
        crop_to_bounds: info.crop_to_bounds,
        flip_h: xy(&info.scale).0 < 0.0,
        flip_v: xy(&info.scale).1 < 0.0,
        scale_filter: name_of(&SCALE_FILTERS, obs::obs_sceneitem_get_scale_filter(item)).to_string(),
        blend_method: name_of(&METHODS, obs::obs_sceneitem_get_blending_method(item)).to_string(),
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
                method: obs::obs_sceneitem_get_blending_method(item),
            })
        }
    }

    pub fn copy_item(&mut self, id: i64) -> anyhow::Result<()> {
        self.copy_items(&[id])
    }

    /// 고른 항목들을 복사해 둔다. 붙일 때 순서가 지켜지도록 아래에 있는 것부터 담는다.
    pub fn copy_items(&mut self, ids: &[i64]) -> anyhow::Result<()> {
        let ordered = self.bottom_first(ids);
        if ordered.is_empty() {
            bail!("복사할 소스를 골라 주세요.");
        }
        let mut clips = Vec::with_capacity(ordered.len());
        for id in ordered {
            clips.push(self.clip_of(id)?);
        }
        self.edits.clips = clips;
        self.clipboard = None;
        Ok(())
    }

    /// 복사해 둔 항목을 지금 장면에 놓는다. `duplicate` 면 소스까지 새로 만들고,
    /// 아니면 같은 소스를 한 번 더 놓는다(한쪽 설정을 바꾸면 둘 다 바뀐다).
    pub fn paste_item(&mut self, duplicate: bool) -> anyhow::Result<()> {
        let mut clips = std::mem::take(&mut self.edits.clips);
        clips.extend(self.clipboard.take());
        if clips.is_empty() {
            bail!("복사해 둔 소스가 없습니다.");
        }
        let result = self.paste_clips(&clips, duplicate);
        self.edits.clips = clips;
        result
    }

    pub fn duplicate_item(&mut self, id: i64) -> anyhow::Result<()> {
        self.duplicate_items(&[id])
    }

    /// 고른 항목들을 소스까지 새로 만들어 한 벌 더 놓는다.
    pub fn duplicate_items(&mut self, ids: &[i64]) -> anyhow::Result<()> {
        let ordered = self.bottom_first(ids);
        if ordered.is_empty() {
            bail!("복제할 소스를 골라 주세요.");
        }
        let mut clips = Vec::with_capacity(ordered.len());
        for id in ordered {
            clips.push(self.clip_of(id)?);
        }
        self.paste_clips(&clips, true)
    }

    /// 고른 번호를 장면에서 아래에 있는 것부터 늘어놓는다. 장면에 없는 번호는 뺀다.
    pub(crate) fn bottom_first(&self, ids: &[i64]) -> Vec<i64> {
        let Some(scene) = self.edit_scene() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for item in items_of(&scene) {
            let id = unsafe { obs::obs_sceneitem_get_id(item) };
            if ids.contains(&id) {
                out.push(id);
            }
            for child in group_items(item) {
                let key = child_key(id, unsafe { obs::obs_sceneitem_get_id(child) });
                if ids.contains(&key) {
                    out.push(key);
                }
            }
        }
        out
    }

    fn paste_clips(&mut self, clips: &[Clip], duplicate: bool) -> anyhow::Result<()> {
        let mut made = Vec::new();
        let mut first_error = None;
        for clip in clips {
            match self.paste_clip(clip, duplicate) {
                Ok(()) => made.push(self.selected),
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        // 하나도 붙이지 못했을 때만 실패로 친다. 일부만 지워진 소스였다면 나머지는 붙는다.
        if made.is_empty() {
            return Err(first_error.unwrap_or_else(|| anyhow!("붙여 넣을 소스가 없습니다.")));
        }
        self.selected = *made.last().unwrap_or(&0);
        self.pick_many(made);
        self.sync_shared();
        Ok(())
    }

    fn paste_clip(&mut self, clip: &Clip, duplicate: bool) -> anyhow::Result<()> {
        let original = Source::by_uuid(&clip.uuid)
            .ok_or_else(|| anyhow!("복사해 둔 소스가 지워졌습니다."))?;
        let is_group = original.id() == "group";
        let is_scene = original.id() == "scene";
        let scene = self.edit_scene_or_err()?;
        if is_group && !duplicate {
            // 같은 묶음을 한 장면에 두 번 놓으면 안의 항목이 어느 쪽 것인지 가릴 수 없다(OBS 도 막는다).
            let already = items_of(&scene)
                .into_iter()
                .any(|item| unsafe { obs::obs_sceneitem_get_source(item) } == original.ptr());
            if already {
                bail!("이 장면에는 이미 그 묶음이 있습니다. 한 벌 더 만들려면 '복제'(Ctrl+D)를 쓰세요.");
            }
        }
        let can_copy = !is_scene && original.flags() & obs::OBS_SOURCE_DO_NOT_DUPLICATE == 0;
        let source = if duplicate && can_copy {
            let name = unique_name(&format!("{} 복사", original.name()));
            crate::ui::run_sync(|| unsafe {
                Source::from_owned(obs::obs_source_duplicate(original.ptr(), cs(&name).as_ptr(), false))
            })
            .ok_or_else(|| anyhow!("소스를 복제하지 못했습니다."))?
        } else {
            original
        };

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
            obs::obs_sceneitem_set_blending_method(item, clip.method);
            obs::obs_sceneitem_get_id(item)
        };
        // 가로 화면에 넣은 것은 세로 짝에도 따라 들어간다(새 소스를 추가할 때와 같다).
        // 같은 소스를 한 번 더 놓는 경우도 있어서 "없으면 넣기"가 아니라 그대로 하나 더 넣는다.
        // 묶음은 세로 화면에 짝을 두지 않으므로(세로 장면을 만들 때도 건너뛴다) 넣지 않는다.
        if self.layout == Layout::Main && self.vertical.is_some() && !is_group {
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
    /// `name` 을 주면 그 이름으로 만든다(OBS 의 "복제…" 창). 비었거나 이미 쓰는 이름이면 거절한다.
    pub fn duplicate_scene(&mut self, idx: usize, name: Option<&str>) -> anyhow::Result<()> {
        let scene = self.scene_at(idx)?.clone();
        let name = match name.map(str::trim) {
            Some("") => bail!("이름을 넣어 주세요."),
            Some(given) if unique_name(given) != given => bail!("'{given}' 이름은 이미 쓰고 있습니다. 다른 이름을 넣어 주세요."),
            Some(given) => given.to_string(),
            None => unique_name(&format!("{} 복사", scene.name())),
        };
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
    /// `ids` 가 비어 있으면 빈 묶음을 만든다(OBS 의 "소스 추가 → 그룹"과 같다).
    pub fn group_items(&mut self, ids: &[i64], name: &str) -> anyhow::Result<()> {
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
        self.edits.picked.clear();
        self.sync_shared();
        // 빈 묶음이면 NULL 을 넘긴다. libobs 는 items 가 NULL 이 아니면 items[count - 1] 을 읽으므로
        // 빈 Vec 의 가짜 주소를 넘기면 힙이 깨진다.
        let items = if picked.is_empty() { std::ptr::null_mut() } else { picked.as_mut_ptr() };
        let id = unsafe {
            let group = obs::obs_scene_insert_group(
                obs::obs_scene_from_source(scene.ptr()),
                cs(&name).as_ptr(),
                items,
                picked.len(),
            );
            if group.is_null() {
                bail!("묶음을 만들지 못했습니다.");
            }
            obs::obs_sceneitem_get_id(group)
        };
        self.selected = id;
        self.pick_many(vec![id]);
        self.sync_shared();
        Ok(())
    }

    pub fn ungroup_item(&mut self, id: i64) -> anyhow::Result<()> {
        let (_scene, item) = self.item(id)?;
        if !unsafe { obs::obs_sceneitem_is_group(item) } {
            bail!("묶음이 아닙니다.");
        }
        self.selected = 0;
        self.edits.picked.clear();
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

    /// 고른 항목의 위치·크기·회전·자르기·경계 상자를 복사해 둔다.
    pub fn copy_transform(&mut self, id: i64) -> anyhow::Result<()> {
        let (_scene, item) = self.item(id)?;
        unsafe {
            let mut crop: obs::obs_sceneitem_crop = std::mem::zeroed();
            obs::obs_sceneitem_get_crop(item, &mut crop);
            self.edits.transform_clip = Some(TransformClip { info: info_of(item), crop });
        }
        Ok(())
    }

    pub fn has_transform_clip(&self) -> bool {
        self.edits.transform_clip.is_some()
    }

    /// 복사해 둔 위치·크기를 항목들에 입힌다. 잠근 항목은 건너뛴다.
    pub fn paste_transform(&mut self, ids: &[i64]) -> anyhow::Result<()> {
        let Some(clip) = &self.edits.transform_clip else {
            bail!("복사해 둔 변형이 없습니다.");
        };
        let mut done = 0;
        for &id in ids {
            let Ok((_scene, item)) = self.item(id) else { continue };
            unsafe {
                if obs::obs_sceneitem_locked(item) {
                    continue;
                }
                obs::obs_sceneitem_defer_update_begin(item);
                obs::obs_sceneitem_set_info2(item, &clip.info);
                obs::obs_sceneitem_set_crop(item, &clip.crop);
                obs::obs_sceneitem_defer_update_end(item);
            }
            done += 1;
        }
        if done == 0 {
            bail!("변형을 붙여 넣을 소스를 골라 주세요(잠근 소스에는 붙지 않습니다).");
        }
        Ok(())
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
            // 크기는 OBS 처럼 "소스 크기 × 배율"이다. 경계 상자의 크기는 따로 둔다.
            let source = obs::obs_sceneitem_get_source(item);
            let (sw, sh) = (
                obs::obs_source_get_width(source) as f32,
                obs::obs_source_get_height(source) as f32,
            );
            let (mut sx, mut sy) = xy(&info.scale);
            if let Some(w) = finite(patch.width).filter(|_| sw > 0.0) {
                sx = (w.abs().clamp(1.0, 32768.0) / sw).copysign(sx);
            }
            if let Some(h) = finite(patch.height).filter(|_| sh > 0.0) {
                sy = (h.abs().clamp(1.0, 32768.0) / sh).copysign(sy);
            }
            if let Some(flip) = patch.flip_h {
                sx = if flip { -sx.abs() } else { sx.abs() };
            }
            if let Some(flip) = patch.flip_v {
                sy = if flip { -sy.abs() } else { sy.abs() };
            }
            info.scale = v2(sx, sy);
            let (px, py) = xy(&info.pos);
            info.pos = v2(finite(patch.x).unwrap_or(px), finite(patch.y).unwrap_or(py));
            if let Some(rot) = finite(patch.rotation) {
                info.rot = rot.rem_euclid(360.0);
            }
            if let Some(align) = patch.align {
                info.alignment = clean_align(align);
            }
            if let Some(name) = &patch.bounds_type {
                let kind = value_of(&BOUNDS, name).ok_or_else(|| anyhow!("경계 상자 종류를 알 수 없습니다."))?;
                // 경계 상자를 처음 켜면 지금 보이는 크기를 상자 크기로 삼는다(OBS 와 같다).
                if kind != obs::obs_bounds_type_OBS_BOUNDS_NONE
                    && info.bounds_type == obs::obs_bounds_type_OBS_BOUNDS_NONE
                    && patch.bounds_width.is_none()
                    && patch.bounds_height.is_none()
                {
                    let (w, h) = size_of(item);
                    info.bounds = v2(w.max(1.0), h.max(1.0));
                }
                info.bounds_type = kind;
            }
            if let Some(align) = patch.bounds_align {
                info.bounds_alignment = clean_align(align);
            }
            let (bw, bh) = xy(&info.bounds);
            info.bounds = v2(
                finite(patch.bounds_width).map_or(bw, |w| w.clamp(1.0, 32768.0)),
                finite(patch.bounds_height).map_or(bh, |h| h.clamp(1.0, 32768.0)),
            );
            if let Some(on) = patch.crop_to_bounds {
                info.crop_to_bounds = on;
            }
            obs::obs_sceneitem_set_info2(item, &info);

            if let Some(name) = &patch.scale_filter {
                let filter = value_of(&SCALE_FILTERS, name).ok_or_else(|| anyhow!("크기 조절 필터를 알 수 없습니다."))?;
                obs::obs_sceneitem_set_scale_filter(item, filter);
            }
            if let Some(name) = &patch.blend_method {
                let method = value_of(&METHODS, name).ok_or_else(|| anyhow!("혼합 방식을 알 수 없습니다."))?;
                obs::obs_sceneitem_set_blending_method(item, method);
            }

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
                    obs::obs_sceneitem_set_transition_duration(item, show, ms.clamp(50, 20000));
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
        let (scene, item) = self.item(id)?;
        unsafe {
            let own = rect_of(&scene, item);
            let (dx, dy) = match how {
                "left" => (-own.l, 0.0),
                "hcenter" => (cw / 2.0 - own.cx(), 0.0),
                "right" => (cw - own.r, 0.0),
                "top" => (0.0, -own.t),
                "vcenter" => (0.0, ch / 2.0 - own.cy()),
                "bottom" => (0.0, ch - own.b),
                _ => bail!("정렬 방법을 알 수 없습니다."),
            };
            shift_canvas(&scene, item, dx, dy);
            Ok(box_dto(&scene, item))
        }
    }

    /// 보이고 잠그지 않은 항목들의 사이를 같은 간격으로 벌린다. 양 끝 항목은 그대로 둔다.
    pub fn distribute_items(&mut self, horizontal: bool) -> anyhow::Result<()> {
        self.distribute_some(&[], horizontal)
    }

    /// [`Engine::distribute_items`] 와 같되, `ids` 가 셋 이상이면 그 항목들만 벌린다(여럿을 골랐을 때).
    pub fn distribute_some(&mut self, ids: &[i64], horizontal: bool) -> anyhow::Result<()> {
        let scene = self.edit_scene_or_err()?;
        let centre = |item| unsafe {
            let own = rect_of(&scene, item);
            if horizontal { own.cx() } else { own.cy() }
        };
        let chosen = ids.len() >= 3;
        let mut list: Vec<(*mut obs::obs_sceneitem_t, f32)> = items_of(&scene)
            .into_iter()
            .filter(|&item| unsafe {
                obs::obs_sceneitem_visible(item)
                    && !obs::obs_sceneitem_locked(item)
                    && (!chosen || ids.contains(&obs::obs_sceneitem_get_id(item)))
            })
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
                if horizontal {
                    shift_canvas(&scene, *item, delta, 0.0)
                } else {
                    shift_canvas(&scene, *item, 0.0, delta)
                }
            }
        }
        Ok(())
    }

    /// 항목을 감싸는 네모의 왼쪽 위가 `(x, y)` 에 오도록 옮긴다. `snap` 이 0 보다 크면 그 거리 안의
    /// 화면 가장자리·가운데, 다른 항목의 가장자리에 붙이고 맞춤선을 보여 준다.
    pub fn move_item_to(&mut self, id: i64, x: f32, y: f32, snap: f32) -> anyhow::Result<BoxDto> {
        let (cw, ch) = self.canvas_size(self.layout);
        let (scene, item) = self.item(id)?;
        let opts = SnapOpts { distance: snap.max(0.0), screen: true, sources: true, center: true };
        let others = unsafe { self.other_rects(&scene, &[id]) };
        let (dto, guides) = unsafe {
            let own = rect_of(&scene, item);
            let (dx, dy) = (x - own.l, y - own.t);
            let mut guides = Vec::new();
            if dx.is_finite() && dy.is_finite() {
                let moved = Rect { l: own.l + dx, t: own.t + dy, r: own.r + dx, b: own.b + dy };
                let found = crate::geom::snap_move(moved, (cw as f32, ch as f32), &others, &opts);
                shift_canvas(&scene, item, dx + found.dx, dy + found.dy);
                guides = found.guides;
            }
            (box_dto(&scene, item), guides)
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
