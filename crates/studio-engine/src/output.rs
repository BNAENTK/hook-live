//! 송출과 녹화.
//!
//! 송출 대상이 여러 곳이어도 영상 인코더는 화면(가로·세로)마다 하나만 돌린다.
//! 같은 화면을 여러 번 압축하지 않으려는 것이다.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::raw::{cs, enum_ids, obs, st, Data};
use crate::service::{Protocol, ADDRESS_HELP};
use crate::Layout;

pub mod more;

use more::{OutputMore, Role};

/// 출력이 실제로 시작됐다고 알려 올 때까지 기다리는 한도.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// 멈춰 달라고 한 뒤 깔끔하게 끝나기를 기다리는 한도. 넘으면 강제로 멈춘다.
pub const STOP_GRACE: Duration = Duration::from_secs(5);
pub const EXIT_GRACE: Duration = Duration::from_secs(2);

const X264: &str = "obs_x264";
/// 그래픽 카드 인코더. 앞에 있는 것부터 쓴다.
const HARDWARE: [&str; 3] = ["obs_nvenc_h264_tex", "h264_texture_amf", "obs_qsv11_v2"];

/// libobs 가 출력에 보내는 신호를 받아 적는 곳. 콜백은 다른 스레드에서 온다.
struct Watch {
    saved: AtomicBool,
    started: AtomicBool,
    stopped: AtomicBool,
    code: AtomicI64,
}

unsafe extern "C" fn on_saved(data: *mut c_void, _cd: *mut obs::calldata_t) {
    (*(data as *const Watch)).saved.store(true, Ordering::Release);
}

unsafe extern "C" fn on_start(data: *mut c_void, _cd: *mut obs::calldata_t) {
    (*(data as *const Watch)).started.store(true, Ordering::SeqCst);
}

unsafe extern "C" fn on_stop(data: *mut c_void, cd: *mut obs::calldata_t) {
    let watch = &*(data as *const Watch);
    let mut code: i64 = 0;
    obs::calldata_get_data(
        cd,
        c"code".as_ptr(),
        &mut code as *mut i64 as *mut c_void,
        std::mem::size_of::<i64>(),
    );
    watch.code.store(code, Ordering::SeqCst);
    watch.stopped.store(true, Ordering::SeqCst);
}

/// 영상 인코더 고르기. `Auto` 는 그래픽 카드 인코더가 있으면 그것을, 없으면 x264 를 쓴다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncoderChoice {
    #[default]
    Auto,
    X264,
    Nvenc,
    Amf,
    Qsv,
}

impl EncoderChoice {
    fn id(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::X264 => Some(X264),
            Self::Nvenc => Some(HARDWARE[0]),
            Self::Amf => Some(HARDWARE[1]),
            Self::Qsv => Some(HARDWARE[2]),
        }
    }
}

/// 비트레이트를 정하는 방식: 고정(CBR), 가변(VBR), 품질 고정(CQP).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RateControl {
    #[default]
    Cbr,
    Vbr,
    Cqp,
}

/// 인코딩 속도와 화질 사이의 선택.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Fast,
    #[default]
    Balanced,
    Quality,
}

/// 이 PC 에서 고를 수 있는 영상 인코더: (설정에 적는 이름, 보여 줄 이름).
pub fn encoder_choices() -> Vec<(&'static str, &'static str)> {
    let registered = enum_ids(obs::obs_enum_encoder_types);
    let has = |id: &str| registered.iter().any(|r| r == id);
    let mut out = vec![("auto", "자동 (그래픽 카드 우선)"), ("x264", "x264 (CPU)")];
    if has(HARDWARE[0]) {
        out.push(("nvenc", "NVIDIA NVENC"));
    }
    if has(HARDWARE[1]) {
        out.push(("amf", "AMD AMF"));
    }
    if has(HARDWARE[2]) {
        out.push(("qsv", "Intel Quick Sync"));
    }
    out
}

/// 영상 인코더 하나와 소리 인코더(트랙마다 하나).
struct Encoders {
    video: *mut obs::obs_encoder_t,
    audio: Vec<*mut obs::obs_encoder_t>,
    video_id: String,
    /// WebRTC(WHIP) 대상에만 쓰는 Opus 소리 인코더. 없으면 null.
    opus: *mut obs::obs_encoder_t,
    /// 가장 앞 소리 트랙의 번호.
    track: usize,
    /// 트위치 다시보기(VOD)에만 넣는 소리 트랙의 인코더. 없으면 null.
    vod: *mut obs::obs_encoder_t,
}

/// 간단 설정(비트레이트, 방식, 키프레임 간격, 속도)을 그 인코더가 알아듣는 설정으로 옮긴다.
fn simple_video_settings(video_id: &str, settings: &EncodeSettings, video_kbps: u32) -> Data {
        let vs = Data::new();
        let cqp = settings.cqp.clamp(1, 51) as i64;
        vs.set_int("bitrate", video_kbps as i64);
        match (settings.rate, video_id == X264) {
            (RateControl::Cbr, _) => vs.set_str("rate_control", "CBR"),
            (RateControl::Vbr, _) => {
                vs.set_str("rate_control", "VBR");
                let peak = if settings.max_kbps == 0 {
                    u64::from(video_kbps) * 3 / 2
                } else {
                    u64::from(settings.max_kbps.max(video_kbps))
                };
                // OBS 32.1 x264 and AMF don't read the NVENC/QSV max_bitrate key.
                // Leave their original buffer defaults intact on existing profiles.
                match video_id {
                    X264 if settings.max_kbps != 0 =>
                        vs.set_str("x264opts", &format!("vbv-maxrate={peak} vbv-bufsize={peak}")),
                    "h264_texture_amf" if settings.max_kbps != 0 => {
                        let bits = peak * 1000;
                        vs.set_str("ffmpeg_opts", &format!("PeakBitrate={bits} VBVBufferSize={bits}"));
                    }
                    _ => vs.set_int("max_bitrate", peak as i64),
                }
            }
            // x264 는 같은 뜻의 방식을 CRF 라고 부른다.
            (RateControl::Cqp, true) => {
                vs.set_str("rate_control", "CRF");
                vs.set_int("crf", cqp);
            }
            (RateControl::Cqp, false) => {
                vs.set_str("rate_control", "CQP");
                for key in ["cqp", "qpi", "qpp", "qpb"] {
                    vs.set_int(key, cqp);
                }
            }
        }
        vs.set_int("keyint_sec", settings.keyint_sec.clamp(1, 10) as i64);
        let (key, value) = match (video_id, settings.speed) {
            (X264, Speed::Fast) => ("preset", "superfast"),
            (X264, Speed::Balanced) => ("preset", "veryfast"),
            (X264, Speed::Quality) => ("preset", "medium"),
            ("h264_texture_amf", Speed::Fast) => ("preset", "speed"),
            ("h264_texture_amf", Speed::Balanced) => ("preset", "balanced"),
            ("h264_texture_amf", Speed::Quality) => ("preset", "quality"),
            ("obs_qsv11_v2", Speed::Fast) => ("target_usage", "TU7"),
            ("obs_qsv11_v2", Speed::Balanced) => ("target_usage", "TU4"),
            ("obs_qsv11_v2", Speed::Quality) => ("target_usage", "TU1"),
            (_, Speed::Fast) => ("preset2", "p3"),
            (_, Speed::Balanced) => ("preset2", "p5"),
            (_, Speed::Quality) => ("preset2", "p6"),
        };
        vs.set_str(key, value);
        vs
}

