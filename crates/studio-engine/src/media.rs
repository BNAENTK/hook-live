//! 영상 소스 재생 조작, 화면 찍기, 녹화 파일 다시 담기(remux), 성능 수치.

use std::ffi::{c_char, c_void};
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context as _};
use serde::Serialize;

use crate::items::source_by_uuid;
use crate::raw::{cs, obs, Source};
use crate::{Engine, Layout, Stats};

// 바인딩에 빠져 있는 libobs 함수. obs.dll 이 내보내는 이름 그대로다.
extern "C" {
    fn media_remux_job_create(job: *mut *mut c_void, input: *const c_char, output: *const c_char) -> bool;
    fn media_remux_job_process(
        job: *mut c_void,
        progress: Option<unsafe extern "C" fn(*mut c_void, f32) -> bool>,
        data: *mut c_void,
    ) -> bool;
    fn media_remux_job_destroy(job: *mut c_void);
    fn os_cpu_usage_info_start() -> *mut c_void;
    fn os_cpu_usage_info_query(info: *mut c_void) -> f64;
    fn os_cpu_usage_info_destroy(info: *mut c_void);
    fn os_get_proc_resident_size() -> u64;
    fn os_get_free_disk_space(dir: *const c_char) -> u64;
}

/// 영상·음악 소스의 재생 상태.
#[derive(Serialize)]
pub struct MediaDto {
    /// 재생을 조작할 수 있는 소스인지.
    pub controllable: bool,
    /// none, playing, opening, buffering, paused, stopped, ended, error
    pub state: &'static str,
    pub time_ms: i64,
    pub duration_ms: i64,
}

fn media_dto(source: &Source) -> MediaDto {
    let controllable = source.flags() & obs::OBS_SOURCE_CONTROLLABLE_MEDIA != 0;
    if !controllable {
        return MediaDto {
            controllable,
            state: "none",
            time_ms: 0,
            duration_ms: 0,
        };
    }
    unsafe {
        let state = match obs::obs_source_media_get_state(source.ptr()) {
            obs::obs_media_state_OBS_MEDIA_STATE_PLAYING => "playing",
            obs::obs_media_state_OBS_MEDIA_STATE_OPENING => "opening",
            obs::obs_media_state_OBS_MEDIA_STATE_BUFFERING => "buffering",
            obs::obs_media_state_OBS_MEDIA_STATE_PAUSED => "paused",
            obs::obs_media_state_OBS_MEDIA_STATE_STOPPED => "stopped",
            obs::obs_media_state_OBS_MEDIA_STATE_ENDED => "ended",
            obs::obs_media_state_OBS_MEDIA_STATE_ERROR => "error",
            _ => "none",
        };
        MediaDto {
            controllable,
            state,
            time_ms: obs::obs_source_media_get_time(source.ptr()).max(0),
            duration_ms: obs::obs_source_media_get_duration(source.ptr()).max(0),
        }
    }
}

/// 녹화 파일을 다시 인코딩하지 않고 mp4 로 옮겨 담는다. 새 파일의 경로를 돌려준다.
/// 길면 몇 초 걸리므로 엔진을 잠그지 않은 채로 부른다.
pub fn remux(path: &Path) -> anyhow::Result<PathBuf> {
    if !path.is_file() {
        bail!("파일을 찾지 못했습니다: {}", path.display());
    }
    let is_mp4 = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    if is_mp4 {
        bail!("이미 mp4 파일입니다.");
    }
    let target = path.with_extension("mp4");
    if target.exists() {
        bail!("같은 이름의 mp4 파일이 이미 있습니다: {}", target.display());
    }
    let text = |p: &Path| -> anyhow::Result<String> {
        Ok(p.to_str()
            .ok_or_else(|| anyhow!("경로를 글자로 바꿀 수 없습니다."))?
            .replace('\\', "/"))
    };
    let (input, output) = (text(path)?, text(&target)?);
    let ok = unsafe {
        let mut job: *mut c_void = ptr::null_mut();
        if !media_remux_job_create(&mut job, cs(&input).as_ptr(), cs(&output).as_ptr()) || job.is_null() {
            bail!("파일을 열지 못했습니다. 녹화가 끝난 파일인지 확인해 주세요.");
        }
        let ok = media_remux_job_process(job, None, ptr::null_mut());
        media_remux_job_destroy(job);
        ok
    };
    if !ok {
        let _ = std::fs::remove_file(&target);
        bail!("mp4 로 옮겨 담지 못했습니다.");
    }
    Ok(target)
}

