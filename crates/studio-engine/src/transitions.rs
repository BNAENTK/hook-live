//! 장면 전환: 이름 붙인 전환 목록, 장면별 전환, T 바, 빠른 전환, 스튜디오 모드 옵션.
//!
//! OBS 처럼 전환을 이름으로 여러 개 둔다. 설정할 것이 없는 종류(자르기, 페이드)는 늘 하나씩 있고,
//! 스팅어·슬라이드처럼 설정이 있는 종류는 이름을 붙여 원하는 만큼 만든다. 목록과 지금 고른 전환,
//! 빠른 전환은 장면 묶음 파일에 OBS 와 같은 이름(`transitions`, `current_transition`,
//! `transition_duration`, `quick_transitions`)으로 적는다.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::raw::{cs, enum_ids, obs, Data, DataArray, Source};
use crate::{display_name, props, Engine, KindDto, PropsDto, TransitionDto, TRANSITIONS};

/// T 바의 끝 값. OBS 의 프런트엔드 API 가 쓰는 범위(0~1023)와 같다.
pub const T_BAR_MAX: u32 = 1023;
/// T 바를 놓았을 때 끝에서 이만큼 안쪽이면 끝까지 간 것으로 친다(OBS 와 같이 전체의 1/10).
const T_BAR_CLAMP: u32 = T_BAR_MAX / 10;
/// 전환 시간의 한도(ms). OBS 의 입력 칸과 같다.
pub(crate) const MAX_MS: u32 = 20_000;

/// 장면마다 따로 정한 전환을 장면의 숨은 설정에 적어 두는 이름. OBS 와 같다.
const SCENE_TR: &str = "transition";
const SCENE_TR_MS: &str = "transition_duration";
/// 예전 판이 쓰던 이름(전환 종류로 적었다). 불러올 때 위의 이름으로 옮긴다.
const OLD_SCENE_TR_KIND: &str = "hook_transition_kind";
const OLD_SCENE_TR_MS: &str = "hook_transition_ms";

/// 전환이 끝난 횟수. libobs 의 `transition_stop` 신호가 올 때마다 오른다.
static STOPS: AtomicU64 = AtomicU64::new(0);
/// T 바의 지금 자리(0~1023). 엔진 잠금 없이 읽는다.
static TBAR: AtomicU32 = AtomicU32::new(0);

/// 영상 스레드에서 불린다. 엔진 잠금을 잡지 않고 수만 센다.
unsafe extern "C" fn on_stop(_data: *mut c_void, _call: *mut obs::calldata_t) {
    STOPS.fetch_add(1, Ordering::SeqCst);
}

/// 전환이 끝난 횟수. 앞서 본 값과 다르면 그 사이에 전환이 하나 이상 끝난 것이다.
/// 엔진 잠금 없이 부를 수 있다.
pub fn transition_stops() -> u64 {
    STOPS.load(Ordering::SeqCst)
}

/// T 바의 지금 자리(0~1023). 엔진 잠금 없이 부를 수 있다.
pub fn tbar_position() -> u32 {
    TBAR.load(Ordering::SeqCst)
}

/// 이름 붙인 전환 하나. 이름은 libobs 소스의 이름 그대로다.
pub(crate) struct Named {
    pub source: Source,
    /// 세로 화면용 짝. 세로 화면을 켰을 때 처음 쓰면서 만든다.
    twin: Option<Source>,
}

impl Named {
    fn create(kind: &str, name: &str, settings: Option<&Data>) -> anyhow::Result<Self> {
        let source = Source::create_private(kind, name, settings)
            .ok_or_else(|| anyhow!("전환 효과를 만들지 못했습니다."))?;
        unsafe {
            // T 바를 움직일 때 화면이 손을 부드럽게 따라오게 한다(OBS 와 같은 값).
            obs::obs_transition_set_manual_torque(source.ptr(), 8.0, 0.05);
            obs::signal_handler_connect(
                obs::obs_source_get_signal_handler(source.ptr()),
                c"transition_stop".as_ptr(),
                Some(on_stop),
                ptr::null_mut(),
            );
        }
        Ok(Self { source, twin: None })
    }

    pub fn name(&self) -> String {
        self.source.name()
    }

    /// 세로 화면에 걸 짝. 설정은 가로 쪽과 같게 맞춘다.
    fn twin(&mut self, width: u32, height: u32) -> anyhow::Result<Source> {
        if self.twin.is_none() {
            let settings = self.source.settings();
            let twin = Source::create_private(&self.source.id(), &format!("{} (세로)", self.name()), Some(&settings))
                .ok_or_else(|| anyhow!("세로 전환 효과를 만들지 못했습니다."))?;
            unsafe { obs::obs_transition_set_manual_torque(twin.ptr(), 8.0, 0.05) };
            self.twin = Some(twin);
        }
        let twin = self.twin.clone().expect("방금 채웠다");
        unsafe { obs::obs_transition_set_size(twin.ptr(), width, height) };
        Ok(twin)
    }
}

impl Drop for Named {
    fn drop(&mut self) {
        unsafe {
            obs::signal_handler_disconnect(
                obs::obs_source_get_signal_handler(self.source.ptr()),
                c"transition_stop".as_ptr(),
                Some(on_stop),
                ptr::null_mut(),
            );
        }
    }
}

/// 화면에 보여 줄 전환 하나.
#[derive(Serialize, Clone)]
pub struct TransitionInfo {
    pub name: String,
    pub kind: String,
    /// 종류를 쉬운 말로 적은 것.
    pub kind_name: String,
    /// 설정 항목이 있는지. 있는 것만 이름을 바꾸거나 지울 수 있다(OBS 와 같다).
    pub configurable: bool,
    /// 걸리는 시간이 전환 스스로 정해져 있는지(스팅어). 그러면 시간 칸은 먹지 않는다.
    pub fixed: bool,
}

/// 빠른 전환 단추 하나.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct QuickTransition {
    pub id: u32,
    /// 쓸 전환의 이름.
    pub name: String,
    pub ms: u32,
    /// 검은 화면으로 서서히 넘어갔다가, 다시 누르면 돌아온다.
    pub fade_to_black: bool,
}