impl Encoders {
    /// `video` 는 이 인코더가 압축할 화면(주 화면 또는 세로 캔버스).
    /// `multi` 면 켜 둔 소리 트랙마다 인코더를 만들고, 아니면 가장 앞 트랙 하나만 쓴다.
    /// `role` 과 `more` 로 고급 설정(고른 인코더의 설정, 소리 인코더, 출력 크기)을 얹는다.
    #[allow(clippy::too_many_arguments)]
    fn create(
        tag: &str,
        video_id: &str,
        settings: &EncodeSettings,
        video_kbps: u32,
        video: *mut obs::video_t,
        multi: bool,
        role: Role,
        more: &OutputMore,
    ) -> anyhow::Result<Self> {
        let vs = more.video_settings(role, video_id, settings, video_kbps);

        let mask = more.track_mask(role, settings.tracks)? & 0b11_1111;
        let mut tracks: Vec<usize> = (0..obs::MAX_AUDIO_MIXES as usize)
            .filter(|bit| mask & (1 << bit) != 0)
            .collect();
        if tracks.is_empty() {
            tracks.push(0);
        }
        if !multi {
            tracks.truncate(1);
        }
        let audio_id = more.audio_id(role);
        unsafe {
            let v = obs::obs_video_encoder_create(
                cs(video_id).as_ptr(),
                cs(&format!("{tag}-video")).as_ptr(),
                vs.as_ptr(),
                ptr::null_mut(),
            );
            if v.is_null() {
                bail!("영상 인코더({video_id})를 만들지 못했습니다.");
            }
            // 여기서부터는 `made` 를 내려놓으면 인코더가 함께 풀린다.
            let mut made = Self {
                video: v,
                audio: Vec::new(),
                video_id: video_id.to_string(),
                opus: ptr::null_mut(),
                track: tracks[0],
                vod: ptr::null_mut(),
            };
            for track in tracks {
                let as_ = Data::new();
                as_.set_int("bitrate", more.audio_kbps(track, settings.audio_kbps) as i64);
                let a = obs::obs_audio_encoder_create(
                    cs(&audio_id).as_ptr(),
                    cs(&more.audio_name(role, track, tag)).as_ptr(),
                    as_.as_ptr(),
                    track,
                    ptr::null_mut(),
                );
                if a.is_null() {
                    bail!("소리 인코더({audio_id})를 만들지 못했습니다.");
                }
                obs::obs_encoder_set_audio(a, obs::obs_get_audio());
                made.audio.push(a);
            }
            obs::obs_encoder_set_video(v, video);
            let (bw, bh) = (obs::video_output_get_width(video), obs::video_output_get_height(video));
            if let Some((width, height, filter)) = more.scaled(role, settings, bw, bh) {
                obs::obs_encoder_set_scaled_size(v, width, height);
                obs::obs_encoder_set_gpu_scale_type(v, filter);
            }
            Ok(made)
        }
    }

    /// WebRTC(WHIP)로도 보낼 수 있게 맞춘다. OBS 가 하는 것과 같다: B 프레임을 끄고(WebRTC 는 순서가
    /// 바뀐 프레임을 받지 않는다), AAC 대신 쓸 Opus 소리 인코더를 하나 더 만든다. 인코더가 돌기 전에 부른다.
    fn for_webrtc(&mut self, tag: &str, audio_kbps: u32) -> anyhow::Result<()> {
        if !self.opus.is_null() {
            return Ok(());
        }
        let vs = Data::new();
        // 인코더마다 이름이 다르다: NVENC·AMF 는 bf, Quick Sync 는 bframes, x264 는 따로 적는 줄.
        vs.set_int("bf", 0);
        vs.set_int("bframes", 0);
        if self.video_id == X264 {
            vs.set_str("x264opts", "bframes=0");
        }
        let as_ = Data::new();
        as_.set_int("bitrate", audio_kbps as i64);
        unsafe {
            obs::obs_encoder_update(self.video, vs.as_ptr());
            let a = obs::obs_audio_encoder_create(
                c"ffmpeg_opus".as_ptr(),
                cs(&format!("{tag}-opus")).as_ptr(),
                as_.as_ptr(),
                self.track,
                ptr::null_mut(),
            );
            if a.is_null() {
                bail!("Opus 소리 인코더를 만들지 못했습니다.");
            }
            obs::obs_encoder_set_audio(a, obs::obs_get_audio());
            self.opus = a;
        }
        Ok(())
    }
}

impl Drop for Encoders {
    fn drop(&mut self) {
        unsafe {
            obs::obs_encoder_release(self.video);
            for a in &self.audio {
                obs::obs_encoder_release(*a);
            }
            if !self.opus.is_null() {
                obs::obs_encoder_release(self.opus);
            }
            if !self.vod.is_null() {
                obs::obs_encoder_release(self.vod);
            }
        }
    }
}

/// 출력 하나와 거기 딸린 서비스(송출일 때).
struct Out {
    output: *mut obs::obs_output_t,
    service: *mut obs::obs_service_t,
    watch: Arc<Watch>,
    replay: bool,
}

