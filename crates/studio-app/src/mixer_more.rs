//! 믹서·전환·스튜디오 모드·멀티뷰·프로젝터·통계에서 OBS 를 따라 더한 명령들.
//!
//! 장면 묶음에 속하는 것(믹서 숨김, 전환 목록, 빠른 전환)은 엔진이 묶음 파일에 적고,
//! 프로그램에 속하는 것(듣기 장치, 미터 모양, 스튜디오 모드 옵션, 프로젝터 옵션, 가상 카메라로 내보낼 것)은
//! 설정 파일의 `studio` 칸에 적는다.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use studio_engine::{
    AudioDeviceDto, CameraOutput, Engine, MeterDto, ProjectorOptions, PropsDto, SavedProjector, Snapshot,
    StatsDetail, StudioOptions,
};
use tauri::{AppHandle, Emitter, State};

use crate::{edit, prefs_of, watch, with_engine, with_settings, AppState, Reply};

/// 설정 파일의 `studio` 칸. 옛 설정 파일에는 없으므로 모두 기본값이 있다.
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct StudioPrefs {
    /// "듣기" 소리를 내보낼 장치의 id. 비어 있으면 Windows 기본 장치.
    pub monitoring_device: String,
    /// 미터가 내려오는 속도: fast, medium, slow.
    pub meter_decay: String,
    /// 미터의 피크를 트루 피크로 잰다(끄면 샘플 피크).
    pub meter_true_peak: bool,
    /// 믹서를 세로 막대로 늘어놓는다.
    pub mixer_vertical: bool,
    /// 믹서 차림표(OBS 32): 숨긴 소스 보이기, 비활성 소스 보이기, 숨긴 것·비활성인 것을 뒤로 보내기.
    pub mixer_show_hidden: bool,
    pub mixer_show_inactive: bool,
    pub mixer_keep_hidden_last: bool,
    pub mixer_keep_inactive_last: bool,
    /// 장면 목록을 격자로 늘어놓는다(OBS 의 "격자 모드").
    pub scenes_grid: bool,
    /// 고급 오디오 속성에서 음량을 dB 대신 % 로 적는다.
    pub volume_percent: bool,
    /// 고급 오디오 속성에서 지금 소리가 나는 소스만 보인다.
    pub active_only: bool,
    /// 전환 뒤 맞바꾸기, 장면 복제, 소스 복제.
    pub options: StudioOptions,
    /// 스튜디오 모드에서 미리보기와 방송 화면을 위아래로 놓는다.
    pub vertical_layout: bool,
    /// 스튜디오 모드에서 화면 위에 "미리보기"·"방송" 이름표를 단다.
    pub labels: bool,
    /// 프로젝터와 멀티뷰의 선택.
    pub projector: ProjectorOptions,
    /// 끝낼 때 떠 있던 프로젝터를 적어 두었다가 다음에 되살린다.
    pub save_projectors: bool,
    pub projectors: Vec<SavedProjector>,
    /// 가상 카메라로 내보낼 것.
    pub camera: CameraOutput,
}

impl Default for StudioPrefs {
    fn default() -> Self {
        Self {
            monitoring_device: String::new(),
            meter_decay: "fast".into(),
            meter_true_peak: false,
            mixer_vertical: false,
            mixer_show_hidden: false,
            mixer_show_inactive: false,
            mixer_keep_hidden_last: false,
            mixer_keep_inactive_last: false,
            scenes_grid: false,
            volume_percent: false,
            active_only: false,
            options: StudioOptions::default(),
            vertical_layout: false,
            labels: true,
            projector: ProjectorOptions::default(),
            save_projectors: false,
            projectors: Vec::new(),
            camera: CameraOutput::default(),
        }
    }
}

impl StudioPrefs {
    /// 화면에서 온 값을 다듬는다.
    fn cleaned(mut self) -> Self {
        if !["fast", "medium", "slow"].contains(&self.meter_decay.as_str()) {
            self.meter_decay = "fast".into();
        }
        const LAYOUTS: [&str; 10] = [
            "top8", "bottom8", "left8", "right8", "top18", "top24", "scenes4", "scenes9", "scenes16", "scenes25",
        ];
        if !LAYOUTS.contains(&self.projector.multiview_layout.as_str()) {
            self.projector.multiview_layout = "top8".into();
        }
        if !["program", "preview", "scene", "source"].contains(&self.camera.kind.as_str()) {
            self.camera = CameraOutput::default();
        }
        self.monitoring_device = self.monitoring_device.trim().to_string();
        self
    }
}

