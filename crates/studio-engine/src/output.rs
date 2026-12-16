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
use serde::Serialize;

use crate::raw::{cs, enum_ids, obs, st, Data};
use crate::Layout;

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
    started: AtomicBool,
    stopped: AtomicBool,
    code: AtomicI64,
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

/// 영상·소리 인코더 한 벌.
struct Encoders {
    video: *mut obs::obs_encoder_t,
    audio: *mut obs::obs_encoder_t,
    video_id: String,
}

impl Encoders {
    /// `video` 는 이 인코더가 압축할 화면(주 화면 또는 세로 캔버스).
    fn create(
        tag: &str,
        video_id: &str,
        video_kbps: u32,
        audio_kbps: u32,
        video: *mut obs::video_t,
    ) -> anyhow::Result<Self> {
        let vs = Data::new();
        vs.set_str("rate_control", "CBR");
        vs.set_int("bitrate", video_kbps as i64);
        vs.set_int("keyint_sec", 2);
        if video_id == X264 {
            vs.set_str("preset", "veryfast");
        }
        let as_ = Data::new();
        as_.set_int("bitrate", audio_kbps as i64);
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
            let a = obs::obs_audio_encoder_create(
                c"ffmpeg_aac".as_ptr(),
                cs(&format!("{tag}-audio")).as_ptr(),
                as_.as_ptr(),
                0,
                ptr::null_mut(),
            );
            if a.is_null() {
                obs::obs_encoder_release(v);
                bail!("소리 인코더를 만들지 못했습니다.");
            }
            obs::obs_encoder_set_video(v, video);
            obs::obs_encoder_set_audio(a, obs::obs_get_audio());
            Ok(Self {
                video: v,
                audio: a,
                video_id: video_id.to_string(),
            })
        }
    }
}

impl Drop for Encoders {
    fn drop(&mut self) {
        unsafe {
            obs::obs_encoder_release(self.video);
            obs::obs_encoder_release(self.audio);
        }
    }
}

/// 출력 하나와 거기 딸린 서비스(송출일 때).
struct Out {
    output: *mut obs::obs_output_t,
    service: *mut obs::obs_service_t,
    watch: Arc<Watch>,
}

impl Out {
    fn create(
        kind: &str,
        name: &str,
        settings: &Data,
        enc: &Encoders,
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
            obs::obs_output_set_video_encoder(output, enc.video);
            obs::obs_output_set_audio_encoder(output, enc.audio, 0);
            if !service.is_null() {
                obs::obs_output_set_service(output, service);
            }
            let watch = Arc::new(Watch {
                started: AtomicBool::new(false),
                stopped: AtomicBool::new(false),
                code: AtomicI64::new(0),
            });
            let handler = obs::obs_output_get_signal_handler(output);
            let data = Arc::as_ptr(&watch) as *mut c_void;
            obs::signal_handler_connect(handler, c"start".as_ptr(), Some(on_start), data);
            obs::signal_handler_connect(handler, c"stop".as_ptr(), Some(on_stop), data);
            Ok(Self {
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
            obs::obs_output_release(self.output);
            if !self.service.is_null() {
                obs::obs_service_release(self.service);
            }
        }
    }
}

/// 송출 대상 하나. 키는 기록에 남기지 않는다.
pub struct TargetSpec {
    pub id: String,
    pub name: String,
    pub server: String,
    pub key: String,
    pub layout: Layout,
}

#[derive(Clone, Copy)]
pub struct EncodeSettings {
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub prefer_hardware: bool,
}

struct Live {
    id: String,
    name: String,
    out: Out,
    last_bytes: u64,
    last_at: Instant,
    kbps: f64,
}

/// 화면에 보여 줄 송출 대상 상태.
#[derive(Serialize, Clone)]
pub struct LiveState {
    pub id: String,
    /// live, reconnecting
    pub state: &'static str,
    pub kbps: u32,
}

#[derive(Serialize, Clone, Default)]
pub struct Stats {
    pub fps: f64,
    pub kbps: u32,
    pub dropped: i64,
    pub frames: i64,
}

struct Recording {
    out: Out,
    _enc: Encoders,
    path: PathBuf,
}

#[derive(Default)]
pub struct Outputs {
    // 출력을 인코더보다 먼저 내려놓도록 이 순서로 둔다.
    live: Vec<Live>,
    recording: Option<Recording>,
    enc_main: Option<Encoders>,
    enc_vertical: Option<Encoders>,
    seq: u32,
}

/// 송출 시작 결과: 대상 id 와, 실패했다면 그 이유.
pub type StartReport = Vec<(String, Option<String>)>;

impl Outputs {
    pub fn streaming(&self) -> bool {
        !self.live.is_empty()
    }