/// 스튜디오 모드에서 장면을 넘길 때의 선택. OBS 의 같은 이름 옵션과 뜻이 같다.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct StudioOptions {
    /// 전환 뒤 미리보기와 방송 장면을 맞바꾼다.
    pub swap_scenes: bool,
    /// 방송에는 장면의 사본을 내보낸다. 미리보기에서 고친 것이 넘기기 전에는 방송에 나가지 않는다.
    pub duplicate_scene: bool,
    /// 사본을 만들 때 소스도 따로 복제한다. 소스 설정을 고쳐도 넘기기 전에는 방송에 나가지 않는다.
    pub duplicate_sources: bool,
}

impl Default for StudioOptions {
    fn default() -> Self {
        Self {
            swap_scenes: true,
            duplicate_scene: true,
            duplicate_sources: false,
        }
    }
}

/// 화면이 그릴 전환·스튜디오 모드 상태.
#[derive(Serialize)]
pub struct StudioDto {
    pub transitions: Vec<TransitionInfo>,
    /// 지금 고른 기본 전환의 이름.
    pub current: String,
    pub quick: Vec<QuickTransition>,
    pub options: StudioOptions,
    /// T 바의 자리(0~1023)와, T 바로 넘기는 중인지.
    pub tbar: u32,
    pub tbar_active: bool,
    /// 검은 화면으로 넘겨 둔 상태인지.
    pub black: bool,
}

/// 엔진이 들고 있는 전환 상태.
#[derive(Default)]
pub(crate) struct State {
    pub list: Vec<Named>,
    /// 기본 전환의 이름. 장면에 따로 정한 전환이 없으면 이것을 쓴다.
    pub current: String,
    /// 지금 출력 자리에 걸려 있는 전환의 이름.
    installed: String,
    quick: Vec<QuickTransition>,
    options: StudioOptions,
    /// T 바로 넘기는 중이면 넘어갈 장면 번호.
    tbar: Option<usize>,
    pub(crate) black: bool,
    /// 방송에 내보내는 장면 사본. 같은 장면을 다시 걸 때 새로 만들지 않고 이것을 쓴다.
    shown: Option<Shown>,
    /// 전환이 끝나면 미리보기로 돌릴 장면(uuid). "맞바꾸기"는 OBS 처럼 전환이 끝난 뒤에 한다.
    swap: Option<String>,
    /// T 바로 넘기기 전에 나가던 사본. 넘기다 되돌리면 이것이 다시 "내보내는 사본"이 된다.
    tbar_back: Option<Shown>,
    /// 장면 묶음 파일에 전환 목록이 들어 있었는지. 없던 파일(예전 판)은 설정 파일에 있던 값을 쓴다.
    from_file: bool,
    /// 예전 판이 설정 파일에 적어 두던 전환: (종류, 시간, 종류별 설정 JSON).
    legacy: Option<(String, u32, HashMap<String, String>)>,
}

/// 방송에 내보내는 장면 사본.
pub(crate) struct Shown {
    /// 원래 장면의 uuid.
    uuid: String,
    copy: Source,
}

fn kind_name(kind: &str) -> String {
    TRANSITIONS
        .iter()
        .find(|(id, _)| *id == kind)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| display_name(kind))
}

fn registered(kind: &str) -> bool {
    enum_ids(obs::obs_enum_transition_types).iter().any(|id| id == kind)
}

/// OBS 가 영어로 저장한 기본 전환 이름을 종류로 바꾼다. 다른 말로 쓰던 장면 모음을 읽을 때 쓴다.
fn alias_kind(name: &str) -> Option<&'static str> {
    match name {
        "Cut" | "자르기" | "바로 바꾸기" => Some("cut_transition"),
        "Fade" | "페이드" | "서서히" => Some("fade_transition"),
        _ => None,
    }
}

fn default_quick() -> Vec<(&'static str, bool)> {
    vec![("cut_transition", false), ("fade_transition", false), ("fade_transition", true)]
}

impl Engine {
    // ── 넘기기 ────────────────────────────────────────────────────────

    pub(crate) fn transition_to(tr: &Source, scene: Option<&Source>, kind: &str, ms: u32, animate: bool) {
        let target = scene.map_or(ptr::null_mut(), Source::ptr);
        unsafe {
            let timed = ms > 0 || obs::obs_transition_fixed(tr.ptr());
            let animated = animate
                && kind != "cut_transition"
                && timed
                && obs::obs_transition_start(tr.ptr(), obs::obs_transition_mode_OBS_TRANSITION_MODE_AUTO, ms, target);
            if !animated {
                obs::obs_transition_set(tr.ptr(), target);
            }
        }
    }

    /// 이 장면으로 넘어올 때만 쓰도록 따로 정해 둔 전환: (이름, 시간).
    fn scene_override(&self, scene: &Source) -> Option<(String, u32)> {
        let private = scene.private_settings();
        let name = private.get_str(SCENE_TR);
        let named = self.tr.list.iter().find(|t| t.name() == name)?;
        let ms = private.get_int(SCENE_TR_MS).clamp(0, MAX_MS as i64) as u32;
        // 시간을 적지 않은 파일(OBS 의 기본값)은 300ms 로 본다.
        let ms = if ms == 0 && named.source.kind() != "cut_transition" { 300 } else { ms };
        Some((name, ms))
    }

    /// 장면의 사본을 만든다. 소스까지 따로 복제할지는 스튜디오 모드 옵션을 따른다.
    fn duplicate(&self, scene: &Source) -> Option<Source> {
        let how = match self.tr.options.duplicate_sources {
            true => obs::obs_scene_duplicate_type_OBS_SCENE_DUP_PRIVATE_COPY,
            false => obs::obs_scene_duplicate_type_OBS_SCENE_DUP_PRIVATE_REFS,
        };
        unsafe {
            let copy = obs::obs_scene_duplicate(obs::obs_scene_from_source(scene.ptr()), cs(&scene.name()).as_ptr(), how);
            if copy.is_null() {
                return None;
            }
            // 장면과 그 소스는 같은 참조 수를 쓴다. 방금 받은 참조를 그대로 넘겨받는다.
            Source::from_owned(obs::obs_scene_get_source(copy))
        }
    }

    /// 내보내던 사본을 놓는다. 사본은 소스를 붙잡고 있으므로 장면과 소스를 지우기 전에 불러야 한다.
    pub(crate) fn drop_copies(&mut self) {
        self.tr.shown = None;
        self.tr.tbar_back = None;
    }