impl Out {
    fn create(
        kind: &str,
        name: &str,
        settings: &Data,
        enc: Option<&Encoders>,
        service: *mut obs::obs_service_t,
    ) -> anyhow::Result<Self> {
        unsafe {
            let output = obs::obs_output_create(
                cs(kind).as_ptr(),
                cs(name).as_ptr(),
                settings.as_ptr(),
                ptr::null_mut(),
            );
            if output.is_null() {
                if !service.is_null() {
                    obs::obs_service_release(service);
                }
                bail!("출력({kind})을 만들지 못했습니다.");
            }
            if let Some(enc) = enc {
                obs::obs_output_set_video_encoder(output, enc.video);
                for (idx, a) in enc.audio.iter().enumerate() {
                    obs::obs_output_set_audio_encoder(output, *a, idx);
                }
            } else {
                // 가상 카메라는 인코딩하지 않은 현재 프로그램 영상을 받는다.
                obs::obs_output_set_media(output, obs::obs_get_video(), ptr::null_mut());
            }
            if !service.is_null() {
                obs::obs_output_set_service(output, service);
                obs::obs_output_set_reconnect_settings(output, 10, 2);
            }
            let watch = Arc::new(Watch {
                saved: AtomicBool::new(false),
                started: AtomicBool::new(false),
                stopped: AtomicBool::new(false),
                code: AtomicI64::new(0),
            });
            let handler = obs::obs_output_get_signal_handler(output);
            let data = Arc::as_ptr(&watch) as *mut c_void;
            obs::signal_handler_connect(handler, c"start".as_ptr(), Some(on_start), data);
            obs::signal_handler_connect(handler, c"stop".as_ptr(), Some(on_stop), data);
            let replay = kind == "replay_buffer";
            if replay {
                obs::signal_handler_connect(handler, c"saved".as_ptr(), Some(on_saved), data);
            }
            Ok(Self {
                replay,
                output,
                service,
                watch,
            })
        }
    }

    /// 시작을 요청한다. 연결이 됐는지는 `watch` 로 따로 기다려야 한다.
    fn begin(&self) -> Result<(), String> {
        unsafe {
            if obs::obs_output_start(self.output) {
                return Ok(());
            }
            let err = st(obs::obs_output_get_last_error(self.output));
            Err(if err.is_empty() {
                "출력을 시작하지 못했습니다.".into()
            } else {
                err
            })
        }
    }

    fn stopped_code(&self) -> Option<i64> {
        self.watch
            .stopped
            .load(Ordering::SeqCst)
            .then(|| self.watch.code.load(Ordering::SeqCst))
    }

    fn started(&self) -> bool {
        self.watch.started.load(Ordering::SeqCst)
    }

    fn active(&self) -> bool {
        unsafe { obs::obs_output_active(self.output) }
    }

    fn reconnecting(&self) -> bool {
        unsafe { obs::obs_output_reconnecting(self.output) }
    }

    /// 멈춘다. 다시 연결을 시도하는 중처럼 깔끔하게 끝나지 않으면 강제로 멈춘다.
    fn stop(&self, grace: Duration) {
        unsafe {
            obs::obs_output_stop(self.output);
            if !self.wait_inactive(grace) {
                obs::obs_output_force_stop(self.output);
                self.wait_inactive(grace);
            }
        }
    }

    fn wait_inactive(&self, grace: Duration) -> bool {
        let deadline = Instant::now() + grace;
        while self.active() || self.reconnecting() {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(30));
        }
        true
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        unsafe {
            let handler = obs::obs_output_get_signal_handler(self.output);
            let data = Arc::as_ptr(&self.watch) as *mut c_void;
            // 신호를 뗀 뒤에는 콜백이 오지 않으므로 watch 를 내려놓아도 된다.
            obs::signal_handler_disconnect(handler, c"start".as_ptr(), Some(on_start), data);
            obs::signal_handler_disconnect(handler, c"stop".as_ptr(), Some(on_stop), data);
            if self.replay {
                obs::signal_handler_disconnect(handler, c"saved".as_ptr(), Some(on_saved), data);
            }
            obs::obs_output_release(self.output);
            if !self.service.is_null() {
                obs::obs_service_release(self.service);
            }
        }
    }
}

/// 송출 대상 하나. 키는 기록에 남기지 않는다.
pub struct TargetSpec {
    /// A separate video mix. Never use the program encoder for this destination.
    pub fixed: bool,
    pub id: String,
    pub name: String,
    pub server: String,
    pub key: String,
    pub layout: Layout,
}

#[derive(Clone, Copy)]
pub struct EncodeSettings {
    pub video_kbps: u32,
    /// VBR peak in kbps. Zero keeps the previous 1.5x default.
    pub max_kbps: u32,
    pub audio_kbps: u32,
    /// `encoder` 가 `Auto` 일 때 그래픽 카드 인코더를 먼저 쓸지.
    pub prefer_hardware: bool,
    pub encoder: EncoderChoice,
    pub rate: RateControl,
    /// 키프레임 간격(초). 방송 플랫폼은 대개 2초를 요구한다.
    pub keyint_sec: u32,
    pub speed: Speed,
    /// `rate` 가 `Cqp` 일 때의 품질 값. 작을수록 화질이 좋고 파일이 크다.
    pub cqp: u32,
    /// 출력 높이. 0 이면 캔버스 크기 그대로.
    pub height: u32,
    /// 쓸 소리 트랙(비트 0 = 트랙 1 … 비트 5 = 트랙 6). 송출은 가장 앞의 하나만 쓴다.
    pub tracks: u32,
}

impl EncodeSettings {
    /// 세부 설정은 기본값으로 두고 비트레이트만 정한다.
    pub fn simple(video_kbps: u32, audio_kbps: u32, prefer_hardware: bool) -> Self {
        Self {
            video_kbps,
            max_kbps: 0,
            audio_kbps,
            prefer_hardware,
            encoder: EncoderChoice::Auto,
            rate: RateControl::Cbr,
            keyint_sec: 2,
            speed: Speed::Balanced,
            cqp: 23,
            height: 0,
            tracks: 1,
        }
    }
}

/// 녹화에만 있는 선택.
#[derive(Clone, Copy, Default)]
pub struct RecordOptions {
    /// 이 시간(분)마다 새 파일로 나눈다. 0 이면 나누지 않는다.
    pub split_minutes: u32,
}

struct Live {
    started_at: Instant,
    id: String,
    name: String,
    out: Out,
    last_bytes: u64,
    last_at: Instant,
    kbps: f64,
    /// 송출 지연(초). 이 시간이 지나야 시청자에게 보이기 시작한다.
    delay: u32,
}

/// 화면에 보여 줄 송출 대상 상태.
#[derive(Serialize, Clone)]
pub struct LiveState {
    pub id: String,
    /// live, reconnecting, waiting(송출 지연이 차는 중)
    pub state: &'static str,
    pub kbps: u32,
}

