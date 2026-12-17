//! libobs 를 띄우고 다루는 층.
//!
//! OBS 실행 파일(`obs.dll`, `data/`, `obs-plugins/`)은 이 프로그램의 실행 파일과 같은 폴더에 있어야 한다.
//! 배치 방법은 `scripts/prepare-obs.ps1` 에 있다.
//!
//! libobs-wrapper 는 시작과 종료에만 쓴다. 나머지는 libobs C API 를 직접 부른다(`raw` 모듈 설명 참고).

mod audio;
mod collection;
mod edit;
mod extras;
mod history;
mod items;
mod logfile;
mod media;
mod output;
mod preview;
mod projector;
pub mod props;
mod raw;
mod service;

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context as _};
use libobs_wrapper::context::ObsContext;
use libobs_wrapper::data::audio::ObsAudioInfo;
use libobs_wrapper::data::video::ObsVideoInfoBuilder;
use libobs_wrapper::enums::{ObsSamplesPerSecond, ObsSpeakerLayout};
use libobs_wrapper::utils::{ObsPath, StartupInfo};
use serde::{Deserialize, Serialize};

pub use audio::{AudioDto, Levels};
pub use edit::{TransformDto, TransformPatch};
pub use extras::{BgmBrief, BgmState, WatermarkSpec};
pub use items::{BoxDto, ChildDto, FilterDto, ItemDto};
pub use media::{remux, MediaDto};
pub use output::{
    encoder_choices, EncodeSettings, EncoderChoice, LiveState, RateControl, RecordOptions, Speed,
    StartReport, Stats, TargetSpec,
};
pub use preview::PreviewRect;
pub use projector::{monitors, MonitorDto};
pub use props::PropsDto;

use audio::Meter;
use output::{Outputs, STOP_GRACE};
use preview::{Preview, PreviewShared};
use projector::Projector;
use raw::{cs, enum_ids, obs, st, Data, SendPtr, Source};

/// 엔진 안에서 일이 생겼을 때(프로젝터 창을 눌렀을 때 등) 화면에 알리는 길.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// 방송 캔버스 크기와 초당 장수.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Default for VideoSpec {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
        }
    }
}

/// 가로 화면(주 화면)과 세로 화면.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Main,
    Vertical,
}

/// 세로 화면용 장면은 가로 장면 이름 뒤에 이 말을 붙인 보통 장면이다. 장면 목록에는 보이지 않는다.
pub(crate) const VERTICAL_SUFFIX: &str = " (세로)";

/// 세로 캔버스. 주 화면과 같은 소스를 다른 배치로 내보낸다.
struct Vertical {
    canvas: *mut obs::obs_canvas_t,
    transition: Source,
    width: u32,
    height: u32,
}

impl Drop for Vertical {
    fn drop(&mut self) {
        unsafe {
            obs::obs_canvas_set_channel(self.canvas, 0, ptr::null_mut());
            obs::obs_canvas_set_channel(self.canvas, WATERMARK_CHANNEL, ptr::null_mut());
            obs::obs_canvas_remove(self.canvas);
            obs::obs_canvas_release(self.canvas);
        }
    }
}

#[derive(Serialize, Clone)]
pub struct KindDto {
    pub id: String,
    pub name: String,
    pub hint: String,
}

#[derive(Serialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

#[derive(Serialize)]
pub struct TransitionDto {
    pub kind: String,
    pub ms: u32,
}

/// 화면이 그릴 엔진 상태 전부.
#[derive(Serialize)]
pub struct Snapshot {
    pub obs_version: String,
    pub video: VideoSpec,
    pub vertical: Option<Size>,
    pub layout: Layout,
    pub scenes: Vec<String>,
    pub current: usize,
    /// 스튜디오 모드에서만 현재 출력 장면을 따로 유지한다.
    pub program: Option<usize>,
    pub main_visible: usize,
    pub vertical_visible: usize,
    pub items: Vec<ItemDto>,
    pub selected: i64,
    pub audio: Vec<AudioDto>,
    pub transition: TransitionDto,
    pub recording: bool,
    pub dual_recording: bool,
    pub camera_active: bool,
    pub replay_seconds: Option<u32>,
    pub saving_clip: bool,
    pub saved_clip: Option<String>,
    pub record_layout: Option<Layout>,
    pub record_seconds: u64,
    pub stream_seconds: u64,
    pub record_path: Option<String>,
    pub streaming: bool,
    pub live: Vec<LiveState>,
    pub stats: Stats,
    /// 출력이 스스로 멈췄을 때 한 번만 나오는 알림.
    pub notice: Option<String>,
    /// 되돌릴 수 있는 마지막 일의 이름. 없으면 되돌릴 것이 없다.
    pub undo: Option<String>,
    pub redo: Option<String>,
    pub safe_area: bool,
    pub projectors: usize,
    pub bgm: Option<BgmBrief>,
}

/// 소스 추가 목록에 내놓는 종류: (OBS 종류 이름, 보여 줄 이름, 한 줄 설명).
/// OBS 의 번역은 종류마다 말투가 달라("디스플레이 캡쳐", "Color") 여기서 쉬운 말로 다시 붙인다.
pub(crate) const SOURCE_KINDS: [(&str, &str, &str); 13] = [
    ("monitor_capture", "모니터 화면", "모니터 하나를 통째로"),
    ("window_capture", "프로그램 창", "창 하나만"),
    ("game_capture", "게임", "전체 화면 게임"),
    ("dshow_input", "웹캠·캡처 카드", "카메라, 캡처 보드"),
    ("browser_source", "웹 페이지", "오버레이·위젯 주소"),
    ("image_source", "그림", "PNG, JPG, GIF"),
    ("ffmpeg_source", "영상·음악 파일", "동영상, 음악"),
    ("text_gdiplus", "글자", "자막, 제목"),
    ("color_source", "단색 배경", "색 한 가지"),
    ("slideshow", "그림 넘기기", "여러 장을 차례로"),
    ("wasapi_input_capture", "마이크", "이 장면에서만 켜는 마이크"),
    ("wasapi_output_capture", "스피커 소리", "PC 에서 나는 소리"),
    ("wasapi_process_output_capture", "프로그램 소리", "프로그램 하나의 소리만"),
];