/// 성능 수치를 재는 도구.
pub(crate) struct Usage {
    cpu: *mut c_void,
    cpu_value: f64,
    disk_gb: f64,
    measured: Option<Instant>,
    /// 남은 공간을 볼 폴더(녹화 폴더).
    dir: Option<String>,
}

impl Usage {
    pub fn start() -> Self {
        Self {
            cpu: unsafe { os_cpu_usage_info_start() },
            cpu_value: 0.0,
            disk_gb: 0.0,
            measured: None,
            dir: None,
        }
    }

    pub fn set_dir(&mut self, dir: &Path) {
        self.dir = dir.to_str().map(str::to_owned);
        self.measured = None;
    }

    pub fn fill(&mut self, stats: &mut Stats) {
        // CPU 사용률은 "지난번 물은 뒤로" 의 평균이라 너무 자주 물으면 값이 튄다.
        if self.measured.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            self.measured = Some(Instant::now());
            unsafe {
                if !self.cpu.is_null() {
                    self.cpu_value = os_cpu_usage_info_query(self.cpu);
                }
                if let Some(dir) = &self.dir {
                    self.disk_gb = os_get_free_disk_space(cs(dir).as_ptr()) as f64 / 1_073_741_824.0;
                }
            }
        }
        stats.cpu = (self.cpu_value * 10.0).round() / 10.0;
        stats.disk_free_gb = (self.disk_gb * 10.0).round() / 10.0;
        unsafe {
            stats.memory_mb = os_get_proc_resident_size() / 1_048_576;
            stats.frame_ms = (obs::obs_get_average_frame_time_ns() as f64 / 10_000.0).round() / 100.0;
            stats.lagged = obs::obs_get_lagged_frames();
            stats.rendered = obs::obs_get_total_frames();
            let video = obs::obs_get_video();
            if !video.is_null() {
                stats.skipped = obs::video_output_get_skipped_frames(video);
                stats.encoded = obs::video_output_get_total_frames(video);
            }
        }
    }

    /// libobs 를 내리기 전에 부른다.
    pub fn stop(&mut self) {
        if !self.cpu.is_null() {
            unsafe { os_cpu_usage_info_destroy(self.cpu) };
            self.cpu = ptr::null_mut();
        }
    }
}

impl Drop for Usage {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Engine {
    pub fn media_state(&self, uuid: &str) -> anyhow::Result<MediaDto> {
        Ok(media_dto(&source_by_uuid(uuid)?))
    }

    /// `action`: play, pause, restart, stop, seek(`value` 는 ms)
    pub fn media_action(&mut self, uuid: &str, action: &str, value: i64) -> anyhow::Result<MediaDto> {
        let source = source_by_uuid(uuid)?;
        if source.flags() & obs::OBS_SOURCE_CONTROLLABLE_MEDIA == 0 {
            bail!("재생을 조작할 수 없는 소스입니다.");
        }
        unsafe {
            match action {
                "play" => {
                    let state = obs::obs_source_media_get_state(source.ptr());
                    let finished = state == obs::obs_media_state_OBS_MEDIA_STATE_STOPPED
                        || state == obs::obs_media_state_OBS_MEDIA_STATE_ENDED
                        || state == obs::obs_media_state_OBS_MEDIA_STATE_NONE;
                    if finished {
                        obs::obs_source_media_restart(source.ptr());
                    } else {
                        obs::obs_source_media_play_pause(source.ptr(), false);
                    }
                }
                "pause" => obs::obs_source_media_play_pause(source.ptr(), true),
                "restart" => obs::obs_source_media_restart(source.ptr()),
                "stop" => obs::obs_source_media_stop(source.ptr()),
                // 재생 목록(VLC 소스)의 다음·이전 항목. 목록이 없는 소스는 아무 일도 하지 않는다.
                "next" => obs::obs_source_media_next(source.ptr()),
                "previous" => obs::obs_source_media_previous(source.ptr()),
                "seek" => {
                    let duration = obs::obs_source_media_get_duration(source.ptr()).max(0);
                    obs::obs_source_media_set_time(source.ptr(), value.clamp(0, duration));
                }
                _ => bail!("그런 재생 동작이 없습니다."),
            }
        }
        Ok(media_dto(&source))
    }

    /// 남은 디스크 공간을 볼 폴더를 정한다(녹화 폴더).
    pub fn set_stats_dir(&mut self, dir: &Path) {
        crate::frontend::set_record_dir(dir);
        self.usage.set_dir(dir);
    }

