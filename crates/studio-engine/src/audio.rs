//! 소리: 믹서에 보이는 소스, 음량, 음소거, 크기 표시, 눌러서 말하기, 듣기 장치.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail};
use serde::Serialize;

use crate::items::source_by_uuid;
use crate::raw::{cs, obs, st, Data, Source};
use crate::{latest_input_id, unique_name, Engine};

/// 장면과 상관없이 늘 켜져 있는 소리 장치 자리. OBS 와 같은 번호를 쓴다.
pub(crate) const DESKTOP_CHANNELS: [u32; 2] = [1, 2];
pub(crate) const MIC_CHANNELS: [u32; 4] = [3, 4, 5, 6];

const FORCE_MONO: u32 = obs::OBS_SOURCE_FLAG_FORCE_MONO as u32;

/// 슬라이더의 맨 아래. 이 값 이하는 소리가 나지 않는 것으로 본다.
const SILENT_DB: f32 = -60.0;

/// 음량을 키울 수 있는 한도. OBS 의 고급 오디오 속성과 같이 +26dB(약 20배)까지다.
const MAX_DB: f32 = 26.0;

/// 소리 채널 수의 한도(libobs 는 8).
const CHANNELS: usize = obs::MAX_AUDIO_CHANNELS as usize;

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
    /// 믹서에서 숨겼는지. 숨겨도 소리는 그대로 나가고, 고급 오디오 속성에는 계속 보인다.
    pub hidden: bool,
    /// 음량 잠금. 믹서의 슬라이더를 실수로 건드리지 않게 한다.
    pub locked: bool,
    /// 믹서에 고정했는지. 고정하면 장면에 없어도(비활성) 늘 보이고 앞쪽에 놓인다(OBS 32 의 "고정").
    pub pinned: bool,
    /// 눌러서 말하기. 켜면 정해 둔 키를 누르는 동안만 소리가 나간다.
    pub ptt: bool,
    /// 키를 뗀 뒤에도 소리를 내보내는 시간(ms).
    pub ptt_delay: u64,
    /// 이 소스만의 눌러서 말하기 키. 비어 있으면 설정의 공용 키를 쓴다.
    pub ptt_key: String,
    /// 눌러서 음소거. 켜면 정해 둔 키를 누르는 동안만 소리가 막힌다.
    pub ptm: bool,
    pub ptm_delay: u64,
    pub ptm_key: String,
}

/// 예전 판이 눌러서 말하기를 켠 소스의 숨은 설정에 적어 두던 이름. 이제는 libobs 의 기능을 쓰고,
/// 이 표시가 남아 있는 소스는 처음 볼 때 옮겨 적는다.
const OLD_PTT: &str = "hook_ptt";
/// 소스마다 따로 정한 키(예: "Ctrl+F13")를 숨은 설정에 적어 두는 이름.
const PTT_KEY: &str = "hook_ptt_key";
const PTM_KEY: &str = "hook_ptm_key";
/// OBS 가 쓰는 숨은 설정 이름. OBS 의 장면 모음과 서로 통한다.
const MIXER_HIDDEN: &str = "mixer_hidden";
const VOLUME_LOCKED: &str = "volume_locked";
const MIXER_PINNED: &str = "mixer_pinned";
const TRACK_MASK: u32 = (1 << obs::MAX_AUDIO_MIXES) - 1;

/// 소리가 없을 때의 값.
const QUIET: u32 = f32::NEG_INFINITY.to_bits();

/// 소스 하나의 크기 값. 소리 스레드가 쓰고 화면이 읽는다.
pub(crate) struct Cell {
    /// 전 채널 가운데 가장 큰 피크. 옛 `levels` 명령이 읽는다.
    top: AtomicU32,
    peak: [AtomicU32; CHANNELS],
    magnitude: [AtomicU32; CHANNELS],
    input: [AtomicU32; CHANNELS],
    /// 이 소스의 채널 수(모노 1, 스테레오 2 …).
    channels: AtomicU32,
}

impl Cell {
    fn new() -> Self {
        let row = || std::array::from_fn(|_| AtomicU32::new(QUIET));
        Self {
            top: AtomicU32::new(QUIET),
            peak: row(),
            magnitude: row(),
            input: row(),
            channels: AtomicU32::new(2),
        }
    }
}

/// 값이 더 크면 바꿔 적는다.
fn raise(cell: &AtomicU32, value: f32) {
    if !value.is_finite() {
        return;
    }
    let _ = cell.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |old| {
        (value > f32::from_bits(old)).then(|| value.to_bits())
    });
}

