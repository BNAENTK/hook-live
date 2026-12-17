//! 실행 취소와 다시 실행.
//!
//! 되돌릴 지점은 소스 전체를 저장 파일과 같은 모양으로 떠 둔 것이다(장면 안의 배치, 소스 설정,
//! 필터까지 들어 있다). 되돌릴 때는 그때 있던 소스를 다시 만들고, 장면을 그때 모습으로 다시 읽히고,
//! 그 뒤에 생긴 것을 지운다. 일마다 반대 동작을 따로 짜지 않아도 되어 빠뜨리는 것이 없다.
//!
//! 되돌리지 않는 것: 음량·음소거, 필터를 고친 것(지운 소스를 되살릴 때는 필터도 같이 돌아온다),
//! 늘 켜져 있는 소리 장치를 넣고 뺀 것.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

use anyhow::anyhow;

use crate::audio::{channel_source, DESKTOP_CHANNELS, MIC_CHANNELS};
use crate::raw::{obs, Data, DataArray, Source};
use crate::{drain_destroy_queue, new_scene, unique_name, Engine};

/// 남겨 두는 지점 수.
const LIMIT: usize = 40;
/// 같은 일이 이 시간 안에 이어지면 한 번으로 친다(끌어 옮기기, 설정 값 연달아 바꾸기).
const MERGE: Duration = Duration::from_millis(900);

pub(crate) struct Point {
    pub label: String,
    /// `{"sources": [...]}`
    json: String,
    /// 장면 목록 순서(uuid).
    scenes: Vec<String>,
    held: Vec<String>,
    /// 그때 늘 켜져 있던 소리 장치. 되돌릴 때 건드리지 않는다.
    globals: Vec<String>,
    current: usize,
    /// 플러그인이 맡긴 되돌리기. 있으면 위의 상태 대신 플러그인의 함수를 부른다.
    action: Option<crate::frontend::UndoAction>,
}

unsafe extern "C" fn keep_all(_data: *mut c_void, _source: *mut obs::obs_source_t) -> bool {
    true
}

unsafe extern "C" fn on_loaded(data: *mut c_void, source: *mut obs::obs_source_t) {
    if let Some(source) = Source::from_borrowed(source) {
        (*(data as *mut Vec<Source>)).push(source);
    }
}

fn saved_sources() -> Option<DataArray> {
    unsafe { DataArray::from_owned(obs::obs_save_sources_filtered(Some(keep_all), ptr::null_mut())) }
}

fn global_uuids() -> Vec<String> {
    DESKTOP_CHANNELS
        .iter()
        .chain(MIC_CHANNELS.iter())
        .filter_map(|&ch| channel_source(ch))
        .map(|s| s.uuid())
        .collect()
}

fn is_scene_like(source: &Source) -> bool {
    matches!(source.id().as_str(), "scene" | "group")
}

/// 저장된 소스 하나에 든 필터 목록을 글로. 두 시점의 필터가 같은지 견줄 때 쓴다.
fn filters_json(entry: &Data) -> String {
    match entry.get_array("filters") {
        Some(filters) if !filters.is_empty() => {
            let holder = Data::new();
            holder.set_array("filters", &filters);
            holder.json()
        }
        _ => String::new(),
    }
}

/// 소스의 필터를 모두 떼고 저장된 모습대로 다시 건다. libobs 가 소스를 읽을 때와 같은 순서다.
fn rebuild_filters(source: &Source, entry: &Data) {
    for filter in crate::items::filters_of(source) {
        unsafe { obs::obs_source_filter_remove(source.ptr(), filter.ptr()) };
    }
    // 뗀 필터가 다 지워져야 같은 uuid 로 다시 만들 수 있다.
    drain_destroy_queue();
    let Some(filters) = entry.get_array("filters") else {
        return;
    };
    for idx in 0..filters.len() {
        let Some(saved) = filters.item(idx) else {
            continue;
        };
        // 소스를 만드는 일은 다른 소스와 같이 UI 스레드에서 한다.
        let made = crate::ui::run_sync(|| unsafe { Source::from_owned(obs::obs_load_private_source(saved.as_ptr())) });
        if let Some(filter) = made {
            unsafe { obs::obs_source_filter_add(source.ptr(), filter.ptr()) };
        }
    }
}

impl Engine {
    fn capture(&self, label: &str) -> Option<Point> {
        let root = Data::new();
        root.set_array("sources", &saved_sources()?);
        Some(Point {
            label: label.to_string(),
            json: root.json(),
            scenes: self.scenes.iter().map(Source::uuid).collect(),
            held: self.held.iter().map(Source::uuid).collect(),
            globals: global_uuids(),
            current: self.current,
            action: None,
        })
    }