    /// 지금 미리보기에 보이는 방향(가로·세로)의 방송 화면을 PNG 로 저장한다.
    pub fn screenshot(&mut self, path: &Path) -> anyhow::Result<()> {
        let canvas = match (self.layout, &self.vertical) {
            (Layout::Vertical, Some(v)) => v.canvas,
            _ => ptr::null_mut(),
        };
        let (width, height) = self.canvas_size(if canvas.is_null() { Layout::Main } else { Layout::Vertical });
        let pixels = unsafe { grab(canvas, ptr::null_mut(), width, height) }?;
        write_png(path, width, height, &pixels)?;
        crate::frontend::screenshot_taken(path);
        Ok(())
    }

    /// 소스 하나(장면 포함)를 제 크기대로 찍어 PNG 로 저장한다.
    pub fn screenshot_source(&mut self, uuid: &str, path: &Path) -> anyhow::Result<()> {
        let source = Source::by_uuid(uuid).ok_or_else(|| anyhow!("그런 소스가 없습니다."))?;
        let (width, height) = unsafe { (obs::obs_source_get_width(source.ptr()), obs::obs_source_get_height(source.ptr())) };
        let pixels = unsafe { grab(ptr::null_mut(), source.ptr(), width, height) }?;
        write_png(path, width, height, &pixels)?;
        crate::frontend::screenshot_taken(path);
        Ok(())
    }
}

fn write_png(path: &Path, width: u32, height: u32, pixels: &[u8]) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("폴더를 만들지 못했습니다: {}", dir.display()))?;
    }
    let file = File::create(path).with_context(|| format!("파일을 만들지 못했습니다: {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().context("PNG 를 쓰지 못했습니다")?;
    writer.write_image_data(pixels).context("PNG 를 쓰지 못했습니다")?;
    writer.finish().context("PNG 를 쓰지 못했습니다")?;
    Ok(())
}

/// 화면 한 장을 RGBA 로 읽어 온다. `source` 가 있으면 그 소스를, 없으면 방송 화면을 찍는다
/// (`canvas` 가 null 이면 주 화면).
pub(crate) unsafe fn grab(
    canvas: *mut obs::obs_canvas_t,
    source: *mut obs::obs_source_t,
    width: u32,
    height: u32,
) -> anyhow::Result<Vec<u8>> {
    if width == 0 || height == 0 {
        bail!("화면 크기를 알 수 없습니다.");
    }
    obs::obs_enter_graphics();
    let render = obs::gs_texrender_create(obs::gs_color_format_GS_RGBA, obs::gs_zstencil_format_GS_ZS_NONE);
    let stage = obs::gs_stagesurface_create(width, height, obs::gs_color_format_GS_RGBA);
    let mut result = Err(anyhow!("화면을 읽지 못했습니다."));
    if !render.is_null() && !stage.is_null() && obs::gs_texrender_begin(render, width, height) {
        let black: crate::raw::V4 = crate::raw::V4([0.0, 0.0, 0.0, 1.0]);
        obs::gs_clear(obs::GS_CLEAR_COLOR, black.as_obs(), 0.0, 0);
        let (w, h) = if source.is_null() { (width, height) } else {
            (obs::obs_source_get_width(source), obs::obs_source_get_height(source))
        };
        obs::gs_ortho(0.0, w as f32, 0.0, h as f32, -100.0, 100.0);
        if !source.is_null() {
            // 화면에 나가 있지 않은 소스도 그려지게 "보이는 중"으로 잠깐 올린다.
            obs::obs_source_inc_showing(source);
            obs::obs_source_video_render(source);
            obs::obs_source_dec_showing(source);
        } else if canvas.is_null() {
            obs::obs_render_main_texture_src_color_only();
        } else {
            obs::obs_render_canvas_texture_src_color_only(canvas);
        }
        obs::gs_texrender_end(render);
        obs::gs_stage_texture(stage, obs::gs_texrender_get_texture(render));
        let mut data: *mut u8 = ptr::null_mut();
        let mut linesize = 0u32;
        if obs::gs_stagesurface_map(stage, &mut data, &mut linesize) && !data.is_null() {
            let row = width as usize * 4;
            let mut out = Vec::with_capacity(row * height as usize);
            for y in 0..height as usize {
                let line = std::slice::from_raw_parts(data.add(y * linesize as usize), row);
                out.extend_from_slice(line);
            }
            obs::gs_stagesurface_unmap(stage);
            // 방송 화면에는 비치는 곳이 없다.
            for px in out.chunks_exact_mut(4) {
                px[3] = 255;
            }
            result = Ok(out);
        }
    }
    if !stage.is_null() {
        obs::gs_stagesurface_destroy(stage);
    }
    if !render.is_null() {
        obs::gs_texrender_destroy(render);
    }
    obs::obs_leave_graphics();
    result
}
