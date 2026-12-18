//! 가상 카메라로 내보낼 화면 고르기: 방송 화면, 미리보기, 장면 하나, 소스 하나.
//!
//! 방송 화면이 아닌 것을 내보낼 때는 OBS 처럼 따로 그리는 화면(`obs_view`)을 만들어 거기에 건다.
//! 소스 하나를 고르면 숨은 장면에 담아 화면 크기에 맞춘다.

use std::ptr;
use std::sync::Mutex;

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::raw::{obs, v2, Source};
use crate::Engine;

/// 가상 카메라로 내보낼 것.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct CameraOutput {
    /// program(방송 화면), preview(미리보기 장면), scene(장면 하나), source(소스 하나). 비어 있으면 program.
    pub kind: String,
    /// `kind` 가 scene·source 일 때 그 이름.
    pub name: String,
}

impl CameraOutput {
    fn is_program(&self) -> bool {
        !matches!(self.kind.as_str(), "preview" | "scene" | "source")
    }
}

static CONFIG: Mutex<Option<CameraOutput>> = Mutex::new(None);

fn config() -> CameraOutput {
    CONFIG.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// 가상 카메라만 보는 따로 그리는 화면.
pub(crate) struct CameraView {
    view: *mut obs::obs_view_t,
    video: *mut obs::video_t,
    /// 소스 하나를 화면 크기에 맞춰 담는 숨은 장면.
    holder: Option<Source>,
}

// SAFETY: libobs 의 view 는 여러 스레드에서 부르도록 만들어져 있고, 엔진 잠금 안에서만 만진다.
unsafe impl Send for CameraView {}

impl CameraView {
    fn new() -> anyhow::Result<Self> {
        Self::with_size(None)
    }

    pub(crate) fn with_size(size: Option<(u32, u32)>) -> anyhow::Result<Self> {
        unsafe {
            let view = obs::obs_view_create();
            if view.is_null() {
                bail!("별도 화면을 만들지 못했습니다.");
            }
            let video = if let Some((width, height)) = size {
                let mut info = std::mem::zeroed();
                if !obs::obs_get_video_info(&mut info) {
                    obs::obs_view_destroy(view);
                    bail!("영상 설정을 읽을 수 없습니다.");
                }
                info.base_width = width;
                info.base_height = height;
                info.output_width = width;
                info.output_height = height;
                obs::obs_view_add2(view, &mut info)
            } else { obs::obs_view_add(view) };
            if video.is_null() {
                obs::obs_view_destroy(view);
                bail!("별도 영상 출력을 만들지 못했습니다.");
            }
            Ok(Self { view, video, holder: None })
        }
    }

    pub fn video(&self) -> *mut obs::video_t {
        self.video
    }

    /// 보여 줄 것을 바꾼다. 같은 것이면 건드리지 않는다.
    pub(crate) fn show(&self, source: Option<&Source>) {
        let wanted = source.map_or(ptr::null_mut(), Source::ptr);
        unsafe {
            let now = obs::obs_view_get_source(self.view, 0);
            if now != wanted {
                obs::obs_view_set_source(self.view, 0, wanted);
            }
            if !now.is_null() {
                obs::obs_source_release(now);
            }
        }
    }

    /// 소스 하나를 화면 가득(비율은 지키며) 보여 준다.
    fn show_wrapped(&mut self, source: &Source) -> anyhow::Result<()> {
        let holder = unsafe {
            let scene = obs::obs_scene_create_private(c"vcam_source".as_ptr());
            if scene.is_null() {
                bail!("가상 카메라 화면을 만들지 못했습니다.");
            }
            let holder = Source::from_owned(obs::obs_scene_get_source(scene))
                .ok_or_else(|| anyhow!("가상 카메라 화면을 만들지 못했습니다."))?;
            let item = obs::obs_scene_add(scene, source.ptr());
            if !item.is_null() {
                let (w, h) = holder.size();
                obs::obs_sceneitem_set_bounds_type(item, obs::obs_bounds_type_OBS_BOUNDS_SCALE_INNER);
                obs::obs_sceneitem_set_bounds_alignment(item, 0);
                obs::obs_sceneitem_set_bounds(item, &v2(w as f32, h as f32));
            }
            holder
        };
        self.show(Some(&holder));
        self.holder = Some(holder);
        Ok(())
    }
}

impl Drop for CameraView {
    fn drop(&mut self) {
        unsafe {
            obs::obs_view_remove(self.view);
            obs::obs_view_set_source(self.view, 0, ptr::null_mut());
            obs::obs_view_destroy(self.view);
        }
    }
}

impl Engine {
    /// 가상 카메라로 내보내도록 정해 둔 것.
    pub fn camera_output(&self) -> CameraOutput {
        config()
    }

    fn camera_target(&self, config: &CameraOutput) -> anyhow::Result<Source> {
        match config.kind.as_str() {
            "preview" => self.scenes.get(self.current).cloned().ok_or_else(|| anyhow!("장면이 없습니다.")),
            "scene" => self
                .scenes
                .iter()
                .find(|s| s.name() == config.name)
                .cloned()
                .ok_or_else(|| anyhow!("'{}' 장면이 없습니다. 가상 카메라 설정을 확인해 주세요.", config.name)),
            _ => Source::by_name(&config.name)
                .filter(Source::has_video)
                .ok_or_else(|| anyhow!("'{}' 소스가 없습니다. 가상 카메라 설정을 확인해 주세요.", config.name)),
        }
    }

    fn camera_view_for(&self, config: &CameraOutput) -> anyhow::Result<Option<CameraView>> {
        if config.is_program() {
            return Ok(None);
        }
        let target = self.camera_target(config)?;
        let mut view = CameraView::new()?;
        match config.kind.as_str() {
            "source" => view.show_wrapped(&target)?,
            _ => view.show(Some(&target)),
        }
        Ok(Some(view))
    }

    /// 가상 카메라로 내보낼 것을 정한다. 켜져 있는 동안에도 바꿀 수 있지만, 방송 화면과 그 밖의 것
    /// 사이를 오갈 때는 영상 줄기가 달라지므로 가상 카메라를 껐다 켠다.
    pub fn set_camera_output(&mut self, config: CameraOutput) -> anyhow::Result<()> {
        if !config.is_program() {
            // 이름이 맞는지 먼저 본다.
            self.camera_target(&config)?;
        }
        let before = config_swap(config.clone());
        if !self.outputs.camera_active() || before == config {
            return Ok(());
        }
        if before.is_program() != config.is_program() || config.kind == "source" || before.kind == "source" {
            self.outputs.camera(false)?;
            return self.switch_camera(true);
        }
        self.sync_camera();
        Ok(())
    }

    /// 가상 카메라를 켜거나 끈다. 켤 때 정해 둔 것(방송 화면, 미리보기, 장면, 소스)을 내보낸다.
    pub(crate) fn switch_camera(&mut self, enabled: bool) -> anyhow::Result<()> {
        if !enabled {
            return self.outputs.camera(false);
        }
        let view = self.camera_view_for(&config())?;
        self.outputs.camera_with(view)
    }

    /// 미리보기 장면을 내보내는 중이면 장면이 바뀔 때 따라간다. 장면 하나를 내보내는 중에도
    /// 그 장면을 다시 찾아 건다(장면 묶음을 다시 불러왔을 때).
    pub(crate) fn sync_camera(&self) {
        let Some(view) = self.outputs.camera_view() else {
            return;
        };
        let config = config();
        if matches!(config.kind.as_str(), "preview" | "scene") {
            view.show(self.camera_target(&config).ok().as_ref());
        }
    }
}

fn config_swap(new: CameraOutput) -> CameraOutput {
    let mut guard = CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    guard.replace(new).unwrap_or_default()
}