    /// 플러그인이 맡긴 되돌리기를 줄에 넣는다(OBS 의 `obs_frontend_add_undo_redo_action`).
    pub(crate) fn push_plugin_undo(&mut self, action: crate::frontend::UndoAction) {
        // 되풀이해도 되는 일(끌어서 값을 바꾸는 것)이 같은 이름으로 바로 이어지면 한 번으로 친다: 되돌릴 때는
        // 처음 것의 "되돌리기"를, 다시 할 때는 마지막 것의 "다시 하기"를 쓴다(OBS 와 같다).
        let action = match self.undo.last_mut().and_then(|p| p.action.as_mut()) {
            Some(last) if self.redo.is_empty() => match last.absorb(action) {
                None => return,
                Some(action) => action,
            },
            _ => action,
        };
        self.undo.push(Point {
            label: action.label.clone(),
            json: String::new(),
            scenes: Vec::new(),
            held: Vec::new(),
            globals: Vec::new(),
            current: self.current,
            action: Some(action),
        });
        if self.undo.len() > LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.last_mark = None;
    }

    /// 지금 상태를 되돌릴 지점으로 남긴다. 무언가를 바꾸기 **전에** 부른다.
    /// `key` 가 같은 일이 바로 이어지면 지점을 새로 만들지 않는다. 새로 만들었으면 `true`.
    pub fn mark(&mut self, label: &str, key: &str) -> bool {
        let now = Instant::now();
        if let Some((last, at)) = &mut self.last_mark {
            if last == key && now.duration_since(*at) < MERGE {
                *at = now;
                return false;
            }
        }
        let Some(point) = self.capture(label) else {
            return false;
        };
        self.undo.push(point);
        if self.undo.len() > LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.last_mark = Some((key.to_string(), now));
        true
    }

    /// 방금 남긴 지점을 버린다. 바꾸려던 일이 실패했을 때 쓴다.
    pub fn unmark(&mut self) {
        self.undo.pop();
        self.last_mark = None;
    }