#[derive(Serialize, Clone, Default)]
pub struct Stats {
    pub fps: f64,
    pub kbps: u32,
    /// 네트워크가 느려 버린 프레임과 보낸 프레임 전체.
    pub dropped: i64,
    pub frames: i64,
    /// 이 프로그램이 쓰는 CPU(%)와 메모리(MB).
    pub cpu: f64,
    pub memory_mb: u64,
    /// 화면 한 장을 그리는 데 걸린 평균 시간(ms).
    pub frame_ms: f64,
    /// 제때 그리지 못한 프레임과 그린 프레임 전체.
    pub lagged: u32,
    pub rendered: u32,
    /// 인코더가 밀려 건너뛴 프레임과 넘긴 프레임 전체.
    pub skipped: u32,
    pub encoded: u32,
    /// 녹화 폴더가 있는 디스크의 남은 공간(GB).
    pub disk_free_gb: f64,
}

struct Recording {
    started_at: Instant,
    layout: Layout,
    out: Out,
    /// 사용자 지정 FFmpeg 출력은 인코더를 스스로 돌리므로 없다.
    _enc: Option<Encoders>,
    path: PathBuf,
}

struct Replay {
    out: Out,
    _enc: Encoders,
    pending: Option<Instant>,
    last_request: Option<Instant>,
    started: Instant,
    seconds: u32,
}

#[derive(Default)]
pub struct Outputs {
    // 출력을 인코더보다 먼저 내려놓도록 이 순서로 둔다.
    live: Vec<Live>,
    recording: Vec<Recording>,
    replay: Option<Replay>,
    camera: Option<Out>,
    /// 가상 카메라가 방송 화면이 아닌 것을 내보낼 때 쓰는 화면. 출력보다 나중에 내려놓는다.
    camera_view: Option<crate::vcam::CameraView>,
    clip: Option<String>,
    /// 마지막으로 저장한 다시보기 파일. 스크립트가 물을 때 쓴다.
    last_clip: Option<String>,
    enc_main: Option<Encoders>,
    enc_vertical: Option<Encoders>,
    enc_fixed: Option<Encoders>,
    fixed_view: Option<crate::vcam::CameraView>,
    seq: u32,
    /// 간단 설정 위에 덮는 고급 설정. 시작하기 바로 전에 화면 쪽이 넣어 둔다.
    pub(crate) more: OutputMore,
}

/// 송출 시작 결과: 대상 id 와, 실패했다면 그 이유.
pub type StartReport = Vec<(String, Option<String>)>;

impl Outputs {
    pub fn streaming(&self) -> bool {
        !self.live.is_empty()
    }

    pub fn recording(&self) -> bool {
        !self.recording.is_empty()
    }

    pub fn recording_path(&self) -> Option<&Path> {
        self.recording.first().map(|r| r.path.as_path())
    }

    pub fn any_active(&self) -> bool {
        self.streaming() || self.recording() || self.replay.is_some() || self.camera.is_some()
    }

    pub fn vertical_in_use(&self) -> bool {
        self.enc_vertical.is_some() || self.recording.iter().any(|r| r.layout == Layout::Vertical)
    }

    pub fn dual_recording(&self) -> bool {
        self.recording.len() == 2
    }

    pub fn replay_seconds(&self) -> Option<u32> {
        self.replay.as_ref().map(|r| r.seconds)
    }

    pub fn saving_clip(&self) -> bool {
        self.replay.as_ref().is_some_and(|r| r.pending.is_some())
    }

    pub fn saved_clip(&mut self) -> Option<String> {
        self.clip.take()
    }

    pub fn camera_active(&self) -> bool {
        self.camera.is_some()
    }

    pub fn last_clip(&self) -> Option<String> {
        self.last_clip.clone()
    }

    /// 플러그인·스크립트에 내줄 출력들: 송출, 녹화, 다시보기, 가상 카메라, 그리고 송출 서비스.
    pub fn frontend_ptrs(&self) -> ([*mut obs::obs_output_t; 4], *mut obs::obs_service_t) {
        let none = std::ptr::null_mut();
        let live = self.live.first().map(|l| &l.out);
        (
            [
                live.map_or(none, |o| o.output),
                self.recording.first().map_or(none, |r| r.out.output),
                self.replay.as_ref().map_or(none, |r| r.out.output),
                self.camera.as_ref().map_or(none, |c| c.output),
            ],
            live.map_or(std::ptr::null_mut(), |o| o.service),
        )
    }

    pub fn record_layout(&self) -> Option<Layout> {
        self.recording.first().map(|r| r.layout)
    }

    pub fn record_seconds(&self) -> u64 {
        self.recording.first().map_or(0, |r| r.started_at.elapsed().as_secs())
    }

    pub fn stream_seconds(&self) -> u64 {
        self.live.iter().map(|l| l.started_at.elapsed().as_secs()).max().unwrap_or(0)
    }

    fn next_seq(&mut self) -> u32 {
        self.seq += 1;
        self.seq
    }

    pub(crate) fn separate_active(&self) -> bool { self.fixed_view.is_some() }

    pub(crate) fn show_separate(&self, scene: Option<&crate::raw::Source>) {
        if let Some(view) = &self.fixed_view { view.show(scene); }
    }

    fn release_stream_encoders(&mut self) {
        self.enc_main = None;
        self.enc_vertical = None;
        self.enc_fixed = None;
        self.fixed_view = None;
    }

