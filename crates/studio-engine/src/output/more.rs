//! OBS 의 "고급" 출력 방식에 있는 설정들: 인코더 고르기와 인코더마다 다른 설정, 출력 크기, 소리 인코더와
//! 트랙, 네트워크, 녹화 파일 이름과 형식, 사용자 지정 FFmpeg 출력, 영상 형식, 자동 구성 시험.
//!
//! 간단 설정([`EncodeSettings`])은 그대로 두고 그 위에 덮는다. 여기 값이 모두 기본값이면 예전과 똑같이 돈다.
//! 그래서 옛 설정 파일로 켠 사람의 송출이 달라지지 않는다.

use std::collections::HashMap;
use std::ffi::c_char;
use std::sync::Mutex;

use libobs_wrapper::data::audio::ObsAudioInfo;
use libobs_wrapper::data::video::{ObsSdrVideoInfo, ObsVideoInfo, ObsVideoInfoBuilder};
use libobs_wrapper::enums::{
    ObsColorspace, ObsGraphicsModule, ObsSamplesPerSecond, ObsScaleType, ObsSpeakerLayout, ObsVideoFormat,
    ObsVideoRange,
};
use serde_json::Value;

use super::*;
use crate::props::{self, Prop};
use crate::{Engine, VideoSpec};

extern "C" {
    /// `util/platform.h` 에 있다. 형식 지정자(`%CCYY` 등)를 지금 시각으로 바꾼 파일 이름을 돌려준다.
    /// 돌려받은 글자열은 `bfree` 로 푼다. 바인딩에 선언이 빠져 있어 여기 적는다.
    fn os_generate_formatted_filename(extension: *const c_char, space: bool, format: *const c_char) -> *mut c_char;
}

// ── 영상 형식 ─────────────────────────────────────────────────────────

/// 크기를 다시 맞출 때 쓰는 거르개.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScaleFilter {
    Bilinear,
    #[default]
    Bicubic,
    Lanczos,
    Area,
}

impl ScaleFilter {
    fn raw(self) -> obs::obs_scale_type {
        match self {
            Self::Bilinear => obs::obs_scale_type_OBS_SCALE_BILINEAR,
            Self::Bicubic => obs::obs_scale_type_OBS_SCALE_BICUBIC,
            Self::Lanczos => obs::obs_scale_type_OBS_SCALE_LANCZOS,
            Self::Area => obs::obs_scale_type_OBS_SCALE_AREA,
        }
    }

    fn wrapped(self) -> ObsScaleType {
        match self {
            Self::Bilinear => ObsScaleType::Bilinear,
            Self::Bicubic => ObsScaleType::Bicubic,
            Self::Lanczos => ObsScaleType::Lanczos,
            Self::Area => ObsScaleType::Area,
        }
    }
}

/// 캔버스 크기와 정수 fps([`VideoSpec`]) 말고 더 정할 수 있는 영상 값.
///
/// `VideoSpec` 에 칸을 더하지 않고 따로 둔다. 플러그인 쪽 코드가 `VideoSpec` 을 세 값으로 만들어 쓰기 때문이다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoMore {
    /// 출력(축소) 크기. 0 이면 캔버스와 같다.
    pub out_width: u32,
    pub out_height: u32,
    /// 캔버스를 출력 크기로 줄일 때 쓰는 거르개.
    pub filter: ScaleFilter,
    /// 분수 fps(예: 60000/1001). 0 이면 `VideoSpec` 의 정수 fps 를 쓴다.
    pub fps_num: u32,
    pub fps_den: u32,
    /// 색 형식: NV12, I420, I444, P010, I010, P216, P416, BGRA.
    pub format: String,
    /// 색 공간: sRGB, 709, 601, 2100PQ, 2100HLG.
    pub space: String,
    /// 색 범위: partial(제한), full(전체).
    pub range: String,
    /// SDR 흰색 수준과 HDR 최대 밝기(nit).
    pub sdr_white: u32,
    pub hdr_peak: u32,
}

impl Default for VideoMore {
    fn default() -> Self {
        Self {
            out_width: 0,
            out_height: 0,
            // 출력 크기가 캔버스와 같은 동안에는 쓰이지 않는다. 예전에 넘기던 값 그대로 둔다.
            filter: ScaleFilter::Lanczos,
            fps_num: 0,
            fps_den: 0,
            format: "NV12".into(),
            space: "709".into(),
            range: "partial".into(),
            sdr_white: 300,
            hdr_peak: 1000,
        }
    }
}

pub const VIDEO_FORMATS: [&str; 8] = ["NV12", "I420", "I444", "P010", "I010", "P216", "P416", "BGRA"];
pub const COLOR_SPACES: [&str; 5] = ["sRGB", "709", "601", "2100PQ", "2100HLG"];

impl VideoMore {
    /// 범위를 벗어난 값을 다듬는다.
    pub fn cleaned(mut self) -> Self {
        if self.out_width < 32 || self.out_height < 32 {
            self.out_width = 0;
            self.out_height = 0;
        } else {
            self.out_width = self.out_width.min(7680) & !1;
            self.out_height = self.out_height.min(4320) & !1;
        }
        if self.fps_num == 0 || self.fps_den == 0 || self.fps_num / self.fps_den > 240 {
            self.fps_num = 0;
            self.fps_den = 0;
        }
        if !VIDEO_FORMATS.contains(&self.format.as_str()) {
            self.format = "NV12".into();
        }
        if !COLOR_SPACES.contains(&self.space.as_str()) {
            self.space = "709".into();
        }
        if self.range != "full" {
            self.range = "partial".into();
        }
        // OBS 설정 화면이 받는 범위와 같다.
        self.sdr_white = self.sdr_white.clamp(80, 480);
        self.hdr_peak = self.hdr_peak.clamp(400, 10_000);
        self
    }

    /// 분수 fps 는 캔버스 설정의 정수 fps 와 맞을 때만 쓴다(59.94 와 60). 플러그인이 영상 설정을 바꿔
    /// 정수 값만 달라졌으면 그쪽을 따른다.
    fn fps(&self, video: VideoSpec) -> (u32, u32) {
        if self.fps_num > 0 && self.fps_den > 0 {
            let real = self.fps_num as f64 / self.fps_den as f64;
            if (real - video.fps as f64).abs() < 1.0 {
                return (self.fps_num, self.fps_den);
            }
        }
        (video.fps, 1)
    }

    fn out_size(&self, video: VideoSpec) -> (u32, u32) {
        if self.out_width >= 32 && self.out_height >= 32 {
            (self.out_width, self.out_height)
        } else {
            (video.width, video.height)
        }
    }

    fn format(&self) -> ObsVideoFormat {
        match self.format.as_str() {
            "I420" => ObsVideoFormat::I420,
            "I444" => ObsVideoFormat::I444,
            "P010" => ObsVideoFormat::P010,
            "I010" => ObsVideoFormat::I010,
            "P216" => ObsVideoFormat::P216,
            "P416" => ObsVideoFormat::P416,
            "BGRA" => ObsVideoFormat::BGRA,
            _ => ObsVideoFormat::NV12,
        }
    }

    fn space(&self) -> ObsColorspace {
        match self.space.as_str() {
            "sRGB" => ObsColorspace::CSRGB,
            "601" => ObsColorspace::CS601,
            "2100PQ" => ObsColorspace::CS2100PQ,
            "2100HLG" => ObsColorspace::CS2100HLG,
            _ => ObsColorspace::CS709,
        }
    }

    fn range(&self) -> ObsVideoRange {
        match self.range.as_str() {
            "full" => ObsVideoRange::Full,
            _ => ObsVideoRange::Partial,
        }
    }

    /// 밝기 수준만 다른지 볼 때 쓴다. 밝기 수준은 영상을 다시 세우지 않고 바꿀 수 있다.
    fn without_levels(&self) -> Self {
        Self {
            sdr_white: 0,
            hdr_peak: 0,
            ..self.clone()
        }
    }
}

/// 지금 먹어 있는 값. 엔진은 한 프로세스에 하나라서 여기 하나만 둔다.
static VIDEO_MORE: Mutex<Option<VideoMore>> = Mutex::new(None);