pub(crate) const TRANSITIONS: [(&str, &str); 7] = [
    ("cut_transition", "바로 바꾸기"),
    ("fade_transition", "서서히"),
    ("swipe_transition", "밀어내기"),
    ("slide_transition", "미끄러지기"),
    ("fade_to_color_transition", "색을 거쳐서"),
    ("luma_wipe_transition", "닦아내기"),
    ("obs_stinger_transition", "영상으로 덮기(스팅어)"),
];

/// 장면마다 따로 정한 전환을 장면의 숨은 설정에 적어 두는 이름.
const SCENE_TR_KIND: &str = "hook_transition_kind";
const SCENE_TR_MS: &str = "hook_transition_ms";

/// 주 화면 출력 자리. 0 은 장면(전환), 1~6 은 늘 켜져 있는 소리 장치다.
pub(crate) const WATERMARK_CHANNEL: u32 = 7;
pub(crate) const BGM_CHANNEL: u32 = 8;

pub struct Engine {
    /// 장면 목록에 보이는 장면. 보이는 순서 그대로다.
    scenes: Vec<Source>,
    /// 목록에 보이지 않지만 살려 두는 장면(세로 화면용).
    held: Vec<Source>,
    current: usize,
    program: Option<usize>,
    transition: Option<Source>,
    /// 기본 전환. 장면에 따로 정한 전환이 없으면 이것을 쓴다.
    transition_kind: String,
    transition_ms: u32,
    /// 지금 출력 자리에 걸려 있는 전환의 종류.
    installed_kind: String,
    /// 전환 종류별 설정(JSON). 스팅어의 영상 파일 같은 것.
    transition_settings: HashMap<String, String>,
    layout: Layout,
    selected: i64,
    vertical: Option<Vertical>,
    preview: Option<Preview>,
    monitor: Option<Preview>,
    monitor_shared: Arc<PreviewShared>,
    shared: Arc<PreviewShared>,
    meters: HashMap<String, Meter>,
    levels: Arc<Levels>,
    outputs: Outputs,
    video: VideoSpec,
    notice: Option<String>,
    undo: Vec<history::Point>,
    redo: Vec<history::Point>,
    last_mark: Option<(String, Instant)>,
    clipboard: Option<edit::Clip>,
    safe_area: bool,
    projectors: Vec<Projector>,
    notify: Option<Notify>,
    watermark: Option<extras::Watermark>,
    watermark_spec: Option<WatermarkSpec>,
    bgm: Option<extras::Bgm>,
    usage: media::Usage,
    /// 맨 마지막에 내려놓는다. 내려놓으면 libobs 가 꺼진다.
    context: Option<ObsContext>,
}

// SAFETY: libobs 객체는 여러 스레드에서 부르도록 만들어져 있고(OBS 화면도 그렇게 쓴다),
// 엔진은 한 번에 한 스레드만 만지도록 뮤텍스 안에 둔다.
unsafe impl Send for Engine {}

impl Engine {
    /// libobs 를 켠다. 한 프로세스에 하나만 만들 수 있다. 장면은 비어 있으니
    /// 이어서 [`Engine::load_collection`] 이나 [`Engine::default_collection`] 을 불러야 한다.
    ///
    /// `home` 은 프로그램 자료 폴더다. 그 안의 `plugin_config` 에 OBS 플러그인이 제 설정을
    /// (웹 페이지 소스의 쿠키·캐시 포함) 두고, `logs` 에 엔진 기록이 쌓인다. 정해 주지 않으면
    /// 플러그인이 실행한 자리에 폴더를 만들어 버린다.
    pub fn start(video: VideoSpec, home: &Path) -> anyhow::Result<Self> {
        let plugin_config = home.join("plugin_config");
        std::fs::create_dir_all(&plugin_config)
            .with_context(|| format!("폴더를 만들지 못했습니다: {}", plugin_config.display()))?;
        let plugin_config = plugin_config
            .to_str()
            .ok_or_else(|| anyhow!("자료 폴더 경로를 글자로 바꿀 수 없습니다."))?
            .to_owned();
        let logger = logfile::FileLog::open(&home.join("logs"));
        let ovi = ObsVideoInfoBuilder::new()
            .base_width(video.width)
            .base_height(video.height)
            .output_width(video.width)
            .output_height(video.height)
            .fps_num(video.fps)
            .fps_den(1)
            .build();
        // 방송 플랫폼과 영상 편집기가 기본으로 쓰는 48kHz 로 맞춘다(libobs-wrapper 의 기본은 44.1kHz).
        let audio = ObsAudioInfo::new(ObsSamplesPerSecond::F48000, ObsSpeakerLayout::Stereo, 0, false);
        let context = StartupInfo::new()
            .set_video_info(ovi)
            .set_audio_info(audio)
            .set_module_config_path(ObsPath::new(&plugin_config))
            .set_logger(Box::new(logger))
            .start()
            .context("libobs 를 시작하지 못했습니다")?;
        // 소스 종류 이름과 설정 항목 이름을 OBS 의 한국어 번역으로 받는다.
        unsafe { obs::obs_set_locale(c"ko-KR".as_ptr()) };
        service::register();

        let mut engine = Self {
            scenes: Vec::new(),
            held: Vec::new(),
            current: 0,
            program: None,
            transition: None,
            transition_kind: String::new(),
            transition_ms: 300,
            installed_kind: String::new(),
            transition_settings: HashMap::new(),
            layout: Layout::Main,
            selected: 0,
            vertical: None,
            preview: None,
            monitor: None,
            monitor_shared: PreviewShared::new(),
            shared: PreviewShared::new(),
            meters: HashMap::new(),
            levels: Arc::new(Levels::default()),
            outputs: Outputs::default(),
            video,
            notice: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_mark: None,
            clipboard: None,
            safe_area: false,
            projectors: Vec::new(),
            notify: None,
            watermark: None,
            watermark_spec: None,
            bgm: None,
            usage: media::Usage::start(),
            context: Some(context),
        };
        engine.set_transition("fade_transition", 300)?;
        Ok(engine)
    }