    /// `vertical_video` 는 세로 캔버스의 화면. 세로 화면이 꺼져 있으면 null.
    pub fn start_stream(
        &mut self,
        targets: &[TargetSpec],
        settings: EncodeSettings,
        vertical_video: *mut obs::video_t,
        vertical_kbps: u32,
        delay_sec: u32,
        fixed: Option<crate::vcam::CameraView>,
    ) -> anyhow::Result<StartReport> {
        if self.streaming() {
            bail!("이미 송출 중입니다.");
        }
        if targets.is_empty() {
            bail!("켜 둔 송출 대상이 없습니다. 송출 대상을 추가하고 서버 주소와 스트림 키를 넣어 주세요.");
        }
        for t in targets {
            if t.fixed && (fixed.is_none() || t.layout != Layout::Main ||
                !matches!(Protocol::parse(&t.server), Some(Protocol::Rtmp | Protocol::Rtmps))) {
                bail!("TikTok 장면 설정과 RTMP 송출 대상을 확인하세요.");
            }
            if Protocol::parse(&t.server).is_none() {
                bail!("'{}' 의 서버 주소는 {ADDRESS_HELP} 가운데 하나로 시작해야 합니다.", t.name);
            }
            if t.layout == Layout::Vertical && vertical_video.is_null() {
                bail!("'{}' 은(는) 세로 화면으로 보내도록 되어 있는데 세로 화면이 꺼져 있습니다. 설정에서 세로 화면을 켜 주세요.", t.name);
            }
        }

        self.more.check_stream(targets)?;
        let ids = self.more.candidates(Role::Stream, &settings);
        let mut report = StartReport::new();
        self.fixed_view = fixed;
        for video_id in &ids {
            let (result, encoder_trouble) = match
                self.try_start(targets, settings, video_id, vertical_video, vertical_kbps, delay_sec) {
                    Ok(r) => r,
                    Err(e) => {
                        self.release_stream_encoders();
                        return Err(e);
                    }
                };
            report = result;
            // 서버 주소나 키가 틀린 것이면 인코더를 바꿔도 소용없다.
            if self.streaming() || !encoder_trouble {
                break;
            }
            log::warn!("{video_id} 로 송출을 시작하지 못해 다음 인코더로 다시 해 본다");
        }
        if !self.streaming() {
            self.release_stream_encoders();
            let reason = report
                .iter()
                .find_map(|(_, e)| e.clone())
                .unwrap_or_else(|| "송출을 시작하지 못했습니다.".into());
            bail!("{reason}");
        }
        Ok(report)
    }

    fn try_start(
        &mut self,
        targets: &[TargetSpec],
        settings: EncodeSettings,
        video_id: &str,
        vertical_video: *mut obs::video_t,
        vertical_kbps: u32,
        delay_sec: u32,
    ) -> anyhow::Result<(StartReport, bool)> {
        let mut encoder_trouble = false;
        self.enc_main = None;
        self.enc_vertical = None;
        self.enc_fixed = None;
        let seq = self.next_seq();
        if let Some(view) = &self.fixed_view {
            self.enc_fixed = Some(Encoders::create(
                &format!("stream{seq}fixed"), video_id, &settings, settings.video_kbps,
                view.video(), false, Role::TikTok, &self.more,
            )?);
        }
        if targets.iter().any(|t| !t.fixed && t.layout == Layout::Main) {
            self.enc_main = Some(Encoders::create(
                &format!("stream{seq}"),
                video_id,
                &settings,
                settings.video_kbps,
                unsafe { obs::obs_get_video() },
                false,
                Role::Stream,
                &self.more,
            )?);
        }
        if targets.iter().any(|t| t.layout == Layout::Vertical) {
            self.enc_vertical = Some(Encoders::create(
                &format!("stream{seq}v"),
                &self.more.vertical_id(video_id, &settings),
                &settings,
                vertical_kbps,
                vertical_video,
                false,
                Role::Vertical,
                &self.more,
            )?);
        }
        let delay_sec = delay_sec.min(1800);
        // WebRTC 로 보내는 대상이 있으면 그 화면의 인코더를 거기에 맞춘다.
        let webrtc = |layout: Layout| {
            targets.iter().any(|t| t.layout == layout && Protocol::parse(&t.server) == Some(Protocol::Whip))
        };
        if webrtc(Layout::Main) {
            if let Some(enc) = self.enc_main.as_mut() {
                enc.for_webrtc(&format!("stream{seq}"), settings.audio_kbps)?;
            }
        }
        if webrtc(Layout::Vertical) {
            if let Some(enc) = self.enc_vertical.as_mut() {
                enc.for_webrtc(&format!("stream{seq}v"), settings.audio_kbps)?;
            }
        }
        // 트위치 다시보기에 따로 넣을 소리 트랙을 켜 두었으면 그 인코더도 만들어 둔다.
        self.more.prepare_vod(self.enc_main.as_mut(), &format!("stream{seq}"), Layout::Main, targets, settings.audio_kbps)?;
        self.more.prepare_vod(self.enc_vertical.as_mut(), &format!("stream{seq}v"), Layout::Vertical, targets, settings.audio_kbps)?;

        // 먼저 모두 시작을 걸어 두고, 그다음 한꺼번에 기다린다(대상마다 15초씩 기다리지 않게).
        let mut pending: Vec<(usize, Out)> = Vec::new();
        let mut report: StartReport = targets.iter().map(|t| (t.id.clone(), None)).collect();
        for (idx, t) in targets.iter().enumerate() {
            let enc = match t.layout {
                Layout::Main if t.fixed => self.enc_fixed.as_ref(),
                Layout::Main => self.enc_main.as_ref(),
                Layout::Vertical => self.enc_vertical.as_ref(),
            }
            .ok_or_else(|| anyhow!("인코더가 준비되지 않았습니다."))?;
            let service_settings = self.more.service_settings(t);
            let service = unsafe {
                obs::obs_service_create(
                    crate::service::ID.as_ptr(),
                    cs(&format!("service{seq}-{idx}")).as_ptr(),
                    service_settings.as_ptr(),
                    ptr::null_mut(),
                )
            };
            if service.is_null() {
                report[idx].1 = Some("송출 서비스를 만들지 못했습니다.".into());
                continue;
            }
            // 주소는 위에서 살폈다.
            let how = Protocol::parse(&t.server).unwrap_or(Protocol::Rtmp);
            let out = match Out::create(
                how.output(),
                &format!("stream{seq}-{idx}"),
                &Data::new(),
                Some(enc),
                service,
            ) {
                Ok(out) => out,
                Err(e) => {
                    report[idx].1 = Some(match how {
                        Protocol::Whip => "WebRTC(WHIP) 출력을 만들지 못했습니다. 프로그램 폴더의 obs-webrtc 플러그인을 확인해 주세요.".into(),
                        _ => e.to_string(),
                    });
                    continue;
                }
            };
            if how == Protocol::Whip {
                // WebRTC 는 AAC 를 받지 않는다. 이 대상만 Opus 로 보낸다.
                unsafe { obs::obs_output_set_audio_encoder(out.output, enc.opus, 0) };
            }
            // 네트워크 설정, 다시 연결 횟수와 간격, 다시보기 트랙.
            self.more.attach(&out, enc, how, t);
            if delay_sec > 0 {
                // 끊겼다 다시 붙어도 밀린 만큼은 그대로 이어서 보낸다(설정에서 끌 수 있다).
                unsafe { obs::obs_output_set_delay(out.output, delay_sec, self.more.delay_flags()) };
            }
            match out.begin() {
                Ok(()) => pending.push((idx, out)),
                Err(e) => {
                    encoder_trouble = true;
                    report[idx].1 = Some(e);
                }
            }
        }

        let deadline = Instant::now() + START_TIMEOUT;
        while !pending.is_empty() {
            let mut waiting = Vec::new();
            for (idx, out) in pending {
                if let Some(code) = out.stopped_code() {
                    encoder_trouble |= code as i32 == obs::OBS_OUTPUT_ENCODE_ERROR;
                    report[idx].1 = Some(stop_reason(code).to_string());
                } else if out.started() {
                    let t = &targets[idx];
                    self.live.push(Live {
                        started_at: Instant::now(),
                        id: t.id.clone(),
                        name: t.name.clone(),
                        out,
                        last_bytes: 0,
                        last_at: Instant::now(),
                        kbps: 0.0,
                        delay: delay_sec,
                    });
                } else if Instant::now() >= deadline {
                    out.stop(EXIT_GRACE);
                    report[idx].1 =
                        Some("서버가 응답하지 않습니다. 서버 주소를 확인해 주세요.".into());
                } else {
                    waiting.push((idx, out));
                }
            }
            pending = waiting;
            if !pending.is_empty() {
                thread::sleep(Duration::from_millis(50));
            }
        }
        if self.live.is_empty() {
            self.enc_main = None;
            self.enc_vertical = None;
        }
        Ok((report, encoder_trouble))
    }

