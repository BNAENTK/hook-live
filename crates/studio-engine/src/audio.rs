//! 소리: 믹서에 보이는 소스, 음량, 음소거, 크기 표시.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail};
use serde::Serialize;

use crate::items::source_by_uuid;
use crate::raw::{obs, Data, Source};
use crate::{latest_input_id, unique_name, Engine};

/// 장면과 상관없이 늘 켜져 있는 소리 장치 자리. OBS 와 같은 번호를 쓴다.
pub(crate) const DESKTOP_CHANNELS: [u32; 2] = [1, 2];
pub(crate) const MIC_CHANNELS: [u32; 4] = [3, 4, 5, 6];

const FORCE_MONO: u32 = obs::OBS_SOURCE_FLAG_FORCE_MONO as u32;

/// 슬라이더의 맨 아래. 이 값 이하는 소리가 나지 않는 것으로 본다.
const SILENT_DB: f32 = -60.0;

#[derive(Serialize)]
pub struct AudioDto {
    pub uuid: String,
    pub name: String,
    pub kind: String,
    pub db: f32,
    pub muted: bool,
    pub active: bool,
    pub sync_ms: i64,
    /// 0: 끔, 1: 나만 듣기, 2: 듣기 + 방송
    pub monitoring: i32,
    /// 늘 켜져 있는 장치면 그 자리 번호.
    pub global: Option<u32>,
    /// 좌우 균형. 0 은 왼쪽, 0.5 는 가운데, 1 은 오른쪽.
    pub balance: f32,
    /// 좌우를 하나로 합쳐 내보낼지.
    pub mono: bool,
    /// 이 소리가 들어가는 트랙(비트 0 = 트랙 1 … 비트 5 = 트랙 6).
    pub tracks: u32,
    /// 눌러서 말하기. 켜면 정해 둔 키를 누르는 동안만 소리가 나간다.
    pub ptt: bool,
}

/// 눌러서 말하기를 켠 소스의 숨은 설정에 적어 두는 이름.
const PTT_KEY: &str = "hook_ptt";
const TRACK_MASK: u32 = (1 << obs::MAX_AUDIO_MIXES) - 1;

/// 소스별 소리 크기(dB). 소리 스레드가 쓰고 화면이 읽는다.
#[derive(Default)]
pub struct Levels {
    map: Mutex<HashMap<String, Arc<AtomicU32>>>,
}

impl Levels {
    /// 마지막으로 읽은 뒤의 최댓값을 돌려주고 비운다. 소리가 없으면 -100.
    pub fn read(&self) -> HashMap<String, f32> {
        let map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.iter()
            .map(|(uuid, cell)| {
                let db = f32::from_bits(cell.swap(f32::NEG_INFINITY.to_bits(), Ordering::SeqCst));
                (uuid.clone(), if db.is_finite() { db.max(-100.0) } else { -100.0 })
            })
            .collect()
    }
}

unsafe extern "C" fn on_levels(
    param: *mut c_void,
    _magnitude: *const f32,
    peak: *const f32,
    _input_peak: *const f32,
) {
    let cell = &*(param as *const AtomicU32);
    let mut top = f32::NEG_INFINITY;
    for ch in 0..obs::MAX_AUDIO_CHANNELS as usize {
        let value = *peak.add(ch);
        if value.is_finite() && value > top {
            top = value;
        }
    }
    let _ = cell.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |old| {
        (top > f32::from_bits(old)).then(|| top.to_bits())
    });
}

/// 소스 하나에 붙인 크기 측정기.
pub(crate) struct Meter {
    meter: *mut obs::obs_volmeter_t,
    level: Arc<AtomicU32>,
}

impl Meter {
    fn new(source: &Source) -> Option<Self> {
        unsafe {
            let meter = obs::obs_volmeter_create(obs::obs_fader_type_OBS_FADER_LOG);
            if meter.is_null() {
                return None;
            }
            let level = Arc::new(AtomicU32::new(f32::NEG_INFINITY.to_bits()));
            obs::obs_volmeter_add_callback(
                meter,
                Some(on_levels),
                Arc::as_ptr(&level) as *mut c_void,
            );
            if !obs::obs_volmeter_attach_source(meter, source.ptr()) {
                obs::obs_volmeter_remove_callback(
                    meter,
                    Some(on_levels),
                    Arc::as_ptr(&level) as *mut c_void,
                );
                obs::obs_volmeter_destroy(meter);
                return None;
            }
            Some(Self { meter, level })
        }
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        unsafe {
            obs::obs_volmeter_remove_callback(
                self.meter,
                Some(on_levels),
                Arc::as_ptr(&self.level) as *mut c_void,
            );
            obs::obs_volmeter_destroy(self.meter);
        }
    }
}