fn video_more() -> VideoMore {
    VIDEO_MORE.lock().ok().and_then(|guard| guard.clone()).unwrap_or_default()
}

fn store_video_more(more: VideoMore) {
    if let Ok(mut guard) = VIDEO_MORE.lock() {
        *guard = Some(more);
    }
}

/// 캔버스 크기를 바꿀 때([`Engine::set_video`]) 출력 크기와 fps, 색 형식을 지금 값으로 채운다.
pub(crate) fn shape(ovi: &mut obs::obs_video_info, video: VideoSpec) {
    let more = video_more();
    let (width, height) = more.out_size(video);
    let (num, den) = more.fps(video);
    ovi.output_width = width;
    ovi.output_height = height;
    ovi.fps_num = num;
    ovi.fps_den = den;
    ovi.output_format = more.format() as obs::video_format;
    ovi.colorspace = more.space() as obs::video_colorspace;
    ovi.range = more.range() as obs::video_range_type;
    ovi.scale_type = more.filter.raw();
}

/// 프로그램 폴더에 OpenGL 렌더러가 들어 있는지.
pub fn opengl_available() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("libobs-opengl.dll").exists()))
        .unwrap_or(false)
}

/// 켤 때만 정할 수 있는 값. 바꾸면 다음에 켤 때부터 먹는다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartOptions {
    pub video: VideoMore,
    /// 44100 또는 48000.
    pub sample_rate: u32,
    /// mono, stereo, 2.1, 4.0, 4.1, 5.1, 7.1.
    pub speakers: String,
    /// Direct3D 11 대신 OpenGL 로 그린다. 프로그램 폴더에 `libobs-opengl.dll` 이 있을 때만 된다.
    pub opengl: bool,
}

impl Default for StartOptions {
    fn default() -> Self {
        Self {
            video: VideoMore::default(),
            sample_rate: 48_000,
            speakers: "stereo".into(),
            opengl: false,
        }
    }
}

pub const SPEAKERS: [&str; 7] = ["mono", "stereo", "2.1", "4.0", "4.1", "5.1", "7.1"];

/// libobs 를 켤 때 넘길 영상·소리 설정.
pub(crate) fn startup(video: VideoSpec, options: &StartOptions) -> (ObsVideoInfo, ObsAudioInfo) {
    let more = options.video.clone().cleaned();
    let (out_width, out_height) = more.out_size(video);
    let (num, den) = more.fps(video);
    let mut builder = ObsVideoInfoBuilder::new()
        .base_width(video.width)
        .base_height(video.height)
        .output_width(out_width)
        .output_height(out_height)
        .fps_num(num)
        .fps_den(den)
        .output_format(more.format())
        .colorspace(more.space())
        .range(more.range())
        .scale_type(more.filter.wrapped())
        .set_sdr_info(ObsSdrVideoInfo {
            sdr_white_level: more.sdr_white as f32,
            hdr_nominal_peak_level: more.hdr_peak as f32,
        });
    if options.opengl && opengl_available() {
        builder = builder.graphics_module(ObsGraphicsModule::OpenGL);
    }
    store_video_more(more);
    // 방송 플랫폼과 영상 편집기가 기본으로 쓰는 48kHz 가 기본값이다(libobs-wrapper 의 기본은 44.1kHz).
    let rate = match options.sample_rate {
        44_100 => ObsSamplesPerSecond::F44100,
        _ => ObsSamplesPerSecond::F48000,
    };
    let speakers = match options.speakers.as_str() {
        "mono" => ObsSpeakerLayout::Mono,
        "2.1" => ObsSpeakerLayout::S2Point1,
        "4.0" => ObsSpeakerLayout::S4Point0,
        "4.1" => ObsSpeakerLayout::S4Point1,
        "5.1" => ObsSpeakerLayout::S5Point1,
        "7.1" => ObsSpeakerLayout::S7Point1,
        _ => ObsSpeakerLayout::Stereo,
    };
    (builder.build(), ObsAudioInfo::new(rate, speakers, 0, false))
}

// ── 인코더 ────────────────────────────────────────────────────────────

/// 고른 영상 인코더 하나와 그 설정.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EncoderPick {
    /// 인코더 id(`obs_x264`, `obs_nvenc_hevc_tex` …). 비어 있으면 간단 설정대로 알아서 고른다.
    pub id: String,
    /// 그 인코더의 설정. 비어 있으면 간단 설정의 값(비트레이트, 키프레임 간격 등)을 옮겨 쓴다.
    pub settings: Value,
    /// 출력 크기 다시 맞추기. 0 이면 간단 설정의 높이 값을 따른다.
    pub width: u32,
    pub height: u32,
    pub filter: ScaleFilter,
}

impl EncoderPick {
    /// 이 인코더에 따로 정해 둔 설정이 있으면 그것을 돌려준다.
    fn custom(&self, video_id: &str) -> Option<Data> {
        if self.id != video_id || !self.settings.as_object().is_some_and(|o| !o.is_empty()) {
            return None;
        }
        Data::from_value(&self.settings)
    }
}

/// 송출 네트워크 설정. 기본값은 예전에 고정해 쓰던 값이다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Network {
    /// 네트워크가 밀리면 프레임을 버리는 대신 비트레이트를 낮춘다(RTMP, 받아 주는 인코더만).
    pub dynamic_bitrate: bool,
    /// 내보낼 네트워크 장치의 주소. `default` 면 Windows 가 고른다.
    pub bind_ip: String,
    /// `IPv4+IPv6`, `IPv4`, `IPv6`.
    pub ip_family: String,
    pub reconnect: bool,
    pub retry_sec: u32,
    pub max_retries: u32,
    /// 송출 지연을 쓸 때, 다시 연결돼도 끊긴 자리부터 이어서 보낸다.
    pub delay_preserve: bool,
    /// 네트워크 최적화(새 소켓 루프)와 낮은 지연 모드. OBS 의 같은 이름 설정이다.
    pub new_socket_loop: bool,
    pub low_latency: bool,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            dynamic_bitrate: false,
            bind_ip: "default".into(),
            ip_family: "IPv4+IPv6".into(),
            reconnect: true,
            retry_sec: 2,
            max_retries: 10,
            delay_preserve: true,
            new_socket_loop: false,
            low_latency: false,
        }
    }
}

impl Network {
    pub fn cleaned(mut self) -> Self {
        if self.bind_ip.trim().is_empty() {
            self.bind_ip = "default".into();
        }
        if !["IPv4+IPv6", "IPv4", "IPv6"].contains(&self.ip_family.as_str()) {
            self.ip_family = "IPv4+IPv6".into();
        }
        self.retry_sec = self.retry_sec.clamp(1, 30);
        self.max_retries = self.max_retries.clamp(1, 10_000);
        self
    }
}

/// 녹화 파일을 나누는 방식.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitMode {
    /// 간단 설정대로: 나누는 시간(분)이 있으면 시간으로, 없으면 손으로만.
    #[default]
    Auto,
    Manual,
    Time,
    Size,
}

/// 녹화·다시보기 파일에 관한 설정.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordFile {
    /// 담는 형식([`containers`] 의 id). 비어 있으면 간단 설정의 형식을 쓴다(mp4 는 하이브리드 MP4).
    pub container: String,
    /// muxer 에 넘길 설정 줄(`키=값 키=값`).
    pub muxer: String,
    pub split: SplitMode,
    /// 크기로 나눌 때의 크기(MB).
    pub split_mb: u32,
    /// 파일을 나눌 때마다 시간을 0 부터 다시 센다.
    pub split_reset: bool,
    /// 파일 이름 형식(OBS 형식 지정자). 비어 있으면 예전 이름(날짜 시각.밀리초)을 쓴다.
    pub name_format: String,
    pub no_spaces: bool,
    pub overwrite: bool,
    /// 다시보기 파일 이름의 앞말과 뒷말.
    pub replay_prefix: String,
    pub replay_suffix: String,
    /// 다시보기 버퍼가 쓸 메모리 한도(MB).
    pub replay_mb: u32,
}