    pub fn stop_stream(&mut self, grace: Duration) -> anyhow::Result<()> {
        if !self.streaming() {
            bail!("송출 중이 아닙니다.");
        }
        for live in &self.live {
            unsafe { obs::obs_output_stop(live.out.output) };
        }
        for live in self.live.drain(..) {
            live.out.stop(grace);
        }
        self.release_stream_encoders();
        Ok(())
    }

    pub fn start_recording(
        &mut self,
        path: &Path,
        format: &str,
        settings: EncodeSettings,
        layout: Layout,
        video: *mut obs::video_t,
        options: RecordOptions,
    ) -> anyhow::Result<()> {
        if self.recording.iter().any(|r| r.layout == layout) {
            bail!("이미 녹화 중인 방향입니다.");
        }
        // 사용자 지정 FFmpeg 출력을 골라 두었으면 녹화 단추가 그것을 돌린다.
        if self.more.ffmpeg.enabled {
            return self.start_ffmpeg(path, layout, video);
        }
        path.to_str().ok_or_else(|| anyhow!("녹화 경로를 글자로 바꿀 수 없습니다."))?;
        self.more.check_record(format)?;
        // 형식에 맞는 출력 종류와, 파일 나누기·이름 형식·muxer 설정을 담은 출력 설정.
        let (kind, out_settings) = self.more.record_output(path, format, layout, options);

        let mut last = anyhow!("녹화를 시작하지 못했습니다.");
        for video_id in self.more.candidates(Role::Record, &settings) {
            let seq = self.next_seq();
            let enc = match Encoders::create(
                &format!("record{seq}"),
                &video_id,
                &settings,
                settings.video_kbps,
                video,
                true,
                Role::Record,
                &self.more,
            ) {
                Ok(enc) => enc,
                Err(e) => { last = e; continue; }
            };
            let out = Out::create(kind, &format!("record{seq}"), &out_settings, Some(&enc), ptr::null_mut())?;
            match wait_started(&out, Duration::from_secs(8)) {
                Ok(()) => {
                    self.recording.push(Recording {
                        started_at: Instant::now(),
                        layout,
                        out,
                        _enc: Some(enc),
                        path: path.to_path_buf(),
                    });
                    return Ok(());
                }
                Err(e) => {
                    log::warn!("{} 로 녹화를 시작하지 못했다: {e}", enc.video_id);
                    last = e;
                }
            }
        }
        Err(last)
    }

    /// 녹화가 잠깐 멈춰 있는지.
    pub fn recording_paused(&self) -> bool {
        self.recording.first().is_some_and(|r| unsafe { obs::obs_output_paused(r.out.output) })
    }

    /// 녹화를 잠깐 멈추거나 잇는다. 멈춘 동안은 파일에 아무것도 적히지 않는다.
    pub fn pause_recording(&mut self, pause: bool) -> anyhow::Result<()> {
        if self.recording.is_empty() {
            bail!("녹화 중이 아닙니다.");
        }
        for r in &self.recording {
            unsafe {
                if !obs::obs_output_can_pause(r.out.output) {
                    bail!("이 녹화 형식은 잠깐 멈추기를 받지 않습니다.");
                }
                if obs::obs_output_paused(r.out.output) != pause && !obs::obs_output_pause(r.out.output, pause) {
                    bail!("녹화를 {} 못했습니다.", if pause { "멈추지" } else { "잇지" });
                }
            }
        }
        Ok(())
    }

    /// 녹화 출력에 일을 시킨다(`split_file`, `add_chapter`). 받은 출력이 있으면 true.
    fn record_proc(&self, name: &std::ffi::CStr, chapter: Option<&str>) -> bool {
        let mut any = false;
        for r in &self.recording {
            unsafe {
                let handler = obs::obs_output_get_proc_handler(r.out.output);
                let mut call: obs::calldata_t = std::mem::zeroed();
                if let Some(chapter) = chapter {
                    // `calldata_set_string` 은 헤더 안에만 있는 함수라 같은 일을 직접 한다.
                    let text = cs(chapter);
                    let bytes = text.as_bytes_with_nul();
                    obs::calldata_set_data(
                        &mut call,
                        c"chapter_name".as_ptr(),
                        bytes.as_ptr() as *const c_void,
                        bytes.len(),
                    );
                }
                any |= obs::proc_handler_call(handler, name.as_ptr(), &mut call);
                if !call.fixed && !call.stack.is_null() {
                    obs::bfree(call.stack as *mut c_void);
                }
            }
        }
        any
    }

    /// 녹화 파일을 지금 나눈다. 다음 키 프레임부터 새 파일에 적힌다.
    pub fn split_recording(&mut self) -> anyhow::Result<()> {
        if self.recording.is_empty() {
            bail!("녹화 중이 아닙니다.");
        }
        if !self.record_proc(c"split_file", None) {
            bail!("이 녹화 형식은 파일 나누기를 받지 않습니다.");
        }
        Ok(())
    }