unsafe extern "C" fn collect_source(param: *mut c_void, source: *mut obs::obs_source_t) -> bool {
    if let Some(source) = Source::from_borrowed(source) {
        (*(param as *mut Vec<Source>)).push(source);
    }
    true
}

/// 저장 목록에 있는 입력 소스 전부.
pub(crate) fn all_inputs() -> Vec<Source> {
    let mut out: Vec<Source> = Vec::new();
    unsafe {
        obs::obs_enum_sources(Some(collect_source), &mut out as *mut Vec<_> as *mut c_void);
    }
    out
}

pub(crate) fn channel_source(channel: u32) -> Option<Source> {
    unsafe { Source::from_owned(obs::obs_get_output_source(channel)) }
}

impl Engine {
    /// 믹서에 보일 소스들. 측정기도 여기서 맞춰 붙이고 뗀다.
    pub(crate) fn audio(&mut self) -> Vec<AudioDto> {
        let globals: Vec<(u32, Source)> = DESKTOP_CHANNELS
            .iter()
            .chain(MIC_CHANNELS.iter())
            .filter_map(|&ch| Some((ch, channel_source(ch)?)))
            .collect();
        let sources: Vec<Source> = all_inputs()
            .into_iter()
            .filter(|s| s.has_audio() && unsafe { obs::obs_source_audio_active(s.ptr()) })
            .collect();

        let mut list: Vec<AudioDto> = sources
            .iter()
            .map(|s| {
                let mul = unsafe { obs::obs_source_get_volume(s.ptr()) };
                let db = if mul <= 0.0 {
                    SILENT_DB
                } else {
                    unsafe { obs::obs_mul_to_db(mul) }.clamp(SILENT_DB, 0.0)
                };
                AudioDto {
                    uuid: s.uuid(),
                    name: s.name(),
                    kind: s.kind(),
                    db,
                    muted: unsafe { obs::obs_source_muted(s.ptr()) },
                    active: unsafe { obs::obs_source_active(s.ptr()) },
                    sync_ms: unsafe { obs::obs_source_get_sync_offset(s.ptr()) } / 1_000_000,
                    monitoring: unsafe { obs::obs_source_get_monitoring_type(s.ptr()) },
                    global: globals
                        .iter()
                        .find(|(_, g)| g.ptr() == s.ptr())
                        .map(|(ch, _)| *ch),
                    balance: unsafe { obs::obs_source_get_balance_value(s.ptr()) },
                    mono: unsafe { obs::obs_source_get_flags(s.ptr()) } & FORCE_MONO != 0,
                    tracks: unsafe { obs::obs_source_get_audio_mixers(s.ptr()) } & TRACK_MASK,
                    ptt: s.private_settings().get_bool(PTT_KEY),
                }
            })
            .collect();
        // 늘 켜져 있는 장치를 앞에 둔다.
        list.sort_by_key(|a| a.global.unwrap_or(u32::MAX));

        self.meters.retain(|uuid, _| list.iter().any(|a| &a.uuid == uuid));
        for source in &sources {
            let uuid = source.uuid();
            if !self.meters.contains_key(&uuid) {
                if let Some(meter) = Meter::new(source) {
                    self.meters.insert(uuid, meter);
                }
            }
        }
        let mut map = self.levels.map.lock().unwrap_or_else(|e| e.into_inner());
        map.clear();
        for (uuid, meter) in &self.meters {
            map.insert(uuid.clone(), meter.level.clone());
        }
        list
    }

    pub(crate) fn clear_meters(&mut self) {
        self.meters.clear();
        self.levels
            .map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn set_volume(&mut self, uuid: &str, db: f32) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        let mul = if db <= SILENT_DB {
            0.0
        } else {
            unsafe { obs::obs_db_to_mul(db.min(0.0)) }
        };
        unsafe { obs::obs_source_set_volume(source.ptr(), mul) };
        Ok(())
    }

    pub fn set_muted(&mut self, uuid: &str, muted: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        unsafe { obs::obs_source_set_muted(source.ptr(), muted) };
        Ok(())
    }

    pub fn set_monitoring(&mut self, uuid: &str, mode: i32) -> anyhow::Result<()> {
        if !(0..=2).contains(&mode) {
            bail!("듣기 방식 값이 잘못되었습니다.");
        }
        let source = source_by_uuid(uuid)?;
        unsafe { obs::obs_source_set_monitoring_type(source.ptr(), mode) };
        Ok(())
    }

