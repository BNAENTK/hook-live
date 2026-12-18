//! OBS 의 "고급" 출력 방식에 있는 설정과 그 명령: 인코더 고르기와 인코더별 설정, 영상 형식, 소리 형식,
//! 네트워크, 녹화 파일 이름과 형식, 녹화 일시 정지·나누기·챕터, 사용자 지정 FFmpeg 출력, 자동 구성.
//!
//! 설정 값은 [`OutputPrefs`] 하나에 모아 `Prefs` 의 `output` 칸에 둔다. 칸이 통째로 없는 옛 설정 파일은
//! 기본값으로 읽히고, 기본값은 예전 동작과 같다. 옛 칸(`stream_encoder`, `record_format` 등)은 새 칸이
//! 비어 있을 때 대신 읽는다. 그래서 설정 파일을 따로 고쳐 쓰지 않아도 된다.

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::anyhow;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use studio_engine::more::{
    self, ContainerInfo, EncoderForm, EncoderInfo, EncoderPick, FfmpegOut, NetChoice, Network, RecordFile, RecordState,
    ScaleFilter, TargetMore,
};
use studio_engine::{EncoderChoice, Engine, OutputMore, Protocol, RateControl, StartOptions, TargetSpec, VideoMore};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::settings::{Prefs, KEY_MASK};
use crate::{blocking, prefs_of, text, win, with_engine, with_settings, AppState, Dirs, PrefsSaved, Reply};

// ── 설정 ──────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct OutputPrefs {
    // 0 keeps the existing profile's main output settings.
    pub tiktok_track: u32,
    pub vertical_track: u32,
    pub tiktok_kbps: u32,
    pub tiktok_short_edge: u32,
    /// 송출·세로 송출·녹화에 쓸 영상 인코더 id. 송출과 녹화는 비어 있으면 "자동", 세로는 "가로와 같게"다.
    pub stream_encoder: String,
    pub vertical_encoder: String,
    pub record_encoder: String,
    /// `역할:인코더 id`(예: `stream:obs_x264`) → 그 인코더의 설정. 설정 화면에서 고친 것만 들어 있다.
    pub encoder_settings: BTreeMap<String, Value>,
    /// 출력 크기 다시 맞추기(`가로x세로`). 비어 있으면 하지 않는다.
    pub stream_scale: String,
    pub stream_scale_filter: ScaleFilter,
    pub record_scale: String,
    pub record_scale_filter: ScaleFilter,
    /// 소리 인코더 id. 비어 있으면 AAC(`ffmpeg_aac`).
    pub stream_audio_encoder: String,
    pub record_audio_encoder: String,
    /// 트랙 1~6 의 비트레이트(kbps)와 이름. 0 과 빈 글자는 기본값을 쓴다.
    pub track_kbps: Vec<u32>,
    pub track_names: Vec<String>,
    /// 출력(축소) 크기, 분수 fps, 색 형식.
    pub video: VideoMore,
    /// `d3d11` 또는 `opengl`. 다음에 켤 때부터 먹는다.
    pub renderer: String,
    /// 44100 또는 48000. 다음에 켤 때부터 먹는다.
    pub sample_rate: u32,
    /// mono, stereo, 2.1, 4.0, 4.1, 5.1, 7.1. 다음에 켤 때부터 먹는다.
    pub speakers: String,
    /// Windows 가 통화 소리가 날 때 이 프로그램의 소리를 줄이지 못하게 한다.
    pub disable_ducking: bool,
    pub network: Network,
    /// 트위치 다시보기(VOD)에 넣을 소리 트랙(1~6). 0 이면 쓰지 않는다.
    pub vod_track: u32,
    pub file: RecordFile,
    pub ffmpeg: FfmpegOut,
}

impl Default for OutputPrefs {
    fn default() -> Self {
        Self {
            tiktok_track: 0,
            vertical_track: 0,
            tiktok_kbps: 0,
            tiktok_short_edge: 0,
            stream_encoder: String::new(),
            vertical_encoder: String::new(),
            record_encoder: String::new(),
            encoder_settings: BTreeMap::new(),
            stream_scale: String::new(),
            stream_scale_filter: ScaleFilter::Bicubic,
            record_scale: String::new(),
            record_scale_filter: ScaleFilter::Bicubic,
            stream_audio_encoder: String::new(),
            record_audio_encoder: String::new(),
            track_kbps: vec![0; 6],
            track_names: vec![String::new(); 6],
            video: VideoMore::default(),
            renderer: "d3d11".into(),
            sample_rate: 48_000,
            speakers: "stereo".into(),
            disable_ducking: false,
            network: Network::default(),
            vod_track: 0,
            file: RecordFile::default(),
            ffmpeg: FfmpegOut::default(),
        }
    }
}

/// `가로x세로` 를 읽는다. 읽지 못하면 (0, 0).
fn parse_size(text: &str) -> (u32, u32) {
    let mut parts = text.trim().split(['x', 'X', '×', '*']);
    let width = parts.next().and_then(|p| p.trim().parse::<u32>().ok());
    let height = parts.next().and_then(|p| p.trim().parse::<u32>().ok());
    match (width, height, parts.next()) {
        (Some(w), Some(h), None) if (32..=7680).contains(&w) && (32..=4320).contains(&h) => (w & !1, h & !1),
        _ => (0, 0),
    }
}

fn clean_size(text: &str) -> String {
    match parse_size(text) {
        (0, _) | (_, 0) => String::new(),
        (w, h) => format!("{w}x{h}"),
    }
}

