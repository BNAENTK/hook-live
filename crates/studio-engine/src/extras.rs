//! 꾸미기: 워터마크, 배경음악, 장면 템플릿, 글자 템플릿, NVIDIA 필터 안내.

use std::ptr;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::audio::{channel_source, DESKTOP_CHANNELS};
use crate::edit::TransformPatch;
use crate::items::items_of;
use crate::raw::{cs, enum_ids, obs, st, v2, Data, Source};
use crate::{display_name, latest_input_id, Engine, KindDto, Layout, BGM_CHANNEL, WATERMARK_CHANNEL};

// ── 워터마크 ──────────────────────────────────────────────────────────

/// 모든 장면 위에 늘 떠 있는 그림(로고).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatermarkSpec {
    pub path: String,
    /// 진하기. 0~1(1 보다 큰 값은 퍼센트로 본다).
    pub opacity: f32,
    /// 화면 너비에 대한 그림 너비. 0~1(1 보다 큰 값은 퍼센트로 본다).
    pub size: f32,
    /// 놓을 모서리: tl, tr, bl, br
    pub corner: String,
    /// 모서리에서 띄울 거리(화소).
    pub margin: f32,
}

impl Default for WatermarkSpec {
    fn default() -> Self {
        Self {
            path: String::new(),
            opacity: 0.8,
            size: 0.12,
            corner: "br".into(),
            margin: 32.0,
        }
    }
}

fn fraction(value: f32, fallback: f32) -> f32 {
    let value = if value.is_finite() { value } else { fallback };
    if value > 1.0 { value / 100.0 } else { value }.clamp(0.0, 1.0)
}

/// 걸어 둔 워터마크. 들고 있는 동안 소스가 살아 있다.
pub(crate) struct Watermark {
    _image: Source,
    _scenes: Vec<Source>,
}

fn private_scene(name: &str) -> anyhow::Result<Source> {
    unsafe {
        let scene = obs::obs_scene_create_private(cs(name).as_ptr());
        if scene.is_null() {
            bail!("워터마크를 놓을 자리를 만들지 못했습니다.");
        }
        Source::from_owned(obs::obs_scene_get_source(scene))
            .ok_or_else(|| anyhow!("워터마크를 놓을 자리를 만들지 못했습니다."))
    }
}

/// `image` 를 `canvas` 크기의 화면 모서리에 놓은 장면을 만든다.
fn watermark_scene(image: &Source, spec: &WatermarkSpec, canvas: (u32, u32), name: &str) -> anyhow::Result<Source> {
    let (iw, ih) = image.size();
    if iw == 0 || ih == 0 {
        bail!("그림을 읽지 못했습니다. PNG·JPG·GIF 파일인지 확인해 주세요.");
    }
    let scene = private_scene(name)?;
    let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
    let scale = cw * fraction(spec.size, 0.12).max(0.01) / iw as f32;
    let (w, h) = (iw as f32 * scale, ih as f32 * scale);
    let margin = if spec.margin.is_finite() { spec.margin.clamp(0.0, cw / 2.0) } else { 0.0 };
    let x = if spec.corner.ends_with('l') { margin } else { cw - w - margin };
    let y = if spec.corner.starts_with('t') { margin } else { ch - h - margin };
    unsafe {
        let item = obs::obs_scene_add(obs::obs_scene_from_source(scene.ptr()), image.ptr());
        if item.is_null() {
            bail!("워터마크를 놓지 못했습니다.");
        }
        let mut info: obs::obs_transform_info = std::mem::zeroed();
        obs::obs_sceneitem_get_info2(item, &mut info);
        info.pos = v2(x, y);
        info.scale = v2(scale, scale);
        info.rot = 0.0;
        info.alignment = obs::OBS_ALIGN_LEFT | obs::OBS_ALIGN_TOP;
        info.bounds_type = obs::obs_bounds_type_OBS_BOUNDS_NONE;
        obs::obs_sceneitem_set_info2(item, &info);
    }
    Ok(scene)
}

// ── 배경음악 ──────────────────────────────────────────────────────────

#[derive(Serialize, Clone)]
pub struct BgmBrief {
    pub playing: bool,
    pub index: usize,
    pub name: String,
    pub count: usize,
}