/// 읽고 비운다. 소리가 없으면 -100.
fn take(cell: &AtomicU32) -> f32 {
    let db = f32::from_bits(cell.swap(QUIET, Ordering::SeqCst));
    if db.is_finite() {
        db.max(-100.0)
    } else {
        -100.0
    }
}

/// 채널별 크기(dB). 마지막으로 읽은 뒤의 최댓값이다.
#[derive(Serialize)]
pub struct MeterDto {
    /// 피크(가장 큰 순간 값).
    pub peak: Vec<f32>,
    /// 크기(평균, VU).
    pub magnitude: Vec<f32>,
    /// 음량 조절과 필터를 거치기 전의 입력 피크.
    pub input: Vec<f32>,
}

/// 소스별 소리 크기(dB). 소리 스레드가 쓰고 화면이 읽는다.
#[derive(Default)]
pub struct Levels {
    map: Mutex<HashMap<String, Arc<Cell>>>,
}

impl Levels {
    /// 마지막으로 읽은 뒤의 최댓값을 돌려주고 비운다. 소리가 없으면 -100.
    pub fn read(&self) -> HashMap<String, f32> {
        let map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.iter().map(|(uuid, cell)| (uuid.clone(), take(&cell.top))).collect()
    }

    /// 채널별 피크·크기·입력 피크. 읽은 값은 비운다.
    pub fn read_channels(&self) -> HashMap<String, MeterDto> {
        let map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.iter()
            .map(|(uuid, cell)| {
                let n = (cell.channels.load(Ordering::Relaxed) as usize).clamp(1, CHANNELS);
                let row = |cells: &[AtomicU32; CHANNELS]| -> Vec<f32> { cells[..n].iter().map(take).collect() };
                // 읽지 않는 채널도 비워 둔다. 채널 수가 늘었을 때 묵은 값이 튀어나오지 않게 한다.
                for ch in n..CHANNELS {
                    cell.peak[ch].store(QUIET, Ordering::Relaxed);
                    cell.magnitude[ch].store(QUIET, Ordering::Relaxed);
                    cell.input[ch].store(QUIET, Ordering::Relaxed);
                }
                let dto = MeterDto {
                    peak: row(&cell.peak),
                    magnitude: row(&cell.magnitude),
                    input: row(&cell.input),
                };
                (uuid.clone(), dto)
            })
            .collect()
    }
}

/// 소리 스레드에서 불린다. 엔진 잠금을 잡지 않고 원자 값에만 적는다.
unsafe extern "C" fn on_levels(
    param: *mut c_void,
    magnitude: *const f32,
    peak: *const f32,
    input_peak: *const f32,
) {
    let cell = &*(param as *const Cell);
    for ch in 0..CHANNELS {
        let value = *peak.add(ch);
        raise(&cell.top, value);
        raise(&cell.peak[ch], value);
        raise(&cell.magnitude[ch], *magnitude.add(ch));
        raise(&cell.input[ch], *input_peak.add(ch));
    }
}

/// 피크를 트루 피크(샘플 사이까지 따진 값)로 잴지. 끄면 샘플 피크다.
static TRUE_PEAK: AtomicBool = AtomicBool::new(false);

fn peak_type() -> obs::obs_peak_meter_type {
    if TRUE_PEAK.load(Ordering::Relaxed) {
        obs::obs_peak_meter_type_TRUE_PEAK_METER
    } else {
        obs::obs_peak_meter_type_SAMPLE_PEAK_METER
    }
}

/// 소스 하나에 붙인 크기 측정기.
pub(crate) struct Meter {
    meter: *mut obs::obs_volmeter_t,
    level: Arc<Cell>,
}