    /// 녹화 파일에 챕터 표시를 넣는다. MP4 로 녹화할 때만 된다.
    pub fn add_chapter(&mut self, name: &str) -> anyhow::Result<()> {
        if self.recording.is_empty() {
            bail!("녹화 중이 아닙니다.");
        }
        if !self.record_proc(c"add_chapter", Some(name)) {
            bail!("챕터는 MP4 로 녹화할 때만 넣을 수 있습니다.");
        }
        Ok(())
    }

    pub fn stop_recording(&mut self, grace: Duration) -> anyhow::Result<PathBuf> {
        let path = self.recording_path().ok_or_else(|| anyhow!("녹화 중이 아닙니다."))?.to_owned();
        for r in &self.recording {
            if r.out.active() { unsafe { obs::obs_output_stop(r.out.output) }; }
        }
        let mut error = None;
        for r in self.recording.drain(..) {
            if !r.out.wait_inactive(grace) {
                unsafe { obs::obs_output_force_stop(r.out.output) };
                r.out.wait_inactive(grace);
                error = Some("녹화 종료 시간이 초과됐습니다. 파일을 확인하세요.");
            }
            if let Some(code) = r.out.stopped_code().filter(|code| *code != 0) {
                error = Some(stop_reason(code));
            } else if !more::is_address(&r.path) && !r.path.metadata().is_ok_and(|m| m.len() > 0) {
                error = Some("녹화 파일을 확인할 수 없습니다. 저장 경로와 여유 공간을 확인하세요.");
            }
        }
        if let Some(message) = error { bail!("{message}"); }
        Ok(path)
    }

    pub fn camera(&mut self, enabled: bool) -> anyhow::Result<()> {
        if !enabled {
            if let Some(out) = self.camera.take() { out.stop(STOP_GRACE); }
            self.camera_view = None;
            Ok(())
        } else {
            self.camera_with(None)
        }
    }

    /// 가상 카메라를 켠다. `view` 가 있으면 방송 화면 대신 그 화면(미리보기, 장면 하나, 소스 하나)을 내보낸다.
    pub(crate) fn camera_with(&mut self, view: Option<crate::vcam::CameraView>) -> anyhow::Result<()> {
        if self.camera.is_some() {
            return Ok(());
        }
        if !enum_ids(obs::obs_enum_output_types).iter().any(|s| s == "virtualcam_output") {
            bail!("OBS 가상 카메라를 먼저 등록하고 HooK Live를 다시 열어 주세요.");
        }
        let out = Out::create("virtualcam_output", "hook-camera", &Data::new(), None, ptr::null_mut())?;
        if let Some(view) = &view {
            unsafe { obs::obs_output_set_media(out.output, view.video(), ptr::null_mut()) };
        }
        wait_started(&out, STOP_GRACE).map_err(|err| anyhow!("가상 카메라를 시작하지 못했습니다. 다른 앱에서 송출 중인지 확인하세요. {err}"))?;
        self.camera = Some(out);
        self.camera_view = view;
        Ok(())
    }

    /// 가상 카메라가 따로 그리는 화면을 쓰는 중이면 그 화면.
    pub(crate) fn camera_view(&self) -> Option<&crate::vcam::CameraView> {
        self.camera_view.as_ref()
    }