#[derive(Serialize, Clone)]
pub struct BgmState {
    pub files: Vec<String>,
    pub index: usize,
    pub name: String,
    pub playing: bool,
    /// 음량(dB). 0 이 가장 크다.
    pub volume: f32,
    pub shuffle: bool,
}

pub(crate) struct Bgm {
    files: Vec<String>,
    index: usize,
    shuffle: bool,
    volume_db: f32,
    source: Option<Source>,
    started: Instant,
    /// 잇따라 열지 못한 곡 수. 목록을 한 바퀴 돌면 멈춘다.
    fails: usize,
    seed: u64,
}

impl Default for Bgm {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            index: 0,
            shuffle: false,
            volume_db: -12.0,
            source: None,
            started: Instant::now(),
            fails: 0,
            seed: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
        .to_string()
}

fn db_to_mul(db: f32) -> f32 {
    if !db.is_finite() || db <= -60.0 {
        0.0
    } else {
        unsafe { obs::obs_db_to_mul(db.min(0.0)) }
    }
}

impl Bgm {
    fn state(&self) -> BgmState {
        BgmState {
            files: self.files.clone(),
            index: self.index,
            name: self.files.get(self.index).map(|f| file_name(f)).unwrap_or_default(),
            playing: self.source.is_some(),
            volume: self.volume_db,
            shuffle: self.shuffle,
        }
    }

    fn stop(&mut self) {
        if self.source.take().is_some() {
            unsafe { obs::obs_set_output_source(BGM_CHANNEL, ptr::null_mut()) };
        }
    }

    fn play(&mut self, index: usize) -> anyhow::Result<()> {
        let file = self
            .files
            .get(index)
            .ok_or_else(|| anyhow!("배경음악 목록에 그 곡이 없습니다."))?
            .clone();
        if !std::path::Path::new(&file).is_file() {
            bail!("파일을 찾지 못했습니다: {file}");
        }
        let settings = Data::new();
        settings.set_str("local_file", &file.replace('\\', "/"));
        settings.set_bool("is_local_file", true);
        settings.set_bool("looping", false);
        settings.set_bool("restart_on_activate", true);
        settings.set_bool("clear_on_media_end", true);
        let id = latest_input_id("ffmpeg_source").ok_or_else(|| anyhow!("음악 파일을 틀 수 없는 환경입니다."))?;
        let source = Source::create_private(&id, "배경음악", Some(&settings))
            .ok_or_else(|| anyhow!("배경음악을 틀지 못했습니다."))?;
        // PC 소리를 방송에 넣고 있으면 스피커로 낸 음악이 한 번 더 들어간다. 그때는 방송으로만 보낸다.
        // PC 소리를 넣지 않을 때는 진행자도 들을 수 있게 스피커로도 낸다.
        let desktop_captured = DESKTOP_CHANNELS.iter().any(|&ch| channel_source(ch).is_some());
        unsafe {
            obs::obs_source_set_volume(source.ptr(), db_to_mul(self.volume_db));
            obs::obs_source_set_monitoring_type(
                source.ptr(),
                if desktop_captured {
                    obs::obs_monitoring_type_OBS_MONITORING_TYPE_NONE
                } else {
                    obs::obs_monitoring_type_OBS_MONITORING_TYPE_MONITOR_AND_OUTPUT
                },
            );
            obs::obs_set_output_source(BGM_CHANNEL, source.ptr());
        }
        self.source = Some(source);
        self.index = index;
        self.started = Instant::now();
        Ok(())
    }

    fn following(&mut self) -> usize {
        let count = self.files.len().max(1);
        if self.shuffle && count > 2 {
            // 같은 곡이 바로 또 나오지 않게 한다.
            self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)
                ^ self.started.elapsed().as_nanos() as u64;
            let step = 1 + (self.seed >> 33) as usize % (count - 1);
            (self.index + step) % count
        } else {
            (self.index + 1) % count
        }
    }
}

// ── 템플릿 ────────────────────────────────────────────────────────────

