//! 프로그램 설정 파일(`settings.json`).
//!
//! 스트림 키, 플랫폼 토큰, GIPHY 키는 Windows 가 이 사용자 계정으로만 풀 수 있게 잠근 값으로
//! 저장한다(`win::protect`). 화면에는 잠근 값도 원래 값도 보내지 않는다.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::bail;
use serde::{Deserialize, Serialize};
use studio_engine::{
    EncodeSettings, EncoderChoice, Layout, RateControl, Speed, VideoSpec, WatermarkSpec,
};

use crate::platforms::PlatformConf;

/// 녹화 파일 형식. 앞의 것이 기본값이다.
pub const RECORD_FORMATS: [&str; 4] = ["mp4", "mkv", "mov", "flv"];

/// 화면에 키 대신 보내는 글자. 이 글자가 그대로 돌아오면 넣어 둔 키를 그대로 둔다.
pub const KEY_MASK: &str = "********";

/// 처음부터 있는 장면 묶음·프로필의 이름.
pub const DEFAULT_NAME: &str = "기본";

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct AutoRule {
    /// 창 제목이나 실행 파일 이름에 들어 있는 글자.
    pub title: String,
    /// 바꿀 장면 이름.
    pub scene: String,
}

/// 앞에 나온 창에 따라 장면을 바꾸는 규칙. 판단은 화면이 한다.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct AutoScene {
    pub enabled: bool,
    pub rules: Vec<AutoRule>,
    /// 맞는 규칙이 없을 때 갈 장면. 비어 있으면 그대로 둔다.
    pub fallback: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Prefs {
    pub video: VideoSpec,
    pub vertical: bool,
    pub stream_video_kbps: u32,
    pub vertical_video_kbps: Option<u32>,
    pub stream_audio_kbps: u32,
    pub prefer_hardware: bool,
    pub stream_encoder: EncoderChoice,
    pub stream_rate: RateControl,
    /// 키프레임 간격(초).
    pub stream_keyint: u32,
    pub stream_speed: Speed,
    pub stream_cqp: u32,
    /// 내보낼 화면 높이. 0 이면 캔버스 그대로.
    pub stream_height: u32,
    /// 송출을 늦추는 시간(초).
    pub stream_delay: u32,
    /// 송출에 쓸 소리 트랙(1~6).
    pub stream_track: u32,
    pub record_dir: String,
    pub record_format: String,
    pub record_video_kbps: u32,
    pub record_encoder: EncoderChoice,
    pub record_rate: RateControl,
    pub record_speed: Speed,
    pub record_cqp: u32,
    pub record_height: u32,
    /// 녹화에 담을 소리 트랙(비트마스크, 1~63).
    pub record_tracks: u32,
    /// 이 분마다 파일을 나눈다. 0 이면 나누지 않는다.
    pub record_split_min: u32,
    /// mkv 로 녹화한 뒤 mp4 로 옮겨 담는다.
    pub record_remux: bool,
    pub replay_seconds: u32,
    pub transition_kind: String,
    pub transition_ms: u32,
    /// 전환 종류별 설정(JSON 글자). 스팅어의 영상 파일 같은 것.
    pub transition_settings: HashMap<String, String>,
    /// 동작 이름 → 키 조합("Ctrl+Shift+F9"). 비어 있으면 안 쓴다.
    pub hotkeys: BTreeMap<String, String>,
    /// 눌러서 말하기 키("F8", "Ctrl+Space"). 비어 있으면 안 쓴다.
    pub ptt_key: String,
    /// 최소화하면 작업 표시줄 대신 알림 영역으로 간다.
    pub tray_minimize: bool,
    /// 켤 때 새 버전이 있는지 확인한다.
    pub update_check: bool,
    pub auto_scene: AutoScene,
    /// 잠근 GIPHY 키. 화면에는 [`KEY_MASK`] 로만 보낸다.
    pub giphy_key: String,
    pub watermark: Option<WatermarkSpec>,
    pub bgm_files: Vec<String>,
    pub bgm_volume: f32,
    pub bgm_shuffle: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        let videos = std::env::var_os("USERPROFILE")
            .map(|home| Path::new(&home).join("Videos").join("HooK Live"))
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Self {
            video: VideoSpec::default(),
            vertical: false,
            stream_video_kbps: 6000,
            vertical_video_kbps: None,
            stream_audio_kbps: 160,
            prefer_hardware: true,
            stream_encoder: EncoderChoice::Auto,
            stream_rate: RateControl::Cbr,
            stream_keyint: 2,
            stream_speed: Speed::Balanced,
            stream_cqp: 23,
            stream_height: 0,
            stream_delay: 0,
            stream_track: 1,
            record_dir: videos,
            record_format: RECORD_FORMATS[0].into(),
            record_video_kbps: 12000,
            record_encoder: EncoderChoice::Auto,
            record_rate: RateControl::Cbr,
            record_speed: Speed::Balanced,
            record_cqp: 20,
            record_height: 0,
            record_tracks: 1,
            record_split_min: 0,
            record_remux: false,
            replay_seconds: 30,
            transition_kind: "fade_transition".into(),
            transition_ms: 300,
            transition_settings: HashMap::new(),
            hotkeys: BTreeMap::new(),
            ptt_key: String::new(),
            tray_minimize: false,
            update_check: false,
            auto_scene: AutoScene::default(),
            giphy_key: String::new(),
            watermark: None,
            bgm_files: Vec::new(),
            bgm_volume: -12.0,
            bgm_shuffle: false,
        }
    }
}