    /// 소리 크기 표시값. 엔진 잠금 없이 읽을 수 있다.
    pub fn levels(&self) -> Arc<Levels> {
        self.levels.clone()
    }

    /// 프로젝터 창을 누르는 것처럼 엔진 쪽에서 생긴 일을 화면에 알릴 길을 정한다.
    pub fn set_notify(&mut self, notify: Notify) {
        self.notify = Some(notify);
    }

    pub fn snapshot(&mut self) -> Snapshot {
        if let Some(notice) = self.outputs.sweep() {
            self.notice = Some(notice);
        }
        self.sweep_projectors();
        self.tick_bgm();
        let live = self.outputs.live_states();
        let mut stats = self.outputs.stats(&live);
        self.usage.fill(&mut stats);
        let program = self.program_index();
        let visible = |scene: &Source| {
            items::items_of(scene).into_iter().filter(|&item| unsafe {
                obs::obs_sceneitem_visible(item)
                    && Source::from_borrowed(obs::obs_sceneitem_get_source(item))
                        .is_some_and(|source| source.has_video())
            }).count()
        };
        Snapshot {
            obs_version: unsafe { st(obs::obs_get_version_string()) },
            video: self.video,
            vertical: self.vertical.as_ref().map(|v| Size {
                width: v.width,
                height: v.height,
            }),
            layout: self.layout,
            scenes: self.scenes.iter().map(Source::name).collect(),
            current: self.current,
            program: self.program,
            main_visible: self.scenes.get(program).map_or(0, visible),
            vertical_visible: self.vertical.as_ref().and_then(|_| self.vertical_scene(program))
                .as_ref().map_or(0, visible),
            items: self.items(),
            selected: self.selected,
            audio: self.audio(),
            transition: TransitionDto {
                kind: self.transition_kind.clone(),
                ms: self.transition_ms,
            },
            recording: self.outputs.recording(),
            dual_recording: self.outputs.dual_recording(),
            camera_active: self.outputs.camera_active(),
            replay_seconds: self.outputs.replay_seconds(),
            saving_clip: self.outputs.saving_clip(),
            saved_clip: self.outputs.saved_clip(),
            record_layout: self.outputs.record_layout(),
            record_seconds: self.outputs.record_seconds(),
            stream_seconds: self.outputs.stream_seconds(),
            record_path: self
                .outputs
                .recording_path()
                .map(|p| p.display().to_string()),
            streaming: self.outputs.streaming(),
            stats,
            live,
            notice: self.notice.take(),
            undo: self.undo.last().map(|p| p.label.clone()),
            redo: self.redo.last().map(|p| p.label.clone()),
            safe_area: self.safe_area,
            projectors: self.projectors.len(),
            bgm: self.bgm_brief(),
        }
    }

    // ── 장면 ──────────────────────────────────────────────────────────

    pub fn add_scene(&mut self, name: &str) -> anyhow::Result<()> {
        let name = unique_name(if name.trim().is_empty() { "장면" } else { name });
        self.scenes.push(new_scene(&name)?);
        let idx = self.scenes.len() - 1;
        if self.vertical.is_some() {
            self.ensure_vertical_scene(idx)?;
        }
        self.current = idx;
        self.selected = 0;
        self.selection_changed();
        Ok(())
    }

    pub fn rename_scene(&mut self, idx: usize, name: &str) -> anyhow::Result<()> {
        let name = name.trim();
        if name.is_empty() {
            bail!("장면 이름을 넣어 주세요.");
        }
        let scene = self.scene_at(idx)?.clone();
        if scene.name() == name {
            return Ok(());
        }
        if Source::by_name(name).is_some() {
            bail!("'{name}' 이름은 이미 쓰고 있습니다.");
        }
        let vertical = self.vertical_scene(idx);
        scene.set_name(name);
        if let Some(v) = vertical {
            v.set_name(&format!("{name}{VERTICAL_SUFFIX}"));
        }
        Ok(())
    }

    pub fn remove_scene(&mut self, idx: usize) -> anyhow::Result<()> {
        self.scene_at(idx)?;
        if self.program == Some(idx) {
            bail!("출력 중인 장면입니다. 다른 장면으로 전환한 뒤 삭제하세요.");
        }
        if let Some(program) = &mut self.program {
            if idx < *program {
                *program -= 1;
            }
        }
        if self.scenes.len() <= 1 {
            bail!("장면은 하나 이상 있어야 합니다.");
        }
        let vertical = self.vertical_scene(idx);
        let scene = self.scenes.remove(idx);
        if self.current >= idx && self.current > 0 {
            self.current -= 1;
        }
        self.selected = 0;
        // 방송 화면을 남은 장면으로 먼저 돌린 뒤에 지운다.
        self.apply_program(false);
        if let Some(v) = vertical {
            let ptr = v.ptr();
            self.held.retain(|h| h.ptr() != ptr);
            v.remove();
        }
        scene.remove();
        Ok(())
    }

    pub fn select_scene(&mut self, idx: usize) -> anyhow::Result<()> {
        self.scene_at(idx)?;
        if idx != self.current {
            self.current = idx;
            self.selected = 0;
            self.selection_changed();
        }
        Ok(())
    }

    fn program_index(&self) -> usize {
        self.program.unwrap_or(self.current)
    }

    fn selection_changed(&mut self) {
        if self.program.is_some() {
            self.sync_shared();
        } else {
            self.apply_program(true);
        }
    }

    pub fn studio_mode(&mut self, on: bool) {
        if on != self.program.is_some() {
            // 모드를 끌 때 미확정 장면이 방송에 올라가지 않게 한다.
            self.current = self.program_index();
            self.program = on.then_some(self.current);
            self.selected = 0;
            self.sync_shared();
        }
    }