/// 설정을 엔진에 먹인다. 켤 때와 프로필을 바꿀 때 부른다. 안 되는 것(뽑힌 장치, 없어진 장면)은
/// 기록만 남기고 넘어간다.
pub fn apply(engine: &mut Engine, prefs: &StudioPrefs) {
    if let Err(e) = engine.set_monitoring_device(&prefs.monitoring_device) {
        log::warn!("듣기 장치를 되살리지 못했다: {e:#}");
    }
    engine.set_true_peak(prefs.meter_true_peak);
    engine.set_studio_options(prefs.options);
    engine.set_projector_options(prefs.projector.clone());
    if let Err(e) = engine.set_camera_output(prefs.camera.clone()) {
        log::warn!("가상 카메라로 내보낼 것을 되살리지 못했다: {e:#}");
    }
}

/// 켤 때 한 번: 지난번에 적어 둔 프로젝터를 되살린다.
pub fn restore_projectors(state: &AppState) {
    let Ok(prefs) = prefs_of(state) else {
        return;
    };
    if !prefs.studio.save_projectors || prefs.studio.projectors.is_empty() {
        return;
    }
    let _ = with_engine(state, |e| {
        e.restore_projectors(&prefs.studio.projectors);
        Ok(())
    });
}

/// 끝낼 때: 떠 있는 프로젝터를 설정에 적는다. 이어서 부르는 쪽이 설정 파일을 저장한다.
pub fn keep_projectors(state: &AppState) {
    let Ok(list) = with_engine(state, |e| Ok(e.saved_projectors())) else {
        return;
    };
    if let Ok(mut settings) = state.settings.lock() {
        settings.prefs.studio.projectors = match settings.prefs.studio.save_projectors {
            true => list,
            false => Vec::new(),
        };
    }
}

// ── 소스마다 건 눌러서 말하기·눌러서 음소거 키 ─────────────────────────

/// 소스마다 따로 건 키가 눌렸는지 지켜본다. `watch` 의 고리가 30ms 마다 `tick` 을 부른다.
#[derive(Default)]
pub struct HoldWatch {
    rev: u64,
    /// (접은 키, 소스 uuid, 눌러서 말하기인지, 지금 눌려 있는지)
    keys: Vec<(u32, String, bool, bool)>,
}

impl HoldWatch {
    pub fn tick(&mut self, app: &AppHandle, state: &AppState) {
        // 목록은 엔진이 스냅숏을 만들 때 갱신한다. 바뀌었을 때만 다시 읽는다.
        let rev = studio_engine::hold_keys_rev();
        if rev != self.rev {
            self.rev = rev;
            let old = std::mem::take(&mut self.keys);
            self.keys = studio_engine::hold_keys()
                .into_iter()
                .filter_map(|k| {
                    let packed = watch::pack(&k.combo);
                    // 누르고 있는 중에 목록이 바뀌어도 눌린 상태를 잃지 않게 이어받는다.
                    let down = old.iter().any(|o| o.0 == packed && o.1 == k.uuid && o.2 == k.talk && o.3);
                    (packed != 0).then_some((packed, k.uuid, k.talk, down))
                })
                .collect();
            // 목록에서 빠진 키가 눌린 채였으면 뗀 것으로 돌려 둔다.
            for (_, uuid, talk, down) in &old {
                if *down && !self.keys.iter().any(|k| k.1 == *uuid && k.2 == *talk) {
                    let _ = with_engine(state, |e| e.hold_key(uuid, *talk, false));
                }
            }
        }
        let mut changed = false;
        for (packed, uuid, talk, down) in &mut self.keys {
            let now = watch::held(*packed);
            if now != *down {
                *down = now;
                changed |= with_engine(state, |e| e.hold_key(uuid, *talk, now)).is_ok();
            }
        }
        if changed {
            let _ = app.emit("engine-changed", ());
        }
    }
}

// ── 믹서 ──────────────────────────────────────────────────────────────