    /// 방송에 내보낼 것. 스튜디오 모드에서 "장면 복제"를 켰으면 장면의 사본이다.
    ///
    /// `fresh` 가 아니면 같은 장면에 대해 내보내던 사본을 그대로 쓴다. 되돌리기나 장면 지우기처럼 방송 화면을
    /// 다시 걸기만 하는 일에서 사본을 새로 만들면, 아직 넘기지 않은 편집이 방송에 올라가 버린다.
    fn program_source(&mut self, idx: usize, fresh: bool) -> Option<Source> {
        let scene = self.scenes.get(idx)?.clone();
        if self.program.is_none() || !self.tr.options.duplicate_scene {
            self.tr.shown = None;
            return Some(scene);
        }
        let uuid = scene.uuid();
        if !fresh {
            if let Some(shown) = self.tr.shown.as_ref().filter(|s| s.uuid == uuid) {
                return Some(shown.copy.clone());
            }
        }
        let Some(copy) = self.duplicate(&scene) else {
            self.tr.shown = None;
            return Some(scene);
        };
        self.tr.shown = Some(Shown { uuid, copy: copy.clone() });
        Some(copy)
    }

    /// 지금 방송 장면을 출력에 건다. `animate` 면 전환 효과로 넘어간다.
    pub(crate) fn apply_program(&mut self, animate: bool) {
        let program = self.program_index();
        let (name, ms) = self
            .scenes
            .get(program)
            .and_then(|scene| self.scene_override(scene))
            .unwrap_or_else(|| (self.tr.current.clone(), self.transition_ms));
        self.run_transition(&name, ms, animate);
    }

    /// `name` 전환으로 지금 방송 장면을 내보낸다.
    fn run_transition(&mut self, name: &str, ms: u32, animate: bool) {
        self.tr.tbar = None;
        self.tr.black = false;
        self.check_fixed();
        TBAR.store(0, Ordering::SeqCst);
        let program = self.program_index();
        if animate || self.transition.is_none() {
            if let Err(e) = self.install_named(name) {
                log::warn!("전환 효과를 걸지 못했다: {e:#}");
            }
        }
        let kind = self.installed_kind.clone();
        if let Some(shown) = self.program_source(program, animate) {
            if let Some(tr) = &self.transition {
                Self::transition_to(tr, Some(&shown), &kind, ms, animate);
            } else {
                unsafe { obs::obs_set_output_source(0, shown.ptr()) };
            }
        }
        if let Some(v) = &self.vertical {
            // 세로 짝은 사본을 만들지 않는다. 사본(비공개 장면)은 어느 캔버스에도 속하지 않아 주 캔버스 크기로
            // 그려진다. 세로 캔버스에 넣으면 크기는 맞지만, libobs 32.1 이 비공개 장면을 지울 때 캔버스의 표를
            // 제대로 정리하지 못해 장면 묶음을 다시 불러오다 프로그램이 죽는다(실제로 겪었다).
            if let Some(scene) = self.vertical_scene(program) {
                Self::transition_to(&v.transition, Some(&scene), &kind, ms, animate);
            }
        }
        self.sync_shared();
    }

    /// 지금 장면이 넘어가는 중인지.
    pub fn transitioning(&self) -> bool {
        // 걸린 시간으로 따지면 넘기기 시작한 첫 프레임에는 0 이라 놓친다. libobs 의 표시를 그대로 읽는다.
        self.transition
            .as_ref()
            .is_some_and(|tr| unsafe { obs::obs_transition_is_active(tr.ptr()) })
    }

    /// 스튜디오 모드에서 미리보기 장면을 방송으로 넘긴다.
    pub fn take_scene(&mut self) -> anyhow::Result<()> {
        self.take_with(None)
    }

    /// `with` 가 있으면 그 전환과 시간으로, 없으면 장면에 정해 둔 전환이나 기본 전환으로 넘긴다.
    fn take_with(&mut self, with: Option<(String, u32)>) -> anyhow::Result<()> {
        let previous = self.program.ok_or_else(|| anyhow!("스튜디오 모드가 꺼져 있습니다."))?;
        self.scene_at(self.current)?;
        // 넘어가는 중에는 새로 넘기지 않는다(OBS 와 같다).
        if self.transitioning() {
            return Ok(());
        }
        let target = self.current;
        // 같은 장면이어도 사본을 내보내는 중이면 미리보기에서 고친 것을 올려야 한다.
        if previous == target && !self.tr.options.duplicate_scene && !self.tr.black {
            return Ok(());
        }
        self.program = Some(target);
        // 맞바꾸기는 전환이 끝난 뒤에 한다(OBS 와 같다). 넘어가는 동안 미리보기는 넘기는 장면을 그대로 보여 준다.
        self.tr.swap = (self.tr.options.swap_scenes && previous != target)
            .then(|| self.scenes.get(previous).map(Source::uuid))
            .flatten();
        match with {
            Some((name, ms)) => self.run_transition(&name, ms, true),
            None => self.apply_program(true),
        }
        // 자르기처럼 바로 끝나는 전환이면 여기서 곧바로 맞바꾼다.
        self.settle_transition();
        Ok(())
    }

    /// 전환이 끝났으면 미뤄 둔 "맞바꾸기"를 한다. 미리보기 장면이 바뀌었으면 true.
    /// 넘긴 직후와, 프로그램이 짧은 간격으로 부르는 [`Engine::frontend_sync`] 에서 부른다.
    pub fn settle_transition(&mut self) -> bool {
        if self.tr.swap.is_none() || self.tr.tbar.is_some() || self.transitioning() {
            return false;
        }
        let Some(uuid) = self.tr.swap.take() else {
            return false;
        };
        if self.program.is_none() {
            return false;
        }
        match self.scenes.iter().position(|s| s.uuid() == uuid) {
            Some(idx) if idx != self.current => {
                self.current = idx;
                self.selected = 0;
                self.sync_shared();
                true
            }
            _ => false,
        }
    }

    // ── 전환 목록 ─────────────────────────────────────────────────────

    /// 엔진을 켤 때 한 번 부른다. 설정할 것이 없는 종류(자르기, 페이드)를 하나씩 만들고 페이드를 고른다.
    pub(crate) fn init_transitions(&mut self) -> anyhow::Result<()> {
        for kind in enum_ids(obs::obs_enum_transition_types) {
            if unsafe { obs::obs_is_source_configurable(cs(&kind).as_ptr()) } {
                continue;
            }
            self.tr.list.push(Named::create(&kind, &display_name(&kind), None)?);
        }
        self.reset_quick();
        self.transition_ms = 300;
        self.set_transition("fade_transition", 300)
    }