    pub fn take_scene(&mut self) -> anyhow::Result<()> {
        let previous = self.program.ok_or_else(|| anyhow!("스튜디오 모드가 꺼져 있습니다."))?;
        self.scene_at(self.current)?;
        if previous != self.current {
            self.program = Some(self.current);
            self.current = previous;
            self.selected = 0;
            self.apply_program(true);
        }
        Ok(())
    }

    fn scene_at(&self, idx: usize) -> anyhow::Result<&Source> {
        self.scenes
            .get(idx)
            .ok_or_else(|| anyhow!("그런 장면이 없습니다."))
    }

    /// `idx` 번 장면의 세로 화면용 짝.
    fn vertical_scene(&self, idx: usize) -> Option<Source> {
        let name = format!("{}{VERTICAL_SUFFIX}", self.scenes.get(idx)?.name());
        self.held.iter().find(|s| s.name() == name).cloned()
            .or_else(|| Source::by_name(&name).filter(Source::is_scene))
    }

    /// 세로 화면용 짝이 없으면 만들고, 가로 장면에만 있는 소스를 같은 순서로 넣는다.
    /// 세로 화면을 꺼 둔 동안 추가한 소스도 여기서 따라 들어간다.
    fn ensure_vertical_scene(&mut self, idx: usize) -> anyhow::Result<()> {
        let Some(size) = self.vertical.as_ref().map(|v| (v.width, v.height)) else {
            return Ok(());
        };
        let main = self.scene_at(idx)?.clone();
        let (scene, fresh) = match self.vertical_scene(idx) {
            Some(scene) => (scene, false),
            None => (new_scene(&format!("{}{VERTICAL_SUFFIX}", main.name()))?, true),
        };
        // 안에 든 장면의 짝을 만들다가 이 장면을 다시 찾을 수 있으므로 먼저 잡아 둔다.
        if fresh || !self.held.iter().any(|h| h.ptr() == scene.ptr()) {
            self.held.push(scene.clone());
        }
        let target = unsafe {
            let target = obs::obs_scene_from_source(scene.ptr());
            // 전환이 장면의 원래 크기를 기준으로 그리므로 장면도 세로 캔버스에 속해야 한다.
            if let Some(v) = &self.vertical {
                obs::obs_canvas_move_scene(target, v.canvas);
            }
            target
        };
        let mut present: Vec<*mut obs::obs_source_t> = items::items_of(&scene)
            .into_iter()
            .map(|item| unsafe { obs::obs_sceneitem_get_source(item) })
            .collect();
        for item in items::items_of(&main) {
            let source = unsafe { obs::obs_sceneitem_get_source(item) };
            // 묶음은 한 장면 안에서만 뜻이 있다. 세로 짝에는 넣지 않는다.
            if unsafe { obs::obs_source_is_group(source) } {
                continue;
            }
            let twin = self.vertical_twin(source);
            let wanted = twin.as_ref().map_or(source, Source::ptr);
            if present.contains(&wanted) {
                continue;
            }
            unsafe {
                let added = obs::obs_scene_add(target, wanted);
                if added.is_null() {
                    continue;
                }
                let kind = st(obs::obs_source_get_unversioned_id(wanted));
                items::place(added, &kind, Layout::Vertical, size);
                obs::obs_sceneitem_set_visible(added, obs::obs_sceneitem_visible(item));
            }
            present.push(wanted);
        }
        Ok(())
    }

    /// 가로 장면에 든 소스가 세로 짝에서는 무엇이어야 하는지. 장면 안에 넣은 장면이면
    /// 그 장면의 세로 짝이고, 나머지는 같은 소스를 그대로 쓴다(`None`).
    pub(crate) fn vertical_twin(&mut self, source: *mut obs::obs_source_t) -> Option<Source> {
        self.vertical.as_ref()?;
        let idx = self.scenes.iter().position(|s| s.ptr() == source)?;
        if self.vertical_scene(idx).is_none() {
            if let Err(e) = self.ensure_vertical_scene(idx) {
                log::warn!("세로 짝 장면을 만들지 못했다: {e:#}");
            }
        }
        self.vertical_scene(idx)
    }

    /// 지금 편집 대상인 장면(가로 장면, 또는 그 세로 짝).
    fn edit_scene(&self) -> Option<Source> {
        match self.layout {
            Layout::Main => self.scenes.get(self.current).cloned(),
            Layout::Vertical => self.vertical_scene(self.current),
        }
    }

    fn canvas_size(&self, layout: Layout) -> (u32, u32) {
        match (layout, &self.vertical) {
            (Layout::Vertical, Some(v)) => (v.width, v.height),
            _ => (self.video.width, self.video.height),
        }
    }

    fn transition_to(tr: &Source, scene: &Source, kind: &str, ms: u32, animate: bool) {
        unsafe {
            let animated = animate && kind != "cut_transition"
                && ms > 0 && obs::obs_transition_start(
                    tr.ptr(), obs::obs_transition_mode_OBS_TRANSITION_MODE_AUTO,
                    ms, scene.ptr(),
                );
            if !animated {
                obs::obs_transition_set(tr.ptr(), scene.ptr());
            }
        }
    }

    /// 이 장면으로 넘어올 때만 쓰도록 따로 정해 둔 전환.
    fn scene_transition_of(scene: &Source) -> Option<(String, u32)> {
        let private = unsafe { Data::from_owned(obs::obs_source_get_private_settings(scene.ptr())) }?;
        let kind = private.get_str(SCENE_TR_KIND);
        (!kind.is_empty()).then(|| (kind, private.get_int(SCENE_TR_MS).clamp(0, 5000) as u32))
    }