/// 색 값. OBS 의 단색 소스는 ABGR, 글자 소스는 BGR 을 쓴다.
const fn abgr(r: u32, g: u32, b: u32) -> i64 {
    (0xFF00_0000u32 | (b << 16) | (g << 8) | r) as i64
}
const fn bgr(r: u32, g: u32, b: u32) -> i64 {
    ((b << 16) | (g << 8) | r) as i64
}

const FONT: &str = "Malgun Gothic";

/// 새 소스를 놓을 자리. 길이는 화면에 대한 비율이라 가로·세로 화면에 같이 쓴다.
#[derive(Clone, Copy)]
enum Spot {
    /// 화면 전체.
    Full,
    /// 화면 너비를 다 쓰는 띠. (위에서부터의 위치, 높이)
    Band(f32, f32),
    /// 가운데 정렬한 글자. (위에서부터의 위치, 글자 높이)
    Line(f32, f32),
    /// 오른쪽 아래 작은 화면. (너비)
    Corner(f32),
}

fn text(body: &str, size: i64, color: i64, bold: bool) -> Value {
    json!({
        "text": body,
        "font": { "face": FONT, "size": size, "flags": if bold { 1 } else { 0 } },
        "color": color,
        "align": "center",
    })
}

const TEMPLATES: [(&str, &str, &str); 6] = [
    ("talk", "토크 방송", "웹캠을 크게, 아래에 자막 띠"),
    ("game", "게임 방송", "모니터 화면 + 오른쪽 아래 웹캠"),
    ("starting", "곧 시작합니다", "방송 시작 전 대기 화면"),
    ("break", "잠시만요", "자리를 비울 때 쓰는 화면"),
    ("ending", "방송 종료", "마무리 인사 화면"),
    ("screen", "화면 공유", "모니터 화면 + 아래 제목 띠"),
];

const TEXT_STYLES: [(&str, &str, &str); 6] = [
    ("title", "굵은 제목", "흰 글자에 검은 테두리"),
    ("subtitle", "자막", "반투명 검은 바탕 위 흰 글자"),
    ("accent", "강조", "붉은 글자에 흰 테두리"),
    ("shout", "큰 외침", "노란 글자에 굵은 검은 테두리"),
    ("caption", "작은 설명", "작고 옅은 글자"),
    ("label", "이름표", "붉은 바탕 위 흰 글자"),
];

fn text_style(id: &str, body: &str) -> Option<Value> {
    let font = |size: i64, bold: bool| json!({ "face": FONT, "size": size, "flags": if bold { 1 } else { 0 } });
    Some(match id {
        "title" => json!({
            "text": body, "font": font(96, true), "color": bgr(255, 255, 255),
            "outline": true, "outline_size": 6, "outline_color": bgr(0, 0, 0), "outline_opacity": 100,
        }),
        "subtitle" => json!({
            "text": body, "font": font(56, true), "color": bgr(255, 255, 255),
            "bk_color": bgr(0, 0, 0), "bk_opacity": 60,
        }),
        "accent" => json!({
            "text": body, "font": font(80, true), "color": bgr(217, 0, 56),
            "outline": true, "outline_size": 5, "outline_color": bgr(255, 255, 255), "outline_opacity": 100,
        }),
        "shout" => json!({
            "text": body, "font": font(128, true), "color": bgr(255, 221, 0),
            "outline": true, "outline_size": 10, "outline_color": bgr(0, 0, 0), "outline_opacity": 100,
        }),
        "caption" => json!({
            "text": body, "font": font(36, false), "color": bgr(220, 220, 228), "opacity": 85,
        }),
        "label" => json!({
            "text": format!(" {body} "), "font": font(48, true), "color": bgr(255, 255, 255),
            "bk_color": bgr(217, 0, 56), "bk_opacity": 100,
        }),
        _ => return None,
    })
}

/// NVIDIA 필터 종류 이름에 붙일 쉬운 이름과 설명.
const NVIDIA: [(&str, &str, &str); 4] = [
    ("nv_greenscreen_filter", "배경 지우기 (NVIDIA)", "크로마키 천 없이 사람만 남깁니다"),
    ("nv_background_blur_filter", "배경 흐리게 (NVIDIA)", "사람 뒤 배경만 흐리게 합니다"),
    ("nv_blur_filter", "전체 흐리게 (NVIDIA)", "화면 전체를 흐리게 합니다"),
    ("nvidia_audiofx_filter", "소음 지우기 (NVIDIA)", "마이크의 주변 소음과 울림을 줄입니다"),
];

