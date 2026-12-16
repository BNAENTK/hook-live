//! 프로그램 설정 파일(`settings.json`).
//!
//! 스트림 키는 Windows 가 이 사용자 계정으로만 풀 수 있게 잠근 값으로 저장한다(`win::protect`).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::bail;
use serde::{Deserialize, Serialize};
use studio_engine::{Layout, VideoSpec};

/// 녹화 파일 형식. 앞의 것이 기본값이다.
pub const RECORD_FORMATS: [&str; 4] = ["mp4", "mkv", "mov", "flv"];

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Prefs {
    pub video: VideoSpec,
    pub vertical: bool,
    pub stream_video_kbps: u32,
    pub stream_audio_kbps: u32,
    pub prefer_hardware: bool,
    pub record_dir: String,
    pub record_format: String,
    pub record_video_kbps: u32,
    pub transition_kind: String,
    pub transition_ms: u32,
    /// 동작 이름 → 키 조합("Ctrl+Shift+F9"). 비어 있으면 안 쓴다.
    pub hotkeys: BTreeMap<String, String>,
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
            stream_audio_kbps: 160,
            prefer_hardware: true,
            record_dir: videos,
            record_format: RECORD_FORMATS[0].into(),
            record_video_kbps: 12000,
            transition_kind: "fade_transition".into(),
            transition_ms: 300,
            hotkeys: BTreeMap::new(),
        }
    }
}

impl Prefs {
    /// 화면에서 온 값을 범위 안으로 다듬는다. 고칠 수 없는 값이면 이유를 돌려준다.
    pub fn cleaned(mut self) -> anyhow::Result<Self> {
        self.stream_video_kbps = self.stream_video_kbps.clamp(500, 51_000);
        self.stream_audio_kbps = self.stream_audio_kbps.clamp(64, 320);
        self.record_video_kbps = self.record_video_kbps.clamp(500, 100_000);
        self.record_dir = self.record_dir.trim().to_string();
        if self.record_dir.is_empty() {
            bail!("녹화 저장 폴더를 넣어 주세요.");
        }
        if !RECORD_FORMATS.contains(&self.record_format.as_str()) {
            self.record_format = RECORD_FORMATS[0].into();
        }
        // 같은 조합을 두 동작에 걸 수는 없다.
        let mut seen: Vec<&str> = Vec::new();
        for combo in self.hotkeys.values().filter(|c| !c.is_empty()) {
            if seen.contains(&combo.as_str()) {
                bail!("단축키 '{combo}' 가 두 군데에 들어 있습니다.");
            }
            seen.push(combo);
        }
        Ok(self)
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

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    #[serde(flatten)]
    pub prefs: Prefs,
    pub targets: Vec<Target>,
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
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}
