//! libobs 를 띄우고 다루는 층.
//!
//! OBS 실행 파일(`obs.dll`, `data/`, `obs-plugins/`)은 이 프로그램의 실행 파일과 같은 폴더에 있어야 한다.
//! 배치 방법은 `scripts/prepare-obs.ps1` 에 있다.
//!
//! libobs-wrapper 는 시작과 종료에만 쓴다. 나머지는 libobs C API 를 직접 부른다(`raw` 모듈 설명 참고).

mod audio;
mod collection;
mod items;
mod logfile;
mod output;
mod preview;
pub mod props;
mod raw;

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
pub use items::{BoxDto, FilterDto, ItemDto};
pub use output::{EncodeSettings, LiveState, StartReport, Stats, TargetSpec};
pub use preview::PreviewRect;
pub use props::PropsDto;

use audio::Meter;
use output::{Outputs, STOP_GRACE};
use preview::{Preview, PreviewShared};
use raw::{cs, enum_ids, obs, st, SendPtr, Source};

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
    width: u32,
    height: u32,
}

impl Drop for Vertical {
    fn drop(&mut self) {
        unsafe {
            obs::obs_canvas_set_channel(self.canvas, 0, ptr::null_mut());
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
    pub items: Vec<ItemDto>,
    pub selected: i64,
    pub audio: Vec<AudioDto>,
    pub transition: TransitionDto,
    pub recording: bool,
    pub record_path: Option<String>,
    pub streaming: bool,
    pub live: Vec<LiveState>,
    pub stats: Stats,
    /// 출력이 스스로 멈췄을 때 한 번만 나오는 알림.
    pub notice: Option<String>,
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

const TRANSITIONS: [(&str, &str); 6] = [
    ("cut_transition", "바로 바꾸기"),
    ("fade_transition", "서서히"),
    ("swipe_transition", "밀어내기"),
    ("slide_transition", "미끄러지기"),
    ("fade_to_color_transition", "색을 거쳐서"),
    ("luma_wipe_transition", "닦아내기"),
];

pub struct Engine {
    /// 장면 목록에 보이는 장면. 보이는 순서 그대로다.
    scenes: Vec<Source>,
    /// 목록에 보이지 않지만 살려 두는 장면(세로 화면용).
    held: Vec<Source>,
    current: usize,
    transition: Option<Source>,
    transition_kind: String,
    transition_ms: u32,
    layout: Layout,
    selected: i64,
    vertical: Option<Vertical>,
    preview: Option<Preview>,
    shared: Arc<PreviewShared>,
    meters: HashMap<String, Meter>,
    levels: Arc<Levels>,
    outputs: Outputs,
    video: VideoSpec,
    notice: Option<String>,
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

        let mut engine = Self {
            scenes: Vec::new(),
            held: Vec::new(),
            current: 0,
            transition: None,
            transition_kind: String::new(),
            transition_ms: 300,
            layout: Layout::Main,
            selected: 0,
            vertical: None,
            preview: None,
            shared: PreviewShared::new(),
            meters: HashMap::new(),
            levels: Arc::new(Levels::default()),
            outputs: Outputs::default(),
            video,
            notice: None,
            context: Some(context),
        };
        engine.set_transition("fade_transition", 300)?;
        Ok(engine)
    }

    /// 소리 크기 표시값. 엔진 잠금 없이 읽을 수 있다.
    pub fn levels(&self) -> Arc<Levels> {
        self.levels.clone()
    }

    pub fn snapshot(&mut self) -> Snapshot {
        if let Some(notice) = self.outputs.sweep() {
            self.notice = Some(notice);
        }
        let live = self.outputs.live_states();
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
            items: self.items(),
            selected: self.selected,
            audio: self.audio(),
            transition: TransitionDto {
                kind: self.transition_kind.clone(),
                ms: self.transition_ms,
            },
            recording: self.outputs.recording(),
            record_path: self
                .outputs
                .recording_path()
                .map(|p| p.display().to_string()),
            streaming: self.outputs.streaming(),
            stats: self.outputs.stats(&live),
            live,
            notice: self.notice.take(),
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
        self.apply_program(true);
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
        Source::by_name(&name).filter(Source::is_scene)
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
        unsafe {
            let target = obs::obs_scene_from_source(scene.ptr());
            let present: Vec<*mut obs::obs_source_t> = items::items_of(&scene)
                .into_iter()
                .map(|item| obs::obs_sceneitem_get_source(item))
                .collect();
            for item in items::items_of(&main) {
                let source = obs::obs_sceneitem_get_source(item);
                if present.contains(&source) {
                    continue;
                }
                let added = obs::obs_scene_add(target, source);
                if added.is_null() {
                    continue;
                }
                let kind = st(obs::obs_source_get_unversioned_id(source));
                items::place(added, &kind, Layout::Vertical, size);
                obs::obs_sceneitem_set_visible(added, obs::obs_sceneitem_visible(item));
            }
        }
        if fresh || !self.held.iter().any(|h| h.ptr() == scene.ptr()) {
            self.held.push(scene);
        }
        Ok(())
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

    /// 지금 장면을 방송 화면에 올린다.
    fn apply_program(&mut self, animate: bool) {
        if let Some(scene) = self.scenes.get(self.current) {
            unsafe {
                match &self.transition {
                    Some(tr) => {
                        let animated = animate
                            && self.transition_kind != "cut_transition"
                            && self.transition_ms > 0
                            && obs::obs_transition_start(
                                tr.ptr(),
                                obs::obs_transition_mode_OBS_TRANSITION_MODE_AUTO,
                                self.transition_ms,
                                scene.ptr(),
                            );
                        if !animated {
                            obs::obs_transition_set(tr.ptr(), scene.ptr());
                        }
                    }
                    None => obs::obs_set_output_source(0, scene.ptr()),
                }
            }
        }
        if let Some(v) = &self.vertical {
            let scene = self.vertical_scene(self.current);
            let ptr = scene.as_ref().map_or(ptr::null_mut(), Source::ptr);
            unsafe { obs::obs_canvas_set_channel(v.canvas, 0, ptr) };
        }
        self.sync_shared();
    }

    /// 미리보기 그리기 콜백이 보는 값을 지금 상태에 맞춘다.
    fn sync_shared(&self) {
        let scene = self.edit_scene();
        let mut state = self.shared.lock();
        state.canvas = SendPtr(self.vertical.as_ref().map_or(ptr::null_mut(), |v| v.canvas));
        state.vertical = self.layout == Layout::Vertical && self.vertical.is_some();
        state.scene = scene;
        state.item = self.selected;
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

    pub fn set_transition(&mut self, kind: &str, ms: u32) -> anyhow::Result<()> {
        if self.transition.is_none() || self.transition_kind != kind {
            let tr = Source::create_private(kind, "장면 전환", None)
                .ok_or_else(|| anyhow!("전환 효과를 만들지 못했습니다."))?;
            unsafe {
                if let Some(scene) = self.scenes.get(self.current) {
                    obs::obs_transition_set(tr.ptr(), scene.ptr());
                }
                obs::obs_set_output_source(0, tr.ptr());
            }
            self.transition = Some(tr);
            self.transition_kind = kind.to_string();
        }
        self.transition_ms = ms.min(5000);
        Ok(())
    }

    // ── 화면 설정 ─────────────────────────────────────────────────────

    /// 방송 화면 크기와 fps 를 바꾼다. 녹화·송출 중에는 바꿀 수 없다.
    pub fn set_video(&mut self, video: VideoSpec) -> anyhow::Result<()> {
        if video == self.video {
            return Ok(());
        }
        if self.outputs.any_active() {
            bail!("녹화와 송출을 멈춘 뒤에 바꿀 수 있습니다.");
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
            self.vertical = Some(Vertical {
                canvas,
                width,
                height,
            });
            for idx in 0..self.scenes.len() {
                self.ensure_vertical_scene(idx)?;
            }
        } else {
            if self.outputs.vertical_in_use() {
                bail!("세로 화면으로 송출하는 중에는 끌 수 없습니다.");
            }
            self.layout = Layout::Main;
            self.selected = 0;
            // 그리기 콜백이 캔버스를 더 쓰지 않게 한 뒤에 없앤다.
            self.sync_shared_without_canvas();
            self.vertical = None;
        }
        self.apply_program(false);
        Ok(())
    }

    fn sync_shared_without_canvas(&self) {
        let mut state = self.shared.lock();
        state.canvas = SendPtr(ptr::null_mut());
        state.vertical = false;
        state.scene = None;
        state.item = 0;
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
    }

    /// 창이 닫히기 전에 미리보기를 없앤다.
    pub fn close_preview(&mut self) {
        self.preview = None;
    }

    // ── 송출·녹화 ─────────────────────────────────────────────────────

    /// 대상마다 서버가 받아 줄 때까지 기다렸다가 돌아온다. 한 곳이라도 되면 성공이고,
    /// 안 된 곳은 이유와 함께 돌려준다.
    pub fn start_stream(
        &mut self,
        targets: &[TargetSpec],
        settings: EncodeSettings,
    ) -> anyhow::Result<StartReport> {
        let vertical_video = self
            .vertical
            .as_ref()
            .map_or(ptr::null_mut(), |v| unsafe {
                obs::obs_canvas_get_video(v.canvas)
            });
        self.outputs.start_stream(targets, settings, vertical_video)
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
        self.outputs.start_recording(path, format, settings)
    }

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
        self.preview = None;
        self.sync_shared_without_canvas();
        // 웹 페이지 소스가 있었는지 지우기 전에 봐 둔다.
        let had_browser = audio::all_inputs()
            .iter()
            .any(|s| s.kind() == "browser_source");
        // 장면은 손에서 놓는 것만으로 지워지지 않는다. 주 캔버스가 붙잡고 있어서, 목록에서
        // 빼 주어야(remove) 한다. 안 빼면 libobs 가 꺼지는 도중에야 지워지는데, 그때는 웹 페이지
        // 소스(CEF)가 닫힐 틈이 없어 프로그램이 충돌한다.
        self.clear_all();
        unsafe {
            for channel in 0..=6 {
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