impl Default for RecordFile {
    fn default() -> Self {
        Self {
            container: String::new(),
            muxer: String::new(),
            split: SplitMode::Auto,
            split_mb: 2048,
            split_reset: false,
            name_format: String::new(),
            no_spaces: false,
            overwrite: false,
            replay_prefix: "Replay".into(),
            replay_suffix: String::new(),
            replay_mb: 256,
        }
    }
}

impl RecordFile {
    pub fn cleaned(mut self) -> Self {
        if !self.container.is_empty() && !CONTAINERS.iter().any(|c| c.0 == self.container) {
            self.container.clear();
        }
        self.split_mb = self.split_mb.clamp(20, 1_048_576);
        self.replay_mb = self.replay_mb.clamp(16, 8192);
        self.name_format = self.name_format.trim().to_string();
        self.replay_prefix = self.replay_prefix.trim().to_string();
        self.replay_suffix = self.replay_suffix.trim().to_string();
        self.muxer = self.muxer.trim().to_string();
        self
    }

    /// 다시보기 이름을 예전 그대로 지을지. 이름에 관한 값을 하나도 바꾸지 않았을 때다.
    fn legacy_replay_name(&self) -> bool {
        self.name_format.is_empty() && self.replay_prefix == "Replay" && self.replay_suffix.is_empty()
    }
}

/// OBS 가 기본으로 쓰는 파일 이름 형식.
pub const DEFAULT_NAME_FORMAT: &str = "%CCYY-%MM-%DD %hh-%mm-%ss";

/// 사용자 지정 FFmpeg 출력. 켜면 녹화 단추가 이 출력을 돌린다.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FfmpegOut {
    pub enabled: bool,
    /// 파일로 저장할지(녹화 폴더에 이름을 지어 넣는다), 주소로 보낼지.
    pub to_file: bool,
    pub url: String,
    /// 파일로 저장할 때의 확장자.
    pub extension: String,
    /// 컨테이너 형식 이름(FFmpeg 의 `-f`). 비어 있으면 주소나 확장자로 알아낸다.
    pub format: String,
    pub muxer: String,
    /// FFmpeg 인코더 이름(`libx264`, `h264_nvenc` …). 비어 있으면 형식의 기본 인코더.
    pub video_encoder: String,
    pub video_kbps: u32,
    /// 키프레임 간격(프레임 수).
    pub gop: u32,
    pub video_settings: String,
    /// 크기 다시 맞추기. 0 이면 하지 않는다.
    pub width: u32,
    pub height: u32,
    pub audio_encoder: String,
    pub audio_kbps: u32,
    pub audio_settings: String,
    /// 담을 소리 트랙(비트 0 = 트랙 1).
    pub tracks: u32,
}

impl Default for FfmpegOut {
    fn default() -> Self {
        // OBS 의 기본값과 같다.
        Self {
            enabled: false,
            to_file: true,
            url: String::new(),
            extension: "mp4".into(),
            format: String::new(),
            muxer: String::new(),
            video_encoder: String::new(),
            video_kbps: 2500,
            gop: 250,
            video_settings: String::new(),
            width: 0,
            height: 0,
            audio_encoder: String::new(),
            audio_kbps: 160,
            audio_settings: String::new(),
            tracks: 1,
        }
    }
}

impl FfmpegOut {
    pub fn cleaned(mut self) -> Self {
        self.url = self.url.trim().to_string();
        let ext: String = self.extension.trim().trim_start_matches('.').chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        self.extension = if ext.is_empty() { "mp4".into() } else { ext.to_ascii_lowercase() };
        self.video_kbps = self.video_kbps.clamp(100, 300_000);
        self.gop = self.gop.clamp(1, 10_000);
        self.audio_kbps = self.audio_kbps.clamp(32, 4096);
        if self.width < 32 || self.height < 32 {
            self.width = 0;
            self.height = 0;
        }
        self.tracks = match self.tracks & 0b11_1111 {
            0 => 1,
            mask => mask,
        };
        self
    }
}

/// 송출 대상마다 따로 있는 값. 암호는 기록에 남기지 않는다.
#[derive(Clone, Default)]
pub struct TargetMore {
    pub username: String,
    pub password: String,
    /// 트위치 대역폭 시험 모드. 서버는 받기만 하고 방송을 내보내지 않는다.
    pub bwtest: bool,
}

/// 출력을 만들 때 간단 설정 위에 덮는 값 전부. 송출·녹화를 시작하기 바로 전에 넣어 둔다.
#[derive(Clone, Default)]
pub struct OutputMore {
    /// 0 inherits the main mix, rate or scale. Track numbers are one-based.
    pub tiktok_track: u32,
    pub vertical_track: u32,
    pub tiktok_kbps: u32,
    pub tiktok_short_edge: u32,
    pub stream: EncoderPick,
    /// 세로 화면 송출용. id 가 비어 있으면 가로와 같은 인코더·설정을 쓴다.
    pub vertical: EncoderPick,
    pub record: EncoderPick,
    /// 소리 인코더 id. 비어 있으면 `ffmpeg_aac`.
    pub stream_audio: String,
    pub record_audio: String,
    /// 트랙 1~6 의 비트레이트(kbps)와 이름. 0 과 빈 글자는 기본값을 쓴다.
    pub track_kbps: Vec<u32>,
    pub track_names: Vec<String>,
    pub network: Network,
    /// 트위치 다시보기(VOD)에 넣을 소리 트랙(1~6). 0 이면 쓰지 않는다.
    pub vod_track: u32,
    pub file: RecordFile,
    pub ffmpeg: FfmpegOut,
    /// 송출 대상 id → 그 대상의 값.
    pub targets: HashMap<String, TargetMore>,
}

/// 인코더를 무엇에 쓰는지.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Stream,
    TikTok,
    Vertical,
    Record,
    Replay,
}

#[test]
fn output_routes_are_independent_and_never_upscale_tiktok() {
    let mut more = OutputMore {
        tiktok_track: 6, vertical_track: 3, tiktok_short_edge: 720,
        ..OutputMore::default()
    };
    let main = EncodeSettings::simple(6000, 160, false);
    assert_eq!(more.track_mask(Role::TikTok, 1).unwrap(), 32);
    assert_eq!(more.track_mask(Role::Vertical, 1).unwrap(), 4);
    assert_eq!(more.track_mask(Role::Record, 7).unwrap(), 7);
    assert_eq!(more.track_mask(Role::Stream, 1).unwrap(), 1);
    for (w, h, expected) in [(1920, 1080, (1280, 720)), (1080, 1920, (720, 1280))] {
        let (width, height, _) = more.scaled(Role::TikTok, &main, w, h).unwrap();
        assert_eq!((width, height), expected);
        assert!(more.scaled(Role::Stream, &main, w, h).is_none());
    }
    assert!(more.scaled(Role::TikTok, &main, 360, 640).is_none());
    more.tiktok_track = 7;
    assert!(more.track_mask(Role::TikTok, 1).is_err());
}

fn registered(id: &str) -> bool {
    enum_ids(obs::obs_enum_encoder_types).iter().any(|r| r == id)
}

fn encoder_codec(id: &str) -> String {
    unsafe { st(obs::obs_get_encoder_codec(cs(id).as_ptr())) }
}

/// 출력 종류가 받는 코덱. 모르면 빈 목록(가리지 않는다는 뜻으로 쓴다).
fn output_codecs(kind: &str, video: bool) -> Vec<String> {
    let kind = cs(kind);
    let list = unsafe {
        st(match video {
            true => obs::obs_get_output_supported_video_codecs(kind.as_ptr()),
            false => obs::obs_get_output_supported_audio_codecs(kind.as_ptr()),
        })
    };
    list.split(';').filter(|c| !c.is_empty()).map(str::to_string).collect()
}

/// 트위치로 보내는 주소인지. 대역폭 시험과 다시보기 트랙은 트위치만 받는다.
pub fn is_twitch(server: &str) -> bool {
    let lower = server.to_ascii_lowercase();
    lower.contains(".twitch.tv") || lower.contains(".live-video.net")
}