    fn apply_program(&mut self, animate: bool) {
        let program = self.program_index();
        let (kind, ms) = self
            .scenes
            .get(program)
            .and_then(Self::scene_transition_of)
            .unwrap_or_else(|| (self.transition_kind.clone(), self.transition_ms));
        if animate || self.transition.is_none() {
            if let Err(e) = self.install_transition(&kind) {
                log::warn!("전환 효과를 걸지 못했다: {e:#}");
            }
        }
        let kind = self.installed_kind.clone();
        if let Some(scene) = self.scenes.get(program) {
            if let Some(tr) = &self.transition {
                Self::transition_to(tr, scene, &kind, ms, animate);
            } else {
                unsafe { obs::obs_set_output_source(0, scene.ptr()) };
            }
        }
        if let Some(v) = &self.vertical {
            if let Some(scene) = self.vertical_scene(program) {
                Self::transition_to(&v.transition, &scene, &kind, ms, animate);
            }
        }
        self.sync_shared();
    }

    /// 미리보기 그리기 콜백이 보는 값을 지금 상태에 맞춘다.
    fn sync_shared(&self) {
        let scene = self.edit_scene();
        {
            let mut state = self.shared.lock();
            state.canvas = SendPtr(self.vertical.as_ref().map_or(ptr::null_mut(), |v| v.canvas));
            state.vertical = self.layout == Layout::Vertical && self.vertical.is_some();
            state.set_scene(scene, self.program.is_some_and(|p| p != self.current));
            state.item = self.selected;
            state.safe = self.safe_area;
            let mut monitor = self.monitor_shared.lock();
            monitor.canvas = SendPtr(state.canvas.0);
            monitor.vertical = if self.program.is_some() { state.vertical } else { !state.vertical };
        }
        self.sync_projectors(false);
    }

    // ── 장면 전환 ─────────────────────────────────────────────────────

    pub fn transition_kinds(&self) -> Vec<KindDto> {
        let registered = enum_ids(obs::obs_enum_transition_types);
        TRANSITIONS
            .iter()
            .filter(|(id, _)| registered.iter().any(|r| r == id))
            .map(|(id, name)| KindDto {
                id: (*id).into(),
                name: (*name).into(),
                hint: String::new(),
            })
            .collect()
    }

    /// 기본 전환을 정한다. 장면에 따로 정한 전환이 없으면 이것으로 넘어간다.
    pub fn set_transition(&mut self, kind: &str, ms: u32) -> anyhow::Result<()> {
        self.install_transition(kind)?;
        self.transition_kind = kind.to_string();
        self.transition_ms = ms.min(5000);
        Ok(())
    }

    fn transition_data(&self, kind: &str) -> Option<Data> {
        self.transition_settings.get(kind).and_then(|json| Data::from_json(json))
    }

    /// 출력 자리에 `kind` 전환을 건다. 지금 나가고 있는 장면은 그대로 이어받는다.
    fn install_transition(&mut self, kind: &str) -> anyhow::Result<()> {
        if self.transition.is_some() && self.installed_kind == kind {
            return Ok(());
        }
        let settings = self.transition_data(kind);
        let tr = Source::create_private(kind, "장면 전환", settings.as_ref())
            .ok_or_else(|| anyhow!("전환 효과를 만들지 못했습니다."))?;
        let other = match self.vertical.is_some() {
            true => Some(
                Source::create_private(kind, "세로 장면 전환", settings.as_ref())
                    .ok_or_else(|| anyhow!("세로 전환 효과를 만들지 못했습니다."))?,
            ),
            false => None,
        };
        let program = self.program_index();
        unsafe {
            let showing = self
                .transition
                .as_ref()
                .and_then(|old| Source::from_owned(obs::obs_transition_get_active_source(old.ptr())))
                .or_else(|| self.scenes.get(program).cloned());
            if let Some(scene) = showing {
                obs::obs_transition_set(tr.ptr(), scene.ptr());
            }
            obs::obs_set_output_source(0, tr.ptr());
        }
        if let Some(other) = other {
            let fallback = self.vertical_scene(program);
            if let Some(v) = &mut self.vertical {
                unsafe {
                    obs::obs_transition_set_size(other.ptr(), v.width, v.height);
                    let showing =
                        Source::from_owned(obs::obs_transition_get_active_source(v.transition.ptr()))
                            .or(fallback);
                    if let Some(scene) = showing {
                        obs::obs_transition_set(other.ptr(), scene.ptr());
                    }
                    obs::obs_canvas_set_channel(v.canvas, 0, other.ptr());
                }
                v.transition = other;
            }
        }
        self.transition = Some(tr);
        self.installed_kind = kind.to_string();
        Ok(())
    }

    /// 저장해 둔 전환 설정을 되살린다. 프로그램을 켤 때 부른다.
    pub fn restore_transition_settings(&mut self, settings: &HashMap<String, String>) {
        self.transition_settings = settings.clone();
        // 이미 걸려 있는 전환에도 바로 먹인다.
        let kind = self.installed_kind.clone();
        if let Some(data) = self.transition_data(&kind) {
            if let Some(tr) = &self.transition {
                tr.update(&data);
            }
            if let Some(v) = &self.vertical {
                v.transition.update(&data);
            }
        }
    }

    /// `kind` 전환의 설정 항목(스팅어의 영상 파일, 닦아내기의 무늬 등).
    pub fn transition_props(&mut self, kind: &str) -> anyhow::Result<PropsDto> {
        Ok(props::describe(&self.transition_for_edit(kind)?))
    }

    /// 전환 설정을 고친다. 바뀐 설정 전체(JSON)를 같이 돌려주니 저장해 두었다가
    /// 다음에 켤 때 [`Engine::restore_transition_settings`] 로 넘긴다.
    pub fn update_transition(
        &mut self,
        kind: &str,
        patch: &serde_json::Value,
    ) -> anyhow::Result<(PropsDto, String)> {
        let source = self.transition_for_edit(kind)?;
        props::apply(&source, patch)?;
        let json = source.settings().json();
        self.transition_settings.insert(kind.to_string(), json.clone());
        if self.installed_kind == kind {
            if let (Some(v), Some(data)) = (&self.vertical, Data::from_json(&json)) {
                v.transition.update(&data);
            }
        }
        Ok((props::describe(&source), json))
    }