    fn reset_quick(&mut self) {
        self.tr.quick.clear();
        for (kind, black) in default_quick() {
            if let Some(name) = self.tr.list.iter().find(|t| t.source.kind() == kind).map(Named::name) {
                let id = self.next_quick_id();
                self.tr.quick.push(QuickTransition { id, name, ms: 300, fade_to_black: black });
            }
        }
    }

    fn next_quick_id(&self) -> u32 {
        self.tr.quick.iter().map(|q| q.id).max().unwrap_or(0) + 1
    }

    /// 엔진을 내릴 때 전환을 모두 놓는다.
    pub(crate) fn drop_transitions(&mut self) {
        self.tr.list.clear();
    }

    /// 전환들이 붙잡고 있는 장면을 모두 놓게 한다. 장면을 다 지우기 전에 부른다.
    pub(crate) fn release_transition_scenes(&mut self) {
        self.tr.tbar = None;
        self.tr.black = false;
        TBAR.store(0, Ordering::SeqCst);
        for named in &self.tr.list {
            unsafe {
                obs::obs_transition_clear(named.source.ptr());
                if let Some(twin) = &named.twin {
                    obs::obs_transition_clear(twin.ptr());
                }
            }
        }
    }

    /// 세로 화면을 끌 때 세로 짝 전환을 모두 놓는다. 다시 켜면 새로 만든다.
    pub(crate) fn drop_twins(&mut self) {
        for named in &mut self.tr.list {
            named.twin = None;
        }
    }

    fn named_index(&self, name: &str) -> Option<usize> {
        self.tr.list.iter().position(|t| t.name() == name)
    }

    /// 이름이나 종류를 전환 이름으로 바꾼다. 종류로 불렀는데 그 종류의 전환이 아직 없으면 하나 만든다.
    fn resolve_transition(&mut self, name_or_kind: &str) -> anyhow::Result<String> {
        if self.named_index(name_or_kind).is_some() {
            return Ok(name_or_kind.to_string());
        }
        let kind = alias_kind(name_or_kind).unwrap_or(name_or_kind);
        if let Some(found) = self.tr.list.iter().find(|t| t.source.kind() == kind) {
            return Ok(found.name());
        }
        if !registered(kind) {
            bail!("'{name_or_kind}' 전환이 없습니다.");
        }
        self.add_transition(kind, "")
    }

    fn info(named: &Named) -> TransitionInfo {
        let kind = named.source.kind();
        TransitionInfo {
            name: named.name(),
            kind_name: kind_name(&kind),
            configurable: unsafe { obs::obs_source_configurable(named.source.ptr()) },
            fixed: unsafe { obs::obs_transition_fixed(named.source.ptr()) },
            kind,
        }
    }

    /// 전환 목록.
    pub fn transitions(&self) -> Vec<TransitionInfo> {
        self.tr.list.iter().map(Self::info).collect()
    }

    /// 전환 전체: (이름, libobs 소스). 프런트엔드 API 가 플러그인에 내줄 때 쓴다.
    #[allow(dead_code)]
    pub(crate) fn transition_list(&self) -> Vec<(String, Source)> {
        self.tr.list.iter().map(|t| (t.name(), t.source.clone())).collect()
    }

    /// 전환 이름 목록.
    pub fn transition_names(&self) -> Vec<String> {
        self.tr.list.iter().map(Named::name).collect()
    }

    /// 이름으로 전환의 libobs 소스를 찾는다.
    pub(crate) fn transition_source(&self, name: &str) -> Option<Source> {
        self.named_index(name).map(|idx| self.tr.list[idx].source.clone())
    }

    /// 지금 고른 기본 전환의 이름.
    pub fn current_transition(&self) -> String {
        self.tr.current.clone()
    }

    /// 기본 전환을 이름으로 고른다(종류 이름을 넘겨도 된다).
    pub fn set_current_transition(&mut self, name: &str) -> anyhow::Result<()> {
        let ms = self.transition_ms;
        self.set_transition(name, ms)
    }

    /// 기본 전환에 걸리는 시간(ms)을 정한다.
    pub fn set_transition_ms(&mut self, ms: u32) {
        self.transition_ms = ms.min(MAX_MS);
    }

    pub fn transition_kinds(&self) -> Vec<KindDto> {
        let registered = enum_ids(obs::obs_enum_transition_types);
        let mut out: Vec<KindDto> = TRANSITIONS
            .iter()
            .filter(|(id, _)| registered.iter().any(|r| r == id))
            .map(|(id, name)| KindDto {
                id: (*id).into(),
                name: (*name).into(),
                hint: String::new(),
            })
            .collect();
        // 플러그인이 더한 전환은 플러그인이 붙인 이름으로 뒤에 붙인다.
        for id in registered {
            if !TRANSITIONS.iter().any(|(known, _)| *known == id) {
                out.push(KindDto {
                    name: display_name(&id),
                    id,
                    hint: "플러그인".into(),
                });
            }
        }
        out
    }

    /// 지금의 기본 전환: (종류, 걸리는 시간 ms).
    pub fn transition(&self) -> (String, u32) {
        (self.transition_kind.clone(), self.transition_ms)
    }

    /// 기본 전환을 정한다. 장면에 따로 정한 전환이 없으면 이것으로 넘어간다.
    /// `name` 은 전환 이름이고, 종류 이름을 넘기면 그 종류의 첫 전환을 고른다.
    pub fn set_transition(&mut self, name: &str, ms: u32) -> anyhow::Result<()> {
        let name = self.resolve_transition(name)?;
        self.install_named(&name)?;
        self.transition_kind = self.installed_kind.clone();
        self.transition_ms = ms.min(MAX_MS);
        self.tr.current = name;
        Ok(())
    }

    /// 전환을 하나 더 만든다. 이름을 비우면 종류 이름으로 짓는다. 지은 이름을 돌려준다.
    pub fn add_transition(&mut self, kind: &str, name: &str) -> anyhow::Result<String> {
        if !registered(kind) {
            bail!("그런 전환 효과가 없습니다.");
        }
        // 설정이 없는 전환(자르기, 페이드)은 처음부터 하나씩 들어 있고 더 만들 수 없다(OBS 와 같다).
        // 만들게 두면 이름을 바꾸지도 지우지도 못하는 전환이 목록에 남는다.
        if !unsafe { obs::obs_is_source_configurable(cs(kind).as_ptr()) } {
            bail!("이 전환은 설정이 없어 하나만 둘 수 있습니다.");
        }
        let base = match name.trim() {
            "" => display_name(kind),
            name => name.to_string(),
        };
        let name = if name.trim().is_empty() {
            // 이름을 맡겼으면 겹치지 않게 번호를 붙인다.
            (1..)
                .map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") })
                .find(|candidate| self.named_index(candidate).is_none())
                .expect("끝없는 번호")
        } else {
            if self.named_index(&base).is_some() {
                bail!("'{base}' 이름은 이미 쓰고 있습니다.");
            }
            base
        };
        self.tr.list.push(Named::create(kind, &name, None)?);
        Ok(name)
    }

