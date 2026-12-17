//! 단축키를 걸 수 있는 대상(장면, 장면 항목, 소리 소스, 필터, 영상 소스)의 목록과
//! 단축키만 쓰는 조작.
//!
//! 화면이 쓰는 조작은 "지금 편집 중인 장면"만 다루지만, 단축키는 어느 장면을 보고 있든 걸어 둔
//! 대상을 바꿔야 한다. 그래서 대상을 순번이나 이름 대신 고유값(uuid, 항목 번호)으로 찾는다.

use std::ffi::c_void;
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde::Serialize;

use crate::items::{group_items, items_of, source_by_uuid};
use crate::raw::{obs, Source};
use crate::Engine;

#[derive(Serialize, Clone)]
pub struct NamedTarget {
    pub uuid: String,
    pub name: String,
}

#[derive(Serialize, Clone)]
pub struct ItemTarget {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize, Clone)]
pub struct SceneTarget {
    pub uuid: String,
    pub name: String,
    /// 이 장면에 놓인 항목. 묶음 안의 것도 들어 있고, 화면에서 맨 위에 그려지는 것부터 나온다.
    pub items: Vec<ItemTarget>,
}

#[derive(Serialize, Clone)]
pub struct FilterTarget {
    /// 필터가 걸린 소스.
    pub source: String,
    pub source_name: String,
    pub uuid: String,
    pub name: String,
}

/// 단축키를 걸 수 있는 것 전부.
#[derive(Serialize, Clone, Default)]
pub struct HotkeyTargets {
    pub scenes: Vec<SceneTarget>,
    /// 소리가 나는 소스(믹서에 나오는 것).
    pub audio: Vec<NamedTarget>,
    pub filters: Vec<FilterTarget>,
    /// 재생을 조작할 수 있는 소스(영상 파일, 재생 목록).
    pub media: Vec<NamedTarget>,
}

/// 단축키가 "지금 해당되는 동작인지" 가릴 때 보는 상태. OBS 는 시작·중지에 같은 키를 주면
/// 지금 상태에 맞는 쪽만 실행해서 토글처럼 움직인다.
#[derive(Clone, Copy, Default)]
pub struct HotkeyStatus {
    pub streaming: bool,
    pub recording: bool,
    pub paused: bool,
    pub replay: bool,
    pub camera: bool,
    pub studio: bool,
}

unsafe extern "C" fn collect_filter(_parent: *mut obs::obs_source_t, child: *mut obs::obs_source_t, param: *mut c_void) {
    if let Some(source) = Source::from_borrowed(child) {
        (*(param as *mut Vec<Source>)).push(source);
    }
}

fn filters_of(source: &Source) -> Vec<Source> {
    let mut out: Vec<Source> = Vec::new();
    unsafe {
        obs::obs_source_enum_filters(source.ptr(), Some(collect_filter), &mut out as *mut Vec<_> as *mut c_void);
    }
    out
}

/// 장면의 항목 전부(묶음 안의 것 포함). 포인터는 장면을 건드리기 전까지만 쓴다.
fn all_items(scene: &Source) -> Vec<*mut obs::obs_sceneitem_t> {
    let mut out = Vec::new();
    for item in items_of(scene) {
        out.push(item);
        out.extend(group_items(item));
    }
    out
}

impl Engine {
    pub fn hotkey_status(&self) -> HotkeyStatus {
        HotkeyStatus {
            streaming: self.outputs.streaming(),
            recording: self.outputs.recording(),
            paused: self.outputs.recording_paused(),
            replay: self.outputs.replay_seconds().is_some(),
            camera: self.outputs.camera_active(),
            studio: self.program.is_some(),
        }
    }

    pub fn hotkey_targets(&self) -> HotkeyTargets {
        let mut out = HotkeyTargets::default();
        let mut seen: Vec<String> = Vec::new();
        let mut note = |out: &mut HotkeyTargets, source: &Source| {
            let uuid = source.uuid();
            if seen.contains(&uuid) {
                return;
            }
            seen.push(uuid.clone());
            let name = source.name();
            for filter in filters_of(source) {
                out.filters.push(FilterTarget {
                    source: uuid.clone(),
                    source_name: name.clone(),
                    uuid: filter.uuid(),
                    name: filter.name(),
                });
            }
            if source.flags() & obs::OBS_SOURCE_CONTROLLABLE_MEDIA != 0 {
                out.media.push(NamedTarget { uuid: uuid.clone(), name: name.clone() });
            }
            if source.has_audio() && !source.is_scene() {
                out.audio.push(NamedTarget { uuid, name });
            }
        };
        for scene in &self.scenes {
            let mut items: Vec<ItemTarget> = all_items(scene)
                .into_iter()
                .filter_map(|item| unsafe {
                    let source = Source::from_borrowed(obs::obs_sceneitem_get_source(item))?;
                    Some(ItemTarget { id: obs::obs_sceneitem_get_id(item), name: source.name() })
                })
                .collect();
            items.reverse();
            out.scenes.push(SceneTarget { uuid: scene.uuid(), name: scene.name(), items });
            note(&mut out, scene);
        }
        // 장면에 놓이지 않은 소리 장치(데스크톱 소리, 마이크)도 입력 목록에 있다.
        for source in crate::audio::all_inputs() {
            note(&mut out, &source);
        }
        out
    }

