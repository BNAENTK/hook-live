//! 장면 묶음을 파일로 저장하고 불러온다.
//!
//! 파일 모양은 OBS 의 장면 모음(`basic/scenes/*.json`)과 같게 한다. libobs 가 소스를 저장·복원하는
//! 함수를 그대로 쓰므로 필터, 음량, 위치가 모두 들어가고, OBS 에서 쓰던 파일도 같은 길로 읽힌다.

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

use anyhow::{anyhow, bail};

use crate::audio::{all_inputs, channel_source};
use crate::raw::{cs, obs, Data, DataArray, Source};
use crate::{drain_destroy_queue, frontend, new_scene, unique_name, Engine, VERTICAL_SUFFIX};

/// OBS 가 늘 켜져 있는 소리 장치를 저장하는 이름과 자리 번호.
const GLOBAL_AUDIO: [(&str, u32); 6] = [
    ("DesktopAudioDevice1", 1),
    ("DesktopAudioDevice2", 2),
    ("AuxAudioDevice1", 3),
    ("AuxAudioDevice2", 4),
    ("AuxAudioDevice3", 5),
    ("AuxAudioDevice4", 6),
];

/// `data` 에 든 소스는 저장 목록에서 뺀다(늘 켜져 있는 소리 장치는 따로 적는다).
unsafe extern "C" fn keep_source(data: *mut c_void, source: *mut obs::obs_source_t) -> bool {
    let skip = &*(data as *const Vec<*mut obs::obs_source_t>);
    !skip.contains(&source)
}

unsafe extern "C" fn on_loaded(data: *mut c_void, source: *mut obs::obs_source_t) {
    // 장면은 우리가 잡아 두지 않으면 불러오기가 끝날 때 사라진다.
    if let Some(source) = Source::from_borrowed(source) {
        if source.is_scene() {
            (*(data as *mut Vec<Source>)).push(source);
        }
    }
}

impl Engine {
    pub fn save_collection(&self, path: &Path) -> anyhow::Result<()> {
        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow!("저장 경로를 글자로 바꿀 수 없습니다."))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let root = Data::new();
        root.set_str("name", "HooK Live");
        if let Some(scene) = self.scenes.get(self.program_index()) {
            root.set_str("current_scene", &scene.name());
            root.set_str("current_program_scene", &scene.name());
        }
        let order = DataArray::new();
        for scene in &self.scenes {
            let entry = Data::new();
            entry.set_str("name", &scene.name());
            order.push(&entry);
        }
        root.set_array("scene_order", &order);
        let routes = Data::from_json(&serde_json::to_string(&self.routes)?)
            .ok_or_else(|| anyhow!("TikTok 장면 설정을 저장하지 못했습니다."))?;
        root.set_obj("hook_tiktok_scenes", &routes);

        let mut globals: Vec<Source> = Vec::new();
        for (key, channel) in GLOBAL_AUDIO {
            if let Some(source) = channel_source(channel) {
                if let Some(saved) = unsafe { Data::from_owned(obs::obs_save_source(source.ptr())) }
                {
                    root.set_obj(key, &saved);
                }
                globals.push(source);
            }
        }
        let skip: Vec<*mut obs::obs_source_t> = globals.iter().map(Source::ptr).collect();
        let sources = unsafe {
            DataArray::from_owned(obs::obs_save_sources_filtered(
                Some(keep_source),
                &skip as *const Vec<_> as *mut c_void,
            ))
        }
        .ok_or_else(|| anyhow!("소스를 저장하지 못했습니다."))?;
        root.set_array("sources", &sources);
        // 전환 목록, 지금 고른 전환, 빠른 전환(OBS 와 같은 이름으로 적는다).
        self.save_transitions(&root);
        // 플러그인이 장면 묶음에 같이 적어 두는 자료(OBS 와 같은 자리).
        let modules = Data::new();
        frontend::run_saves(&modules, true);
        root.set_obj("modules", &modules);