impl OutputMore {
    pub(super) fn track_mask(&self, role: Role, fallback: u32) -> anyhow::Result<u32> {
        let track = match role {
            Role::TikTok => self.tiktok_track,
            Role::Vertical => self.vertical_track,
            _ => 0,
        };
        match track {
            0 => Ok(fallback),
            1..=6 => Ok(1 << (track - 1)),
            _ => bail!("출력별 소리 트랙은 1~6 중에서 선택하세요."),
        }
    }

    fn pick(&self, role: Role) -> &EncoderPick {
        match role {
            Role::Stream | Role::TikTok => &self.stream,
            Role::Vertical if self.vertical.id.is_empty() => &self.stream,
            Role::Vertical => &self.vertical,
            Role::Record | Role::Replay => &self.record,
        }
    }

    /// 쓸 영상 인코더를 좋은 순서로. 고른 것이 있으면 그것 먼저, 안 되면 x264 로 이어 간다.
    pub(super) fn candidates(&self, role: Role, settings: &EncodeSettings) -> Vec<String> {
        let pick = self.pick(role);
        if pick.id.is_empty() {
            return pick_video_encoders(settings);
        }
        let mut out = Vec::new();
        // 다른 PC 에서 가져온 설정처럼 이 PC 에 없는 인코더를 골라 둔 경우에는 x264 만 남는다.
        if pick.id != X264 && registered(&pick.id) {
            out.push(pick.id.clone());
        }
        out.push(X264.to_string());
        out
    }

    /// 세로 화면 송출에 쓸 영상 인코더. 따로 골라 두었고, 가로가 고른 인코더로 도는 첫 시도일 때만 그것을 쓴다.
    /// 가로가 x264 로 물러난 다음 시도에서는 세로도 같이 물러난다.
    pub(super) fn vertical_id(&self, main_id: &str, settings: &EncodeSettings) -> String {
        let first = self.candidates(Role::Stream, settings).into_iter().next();
        if !self.vertical.id.is_empty() && registered(&self.vertical.id) && first.as_deref() == Some(main_id) {
            self.vertical.id.clone()
        } else {
            main_id.to_string()
        }
    }

    /// 영상 인코더 설정. 그 인코더에 따로 정해 둔 것이 있으면 그것을, 없으면 간단 설정을 옮겨 쓴다.
    pub(super) fn video_settings(&self, role: Role, video_id: &str, settings: &EncodeSettings, video_kbps: u32) -> Data {
        if role == Role::TikTok && self.tiktok_kbps != 0 {
            let kbps = self.tiktok_kbps.clamp(500, 51_000);
            let mut fixed = *settings;
            fixed.rate = RateControl::Cbr;
            fixed.keyint_sec = 2;
            let data = self.stream.custom(video_id)
                .unwrap_or_else(|| simple_video_settings(video_id, &fixed, kbps));
            data.set_str("rate_control", "CBR");
            data.set_int("bitrate", kbps as i64);
            data.set_int("keyint_sec", 2);
            return data;
        }
        match self.pick(role).custom(video_id) {
            Some(custom) => {
                // 세로 화면이 가로 인코더의 설정을 같이 쓸 때는 비트레이트만 세로용 값으로 바꾼다.
                if role == Role::Vertical && self.vertical.id.is_empty() {
                    custom.set_int("bitrate", video_kbps as i64);
                }
                custom
            }
            None => simple_video_settings(video_id, settings, video_kbps),
        }
    }

    /// 인코더가 내보낼 크기와 거르개. 바꾸지 않으면 `None`.
    pub(super) fn scaled(&self, role: Role, settings: &EncodeSettings, bw: u32, bh: u32) -> Option<(u32, u32, obs::obs_scale_type)> {
        let pick = self.pick(role);
        if role == Role::TikTok && self.tiktok_short_edge != 0 {
            // Keep the TikTok canvas orientation and aspect ratio. Never enlarge.
            let edge = self.tiktok_short_edge;
            let short = bw.min(bh);
            if edge >= short || edge < 144 { return None; }
            let scale = |v: u32| (v as u64 * edge as u64 / short as u64) as u32 / 2 * 2;
            return Some((scale(bw), scale(bh), pick.filter.raw()));
        }
        if pick.width >= 32 && pick.height >= 32 {
            // 가로용으로 적은 크기를 세로 화면에 쓸 때는 가로·세로를 바꿔 쓴다.
            let (w, h) = match (bw >= bh) == (pick.width >= pick.height) {
                true => (pick.width, pick.height),
                false => (pick.height, pick.width),
            };
            let (w, h) = (w / 2 * 2, h / 2 * 2);
            return ((w, h) != (bw, bh)).then_some((w, h, pick.filter.raw()));
        }
        // 출력 크기 줄이기: 화면 비율은 그대로 두고 높이에 맞춘다. 키우지는 않는다.
        if settings.height >= 144 && settings.height < bh && bh > 0 {
            let width = (bw as u64 * settings.height as u64 / bh as u64) as u32 / 2 * 2;
            let height = settings.height / 2 * 2;
            return Some((width.max(2), height.max(2), pick.filter.raw()));
        }
        None
    }

    /// 소리 인코더 id. 골라 둔 것이 이 PC 에 없으면 AAC 로 돌아간다.
    pub(super) fn audio_id(&self, role: Role) -> String {
        let id = match role {
            Role::Stream | Role::Vertical | Role::TikTok => &self.stream_audio,
            Role::Record | Role::Replay => &self.record_audio,
        };
        let is_audio = |id: &str| unsafe {
            obs::obs_get_encoder_type(cs(id).as_ptr()) == obs::obs_encoder_type_OBS_ENCODER_AUDIO
        };
        if !id.is_empty() && registered(id) && is_audio(id) {
            id.clone()
        } else {
            "ffmpeg_aac".into()
        }
    }

    /// 그 트랙(0 부터)의 비트레이트. 따로 정하지 않았으면 `fallback`.
    pub(super) fn audio_kbps(&self, track: usize, fallback: u32) -> u32 {
        match self.track_kbps.get(track) {
            Some(kbps) if *kbps > 0 => (*kbps).clamp(32, 1024),
            _ => fallback,
        }
    }

    /// 소리 인코더의 이름. MP4·MKV 는 이 이름을 소리 트랙 제목으로 적는다.
    pub(super) fn audio_name(&self, role: Role, track: usize, tag: &str) -> String {
        let named = self.track_names.get(track).map(|n| n.trim()).filter(|n| !n.is_empty());
        match (role, named) {
            (Role::Record | Role::Replay, Some(name)) => name.to_string(),
            _ => format!("{tag}-audio{}", track + 1),
        }
    }

    /// 고른 인코더의 코덱을 받지 않는 송출 대상이 있으면 까닭을 돌려준다.
    pub(super) fn check_stream(&self, targets: &[TargetSpec]) -> anyhow::Result<()> {
        for t in targets {
            let role = match t.layout {
                Layout::Main => Role::Stream,
                Layout::Vertical => Role::Vertical,
            };
            let Some(how) = Protocol::parse(&t.server) else { continue };
            let pick = self.pick(role);
            if !pick.id.is_empty() && pick.id != X264 && registered(&pick.id) {
                let codec = encoder_codec(&pick.id);
                let takes = output_codecs(how.output(), true);
                if !takes.is_empty() && !takes.contains(&codec) {
                    bail!(
                        "'{}' 은(는) {} 영상을 받지 않습니다({} 만 받습니다). 설정의 송출에서 영상 인코더를 바꾸거나 이 대상을 꺼 주세요.",
                        t.name,
                        codec.to_uppercase(),
                        takes.join(", ").to_uppercase()
                    );
                }
            }
            // WebRTC 대상은 따로 만든 Opus 인코더로 보내므로 보지 않는다.
            if how != Protocol::Whip {
                let codec = encoder_codec(&self.audio_id(role));
                let takes = output_codecs(how.output(), false);
                if !takes.is_empty() && !takes.contains(&codec) {
                    bail!(
                        "'{}' 은(는) {} 소리를 받지 않습니다({} 만 받습니다). 설정의 송출에서 소리 인코더를 바꿔 주세요.",
                        t.name,
                        codec.to_uppercase(),
                        takes.join(", ").to_uppercase()
                    );
                }
            }
        }
        Ok(())
    }