impl Meter {
    fn new(source: &Source) -> Option<Self> {
        unsafe {
            let meter = obs::obs_volmeter_create(obs::obs_fader_type_OBS_FADER_LOG);
            if meter.is_null() {
                return None;
            }
            obs::obs_volmeter_set_peak_meter_type(meter, peak_type());
            let level = Arc::new(Cell::new());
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

// ── 눌러서 말하기·눌러서 음소거 ───────────────────────────────────────

/// 누르고 있는 동안만 먹는 키 하나. 프로그램이 키보드를 살피다가 눌리거나 떼이면
/// [`Engine::hold_key`] 를 부른다.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HoldKey {
    pub uuid: String,
    /// true 면 눌러서 말하기, false 면 눌러서 음소거.
    pub talk: bool,
    /// 이 소스만의 키. 비어 있으면 설정의 공용 눌러서 말하기 키를 쓴다(눌러서 말하기만).
    pub combo: String,
}

/// 지금 살펴야 할 키 목록. 엔진 잠금 없이 읽도록 따로 둔다.
static HOLD_KEYS: Mutex<Vec<HoldKey>> = Mutex::new(Vec::new());
/// 목록이 바뀔 때마다 오르는 번호. 읽는 쪽은 번호가 달라졌을 때만 목록을 다시 가져간다.
static HOLD_REV: AtomicU64 = AtomicU64::new(0);

/// 키 목록이 바뀐 횟수.
pub fn hold_keys_rev() -> u64 {
    HOLD_REV.load(Ordering::Relaxed)
}

/// 살펴야 할 키 목록.
pub fn hold_keys() -> Vec<HoldKey> {
    HOLD_KEYS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn publish_hold_keys(list: Vec<HoldKey>) {
    let mut now = HOLD_KEYS.lock().unwrap_or_else(|e| e.into_inner());
    if *now != list {
        *now = list;
        HOLD_REV.fetch_add(1, Ordering::Relaxed);
    }
}

/// libobs 가 소리 소스마다 만들어 두는 단축키 이름.
const TALK_HOTKEY: &CStr = c"libobs.push-to-talk";
const MUTE_HOTKEY: &CStr = c"libobs.push-to-mute";

struct FindHotkey {
    source: *mut obs::obs_source_t,
    name: &'static CStr,
    id: Option<obs::obs_hotkey_id>,
}

unsafe extern "C" fn find_hotkey(data: *mut c_void, id: obs::obs_hotkey_id, key: *mut obs::obs_hotkey_t) -> bool {
    let find = &mut *(data as *mut FindHotkey);
    if obs::obs_hotkey_get_registerer_type(key) != obs::obs_hotkey_registerer_type_OBS_HOTKEY_REGISTERER_SOURCE {
        return true;
    }
    // 소스가 등록한 단축키는 그 소스의 약한 참조를 주인으로 적어 둔다.
    let weak = obs::obs_hotkey_get_registerer(key) as *mut obs::obs_weak_source_t;
    if weak.is_null() || !obs::obs_weak_source_references_source(weak, find.source) {
        return true;
    }
    let name = obs::obs_hotkey_get_name(key);
    if !name.is_null() && CStr::from_ptr(name) == find.name {
        find.id = Some(id);
        return false;
    }
    true
}

/// 소스의 눌러서 말하기(또는 눌러서 음소거)를 누르거나 뗀다.
///
/// libobs 는 이 기능을 소스마다 딸린 단축키로만 받는다. 키 묶음을 libobs 에 등록하지 않고
/// (키보드는 프로그램이 직접 살핀다) 그 단축키의 일을 바로 불러 준다. 지연 시간은 libobs 가 센다.
fn press_hold(source: &Source, talk: bool, pressed: bool) -> bool {
    let mut find = FindHotkey {
        source: source.ptr(),
        name: if talk { TALK_HOTKEY } else { MUTE_HOTKEY },
        id: None,
    };
    unsafe {
        obs::obs_enum_hotkeys(Some(find_hotkey), &mut find as *mut FindHotkey as *mut c_void);
        match find.id {
            Some(id) => {
                obs::obs_hotkey_trigger_routed_callback(id, pressed);
                true
            }
            None => false,
        }
    }
}

struct DeviceList(Vec<AudioDeviceDto>);

unsafe extern "C" fn collect_device(data: *mut c_void, name: *const c_char, id: *const c_char) -> bool {
    let list = &mut *(data as *mut DeviceList);
    list.0.push(AudioDeviceDto { id: st(id), name: st(name) });
    true
}

/// 소리를 내보낼 수 있는 장치 하나.
#[derive(Serialize, Clone)]
pub struct AudioDeviceDto {
    pub id: String,
    pub name: String,
}

fn volume_db(source: &Source) -> f32 {
    let mul = unsafe { obs::obs_source_get_volume(source.ptr()) };
    if mul <= 0.0 {
        SILENT_DB
    } else {
        unsafe { obs::obs_mul_to_db(mul) }.clamp(SILENT_DB, MAX_DB)
    }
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

        let mut keys: Vec<HoldKey> = Vec::new();
        let mut list: Vec<AudioDto> = sources
            .iter()
            .map(|s| {
                let private = s.private_settings();
                if private.get_bool(OLD_PTT) {
                    // 예전 판은 음소거로 눌러서 말하기를 흉내 냈다. libobs 의 기능으로 옮기고,
                    // 그때 걸어 둔 음소거는 푼다.
                    private.erase(OLD_PTT);
                    unsafe {
                        obs::obs_source_enable_push_to_talk(s.ptr(), true);
                        obs::obs_source_set_muted(s.ptr(), false);
                    }
                }
                let uuid = s.uuid();
                let (ptt, ptm) = unsafe {
                    (obs::obs_source_push_to_talk_enabled(s.ptr()), obs::obs_source_push_to_mute_enabled(s.ptr()))
                };
                let (ptt_key, ptm_key) = (private.get_str(PTT_KEY), private.get_str(PTM_KEY));
                if ptt {
                    keys.push(HoldKey { uuid: uuid.clone(), talk: true, combo: ptt_key.clone() });
                }
                if ptm && !ptm_key.is_empty() {
                    keys.push(HoldKey { uuid: uuid.clone(), talk: false, combo: ptm_key.clone() });
                }
                AudioDto {
                    uuid,
                    name: s.name(),
                    kind: s.kind(),
                    db: volume_db(s),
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
                    hidden: private.get_bool(MIXER_HIDDEN),
                    locked: private.get_bool(VOLUME_LOCKED),
                    pinned: private.get_bool(MIXER_PINNED),
                    ptt,
                    ptt_delay: unsafe { obs::obs_source_get_push_to_talk_delay(s.ptr()) },
                    ptt_key,
                    ptm,
                    ptm_delay: unsafe { obs::obs_source_get_push_to_mute_delay(s.ptr()) },
                    ptm_key,
                }
            })
            .collect();
        publish_hold_keys(keys);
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
            let channels = unsafe { obs::obs_volmeter_get_nr_channels(meter.meter) };
            meter.level.channels.store(channels.clamp(1, CHANNELS as i32) as u32, Ordering::Relaxed);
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
        publish_hold_keys(Vec::new());
    }

    /// 음량을 dB 로 정한다. -60 이하는 소리 없음, 0 을 넘으면 증폭이고 +26 까지다.
    pub fn set_volume(&mut self, uuid: &str, db: f32) -> anyhow::Result<()> {
        if !db.is_finite() {
            bail!("음량 값이 잘못되었습니다.");
        }
        let source = source_by_uuid(uuid)?;
        let mul = if db <= SILENT_DB {
            0.0
        } else {
            unsafe { obs::obs_db_to_mul(db.min(MAX_DB)) }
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

    /// 믹서에서 숨기거나 다시 보인다. 소리는 그대로 나간다.
    pub fn set_mixer_hidden(&mut self, uuid: &str, hidden: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        source.private_settings().set_bool(MIXER_HIDDEN, hidden);
        Ok(())
    }

    /// 믹서에서 숨긴 소스를 모두 다시 보인다.
    pub fn show_all_in_mixer(&mut self) {
        for source in all_inputs() {
            if source.has_audio() {
                let private = source.private_settings();
                if private.get_bool(MIXER_HIDDEN) {
                    private.set_bool(MIXER_HIDDEN, false);
                }
            }
        }
    }

    /// 믹서에 고정하거나 푼다. 고정하면 숨김도 푼다(OBS 와 같다).
    pub fn set_mixer_pinned(&mut self, uuid: &str, pinned: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        let private = source.private_settings();
        private.set_bool(MIXER_PINNED, pinned);
        if pinned {
            private.set_bool(MIXER_HIDDEN, false);
        }
        Ok(())
    }

    /// 믹서의 음량 슬라이더를 잠그거나 푼다.
    pub fn set_volume_locked(&mut self, uuid: &str, locked: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        source.private_settings().set_bool(VOLUME_LOCKED, locked);
        Ok(())
    }

    /// 눌러서 말하기를 켜거나 끈다. 켜면 키를 누르는 동안만 소리가 나간다.
    pub fn set_push_to_talk(&mut self, uuid: &str, on: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        if !source.has_audio() {
            bail!("소리 없는 소스입니다.");
        }
        unsafe { obs::obs_source_enable_push_to_talk(source.ptr(), on) };
        Ok(())
    }

    /// 눌러서 말하기(`talk`) 또는 눌러서 음소거를 소스 하나에 정한다: 켤지, 키를 뗀 뒤 이어지는
    /// 시간(ms), 이 소스만의 키. 키가 비어 있으면 눌러서 말하기는 설정의 공용 키를 쓰고,
    /// 눌러서 음소거는 키가 없으니 먹지 않는다.
    pub fn set_hold(&mut self, uuid: &str, talk: bool, on: bool, delay_ms: u64, key: &str) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        if !source.has_audio() {
            bail!("소리 없는 소스입니다.");
        }
        let delay = delay_ms.min(60_000);
        let private = source.private_settings();
        unsafe {
            if talk {
                obs::obs_source_enable_push_to_talk(source.ptr(), on);
                obs::obs_source_set_push_to_talk_delay(source.ptr(), delay);
            } else {
                obs::obs_source_enable_push_to_mute(source.ptr(), on);
                obs::obs_source_set_push_to_mute_delay(source.ptr(), delay);
            }
        }
        private.set_str(if talk { PTT_KEY } else { PTM_KEY }, key.trim());
        if !on {
            // 누른 채로 끄면 눌린 상태가 남는다. 뗀 것으로 돌려 둔다.
            press_hold(&source, talk, false);
        }
        Ok(())
    }

    /// 소스 하나의 눌러서 말하기(또는 눌러서 음소거) 키가 눌렸거나 떼였다.
    pub fn hold_key(&mut self, uuid: &str, talk: bool, pressed: bool) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        if !press_hold(&source, talk, pressed) {
            bail!("이 소스에는 눌러서 말하기를 걸 수 없습니다.");
        }
        Ok(())
    }

    /// 공용 눌러서 말하기 키를 눌렀거나 뗐다. 제 키를 따로 정하지 않은 소스에만 먹는다.
    /// 그런 소스가 하나라도 있었으면 `true`.
    pub fn push_to_talk(&mut self, pressed: bool) -> bool {
        let mut any = false;
        for source in all_inputs() {
            if !source.has_audio() || !unsafe { obs::obs_source_push_to_talk_enabled(source.ptr()) } {
                continue;
            }
            if source.private_settings().get_str(PTT_KEY).is_empty() {
                any |= press_hold(&source, true, pressed);
            }
        }
        any
    }

    // ── 크기 표시와 듣기 장치 ─────────────────────────────────────────

    /// 미터의 피크를 트루 피크로 잴지 정한다(끄면 샘플 피크). 이미 붙어 있는 측정기에도 바로 먹는다.
    pub fn set_true_peak(&mut self, on: bool) {
        TRUE_PEAK.store(on, Ordering::Relaxed);
        for meter in self.meters.values() {
            unsafe { obs::obs_volmeter_set_peak_meter_type(meter.meter, peak_type()) };
        }
    }

    /// "듣기"로 보낼 수 있는 출력 장치 목록. 맨 앞은 Windows 의 기본 장치다.
    pub fn monitoring_devices(&self) -> Vec<AudioDeviceDto> {
        let mut list = DeviceList(vec![AudioDeviceDto { id: "default".into(), name: "기본 장치".into() }]);
        unsafe {
            obs::obs_enum_audio_monitoring_devices(Some(collect_device), &mut list as *mut DeviceList as *mut c_void);
        }
        list.0
    }

    /// 지금 "듣기" 소리가 나가는 장치의 id.
    pub fn monitoring_device(&self) -> String {
        let (mut name, mut id): (*const c_char, *const c_char) = (ptr::null(), ptr::null());
        unsafe {
            obs::obs_get_audio_monitoring_device(&mut name, &mut id);
            let id = st(id);
            if id.is_empty() { "default".into() } else { id }
        }
    }

    /// "듣기" 소리를 내보낼 장치를 정한다. `id` 가 비었거나 "default" 면 Windows 기본 장치다.
    pub fn set_monitoring_device(&mut self, id: &str) -> anyhow::Result<()> {
        let id = if id.trim().is_empty() { "default" } else { id.trim() };
        let name = self
            .monitoring_devices()
            .into_iter()
            .find(|d| d.id == id)
            .map(|d| d.name)
            .ok_or_else(|| anyhow!("그런 소리 장치가 없습니다. 장치가 뽑혔는지 확인해 주세요."))?;
        if !unsafe { obs::obs_set_audio_monitoring_device(cs(&name).as_ptr(), cs(id).as_ptr()) } {
            bail!("듣기 장치를 바꾸지 못했습니다.");
        }
        Ok(())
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