    fn transition_for_edit(&self, kind: &str) -> anyhow::Result<Source> {
        if self.installed_kind == kind {
            if let Some(tr) = &self.transition {
                return Ok(tr.clone());
            }
        }
        Source::create_private(kind, "전환 설정", self.transition_data(kind).as_ref())
            .ok_or_else(|| anyhow!("전환 효과를 만들지 못했습니다."))
    }

    /// `idx` 장면으로 넘어올 때만 쓰는 전환. 없으면 기본 전환을 쓴다.
    pub fn scene_transition(&self, idx: usize) -> anyhow::Result<Option<TransitionDto>> {
        Ok(Self::scene_transition_of(self.scene_at(idx)?).map(|(kind, ms)| TransitionDto { kind, ms }))
    }

    pub fn set_scene_transition(&mut self, idx: usize, kind: Option<&str>, ms: u32) -> anyhow::Result<()> {
        let scene = self.scene_at(idx)?;
        let private = unsafe { Data::from_owned(obs::obs_source_get_private_settings(scene.ptr())) }
            .ok_or_else(|| anyhow!("장면 설정을 읽지 못했습니다."))?;
        match kind.filter(|k| !k.is_empty()) {
            Some(kind) => {
                if !enum_ids(obs::obs_enum_transition_types).iter().any(|id| id == kind) {
                    bail!("그런 전환 효과가 없습니다.");
                }
                private.set_str(SCENE_TR_KIND, kind);
                private.set_int(SCENE_TR_MS, ms.min(5000) as i64);
            }
            None => {
                private.erase(SCENE_TR_KIND);
                private.erase(SCENE_TR_MS);
            }
        }
        Ok(())
    }

    // ── 화면 설정 ─────────────────────────────────────────────────────

    /// 방송 화면 크기와 fps 를 바꾼다. 녹화·송출 중에는 바꿀 수 없다.
    pub fn set_video(&mut self, video: VideoSpec) -> anyhow::Result<()> {
        if video == self.video {
            return Ok(());
        }
        if self.outputs.any_active() {
            bail!("송출·녹화·다시보기·가상 카메라를 모두 중지한 뒤 영상 설정을 바꿀 수 있습니다.");
        }
        if !(320..=7680).contains(&video.width)
            || !(240..=4320).contains(&video.height)
            || !(1..=240).contains(&video.fps)
        {
            bail!("화면 크기나 fps 값이 범위를 벗어났습니다.");
        }
        let had_vertical = self.vertical.is_some();
        if had_vertical {
            self.set_vertical(false)?;
        }
        let code = unsafe {
            let mut ovi: obs::obs_video_info = std::mem::zeroed();
            if !obs::obs_get_video_info(&mut ovi) {
                bail!("지금 영상 설정을 읽지 못했습니다.");
            }
            ovi.base_width = video.width;
            ovi.base_height = video.height;
            ovi.output_width = video.width;
            ovi.output_height = video.height;
            ovi.fps_num = video.fps;
            ovi.fps_den = 1;
            obs::obs_reset_video(&mut ovi)
        };
        if code != obs::OBS_VIDEO_SUCCESS as i32 {
            bail!("영상 설정을 바꾸지 못했습니다(코드 {code}).");
        }
        self.video = video;
        if had_vertical {
            self.set_vertical(true)?;
        }
        self.apply_watermark();
        Ok(())
    }

    /// 세로 화면(9:16)을 켜거나 끈다. 켜면 장면마다 세로용 배치가 따로 생긴다.
    pub fn set_vertical(&mut self, on: bool) -> anyhow::Result<()> {
        if on == self.vertical.is_some() {
            return Ok(());
        }
        if on {
            let width = self.video.width.min(self.video.height);
            let height = self.video.width.max(self.video.height);
            let kind = match self.installed_kind.is_empty() {
                true => self.transition_kind.clone(),
                false => self.installed_kind.clone(),
            };
            let transition =
                Source::create_private(&kind, "세로 장면 전환", self.transition_data(&kind).as_ref())
                    .ok_or_else(|| anyhow!("세로 전환 효과를 만들지 못했습니다."))?;
            let canvas = unsafe {
                let mut ovi: obs::obs_video_info = std::mem::zeroed();
                if !obs::obs_get_video_info(&mut ovi) {
                    bail!("지금 영상 설정을 읽지 못했습니다.");
                }
                ovi.base_width = width;
                ovi.base_height = height;
                ovi.output_width = width;
                ovi.output_height = height;
                obs::obs_canvas_create(
                    cs("세로 화면").as_ptr(),
                    &mut ovi,
                    obs::obs_canvas_flags_DEVICE as u32,
                )
            };
            if canvas.is_null() {
                bail!("세로 화면을 만들지 못했습니다.");
            }
            unsafe {
                obs::obs_transition_set_size(transition.ptr(), width, height);
                obs::obs_canvas_set_channel(canvas, 0, transition.ptr());
            }
            self.vertical = Some(Vertical {
                canvas,
                transition,
                width,
                height,
            });
            for idx in 0..self.scenes.len() {
                self.ensure_vertical_scene(idx)?;
            }
        } else {
            if self.outputs.vertical_in_use() {
                bail!("세로 녹화나 송출을 중지한 뒤 세로 화면을 끌 수 있습니다.");
            }
            self.layout = Layout::Main;
            self.selected = 0;
            // 세로 화면만 보여 주던 프로젝터는 닫는다.
            self.projectors.retain(|p| !p.needs_canvas());
            // 그리기 콜백이 캔버스를 더 쓰지 않게 한 뒤에 없앤다.
            self.sync_shared_without_canvas();
            unsafe {
                let main = obs::obs_get_main_canvas();
                for scene in &self.held {
                    obs::obs_canvas_move_scene(obs::obs_scene_from_source(scene.ptr()), main);
                }
                obs::obs_canvas_release(main);
            }
            self.vertical = None;
        }
        self.apply_program(false);
        self.apply_watermark();
        Ok(())
    }