    /// 송출 서비스 설정. 사용자 이름·암호와 트위치 시험 모드를 여기서 넣는다.
    pub(super) fn service_settings(&self, t: &TargetSpec) -> Data {
        let extra = self.targets.get(&t.id);
        let settings = Data::new();
        settings.set_str("server", &t.server);
        match extra {
            // 트위치는 스트림 키 뒤에 이 말을 붙이면 받기만 하고 방송을 내보내지 않는다(OBS 와 같은 방법).
            Some(extra) if extra.bwtest && is_twitch(&t.server) && !t.key.is_empty() => {
                let joint = if t.key.contains('?') { '&' } else { '?' };
                settings.set_str("key", &format!("{}{joint}bandwidthtest=true", t.key));
            }
            _ => settings.set_str("key", &t.key),
        }
        if let Some(extra) = extra {
            settings.set_str("username", &extra.username);
            settings.set_str("password", &extra.password);
        }
        settings
    }

    /// 다시보기용으로 따로 보낼 소리 트랙(0 부터). 주 트랙과 같거나 꺼 두었으면 `None`.
    fn vod_track(&self, main: usize) -> Option<usize> {
        let track = (self.vod_track as usize).checked_sub(1)?;
        (track < obs::MAX_AUDIO_MIXES as usize && track != main).then_some(track)
    }

    /// 트위치 대상이 있고 다시보기 트랙을 켜 두었으면 그 트랙의 소리 인코더를 하나 더 만든다.
    pub(super) fn prepare_vod(
        &self,
        enc: Option<&mut Encoders>,
        tag: &str,
        layout: Layout,
        targets: &[TargetSpec],
        audio_kbps: u32,
    ) -> anyhow::Result<()> {
        let Some(enc) = enc else { return Ok(()) };
        let Some(track) = self.vod_track(enc.track) else { return Ok(()) };
        let rtmp = |t: &TargetSpec| matches!(Protocol::parse(&t.server), Some(Protocol::Rtmp | Protocol::Rtmps));
        if !targets.iter().any(|t| t.layout == layout && is_twitch(&t.server) && rtmp(t)) {
            return Ok(());
        }
        let role = match layout {
            Layout::Main => Role::Stream,
            Layout::Vertical => Role::Vertical,
        };
        let settings = Data::new();
        settings.set_int("bitrate", self.audio_kbps(track, audio_kbps) as i64);
        unsafe {
            let a = obs::obs_audio_encoder_create(
                cs(&self.audio_id(role)).as_ptr(),
                cs(&format!("{tag}-vod")).as_ptr(),
                settings.as_ptr(),
                track,
                ptr::null_mut(),
            );
            if a.is_null() {
                bail!("다시보기 트랙의 소리 인코더를 만들지 못했습니다.");
            }
            obs::obs_encoder_set_audio(a, obs::obs_get_audio());
            enc.vod = a;
        }
        Ok(())
    }

    /// 막 만든 송출 출력에 네트워크 설정과 다시 연결 설정, 다시보기 트랙을 먹인다.
    pub(super) fn attach(&self, out: &Out, enc: &Encoders, how: Protocol, t: &TargetSpec) {
        let net = &self.network;
        unsafe {
            if how.output() == "rtmp_output" {
                let settings = Data::new();
                settings.set_str("bind_ip", &net.bind_ip);
                settings.set_str("ip_family", &net.ip_family);
                settings.set_bool("new_socket_loop_enabled", net.new_socket_loop);
                settings.set_bool("low_latency_mode_enabled", net.low_latency);
                settings.set_bool("dyn_bitrate", net.dynamic_bitrate);
                obs::obs_output_update(out.output, settings.as_ptr());
                if !enc.vod.is_null() && is_twitch(&t.server) {
                    obs::obs_output_set_audio_encoder(out.output, enc.vod, 1);
                }
            }
            let retries = if net.reconnect { net.max_retries } else { 0 };
            obs::obs_output_set_reconnect_settings(out.output, retries as i32, net.retry_sec as i32);
        }
    }

    /// 송출 지연에 줄 깃발.
    pub(super) fn delay_flags(&self) -> u32 {
        match self.network.delay_preserve {
            true => obs::OBS_OUTPUT_DELAY_PRESERVE,
            false => 0,
        }
    }

    /// 녹화에 쓸 형식. 따로 고르지 않았으면 간단 설정의 형식이고, 그때 mp4 는 하이브리드 MP4 다.
    fn container(&self, format: &str) -> String {
        if !self.file.container.is_empty() {
            return self.file.container.clone();
        }
        match format {
            "mp4" => "hybrid_mp4".into(),
            other => other.to_string(),
        }
    }

    /// 고른 인코더의 코덱을 녹화 형식이 받지 않으면 까닭을 돌려준다.
    pub(super) fn check_record(&self, format: &str) -> anyhow::Result<()> {
        let container = self.container(format);
        let pick = &self.record;
        if !pick.id.is_empty() && pick.id != X264 && registered(&pick.id) {
            let codec = encoder_codec(&pick.id);
            if !container_takes(&container, &codec) {
                bail!("이 녹화 형식은 {} 영상을 담지 못합니다. 설정의 녹화에서 형식이나 영상 인코더를 바꿔 주세요.", codec.to_uppercase());
            }
        }
        let codec = encoder_codec(&self.audio_id(Role::Record));
        if !container_takes(&container, &codec) {
            bail!("이 녹화 형식은 {} 소리를 담지 못합니다. 설정의 녹화에서 형식이나 소리 인코더를 바꿔 주세요.", codec.to_uppercase());
        }
        Ok(())
    }

    /// 녹화 출력의 종류와 설정.
    pub(super) fn record_output(&self, path: &Path, format: &str, layout: Layout, options: RecordOptions) -> (&'static str, Data) {
        let file = &self.file;
        let container = self.container(format);
        let outputs = enum_ids(obs::obs_enum_output_types);
        let has = |id: &str| outputs.iter().any(|o| o == id);
        // 하이브리드 형식은 OBS 가 직접 쓰는 출력이 따로 있다. 없으면 FFmpeg muxer 로 보통 파일을 쓴다.
        let kind = match container.as_str() {
            "hybrid_mp4" if has("mp4_output") => "mp4_output",
            "hybrid_mov" if has("mov_output") => "mov_output",
            _ => "ffmpeg_muxer",
        };
        let settings = Data::new();
        settings.set_str("path", &path.to_string_lossy().replace('\\', "/"));
        let mut muxer = file.muxer.clone();
        if container.starts_with("fragmented") {
            // OBS 가 분할 MP4·MOV 에 넣는 값. 녹화가 중간에 끊겨도 그때까지는 재생된다.
            let frag = "movflags=frag_keyframe+empty_moov+delay_moov";
            muxer = if muxer.is_empty() { frag.into() } else { format!("{frag} {muxer}") };
        }
        if !muxer.is_empty() {
            settings.set_str("muxer_settings", &muxer);
        }
        // 첫 파일은 `path` 에, 나눈 뒤의 파일은 같은 폴더에 아래 형식의 이름으로 생긴다.
        // 시간이나 크기로 나누지 않아도 "지금 나눠라"는 받을 수 있게 켜 둔다(OBS 의 수동 나누기). 화면 단추와
        // 플러그인, 스크립트, 웹소켓 요청이 시킨다. 시키지 않으면 파일은 하나다.
        let dir = path.parent().and_then(Path::to_str).unwrap_or(".").replace('\\', "/");
        let tail = if layout == Layout::Vertical { " vertical" } else { "" };
        let name = if file.name_format.is_empty() { DEFAULT_NAME_FORMAT } else { &file.name_format };
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or(format);
        let (time_sec, size_mb) = match file.split {
            SplitMode::Auto => (options.split_minutes.min(600) as i64 * 60, 0),
            SplitMode::Manual => (0, 0),
            SplitMode::Time => (options.split_minutes.clamp(1, 600) as i64 * 60, 0),
            SplitMode::Size => (0, file.split_mb as i64),
        };
        settings.set_str("directory", &dir);
        settings.set_str("format", &format!("{name}{tail}"));
        settings.set_str("extension", extension);
        settings.set_bool("allow_spaces", !file.no_spaces);
        settings.set_bool("allow_overwrite", file.overwrite);
        settings.set_bool("split_file", true);
        settings.set_int("max_time_sec", time_sec);
        settings.set_int("max_size_mb", size_mb);
        if file.split_reset {
            settings.set_bool("reset_timestamps", true);
        }
        (kind, settings)
    }