impl Engine {
    // ── 워터마크 ──────────────────────────────────────────────────────

    /// 워터마크를 걸거나(`Some`) 뗀다(`None`). 화면 크기를 바꾸거나 세로 화면을 켜고 끌 때 다시 놓인다.
    pub fn set_watermark(&mut self, spec: Option<WatermarkSpec>) -> anyhow::Result<()> {
        let spec = spec.filter(|s| !s.path.trim().is_empty());
        let previous = std::mem::replace(&mut self.watermark_spec, spec);
        if let Err(e) = self.build_watermark() {
            // 새 그림이 안 되면 앞의 것을 되돌려 놓는다.
            self.watermark_spec = previous;
            let _ = self.build_watermark();
            return Err(e);
        }
        Ok(())
    }

    /// 정해 둔 워터마크를 지금 화면 크기에 맞춰 다시 건다.
    pub(crate) fn apply_watermark(&mut self) {
        if let Err(e) = self.build_watermark() {
            log::warn!("워터마크를 걸지 못했다: {e:#}");
        }
    }

    fn build_watermark(&mut self) -> anyhow::Result<()> {
        unsafe {
            obs::obs_set_output_source(WATERMARK_CHANNEL, ptr::null_mut());
            if let Some(v) = &self.vertical {
                obs::obs_canvas_set_channel(v.canvas, WATERMARK_CHANNEL, ptr::null_mut());
            }
        }
        self.watermark = None;
        let Some(spec) = self.watermark_spec.clone() else {
            return Ok(());
        };
        if !std::path::Path::new(&spec.path).is_file() {
            bail!("워터마크 그림 파일을 찾지 못했습니다.");
        }
        let id = latest_input_id("image_source").ok_or_else(|| anyhow!("그림 소스를 쓸 수 없는 환경입니다."))?;
        let settings = Data::new();
        settings.set_str("file", &spec.path.replace('\\', "/"));
        let image = Source::create_private(&id, "워터마크", Some(&settings))
            .ok_or_else(|| anyhow!("워터마크 그림을 열지 못했습니다."))?;
        let opacity = fraction(spec.opacity, 0.8);
        if opacity < 0.999 {
            if let Some(filter_id) = latest_input_id("color_filter") {
                let fs = Data::new();
                // 새 판은 0~1, 옛 판은 0~100 을 쓴다.
                if filter_id.ends_with("_v2") {
                    fs.set_double("opacity", opacity as f64);
                } else {
                    fs.set_int("opacity", (opacity * 100.0).round() as i64);
                }
                if let Some(filter) = Source::create_private(&filter_id, "워터마크 진하기", Some(&fs)) {
                    unsafe { obs::obs_source_filter_add(image.ptr(), filter.ptr()) };
                }
            }
        }
        let mut scenes = Vec::new();
        let main = watermark_scene(&image, &spec, self.canvas_size(Layout::Main), "워터마크 (가로)")?;
        unsafe { obs::obs_set_output_source(WATERMARK_CHANNEL, main.ptr()) };
        scenes.push(main);
        if let Some(v) = &self.vertical {
            let scene = watermark_scene(&image, &spec, (v.width, v.height), "워터마크 (세로)")?;
            unsafe { obs::obs_canvas_set_channel(v.canvas, WATERMARK_CHANNEL, scene.ptr()) };
            scenes.push(scene);
        }
        self.watermark = Some(Watermark {
            _image: image,
            _scenes: scenes,
        });
        Ok(())
    }

    // ── 배경음악 ──────────────────────────────────────────────────────

    fn bgm_mut(&mut self) -> &mut Bgm {
        self.bgm.get_or_insert_with(Bgm::default)
    }

    pub fn bgm_state(&self) -> BgmState {
        self.bgm.as_ref().map_or_else(|| Bgm::default().state(), Bgm::state)
    }