    fn sync_shared_without_canvas(&self) {
        {
            let mut state = self.shared.lock();
            state.canvas = SendPtr(ptr::null_mut());
            state.vertical = false;
            state.set_scene(None, false);
            state.item = 0;
            state.guides.clear();
            let mut monitor = self.monitor_shared.lock();
            monitor.canvas = SendPtr(ptr::null_mut());
            monitor.vertical = false;
        }
        self.sync_projectors(true);
    }

    /// 미리보기와 편집 대상을 가로·세로 사이에서 바꾼다.
    pub fn set_layout(&mut self, layout: Layout) {
        let layout = if self.vertical.is_some() {
            layout
        } else {
            Layout::Main
        };
        if layout != self.layout {
            self.layout = layout;
            self.selected = 0;
            self.sync_shared();
        }
    }

    // ── 미리보기 ──────────────────────────────────────────────────────

    /// 미리보기를 `parent` 창 안 `rect` 자리에 놓는다. 처음 부르면 만들고, 그 뒤에는 옮기기만 한다.
    ///
    /// # Safety
    /// `parent` 는 살아 있는 창의 HWND 여야 하고, [`Engine::close_preview`] 를 부르거나
    /// 엔진을 내려놓기 전까지 닫히면 안 된다.
    pub unsafe fn place_preview(
        &mut self,
        parent: *mut c_void,
        rect: PreviewRect,
    ) -> anyhow::Result<()> {
        if rect.width == 0 || rect.height == 0 {
            return Ok(());
        }
        match &mut self.preview {
            Some(preview) => preview.place(rect),
            None => self.preview = Some(Preview::create(parent, rect, self.shared.clone())?),
        }
        Ok(())
    }

    pub fn show_preview(&mut self, on: bool) {
        if let Some(preview) = &mut self.preview {
            preview.show(on);
        }
        if let Some(monitor) = &mut self.monitor {
            monitor.show(on);
        }
    }

    /// # Safety
    /// 부모 창은 place_preview와 같은 수명 조건을 지켜야 한다.
    pub unsafe fn place_monitor(&mut self, parent: *mut c_void, rect: PreviewRect) -> anyhow::Result<()> {
        if rect.width == 0 || rect.height == 0 {
            self.monitor = None;
        } else if let Some(monitor) = &mut self.monitor {
            monitor.place(rect);
        } else {
            self.monitor = Some(Preview::create(parent, rect, self.monitor_shared.clone())?);
        }
        Ok(())
    }

    /// 창이 닫히기 전에 미리보기를 없앤다.
    pub fn close_preview(&mut self) {
        self.preview = None;
        self.monitor = None;
    }

    // ── 송출·녹화 ─────────────────────────────────────────────────────

    /// 대상마다 서버가 받아 줄 때까지 기다렸다가 돌아온다. 한 곳이라도 되면 성공이고,
    /// 안 된 곳은 이유와 함께 돌려준다.
    pub fn start_stream(
        &mut self,
        targets: &[TargetSpec],
        settings: EncodeSettings,
    ) -> anyhow::Result<StartReport> {
        self.start_dual_stream(targets, settings, settings.video_kbps, 0)
    }

    pub fn start_dual_stream(
        &mut self,
        targets: &[TargetSpec],
        settings: EncodeSettings,
        vertical_kbps: u32,
        delay_sec: u32,
    ) -> anyhow::Result<StartReport> {
        let vertical_video = self
            .vertical
            .as_ref()
            .map_or(ptr::null_mut(), |v| unsafe {
                obs::obs_canvas_get_video(v.canvas)
            });
        self.outputs.start_stream(targets, settings, vertical_video, vertical_kbps, delay_sec)
    }

    pub fn stop_stream(&mut self) -> anyhow::Result<()> {
        self.outputs.stop_stream(STOP_GRACE)
    }

    pub fn start_recording(
        &mut self,
        path: &Path,
        format: &str,
        settings: EncodeSettings,
    ) -> anyhow::Result<()> {
        self.record_layout(path, format, settings, Layout::Main, RecordOptions::default())
    }

    pub fn record_layout(&mut self, path: &Path, format: &str, settings: EncodeSettings, layout: Layout, options: RecordOptions) -> anyhow::Result<()> {
        if self.outputs.recording() { bail!("이미 녹화 중입니다."); }
        let video = match layout {
            Layout::Main => unsafe { obs::obs_get_video() },
            Layout::Vertical => {
                let v = self.vertical.as_ref().ok_or_else(|| anyhow!("세로 화면을 먼저 켜 주세요."))?;
                unsafe { obs::obs_canvas_get_video(v.canvas) }
            }
        };
        if video.is_null() { bail!("녹화할 화면을 찾지 못했습니다."); }
        self.outputs.start_recording(path, format, settings, layout, video, options)
    }

    pub fn record_pair(&mut self, main: &Path, vertical: &Path, format: &str, settings: EncodeSettings, options: RecordOptions) -> anyhow::Result<()> {
        let canvas = self.vertical.as_ref().ok_or_else(|| anyhow!("세로 화면을 먼저 켜 주세요."))?;
        let video = unsafe { obs::obs_canvas_get_video(canvas.canvas) };
        if video.is_null() || main == vertical || main.exists() || vertical.exists() {
            bail!("녹화 경로 또는 세로 화면을 확인해 주세요.");
        }
        self.record_layout(main, format, settings, Layout::Main, options)?;
        if let Err(err) = self.outputs.start_recording(vertical, format, settings, Layout::Vertical, video, options) {
            let _ = self.outputs.stop_recording(STOP_GRACE);
            bail!("세로 녹화가 실패해 기본 녹화도 멈췄습니다. {err}");
        }
        Ok(())
    }

    pub fn camera(&mut self, enabled: bool) -> anyhow::Result<()> {
        self.outputs.camera(enabled)
    }

    pub fn start_replay(&mut self, dir: &Path, seconds: u32, settings: EncodeSettings) -> anyhow::Result<()> {
        self.outputs.start_replay(dir, seconds, settings)
    }