        let saved = unsafe {
            obs::obs_data_save_json_safe(
                root.as_ptr(),
                cs(path_str).as_ptr(),
                c"tmp".as_ptr(),
                c"bak".as_ptr(),
            )
        };
        if !saved {
            bail!("장면 묶음 파일을 쓰지 못했습니다: {}", path.display());
        }
        Ok(())
    }

    /// 파일에서 장면 묶음을 불러온다. 지금 있는 장면과 소스는 모두 지워진다.
    /// OBS 의 장면 모음 파일도 읽는다.
    pub fn load_collection(&mut self, path: &Path) -> anyhow::Result<()> {
        if self.outputs.any_active() {
            bail!("송출·녹화·다시보기·가상 카메라를 모두 중지한 뒤 불러올 수 있습니다.");
        }
        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow!("파일 경로를 글자로 바꿀 수 없습니다."))?;
        let root = Data::from_file(path_str)
            .ok_or_else(|| anyhow!("파일을 읽지 못했습니다: {}", path.display()))?;
        let sources = root
            .get_array("sources")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("장면 묶음 파일이 아닙니다."))?;
        // OBS 는 묶음(그룹)을 따로 적어 둔다. 같이 불러야 장면 안에서 제자리를 찾는다.
        if let Some(groups) = root.get_array("groups") {
            sources.append(&groups);
        }
        for idx in 0..sources.len() {
            // 다른 프로그램에서 만든 파일의 캔버스 번호는 여기서 뜻이 없다. 지우면 주 화면에 붙는다.
            if let Some(entry) = sources.item(idx) {
                unsafe { obs::obs_data_erase(entry.as_ptr(), c"canvas_uuid".as_ptr()) };
            }
        }

        frontend::fire(frontend::event::SCENE_COLLECTION_CHANGING);
        frontend::fire(frontend::event::SCENE_COLLECTION_CLEANUP);
        self.clear_all();
        let modules = root.get_obj("modules").unwrap_or_default();
        frontend::run_preloads(&modules);
        let mut loaded: Vec<Source> = Vec::new();
        // 소스는 OBS 처럼 화면 스레드에서 만든다(`Source::create` 의 설명 참고).
        crate::ui::run_sync(|| unsafe {
            obs::obs_load_sources(
                sources.as_ptr(),
                Some(on_loaded),
                &mut loaded as *mut Vec<_> as *mut c_void,
            );
            for (key, channel) in GLOBAL_AUDIO {
                if let Some(saved) = root.get_obj(key) {
                    if let Some(source) = Source::from_owned(obs::obs_load_source(saved.as_ptr())) {
                        obs::obs_set_output_source(channel, source.ptr());
                    }
                }
            }
        });

        // 세로 화면용 짝은 목록에 내놓지 않고 살려만 둔다.
        let names: Vec<String> = loaded.iter().map(Source::name).collect();
        let is_vertical = |name: &str| {
            name.strip_suffix(VERTICAL_SUFFIX)
                .is_some_and(|base| names.iter().any(|n| n == base))
        };
        let (held, mut rest): (Vec<Source>, Vec<Source>) =
            loaded.into_iter().partition(|s| is_vertical(&s.name()));
        self.held = held;
        if let Some(order) = root.get_array("scene_order") {
            for idx in 0..order.len() {
                let Some(name) = order.item(idx).map(|e| e.get_str("name")) else {
                    continue;
                };
                if let Some(pos) = rest.iter().position(|s| s.name() == name) {
                    self.scenes.push(rest.remove(pos));
                }
            }
        }
        self.scenes.append(&mut rest);
        // 여기서부터 실패해도 "곧 바꾼다"는 이미 알렸다. 플러그인이 기다리지 않게 "다 바꿨다"로 짝을 맞춘다.
        let changed = |_: &anyhow::Error| frontend::fire(frontend::event::SCENE_COLLECTION_CHANGED);
        if self.scenes.is_empty() {
            self.scenes.push(new_scene(&unique_name("장면 1")).inspect_err(changed)?);
        }
        let current = root.get_str("current_scene");
        self.current = self
            .scenes
            .iter()
            .position(|s| s.name() == current)
            .unwrap_or(0);
        if self.vertical.is_some() {
            for idx in 0..self.scenes.len() {
                self.ensure_vertical_scene(idx).inspect_err(changed)?;
            }
        }
        // 전환 목록은 묶음마다 다르다. 방송 장면을 걸기 전에 되살린다.
        self.routes = root.get_obj("hook_tiktok_scenes")
            .and_then(|data| serde_json::from_str(&data.json()).ok()).unwrap_or_default();
        self.load_transitions(&root);
        self.apply_program(false);
        frontend::run_saves(&modules, false);
        self.frontend_sync();
        frontend::fire(frontend::event::SCENE_COLLECTION_CHANGED);
        // 화면이 이 값이 바뀐 것을 보고 "없는 파일"이 있는지 확인한다.
        self.edits.loads += 1;
        Ok(())
    }

    /// 처음 켰을 때의 장면: 화면 캡처 하나, 데스크톱 소리, 마이크.
    pub fn default_collection(&mut self) -> anyhow::Result<()> {
        // 쓰던 묶음을 버리고 새 묶음으로 갈아타는 것이면(프로그램을 켜는 중이 아니면) 플러그인에 알린다.
        // OBS 도 새 장면 모음을 만들 때 "곧 바꾼다 → 치운다 → 다 바꿨다"를 알린다.
        let switching = frontend::loaded();
        if switching {
            frontend::fire(frontend::event::SCENE_COLLECTION_CHANGING);
            frontend::fire(frontend::event::SCENE_COLLECTION_CLEANUP);
        }
        self.clear_all();
        let made = self.default_scenes();
        if switching {
            self.frontend_sync();
            frontend::fire(frontend::event::SCENE_COLLECTION_CHANGED);
        }
        made
    }

    fn default_scenes(&mut self) -> anyhow::Result<()> {
        self.scenes.push(new_scene(&unique_name("장면 1"))?);
        self.current = 0;
        if self.vertical.is_some() {
            self.ensure_vertical_scene(0)?;
        }
        // 새 묶음은 기본 전환(자르기, 페이드)만 가지고 시작한다.
        self.load_transitions(&Data::new());
        self.apply_program(false);
        if let Err(e) = self.add_source("monitor_capture", "화면 캡처", None) {
            log::warn!("화면 캡처를 넣지 못했다: {e:#}");
        }
        self.selected = 0;
        self.sync_shared();
        for mic in [false, true] {
            if let Err(e) = self.add_audio_device(mic) {
                log::warn!("소리 장치를 넣지 못했다: {e:#}");
            }
        }
        Ok(())
    }

    /// 장면과 소스를 모두 지운다.
    pub(crate) fn clear_all(&mut self) {
        self.clear_fixed();
        frontend::forget_sources();
        self.selected = 0;
        {
            let mut state = self.shared.lock();
            state.set_scene(None, false);
            state.item = 0;
        }
        self.clear_meters();
        self.program = None;
        unsafe {
            for (_, channel) in GLOBAL_AUDIO {
                obs::obs_set_output_source(channel, ptr::null_mut());
            }
            if let Some(tr) = &self.transition {
                obs::obs_transition_clear(tr.ptr());
            }
            if let Some(v) = &self.vertical {
                obs::obs_transition_clear(v.transition.ptr());
            }
        }
        // 걸려 있지 않은 전환도 마지막에 보여 준 장면을 붙잡고 있다. 모두 놓게 한다.
        self.release_transition_scenes();
        // 방송에 내보내던 장면 사본도 놓는다. 사본은 소스를 붙잡고 있어서, 들고 있으면 아래에서 지운 소스가
        // 살아남아 같은 이름·같은 uuid 로 다시 불러올 것과 부딪힌다(불러오다 프로그램이 죽었다).
        self.drop_copies();
        for scene in self.scenes.drain(..).chain(self.held.drain(..)) {
            scene.remove();
        }
        for source in all_inputs() {
            source.remove();
        }
        self.current = 0;
        // 같은 이름으로 다시 만들 수 있도록 지우기가 끝나기를 기다린다.
        drain_destroy_queue();
    }
}