impl OutputPrefs {
    /// 화면에서 온 값을 범위 안으로 다듬는다.
    pub fn cleaned(mut self) -> Self {
        for id in [&mut self.stream_encoder, &mut self.vertical_encoder, &mut self.record_encoder] {
            *id = id.trim().to_string();
        }
        // 빈 설정은 "고치지 않았다"와 같으니 두지 않는다.
        self.encoder_settings.retain(|key, value| key.contains(':') && value.as_object().is_some_and(|o| !o.is_empty()));
        self.stream_scale = clean_size(&self.stream_scale);
        self.record_scale = clean_size(&self.record_scale);
        if self.tiktok_kbps != 0 {
            self.tiktok_kbps = self.tiktok_kbps.clamp(500, 51_000);
        }
        if self.tiktok_short_edge != 0 {
            self.tiktok_short_edge = self.tiktok_short_edge.clamp(144, 2160) / 2 * 2;
        }
        self.track_kbps.resize(6, 0);
        for kbps in &mut self.track_kbps {
            if *kbps != 0 {
                *kbps = (*kbps).clamp(32, 1024);
            }
        }
        self.track_names.resize(6, String::new());
        for name in &mut self.track_names {
            *name = name.trim().chars().take(60).collect();
        }
        self.video = self.video.cleaned();
        if self.renderer != "opengl" {
            self.renderer = "d3d11".into();
        }
        if self.sample_rate != 44_100 {
            self.sample_rate = 48_000;
        }
        if !more::SPEAKERS.contains(&self.speakers.as_str()) {
            self.speakers = "stereo".into();
        }
        self.network = self.network.cleaned();
        self.vod_track = self.vod_track.min(6);
        self.file = self.file.cleaned();
        self.ffmpeg = self.ffmpeg.cleaned();
        self
    }
}

impl Prefs {
    /// 송출에 고른 영상 인코더 id. 새 칸이 비어 있으면 옛 칸(x264, nvenc …)을 읽는다. 둘 다 없으면 자동이다.
    pub fn stream_encoder_id(&self) -> String {
        match self.output.stream_encoder.is_empty() {
            true => more::choice_id(self.stream_encoder).to_string(),
            false => self.output.stream_encoder.clone(),
        }
    }

    pub fn record_encoder_id(&self) -> String {
        match self.output.record_encoder.is_empty() {
            true => more::choice_id(self.record_encoder).to_string(),
            false => self.output.record_encoder.clone(),
        }
    }

    /// 녹화 형식. 새 칸이 비어 있으면 옛 칸을 읽는다. 옛 `mp4` 는 하이브리드 MP4 로 녹화해 왔다.
    pub fn record_container(&self) -> String {
        if !self.output.file.container.is_empty() {
            return self.output.file.container.clone();
        }
        match self.record_format.as_str() {
            "mp4" => "hybrid_mp4".into(),
            other => other.to_string(),
        }
    }

    /// 엔진에 넘길 고급 출력 설정. 송출 대상마다의 값(사용자 이름·암호)은 [`arm`] 이 따로 채운다.
    pub fn output_more(&self) -> OutputMore {
        let o = &self.output;
        let pick = |role: &str, id: String, scale: &str, filter: ScaleFilter| {
            let settings = o.encoder_settings.get(&format!("{role}:{id}")).cloned().unwrap_or(Value::Null);
            let (width, height) = parse_size(scale);
            EncoderPick { id, settings, width, height, filter }
        };
        OutputMore {
            tiktok_track: o.tiktok_track,
            vertical_track: o.vertical_track,
            tiktok_kbps: o.tiktok_kbps,
            tiktok_short_edge: o.tiktok_short_edge,
            stream: pick("stream", self.stream_encoder_id(), &o.stream_scale, o.stream_scale_filter),
            vertical: pick("vertical", o.vertical_encoder.clone(), &o.stream_scale, o.stream_scale_filter),
            record: pick("record", self.record_encoder_id(), &o.record_scale, o.record_scale_filter),
            stream_audio: o.stream_audio_encoder.clone(),
            record_audio: o.record_audio_encoder.clone(),
            track_kbps: o.track_kbps.clone(),
            track_names: o.track_names.clone(),
            network: o.network.clone(),
            vod_track: o.vod_track,
            file: o.file.clone(),
            ffmpeg: o.ffmpeg.clone(),
            targets: HashMap::new(),
        }
    }

    pub fn start_options(&self) -> StartOptions {
        StartOptions {
            video: self.output.video.clone(),
            sample_rate: self.output.sample_rate,
            speakers: self.output.speakers.clone(),
            opengl: self.output.renderer == "opengl",
        }
    }
}

/// 송출 대상 하나에 딸린 값. 대상 목록과 따로 둔다(대상 id → 값). 암호는 스트림 키처럼 잠가서 적는다.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct TargetAuth {
    pub username: String,
    /// 잠근 암호(16진수). 풀려면 `win::unprotect`.
    pub password: String,
    /// 트위치 대역폭 시험 모드.
    pub bwtest: bool,
}

// ── 엔진 켜기와 넘기기 ────────────────────────────────────────────────

/// 켤 때 먹인 값. 설정 화면이 "다시 켜야 바뀐다"를 알리는 데 쓴다.
static RUNNING: OnceLock<StartOptions> = OnceLock::new();

/// 설정대로 엔진을 켠다. OpenGL 로 켜지 못했으면 렌더러 설정을 되돌려 다음에는 켜지게 한다.
pub(crate) fn start_engine(prefs: &Prefs, dirs: &Dirs) -> anyhow::Result<Engine> {
    let options = prefs.start_options();
    let mut engine = match Engine::start_with(prefs.video, &dirs.home, &options) {
        Ok(engine) => engine,
        Err(e) if options.opengl => {
            reset_renderer(&dirs.settings);
            return Err(e.context("OpenGL 렌더러로 켜지 못했습니다. 렌더러를 Direct3D 11 로 되돌렸으니 다시 실행해 주세요."));
        }
        Err(e) => return Err(e),
    };
    let _ = RUNNING.set(options);
    engine.set_output_more(prefs.output_more());
    follow(prefs);
    Ok(engine)
}