    pub fn recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn recording_path(&self) -> Option<&Path> {
        self.recording.as_ref().map(|r| r.path.as_path())
    }

    pub fn any_active(&self) -> bool {
        self.streaming() || self.recording()
    }

    pub fn vertical_in_use(&self) -> bool {
        self.enc_vertical.is_some()
    }

    fn next_seq(&mut self) -> u32 {
        self.seq += 1;
        self.seq
    }

    /// `vertical_video` 는 세로 캔버스의 화면. 세로 화면이 꺼져 있으면 null.
    pub fn start_stream(
        &mut self,
        targets: &[TargetSpec],
        settings: EncodeSettings,
        vertical_video: *mut obs::video_t,
    ) -> anyhow::Result<StartReport> {
        if self.streaming() {
            bail!("이미 송출 중입니다.");
        }
        if targets.is_empty() {
            bail!("켜 둔 송출 대상이 없습니다. 송출 대상을 추가하고 서버 주소와 스트림 키를 넣어 주세요.");
        }
        for t in targets {
            if !(t.server.starts_with("rtmp://") || t.server.starts_with("rtmps://")) {
                bail!("'{}' 의 서버 주소는 rtmp:// 또는 rtmps:// 로 시작해야 합니다.", t.name);
            }
            if t.layout == Layout::Vertical && vertical_video.is_null() {
                bail!("'{}' 은(는) 세로 화면으로 보내도록 되어 있는데 세로 화면이 꺼져 있습니다. 설정에서 세로 화면을 켜 주세요.", t.name);
            }
        }

        let ids = pick_video_encoders(settings.prefer_hardware);
        let mut report = StartReport::new();
        for video_id in &ids {
            let (result, encoder_trouble) =
                self.try_start(targets, settings, video_id, vertical_video)?;
            report = result;
            // 서버 주소나 키가 틀린 것이면 인코더를 바꿔도 소용없다.
            if self.streaming() || !encoder_trouble {
                break;
            }
            log::warn!("{video_id} 로 송출을 시작하지 못해 다음 인코더로 다시 해 본다");
        }
        if !self.streaming() {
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
    ) -> anyhow::Result<(StartReport, bool)> {
        let mut encoder_trouble = false;
        self.enc_main = None;
        self.enc_vertical = None;
        let seq = self.next_seq();
        if targets.iter().any(|t| t.layout == Layout::Main) {
            self.enc_main = Some(Encoders::create(
                &format!("stream{seq}"),
                video_id,
                settings.video_kbps,
                settings.audio_kbps,
                unsafe { obs::obs_get_video() },
            )?);
        }
        if targets.iter().any(|t| t.layout == Layout::Vertical) {
            self.enc_vertical = Some(Encoders::create(
                &format!("stream{seq}v"),
                video_id,
                settings.video_kbps,
                settings.audio_kbps,
                vertical_video,
            )?);
        }

        // 먼저 모두 시작을 걸어 두고, 그다음 한꺼번에 기다린다(대상마다 15초씩 기다리지 않게).
        let mut pending: Vec<(usize, Out)> = Vec::new();
        let mut report: StartReport = targets.iter().map(|t| (t.id.clone(), None)).collect();
        for (idx, t) in targets.iter().enumerate() {
            let enc = match t.layout {
                Layout::Main => self.enc_main.as_ref(),
                Layout::Vertical => self.enc_vertical.as_ref(),
            }
            .ok_or_else(|| anyhow!("인코더가 준비되지 않았습니다."))?;
            let service_settings = Data::new();
            service_settings.set_str("server", &t.server);
            service_settings.set_str("key", &t.key);
            let service = unsafe {
                obs::obs_service_create(
                    c"rtmp_custom".as_ptr(),
                    cs(&format!("service{seq}-{idx}")).as_ptr(),
                    service_settings.as_ptr(),
                    ptr::null_mut(),
                )
            };
            if service.is_null() {
                report[idx].1 = Some("송출 서비스를 만들지 못했습니다.".into());
                continue;
            }
            let out = match Out::create(
                "rtmp_output",
                &format!("stream{seq}-{idx}"),
                &Data::new(),
                enc,
                service,
            ) {
                Ok(out) => out,
                Err(e) => {
                    report[idx].1 = Some(e.to_string());
                    continue;
                }
            };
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
                        id: t.id.clone(),
                        name: t.name.clone(),
                        out,
                        last_bytes: 0,
                        last_at: Instant::now(),
                        kbps: 0.0,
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
        self.enc_main = None;
        self.enc_vertical = None;
        Ok(())
    }

    pub fn start_recording(
        &mut self,
        path: &Path,
        format: &str,
        settings: EncodeSettings,
    ) -> anyhow::Result<()> {
        if self.recording() {
            bail!("이미 녹화 중입니다.");
        }
        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow!("녹화 경로를 글자로 바꿀 수 없습니다."))?
            .replace('\\', "/");
        let outputs = enum_ids(obs::obs_enum_output_types);
        let kind = if format == "mp4" && outputs.iter().any(|o| o == "mp4_output") {
            "mp4_output"
        } else {
            "ffmpeg_muxer"
        };
        let out_settings = Data::new();
        out_settings.set_str("path", &path_str);

        let mut last = anyhow!("녹화를 시작하지 못했습니다.");
        for video_id in pick_video_encoders(settings.prefer_hardware) {
            let seq = self.next_seq();
            let enc = Encoders::create(
                &format!("record{seq}"),
                &video_id,
                settings.video_kbps,
                settings.audio_kbps,
                unsafe { obs::obs_get_video() },
            )?;
            let out = Out::create(kind, &format!("record{seq}"), &out_settings, &enc, ptr::null_mut())?;
            match wait_started(&out, Duration::from_secs(8)) {
                Ok(()) => {
                    self.recording = Some(Recording {
                        out,
                        _enc: enc,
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

    pub fn stop_recording(&mut self, grace: Duration) -> anyhow::Result<PathBuf> {
        let rec = self
            .recording
            .take()
            .ok_or_else(|| anyhow!("녹화 중이 아닙니다."))?;
        rec.out.stop(grace);
        Ok(rec.path)
    }

    /// 스스로 멈춘 출력을 치우고, 알릴 말이 있으면 돌려준다.
    pub fn sweep(&mut self) -> Option<String> {
        let mut notice = None;
        if let Some(code) = self.recording.as_ref().and_then(|r| r.out.stopped_code()) {
            self.recording = None;
            notice = Some(format!("녹화가 멈췄습니다. {}", stop_reason(code)));
        }
        let before = self.live.len();
        let mut gone = Vec::new();
        self.live.retain(|live| match live.out.stopped_code() {
            Some(code) => {
                gone.push(format!("'{}' 송출이 멈췄습니다. {}", live.name, stop_reason(code)));
                false
            }
            None => true,
        });
        if before > 0 && self.live.is_empty() {
            self.enc_main = None;
            self.enc_vertical = None;
        }
        if !gone.is_empty() {
            notice = Some(gone.join(" "));
        }
        notice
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
        }
    }

    /// 프로그램을 닫을 때. 오래 기다리지 않는다.
    pub fn shutdown(&mut self) {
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
            bail!("녹화가 시작되지 않았습니다.");
        }
        thread::sleep(Duration::from_millis(30));
    }
}

/// 쓸 영상 인코더를 좋은 순서로 고른다. 마지막은 항상 x264 다.
fn pick_video_encoders(prefer_hardware: bool) -> Vec<String> {
    let registered = enum_ids(obs::obs_enum_encoder_types);
    let mut out = Vec::new();
    if prefer_hardware {
        if let Some(id) = HARDWARE.iter().find(|id| registered.iter().any(|r| r == *id)) {
            out.push((*id).to_string());
        }
    }
    out.push(X264.to_string());
    out
}

fn stop_reason(code: i64) -> &'static str {
    match code as i32 {
        obs::OBS_OUTPUT_CONNECT_FAILED => "서버에 연결하지 못했습니다. 서버 주소를 확인해 주세요.",
        obs::OBS_OUTPUT_INVALID_STREAM => {
            "서버가 스트림 키를 받지 않았습니다. 키를 새로 받아 주세요."
        }
        obs::OBS_OUTPUT_DISCONNECTED => "서버와 연결이 끊겼습니다.",
        obs::OBS_OUTPUT_UNSUPPORTED => "받는 쪽이 지원하지 않는 영상·소리 형식입니다.",
        obs::OBS_OUTPUT_NO_SPACE => "저장 공간이 부족합니다.",
        obs::OBS_OUTPUT_ENCODE_ERROR => "인코더에서 오류가 났습니다.",
        obs::OBS_OUTPUT_BAD_PATH => "저장 경로가 잘못되었습니다.",
        _ => "출력이 멈췄습니다.",
    }
}