    pub(crate) fn bgm_brief(&self) -> Option<BgmBrief> {
        let bgm = self.bgm.as_ref().filter(|b| !b.files.is_empty())?;
        let state = bgm.state();
        Some(BgmBrief {
            playing: state.playing,
            index: state.index,
            name: state.name,
            count: state.files.len(),
        })
    }

    /// 곡 목록을 정한다. 틀고 있던 곡이 목록에서 빠지면 멈춘다.
    pub fn set_bgm(&mut self, files: Vec<String>, shuffle: bool) -> BgmState {
        let bgm = self.bgm_mut();
        let playing = bgm.source.as_ref().and(bgm.files.get(bgm.index).cloned());
        bgm.files = files.into_iter().filter(|f| !f.trim().is_empty()).collect();
        bgm.shuffle = shuffle;
        match playing.and_then(|file| bgm.files.iter().position(|f| *f == file)) {
            Some(index) => bgm.index = index,
            None => {
                bgm.stop();
                bgm.index = bgm.index.min(bgm.files.len().saturating_sub(1));
            }
        }
        bgm.state()
    }

    pub fn play_bgm(&mut self, index: usize) -> anyhow::Result<BgmState> {
        let bgm = self.bgm_mut();
        bgm.fails = 0;
        bgm.stop();
        bgm.play(index)?;
        Ok(bgm.state())
    }

    pub fn next_bgm(&mut self) -> anyhow::Result<BgmState> {
        let bgm = self.bgm_mut();
        if bgm.files.is_empty() {
            bail!("배경음악 목록이 비어 있습니다.");
        }
        let next = bgm.following();
        bgm.fails = 0;
        bgm.stop();
        bgm.play(next)?;
        Ok(bgm.state())
    }

    pub fn stop_bgm(&mut self) {
        if let Some(bgm) = &mut self.bgm {
            bgm.stop();
        }
    }

    pub fn set_bgm_volume(&mut self, db: f32) {
        let bgm = self.bgm_mut();
        bgm.volume_db = if db.is_finite() { db.clamp(-60.0, 0.0) } else { -12.0 };
        if let Some(source) = &bgm.source {
            unsafe { obs::obs_source_set_volume(source.ptr(), db_to_mul(bgm.volume_db)) };
        }
    }

    /// 곡이 끝났으면 다음 곡을 튼다. 스냅숏을 만들 때마다 부른다.
    pub(crate) fn tick_bgm(&mut self) {
        let Some(bgm) = &mut self.bgm else {
            return;
        };
        let Some(source) = &bgm.source else {
            return;
        };
        let state = unsafe { obs::obs_source_media_get_state(source.ptr()) };
        let ended = state == obs::obs_media_state_OBS_MEDIA_STATE_ENDED
            || state == obs::obs_media_state_OBS_MEDIA_STATE_STOPPED;
        let broken = (state == obs::obs_media_state_OBS_MEDIA_STATE_ERROR
            || state == obs::obs_media_state_OBS_MEDIA_STATE_NONE)
            && bgm.started.elapsed() > Duration::from_secs(4);
        if !ended && !broken {
            if state == obs::obs_media_state_OBS_MEDIA_STATE_PLAYING {
                bgm.fails = 0;
            }
            return;
        }
        if broken {
            bgm.fails += 1;
        }
        let mut notice = None;
        loop {
            if bgm.fails >= bgm.files.len() {
                bgm.stop();
                notice = Some("배경음악 파일을 열지 못해 멈췄습니다.".to_string());
                break;
            }
            let next = bgm.following();
            bgm.stop();
            match bgm.play(next) {
                Ok(()) => break,
                Err(_) => {
                    bgm.index = next;
                    bgm.fails += 1;
                }
            }
        }
        if notice.is_some() {
            self.notice = notice;
        }
    }

    // ── 장면 템플릿 ───────────────────────────────────────────────────

    pub fn templates(&self) -> Vec<KindDto> {
        TEMPLATES
            .iter()
            .map(|(id, name, hint)| KindDto {
                id: (*id).into(),
                name: (*name).into(),
                hint: (*hint).into(),
            })
            .collect()
    }