    pub fn set_audio_sync(&mut self, uuid: &str, ms: i64) -> anyhow::Result<()> {
        if !(-950..=20000).contains(&ms) {
            bail!("오디오 보정은 -950~20000 ms 사이로 입력하세요.");
        }
        let source = source_by_uuid(uuid)?;
        if !source.has_audio() { bail!("소리 없는 소스입니다."); }
        unsafe { obs::obs_source_set_sync_offset(source.ptr(), ms * 1_000_000) };
        Ok(())
    }

    /// 좌우 균형을 정한다. 0 은 왼쪽, 0.5 는 가운데, 1 은 오른쪽.
    pub fn set_balance(&mut self, uuid: &str, value: f32) -> anyhow::Result<()> {
        if !value.is_finite() {
            bail!("균형 값이 잘못되었습니다.");
        }
        let source = source_by_uuid(uuid)?;
        unsafe { obs::obs_source_set_balance_value(source.ptr(), value.clamp(0.0, 1.0)) };
        Ok(())
    }

    /// 좌우를 하나로 합쳐 양쪽에 똑같이 내보낸다(한쪽만 들리는 마이크에 쓴다).
    pub fn set_mono(&mut self, uuid: &str, on: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        unsafe {
            let flags = obs::obs_source_get_flags(source.ptr());
            let flags = if on { flags | FORCE_MONO } else { flags & !FORCE_MONO };
            obs::obs_source_set_flags(source.ptr(), flags);
        }
        Ok(())
    }

    /// 이 소리를 넣을 트랙을 정한다(비트 0 = 트랙 1). 녹화에서 트랙을 나눠 담을 때 쓴다.
    pub fn set_tracks(&mut self, uuid: &str, mask: u32) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        if !source.has_audio() {
            bail!("소리 없는 소스입니다.");
        }
        unsafe { obs::obs_source_set_audio_mixers(source.ptr(), mask & TRACK_MASK) };
        Ok(())
    }

    /// 눌러서 말하기를 켜거나 끈다. 켜면 바로 소리를 막아 두고, 키를 누르는 동안만 푼다.
    pub fn set_push_to_talk(&mut self, uuid: &str, on: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        if !source.has_audio() {
            bail!("소리 없는 소스입니다.");
        }
        source.private_settings().set_bool(PTT_KEY, on);
        unsafe { obs::obs_source_set_muted(source.ptr(), on) };
        Ok(())
    }

    /// 눌러서 말하기 키를 눌렀거나 뗐다. 그 기능을 켠 소스가 하나라도 있었으면 `true`.
    pub fn push_to_talk(&mut self, pressed: bool) -> bool {
        let mut any = false;
        for source in all_inputs() {
            if source.has_audio() && source.private_settings().get_bool(PTT_KEY) {
                unsafe { obs::obs_source_set_muted(source.ptr(), !pressed) };
                any = true;
            }
        }
        any
    }

    /// 늘 켜져 있는 소리 장치를 하나 더한다. `mic` 이면 마이크, 아니면 스피커로 나오는 소리.
    /// 만든 소스의 uuid 를 돌려준다.
    pub fn add_audio_device(&mut self, mic: bool) -> anyhow::Result<String> {
        let (channels, kind, name): (&[u32], _, _) = if mic {
            (&MIC_CHANNELS, "wasapi_input_capture", "마이크")
        } else {
            (&DESKTOP_CHANNELS, "wasapi_output_capture", "데스크톱 소리")
        };
        let channel = channels
            .iter()
            .copied()
            .find(|&ch| channel_source(ch).is_none())
            .ok_or_else(|| anyhow!("{name} 자리가 다 찼습니다. 안 쓰는 것을 먼저 지워 주세요."))?;
        let id = latest_input_id(kind).ok_or_else(|| anyhow!("소리 장치를 쓸 수 없습니다."))?;
        let settings = Data::new();
        settings.set_str("device_id", "default");
        let source = Source::create(&id, &unique_name(name), Some(&settings))
            .ok_or_else(|| anyhow!("소리 장치를 만들지 못했습니다."))?;
        unsafe { obs::obs_set_output_source(channel, source.ptr()) };
        Ok(source.uuid())
    }

    pub fn remove_audio_device(&mut self, uuid: &str) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        let channel = DESKTOP_CHANNELS
            .iter()
            .chain(MIC_CHANNELS.iter())
            .copied()
            .find(|&ch| channel_source(ch).is_some_and(|s| s.ptr() == source.ptr()))
            .ok_or_else(|| anyhow!("장면에 들어 있는 소스는 소스 목록에서 지워 주세요."))?;
        self.meters.remove(uuid);
        unsafe { obs::obs_set_output_source(channel, ptr::null_mut()) };
        source.remove();
        Ok(())
    }
}