    /// 통계 창에 보일 출력들: (종류, 이름, 출력, 다시 연결하는 중인지).
    pub(crate) fn stat_outputs(&self) -> Vec<(&'static str, String, *mut obs::obs_output_t, bool)> {
        let mut list: Vec<(&'static str, String, *mut obs::obs_output_t, bool)> = self
            .live
            .iter()
            .map(|l| ("stream", l.name.clone(), l.out.output, l.out.reconnecting()))
            .collect();
        for r in &self.recording {
            let name = if r.layout == Layout::Vertical { "세로 녹화" } else { "녹화" };
            list.push(("record", name.to_string(), r.out.output, false));
        }
        if let Some(r) = &self.replay {
            list.push(("replay", "다시보기".to_string(), r.out.output, false));
        }
        list
    }

    pub fn start_replay(&mut self, dir: &Path, seconds: u32, settings: EncodeSettings) -> anyhow::Result<()> {
        if self.replay.is_some() { bail!("이미 다시보기를 수집 중입니다."); }
        let seconds = seconds.clamp(5, 600);
        // 저장 폴더, 파일 이름(앞말·뒷말), 길이와 메모리 한도.
        let opts = self.more.replay_settings(dir, seconds)?;
        let mut last = anyhow!("다시보기 버퍼를 열 수 없습니다.");
        for id in self.more.candidates(Role::Replay, &settings) {
            let name = format!("replay{}", self.next_seq());
            let enc = match Encoders::create(&name, &id, &settings, settings.video_kbps, unsafe { obs::obs_get_video() }, false, Role::Replay, &self.more) {
                Ok(enc) => enc,
                Err(e) => { last = e; continue; }
            };
            let out = Out::create("replay_buffer", &name, &opts, Some(&enc), ptr::null_mut())?;
            match wait_started(&out, STOP_GRACE) {
                Ok(()) => {
                    self.replay = Some(Replay { out, _enc: enc, pending: None, last_request: None, started: Instant::now(), seconds });
                    return Ok(());
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    pub fn save_replay(&mut self) -> anyhow::Result<()> {
        let r = self.replay.as_mut().ok_or_else(|| anyhow!("다시보기를 먼저 켜세요."))?;
        if r.pending.is_some() { bail!("이전 클립을 저장 중입니다."); }
        if r.last_request.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            bail!("1초 후에 다음 클립을 저장할 수 있습니다.");
        }
        if r.started.elapsed() < Duration::from_secs(2) { bail!("다시보기 시작 후 2초부터 저장할 수 있습니다."); }
        unsafe {
            let handler = obs::obs_output_get_proc_handler(r.out.output);
            let mut data: obs::calldata_t = std::mem::zeroed();
            let ok = obs::proc_handler_call(handler, c"save".as_ptr(), &mut data);
            obs::bfree(data.stack.cast());
            if !ok { bail!("클립 저장을 요청하지 못했습니다."); }
        }
        r.pending = Some(Instant::now());
        r.last_request = r.pending;
        Ok(())
    }

    pub fn stop_replay(&mut self) -> anyhow::Result<()> {
        if self.saving_clip() { bail!("클립 저장이 끝난 후 꺼 주세요."); }
        if let Some(r) = self.replay.take() { r.out.stop(STOP_GRACE); }
        Ok(())
    }

    /// 스스로 멈춘 출력을 치우고, 알릴 말이 있으면 돌려준다.
    pub fn sweep(&mut self) -> Option<String> {
        let mut gone = Vec::new();
        if let Some(code) = self.recording.iter().find_map(|r| r.out.stopped_code()) {
            let _ = self.stop_recording(STOP_GRACE);
            gone.push(format!("녹화가 멈췄습니다. {}", stop_reason(code)));
        }
        if let Some(code) = self.camera.as_ref().and_then(Out::stopped_code) {
            self.camera = None;
            self.camera_view = None;
            gone.push(format!("가상 카메라가 멈췄습니다. {}", stop_reason(code)));
        }
        if let Some(r) = self.replay.as_mut() {
            if let Some(code) = r.out.stopped_code() {
                self.replay = None;
                gone.push(format!("다시보기가 멈췄습니다. {}", stop_reason(code)));
            } else if r.out.watch.saved.swap(false, Ordering::AcqRel) {
                r.pending = None;
                // saved 신호 뒤에만 경로가 유효하다. OBS가 할당한 문자열은 먼저 복사한다.
                unsafe {
                    let handler = obs::obs_output_get_proc_handler(r.out.output);
                    let mut data: obs::calldata_t = std::mem::zeroed();
                    let mut path = ptr::null();
                    if obs::proc_handler_call(handler, c"get_last_replay".as_ptr(), &mut data)
                        && obs::calldata_get_string(&data, c"path".as_ptr(), &mut path) {
                        self.clip = Some(st(path));
                        self.last_clip = self.clip.clone();
                    }
                    obs::bfree(data.stack.cast());
                }
            } else if r.pending.is_some_and(|t| t.elapsed() > Duration::from_secs(25)) {
                r.pending = None;
                gone.push("클립 저장을 확인하지 못했습니다. 저장 폴더와 여유 공간을 확인하세요.".into());
            }
        }
        let before = self.live.len();
        self.live.retain(|live| match live.out.stopped_code() {
            Some(code) => {
                gone.push(format!("'{}' 송출이 멈췄습니다. {}", live.name, stop_reason(code)));
                false
            }
            None => true,
        });
        if before > 0 && self.live.is_empty() {
            self.release_stream_encoders();
        }
        (!gone.is_empty()).then(|| gone.join(" "))
    }

    pub fn live_states(&mut self) -> Vec<LiveState> {
        let now = Instant::now();
        self.live
            .iter_mut()
            .map(|live| {
                let bytes = unsafe { obs::obs_output_get_total_bytes(live.out.output) };
                let secs = now.duration_since(live.last_at).as_secs_f64();
                if secs >= 1.0 {
                    let delta = bytes.saturating_sub(live.last_bytes) as f64;
                    live.kbps = delta * 8.0 / 1000.0 / secs;
                    live.last_bytes = bytes;
                    live.last_at = now;
                }
                LiveState {
                    id: live.id.clone(),
                    state: if live.out.reconnecting() {
                        "reconnecting"
                    } else if live.started_at.elapsed().as_secs() < live.delay as u64 {
                        "waiting"
                    } else {
                        "live"
                    },
                    kbps: live.kbps.round() as u32,
                }
            })
            .collect()
    }

    pub fn stats(&self, live: &[LiveState]) -> Stats {
        let (mut dropped, mut frames) = (0i64, 0i64);
        for l in &self.live {
            unsafe {
                dropped += obs::obs_output_get_frames_dropped(l.out.output) as i64;
                frames += obs::obs_output_get_total_frames(l.out.output) as i64;
            }
        }
        Stats {
            fps: unsafe { obs::obs_get_active_fps() },
            kbps: live.iter().map(|l| l.kbps).sum(),
            dropped,
            frames,
            ..Stats::default()
        }
    }

    /// 프로그램을 닫을 때. 오래 기다리지 않는다.
    pub fn shutdown(&mut self) {
        if let Some(cam) = self.camera.take() { cam.stop(EXIT_GRACE); }
        self.camera_view = None;
        if let Some(r) = self.replay.take() {
            let deadline = Instant::now() + STOP_GRACE;
            while r.pending.is_some() && !r.out.watch.saved.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(30));
            }
            r.out.stop(EXIT_GRACE);
        }
        if self.streaming() {
            let _ = self.stop_stream(EXIT_GRACE);
        }
        if self.recording() {
            let _ = self.stop_recording(EXIT_GRACE);
        }
    }
}

fn wait_started(out: &Out, timeout: Duration) -> anyhow::Result<()> {
    out.begin().map_err(|e| anyhow!("{e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(code) = out.stopped_code() {
            bail!("{}", stop_reason(code));
        }
        if out.started() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            out.stop(EXIT_GRACE);
            bail!("출력이 시작되지 않았습니다.");
        }
        thread::sleep(Duration::from_millis(30));
    }
}

/// 쓸 영상 인코더를 좋은 순서로 고른다. 마지막은 항상 x264 다(고른 인코더가 안 되면 x264 로 이어 간다).
fn pick_video_encoders(settings: &EncodeSettings) -> Vec<String> {
    let registered = enum_ids(obs::obs_enum_encoder_types);
    let has = |id: &str| registered.iter().any(|r| r == id);
    let mut out = Vec::new();
    match settings.encoder.id() {
        Some(id) if id != X264 && has(id) => out.push(id.to_string()),
        Some(_) => {}
        None if settings.prefer_hardware => {
            if let Some(id) = HARDWARE.iter().find(|id| has(id)) {
                out.push((*id).to_string());
            }
        }
        None => {}
    }
    out.push(X264.to_string());
    out
}

fn stop_reason(code: i64) -> &'static str {
    match code as i32 {
        obs::OBS_OUTPUT_CONNECT_FAILED => "서버에 연결하지 못했습니다. 서버 주소를 확인해 주세요.",
        obs::OBS_OUTPUT_INVALID_STREAM => {
            "서버가 스트림 키(WHIP 은 토큰)를 받지 않았습니다. 키를 새로 받아 주세요."
        }
        obs::OBS_OUTPUT_DISCONNECTED => "서버와 연결이 끊겼습니다.",
        obs::OBS_OUTPUT_UNSUPPORTED => "받는 쪽이 지원하지 않는 영상·소리 형식입니다.",
        obs::OBS_OUTPUT_NO_SPACE => "저장 공간이 부족합니다.",
        obs::OBS_OUTPUT_ENCODE_ERROR => "인코더에서 오류가 났습니다.",
        obs::OBS_OUTPUT_BAD_PATH => "저장 경로가 잘못되었습니다.",
        _ => "출력이 멈췄습니다.",
    }
}