    /// 전환의 이름을 바꾼다. 그 이름을 적어 둔 장면과 빠른 전환도 같이 고친다.
    pub fn rename_transition(&mut self, name: &str, to: &str) -> anyhow::Result<()> {
        let to = to.trim();
        if to.is_empty() {
            bail!("전환 이름을 넣어 주세요.");
        }
        let idx = self.named_index(name).ok_or_else(|| anyhow!("'{name}' 전환이 없습니다."))?;
        if to == name {
            return Ok(());
        }
        if self.named_index(to).is_some() {
            bail!("'{to}' 이름은 이미 쓰고 있습니다.");
        }
        if !unsafe { obs::obs_source_configurable(self.tr.list[idx].source.ptr()) } {
            bail!("기본 전환의 이름은 바꿀 수 없습니다.");
        }
        self.tr.list[idx].source.set_name(to);
        if self.tr.current == name {
            self.tr.current = to.to_string();
        }
        if self.tr.installed == name {
            self.tr.installed = to.to_string();
        }
        for quick in &mut self.tr.quick {
            if quick.name == name {
                quick.name = to.to_string();
            }
        }
        for scene in self.scenes.iter().chain(self.held.iter()) {
            let private = scene.private_settings();
            if private.get_str(SCENE_TR) == name {
                private.set_str(SCENE_TR, to);
            }
        }
        Ok(())
    }