    /// 템플릿대로 새 장면을 만든다. 있는 장면은 건드리지 않는다.
    pub fn apply_template(&mut self, id: &str) -> anyhow::Result<()> {
        let (_, name, _) = TEMPLATES
            .iter()
            .find(|(t, _, _)| *t == id)
            .ok_or_else(|| anyhow!("그런 템플릿이 없습니다."))?;
        let dark = abgr(20, 16, 26);
        let accent = abgr(217, 0, 56);
        let white = bgr(255, 255, 255);
        let soft = bgr(214, 214, 224);
        // 아래에 깔리는 것부터 적는다.
        let parts: Vec<(&str, &str, Value, Spot)> = match id {
            "talk" => vec![
                ("dshow_input", "웹캠", Value::Null, Spot::Full),
                ("color_source", "자막 띠", json!({ "color": abgr(12, 10, 16) }), Spot::Band(0.84, 0.16)),
                ("color_source", "자막 띠 선", json!({ "color": accent }), Spot::Band(0.84, 0.008)),
                ("text_gdiplus", "방송 제목", text("방송 제목을 적어 주세요", 72, white, true), Spot::Line(0.875, 0.07)),
            ],
            "game" => vec![
                ("monitor_capture", "게임 화면", Value::Null, Spot::Full),
                ("dshow_input", "웹캠", Value::Null, Spot::Corner(0.24)),
            ],
            "starting" => vec![
                ("color_source", "배경", json!({ "color": dark }), Spot::Full),
                ("color_source", "강조 선", json!({ "color": accent }), Spot::Band(0.56, 0.006)),
                ("text_gdiplus", "큰 글자", text("곧 시작합니다", 144, white, true), Spot::Line(0.36, 0.15)),
                ("text_gdiplus", "작은 글자", text("잠시만 기다려 주세요", 56, soft, false), Spot::Line(0.6, 0.06)),
            ],
            "break" => vec![
                ("color_source", "배경", json!({ "color": dark }), Spot::Full),
                ("color_source", "강조 선", json!({ "color": accent }), Spot::Band(0.56, 0.006)),
                ("text_gdiplus", "큰 글자", text("잠시만요", 144, white, true), Spot::Line(0.36, 0.15)),
                ("text_gdiplus", "작은 글자", text("금방 돌아오겠습니다", 56, soft, false), Spot::Line(0.6, 0.06)),
            ],
            "ending" => vec![
                ("color_source", "배경", json!({ "color": dark }), Spot::Full),
                ("color_source", "강조 선", json!({ "color": accent }), Spot::Band(0.56, 0.006)),
                ("text_gdiplus", "큰 글자", text("방송을 마칩니다", 144, white, true), Spot::Line(0.36, 0.15)),
                ("text_gdiplus", "작은 글자", text("시청해 주셔서 감사합니다", 56, soft, false), Spot::Line(0.6, 0.06)),
            ],
            "screen" => vec![
                ("monitor_capture", "모니터 화면", Value::Null, Spot::Full),
                ("color_source", "제목 띠", json!({ "color": abgr(12, 10, 16) }), Spot::Band(0.9, 0.1)),
                ("text_gdiplus", "제목", text("지금 보는 화면", 56, white, true), Spot::Line(0.92, 0.055)),
            ],
            _ => bail!("그런 템플릿이 없습니다."),
        };
        self.fresh_scene(name)?;
        let layout = self.layout;
        let mut result = Ok(());
        for (kind, label, settings, spot) in parts {
            // 이 PC 에 없는 종류(웹캠 플러그인 등)는 건너뛰고 나머지를 놓는다.
            if latest_input_id(kind).is_none() {
                continue;
            }
            let settings = (!settings.is_null()).then_some(settings);
            let uuid = match self.add_source(kind, label, settings.as_ref()) {
                Ok(uuid) => uuid,
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            for target in [Layout::Main, Layout::Vertical] {
                if target == Layout::Vertical && self.vertical.is_none() {
                    continue;
                }
                self.layout = target;
                if let Err(e) = self.put(&uuid, spot) {
                    log::warn!("템플릿 소스를 놓지 못했다: {e:#}");
                }
            }
        }
        self.layout = layout;
        self.selected = 0;
        self.sync_shared();
        result
    }

    /// 지금 편집 중인 장면에서 `uuid` 소스를 `spot` 자리에 놓는다.
    fn put(&mut self, uuid: &str, spot: Spot) -> anyhow::Result<()> {
        let scene = self.edit_scene_or_err()?;
        let id = items_of(&scene)
            .into_iter()
            .find(|&item| unsafe { st(obs::obs_source_get_uuid(obs::obs_sceneitem_get_source(item))) } == uuid)
            .map(|item| unsafe { obs::obs_sceneitem_get_id(item) })
            .ok_or_else(|| anyhow!("놓을 소스를 찾지 못했습니다."))?;
        let (cw, ch) = self.canvas_size(self.layout);
        let (cw, ch) = (cw as f32, ch as f32);
        let now = self.item_transform(id)?;
        let patch = match spot {
            Spot::Full => TransformPatch {
                x: Some(0.0),
                y: Some(0.0),
                width: Some(cw),
                height: Some(ch),
                ..Default::default()
            },
            Spot::Band(top, height) => TransformPatch {
                x: Some(0.0),
                y: Some(ch * top),
                width: Some(cw),
                height: Some((ch * height).max(2.0)),
                ..Default::default()
            },
            Spot::Line(top, height) => {
                // 글자는 비율을 지키고, 화면 너비의 90% 를 넘지 않게 한다.
                let (w0, h0) = (now.width.max(1.0), now.height.max(1.0));
                let scale = (ch * height / h0).min(cw * 0.9 / w0);
                TransformPatch {
                    x: Some((cw - w0 * scale) / 2.0),
                    y: Some(ch * top),
                    width: Some(w0 * scale),
                    height: Some(h0 * scale),
                    ..Default::default()
                }
            }
            Spot::Corner(width) => {
                // 세로 화면에서는 화면이 좁으니 조금 더 크게 잡는다.
                let w = cw * if cw < ch { width * 1.8 } else { width };
                let h = w * 9.0 / 16.0;
                let margin = cw * 0.025;
                TransformPatch {
                    x: Some(cw - w - margin),
                    y: Some(ch - h - margin),
                    width: Some(w),
                    height: Some(h),
                    ..Default::default()
                }
            }
        };
        self.set_item_transform(id, &patch)?;
        Ok(())
    }

    // ── 글자 템플릿 ───────────────────────────────────────────────────

    pub fn text_styles(&self) -> Vec<KindDto> {
        TEXT_STYLES
            .iter()
            .map(|(id, name, hint)| KindDto {
                id: (*id).into(),
                name: (*name).into(),
                hint: (*hint).into(),
            })
            .collect()
    }

    /// 꾸밈을 입힌 글자 소스를 지금 장면에 놓는다. 만든 소스의 uuid 를 돌려준다.
    pub fn add_text_style(&mut self, id: &str, body: &str) -> anyhow::Result<String> {
        let (_, name, _) = TEXT_STYLES
            .iter()
            .find(|(t, _, _)| *t == id)
            .ok_or_else(|| anyhow!("그런 글자 꾸밈이 없습니다."))?;
        let body = if body.trim().is_empty() { name } else { body };
        let settings = text_style(id, body).ok_or_else(|| anyhow!("그런 글자 꾸밈이 없습니다."))?;
        self.add_source("text_gdiplus", name, Some(&settings))
    }

    // ── NVIDIA 필터 ───────────────────────────────────────────────────

    /// 이 PC 에서 쓸 수 있는 NVIDIA 필터. NVIDIA 의 영상·소리 효과 SDK 가 깔려 있지 않으면 비어 있다.
    pub fn nvidia_filters(&self) -> Vec<KindDto> {
        enum_ids(obs::obs_enum_filter_types)
            .into_iter()
            .filter(|id| id.starts_with("nv_") || id.starts_with("nvidia_"))
            .map(|id| {
                let known = NVIDIA.iter().find(|(k, _, _)| *k == id);
                KindDto {
                    name: known.map_or_else(|| display_name(&id), |(_, name, _)| (*name).to_string()),
                    hint: known.map_or(String::new(), |(_, _, hint)| (*hint).to_string()),
                    id,
                }
            })
            .collect()
    }
}
