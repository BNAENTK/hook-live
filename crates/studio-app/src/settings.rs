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

/// 한 동작에 건 키 조합들. 예전 설정 파일은 조합 하나를 글자로 적었으므로 글자와 목록을 다 읽고,
/// 적을 때는 늘 목록으로 적는다.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Combos(pub Vec<String>);

impl Combos {
    /// 빈 것과 겹친 것을 뺀다.
    pub fn tidy(self) -> Self {
        let mut out: Vec<String> = Vec::new();
        for combo in self.0 {
            let combo = combo.trim().to_string();
            if !combo.is_empty() && !out.contains(&combo) {
                out.push(combo);
            }
        }
        Self(out)
    }
}

impl Serialize for Combos {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Combos {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Shape {
            One(String),
            Many(Vec<String>),
        }
        Ok(match Shape::deserialize(deserializer)? {
            Shape::One(combo) => Self(vec![combo]),
            Shape::Many(combos) => Self(combos),
        }
        .tidy())
    }
}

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
    pub stream_max_kbps: u32,
    pub record_max_kbps: u32,
    pub record_keyint: u32,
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
    /// 동작 이름 → 키 조합들("Ctrl+Shift+F9"). 한 동작에 여러 조합을 걸 수 있고, 같은 조합을 여러
    /// 동작에 걸 수도 있다(OBS 와 같다). 동작 이름의 목록은 `actions.rs` 에 있다.
    pub hotkeys: BTreeMap<String, Combos>,
    /// 눌러서 말하기 키("F8", "Ctrl+Space"). 비어 있으면 안 쓴다.
    pub ptt_key: String,
    /// 알림 영역(시계 옆)에 아이콘을 둔다. OBS 처럼 기본이 켜짐이다.
    pub tray_icon: bool,
    /// 최소화하면 작업 표시줄 대신 알림 영역으로 간다.
    pub tray_minimize: bool,
    /// 켤 때와 30분마다 새 버전이 있는지 보고, 있으면 물어본다. 저절로 받지는 않는다.
    /// (0.1.0 의 `update_check` 는 기본이 꺼짐이라 이름을 바꿨다. 옛 값은 읽지 않는다.)
    pub auto_update: bool,
    pub auto_scene: AutoScene,
    /// 잠근 GIPHY 키. 화면에는 [`KEY_MASK`] 로만 보낸다.
    pub giphy_key: String,
    pub watermark: Option<WatermarkSpec>,
    pub bgm_files: Vec<String>,
    pub bgm_volume: f32,
    pub bgm_shuffle: bool,
    /// 믹서·스튜디오 모드·프로젝터·가상 카메라의 선택. 설정 화면의 "저장"과 따로, 고를 때마다 적는다.
    /// 칸이 없는 옛 설정 파일은 기본값으로 읽힌다.
    pub studio: crate::mixer_more::StudioPrefs,
    /// OBS "고급" 출력 방식의 설정(인코더별 설정, 영상·소리 형식, 네트워크, 녹화 파일 등).
    /// 칸이 없는 옛 설정 파일은 기본값으로 읽히고, 기본값은 예전 동작과 같다.
    pub output: crate::output_more::OutputPrefs,
    /// 편집 화면의 설정(붙기, 거리 표시, 미리보기 잠금). 칸이 없는 옛 설정 파일은 기본값으로 읽힌다.
    pub editing: crate::editing_more::EditPrefs,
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
            stream_max_kbps: 0,
            record_max_kbps: 0,
            record_keyint: 2,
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
            tray_icon: true,
            tray_minimize: false,
            auto_update: true,
            auto_scene: AutoScene::default(),
            giphy_key: String::new(),
            watermark: None,
            bgm_files: Vec::new(),
            bgm_volume: -12.0,
            bgm_shuffle: false,
            studio: crate::mixer_more::StudioPrefs::default(),
            output:crate::output_more::OutputPrefs::default(),
            editing: crate::editing_more::EditPrefs::default(),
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
        self.replay_seconds = self.replay_seconds.clamp(5, 600);
        if self.output.tiktok_track > 6 || self.output.vertical_track > 6 {
            bail!("TikTok과 세로 방송의 소리 트랙을 확인하세요. 기본값 또는 1~6만 사용할 수 있습니다.");
        }
        self.stream_max_kbps = self.stream_max_kbps.min(150_000);
        self.record_max_kbps = self.record_max_kbps.min(150_000);
        self.record_keyint = self.record_keyint.clamp(1, 10);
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
        self.output = self.output.cleaned();
        self.editing = self.editing.cleaned();
        self.ptt_key = self.ptt_key.trim().to_string();
        self.bgm_volume = if self.bgm_volume.is_finite() { self.bgm_volume.clamp(-60.0, 0.0) } else { -12.0 };
        self.auto_scene.rules.retain(|r| !r.title.trim().is_empty() && !r.scene.is_empty());
        // 예전 이름의 동작을 지금 이름으로 옮기고, 빈 조합과 한 동작 안에서 겹친 조합을 지운다.
        // 같은 조합을 여러 동작에 거는 것은 막지 않는다. 시작과 중지에 같은 키를 주면 토글이 된다.
        self.hotkeys = crate::actions::migrated(std::mem::take(&mut self.hotkeys));
        // 조합 키의 순서만 다른 것("Shift+Ctrl+A" 와 "Ctrl+Shift+A")도 같은 키다.
        let ptt = crate::actions::canonical(&self.ptt_key);
        if !ptt.is_empty() && self.hotkeys.values().any(|combos| combos.0.iter().any(|c| crate::actions::canonical(c) == ptt)) {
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
        s.max_kbps = self.stream_max_kbps;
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
        s.max_kbps = self.record_max_kbps;
        s.keyint_sec = self.record_keyint;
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

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub server: String,
    /// 잠근 스트림 키(16진수). 풀려면 `win::unprotect`.
    #[serde(default)]
    pub key: String,
    pub layout: Layout,
    pub enabled: bool,
    /// 플랫폼 단추로 만든 대상이면 그 플랫폼 이름(youtube, tiktok, pandatv …). 직접 넣은 것은 비어 있다.
    #[serde(default)]
    pub platform: String,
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
    /// OBS 가 쓰는 플러그인 폴더(`%ProgramData%\obs-studio\plugins`)의 플러그인도 불러올지.
    pub obs_plugins: bool,
    /// Python 스크립트를 돌릴 Python 설치 폴더. 비어 있으면 Lua 스크립트만 돈다.
    pub python_dir: String,
    /// 넣어 둔 OBS 스크립트.
    pub scripts: Vec<crate::compat::ScriptEntry>,
    /// 플러그인 독의 배치(16진수): 붙은 변, 탭, 나눔, 크기, 떠 있는 독의 자리. OBS 의 `DockState` 와 같다.
    pub dock_state: String,
    /// 독을 잠가 두었는지(끌어서 옮기거나 떼거나 닫지 못한다).
    pub dock_locked: bool,
    /// 옆(왼쪽·오른쪽) 독이 창의 높이를 다 쓰게 할지.
    pub dock_side: bool,
    /// 사용자가 만든 브라우저 독.
    pub browser_docks: Vec<crate::compat::BrowserDock>,
    /// 프로필과 상관없는 일반 설정(묻기, 자동 녹화, 단축키 초점, 우선순위, 색).
    pub general: crate::general_more::General,
    /// 송출 대상 id → 그 대상의 사용자 이름·잠근 암호·트위치 시험 모드. 대상 목록과 따로 둔다.
    pub target_more: BTreeMap<String, crate::output_more::TargetAuth>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            prefs: Prefs::default(),
            targets: Vec::new(),
            collection: DEFAULT_NAME.into(),
            profile: DEFAULT_NAME.into(),
            platforms: BTreeMap::new(),
            obs_plugins: true,
            python_dir: String::new(),
            scripts: Vec::new(),
            dock_state: String::new(),
            dock_locked: false,
            dock_side: false,
            browser_docks: Vec::new(),
            general: crate::general_more::General::default(),
            target_more: BTreeMap::new(),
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