    /// 다시보기 버퍼의 설정.
    pub(super) fn replay_settings(&self, dir: &Path, seconds: u32) -> anyhow::Result<Data> {
        let file = &self.file;
        let opts = Data::new();
        opts.set_str("directory", dir.to_str().ok_or_else(|| anyhow!("저장 경로를 확인하세요."))?);
        let format = if file.legacy_replay_name() {
            let session = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis();
            format!("Replay_%CCYY-%MM-%DD_%hh-%mm-%ss_{session}")
        } else {
            // OBS 와 같은 차례: 앞말, 파일 이름 형식, 뒷말.
            let body = if file.name_format.is_empty() { DEFAULT_NAME_FORMAT } else { &file.name_format };
            let mut name = String::new();
            if !file.replay_prefix.is_empty() {
                name.push_str(&file.replay_prefix);
                name.push(' ');
            }
            name.push_str(body);
            if !file.replay_suffix.is_empty() {
                name.push(' ');
                name.push_str(&file.replay_suffix);
            }
            clean_file_name(&name)
        };
        opts.set_str("format", &format);
        opts.set_str("extension", "mkv");
        opts.set_bool("allow_spaces", !file.no_spaces);
        opts.set_bool("allow_overwrite", file.overwrite);
        opts.set_int("max_time_sec", seconds.into());
        opts.set_int("max_size_mb", file.replay_mb as i64);
        Ok(opts)
    }
}

/// 파일 이름에 쓸 수 없는 글자를 밑줄로 바꾼다. 폴더를 나누는 `/` 는 둔다(OBS 와 같다).
pub fn clean_file_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' => '_',
            c if (c as u32) < 32 => '_',
            c => c,
        })
        .collect()
}

/// 파일 이름 형식을 지금 시각으로 풀어 `이름.확장자` 를 돌려준다.
pub fn file_name(format: &str, extension: &str, no_spaces: bool) -> String {
    let format = clean_file_name(if format.trim().is_empty() { DEFAULT_NAME_FORMAT } else { format.trim() });
    unsafe {
        let made = os_generate_formatted_filename(cs(extension).as_ptr(), !no_spaces, cs(&format).as_ptr());
        if made.is_null() {
            return format!("{format}.{extension}");
        }
        let name = st(made);
        obs::bfree(made as *mut c_void);
        name
    }
}

/// 이 PC 에 있는 인코더 하나.
#[derive(Serialize, Clone)]
pub struct EncoderInfo {
    pub id: String,
    pub name: String,
    /// h264, hevc, av1, aac, opus …
    pub codec: String,
    pub video: bool,
}

/// 이 PC 에서 쓸 수 있는 영상·소리 인코더 전부. OBS 가 숨기는 것(옛 것, 내부용)은 뺀다.
pub fn encoders() -> Vec<EncoderInfo> {
    let hidden = obs::OBS_ENCODER_CAP_DEPRECATED | obs::OBS_ENCODER_CAP_INTERNAL;
    enum_ids(obs::obs_enum_encoder_types)
        .into_iter()
        .filter_map(|id| unsafe {
            let c = cs(&id);
            if obs::obs_get_encoder_caps(c.as_ptr()) & hidden != 0 {
                return None;
            }
            let name = st(obs::obs_encoder_get_display_name(c.as_ptr()));
            Some(EncoderInfo {
                name: if name.is_empty() { id.clone() } else { name },
                codec: st(obs::obs_get_encoder_codec(c.as_ptr())),
                video: obs::obs_get_encoder_type(c.as_ptr()) == obs::obs_encoder_type_OBS_ENCODER_VIDEO,
                id,
            })
        })
        .collect()
}

/// 이 PC 에 있는 그래픽 카드 H.264 인코더의 id. 자동 고르기가 먼저 쓰는 것부터.
pub fn hardware_encoders() -> Vec<String> {
    HARDWARE.iter().filter(|id| registered(id)).map(|id| id.to_string()).collect()
}

/// 간단 설정의 인코더 이름(`x264`, `nvenc`, `amf`, `qsv`)이 가리키는 인코더 id. `auto` 는 빈 글자다.
pub fn choice_id(choice: EncoderChoice) -> &'static str {
    choice.id().unwrap_or("")
}

/// 인코더 설정 화면에 그릴 것: 설정 항목과, 사용자가 정한 값.
#[derive(Serialize)]
pub struct EncoderForm {
    pub id: String,
    pub name: String,
    pub props: Vec<Prop>,
    pub settings: Value,
}

/// 인코더의 설정 항목을 읽는다. `settings` 는 사용자가 정해 둔 값이고, 나머지는 인코더의 기본값으로 보인다.
pub fn encoder_form(id: &str, settings: &Value) -> anyhow::Result<EncoderForm> {
    let c = cs(id);
    if !registered(id) {
        bail!("이 PC 에 없는 인코더입니다: {id}");
    }
    unsafe {
        let data = Data::from_owned(obs::obs_encoder_defaults(c.as_ptr()))
            .ok_or_else(|| anyhow!("인코더의 기본 설정을 읽지 못했습니다: {id}"))?;
        if settings.as_object().is_some_and(|o| !o.is_empty()) {
            if let Some(user) = Data::from_value(settings) {
                obs::obs_data_apply(data.as_ptr(), user.as_ptr());
            }
        }
        let list = obs::obs_get_encoder_properties(c.as_ptr());
        let props = if list.is_null() {
            Vec::new()
        } else {
            let read = props::read(list, &data);
            obs::obs_properties_destroy(list);
            read
        };
        let name = st(obs::obs_encoder_get_display_name(c.as_ptr()));
        Ok(EncoderForm {
            id: id.to_string(),
            name,
            props,
            settings: serde_json::from_str(&data.json()).unwrap_or_else(|_| Value::Object(Default::default())),
        })
    }
}

/// 간단 설정의 값을 그 인코더의 설정으로 옮긴 것. 인코더 설정 화면을 처음 열 때의 값으로 쓴다.
pub fn encoder_seed(id: &str, settings: &EncodeSettings) -> Value {
    let data = simple_video_settings(id, settings, settings.video_kbps);
    serde_json::from_str(&data.json()).unwrap_or_else(|_| Value::Object(Default::default()))
}

/// 고를 수 있는 값 하나.
#[derive(Serialize, Clone)]
pub struct NetChoice {
    pub label: String,
    pub value: String,
}

/// RTMP 출력이 알려 주는 네트워크 장치 주소와 IP 계열 목록.
pub fn network_choices() -> (Vec<NetChoice>, Vec<NetChoice>) {
    let mut found = (Vec::new(), Vec::new());
    unsafe {
        let list = obs::obs_get_output_properties(c"rtmp_output".as_ptr());
        if !list.is_null() {
            let read = |name: &std::ffi::CStr| {
                let prop = obs::obs_properties_get(list, name.as_ptr());
                let mut out = Vec::new();
                if !prop.is_null() {
                    for idx in 0..obs::obs_property_list_item_count(prop) {
                        out.push(NetChoice {
                            label: st(obs::obs_property_list_item_name(prop, idx)),
                            value: st(obs::obs_property_list_item_string(prop, idx)),
                        });
                    }
                }
                out
            };
            found = (read(c"bind_ip"), read(c"ip_family"));
            obs::obs_properties_destroy(list);
        }
    }
    if found.0.is_empty() {
        found.0.push(NetChoice { label: "기본값".into(), value: "default".into() });
    }
    if found.1.is_empty() {
        for family in ["IPv4+IPv6", "IPv4", "IPv6"] {
            found.1.push(NetChoice { label: family.into(), value: family.into() });
        }
    }
    found
}