    /// 전환을 지운다. 설정이 없는 기본 전환(자르기, 페이드)은 지울 수 없다.
    pub fn remove_transition(&mut self, name: &str) -> anyhow::Result<()> {
        let idx = self.named_index(name).ok_or_else(|| anyhow!("'{name}' 전환이 없습니다."))?;
        if !unsafe { obs::obs_source_configurable(self.tr.list[idx].source.ptr()) } {
            bail!("기본 전환은 지울 수 없습니다.");
        }
        if self.transitioning() {
            bail!("장면이 넘어가는 중입니다. 끝난 뒤에 지워 주세요.");
        }
        let fallback = self
            .tr
            .list
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != idx)
            .find(|(_, t)| t.source.kind() == "fade_transition")
            .or_else(|| self.tr.list.iter().enumerate().find(|(at, _)| *at != idx))
            .map(|(_, t)| t.name())
            .ok_or_else(|| anyhow!("전환은 하나 이상 있어야 합니다."))?;
        if self.tr.current == name {
            let ms = self.transition_ms;
            self.set_transition(&fallback, ms)?;
        } else if self.tr.installed == name {
            let current = self.tr.current.clone();
            self.install_named(&current)?;
        }
        self.tr.quick.retain(|q| q.name != name);
        self.tr.list.remove(idx);
        Ok(())
    }

    /// 출력 자리에 `name` 전환을 건다. 지금 나가고 있는 장면은 그대로 이어받는다.
    fn install_named(&mut self, name: &str) -> anyhow::Result<()> {
        if self.transition.is_some() && self.tr.installed == name {
            return Ok(());
        }
        let idx = self.named_index(name).ok_or_else(|| anyhow!("'{name}' 전환이 없습니다."))?;
        let tr = self.tr.list[idx].source.clone();
        let other = match self.vertical.as_ref().map(|v| (v.width, v.height)) {
            Some((w, h)) => Some(self.tr.list[idx].twin(w, h)?),
            None => None,
        };
        let program = self.program_index();
        unsafe {
            match &self.transition {
                // 보여 주던 장면(넘어가는 중이면 양쪽 다)을 새 전환이 넘겨받는다.
                Some(old) if old.ptr() != tr.ptr() => {
                    obs::obs_transition_swap_begin(tr.ptr(), old.ptr());
                    obs::obs_set_output_source(0, tr.ptr());
                    obs::obs_transition_swap_end(tr.ptr(), old.ptr());
                }
                Some(_) => {}
                None => {
                    if let Some(scene) = self.scenes.get(program) {
                        obs::obs_transition_set(tr.ptr(), scene.ptr());
                    }
                    obs::obs_set_output_source(0, tr.ptr());
                }
            }
        }
        if let (Some(other), Some(v)) = (other, self.vertical.as_mut()) {
            unsafe {
                if v.transition.ptr() != other.ptr() {
                    obs::obs_transition_swap_begin(other.ptr(), v.transition.ptr());
                    obs::obs_canvas_set_channel(v.canvas, 0, other.ptr());
                    obs::obs_transition_swap_end(other.ptr(), v.transition.ptr());
                }
            }
            v.transition = other;
        }
        self.installed_kind = tr.kind();
        self.tr.installed = name.to_string();
        self.transition = Some(tr);
        Ok(())
    }

    /// 세로 화면을 켤 때 그 캔버스에 걸 전환(지금 걸려 있는 전환의 세로 짝).
    pub(crate) fn installed_twin(&mut self, width: u32, height: u32) -> anyhow::Result<Source> {
        let idx = self
            .named_index(&self.tr.installed)
            .or_else(|| self.named_index(&self.tr.current))
            .or((!self.tr.list.is_empty()).then_some(0))
            .ok_or_else(|| anyhow!("세로 전환 효과를 만들지 못했습니다."))?;
        self.tr.list[idx].twin(width, height)
    }

    // ── 전환 설정 ─────────────────────────────────────────────────────

    /// 전환의 설정 항목(스팅어의 영상 파일, 닦아내기의 무늬 등). 이름으로 찾고, 종류 이름을 넘기면
    /// 그 종류의 첫 전환(없으면 잠깐 쓸 것)의 항목을 보여 준다.
    pub fn transition_props(&mut self, name: &str) -> anyhow::Result<PropsDto> {
        let source = match self.named_index(name) {
            Some(idx) => self.tr.list[idx].source.clone(),
            None => match self.tr.list.iter().find(|t| t.source.kind() == name) {
                Some(found) => found.source.clone(),
                // 없는 종류 이름으로도 libobs 는 빈 소스를 만들어 준다. 등록된 종류일 때만 만든다.
                None if registered(name) => Source::create_private(name, "전환 설정", None)
                    .ok_or_else(|| anyhow!("'{name}' 전환이 없습니다."))?,
                None => bail!("'{name}' 전환이 없습니다."),
            },
        };
        Ok(props::describe(&source))
    }

    /// 전환 설정을 고친다. 바뀐 설정 전체(JSON)를 같이 돌려준다. 설정은 장면 묶음에 저장된다.
    pub fn update_transition(
        &mut self,
        name: &str,
        patch: &serde_json::Value,
    ) -> anyhow::Result<(PropsDto, String)> {
        let name = self.resolve_transition(name)?;
        let idx = self.named_index(&name).ok_or_else(|| anyhow!("'{name}' 전환이 없습니다."))?;
        let source = self.tr.list[idx].source.clone();
        props::apply(&source, patch)?;
        let settings = source.settings();
        if let Some(twin) = &self.tr.list[idx].twin {
            twin.update(&settings);
        }
        Ok((props::describe(&source), settings.json()))
    }

    /// 전환 설정 화면의 단추를 누른다.
    pub fn click_transition_button(&mut self, name: &str, prop: &str) -> anyhow::Result<PropsDto> {
        let idx = self.named_index(name).ok_or_else(|| anyhow!("'{name}' 전환이 없습니다."))?;
        let source = self.tr.list[idx].source.clone();
        props::click(&source, prop)?;
        if let Some(twin) = &self.tr.list[idx].twin {
            twin.update(&source.settings());
        }
        Ok(props::describe(&source))
    }

    // ── 장면별 전환 ───────────────────────────────────────────────────

    /// `idx` 장면으로 넘어올 때만 쓰는 전환. 없으면 기본 전환을 쓴다.
    pub fn scene_transition(&self, idx: usize) -> anyhow::Result<Option<TransitionDto>> {
        Ok(self.scene_override(self.scene_at(idx)?).map(|(name, ms)| TransitionDto {
            kind: self.transition_source(&name).map(|s| s.kind()).unwrap_or_default(),
            name,
            ms,
        }))
    }

    /// 장면에 전환을 따로 정한다. `name` 은 전환 이름(종류 이름도 받는다). `None` 이면 기본 전환을 쓴다.
    pub fn set_scene_transition(&mut self, idx: usize, name: Option<&str>, ms: u32) -> anyhow::Result<()> {
        let scene = self.scene_at(idx)?.clone();
        let private = scene.private_settings();
        match name.filter(|k| !k.is_empty()) {
            Some(name) => {
                let name = self.resolve_transition(name)?;
                private.set_str(SCENE_TR, &name);
                private.set_int(SCENE_TR_MS, ms.min(MAX_MS) as i64);
            }
            None => {
                private.erase(SCENE_TR);
                private.erase(SCENE_TR_MS);
            }
        }
        private.erase(OLD_SCENE_TR_KIND);
        private.erase(OLD_SCENE_TR_MS);
        Ok(())
    }

    // ── T 바 ──────────────────────────────────────────────────────────

    /// T 바의 지금 자리(0~1023).
    pub fn tbar(&self) -> u32 {
        tbar_position()
    }

    fn set_manual_time(&self, t: f32) {
        unsafe {
            if let Some(tr) = &self.transition {
                obs::obs_transition_set_manual_time(tr.ptr(), t);
            }
            if let Some(v) = &self.vertical {
                obs::obs_transition_set_manual_time(v.transition.ptr(), t);
            }
        }
    }

    /// T 바를 `pos`(0~1023)로 옮긴다. 처음 움직일 때 미리보기 장면으로 가는 전환을 손으로 넘기는
    /// 방식으로 시작하고, 그 뒤로는 자리만 바꾼다. 스튜디오 모드에서만 된다.
    pub fn set_tbar(&mut self, pos: u32) -> anyhow::Result<()> {
        let pos = pos.min(T_BAR_MAX);
        let from = self.program.ok_or_else(|| anyhow!("T 바는 스튜디오 모드에서 씁니다."))?;
        if self.tr.tbar.is_none() {
            if self.transitioning() {
                return Ok(());
            }
            let target = self.current;
            let scene = self.scene_at(target)?.clone();
            if target == from && !self.tr.options.duplicate_scene {
                return Ok(());
            }
            let (name, ms) = self
                .scene_override(&scene)
                .unwrap_or_else(|| (self.tr.current.clone(), self.transition_ms));
            self.install_named(&name)?;
            self.tr.black = false;
            // 넘기다 되돌리면 지금 나가던 사본으로 돌아가야 하므로, 새 사본을 만들기 전에 잡아 둔다.
            let before = self.tr.shown.take();
            let Some(shown) = self.program_source(target, true) else {
                self.tr.shown = before;
                return Ok(());
            };
            let manual = obs::obs_transition_mode_OBS_TRANSITION_MODE_MANUAL;
            let started = match &self.transition {
                Some(tr) => unsafe { obs::obs_transition_start(tr.ptr(), manual, ms, shown.ptr()) },
                None => false,
            };
            if !started {
                self.tr.shown = before;
                return Ok(());
            }
            if let Some(v) = &self.vertical {
                if let Some(scene) = self.vertical_scene(target) {
                    unsafe { obs::obs_transition_start(v.transition.ptr(), manual, ms, scene.ptr()) };
                }
            }
            self.tr.tbar_back = before;
            self.tr.tbar = Some(target);
        }
        self.set_manual_time(pos as f32 / T_BAR_MAX as f32);
        TBAR.store(pos, Ordering::SeqCst);
        Ok(())
    }

    /// T 바에서 손을 뗐다. 끝 가까이면 끝까지 넘기고, 처음 가까이면 되돌린다. 가운데면 그대로 둔다.
    pub fn release_tbar(&mut self) -> anyhow::Result<()> {
        let Some(target) = self.tr.tbar else {
            TBAR.store(0, Ordering::SeqCst);
            return Ok(());
        };
        let pos = tbar_position();
        if T_BAR_MAX - pos <= T_BAR_CLAMP {
            self.set_manual_time(1.0);
            let previous = self.program_index();
            if target < self.scenes.len() {
                self.program = self.program.map(|_| target);
                if self.tr.options.swap_scenes && previous != target && self.current == target {
                    self.current = previous;
                    self.selected = 0;
                }
            }
            self.tr.tbar_back = None;
        } else if pos <= T_BAR_CLAMP {
            // 방송에는 넘기기 전의 사본이 그대로 남는다.
            self.tr.shown = self.tr.tbar_back.take();
            // 넘기다 만 것을 없던 일로 한다: 보여 주던 장면만 남긴다.
            unsafe {
                let back = |tr: &Source| {
                    let showing = Source::from_owned(obs::obs_transition_get_source(
                        tr.ptr(),
                        obs::obs_transition_target_OBS_TRANSITION_SOURCE_A,
                    ));
                    if let Some(showing) = showing {
                        obs::obs_transition_set(tr.ptr(), showing.ptr());
                    }
                };
                if let Some(tr) = &self.transition {
                    back(tr);
                }
                if let Some(v) = &self.vertical {
                    back(&v.transition);
                }
            }
        } else {
            return Ok(());
        }
        self.tr.tbar = None;
        TBAR.store(0, Ordering::SeqCst);
        self.check_fixed();
        self.sync_shared();
        Ok(())
    }

    // ── 빠른 전환 ─────────────────────────────────────────────────────

    pub fn quick_transitions(&self) -> Vec<QuickTransition> {
        self.tr.quick.clone()
    }

    /// 빠른 전환 단추를 하나 더한다. 그 번호를 돌려준다.
    pub fn add_quick_transition(&mut self, name: &str, ms: u32, fade_to_black: bool) -> anyhow::Result<u32> {
        let name = self.resolve_transition(name)?;
        let id = self.next_quick_id();
        self.tr.quick.push(QuickTransition { id, name, ms: ms.min(MAX_MS), fade_to_black });
        Ok(id)
    }

    pub fn remove_quick_transition(&mut self, id: u32) -> anyhow::Result<()> {
        let before = self.tr.quick.len();
        self.tr.quick.retain(|q| q.id != id);
        if self.tr.quick.len() == before {
            bail!("그런 빠른 전환이 없습니다.");
        }
        Ok(())
    }

    pub fn set_quick_transition_ms(&mut self, id: u32, ms: u32) -> anyhow::Result<()> {
        let quick = self.tr.quick.iter_mut().find(|q| q.id == id).ok_or_else(|| anyhow!("그런 빠른 전환이 없습니다."))?;
        quick.ms = ms.min(MAX_MS);
        Ok(())
    }

    /// 빠른 전환 단추를 누른다. 스튜디오 모드에서 미리보기 장면을 그 전환과 시간으로 넘긴다.
    pub fn trigger_quick_transition(&mut self, id: u32) -> anyhow::Result<()> {
        let quick = self.tr.quick.iter().find(|q| q.id == id).cloned().ok_or_else(|| anyhow!("그런 빠른 전환이 없습니다."))?;
        if self.program.is_none() {
            bail!("빠른 전환은 스튜디오 모드에서 씁니다.");
        }
        if self.named_index(&quick.name).is_none() {
            bail!("'{}' 전환이 없습니다. 빠른 전환을 다시 만들어 주세요.", quick.name);
        }
        if !quick.fade_to_black {
            return self.take_with(Some((quick.name, quick.ms)));
        }
        if self.transitioning() {
            return Ok(());
        }
        if self.tr.black {
            // 검은 화면에서 방송 장면으로 돌아온다.
            self.run_transition(&quick.name, quick.ms, true);
            return Ok(());
        }
        // OBS 처럼 미리보기 장면을 방송 장면으로 삼고 화면만 검게 한다. 다시 누르면 그 장면이 나온다.
        // OBS 는 이때 미리보기와 방송 장면을 맞바꾸지 않는다.
        let target = self.current;
        self.scene_at(target)?;
        self.program = Some(target);
        self.tr.swap = None;
        self.tr.shown = None;
        self.tr.tbar = None;
        TBAR.store(0, Ordering::SeqCst);
        self.install_named(&quick.name)?;
        let kind = self.installed_kind.clone();
        if let Some(tr) = &self.transition {
            Self::transition_to(tr, None, &kind, quick.ms, true);
        }
        if let Some(v) = &self.vertical {
            Self::transition_to(&v.transition, None, &kind, quick.ms, true);
        }
        self.tr.black = true;
        self.check_fixed();
        self.sync_shared();
        Ok(())
    }

    // ── 스튜디오 모드 옵션 ────────────────────────────────────────────

    pub fn studio_options(&self) -> StudioOptions {
        self.tr.options
    }

    pub fn set_studio_options(&mut self, options: StudioOptions) {
        let copies = (self.tr.options.duplicate_scene, self.tr.options.duplicate_sources);
        self.tr.options = options;
        // 사본을 쓰느냐가 바뀌면 지금 나가는 화면도 그에 맞게 다시 건다.
        if self.program.is_some()
            && copies != (options.duplicate_scene, options.duplicate_sources)
            && !self.transitioning()
            && !self.tr.black
        {
            self.tr.shown = None;
            self.apply_program(false);
        }
    }

    /// 화면이 그릴 전환·스튜디오 모드 상태.
    pub(crate) fn studio_dto(&self) -> StudioDto {
        StudioDto {
            transitions: self.transitions(),
            current: self.tr.current.clone(),
            quick: self.tr.quick.clone(),
            options: self.tr.options,
            tbar: tbar_position(),
            tbar_active: self.tr.tbar.is_some(),
            black: self.tr.black,
        }
    }

    // ── 저장과 불러오기 ───────────────────────────────────────────────

    /// 장면 묶음에 전환 목록을 적는다. 설정이 없는 종류는 늘 새로 만들므로 적지 않는다(OBS 와 같다).
    pub(crate) fn save_transitions(&self, root: &Data) {
        let list = DataArray::new();
        for named in &self.tr.list {
            if !unsafe { obs::obs_source_configurable(named.source.ptr()) } {
                continue;
            }
            let entry = Data::new();
            entry.set_str("name", &named.name());
            entry.set_str("id", &named.source.id());
            entry.set_obj("settings", &named.source.settings());
            list.push(&entry);
        }
        root.set_array("transitions", &list);
        root.set_str("current_transition", &self.tr.current);
        root.set_int("transition_duration", self.transition_ms as i64);
        let quick = DataArray::new();
        for q in &self.tr.quick {
            let entry = Data::new();
            entry.set_str("name", &q.name);
            entry.set_int("duration", q.ms as i64);
            entry.set_array("hotkeys", &DataArray::new());
            entry.set_int("id", q.id as i64);
            entry.set_bool("fade_to_black", q.fade_to_black);
            quick.push(&entry);
        }
        root.set_array("quick_transitions", &quick);
    }

    /// 장면 묶음에서 전환 목록을 되살린다. 장면을 다 불러온 뒤, 방송 장면을 걸기 전에 부른다.
    /// 빈 `root` 를 넘기면 처음 상태(자르기, 페이드)로 돌린다.
    pub(crate) fn load_transitions(&mut self, root: &Data) {
        // 장면이 통째로 바뀌었다. 내보내던 사본과 미뤄 둔 맞바꾸기는 옛 장면의 것이다.
        self.drop_copies();
        self.tr.swap = None;
        // 설정이 있는 전환은 묶음마다 다르다. 지우고 파일에 있는 것으로 다시 만든다.
        self.tr.list.retain(|t| !unsafe { obs::obs_source_configurable(t.source.ptr()) });
        self.tr.tbar = None;
        self.tr.black = false;
        TBAR.store(0, Ordering::SeqCst);
        // 걸려 있던 전환이 지워졌을 수 있으니 다음에 반드시 다시 걸게 한다.
        self.tr.installed.clear();

        if let Some(list) = root.get_array("transitions") {
            for idx in 0..list.len() {
                let Some(entry) = list.item(idx) else {
                    continue;
                };
                let (name, id) = (entry.get_str("name"), entry.get_str("id"));
                if name.is_empty() || !registered(&id) || self.named_index(&name).is_some() {
                    continue;
                }
                match Named::create(&id, &name, entry.get_obj("settings").as_ref()) {
                    Ok(named) => self.tr.list.push(named),
                    Err(e) => log::warn!("'{name}' 전환을 되살리지 못했다: {e:#}"),
                }
            }
        }
        let current = root.get_str("current_transition");
        self.tr.from_file = !current.is_empty();
        let duration = root.get_int("transition_duration");
        if duration > 0 {
            self.transition_ms = (duration as u32).min(MAX_MS);
        }
        let wanted = match self.tr.from_file {
            true => current,
            false => self.tr.current.clone(),
        };
        let name = self
            .named_index(&wanted)
            .map(|_| wanted.clone())
            .or_else(|| {
                let kind = alias_kind(&wanted)?;
                self.tr.list.iter().find(|t| t.source.kind() == kind).map(Named::name)
            })
            .or_else(|| self.tr.list.iter().find(|t| t.source.kind() == "fade_transition").map(Named::name))
            .or_else(|| self.tr.list.first().map(Named::name));
        if let Some(name) = name {
            if let Some(idx) = self.named_index(&name) {
                self.transition_kind = self.tr.list[idx].source.kind();
            }
            self.tr.current = name;
        }

        self.tr.quick.clear();
        if let Some(list) = root.get_array("quick_transitions") {
            for idx in 0..list.len() {
                let Some(entry) = list.item(idx) else {
                    continue;
                };
                let saved = entry.get_str("name");
                let name = match self.named_index(&saved) {
                    Some(_) => Some(saved),
                    None => alias_kind(&saved)
                        .and_then(|kind| self.tr.list.iter().find(|t| t.source.kind() == kind).map(Named::name)),
                };
                let Some(name) = name else {
                    continue;
                };
                let id = match entry.get_int("id") {
                    id if id > 0 && !self.tr.quick.iter().any(|q| q.id as i64 == id) => id as u32,
                    _ => self.next_quick_id(),
                };
                self.tr.quick.push(QuickTransition {
                    id,
                    name,
                    ms: entry.get_int("duration").clamp(0, MAX_MS as i64) as u32,
                    fade_to_black: entry.get_bool("fade_to_black"),
                });
            }
        }
        if self.tr.quick.is_empty() {
            self.reset_quick();
        }

        if !self.tr.from_file {
            self.apply_legacy();
        }
        // 예전 판이 종류로 적어 둔 장면별 전환을 이름으로 옮긴다.
        for scene in self.scenes.clone() {
            let private = scene.private_settings();
            let kind = private.get_str(OLD_SCENE_TR_KIND);
            if kind.is_empty() {
                continue;
            }
            if private.get_str(SCENE_TR).is_empty() {
                if let Ok(name) = self.resolve_transition(&kind) {
                    private.set_str(SCENE_TR, &name);
                    private.set_int(SCENE_TR_MS, private.get_int(OLD_SCENE_TR_MS));
                }
            }
            private.erase(OLD_SCENE_TR_KIND);
            private.erase(OLD_SCENE_TR_MS);
        }
        // 출력 자리의 전환을 다시 걸게 한다. 보여 줄 장면은 이어서 부르는 `apply_program` 이 건다.
        self.transition = None;
        self.installed_kind.clear();
    }

    /// 예전 판이 설정 파일에 적어 두던 전환(종류, 시간, 종류별 설정)을 넘겨받는다. 전환 목록이 들어 있지
    /// 않은 장면 묶음(예전 판이 저장한 파일)을 쓸 때만 이 값으로 맞추고, 그 뒤로는 묶음 파일이 기준이다.
    pub fn adopt_legacy_transition(&mut self, kind: &str, ms: u32, settings: &HashMap<String, String>) {
        self.tr.legacy = Some((kind.to_string(), ms, settings.clone()));
        if !self.tr.from_file {
            self.apply_legacy();
            let current = self.tr.current.clone();
            if let Err(e) = self.install_named(&current) {
                log::warn!("전환 효과를 걸지 못했다: {e:#}");
            }
        }
    }

    fn apply_legacy(&mut self) {
        let Some((kind, ms, settings)) = self.tr.legacy.clone() else {
            return;
        };
        for (kind, json) in &settings {
            let configurable = registered(kind) && unsafe { obs::obs_is_source_configurable(cs(kind).as_ptr()) };
            if !configurable || self.tr.list.iter().any(|t| t.source.kind() == *kind) {
                continue;
            }
            match Named::create(kind, &display_name(kind), Data::from_json(json).as_ref()) {
                Ok(named) => self.tr.list.push(named),
                Err(e) => log::warn!("예전 전환 설정을 옮기지 못했다: {e:#}"),
            }
        }
        if let Ok(name) = self.resolve_transition(&kind) {
            if let Some(idx) = self.named_index(&name) {
                self.transition_kind = self.tr.list[idx].source.kind();
            }
            self.tr.current = name;
            self.transition_ms = ms.min(MAX_MS);
        }
    }
}