    /// 고유값으로 장면 번호를 찾는다. 장면 순서나 이름이 바뀌어도 같은 장면을 가리킨다.
    pub fn scene_index_by_uuid(&self, uuid: &str) -> Option<usize> {
        self.scenes.iter().position(|s| s.uuid() == uuid)
    }

    /// 지금 보고 있지 않은 장면의 항목도 보이거나 숨긴다. 바뀌었으면 true.
    pub fn set_scene_item_visible(&mut self, scene: &str, id: i64, on: bool) -> anyhow::Result<bool> {
        let scene = self
            .scenes
            .iter()
            .find(|s| s.uuid() == scene)
            .ok_or_else(|| anyhow!("그 장면이 없습니다."))?;
        for item in all_items(scene) {
            unsafe {
                if obs::obs_sceneitem_get_id(item) == id {
                    if obs::obs_sceneitem_visible(item) == on {
                        return Ok(false);
                    }
                    obs::obs_sceneitem_set_visible(item, on);
                    return Ok(true);
                }
            }
        }
        bail!("그 소스는 이 장면에 없습니다.")
    }

    /// 장면 항목이 지금 보이는지. 없으면 None.
    pub fn scene_item_visible(&self, scene: &str, id: i64) -> Option<bool> {
        let scene = self.scenes.iter().find(|s| s.uuid() == scene)?;
        all_items(scene)
            .into_iter()
            .find(|&item| unsafe { obs::obs_sceneitem_get_id(item) } == id)
            .map(|item| unsafe { obs::obs_sceneitem_visible(item) })
    }

    pub fn source_muted(&self, uuid: &str) -> Option<bool> {
        Source::by_uuid(uuid).map(|s| unsafe { obs::obs_source_muted(s.ptr()) })
    }

    pub fn filter_enabled(&self, source: &str, filter: &str) -> Option<bool> {
        let source = Source::by_uuid(source)?;
        filters_of(&source)
            .into_iter()
            .find(|f| f.uuid() == filter)
            .map(|f| unsafe { obs::obs_source_enabled(f.ptr()) })
    }

    /// 재생 목록의 다음(`next`)이나 이전 것으로 넘긴다.
    pub fn media_skip(&mut self, uuid: &str, next: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        if source.flags() & obs::OBS_SOURCE_CONTROLLABLE_MEDIA == 0 {
            bail!("재생을 조작할 수 없는 소스입니다.");
        }
        unsafe {
            if next {
                obs::obs_source_media_next(source.ptr());
            } else {
                obs::obs_source_media_previous(source.ptr());
            }
        }
        Ok(())
    }

    /// 편집 중인 장면에서 고른 항목의 소스. 고른 것이 없으면 None.
    pub fn selected_source(&self) -> Option<String> {
        if self.selected == 0 {
            return None;
        }
        let (_scene, item) = self.item(self.selected).ok()?;
        unsafe { Source::from_borrowed(obs::obs_sceneitem_get_source(item)) }.map(|s| s.uuid())
    }

    /// 송출을 바로 끊는다. 송출 지연에 쌓여 있던 화면은 내보내지 않고 버린다.
    pub fn force_stop_stream(&mut self) -> anyhow::Result<()> {
        crate::frontend::about_to(0, false);
        self.outputs.stop_stream(Duration::ZERO).inspect_err(|_| crate::frontend::failed(0))
    }

    /// 편집 중인 장면에서 이 이름의 항목을 모두 반대로 뒤집는다(예전 방식 단축키 `vis:<이름>`).
    pub fn toggle_items_named(&mut self, name: &str) -> anyhow::Result<usize> {
        let scene = self.edit_scene_or_err()?;
        let mut count = 0;
        for item in items_of(&scene) {
            unsafe {
                let Some(source) = Source::from_borrowed(obs::obs_sceneitem_get_source(item)) else {
                    continue;
                };
                if source.name() == name {
                    obs::obs_sceneitem_set_visible(item, !obs::obs_sceneitem_visible(item));
                    count += 1;
                }
            }
        }
        Ok(count)
    }
}