/// 그 주소로 보내는 출력이 받는 (영상 코덱, 소리 코덱). 빈 목록은 가리지 않는다는 뜻이다.
pub fn stream_codecs(server: &str) -> Option<(Vec<String>, Vec<String>)> {
    let how = Protocol::parse(server)?;
    let audio = match how {
        // WebRTC 는 늘 따로 만든 Opus 인코더로 보낸다.
        Protocol::Whip => Vec::new(),
        _ => output_codecs(how.output(), false),
    };
    Some((output_codecs(how.output(), true), audio))
}

/// 녹화 형식: (id, 보여 줄 이름, 확장자, 담을 수 있는 코덱). 코덱 목록이 비어 있으면 무엇이든 담는다.
/// 코덱 표는 OBS 의 것(`ffmpeg-utils`)과 같다.
const CONTAINERS: [(&str, &str, &str, &[&str]); 9] = [
    ("mkv", "Matroska 비디오 (.mkv)", "mkv", &[]),
    ("hybrid_mp4", "하이브리드 MP4 (.mp4)", "mp4", &MP4_CODECS),
    ("mp4", "MPEG-4 (.mp4)", "mp4", &MP4_CODECS),
    ("fragmented_mp4", "분할 MP4 (.mp4)", "mp4", &MP4_CODECS),
    ("mov", "QuickTime (.mov)", "mov", &MOV_CODECS),
    ("hybrid_mov", "하이브리드 MOV (.mov)", "mov", &MOV_CODECS),
    ("fragmented_mov", "분할 MOV (.mov)", "mov", &MOV_CODECS),
    ("flv", "Flash 비디오 (.flv)", "flv", &["h264", "aac"]),
    ("mpegts", "MPEG-TS (.ts)", "ts", &["h264", "hevc", "aac", "opus"]),
];
const MP4_CODECS: [&str; 10] =
    ["h264", "hevc", "av1", "aac", "opus", "alac", "flac", "pcm_s16le", "pcm_s24le", "pcm_f32le"];
const MOV_CODECS: [&str; 8] = ["h264", "hevc", "prores", "aac", "alac", "pcm_s16le", "pcm_s24le", "pcm_f32le"];

#[derive(Serialize, Clone)]
pub struct ContainerInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub ext: &'static str,
    /// 담을 수 있는 코덱. 비어 있으면 무엇이든 담는다.
    pub codecs: Vec<&'static str>,
}

/// 이 PC 에서 고를 수 있는 녹화 형식. 하이브리드 형식은 그 출력이 있을 때만 넣는다.
pub fn containers() -> Vec<ContainerInfo> {
    let outputs = enum_ids(obs::obs_enum_output_types);
    let has = |id: &str| outputs.iter().any(|o| o == id);
    CONTAINERS
        .iter()
        .filter(|c| match c.0 {
            "hybrid_mp4" => has("mp4_output"),
            "hybrid_mov" => has("mov_output"),
            _ => true,
        })
        .map(|c| ContainerInfo { id: c.0, name: c.1, ext: c.2, codecs: c.3.to_vec() })
        .collect()
}

/// 녹화 형식의 파일 확장자. 모르는 형식이면 그 이름을 그대로 쓴다.
pub fn container_ext(container: &str) -> &str {
    CONTAINERS.iter().find(|c| c.0 == container).map_or(container, |c| c.2)
}

fn container_takes(container: &str, codec: &str) -> bool {
    match CONTAINERS.iter().find(|c| c.0 == container) {
        Some(c) => c.3.is_empty() || c.3.contains(&codec),
        None => true,
    }
}

// ── 녹화 ──────────────────────────────────────────────────────────────

/// 녹화 단추 옆 단추들이 쓸 상태.
#[derive(Serialize, Clone, Default)]
pub struct RecordState {
    pub recording: bool,
    pub paused: bool,
    pub can_pause: bool,
    pub can_split: bool,
    /// 챕터 표시는 하이브리드 MP4·MOV 로 녹화할 때만 넣을 수 있다.
    pub can_chapter: bool,
}

impl Outputs {
    pub(crate) fn record_state(&self) -> RecordState {
        let Some(first) = self.recording.first() else {
            return RecordState::default();
        };
        let kind = unsafe { st(obs::obs_output_get_id(first.out.output)) };
        RecordState {
            recording: true,
            paused: self.recording_paused(),
            can_pause: unsafe { obs::obs_output_can_pause(first.out.output) },
            can_split: matches!(kind.as_str(), "ffmpeg_muxer" | "mp4_output" | "mov_output"),
            can_chapter: matches!(kind.as_str(), "mp4_output" | "mov_output"),
        }
    }

    /// 사용자 지정 FFmpeg 출력으로 녹화한다. 인코더는 FFmpeg 가 직접 돌리므로 OBS 인코더를 만들지 않는다.
    /// `path` 는 파일로 저장할 때의 경로다. 주소로 보낼 때는 설정의 주소를 쓴다.
    pub(super) fn start_ffmpeg(&mut self, path: &Path, layout: Layout, video: *mut obs::video_t) -> anyhow::Result<()> {
        let f = self.more.ffmpeg.clone();
        if !f.to_file && !self.recording.is_empty() {
            bail!("주소로 보내는 FFmpeg 출력은 한 방향만 녹화할 수 있습니다.");
        }
        let (target, shown) = if f.to_file {
            (path.to_string_lossy().replace('\\', "/"), path.to_path_buf())
        } else {
            if f.url.is_empty() {
                bail!("FFmpeg 출력의 주소가 비어 있습니다. 설정의 녹화에서 넣어 주세요.");
            }
            (f.url.clone(), PathBuf::from(&f.url))
        };
        let settings = Data::new();
        settings.set_str("url", &target);
        settings.set_str("format_name", &f.format);
        settings.set_str("format_mime_type", "");
        settings.set_str("muxer_settings", &f.muxer);
        settings.set_int("gop_size", f.gop as i64);
        settings.set_int("video_bitrate", f.video_kbps as i64);
        settings.set_str("video_encoder", &f.video_encoder);
        settings.set_int("video_encoder_id", 0);
        settings.set_str("video_settings", &f.video_settings);
        settings.set_int("audio_bitrate", f.audio_kbps as i64);
        settings.set_str("audio_encoder", &f.audio_encoder);
        settings.set_int("audio_encoder_id", 0);
        settings.set_str("audio_settings", &f.audio_settings);
        let names = crate::raw::DataArray::new();
        for track in 0..obs::MAX_AUDIO_MIXES as usize {
            let item = Data::new();
            item.set_str("name", self.more.track_names.get(track).map_or("", |n| n.trim()));
            names.push(&item);
        }
        settings.set_array("audio_names", &names);
        if f.width >= 32 && f.height >= 32 {
            settings.set_int("scale_width", f.width as i64);
            settings.set_int("scale_height", f.height as i64);
        }
        let seq = self.next_seq();
        let out = Out::create("ffmpeg_output", &format!("record{seq}"), &settings, None, ptr::null_mut())
            .map_err(|_| anyhow!("FFmpeg 출력을 만들지 못했습니다. 프로그램 폴더의 obs-ffmpeg 플러그인을 확인해 주세요."))?;
        unsafe {
            obs::obs_output_set_mixers(out.output, (f.tracks & 0b11_1111) as usize);
            obs::obs_output_set_media(out.output, video, obs::obs_get_audio());
        }
        // 주소로 보낼 때는 받는 쪽에 붙는 시간이 든다.
        let wait = if f.to_file { Duration::from_secs(8) } else { START_TIMEOUT };
        wait_started(&out, wait).map_err(|e| anyhow!("FFmpeg 출력을 시작하지 못했습니다. 형식과 인코더 이름을 확인해 주세요. {e}"))?;
        self.recording.push(Recording {
            started_at: Instant::now(),
            layout,
            out,
            _enc: None,
            path: shown,
        });
        Ok(())
    }
}

/// 녹화 경로가 파일이 아니라 주소인지(사용자 지정 FFmpeg 출력).
pub(super) fn is_address(path: &Path) -> bool {
    path.to_string_lossy().contains("://")
}

// ── 엔진에 붙이는 것 ──────────────────────────────────────────────────

