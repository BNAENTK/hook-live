//! 통계 창에 보일 수치: 출력마다의 상태·누락 프레임·전송량과, "초기화" 뒤로 센 프레임 수.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use serde::Serialize;

use crate::raw::obs;
use crate::Engine;

/// 출력 하나(송출 대상 하나, 녹화, 다시보기)의 수치.
#[derive(Serialize, Clone)]
pub struct OutputStat {
    /// stream, record, replay
    pub kind: &'static str,
    pub name: String,
    /// active(보내는 중), reconnecting(다시 연결하는 중)
    pub status: &'static str,
    /// 네트워크가 느려 버린 프레임과 보낸 프레임 전체("초기화" 뒤로 센 값).
    pub dropped: i64,
    pub frames: i64,
    /// 지금까지 내보낸 양(MB).
    pub megabytes: f64,
    pub kbps: u32,
}

/// 통계 창 전체.
#[derive(Serialize, Clone)]
pub struct StatsDetail {
    pub fps: f64,
    pub cpu: f64,
    pub memory_mb: u64,
    pub disk_free_gb: f64,
    /// 지금 속도로 녹화하면 디스크가 찰 때까지 남은 시간(분). 녹화 중이 아니면 없다.
    pub disk_full_minutes: Option<u64>,
    pub frame_ms: f64,
    /// 제때 그리지 못한 프레임과 그린 프레임 전체("초기화" 뒤로 센 값).
    pub lagged: u32,
    pub rendered: u32,
    /// 인코더가 밀려 건너뛴 프레임과 넘긴 프레임 전체("초기화" 뒤로 센 값).
    pub skipped: u32,
    pub encoded: u32,
    pub outputs: Vec<OutputStat>,
}

/// 출력 하나의 지난번 값. 속도를 재고 "초기화" 기준을 잡는 데 쓴다.
struct Track {
    last_bytes: u64,
    last_at: Instant,
    kbps: f64,
    base_frames: i64,
    base_dropped: i64,
}

#[derive(Default)]
struct Base {
    rendered: u32,
    lagged: u32,
    encoded: u32,
    skipped: u32,
    /// 출력 포인터 값 → 지난번 값.
    outputs: HashMap<usize, Track>,
    /// 다음에 물을 때 기준을 지금 값으로 다시 잡을지.
    reset: bool,
}

static BASE: Mutex<Option<Base>> = Mutex::new(None);

impl Engine {
    /// 통계 창에 보일 수치를 모은다.
    pub fn stats_detail(&mut self) -> StatsDetail {
        let live = self.outputs.live_states();
        let mut stats = self.outputs.stats(&live);
        self.usage.fill(&mut stats);
        let outputs = self.outputs.stat_outputs();

        let mut guard = BASE.lock().unwrap_or_else(|e| e.into_inner());
        let base = guard.get_or_insert_with(Base::default);
        let reset = std::mem::take(&mut base.reset);
        if reset {
            base.rendered = stats.rendered;
            base.lagged = stats.lagged;
            base.encoded = stats.encoded;
            base.skipped = stats.skipped;
        }
        // libobs 가 영상을 다시 켜면 수가 0 부터 다시 오른다. 기준이 더 크면 버린다.
        if stats.rendered < base.rendered || stats.encoded < base.encoded {
            base.rendered = 0;
            base.lagged = 0;
            base.encoded = 0;
            base.skipped = 0;
        }

        let now = Instant::now();
        base.outputs.retain(|key, _| outputs.iter().any(|(_, _, out, _)| *out as usize == *key));
        let mut record_kbps = 0.0;
        let list: Vec<OutputStat> = outputs
            .into_iter()
            .map(|(kind, name, out, reconnecting)| {
                let (bytes, frames, dropped) = unsafe {
                    (
                        obs::obs_output_get_total_bytes(out),
                        obs::obs_output_get_total_frames(out) as i64,
                        obs::obs_output_get_frames_dropped(out) as i64,
                    )
                };
                let track = base.outputs.entry(out as usize).or_insert(Track {
                    last_bytes: bytes,
                    last_at: now,
                    kbps: 0.0,
                    base_frames: 0,
                    base_dropped: 0,
                });
                if reset {
                    track.base_frames = frames;
                    track.base_dropped = dropped;
                }
                let secs = now.duration_since(track.last_at).as_secs_f64();
                if secs >= 1.0 {
                    track.kbps = bytes.saturating_sub(track.last_bytes) as f64 * 8.0 / 1000.0 / secs;
                    track.last_bytes = bytes;
                    track.last_at = now;
                }
                if kind == "record" {
                    record_kbps += track.kbps;
                }
                OutputStat {
                    kind,
                    name,
                    status: if reconnecting { "reconnecting" } else { "active" },
                    dropped: (dropped - track.base_dropped).max(0),
                    frames: (frames - track.base_frames).max(0),
                    megabytes: (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0,
                    kbps: track.kbps.round() as u32,
                }
            })
            .collect();

        let disk_full_minutes = (record_kbps > 1.0 && stats.disk_free_gb > 0.0).then(|| {
            let bytes_per_sec = record_kbps * 1000.0 / 8.0;
            (stats.disk_free_gb * 1_073_741_824.0 / bytes_per_sec / 60.0) as u64
        });
        StatsDetail {
            fps: stats.fps,
            cpu: stats.cpu,
            memory_mb: stats.memory_mb,
            disk_free_gb: stats.disk_free_gb,
            disk_full_minutes,
            frame_ms: stats.frame_ms,
            lagged: stats.lagged.saturating_sub(base.lagged),
            rendered: stats.rendered.saturating_sub(base.rendered),
            skipped: stats.skipped.saturating_sub(base.skipped),
            encoded: stats.encoded.saturating_sub(base.encoded),
            outputs: list,
        }
    }

    /// 통계 창의 "초기화": 프레임 수를 지금부터 다시 센다.
    pub fn reset_stats(&mut self) {
        let mut guard = BASE.lock().unwrap_or_else(|e| e.into_inner());
        guard.get_or_insert_with(Base::default).reset = true;
    }
}