/// 설정 파일의 렌더러 값만 Direct3D 11 로 고쳐 쓴다. 엔진이 켜지지 않아 설정 화면을 열 수 없을 때 쓴다.
fn reset_renderer(settings: &Path) {
    let Ok(text) = std::fs::read_to_string(settings) else { return };
    let Ok(mut value) = serde_json::from_str::<Value>(&text) else { return };
    if let Some(output) = value.get_mut("output").and_then(Value::as_object_mut) {
        output.insert("renderer".into(), Value::String("d3d11".into()));
        if let Err(e) = crate::settings::write_json(settings, &value) {
            log::warn!("렌더러 설정을 되돌리지 못했다: {e:#}");
        }
    }
}

/// 설정에서 바로 따라가는 값(더킹 끄기)을 새 설정에 맞춘다.
pub(crate) fn follow(prefs: &Prefs) {
    let opt_out = prefs.output.disable_ducking;
    // COM 을 이 스레드에서만 켰다 끄려고 따로 돌린다.
    std::thread::spawn(move || {
        if !set_ducking_opt_out(opt_out) {
            log::warn!("Windows 오디오 더킹 설정을 바꾸지 못했다");
        }
    });
}

/// 지금 설정을 엔진에 넣어 둔다. 송출·녹화·다시보기를 시작하기 바로 전에 부른다.
/// 켜 둔 송출 대상의 사용자 이름과 암호도 여기서 풀어 넘긴다.
pub(crate) fn arm(state: &AppState) -> Reply<()> {
    let more = {
        let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
        let mut more = guard.prefs.output_more();
        for t in guard.targets.iter().filter(|t| t.enabled) {
            let Some(auth) = guard.target_more.get(&t.id) else { continue };
            more.targets.insert(t.id.clone(), open_auth(auth, &t.name)?);
        }
        more
    };
    with_engine(state, |e| {
        e.set_output_more(more);
        Ok(())
    })
}

fn open_auth(auth: &TargetAuth, name: &str) -> Reply<TargetMore> {
    let password = match auth.password.is_empty() {
        true => String::new(),
        false => win::unprotect(&auth.password)
            .ok_or_else(|| format!("'{name}' 의 암호를 읽지 못했습니다. 송출 대상을 눌러 암호를 다시 넣어 주세요."))?,
    };
    Ok(TargetMore {
        username: auth.username.clone(),
        password,
        bwtest: auth.bwtest,
    })
}

/// 녹화 파일 경로 둘: 이번에 녹화할 방향의 것과, 가로·세로를 같이 녹화할 때의 세로 것.
///
/// 이름 형식을 정하지 않았으면 예전 이름(날짜 시각.밀리초)을 쓴다. 같은 이름의 파일이 있으면 OBS 처럼
/// 번호를 붙이고, "덮어쓰기"를 켜 두었으면 있던 파일을 지운다.
pub(crate) fn record_paths(prefs: &Prefs, vertical: bool) -> (PathBuf, PathBuf) {
    let dir = PathBuf::from(&prefs.record_dir);
    let o = &prefs.output;
    let ext = match o.ffmpeg.enabled {
        true => o.ffmpeg.extension.clone(),
        false => more::container_ext(&prefs.record_container()).to_string(),
    };
    let file = &o.file;
    let mut name = if file.name_format.is_empty() {
        chrono::Local::now().format("%Y-%m-%d %H-%M-%S%.3f").to_string()
    } else {
        let full = more::file_name(&file.name_format, &ext, file.no_spaces);
        full.strip_suffix(&format!(".{ext}")).unwrap_or(&full).to_string()
    };
    let mut tail = " vertical";
    if file.no_spaces {
        name = name.replace(' ', "_");
        tail = "_vertical";
    }
    let make = |suffix: &str| free_path(dir.join(format!("{name}{suffix}.{ext}")), file.overwrite, file.no_spaces);
    let side = make(tail);
    match vertical {
        true => (side.clone(), side),
        false => (make(""), side),
    }
}