impl Engine {
    /// 고급 출력 설정을 넣어 둔다. 다음에 시작하는 송출·녹화·다시보기부터 먹는다.
    pub fn set_output_more(&mut self, more: OutputMore) {
        self.outputs.more = more;
    }

    /// 캔버스 크기·fps 와 그 밖의 영상 값을 함께 바꾼다. 달라진 것이 없으면 아무것도 하지 않는다.
    pub fn set_video_full(&mut self, video: VideoSpec, more: &VideoMore) -> anyhow::Result<()> {
        let more = more.clone().cleaned();
        let old = video_more();
        if old.without_levels() == more.without_levels() {
            self.set_video(video)?;
        } else {
            if self.outputs.any_active() {
                bail!("송출·녹화·다시보기·가상 카메라를 모두 중지한 뒤 영상 설정을 바꿀 수 있습니다.");
            }
            store_video_more(more.clone());
            // `set_video` 는 캔버스 값이 같으면 건너뛴다. 캔버스 밖의 값만 바뀌었을 때도 영상을 다시 세우게
            // 지금 값을 잠깐 비워 둔다.
            let keep = self.video;
            self.video = VideoSpec { width: 0, height: 0, fps: 0 };
            if let Err(e) = self.set_video(video) {
                self.video = keep;
                store_video_more(old);
                return Err(e);
            }
        }
        store_video_more(more.clone());
        unsafe { obs::obs_set_video_levels(more.sdr_white as f32, more.hdr_peak as f32) };
        Ok(())
    }

    pub fn record_state(&self) -> RecordState {
        self.outputs.record_state()
    }

    /// x264 로 잠깐 인코딩해 본다(자동 구성의 부하 시험). 몇 초 뒤 [`Probe::finish`] 로 결과를 받는다.
    /// `width`·`height` 가 화면과 다르면 그 크기로 줄여서, `divisor` 가 2 면 fps 를 반으로 줄여서 돌린다.
    pub fn probe_x264(&mut self, width: u32, height: u32, divisor: u32, kbps: u32) -> anyhow::Result<Probe> {
        if self.outputs.any_active() {
            bail!("송출·녹화·다시보기·가상 카메라를 모두 중지한 뒤 시험할 수 있습니다.");
        }
        let seq = self.outputs.next_seq();
        let name = format!("probe{seq}");
        let settings = EncodeSettings::simple(kbps, 160, false);
        let video = unsafe { obs::obs_get_video() };
        let enc = Encoders::create(&name, X264, &settings, kbps, video, false, Role::Stream, &OutputMore::default())?;
        unsafe {
            let (bw, bh) = (obs::video_output_get_width(video), obs::video_output_get_height(video));
            if width >= 32 && height >= 32 && (width, height) != (bw, bh) {
                obs::obs_encoder_set_scaled_size(enc.video, width / 2 * 2, height / 2 * 2);
            }
            if divisor > 1 {
                obs::obs_encoder_set_frame_rate_divisor(enc.video, divisor);
            }
        }
        let out = Out::create("null_output", &name, &Data::new(), Some(&enc), ptr::null_mut())
            .map_err(|_| anyhow!("시험용 출력을 만들지 못했습니다."))?;
        let base = unsafe { (obs::video_output_get_skipped_frames(video), obs::video_output_get_total_frames(video)) };
        wait_started(&out, STOP_GRACE)?;
        Ok(Probe { out, _enc: enc, started: Instant::now(), base })
    }

    /// 그 서버로 잠깐 보내 올릴 수 있는 속도를 잰다(자동 구성의 대역폭 시험). RTMP 만 된다.
    /// x264 를 고정 비트레이트로 돌려, 화면이 단순해도 `kbps` 만큼은 늘 보내게 한다.
    pub fn probe_bandwidth(&mut self, target: &TargetSpec, extra: TargetMore, kbps: u32) -> anyhow::Result<Probe> {
        if self.outputs.any_active() {
            bail!("송출·녹화·다시보기·가상 카메라를 모두 중지한 뒤 시험할 수 있습니다.");
        }
        if target.fixed { bail!("고정 화면 대상은 대역폭 시험에 사용할 수 없습니다."); }
        if !matches!(Protocol::parse(&target.server), Some(Protocol::Rtmp | Protocol::Rtmps)) {
            bail!("대역폭 시험은 RTMP 대상으로만 할 수 있습니다.");
        }
        let seq = self.outputs.next_seq();
        let name = format!("probe{seq}");
        let settings = EncodeSettings::simple(kbps, 160, false);
        let video = unsafe { obs::obs_get_video() };
        let more = OutputMore { targets: HashMap::from([(target.id.clone(), extra)]), ..OutputMore::default() };
        let enc = Encoders::create(&name, X264, &settings, kbps, video, false, Role::Stream, &more)?;
        unsafe {
            // 재려는 것은 네트워크다. 인코더가 밀려서 덜 보내는 일이 없게 화면을 720p 로 줄여 보낸다.
            let (bw, bh) = (obs::video_output_get_width(video), obs::video_output_get_height(video));
            if bh > 720 {
                let width = (bw as u64 * 720 / bh as u64) as u32 / 2 * 2;
                obs::obs_encoder_set_scaled_size(enc.video, width.max(2), 720);
            }
        }
        let service = unsafe {
            obs::obs_service_create(
                crate::service::ID.as_ptr(),
                cs(&format!("{name}-service")).as_ptr(),
                more.service_settings(target).as_ptr(),
                ptr::null_mut(),
            )
        };
        if service.is_null() {
            bail!("송출 서비스를 만들지 못했습니다.");
        }
        let out = Out::create("rtmp_output", &name, &Data::new(), Some(&enc), service)?;
        // 시험은 한 번만 붙어 본다. 다시 연결하며 오래 끌지 않는다.
        unsafe { obs::obs_output_set_reconnect_settings(out.output, 0, 0) };
        wait_started(&out, START_TIMEOUT)?;
        Ok(Probe { out, _enc: enc, started: Instant::now(), base: (0, 0) })
    }
}

/// 돌고 있는 시험 출력. 엔진 잠금을 쥐지 않고 기다릴 수 있게 따로 들고 있는다.
pub struct Probe {
    // 출력을 인코더보다 먼저 내려놓도록 이 순서로 둔다.
    out: Out,
    _enc: Encoders,
    started: Instant,
    /// 시작할 때의 (건너뛴 프레임, 전체 프레임).
    base: (u32, u32),
}

// SAFETY: libobs 출력과 인코더는 여러 스레드에서 다뤄도 되게 만들어져 있고, 시험은 한 스레드가 들고 있다가 끝낸다.
unsafe impl Send for Probe {}

#[derive(Serialize, Clone, Default)]
pub struct ProbeResult {
    pub seconds: f64,
    /// 영상 스레드가 넘긴 프레임과, 인코더가 밀려 건너뛴 프레임.
    pub frames: u32,
    pub skipped: u32,
    /// 보낸 속도(kbps)와 네트워크가 느려 버린 프레임. 대역폭 시험에서만 뜻이 있다.
    pub kbps: u32,
    pub dropped: i32,
    /// 중간에 멈췄다면 그 까닭.
    pub error: Option<String>,
}

impl Probe {
    /// 시험을 멈추고 그동안의 수치를 돌려준다.
    pub fn finish(self) -> ProbeResult {
        let seconds = self.started.elapsed().as_secs_f64();
        let (frames, skipped, bytes, dropped) = unsafe {
            let video = obs::obs_get_video();
            (
                obs::video_output_get_total_frames(video).saturating_sub(self.base.1),
                obs::video_output_get_skipped_frames(video).saturating_sub(self.base.0),
                obs::obs_output_get_total_bytes(self.out.output),
                obs::obs_output_get_frames_dropped(self.out.output),
            )
        };
        let error = self.out.stopped_code().map(|code| stop_reason(code).to_string());
        self.out.stop(STOP_GRACE);
        ProbeResult {
            seconds,
            frames,
            skipped,
            kbps: if seconds > 0.0 { (bytes as f64 * 8.0 / 1000.0 / seconds).round() as u32 } else { 0 },
            dropped,
            error,
        }
    }
}