    pub fn save_replay(&mut self) -> anyhow::Result<()> { self.outputs.save_replay() }

    pub fn stop_replay(&mut self) -> anyhow::Result<()> { self.outputs.stop_replay() }

    pub fn any_output(&self) -> bool { self.outputs.any_active() }

    pub fn stop_recording(&mut self) -> anyhow::Result<PathBuf> {
        self.outputs.stop_recording(STOP_GRACE)
    }

    pub fn streaming(&self) -> bool {
        self.outputs.streaming()
    }

    pub fn recording(&self) -> bool {
        self.outputs.recording()
    }

    // ── 소스 종류 ─────────────────────────────────────────────────────

    pub fn source_kinds(&self) -> Vec<KindDto> {
        SOURCE_KINDS
            .iter()
            .filter(|(kind, _, _)| latest_input_id(kind).is_some())
            .map(|(kind, name, hint)| KindDto {
                id: (*kind).into(),
                name: (*name).into(),
                hint: (*hint).into(),
            })
            .collect()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let began = Instant::now();
        let step = |what: &str| log::info!("엔진 종료: {what} ({} ms)", began.elapsed().as_millis());
        self.outputs.shutdown();
        step("출력 멈춤");
        self.close_preview();
        self.projectors.clear();
        self.sync_shared_without_canvas();
        self.watermark_spec = None;
        self.apply_watermark();
        self.stop_bgm();
        self.undo.clear();
        self.redo.clear();
        self.clipboard = None;
        // 웹 페이지 소스가 있었는지 지우기 전에 봐 둔다.
        let had_browser = audio::all_inputs()
            .iter()
            .any(|s| s.kind() == "browser_source");
        // 장면은 손에서 놓는 것만으로 지워지지 않는다. 주 캔버스가 붙잡고 있어서, 목록에서
        // 빼 주어야(remove) 한다. 안 빼면 libobs 가 꺼지는 도중에야 지워지는데, 그때는 웹 페이지
        // 소스(CEF)가 닫힐 틈이 없어 프로그램이 충돌한다.
        self.clear_all();
        unsafe {
            for channel in 0..=BGM_CHANNEL {
                obs::obs_set_output_source(channel, ptr::null_mut());
            }
        }
        self.vertical = None;
        self.transition = None;
        drain_destroy_queue();
        step("장면과 소스 지움");
        if had_browser {
            // 웹 페이지 소스는 CEF 스레드에서 따로 닫힌다. 닫히기 전에 CEF 를 내리면 충돌하므로
            // 틈을 준다. 닫힘을 알려 주는 신호가 없어 시간으로 기다린다.
            std::thread::sleep(BROWSER_CLOSE_WAIT);
            step("웹 페이지 닫힘 기다림");
        }
        self.usage.stop();
        self.context = None;
        // libobs-wrapper 는 여기서 종료를 부탁만 하고 기다리지 않는다. 그대로 프로세스가 끝나면
        // OBS 스레드가 살아 있는 채로 DLL 이 내려가, 브라우저 플러그인(CEF)이 충돌한다
        // (obs-browser.dll, 0xc0000409). 그래서 libobs 가 다 내려갈 때까지 여기서 기다린다.
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        while unsafe { obs::obs_initialized() } {
            if Instant::now() >= deadline {
                log::warn!("OBS 엔진 종료가 {SHUTDOWN_WAIT:?} 안에 끝나지 않았다");
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        step("libobs 내려감");
    }
}

/// 내려놓은 소스가 실제로 다 지워질 때까지 기다린다.
///
/// 지우기는 여러 번에 걸쳐 일어난다. 장면이 지워져야 그 안의 항목이 풀리고, 그제야 소스가
/// 지우기 줄에 선다. 영상 스레드가 그리던 장면을 놓는 데에도 한두 프레임이 걸린다. 그래서
/// OBS 화면 프로그램처럼 줄이 빌 때까지 되풀이한다. 한 번만 기다리면 소스가 남은 채로 다음
/// 일(같은 이름으로 다시 만들기, libobs 종료)로 넘어가 버린다.
pub(crate) fn drain_destroy_queue() {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut quiet = 0;
    while quiet < 3 && Instant::now() < deadline {
        if unsafe { obs::obs_wait_for_destroy_queue() } {
            quiet = 0;
        } else {
            quiet += 1;
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

/// 웹 페이지 소스를 지운 뒤 CEF 를 내리기 전에 두는 틈.
const BROWSER_CLOSE_WAIT: Duration = Duration::from_millis(700);

/// 엔진 종료를 기다리는 최대 시간. 브라우저 소스가 있으면 몇 초 걸린다.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(20);

/// 판 번호를 뗀 종류 이름에서 지금 쓰는 판의 이름을 얻는다. 그런 종류가 없으면 `None`.
pub(crate) fn latest_input_id(kind: &str) -> Option<String> {
    let id = unsafe { st(obs::obs_get_latest_input_type_id(cs(kind).as_ptr())) };
    (!id.is_empty()).then_some(id)
}

pub(crate) fn display_name(id: &str) -> String {
    let name = unsafe { st(obs::obs_source_get_display_name(cs(id).as_ptr())) };
    if name.is_empty() {
        id.to_string()
    } else {
        name
    }
}

pub(crate) fn new_scene(name: &str) -> anyhow::Result<Source> {
    unsafe {
        let scene = obs::obs_scene_create(cs(name).as_ptr());
        if scene.is_null() {
            bail!("장면을 만들지 못했습니다.");
        }
        // 장면과 그 소스는 같은 참조 수를 쓴다. 방금 받은 참조를 그대로 넘겨받는다.
        Source::from_owned(obs::obs_scene_get_source(scene))
            .ok_or_else(|| anyhow!("장면을 만들지 못했습니다."))
    }
}

/// 다른 소스와 겹치지 않는 이름을 만든다.
pub(crate) fn unique_name(base: &str) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "이름 없음" } else { base };
    if Source::by_name(base).is_none() {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| Source::by_name(name).is_none())
        .expect("끝없는 번호")
}