fn free_path(path: PathBuf, overwrite: bool, no_spaces: bool) -> PathBuf {
    // 이름 형식에 `/` 를 넣어 폴더를 나눈 경우.
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if !path.exists() {
        return path;
    }
    if overwrite {
        let _ = std::fs::remove_file(&path);
        return path;
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    for n in 2..10_000 {
        let name = match no_spaces {
            true => format!("{stem}_{n}.{ext}"),
            false => format!("{stem} ({n}).{ext}"),
        };
        let candidate = path.with_file_name(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    path
}

// ── Windows 오디오 더킹 ───────────────────────────────────────────────

/// 이 프로그램의 소리 세션에 "더킹에서 빼 달라"를 적거나 지운다. OBS 가 하는 것과 같다:
/// 기본 재생 장치의 세션 관리자에서 이 프로세스의 세션을 얻어 `SetDuckingPreference` 를 부른다.
/// windows-sys 에는 COM 인터페이스 선언이 없어서 가상 함수 표의 자리 번호로 직접 부른다.
fn set_ducking_opt_out(opt_out: bool) -> bool {
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    const CLSID_ENUMERATOR: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
    const IID_ENUMERATOR: GUID = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
    const IID_SESSION_MANAGER2: GUID = GUID::from_u128(0x77AA99A0_1BD6_484F_8BC7_2C654C9A9B6F);
    const IID_SESSION_CONTROL2: GUID = GUID::from_u128(0xBFB7FF88_7239_4FC9_8FA2_07C950BE9C6D);

    type Obj = *mut c_void;
    /// COM 객체의 가상 함수 표에서 `index` 번째 함수의 주소.
    unsafe fn slot(this: Obj, index: usize) -> *const c_void {
        *(*(this as *const *const *const c_void)).add(index)
    }
    unsafe fn release(this: Obj) {
        if !this.is_null() {
            let f: unsafe extern "system" fn(Obj) -> u32 = std::mem::transmute(slot(this, 2));
            f(this);
        }
    }

    unsafe {
        let com = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) >= 0;
        let (mut enumerator, mut device, mut manager, mut control, mut control2): (Obj, Obj, Obj, Obj, Obj) =
            (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        let mut ok = CoCreateInstance(&CLSID_ENUMERATOR, std::ptr::null_mut(), CLSCTX_ALL, &IID_ENUMERATOR, &mut enumerator) >= 0
            && !enumerator.is_null();
        if ok {
            // IMMDeviceEnumerator::GetDefaultAudioEndpoint(eRender = 0, eConsole = 0, 장치)
            let f: unsafe extern "system" fn(Obj, i32, i32, *mut Obj) -> i32 = std::mem::transmute(slot(enumerator, 4));
            ok = f(enumerator, 0, 0, &mut device) >= 0 && !device.is_null();
        }
        if ok {
            // IMMDevice::Activate(인터페이스, 실행 자리, 매개변수 없음, 결과)
            let f: unsafe extern "system" fn(Obj, *const GUID, u32, *mut c_void, *mut Obj) -> i32 =
                std::mem::transmute(slot(device, 3));
            ok = f(device, &IID_SESSION_MANAGER2, CLSCTX_ALL, std::ptr::null_mut(), &mut manager) >= 0 && !manager.is_null();
        }
        if ok {
            // IAudioSessionManager::GetAudioSessionControl(기본 세션, 깃발 없음, 결과)
            let f: unsafe extern "system" fn(Obj, *const GUID, u32, *mut Obj) -> i32 = std::mem::transmute(slot(manager, 3));
            ok = f(manager, std::ptr::null(), 0, &mut control) >= 0 && !control.is_null();
        }
        if ok {
            // IUnknown::QueryInterface(IAudioSessionControl2)
            let f: unsafe extern "system" fn(Obj, *const GUID, *mut Obj) -> i32 = std::mem::transmute(slot(control, 0));
            ok = f(control, &IID_SESSION_CONTROL2, &mut control2) >= 0 && !control2.is_null();
        }
        if ok {
            // IAudioSessionControl2::SetDuckingPreference(빼 달라). IUnknown 3 + IAudioSessionControl 9 + 앞의 4 = 16 번째.
            let f: unsafe extern "system" fn(Obj, i32) -> i32 = std::mem::transmute(slot(control2, 16));
            ok = f(control2, opt_out as i32) >= 0;
        }
        for object in [control2, control, manager, device, enumerator] {
            release(object);
        }
        if com {
            CoUninitialize();
        }
        ok
    }
}

// ── 설정 화면 ─────────────────────────────────────────────────────────

/// 켤 때 먹인 값(다시 켜야 바뀌는 것).
#[derive(Serialize)]
pub struct Running {
    sample_rate: u32,
    speakers: String,
    renderer: &'static str,
}

/// 설정 화면이 목록을 채우는 데 쓰는 것.
#[derive(Serialize)]
pub struct Options {
    encoders: Vec<EncoderInfo>,
    containers: Vec<ContainerInfo>,
    bind_ips: Vec<NetChoice>,
    ip_families: Vec<NetChoice>,
    /// 켜 둔 가로·세로 송출 대상이 모두 받는 영상·소리 코덱. 비어 있으면 가리지 않는다.
    stream_video: Vec<String>,
    stream_audio: Vec<String>,
    vertical_video: Vec<String>,
    /// 프로그램 폴더에 OpenGL 렌더러가 있는지.
    opengl: bool,
    name_format: &'static str,
    video_formats: Vec<&'static str>,
    color_spaces: Vec<&'static str>,
    speakers: Vec<&'static str>,
    running: Running,
}

/// 여러 대상이 받는 코덱의 교집합. 빈 목록(가리지 않음)은 건너뛴다.
fn common(lists: Vec<Vec<String>>) -> Vec<String> {
    let mut out: Option<Vec<String>> = None;
    for list in lists.into_iter().filter(|l| !l.is_empty()) {
        out = Some(match out {
            None => list,
            Some(kept) => kept.into_iter().filter(|c| list.contains(c)).collect(),
        });
    }
    out.unwrap_or_default()
}

/// 사용자 지정 FFmpeg 출력에서 고를 수 있는 컨테이너 형식. 엔진이 FFmpeg 을 불러 둔 뒤라야 채워진다.
#[tauri::command]
pub fn ffmpeg_formats(state: State<AppState>) -> Reply<Vec<studio_engine::ffmpeg::FormatInfo>> {
    with_engine(&state, |_| Ok(studio_engine::ffmpeg::formats()))
}

/// `format` 형식에 담을 수 있는 FFmpeg 인코더. 형식을 비우면 인코더 전부다.
#[tauri::command]
pub fn ffmpeg_encoders(state: State<AppState>, format: String) -> Reply<Vec<studio_engine::ffmpeg::CodecInfo>> {
    with_engine(&state, |_| Ok(studio_engine::ffmpeg::encoders(&format)))
}

#[tauri::command]
pub fn output_options(state: State<AppState>) -> Reply<Options> {
    let targets: Vec<(String, bool)> = {
        let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
        guard
            .targets
            .iter()
            .filter(|t| t.enabled)
            .map(|t| (t.server.clone(), t.layout == studio_engine::Layout::Vertical))
            .collect()
    };
    with_engine(&state, |_| {
        let codecs = |vertical: bool, video: bool| {
            common(
                targets
                    .iter()
                    .filter(|(_, v)| *v == vertical)
                    .filter_map(|(server, _)| more::stream_codecs(server))
                    .map(|(v, a)| if video { v } else { a })
                    .collect(),
            )
        };
        let (bind_ips, ip_families) = more::network_choices();
        let running = RUNNING.get().cloned().unwrap_or_default();
        Ok(Options {
            encoders: more::encoders(),
            containers: more::containers(),
            bind_ips,
            ip_families,
            stream_video: codecs(false, true),
            stream_audio: common(vec![codecs(false, false), codecs(true, false)]),
            vertical_video: codecs(true, true),
            opengl: more::opengl_available(),
            name_format: more::DEFAULT_NAME_FORMAT,
            video_formats: more::VIDEO_FORMATS.to_vec(),
            color_spaces: more::COLOR_SPACES.to_vec(),
            speakers: more::SPEAKERS.to_vec(),
            running: Running {
                sample_rate: running.sample_rate,
                speakers: running.speakers,
                renderer: if running.opengl && more::opengl_available() { "opengl" } else { "d3d11" },
            },
        })
    })
}

/// 인코더의 설정 항목과 값. `settings` 는 화면에서 고치는 중인 값이고, 없으면 넣어 둔 값을, 그것도 없으면
/// 간단 설정(비트레이트, 키프레임 간격 등)을 옮긴 값을 보여 준다.
#[tauri::command]
pub fn encoder_form(state: State<AppState>, role: String, id: String, settings: Option<Value>) -> Reply<EncoderForm> {
    let prefs = prefs_of(&state)?;
    let filled = |v: &Value| v.as_object().is_some_and(|o| !o.is_empty());
    let given = settings.filter(filled);
    let saved = prefs.output.encoder_settings.get(&format!("{role}:{id}")).cloned().filter(filled);
    with_engine(&state, |_| {
        let settings = match given.or(saved) {
            Some(settings) => settings,
            None if more::encoders().iter().any(|e| e.id == id && e.video) => {
                let base = match role.as_str() {
                    "record" => prefs.record_encode(),
                    "vertical" => {
                        let mut base = prefs.stream_encode();
                        base.video_kbps = prefs.vertical_video_kbps.unwrap_or(base.video_kbps);
                        base
                    }
                    _ => prefs.stream_encode(),
                };
                more::encoder_seed(&id, &base)
            }
            None => Value::Object(Default::default()),
        };
        more::encoder_form(&id, &settings)
    })
}

/// 파일 이름 형식이 지금 어떤 이름이 되는지.
#[tauri::command]
pub fn file_name_preview(state: State<AppState>, format: String, no_spaces: bool, extension: String) -> Reply<String> {
    with_engine(&state, |_| Ok(more::file_name(&format, &extension, no_spaces)))
}

// ── 녹화 단추 ─────────────────────────────────────────────────────────

#[tauri::command]
pub fn record_state(state: State<AppState>) -> Reply<RecordState> {
    with_engine(&state, |e| Ok(e.record_state()))
}

/// 녹화를 잠깐 멈추거나(`paused` = true) 다시 잇는다.
#[tauri::command]
pub fn record_pause(state: State<AppState>, paused: bool) -> Reply<RecordState> {
    with_engine(&state, |e| {
        e.pause_recording(paused)?;
        Ok(e.record_state())
    })
}

/// 녹화 파일을 지금 나눈다.
#[tauri::command]
pub fn record_split(state: State<AppState>) -> Reply<RecordState> {
    with_engine(&state, |e| {
        e.split_recording()?;
        Ok(e.record_state())
    })
}

/// 녹화 파일에 챕터 표시를 넣는다. 이름을 주지 않으면 OBS 처럼 녹화 엔진이 번호로 짓는다.
#[tauri::command]
pub fn record_chapter(state: State<AppState>, name: Option<String>) -> Reply<RecordState> {
    with_engine(&state, |e| {
        e.add_chapter(name.as_deref().unwrap_or("").trim())?;
        Ok(e.record_state())
    })
}

// ── 송출 대상의 인증과 트위치 시험 모드 ───────────────────────────────

#[derive(Serialize)]
pub struct TargetAuthView {
    username: String,
    has_password: bool,
    bwtest: bool,
}

#[tauri::command]
pub fn target_more_get(state: State<AppState>, id: String) -> Reply<TargetAuthView> {
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    let auth = guard.target_more.get(&id).cloned().unwrap_or_default();
    Ok(TargetAuthView {
        username: auth.username,
        has_password: !auth.password.is_empty(),
        bwtest: auth.bwtest,
    })
}

/// 송출 대상의 사용자 이름·암호와 트위치 시험 모드를 넣는다. `password` 가 비어 있으면 넣어 둔 암호를 그대로
/// 두고, 사용자 이름을 지우면 암호도 지운다.
#[tauri::command]
pub fn target_more_save(
    state: State<AppState>,
    id: String,
    username: String,
    password: Option<String>,
    bwtest: bool,
) -> Reply<()> {
    with_settings(&state, |s| {
        // 지운 대상에 딸려 있던 값은 같이 치운다.
        let ids: Vec<String> = s.targets.iter().map(|t| t.id.clone()).collect();
        s.target_more.retain(|key, _| ids.contains(key));
        if !ids.contains(&id) {
            anyhow::bail!("송출 대상을 찾지 못했습니다.");
        }
        let username = username.trim().to_string();
        let mut auth = s.target_more.get(&id).cloned().unwrap_or_default();
        match password.as_deref().map(str::trim) {
            None | Some("") | Some(KEY_MASK) => {}
            Some(plain) => {
                auth.password = win::protect(plain).ok_or_else(|| anyhow!("암호를 안전하게 저장하지 못했습니다."))?;
            }
        }
        if username.is_empty() {
            auth.password.clear();
        }
        auth.username = username;
        auth.bwtest = bwtest;
        if auth.username.is_empty() && !auth.bwtest {
            s.target_more.remove(&id);
        } else {
            s.target_more.insert(id, auth);
        }
        Ok(())
    })
}

// ── 자동 구성 ─────────────────────────────────────────────────────────

/// 자동 구성이 권하는 설정.
#[derive(Serialize, Deserialize, Clone)]
pub struct AutoPlan {
    /// `stream`(송출 우선) 또는 `record`(녹화 우선).
    pub mode: String,
    pub encoder: String,
    pub encoder_name: String,
    /// 출력 크기와 fps.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// 송출 우선일 때의 영상 비트레이트.
    pub video_kbps: u32,
    /// 녹화 우선일 때의 품질 값(CQP·CRF).
    pub quality: u32,
}

#[derive(Serialize)]
pub struct AutoReport {
    plan: AutoPlan,
    /// 한 일을 차례대로 적은 것.
    steps: Vec<String>,
    /// 잰 올리기 속도. 시험하지 않았으면 없다.
    bandwidth_kbps: Option<u32>,
}

/// OBS 자동 구성 마법사가 쓰는 어림 식: 크기와 fps 로 알맞은 비트레이트를 셈한다.
fn estimate_kbps(width: u32, height: u32, fps: u32) -> u32 {
    let value = |w: f64, h: f64, f: f64| (w * h).powf(0.85) * f.powf(1.1).sqrt();
    let unit = value(1280.0, 720.0, 30.0) / 3000.0;
    (value(width as f64, height as f64, fps as f64) / unit).round() as u32
}

/// 송출에 권할 비트레이트의 위쪽 한도. 큰 방송 플랫폼들이 받는 값이다.
const STREAM_KBPS_CAP: u32 = 6000;
/// 대역폭 시험 때 보내 보는 속도.
const BANDWIDTH_PROBE_KBPS: u32 = 10_000;

fn auto_run(app: &AppHandle, mode: &str, bandwidth: bool) -> Reply<AutoReport> {
    let state = app.state::<AppState>();
    let prefs = prefs_of(&state)?;
    let (cw, ch, fps) = (prefs.video.width, prefs.video.height, prefs.video.fps.max(1));
    let mut steps: Vec<String> = Vec::new();
    let mut say = |line: String| {
        let _ = app.emit("autoconfig-step", &line);
        steps.push(line);
    };
    let record = mode == "record";

    // 1. 그래픽 카드 인코더.
    let (hardware, known) = with_engine(&state, |_| Ok((more::hardware_encoders(), more::encoders())))?;
    let name_of = |id: &str| known.iter().find(|e| e.id == id).map_or(id.to_string(), |e| e.name.clone());
    match hardware.first() {
        Some(id) => say(format!("그래픽 카드 인코더를 찾았습니다: {}", name_of(id))),
        None => say("그래픽 카드 인코더가 없습니다. x264(CPU)로 얼마나 버티는지 재 봅니다.".into()),
    }

    // 2. x264 부하 시험. 그래픽 카드 인코더가 있으면 캔버스 크기로 한 번만 재서 참고로 남긴다.
    let halves = fps >= 50;
    let mut tries: Vec<(u32, u32, u32)> = Vec::new();
    for div in [1.0f64, 1.5, 2.0, 3.0] {
        let (w, h) = (((cw as f64 / div) as u32) & !1, ((ch as f64 / div) as u32) & !1);
        if w < 320 || h < 180 {
            continue;
        }
        tries.push((w, h, 1));
        if halves {
            tries.push((w, h, 2));
        }
    }
    let mut passed: Option<(u32, u32, u32)> = None;
    for (w, h, divisor) in tries.iter().copied() {
        let rate = fps / divisor;
        say(format!("x264 부하 시험: {w}x{h} {rate}fps 로 3초 인코딩합니다."));
        let kbps = estimate_kbps(w, h, rate).clamp(800, 12_000);
        let probe = match with_engine(&state, |e| e.probe_x264(w, h, divisor, kbps)) {
            Ok(probe) => probe,
            Err(e) => {
                say(format!("시험을 시작하지 못했습니다: {e}"));
                break;
            }
        };
        std::thread::sleep(Duration::from_secs(3));
        let result = probe.finish();
        // 건너뛴 프레임이 2% 이하면 버틴다고 본다.
        let ok = result.error.is_none() && result.frames > 0 && result.skipped * 50 <= result.frames;
        say(format!(
            "  넘긴 프레임 {}장 가운데 {}장을 건너뛰었습니다. {}",
            result.frames,
            result.skipped,
            if ok { "충분합니다." } else { "버겁습니다." }
        ));
        if ok {
            passed = Some((w, h, divisor));
        }
        if ok || !hardware.is_empty() {
            break;
        }
    }

    // 3. 권장 설정.
    let (encoder, width, height, rate) = match (hardware.first(), passed) {
        (Some(id), _) => (id.clone(), cw, ch, fps),
        (None, Some((w, h, divisor))) => ("obs_x264".to_string(), w, h, fps / divisor),
        (None, None) => {
            // 가장 가벼운 조합도 버거웠다. 그래도 그 조합을 권한다.
            let (w, h, divisor) = tries.last().copied().unwrap_or((cw, ch, 1));
            say("x264 로는 어느 조합도 여유롭지 않았습니다. 가장 가벼운 조합을 권합니다.".into());
            ("obs_x264".to_string(), w, h, fps / divisor)
        }
    };
    let mut video_kbps = estimate_kbps(width, height, rate).clamp(800, STREAM_KBPS_CAP);

    // 4. 대역폭 시험. 스트림 키가 든 RTMP 대상이 있을 때만 그 서버로 한다.
    let mut bandwidth_kbps = None;
    if bandwidth && !record {
        let found = {
            let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
            let rtmp = |server: &str| matches!(Protocol::parse(server), Some(Protocol::Rtmp | Protocol::Rtmps));
            guard.targets.iter().find(|t| t.enabled && !crate::fixed::protected(t) && !t.key.is_empty() && rtmp(&t.server)).map(|t| {
                (t.clone(), guard.target_more.get(&t.id).cloned().unwrap_or_default())
            })
        };
        match found {
            None => say("스트림 키가 든 RTMP 송출 대상이 없어 대역폭 시험은 건너뛰었습니다.".into()),
            Some((target, auth)) => {
                say(format!("대역폭 시험: '{}' 서버로 10초 동안 보내 봅니다.", target.name));
                let started = win::unprotect(&target.key)
                    .ok_or_else(|| "스트림 키를 읽지 못했습니다.".to_string())
                    .and_then(|key| {
                        let mut extra = open_auth(&auth, &target.name)?;
                        // 트위치는 시험 모드로 보내 방송이 실제로 나가지 않게 한다.
                        extra.bwtest = more::is_twitch(&target.server);
                        let spec = TargetSpec {
                            fixed: false,
                            id: target.id.clone(),
                            name: target.name.clone(),
                            server: target.server.clone(),
                            key,
                            layout: target.layout,
                        };
                        with_engine(&state, |e| e.probe_bandwidth(&spec, extra, BANDWIDTH_PROBE_KBPS))
                    });
                match started {
                    Err(e) => say(format!("서버에 붙지 못해 대역폭 시험은 건너뛰었습니다: {e}")),
                    Ok(probe) => {
                        std::thread::sleep(Duration::from_secs(10));
                        let result = probe.finish();
                        match result.error {
                            Some(error) => say(format!("시험 도중 연결이 끊겼습니다: {error}")),
                            None => {
                                say(format!("올리기 속도는 약 {} kbps 입니다(버린 프레임 {}장).", result.kbps, result.dropped));
                                bandwidth_kbps = Some(result.kbps);
                                // 잰 값의 4분의 3 을 넘지 않게 한다. 소리와 여유분을 남긴다.
                                video_kbps = video_kbps.min((result.kbps * 3 / 4).max(800));
                            }
                        }
                    }
                }
            }
        }
    } else if !record {
        say("대역폭 시험은 하지 않았습니다.".into());
    }

    let plan = AutoPlan {
        mode: if record { "record".into() } else { "stream".into() },
        encoder_name: name_of(&encoder),
        encoder,
        width,
        height,
        fps: rate,
        video_kbps,
        // 그래픽 카드 인코더의 CQP 20, x264 의 CRF 20 은 눈으로 구별하기 어려운 화질이다.
        quality: 20,
    };
    Ok(AutoReport { plan, steps, bandwidth_kbps })
}

/// 자동 구성 시험을 돌리고 권장 설정을 돌려준다. 설정은 바꾸지 않는다. 진행 상황은 `autoconfig-step` 으로 알린다.
#[tauri::command]
pub async fn autoconfig_run(app: AppHandle, mode: String, bandwidth: bool) -> Reply<AutoReport> {
    blocking(move || auto_run(&app, &mode, bandwidth)).await
}

/// 권장 설정을 지금 프로필에 적용한다.
#[tauri::command]
pub fn autoconfig_apply(app: AppHandle, state: State<AppState>, plan: AutoPlan) -> Reply<PrefsSaved> {
    let mut prefs = prefs_of(&state)?;
    let canvas = (prefs.video.width, prefs.video.height);
    if plan.mode == "record" {
        prefs.output.record_encoder = plan.encoder.clone();
        prefs.record_encoder = EncoderChoice::Auto;
        prefs.record_rate = RateControl::Cqp;
        prefs.record_cqp = plan.quality;
        // 그 인코더에 따로 고쳐 둔 설정이 있으면 위 값이 먹지 않으므로 지운다.
        prefs.output.encoder_settings.remove(&format!("record:{}", plan.encoder));
    } else {
        prefs.output.stream_encoder = plan.encoder.clone();
        prefs.stream_encoder = EncoderChoice::Auto;
        prefs.stream_rate = RateControl::Cbr;
        prefs.stream_video_kbps = plan.video_kbps;
        prefs.output.encoder_settings.remove(&format!("stream:{}", plan.encoder));
        prefs.stream_height = 0;
        prefs.output.stream_scale.clear();
        let scaled = (plan.width, plan.height) != canvas;
        prefs.output.video.out_width = if scaled { plan.width } else { 0 };
        prefs.output.video.out_height = if scaled { plan.height } else { 0 };
        prefs.video.fps = plan.fps.clamp(1, 240);
        prefs.output.video.fps_num = 0;
        prefs.output.video.fps_den = 0;
    }
    let prefs = prefs.cleaned().map_err(text)?;
    crate::install_prefs(&app, prefs, |_| {}, |s, prefs| s.prefs = prefs.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn reads_sizes() {
        assert_eq!(parse_size("1280x720"), (1280, 720));
        assert_eq!(parse_size(" 1921 X 1081 "), (1920, 1080));
        assert_eq!(parse_size("1280×720"), (1280, 720));
        assert_eq!(parse_size("1280"), (0, 0));
        assert_eq!(parse_size("1280x720x3"), (0, 0));
        assert_eq!(parse_size("8x8"), (0, 0));
        assert_eq!(clean_size("abc"), "");
        assert_eq!(clean_size("854x480"), "854x480");
    }

    #[test]
    fn independent_outputs_survive_profile_save() {
        let mut p = Prefs::default();
        p.output.tiktok_track = 2;
        p.output.vertical_track = 3;
        p.output.tiktok_kbps = 3800;
        p.output.tiktok_short_edge = 720;
        p.record_keyint = 4;
        p.stream_max_kbps = 9000;
        p.record_max_kbps = 17000;
        p.replay_seconds = 600;
        let saved = serde_json::to_string(&p).unwrap();
        let mut p = serde_json::from_str::<Prefs>(&saved).unwrap().cleaned().unwrap();
        let out = p.output_more();
        assert_eq!((out.tiktok_track, out.vertical_track), (2, 3));
        assert_eq!((out.tiktok_kbps, out.tiktok_short_edge), (3800, 720));
        assert_eq!((p.stream_encode().tracks, p.stream_encode().max_kbps), (1, 9000));
        assert_eq!((p.record_encode().keyint_sec, p.record_encode().max_kbps), (4, 17000));
        assert_eq!(p.replay_seconds, 600);
        p.output.tiktok_track = 7;
        assert!(p.cleaned().is_err());
    }

    #[test]
    fn old_settings_file_keeps_old_behavior() {
        // 새 칸이 하나도 없는 옛 설정 파일.
        let old = r#"{"video":{"width":1280,"height":720,"fps":30},"stream_video_kbps":4500,
            "stream_encoder":"nvenc","record_encoder":"auto","record_format":"mp4","record_split_min":15,"targets":[]}"#;
        let settings: Settings = serde_json::from_str(old).expect("옛 설정 파일을 읽는다");
        let prefs = &settings.prefs;
        assert_eq!(prefs.video.fps, 30);
        assert_eq!(prefs.stream_encoder_id(), "obs_nvenc_h264_tex");
        assert_eq!(prefs.record_encoder_id(), "");
        assert_eq!(prefs.record_container(), "hybrid_mp4");
        assert!(settings.target_more.is_empty());
        let more = prefs.output_more();
        assert_eq!(more.stream.id, "obs_nvenc_h264_tex");
        assert_eq!((more.tiktok_track, more.vertical_track, more.tiktok_kbps, more.tiktok_short_edge), (0, 0, 0, 0));
        assert_eq!(prefs.record_encode().keyint_sec, 2);
        assert!(more.stream.settings.is_null());
        assert_eq!((more.stream.width, more.stream.height), (0, 0));
        assert!(more.vertical.id.is_empty());
        assert_eq!(more.network, Network::default());
        assert_eq!((more.network.max_retries, more.network.retry_sec), (10, 2));
        assert!(more.network.delay_preserve);
        assert_eq!(more.file, RecordFile::default());
        assert!(!more.ffmpeg.enabled);
        assert_eq!(more.vod_track, 0);
        let start = prefs.start_options();
        assert_eq!(start, StartOptions::default());
        assert_eq!(start.video, VideoMore::default());
    }

    #[test]
    fn new_values_survive_a_round_trip() {
        let mut prefs = Prefs::default();
        prefs.output.stream_encoder = "obs_nvenc_hevc_tex".into();
        prefs.output.encoder_settings.insert("stream:obs_nvenc_hevc_tex".into(), serde_json::json!({ "bitrate": 8000 }));
        prefs.output.encoder_settings.insert("stream:empty".into(), serde_json::json!({}));
        prefs.output.stream_scale = "1280 x 720".into();
        prefs.output.video.fps_num = 60_000;
        prefs.output.video.fps_den = 1001;
        prefs.output.file.container = "fragmented_mp4".into();
        prefs.output.track_kbps = vec![192];
        let prefs = prefs.cleaned().expect("다듬기");
        let text = serde_json::to_string(&prefs).expect("적기");
        let back: Prefs = serde_json::from_str(&text).expect("읽기");
        assert_eq!(back.stream_encoder_id(), "obs_nvenc_hevc_tex");
        assert_eq!(back.output.stream_scale, "1280x720");
        assert_eq!(back.output.encoder_settings.len(), 1);
        assert_eq!(back.output.track_kbps, vec![192, 0, 0, 0, 0, 0]);
        assert_eq!(back.record_container(), "fragmented_mp4");
        let more = back.output_more();
        assert_eq!(more.stream.settings["bitrate"], 8000);
        assert_eq!((more.stream.width, more.stream.height), (1280, 720));
        assert_eq!((back.output.video.fps_num, back.output.video.fps_den), (60_000, 1001));
    }

    #[test]
    fn numbers_a_taken_file_name() {
        let dir = std::env::temp_dir().join(format!("hook-live-name-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("시험 폴더");
        let first = dir.join("a b.mkv");
        std::fs::write(&first, b"x").expect("시험 파일");
        assert_eq!(free_path(first.clone(), false, false), dir.join("a b (2).mkv"));
        assert_eq!(free_path(first.clone(), false, true), dir.join("a b_2.mkv"));
        assert_eq!(free_path(first.clone(), true, false), first);
        assert!(!first.exists(), "덮어쓰기를 켜면 있던 파일을 지운다");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn estimates_bitrate_like_obs() {
        assert_eq!(estimate_kbps(1280, 720, 30), 3000);
        assert!(estimate_kbps(1920, 1080, 60) > 8000);
        assert!(estimate_kbps(640, 360, 30) < 1500);
    }

    #[test]
    fn ducking_call_does_not_crash() {
        // 소리 장치가 없는 PC 에서는 false 가 돌아온다. 가상 함수 표의 자리가 틀리면 여기서 죽는다.
        println!("더킹 설정 호출 결과: {}", set_ducking_opt_out(false));
    }
}