impl Prefs {
    /// 화면에서 온 값을 범위 안으로 다듬는다. 고칠 수 없는 값이면 이유를 돌려준다.
    pub fn cleaned(mut self) -> anyhow::Result<Self> {
        self.stream_video_kbps = self.stream_video_kbps.clamp(500, 51_000);
        self.vertical_video_kbps = self.vertical_video_kbps.map(|v| v.clamp(500, 51_000));
        self.stream_audio_kbps = self.stream_audio_kbps.clamp(64, 320);
        self.stream_keyint = self.stream_keyint.clamp(1, 10);
        self.stream_cqp = self.stream_cqp.clamp(1, 51);
        self.stream_height = clean_height(self.stream_height);
        self.stream_delay = self.stream_delay.min(1800);
        self.stream_track = self.stream_track.clamp(1, 6);
        self.replay_seconds = self.replay_seconds.clamp(5, 120);
        self.record_video_kbps = self.record_video_kbps.clamp(500, 100_000);
        self.record_cqp = self.record_cqp.clamp(1, 51);
        self.record_height = clean_height(self.record_height);
        self.record_tracks = match self.record_tracks & 0b11_1111 {
            0 => 1,
            mask => mask,
        };
        self.record_split_min = self.record_split_min.min(24 * 60);
        self.record_dir = self.record_dir.trim().to_string();
        if self.record_dir.is_empty() {
            bail!("녹화 저장 폴더를 넣어 주세요.");
        }
        if !RECORD_FORMATS.contains(&self.record_format.as_str()) {
            self.record_format = RECORD_FORMATS[0].into();
        }
        self.ptt_key = self.ptt_key.trim().to_string();
        self.bgm_volume = if self.bgm_volume.is_finite() { self.bgm_volume.clamp(-60.0, 0.0) } else { -12.0 };
        self.auto_scene.rules.retain(|r| !r.title.trim().is_empty() && !r.scene.is_empty());
        // 같은 조합을 두 동작에 걸 수는 없다.
        let mut seen: Vec<&str> = Vec::new();
        for combo in self.hotkeys.values().filter(|c| !c.is_empty()) {
            if seen.contains(&combo.as_str()) {
                bail!("단축키 '{combo}' 가 두 군데에 들어 있습니다.");
            }
            seen.push(combo);
        }
        if !self.ptt_key.is_empty() && seen.contains(&self.ptt_key.as_str()) {
            bail!("눌러서 말하기 키 '{}' 가 단축키와 겹칩니다.", self.ptt_key);
        }
        Ok(self)
    }

    /// 화면에 보낼 모양. 키는 있는지만 알 수 있게 가린다.
    pub fn masked(&self) -> Self {
        let mut out = self.clone();
        if !out.giphy_key.is_empty() {
            out.giphy_key = KEY_MASK.into();
        }
        out
    }

    pub fn stream_encode(&self) -> EncodeSettings {
        let mut s = EncodeSettings::simple(self.stream_video_kbps, self.stream_audio_kbps, self.prefer_hardware);
        s.encoder = self.stream_encoder;
        s.rate = self.stream_rate;
        s.keyint_sec = self.stream_keyint;
        s.speed = self.stream_speed;
        s.cqp = self.stream_cqp;
        s.height = self.stream_height;
        s.tracks = 1 << (self.stream_track.clamp(1, 6) - 1);
        s
    }

    pub fn record_encode(&self) -> EncodeSettings {
        let mut s = EncodeSettings::simple(
            self.record_video_kbps,
            self.stream_audio_kbps.max(160),
            self.prefer_hardware,
        );
        s.encoder = self.record_encoder;
        s.rate = self.record_rate;
        s.speed = self.record_speed;
        s.cqp = self.record_cqp;
        s.height = self.record_height;
        s.tracks = self.record_tracks;
        s
    }
}

/// 0(그대로)이거나 144~2160 사이의 짝수.
fn clean_height(height: u32) -> u32 {
    if height == 0 {
        0
    } else {
        height.clamp(144, 2160) & !1
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub server: String,
    /// 잠근 스트림 키(16진수). 풀려면 `win::unprotect`.
    #[serde(default)]
    pub key: String,
    pub layout: Layout,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(flatten)]
    pub prefs: Prefs,
    pub targets: Vec<Target>,
    /// 지금 쓰는 장면 묶음 이름(`collections\<이름>.json`).
    pub collection: String,
    /// 지금 쓰는 프로필 이름. 위의 `prefs` 가 이 프로필의 값이다.
    pub profile: String,
    /// 플랫폼 이름(youtube, twitch, chzzk, soop) → 연동 정보.
    pub platforms: BTreeMap<String, PlatformConf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            prefs: Prefs::default(),
            targets: Vec::new(),
            collection: DEFAULT_NAME.into(),
            profile: DEFAULT_NAME.into(),
            platforms: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// 파일이 없거나 읽지 못하면 기본값으로 시작한다.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str(&text) {
            Ok(settings) => settings,
            Err(e) => {
                log::warn!("설정 파일을 읽지 못해 기본값으로 시작한다: {e}");
                let _ = std::fs::copy(path, path.with_extension("broken.json"));
                Self::default()
            }
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        write_json(path, self)
    }
}

/// 임시 파일에 쓴 뒤 이름을 바꿔, 쓰다가 꺼져도 반쪽 파일이 남지 않게 한다.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