/// 채널별 소리 크기(피크, 크기, 입력 피크). 자주 불리므로 엔진 잠금을 잡지 않는다.
#[tauri::command]
pub fn levels_detail(state: State<AppState>) -> HashMap<String, MeterDto> {
    state.levels.get().map(|l| l.read_channels()).unwrap_or_default()
}

#[tauri::command]
pub fn mixer_hide(state: State<AppState>, uuid: String, hidden: bool) -> Reply<Snapshot> {
    edit(&state, |e| e.set_mixer_hidden(&uuid, hidden))
}

#[tauri::command]
pub fn mixer_pin(state: State<AppState>, uuid: String, pinned: bool) -> Reply<Snapshot> {
    edit(&state, |e| e.set_mixer_pinned(&uuid, pinned))
}

#[tauri::command]
pub fn mixer_show_all(state: State<AppState>) -> Reply<Snapshot> {
    edit(&state, |e| {
        e.show_all_in_mixer();
        Ok(())
    })
}

#[tauri::command]
pub fn volume_lock(state: State<AppState>, uuid: String, locked: bool) -> Reply<Snapshot> {
    edit(&state, |e| e.set_volume_locked(&uuid, locked))
}

/// 눌러서 말하기(`talk`) 또는 눌러서 음소거를 소스 하나에 정한다. `key` 는 이 소스만의 키("F8",
/// "Ctrl+Space")이고, 비우면 눌러서 말하기는 설정의 공용 키를 쓴다.
#[tauri::command]
pub fn audio_hold(
    state: State<AppState>,
    uuid: String,
    talk: bool,
    on: bool,
    delay: Option<u64>,
    key: Option<String>,
) -> Reply<Snapshot> {
    let key = key.unwrap_or_default().trim().to_string();
    if !key.is_empty() && watch::pack(&key) == 0 {
        return Err(format!("'{key}' 는 쓸 수 없는 키입니다. F8, Ctrl+Space 처럼 적어 주세요."));
    }
    edit(&state, |e| e.set_hold(&uuid, talk, on, delay.unwrap_or(0), &key))
}

#[derive(Serialize)]
pub struct MonitoringDevices {
    devices: Vec<AudioDeviceDto>,
    current: String,
}

/// "듣기" 소리를 내보낼 수 있는 장치 목록과 지금 쓰는 장치.
#[tauri::command]
pub fn monitoring_devices(state: State<AppState>) -> Reply<MonitoringDevices> {
    with_engine(&state, |e| {
        Ok(MonitoringDevices {
            devices: e.monitoring_devices(),
            current: e.monitoring_device(),
        })
    })
}

// ── 설정의 `studio` 칸 ────────────────────────────────────────────────

#[tauri::command]
pub fn studio_prefs_get(state: State<AppState>) -> Reply<StudioPrefs> {
    Ok(prefs_of(&state)?.studio)
}

/// `studio` 칸을 통째로 바꾼다. 엔진이 받아 준 뒤에 설정 파일에 적는다.
#[tauri::command]
pub fn studio_prefs_set(state: State<AppState>, prefs: StudioPrefs) -> Reply<Snapshot> {
    let mut prefs = prefs.cleaned();
    // 적어 둔 프로젝터 목록은 화면이 고치는 값이 아니다.
    let old = prefs_of(&state)?.studio;
    prefs.projectors = old.projectors;
    let snap = with_engine(&state, |e| {
        // 바뀐 것만 엔진에 먹인다. 적어 둔 듣기 장치가 뽑혀 있거나 가상 카메라로 내보내던 장면이
        // 지워진 상태에서도, 다른 선택(믹서 배치 등)을 고치는 일까지 막히면 안 된다.
        if prefs.monitoring_device != old.monitoring_device {
            e.set_monitoring_device(&prefs.monitoring_device)?;
        }
        if prefs.camera != old.camera {
            e.set_camera_output(prefs.camera.clone())?;
        }
        e.set_true_peak(prefs.meter_true_peak);
        e.set_studio_options(prefs.options);
        e.set_projector_options(prefs.projector.clone());
        Ok(e.snapshot())
    })?;
    with_settings(&state, |s| {
        s.prefs.studio = prefs;
        Ok(())
    })?;
    Ok(snap)
}

// ── 전환 ──────────────────────────────────────────────────────────────

