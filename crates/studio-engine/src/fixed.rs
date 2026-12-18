//! A private scene has no program transition, canvas twins or global overlays.
//! Store source visibility per scene. Only the actual program drives the isolated mix.
use crate::items::{info_of, items_of};
use crate::raw::{obs, v2, Source};
use crate::{vcam::CameraView, Engine, Layout};
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use std::ptr;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct FixedPick {
    pub id: i64,
    pub uuid: String,
    pub name: String,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct SceneRoutes {
    // The encoder dimensions stay the same when switching scenes.
    portrait: bool,
    // Scene UUID -> source UUID -> permitted input identity. Empty means explicitly off.
    scenes: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

#[derive(Serialize)]
pub struct SourceRoute {
    pub uuid: String,
    pub name: String,
    pub enabled: bool,
    pub visible: bool,
    pub reason: Option<&'static str>,
}

pub(crate) struct FixedScene {
    scene: Source,
    size: (u32, u32),
    picks: Vec<FixedPick>,
    stamp: Vec<ItemStamp>,
    origin: String,
}

#[derive(PartialEq)]
struct ItemStamp {
    id: i64,
    pos: (f32, f32),
    scale: (f32, f32),
    bounds: (f32, f32),
    rotation: f32,
    align: (u32, u32, i32, bool),
    crop: [i32; 4],
    blend: (i32, i32),
}

unsafe fn stamp(item: *mut obs::obs_sceneitem_t) -> ItemStamp {
    use crate::raw::xy;
    let t = info_of(item);
    let mut crop = std::mem::zeroed();
    obs::obs_sceneitem_get_crop(item, &mut crop);
    ItemStamp {
        id: obs::obs_sceneitem_get_id(item),
        pos: xy(&t.pos),
        scale: xy(&t.scale),
        bounds: xy(&t.bounds),
        rotation: t.rot,
        align: (
            t.alignment,
            t.bounds_alignment,
            t.bounds_type,
            t.crop_to_bounds,
        ),
        crop: [crop.left, crop.top, crop.right, crop.bottom],
        blend: (
            obs::obs_sceneitem_get_blending_mode(item),
            obs::obs_sceneitem_get_blending_method(item),
        ),
    }
}

// Only exact built-in pages can opt in. No user-provided URL parsing, redirects,
// local file paths or source names are used to authorize a browser source.
fn supported_overlay(url: &str) -> bool {
    matches!(
        url.strip_prefix("http://localhost:18191/overlay/"),
        Some(
            "unified-chat?page=chat"
                | "donation-alert?page=alert"
                | "donation-alert?page=roulette"
                | "point-gauge?page=goal"
                | "viewer-count?page=viewer"
                | "led-board?page=notice"
                | "led-board?page=board"
                | "text-subtitle?page=textsub"
                | "countdown?page=countdown"
                | "led-board?page=timer"
                | "wheel?page=wheel"
                | "bingo?page=bingo"
                | "vote?page=vote"
                | "banner?page=banner"
                | "blind-screen?page=panic"
        )
    )
}

fn identity(s: &Source) -> Result<String, &'static str> {
    if !s.has_video()
        || unsafe { obs::obs_source_removed(s.ptr()) || obs::obs_source_filter_count(s.ptr()) != 0 }
    {
        return Err("필터가 있거나 사용할 수 없는 소스");
    }
    let kind = s.kind();
    match kind.as_str() {
        "browser_source" => {
            let data = s.settings();
            let url = data.get_str("url");
            if data.get_bool("is_local_file") || !supported_overlay(&url) {
                return Err("순위표와 확인되지 않은 웹 소스는 TikTok에서 차단됩니다.");
            }
            Ok(url)
        }
        "dshow_input" => {
            let id = s.settings().get_str("video_device_id").to_lowercase();
            if id.is_empty()
                || ["virtual", "가상", "obs-camera", "obs camera"]
                    .iter()
                    .any(|word| id.contains(word))
            {
                return Err("가상 카메라 또는 미설정 장치");
            }
            Ok(id)
        }
        "color_source" | "image_source" | "text_gdiplus" | "text_ft2_source" => Ok(kind),
        "ffmpeg_source" if s.settings().get_bool("is_local_file") => Ok(kind),
        _ => Err("화면 재캡처 또는 확인할 수 없는 소스"),
    }
}

impl Engine {
    fn enabled_for(&self, key: &str, s: &Source, identity: &str) -> bool {
        match self.routes.scenes.get(key).and_then(|m| m.get(&s.uuid())) {
            Some(value) => !value.is_empty() && value == identity,
            None => matches!(s.kind().as_str(), "dshow_input" | "color_source"),
        }
    }

    pub fn route_id(&self) -> String {
        self.scenes
            .get(self.current)
            .map(Source::uuid)
            .unwrap_or_default()
    }

    pub fn source_routes(&self) -> Vec<SourceRoute> {
        let Some(scene) = self.edit_scene() else {
            return vec![];
        };
        let key = self.route_id();
        let mut seen = std::collections::HashSet::new();
        items_of(&scene)
            .into_iter()
            .rev()
            .filter_map(|item| unsafe {
                let s = Source::from_borrowed(obs::obs_sceneitem_get_source(item))?;
                if !s.has_video() || !seen.insert(s.uuid()) {
                    return None;
                }
                let policy = identity(&s);
                Some(SourceRoute {
                    uuid: s.uuid(),
                    name: s.name(),
                    visible: obs::obs_sceneitem_visible(item),
                    enabled: policy
                        .as_ref()
                        .is_ok_and(|value| self.enabled_for(&key, &s, value)),
                    reason: policy.err(),
                })
            })
            .collect()
    }

    pub fn set_source_route(&mut self, scene: &str, uuid: &str, on: bool) -> Result<()> {
        ensure!(
            !scene.is_empty() && scene == self.route_id(),
            "장면이 바뀌었습니다. 다시 선택하세요."
        );
        let origin = self.edit_scene_or_err()?;
        let s = items_of(&origin)
            .into_iter()
            .find_map(|item| unsafe {
                Source::from_borrowed(obs::obs_sceneitem_get_source(item))
                    .filter(|s| s.uuid() == uuid)
            })
            .ok_or_else(|| anyhow!("장면에서 소스를 찾을 수 없습니다."))?;
        let value = if on {
            identity(&s).map_err(|msg| anyhow!(msg))?
        } else {
            String::new()
        };
        self.routes
            .scenes
            .entry(scene.into())
            .or_default()
            .insert(uuid.into(), value);
        self.check_fixed();
        Ok(())
    }

    // Detach the live browser before a URL or local file change can reach OBS.
    pub(crate) fn revoke_overlay(&mut self, uuid: &str) {
        for entries in self.routes.scenes.values_mut() {
            entries.remove(uuid);
        }
        self.check_fixed();
    }

    fn route_size(&self, portrait: bool) -> (u32, u32) {
        let (w, h) = self.canvas_size(Layout::Main);
        if portrait {
            (w.min(h), w.max(h))
        } else {
            (w.max(h), w.min(h))
        }
    }

    fn build_fixed(
        &self,
        origin: &Source,
        picks: &[FixedPick],
        portrait: bool,
    ) -> Result<FixedScene> {
        ensure!(!picks.is_empty(), "TikTok에 보낼 소스를 선택하세요.");
        let size = self.route_size(portrait);
        let from = origin.size();
        ensure!(from.0 > 0 && from.1 > 0, "장면 크기를 확인하세요.");
        let mut stamps = Vec::new();
        let mut selected = Vec::new();
        let scene = unsafe {
            let raw = obs::obs_scene_create_private(c"hook_fixed".as_ptr());
            ensure!(!raw.is_null(), "TikTok 화면을 만들 수 없습니다.");
            let holder = Source::from_owned(obs::obs_scene_get_source(raw))
                .ok_or_else(|| anyhow!("TikTok 화면을 만들 수 없습니다."))?;
            // Load only dimensions on a fresh private scene, before adding verified items.
            let config = holder.settings();
            config.set_bool("custom_size", true);
            config.set_int("cx", size.0 as i64);
            config.set_int("cy", size.1 as i64);
            obs::obs_source_load2(holder.ptr());
            ensure!(
                holder.size() == size,
                "TikTok 화면 크기를 확인하지 못했습니다."
            );
            for item in items_of(origin) {
                let id = obs::obs_sceneitem_get_id(item);
                let Some(pick) = picks.iter().find(|p| p.id == id) else {
                    continue;
                };
                let src = Source::from_borrowed(obs::obs_sceneitem_get_source(item))
                    .ok_or_else(|| anyhow!("소스가 사라졌습니다."))?;
                ensure!(
                    src.uuid() == pick.uuid
                        && obs::obs_sceneitem_visible(item)
                        && identity(&src).is_ok(),
                    "선택한 소스를 확인할 수 없습니다. TikTok 화면을 다시 설정하세요."
                );
                let copy = obs::obs_scene_add(raw, src.ptr());
                ensure!(!copy.is_null(), "TikTok 화면에 소스를 추가하지 못했습니다.");
                let mut crop = std::mem::zeroed();
                obs::obs_sceneitem_get_crop(item, &mut crop);
                obs::obs_sceneitem_set_crop(copy, &crop);
                if size != from
                    && matches!(src.kind().as_str(), "dshow_input" | "color_source")
                {
                    obs::obs_sceneitem_set_bounds_type(
                        copy,
                        obs::obs_bounds_type_OBS_BOUNDS_SCALE_OUTER,
                    );
                    obs::obs_sceneitem_set_bounds_alignment(copy, 0);
                    obs::obs_sceneitem_set_bounds(copy, &v2(size.0 as f32, size.1 as f32));
                } else {
                    let mut info = info_of(item);
                    if size != from {
                        use crate::raw::xy;
                        let (w, h) = (size.0 as f32, size.1 as f32);
                        let (a, b) = (from.0 as f32, from.1 as f32);
                        let k = (w / a).min(h / b);
                        let (x, y) = xy(&info.pos);
                        info.pos = v2(x * k + (w - a * k) / 2.0, y * k + (h - b * k) / 2.0);
                        let (sx, sy) = xy(&info.scale);
                        info.scale = v2(sx * k, sy * k);
                        let (bx, by) = xy(&info.bounds);
                        info.bounds = v2(bx * k, by * k);
                    }
                    obs::obs_sceneitem_set_info2(copy, &info);
                    obs::obs_sceneitem_set_blending_mode(
                        copy,
                        obs::obs_sceneitem_get_blending_mode(item),
                    );
                    obs::obs_sceneitem_set_blending_method(
                        copy,
                        obs::obs_sceneitem_get_blending_method(item),
                    );
                }
                stamps.push(stamp(item));
                selected.push(FixedPick {
                    id,
                    uuid: src.uuid(),
                    name: src.name(),
                });
            }
            holder
        };
        ensure!(
            selected.len() == picks.len(),
            "장면이 바뀌었습니다. TikTok 소스를 다시 선택하세요."
        );
        Ok(FixedScene {
            scene,
            origin: origin.uuid(),
            stamp: stamps,
            size,
            picks: selected,
        })
    }

    pub fn set_fixed(&mut self, portrait: bool) -> Result<()> {
        ensure!(
            !self.streaming() || self.routes.portrait == portrait,
            "송출 중에는 TikTok 방향을 바꿀 수 없습니다."
        );
        self.routes.portrait = portrait;
        self.check_fixed();
        Ok(())
    }

    pub fn fixed_preview(&self, portrait: bool) -> Result<Vec<u8>> {
        let (origin, picks, _) = self
            .scene_mix(self.current, portrait)
            .ok_or_else(|| anyhow!("TikTok에 표시할 영상이 없습니다."))?;
        let fixed = self.build_fixed(&origin, &picks, portrait)?;
        let (w, h) = fixed.size;
        let edge = |value: u32| (480 * value / w.max(h)).max(1);
        unsafe { crate::media::grab(ptr::null_mut(), fixed.scene.ptr(), edge(w), edge(h)) }
    }

    pub(crate) fn fixed_size(&self) -> crate::Size {
        let (width, height) = self.route_size(self.routes.portrait);
        crate::Size { width, height }
    }

    pub(crate) fn fixed_picks(&self) -> Vec<FixedPick> {
        self.fixed
            .as_ref()
            .map(|f| f.picks.clone())
            .unwrap_or_default()
    }

    pub(crate) fn clear_fixed(&mut self) {
        self.outputs.show_separate(None);
        self.fixed = None;
        self.routes = SceneRoutes::default();
    }

    fn scene_mix(
        &self,
        idx: usize,
        portrait: bool,
    ) -> Option<(Source, Vec<FixedPick>, Vec<ItemStamp>)> {
        let main = self.scenes.get(idx)?;
        let key = main.uuid();
        let origin = if portrait && self.vertical.is_some() {
            self.vertical_scene(idx)?
        } else {
            main.clone()
        };
        let mut stamps = Vec::new();
        let mut picks = Vec::new();
        for item in items_of(&origin) {
            unsafe {
                if !obs::obs_sceneitem_visible(item) {
                    continue;
                }
                let src = Source::from_borrowed(obs::obs_sceneitem_get_source(item))?;
                let Ok(token) = identity(&src) else { continue };
                if !self.enabled_for(&key, &src, &token) {
                    continue;
                }
                picks.push(FixedPick {
                    id: obs::obs_sceneitem_get_id(item),
                    uuid: src.uuid(),
                    name: src.name(),
                });
                stamps.push(stamp(item));
            }
        }
        (!picks.is_empty()).then_some((origin, picks, stamps))
    }

    pub(crate) fn check_fixed(&mut self) {
        let portrait = self.routes.portrait;
        let next = if self.tr.black {
            None
        } else {
            self.scene_mix(self.program_index(), portrait)
        };
        if let Some((origin, picks, stamps)) = next {
            if self.fixed.as_ref().is_some_and(|f| {
                f.origin == origin.uuid()
                    && f.size == self.route_size(portrait)
                    && f.stamp == stamps
                    && f.picks == picks
            }) {
                return;
            }
            if let Ok(scene) = self.build_fixed(&origin, &picks, portrait) {
                self.outputs.show_separate(Some(&scene.scene));
                self.fixed = Some(scene);
                return;
            }
        }
        if self.fixed.take().is_some() {
            self.outputs.show_separate(None);
            if self.outputs.separate_active() && !self.tr.black {
                self.notice =
                    Some("TikTok 화면을 확인하세요. 이 장면은 검은 화면으로 송출 중입니다.".into());
            }
        }
    }

    pub(crate) fn fixed_view(&self) -> Result<CameraView> {
        let f = self
            .fixed
            .as_ref()
            .ok_or_else(|| anyhow!("현재 출력 장면의 TikTok 화면을 먼저 설정하세요."))?;
        let view = CameraView::with_size(Some(f.size))?;
        view.show(Some(&f.scene));
        Ok(view)
    }
}

#[test]
fn only_explicit_yukke_pages_can_be_shared() {
    let base = "http://localhost:18191/overlay/";
    assert!(supported_overlay(&format!(
        "{base}countdown?page=countdown"
    )));
    for page in [
        "excel-board?page=excel",
        "excel-board?page=excelgame",
        "rotator?page=rotator",
        "led-board?page=notice&page=excel",
        "rank-web?page=webrank",
        "unified-chat?page=chat#excel",
    ] {
        assert!(!supported_overlay(&format!("{base}{page}")));
    }
    assert!(!supported_overlay(
        "https://example.test/overlay/countdown?page=countdown"
    ));
}