    /// 되돌릴 지점을 모두 버린다. 장면 묶음을 통째로 바꿨을 때 쓴다.
    pub fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.last_mark = None;
    }

    pub fn undo(&mut self) -> anyhow::Result<()> {
        let point = self.undo.pop().ok_or_else(|| anyhow!("되돌릴 것이 없습니다."))?;
        self.last_mark = None;
        if let Some(action) = &point.action {
            action.run(true);
            self.redo.push(point);
            return Ok(());
        }
        let now = self.capture(&point.label);
        match self.restore(&point) {
            Ok(()) => {
                self.redo.extend(now);
                Ok(())
            }
            Err(e) => {
                self.undo.push(point);
                Err(e)
            }
        }
    }

    pub fn redo(&mut self) -> anyhow::Result<()> {
        let point = self.redo.pop().ok_or_else(|| anyhow!("다시 실행할 것이 없습니다."))?;
        self.last_mark = None;
        if let Some(action) = &point.action {
            action.run(false);
            self.undo.push(point);
            return Ok(());
        }
        let now = self.capture(&point.label);
        match self.restore(&point) {
            Ok(()) => {
                self.undo.extend(now);
                Ok(())
            }
            Err(e) => {
                self.redo.push(point);
                Err(e)
            }
        }
    }

    fn restore(&mut self, point: &Point) -> anyhow::Result<()> {
        let root = Data::from_json(&point.json)
            .ok_or_else(|| anyhow!("되돌릴 상태를 읽지 못했습니다."))?;
        let saved = root
            .get_array("sources")
            .ok_or_else(|| anyhow!("되돌릴 상태가 비어 있습니다."))?;
        // 방금 지운 것이 아직 지워지는 중이면 같은 uuid 로 다시 만들 때 엉킨다.
        drain_destroy_queue();

        // 지금 있는 소스. 참조를 들고 있어야 장면을 다시 읽히는 동안 소스가 사라지지 않는다.
        // 지금의 필터 모습도 같이 적어 둔다. 그때와 다를 때만 필터를 다시 만든다.
        let mut now_filters: HashMap<String, String> = HashMap::new();
        let alive: Vec<Source> = saved_sources()
            .map(|arr| {
                (0..arr.len())
                    .filter_map(|i| arr.item(i))
                    .filter_map(|entry| {
                        let source = Source::by_uuid(&entry.get_str("uuid"))?;
                        now_filters.insert(source.uuid(), filters_json(&entry));
                        Some(source)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let by_uuid: HashMap<String, &Source> = alive.iter().map(|s| (s.uuid(), s)).collect();
        let globals: HashSet<String> = global_uuids().into_iter().chain(point.globals.iter().cloned()).collect();

        // 그리기 콜백이 곧 사라질 항목을 찾지 않게 한다.
        self.selected = 0;
        self.edits.picked.clear();
        self.edits.drag = None;
        {
            let mut state = self.shared.lock();
            state.item = 0;
            state.items.clear();
            state.band = None;
            state.guides.clear();
        }

        let mut wanted: HashSet<String> = HashSet::new();
        let mut existing: Vec<(&Source, Data)> = Vec::new();
        let missing = DataArray::new();
        for idx in 0..saved.len() {
            let Some(entry) = saved.item(idx) else {
                continue;
            };
            let uuid = entry.get_str("uuid");
            match by_uuid.get(&uuid) {
                Some(source) => existing.push((source, entry)),
                None if globals.contains(&uuid) => {}
                None => missing.push(&entry),
            }
            wanted.insert(uuid);
        }

        // 그때 없던 것을 먼저 지운다. 이름이 겹치지 않게 하려는 것이다.
        for source in &alive {
            let uuid = source.uuid();
            if !wanted.contains(&uuid) && !globals.contains(&uuid) {
                source.remove();
            }
        }
        for (source, entry) in &existing {
            let name = entry.get_str("name");
            if !name.is_empty() && source.name() != name {
                source.set_name(&name);
            }
        }

        let mut created: Vec<Source> = Vec::new();
        if !missing.is_empty() {
            crate::ui::run_sync(|| unsafe {
                obs::obs_load_sources(
                    missing.as_ptr(),
                    Some(on_loaded),
                    &mut created as *mut Vec<_> as *mut c_void,
                );
            });
        }

        // 묶음을 먼저, 그다음 장면을 그때 모습으로 다시 읽힌다.
        for pass in ["group", "scene"] {
            for (source, entry) in existing.iter().filter(|(s, _)| s.id() == pass) {
                let settings = entry.get_obj("settings").unwrap_or_default();
                source.settings().replace_with(&settings);
                let private = entry.get_obj("private_settings").unwrap_or_default();
                source.private_settings().replace_with(&private);
                unsafe { obs::obs_source_load(source.ptr()) };
            }
        }
        for (source, entry) in existing.iter().filter(|(s, _)| !is_scene_like(s)) {
            let Some(settings) = entry.get_obj("settings") else {
                continue;
            };
            let current = source.settings();
            if current.json() != settings.json() {
                current.replace_with(&settings);
                source.update(&settings);
            }
        }
        // 필터(추가·삭제·순서·켜고 끄기·설정·이름)와 디인터레이스도 그때 모습으로 돌린다. 장면에 건 필터도 같다.
        for (source, entry) in &existing {
            let then = filters_json(entry);
            if now_filters.get(&source.uuid()).map(String::as_str) != Some(then.as_str()) {
                rebuild_filters(source, entry);
            }
            if !is_scene_like(source) {
                unsafe {
                    let mode = entry.get_int("deinterlace_mode") as obs::obs_deinterlace_mode;
                    if obs::obs_source_get_deinterlace_mode(source.ptr()) != mode {
                        obs::obs_source_set_deinterlace_mode(source.ptr(), mode);
                    }
                    let order = entry.get_int("deinterlace_field_order") as obs::obs_deinterlace_field_order;
                    if obs::obs_source_get_deinterlace_field_order(source.ptr()) != order {
                        obs::obs_source_set_deinterlace_field_order(source.ptr(), order);
                    }
                }
            }
        }

        let find = |uuids: &[String]| -> Vec<Source> {
            uuids
                .iter()
                .filter_map(|uuid| Source::by_uuid(uuid))
                .filter(Source::is_scene)
                .collect()
        };
        self.scenes = find(&point.scenes);
        self.held = find(&point.held);
        if self.scenes.is_empty() {
            self.scenes.push(new_scene(&unique_name("장면 1"))?);
        }
        unsafe {
            let main = obs::obs_get_main_canvas();
            for scene in &self.scenes {
                obs::obs_canvas_move_scene(obs::obs_scene_from_source(scene.ptr()), main);
            }
            let target = self.vertical.as_ref().map_or(main, |v| v.canvas);
            for scene in &self.held {
                obs::obs_canvas_move_scene(obs::obs_scene_from_source(scene.ptr()), target);
            }
            obs::obs_canvas_release(main);
        }
        let last = self.scenes.len() - 1;
        self.current = point.current.min(last);
        if let Some(program) = &mut self.program {
            *program = (*program).min(last);
        }
        self.apply_program(false);
        drop(created);
        Ok(())
    }
}