/// 전환을 하나 더 만든다. `name` 을 비우면 종류 이름으로 짓는다.
#[tauri::command]
pub fn transitions_add(state: State<AppState>, kind: String, name: Option<String>) -> Reply<Snapshot> {
    edit(&state, |e| e.add_transition(&kind, name.as_deref().unwrap_or("")).map(|_| ()))
}

#[tauri::command]
pub fn transitions_rename(state: State<AppState>, name: String, to: String) -> Reply<Snapshot> {
    edit(&state, |e| e.rename_transition(&name, &to))
}

#[tauri::command]
pub fn transitions_remove(state: State<AppState>, name: String) -> Reply<Snapshot> {
    edit(&state, |e| e.remove_transition(&name))
}

/// 기본 전환을 이름으로 고른다.
#[tauri::command]
pub fn transitions_select(state: State<AppState>, name: String) -> Reply<Snapshot> {
    edit(&state, |e| e.set_current_transition(&name))
}

/// 기본 전환에 걸리는 시간(ms).
#[tauri::command]
pub fn transitions_duration(state: State<AppState>, ms: u32) -> Reply<Snapshot> {
    edit(&state, |e| {
        e.set_transition_ms(ms);
        Ok(())
    })
}

#[tauri::command]
pub fn transition_named_props(state: State<AppState>, name: String) -> Reply<PropsDto> {
    with_engine(&state, |e| e.transition_props(&name))
}

#[tauri::command]
pub fn transition_named_update(state: State<AppState>, name: String, patch: Value) -> Reply<PropsDto> {
    let mut props = None;
    edit(&state, |e| {
        props = Some(e.update_transition(&name, &patch)?.0);
        Ok(())
    })?;
    props.ok_or_else(|| "전환 설정을 읽지 못했습니다.".to_string())
}

/// 전환 설정 화면의 단추를 누른다.
#[tauri::command]
pub fn transition_named_click(state: State<AppState>, name: String, prop: String) -> Reply<PropsDto> {
    let mut props = None;
    edit(&state, |e| {
        props = Some(e.click_transition_button(&name, &prop)?);
        Ok(())
    })?;
    props.ok_or_else(|| "전환 설정을 읽지 못했습니다.".to_string())
}

// ── T 바와 빠른 전환 ──────────────────────────────────────────────────

/// T 바를 `pos`(0~1023)로 옮긴다. 끄는 동안 자주 불리므로 상태를 돌려주지 않는다.
#[tauri::command]
pub fn tbar_set(state: State<AppState>, pos: u32) -> Reply<()> {
    with_engine(&state, |e| e.set_tbar(pos))
}

/// T 바에서 손을 뗐다.
#[tauri::command]
pub fn tbar_release(state: State<AppState>) -> Reply<Snapshot> {
    edit(&state, Engine::release_tbar)
}

#[tauri::command]
pub fn quick_transition_add(state: State<AppState>, name: String, ms: u32, fade_to_black: bool) -> Reply<Snapshot> {
    edit(&state, |e| e.add_quick_transition(&name, ms, fade_to_black).map(|_| ()))
}

#[tauri::command]
pub fn quick_transition_remove(state: State<AppState>, id: u32) -> Reply<Snapshot> {
    edit(&state, |e| e.remove_quick_transition(id))
}

#[tauri::command]
pub fn quick_transition_duration(state: State<AppState>, id: u32, ms: u32) -> Reply<Snapshot> {
    edit(&state, |e| e.set_quick_transition_ms(id, ms))
}

/// 빠른 전환 단추를 누른다.
#[tauri::command]
pub fn quick_transition_run(state: State<AppState>, id: u32) -> Reply<Snapshot> {
    edit(&state, |e| e.trigger_quick_transition(id))
}

// ── 통계 ──────────────────────────────────────────────────────────────

#[tauri::command]
pub fn stats_detail(state: State<AppState>) -> Reply<StatsDetail> {
    with_engine(&state, |e| Ok(e.stats_detail()))
}

/// 통계 창의 "초기화".
#[tauri::command]
pub fn stats_reset(state: State<AppState>) -> Reply<StatsDetail> {
    with_engine(&state, |e| {
        e.reset_stats();
        Ok(e.stats_detail())
    })
}
