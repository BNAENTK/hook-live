//! OBS 프런트엔드 API(`obs-frontend-api.dll`)를 대신 받아 준다.
//!
//! OBS 플러그인과 스크립트는 "지금 장면이 무엇인가", "방송을 시작해라" 같은 일을 이 API 로 묻는다.
//! OBS 에서는 화면 프로그램(Qt)이 대답한다. 여기서는 이 모듈이 대답한다.
//!
//! 등록 방법: `obs_frontend_callbacks` 라는 C++ 가상 클래스의 객체를 넘겨야 한다. C++ 컴파일러 없이
//! 같은 모양의 가상 함수표(vtable)를 직접 만든다. 칸 순서는 OBS 32.1.0 의 `obs-frontend-internal.hpp`
//! 선언 순서와 같고(소멸자 1칸 + 함수 97칸), 배포본 DLL 을 역어셈블해 칸 번호를 맞춰 보았다.
//! **OBS 판을 올리면 이 표를 다시 맞춰야 한다.**
//!
//! 잠금 규칙: 표의 함수는 아무 스레드에서나 불린다(스크립트 스레드, 영상 스레드). 그래서 엔진 잠금은
//! 건드리지 않고 이 모듈의 상태만 본다. 상태는 엔진이 [`sync`] 로 주기적으로 채운다. 무언가 바꾸라는
//! 요청은 줄에 쌓아 두고, 프로그램이 [`take_requests`] 로 꺼내 엔진에 시킨다. 알림(event)은 상태 잠금을
//! 푼 뒤에 부른다. 알림을 받은 쪽이 다시 이 API 를 부르기 때문이다.
//!
//! 스레드 규칙: 플러그인에 건네는 알림과 저장·불러오기 콜백, 도구 항목은 OBS 처럼 화면 스레드
//! ([`crate::ui`])에서 부른다. 플러그인이 그때 Qt 창을 만지기 때문이다. Qt 가 있어야 되는 칸(주 창, 도구
//! 메뉴 항목, 독, 창 글자 번역)은 그 스레드에 떠 있는 Qt 로 채운다.

use std::ffi::{c_char, c_void, CString};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde::Serialize;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};

use crate::raw::{cs, obs, st, Data, Source};
use crate::{ui, VideoSpec};

/// `obs_frontend_event` 값. OBS 32.1.0 의 선언 순서 그대로다.
pub mod event {
    pub const STREAMING_STARTING: i32 = 0;
    pub const STREAMING_STARTED: i32 = 1;
    pub const STREAMING_STOPPING: i32 = 2;
    pub const STREAMING_STOPPED: i32 = 3;
    pub const RECORDING_STARTING: i32 = 4;
    pub const RECORDING_STARTED: i32 = 5;
    pub const RECORDING_STOPPING: i32 = 6;
    pub const RECORDING_STOPPED: i32 = 7;
    pub const SCENE_CHANGED: i32 = 8;
    pub const SCENE_LIST_CHANGED: i32 = 9;
    pub const TRANSITION_CHANGED: i32 = 10;
    pub const TRANSITION_STOPPED: i32 = 11;
    pub const TRANSITION_LIST_CHANGED: i32 = 12;
    pub const SCENE_COLLECTION_CHANGED: i32 = 13;
    pub const SCENE_COLLECTION_LIST_CHANGED: i32 = 14;
    pub const PROFILE_CHANGED: i32 = 15;
    pub const PROFILE_LIST_CHANGED: i32 = 16;
    pub const EXIT: i32 = 17;
    pub const REPLAY_BUFFER_STARTING: i32 = 18;
    pub const REPLAY_BUFFER_STARTED: i32 = 19;
    pub const REPLAY_BUFFER_STOPPING: i32 = 20;
    pub const REPLAY_BUFFER_STOPPED: i32 = 21;
    pub const STUDIO_MODE_ENABLED: i32 = 22;
    pub const STUDIO_MODE_DISABLED: i32 = 23;
    pub const PREVIEW_SCENE_CHANGED: i32 = 24;
    pub const SCENE_COLLECTION_CLEANUP: i32 = 25;
    pub const FINISHED_LOADING: i32 = 26;
    pub const RECORDING_PAUSED: i32 = 27;
    pub const RECORDING_UNPAUSED: i32 = 28;
    pub const TRANSITION_DURATION_CHANGED: i32 = 29;
    pub const REPLAY_BUFFER_SAVED: i32 = 30;
    pub const VIRTUALCAM_STARTED: i32 = 31;
    pub const VIRTUALCAM_STOPPED: i32 = 32;
    pub const TBAR_VALUE_CHANGED: i32 = 33;
    pub const SCENE_COLLECTION_CHANGING: i32 = 34;
    pub const PROFILE_CHANGING: i32 = 35;
    pub const SCRIPTING_SHUTDOWN: i32 = 36;
    pub const PROFILE_RENAMED: i32 = 37;
    pub const SCENE_COLLECTION_RENAMED: i32 = 38;
    pub const THEME_CHANGED: i32 = 39;
    pub const SCREENSHOT_TAKEN: i32 = 40;
    pub const CANVAS_ADDED: i32 = 41;
    pub const CANVAS_REMOVED: i32 = 42;
}

/// 기록에 찍히면 안 되는 글자(스트림 키).
#[derive(Clone, PartialEq, Eq)]
pub struct Hidden(pub String);

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(가림)")
    }
}

/// 플러그인·스크립트가 시킨 일. 프로그램이 꺼내서 엔진에 시킨다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// 방송에 나갈 장면을 이 이름의 장면으로 바꾼다.
    Scene(String),
    /// 스튜디오 모드의 미리보기 장면을 바꾼다.
    PreviewScene(String),
    /// 기본 전환을 이 종류로 바꾼다.
    Transition(String),
    /// 기본 전환을 이 이름의 전환으로 바꾼다(같은 종류의 전환이 여럿일 수 있다).
    TransitionNamed(String),
    TransitionMs(u32),
    /// 스튜디오 모드의 T 바를 이 자리(0~1023)로 옮긴다.
    Tbar(i32),
    /// T 바를 놓는다. 끝까지 갔으면 전환을 마치고, 아니면 되돌린다.
    TbarRelease,
    StreamStart,
    /// 패널 세대가 달라진 요청은 취소한다. 대기 중인 다른 채널로 대체하지 않는다.
    PanelStart(u64),
    PanelService { generation: u64, server: String, key: Hidden },
    /// 트레이에서 사용자가 직접 누른 시작. 플러그인의 세션 승인과 구분한다.
    TrayStreamStart,
    StreamStop,
    /// 방송을 바로 끊는다. 지연 송출로 쌓아 둔 것을 내보내지 않는다.
    StreamStopNow,
    RecordStart,
    RecordStop,
    ReplayStart,
    ReplaySave,
    ReplayStop,
    CameraStart,
    CameraStop,
    Studio(bool),
    /// 스튜디오 모드에서 미리보기 장면을 방송으로 넘긴다.
    Take,
    Screenshot,
    Save,
    /// 녹화를 잠깐 멈추거나(true) 잇는다.
    RecordPause(bool),
    /// 녹화 파일을 지금 나눈다.
    RecordSplit,
    /// 녹화 파일에 챕터 표시를 넣는다.
    RecordChapter(String),
    /// 이 이름의 장면 묶음으로 바꾼다.
    Collection(String),
    CollectionNew(String),
    Profile(String),
    /// 기본 설정으로 새 프로필을 만든다.
    ProfileNew(String),
    /// 지금 설정 그대로 새 프로필을 만든다.
    ProfileCopy(String),
    ProfileRemove(String),
    /// 프로젝터 창을 연다. `kind` 는 OBS 의 이름(Preview, Scene, Source, StudioProgram, Multiview).
    /// `rect` 는 창으로 띄울 때의 자리(왼쪽, 위, 너비, 높이)다. 플러그인이 지난번 자리를 넘겨줄 때만 있다.
    Projector { kind: String, monitor: i32, name: String, rect: Option<(i32, i32, i32, i32)> },
    /// 소스의 화면을 연다. `what` 은 properties, filters, interaction, transform.
    Open { what: &'static str, uuid: String, item: i64 },
    /// 소스 하나를 찍어 그림 파일로 남긴다.
    SourceScreenshot(String),
    /// 미리보기를 켜거나 끈다.
    PreviewEnabled(bool),
    /// 플러그인이 설정 파일의 영상 크기·프레임을 바꾸고 "다시 적용해라"고 했다. [`video_config`] 로 읽는다.
    ResetVideo,
    /// 플러그인이 정한 방송 서버와 키.
    Service { server: String, key: Hidden },
    /// 알림 영역 아이콘을 눌렀다: 본 창이 보이면 숨기고, 숨어 있으면 꺼낸다.
    WindowToggle,
    /// 알림 영역 차림표에서 "끝내기"를 골랐다.
    Quit,
}

/// 플러그인이 맡긴 "되돌리기·다시 하기" 한 쌍.
pub struct UndoAction {
    pub label: String,
    /// 같은 이름의 일이 바로 이어지면 한 번으로 쳐도 되는지(끌어서 값을 바꾸는 일 따위).
    pub repeatable: bool,
    undo: UndoCb,
    redo: UndoCb,
    undo_data: CString,
    redo_data: CString,
}

// SAFETY: 함수 주소와 글자열뿐이다.
unsafe impl Send for UndoAction {}

impl UndoAction {
    /// 바로 뒤에 온 일(`later`)이 이 일의 되풀이면 하나로 합치고 `None` 을, 아니면 그 일을 그대로 돌려준다.
    pub(crate) fn absorb(&mut self, later: UndoAction) -> Option<UndoAction> {
        if !(self.repeatable && later.repeatable && self.label == later.label) {
            return Some(later);
        }
        self.redo = later.redo;
        self.redo_data = later.redo_data;
        None
    }

    /// 되돌리거나(`undo`) 다시 한다. OBS 처럼 화면 스레드에서 부른다.
    pub(crate) fn run(&self, undo: bool) {
        let (cb, data) = if undo { (self.undo, &self.undo_data) } else { (self.redo, &self.redo_data) };
        ui::run_sync(|| unsafe { cb(data.as_ptr()) });
    }
}

/// 플러그인이 맡긴 창(OBS 의 독).
#[derive(Serialize, Clone, PartialEq, Eq)]
pub struct DockInfo {
    pub id: String,
    pub title: String,
    /// 열어 두었는지. 독 자리가 잠깐 숨어 있어도(다른 화면을 보는 중) 열어 둔 것으로 친다.
    pub visible: bool,
    /// 따로 뜨는 창인지. 아니면 본 창의 독 자리에 붙어 있다.
    pub floating: bool,
}

type EventCb = unsafe extern "C" fn(event: i32, private: *mut c_void);
type SaveCb = unsafe extern "C" fn(data: *mut obs::obs_data_t, saving: bool, private: *mut c_void);
type PlainCb = unsafe extern "C" fn(private: *mut c_void);
type UndoCb = unsafe extern "C" fn(data: *const c_char);
/// 창의 글자 하나를 번역해 달라는 함수. 찾았으면 true.
type TranslateCb = unsafe extern "C" fn(text: *const c_char, out: *mut *const c_char) -> bool;

/// libutil 의 설정 파일(ini) 객체. libobs-rs 의 바인딩에는 없어서 여기서 선언한다.
#[repr(C)]
struct ConfigT {
    _opaque: [u8; 0],
}

extern "C" {
    fn config_close(config: *mut ConfigT);
    fn config_open(config: *mut *mut ConfigT, file: *const c_char, open_type: i32) -> i32;
    fn config_set_string(config: *mut ConfigT, section: *const c_char, name: *const c_char, value: *const c_char);
    fn config_set_uint(config: *mut ConfigT, section: *const c_char, name: *const c_char, value: u64);
    fn config_get_uint(config: *mut ConfigT, section: *const c_char, name: *const c_char) -> u64;
    fn config_get_string(config: *mut ConfigT, section: *const c_char, name: *const c_char) -> *const c_char;
    fn config_save(config: *mut ConfigT) -> i32;
    // libutil 의 번역 표(ini 파일). OBS 화면 프로그램의 글자(`data\obs-studio\locale`)를 읽는 데 쓴다.
    fn text_lookup_destroy(lookup: *mut c_void);
    fn text_lookup_create(path: *const c_char) -> *mut c_void;
    fn text_lookup_add(lookup: *mut c_void, path: *const c_char) -> bool;
    fn text_lookup_getstr(lookup: *mut c_void, name: *const c_char, out: *mut *const c_char) -> bool;
}

/// `config_open` 의 "없으면 만든다".
const CONFIG_OPEN_ALWAYS: i32 = 1;

#[derive(Default)]
struct State {
    installed: bool,
    loaded: bool,
    scenes: Vec<Source>,
    /// 장면 목록이 바뀌었는지(순서, 이름) 보는 열쇠.
    scene_keys: Vec<(usize, String)>,
    program: Option<Source>,
    preview: Option<Source>,
    transition: Option<Source>,
    /// 고를 수 있는 전환 전부와, 목록이 바뀌었는지 보는 열쇠.
    transitions: Vec<Source>,
    transition_keys: Vec<(usize, String)>,
    transition_ms: u32,
    /// T 바의 자리(0~1023).
    tbar: i32,
    /// 플러그인이 "저장을 미뤄라"고 한 횟수. 0 이 될 때까지 장면 묶음을 저장하지 않는다.
    defer_save: u32,
    /// 송출, 녹화, 다시보기를 곧 켠다(true)거나 끈다(false)고 이미 알렸는지.
    announced: [Option<bool>; 3],
    studio: bool,
    streaming: bool,
    recording: bool,
    replay: bool,
    camera: bool,
    /// 송출, 녹화, 다시보기, 가상 카메라 출력의 약한 참조. 0 이면 없다.
    outputs: [usize; 4],
    /// 송출 서비스. 참조를 하나 쥐고 있다. 0 이면 없다.
    service: usize,
    /// 방송 중이 아닐 때 플러그인에 보여 주는 송출 서비스. 참조를 하나 쥐고 있다.
    /// OBS 에는 송출 서비스가 늘 있어서, 플러그인은 없는 경우를 생각하지 않고 쓴다.
    standby: usize,
    /// 그 서비스에 넣어 둔 서버 주소와 스트림 키.
    standby_info: (String, String),
    record_dir: String,
    record_path: Option<String>,
    last_recording: String,
    last_screenshot: String,
    last_replay: String,
    collection: String,
    hwnd: usize,
    /// 프로필, 프로그램, 사용자 설정 파일. 한 번 열면 끝까지 둔다.
    configs: [usize; 3],
    events: Vec<(EventCb, usize)>,
    saves: Vec<(SaveCb, usize)>,
    preloads: Vec<(SaveCb, usize)>,
    tools: Vec<Tool>,
    docks: Vec<Dock>,
    paused: bool,
    /// 미리보기를 꺼 두었는지.
    preview_off: bool,
    collections: Vec<String>,
    profiles: Vec<String>,
    profile: String,
    /// 프로그램이 프로필 이름을 한 번이라도 알려 주었는지.
    profile_named: bool,
    /// 프로필 설정 파일(basic.ini)이 있는 폴더.
    profile_dir: String,
    /// 플러그인이 만든 캔버스. 하나씩 참조를 쥐고 있다.
    canvases: Vec<usize>,
    /// 플러그인이 맡긴 번역 함수. 나중에 맡긴 것부터 묻는다.
    translators: Vec<usize>,
    /// OBS 화면 프로그램의 번역 표. 0 이면 없다.
    locale: usize,
    /// 플러그인이 맡긴 되돌리기. 엔진이 가져가 제 되돌리기 줄에 넣는다.
    undo: Vec<UndoAction>,
    /// 알림 영역 아이콘(`QSystemTrayIcon *`). 0 이면 없다.
    tray: usize,
    /// 그 차림표의 항목(`QAction *`). 순서는 [`TRAY_MENU`] 의 글자 있는 칸과 같다.
    tray_actions: Vec<usize>,
}

#[derive(Clone)]
enum ToolKind {
    /// 플러그인이 준 함수와 그 인자.
    Callback(PlainCb, usize),
    /// 이쪽에서 만들어 준 `QAction *`. 플러그인이 "눌렸을 때 할 일"을 걸어 두었다.
    Action(usize),
}

#[derive(Clone)]
struct Tool {
    name: String,
    kind: ToolKind,
}

struct Dock {
    id: String,
    title: String,
    /// `QDockWidget *`
    widget: usize,
    /// 이쪽이 만든 독인지(플러그인이 준 위젯을 담으려고). 플러그인이 스스로 만든 독은 플러그인 것이라 지우지 않는다.
    owned: bool,
    /// 사용자가 만든 브라우저 독인지. 끝낼 때 브라우저 플러그인보다 먼저 닫는다.
    browser: bool,
}

// SAFETY: 안에 든 것은 libobs 객체의 참조와 플러그인이 맡긴 포인터뿐이고, 늘 뮤텍스 안에서만 만진다.
unsafe impl Send for State {}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());

fn state() -> MutexGuard<'static, State> {
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

// OBS의 공용 콜백은 호출자 ID를 제공하지 않는다. 패널을 표시하는 동안만
// 서비스와 시작을 묶는다. 큐에서 꺼내기 전에 닫아도 일반 요청으로 바뀌지 않는다.
static PANEL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_panel_open(open: bool) {
    let _ = PANEL.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
        ((n % 2 == 1) != open).then(|| n.wrapping_add(1))
    });
}

pub fn panel_generation() -> Option<u64> {
    let n = PANEL.load(Ordering::SeqCst);
    (n % 2 == 1).then_some(n)
}

fn scoped_request(r: Request, panel: Option<u64>) -> Request {
    match (r, panel) {
        (Request::Service { server, key }, Some(generation)) => Request::PanelService { generation, server, key },
        (Request::StreamStart, Some(generation)) => Request::PanelStart(generation),
        (other, _) => other,
    }
}

#[test]
fn panel_isolates_only_interactive_requests() {
    let service = || Request::Service { server: String::new(), key: Hidden(String::new()) };
    assert!(matches!(scoped_request(service(), None), Request::Service { .. }));
    assert!(matches!(scoped_request(Request::StreamStart, None), Request::StreamStart));
    assert!(matches!(scoped_request(service(), Some(7)), Request::PanelService { generation: 7, .. }));
    assert!(matches!(scoped_request(Request::StreamStart, Some(7)), Request::PanelStart(7)));
    assert!(matches!(scoped_request(Request::TrayStreamStart, Some(7)), Request::TrayStreamStart));
}

fn request(r: Request) {
    let r = scoped_request(r, panel_generation());
    REQUESTS.lock().unwrap_or_else(|e| e.into_inner()).push(r);
}

/// 쌓인 요청을 모두 꺼낸다.
pub fn take_requests() -> Vec<Request> {
    std::mem::take(&mut *REQUESTS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// 플러그인이 "도구" 메뉴에 넣어 달라고 한 항목의 이름.
pub fn tools() -> Vec<String> {
    state().tools.iter().map(|tool| tool.name.clone()).collect()
}

/// "도구" 항목을 누른다. 창을 띄우고 닫힐 때까지 기다리는 항목이 있어, 화면 스레드에 던져 놓고 돌아온다.
pub fn run_tool(idx: usize) -> bool {
    let Some(tool) = state().tools.get(idx).cloned() else {
        return false;
    };
    // 플러그인의 창을 띄우는 일이라 화면 스레드에서만 한다. 그 스레드가 내려갔으면 하지 않는다.
    ui::defer(move || unsafe {
        match tool.kind {
            ToolKind::Callback(cb, data) => cb(data as *mut c_void),
            ToolKind::Action(action) => {
                if let Some(qt) = ui::qt() {
                    qt.trigger(action as *mut c_void);
                }
            }
        }
    });
    true
}

/// 플러그인이 맡긴 독이 하나라도 있는지.
pub fn has_docks() -> bool {
    !state().docks.is_empty()
}

/// 플러그인이 맡긴 독 목록. 화면 스레드가 바빠서 제때 답하지 못하면 `None`.
pub fn docks() -> Option<Vec<DockInfo>> {
    let Some(qt) = ui::qt() else {
        return Some(Vec::new());
    };
    if state().docks.is_empty() {
        return Some(Vec::new());
    }
    // 독의 모습은 화면 스레드에서만 물을 수 있다. 사용자가 독을 끌어서 떼거나 닫을 수 있어 그때그때 묻는다.
    ui::call(Duration::from_millis(400), move || {
        let list: Vec<(String, String, usize)> =
            state().docks.iter().map(|d| (d.id.clone(), d.title.clone(), d.widget)).collect();
        list.into_iter()
            .map(|(id, title, widget)| unsafe {
                let dock = widget as *mut c_void;
                // 플러그인이 독의 제목을 나중에 바꿀 수 있어 그때그때 읽는다.
                let now = qt.title(dock);
                DockInfo {
                    id,
                    title: if now.is_empty() { title } else { now },
                    visible: !qt.dock_closed(dock),
                    floating: qt.dock_floating(dock),
                }
            })
            .collect()
    })
}

/// 독이 사라졌다(`destroyed` 신호). 플러그인이 알리지 않고 제 독을 지웠을 때 목록에서 뺀다. 화면 스레드에서 불린다.
fn dock_gone(dock: usize, _: i32) {
    let found = {
        let mut s = state();
        s.docks.iter().position(|d| d.widget == dock).map(|at| s.docks.remove(at))
    };
    if found.is_some() {
        if let Some(qt) = ui::qt() {
            qt.forget_dock(dock as *mut c_void);
        }
        queue_dock_tick();
    }
}

/// 독의 이름이 바뀌었다. 배치를 이름으로 적고 되살리므로 넣을 때의 이름으로 되돌린다(OBS 도 그렇게 한다).
fn dock_renamed(dock: usize, _: i32) {
    let id = state().docks.iter().find(|d| d.widget == dock).map(|d| d.id.clone());
    if let (Some(id), Some(qt)) = (id, ui::qt()) {
        unsafe { qt.set_name(dock as *mut c_void, &id) };
    }
}

/// 독을 잠그거나 푼다(OBS 의 "독 잠그기"). 잠그면 끌어서 옮기거나, 떼거나, 닫을 수 없다.
pub fn docks_lock(locked: bool) {
    layout().locked = locked;
    let Some(qt) = ui::qt() else {
        return;
    };
    ui::defer(move || {
        let docks: Vec<usize> = state().docks.iter().map(|d| d.widget).collect();
        for dock in docks {
            unsafe { qt.lock_dock(dock as *mut c_void, locked) };
        }
    });
}

/// 옆(왼쪽·오른쪽) 독이 창의 높이를 다 쓰게 할지(OBS 의 "옆 독 전체 높이").
pub fn docks_side(side: bool) {
    if let Some(qt) = ui::qt() {
        ui::defer(move || unsafe { qt.side_docks(side) });
        queue_dock_tick();
    }
}

/// 독 배치를 처음으로 돌린다(OBS 의 "독 배치 초기화"): 모든 독을 떼어서 닫는다. 되살리려고 맡아 둔 배치도 버린다.
pub fn docks_reset() {
    {
        let mut l = layout();
        l.saved = None;
        l.restored = true;
    }
    let Some(qt) = ui::qt() else {
        return;
    };
    ui::defer(move || {
        let docks: Vec<usize> = state().docks.iter().map(|d| d.widget).collect();
        for dock in docks {
            unsafe { qt.reset_dock(dock as *mut c_void) };
        }
    });
    queue_dock_tick();
}

// ── 사용자가 만드는 브라우저 독 ───────────────────────────────────────
//
// OBS 의 "사용자 지정 브라우저 독"과 같다: 웹 주소 하나를 독으로 띄운다(채팅 창, 방송 관리 화면 같은 것).
// 브라우저는 obs-browser 플러그인이 내놓는 패널(`QCef`, `panel/browser-panel.hpp`)로 만든다. C++ 객체라
// 가상 함수 표의 칸 번호로 부른다. 칸 번호는 그 헤더의 선언 순서다.

/// `QCef` 의 칸: 소멸자(0) 다음부터.
const QCEF_INIT: usize = 1;
const QCEF_WAIT: usize = 3;
const QCEF_CREATE_WIDGET: usize = 4;
const QCEF_COOKIES: usize = 5;
/// `QWidget` 의 가상 함수 칸 수(Qt 6.8.3 의 `Qt6Widgets.dll` 에서 센 값). `QCefWidget` 의 함수는 그 뒤에 온다:
/// setURL, setStartupScript, allowAllPopups, …
const QWIDGET_SLOTS: usize = 45;
const QCEF_WIDGET_ALLOW_POPUPS: usize = QWIDGET_SLOTS + 2;

unsafe fn vslot(object: *mut c_void, at: usize) -> usize {
    *(*(object as *const *const usize)).add(at)
}

/// 읽기만 하는 `std::string`. 받는 쪽은 베껴 가기만 한다. 돌려준 값을 `text` 보다 오래 두면 안 된다.
fn std_string(text: &CString) -> StdString {
    let bytes = text.as_bytes();
    let mut out = StdString {
        buf: [0; 16],
        size: bytes.len(),
        cap: 15,
    };
    if bytes.len() <= 15 {
        out.buf[..bytes.len()].copy_from_slice(bytes);
    } else {
        unsafe { ptr::write(out.buf.as_mut_ptr() as *mut *const c_char, text.as_ptr()) };
        out.cap = bytes.len();
    }
    out
}

/// obs-browser 의 브라우저 패널과 그 판 번호. 플러그인이 없으면 `None`.
fn qcef() -> Option<(usize, i32)> {
    static FOUND: OnceLock<Option<(usize, i32)>> = OnceLock::new();
    *FOUND.get_or_init(|| unsafe {
        let module = GetModuleHandleW(wide("obs-browser.dll").as_ptr());
        if module.is_null() {
            return None;
        }
        let create = GetProcAddress(module, c"obs_browser_create_qcef".as_ptr() as *const u8)?;
        let create: unsafe extern "C" fn() -> *mut c_void = std::mem::transmute(create);
        let version = GetProcAddress(module, c"obs_browser_qcef_version_export".as_ptr() as *const u8).map_or(0, |f| {
            let f: unsafe extern "C" fn() -> i32 = std::mem::transmute(f);
            f()
        });
        // 패널 객체는 OBS 처럼 화면 스레드에서 만든다.
        let cef = ui::run_sync(|| create() as usize);
        (cef != 0).then_some((cef, version))
    })
}

/// 브라우저 독들이 같이 쓰는 쿠키 저장소. 로그인이 다음에 켤 때도 남는다. 0 이면 기본 저장소를 쓴다.
static PANEL_COOKIES: Mutex<Option<usize>> = Mutex::new(None);

/// 웹 주소 하나를 독으로 띄운다. 처음에는 다른 독처럼 떼어서 닫아 둔다. 화면 스레드 밖에서 부른다
/// (브라우저가 켜질 때까지 기다릴 수 있다).
pub fn browser_dock_add(id: &str, title: &str, url: &str) -> anyhow::Result<()> {
    let qt = ui::qt().ok_or_else(|| anyhow::anyhow!("Qt 화면이 떠 있지 않아 독을 만들 수 없습니다."))?;
    let (cef, version) =
        qcef().ok_or_else(|| anyhow::anyhow!("브라우저 플러그인(obs-browser)이 없어 브라우저 독을 만들 수 없습니다."))?;
    if id.is_empty() || state().docks.iter().any(|d| d.id == id) {
        anyhow::bail!("같은 이름표의 독이 이미 있습니다.");
    }
    let cef = cef as *mut c_void;
    unsafe {
        // 브라우저 엔진이 아직 안 켜졌으면 켜라고 하고 다 켜질 때까지 기다린다(OBS 도 여기서 기다린다).
        let ready = ui::run_sync(|| {
            let init: unsafe extern "C" fn(*mut c_void) -> bool = std::mem::transmute(vslot(cef, QCEF_INIT));
            init(cef)
        });
        if !ready {
            let wait: unsafe extern "C" fn(*mut c_void) -> bool = std::mem::transmute(vslot(cef, QCEF_WAIT));
            wait(cef);
        }
    }
    let (id_c, title_c, url_c) = (id.to_string(), title.to_string(), cs(url));
    let cef = cef as usize;
    let dock = ui::run_sync(move || unsafe {
        let cef = cef as *mut c_void;
        let cookies = *PANEL_COOKIES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| {
            let make: unsafe extern "C" fn(*mut c_void, *const StdString, bool) -> *mut c_void =
                std::mem::transmute(vslot(cef, QCEF_COOKIES));
            let path = cs("hook_live_panel_cookies");
            make(cef, &std_string(&path), false) as usize
        });
        let make: unsafe extern "C" fn(*mut c_void, *mut c_void, *const StdString, *mut c_void) -> *mut c_void =
            std::mem::transmute(vslot(cef, QCEF_CREATE_WIDGET));
        let widget = make(cef, ptr::null_mut(), &std_string(&url_c), cookies as *mut c_void);
        if widget.is_null() {
            return 0usize;
        }
        // 로그인 창처럼 새 창을 여는 사이트가 있다. OBS 처럼 다 열어 준다.
        if version >= 1 {
            let allow: unsafe extern "C" fn(*mut c_void, bool) = std::mem::transmute(vslot(widget, QCEF_WIDGET_ALLOW_POPUPS));
            allow(widget, true);
        }
        let dock = qt.wrap_dock(widget, &id_c, &title_c);
        // OBS 의 브라우저 독과 같은 크기: 처음 460×600, 가장 작게 80×80.
        qt.size_dock(dock, (460, 600), (80, 80));
        join_dock(qt, dock, &id_c);
        dock as usize
    });
    if dock == 0 {
        anyhow::bail!("브라우저 독을 만들지 못했습니다.");
    }
    state().docks.push(Dock {
        id: id.to_string(),
        title: title.to_string(),
        widget: dock,
        owned: true,
        browser: true,
    });
    wake_dock_ticker();
    Ok(())
}

/// 이쪽이 만든 독을 지운다(브라우저 독). 그런 독이 없으면 false.
pub fn browser_dock_remove(id: &str) -> bool {
    let found = {
        let mut s = state();
        s.docks.iter().position(|d| d.id == id && d.browser).map(|at| s.docks.remove(at))
    };
    let (Some(dock), Some(qt)) = (found, ui::qt()) else {
        return false;
    };
    ui::run_sync(|| unsafe {
        let widget = dock.widget as *mut c_void;
        qt.forget_dock(widget);
        qt.drop_dock(widget);
    });
    queue_dock_tick();
    true
}

/// 프로그램의 화면이 어두운 색인지 알린다. Qt 창(독, 플러그인 창)의 색을 맞추고 플러그인에 알린다.
pub fn set_theme(dark: bool) {
    let was = THEME_DARK.swap(dark, Ordering::SeqCst);
    if let Some(qt) = ui::qt() {
        ui::defer(move || unsafe { qt.set_theme(dark) });
    }
    if was != dark {
        fire(event::THEME_CHANGED);
    }
}

/// 독을 어떻게 둘지.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DockMode {
    /// 본 창의 독 자리에 붙인다.
    Docked,
    /// 따로 뜨는 창으로 띄운다.
    Floating,
    Closed,
}

/// 플러그인이 맡긴 독을 붙이거나, 떼어 띄우거나, 닫는다.
pub fn dock_set(id: &str, mode: DockMode) -> bool {
    if !state().docks.iter().any(|d| d.id == id) {
        return false;
    }
    let id = id.to_string();
    ui::defer(move || {
        // 그 사이 플러그인이 독을 뺐을 수 있으니 화면 스레드에서 다시 찾는다.
        let widget = state().docks.iter().find(|d| d.id == id).map(|d| d.widget);
        if let (Some(widget), Some(qt)) = (widget, ui::qt()) {
            let dock = widget as *mut c_void;
            unsafe {
                match mode {
                    DockMode::Docked => qt.dock_place(dock, false),
                    DockMode::Floating => qt.dock_place(dock, true),
                    DockMode::Closed => qt.hide(dock),
                }
            }
        }
    });
    true
}

/// 독이 붙는 자리의 상태.
///
/// OBS 에서 독은 창의 네 변에 붙는다. 여기서는 Qt 의 주 창을 본 창의 화면(웹) 위에 통째로 겹쳐 놓고
/// 가운데(독이 없는 자리)를 도려낸다. 도려낸 자리로 본 화면이 보이고, 본 화면은 독이 차지한 폭
/// (`insets`)만큼 안으로 들어가 그린다. 독을 끌어서 어느 변에 붙이든, 탭으로 겹치든, 나누든 Qt 가 한다.
#[derive(Default)]
struct DockLayout {
    /// 본 화면(웹)이 준비됐는지. 준비되기 전에는 독 자리를 열지 않는다(본 화면이 비켜 주지 못한다).
    ready: bool,
    /// 독 자리를 보여도 되는지. 화면이 자리를 알려 주지 못할 때(창이 접혀 크기가 없을 때)는 아니다.
    on: bool,
    /// 되살릴 배치. 주 창의 크기가 정해진 뒤에 한 번 쓴다.
    saved: Option<Vec<u8>>,
    /// 배치를 되살렸는지. 그 뒤에 들어오는 독은 Qt 가 기억해 둔 자리에 놓는다.
    restored: bool,
    /// 독을 잠가 두었는지. 새로 들어오는 독도 잠근다.
    locked: bool,
    /// 마지막으로 알린 독 자리의 크기.
    metrics: DockMetrics,
}

/// 독이 본 창에서 차지하는 크기(실제 화소).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct DockMetrics {
    /// 독이 차지한 폭: 왼쪽, 위, 오른쪽, 아래. 본 화면은 이만큼 안으로 들어가 그린다.
    pub insets: (i32, i32, i32, i32),
    /// 본 창 안쪽이 줄어들 수 있는 가장 작은 크기(너비, 높이). 붙은 독이 없으면 0.
    pub min: (i32, i32),
}

static LAYOUT: Mutex<DockLayout> = Mutex::new(DockLayout {
    ready: false,
    on: false,
    saved: None,
    restored: false,
    locked: false,
    metrics: DockMetrics { insets: (0, 0, 0, 0), min: (0, 0) },
});
/// 독 자리의 크기가 바뀌면 부를 함수(본 화면이 그만큼 비켜 준다).
static ON_INSETS: OnceLock<Box<dyn Fn(DockMetrics) + Send + Sync>> = OnceLock::new();
/// 독 자리를 맞추는 일이 화면 스레드에 이미 걸려 있는지.
static TICK_QUEUED: AtomicBool = AtomicBool::new(false);
/// 독 자리를 맞추는 스레드를 멈출 때 켠다.
static TICK_STOP: AtomicBool = AtomicBool::new(false);
/// 프로그램의 화면이 어두운 색인지. 플러그인이 "어두운 테마인가"를 물으면 이것을 돌려준다.
static THEME_DARK: AtomicBool = AtomicBool::new(true);

fn layout() -> MutexGuard<'static, DockLayout> {
    LAYOUT.lock().unwrap_or_else(|e| e.into_inner())
}

/// 독 자리의 크기가 바뀔 때 부를 함수를 정한다. 화면 스레드에서 불린다.
pub fn on_dock_insets(f: impl Fn(DockMetrics) + Send + Sync + 'static) {
    let _ = ON_INSETS.set(Box::new(f));
}

/// 독에 초점이 있을 때 누른 프로그램 단축키(Ctrl+Z 따위)를 받을 함수를 정한다: 가상 키, Ctrl, Shift.
/// 화면 스레드에서 불린다. OBS 에서는 독을 누른 뒤에도 주 창의 단축키가 먹는다.
pub fn on_dock_key(f: impl Fn(u32, bool, bool) + Send + Sync + 'static) {
    ui::on_dock_key(f);
}

/// 본 화면(웹)이 준비됐음을 알린다. `on` 은 독 자리를 보여도 되는지다. 돌려주는 것은 지금 독이 차지한 폭이다.
/// 독 자리의 크기는 묻지 않는다: 본 창([`set_window`])의 안쪽 크기를 직접 읽는다. 화면이 알려 주는 크기는
/// 배율이 다른 모니터로 옮길 때 늦거나 한 화소씩 어긋난다.
pub fn dock_area(on: bool) -> (i32, i32, i32, i32) {
    let insets = {
        let mut l = layout();
        l.ready = true;
        l.on = on;
        l.metrics.insets
    };
    // 본 창의 스레드가 부른다. 화면 스레드가 그 창에 메시지를 보낼 수 있으므로 기다리지 않고 던져 놓는다.
    queue_dock_tick();
    insets
}

/// 독 자리를 더 맞추지 않게 한다. Qt 에 붙는 플러그인을 내리기 전에 부른다: 플러그인은 내려가면서 제 독을
/// 지우는데, 그때 독 자리를 맞추는 일이 돌고 있으면 안 된다. 걸려 있던 일이 끝날 때까지 기다린다.
pub(crate) fn stop_docks() {
    TICK_STOP.store(true, Ordering::SeqCst);
    if ui::qt().is_some() {
        ui::call(Duration::from_millis(500), || ());
    }
    close_browser_docks();
    // r144는 OBS의 Qt 주 창이 WM_CLOSE를 받아야 단축키 감시 스레드를 정리한다.
    // Tauri 주 창과는 다른 창이다. 정리 중에도 Qt 이벤트 루프가 돌아야 한다.
    if STREAMLABS_LOADED.swap(false, Ordering::SeqCst) {
        ui::close_streamlabs();
    }
}

/// 브라우저 독을 모두 닫고 쿠키 저장소와 패널 객체를 내려놓는다. 브라우저 플러그인(obs-browser)을 내리기
/// **전에** 해야 한다: 브라우저가 살아 있는 채로 플러그인이 내려가면, 나중에 주 창이 독을 지울 때 이미
/// 내려간 코드를 불러 프로그램이 죽는다(힙 손상). OBS 도 끝낼 때 브라우저 독을 먼저 지우고
/// (`ClearExtraBrowserDocks`), 쿠키를 적고(`FlushStore`), 패널을 지운다.
fn close_browser_docks() {
    /// `QCefCookieManager` 의 가상 함수 칸: 소멸자(0), DeleteCookies(1), SetStoragePath(2), FlushStore(3).
    const COOKIES_FLUSH: usize = 3;
    let docks: Vec<usize> = {
        let mut s = state();
        let (mine, rest): (Vec<Dock>, Vec<Dock>) = std::mem::take(&mut s.docks).into_iter().partition(|d| d.browser);
        s.docks = rest;
        mine.into_iter().map(|d| d.widget).collect()
    };
    let cookies = PANEL_COOKIES.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(qt) = ui::qt() else {
        return;
    };
    if docks.is_empty() && cookies.is_none() {
        return;
    }
    ui::run_sync(|| unsafe {
        for dock in docks {
            let dock = dock as *mut c_void;
            qt.forget_dock(dock);
            qt.drop_dock(dock);
        }
        if let Some(cookies) = cookies.filter(|c| *c != 0) {
            let cookies = cookies as *mut c_void;
            let flush: unsafe extern "C" fn(*mut c_void) -> bool = std::mem::transmute(vslot(cookies, COOKIES_FLUSH));
            flush(cookies);
            // C++ 의 `delete`: 가상 소멸자 칸을 "메모리도 돌려줘라"(1)와 함께 부른다.
            let delete: unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void = std::mem::transmute(vslot(cookies, 0));
            delete(cookies, 1);
        }
    });
}

/// 독 배치 되살리기를 미루는 중인지([`hold_dock_restore`]).
static RESTORE_HOLD: AtomicBool = AtomicBool::new(false);

/// 독 배치 되살리기를 미룬다. 적어 둔 브라우저 독을 다 만들 때까지 쓴다. 꼭 [`release_dock_restore`] 로 푼다.
pub fn hold_dock_restore() {
    RESTORE_HOLD.store(true, Ordering::SeqCst);
}

/// 미뤄 둔 독 배치 되살리기를 푼다.
pub fn release_dock_restore() {
    RESTORE_HOLD.store(false, Ordering::SeqCst);
    queue_dock_tick();
}

/// 지난번에 적어 둔 독 배치를 되살리라고 맡긴다. 독 자리의 크기를 안 뒤에 적용한다.
pub fn restore_docks(saved: Vec<u8>) {
    if !saved.is_empty() {
        layout().saved = Some(saved);
    }
}

/// 지금 독 배치. 독이 없거나, 맡겨 둔 배치를 아직 되살리지 못했으면 `None`(적어 둔 것을 덮어쓰지 않게).
pub fn dock_state() -> Option<Vec<u8>> {
    let qt = ui::qt()?;
    if state().docks.is_empty() || layout().saved.is_some() {
        return None;
    }
    let state = ui::call(Duration::from_millis(1000), move || unsafe { qt.save_state() });
    if state.is_none() {
        log::warn!("화면 스레드가 바빠서 독 배치를 적지 못했다. 지난번에 적어 둔 배치를 그대로 둔다");
    }
    state.filter(|bytes| !bytes.is_empty())
}

/// 독 자리를 맞추는 일을 화면 스레드의 줄에 세운다. 화면 스레드 안에서 불러도 그 자리에서 하지 않는다
/// (독이 지워지는 도중에 불릴 수 있다). 스레드가 내려갔으면 아무 일도 하지 않는다.
fn queue_dock_tick() {
    if ui::qt().is_none() || TICK_STOP.load(Ordering::SeqCst) || TICK_QUEUED.swap(true, Ordering::SeqCst) {
        return;
    }
    let queued = ui::defer(|| {
        TICK_QUEUED.store(false, Ordering::SeqCst);
        dock_tick();
    });
    if !queued {
        TICK_QUEUED.store(false, Ordering::SeqCst);
    }
}

/// 독이 있는 동안 독 자리를 자주 맞춘다. 사용자가 독을 끌거나 가름줄을 옮기는 동안 가운데 빈 칸이 계속
/// 바뀌는데, Qt 가 그것을 따로 알려 주지 않아서 직접 본다.
fn spawn_dock_ticker() {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    TICK_STOP.store(false, Ordering::SeqCst);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let made = std::thread::Builder::new().name("dock-layout".into()).spawn(|| {
        while !TICK_STOP.load(Ordering::SeqCst) {
            if has_docks() {
                std::thread::sleep(Duration::from_millis(40));
            } else {
                // 독이 없으면 할 일이 없다. 독이 들어오면 깨워 준다([`wake_dock_ticker`]).
                std::thread::park_timeout(Duration::from_secs(30));
            }
            // 자는 동안 멈추라고 했을 수 있다. 그때는 독을 더 만지지 않는다.
            if !TICK_STOP.load(Ordering::SeqCst) && has_docks() {
                queue_dock_tick();
            }
        }
        *ticker() = None;
        RUNNING.store(false, Ordering::SeqCst);
    });
    match made {
        Ok(handle) => *ticker() = Some(handle.thread().clone()),
        Err(_) => RUNNING.store(false, Ordering::SeqCst),
    }
}

/// 독 자리를 맞추는 스레드.
static TICKER: Mutex<Option<std::thread::Thread>> = Mutex::new(None);

fn ticker() -> MutexGuard<'static, Option<std::thread::Thread>> {
    TICKER.lock().unwrap_or_else(|e| e.into_inner())
}

/// 독 자리를 맞추는 스레드가 자고 있으면 깨운다. 독이 들어왔을 때 부른다.
fn wake_dock_ticker() {
    if let Some(thread) = ticker().as_ref() {
        thread.unpark();
    }
}

/// 독 자리를 지금 상태에 맞춘다. 화면 스레드에서 돈다.
fn dock_tick() {
    let Some(qt) = ui::qt() else {
        return;
    };
    let (owner, docks): (usize, Vec<usize>) = {
        let s = state();
        (s.hwnd, s.docks.iter().map(|d| d.widget).collect())
    };
    if owner == 0 || TICK_STOP.load(Ordering::SeqCst) {
        return;
    }
    let (ready, on, last) = {
        let l = layout();
        (l.ready, l.on, l.metrics)
    };
    if !ready {
        return;
    }
    unsafe { qt.relax_pins() };
    // 독 자리는 본 창 안쪽 전체다. 창이 접혀 있으면 크기를 알 수 없다.
    let rect = unsafe { qt.client_size(owner) }.map(|(width, height)| (0, 0, width, height));
    let metrics = unsafe {
        if let (Some(rect), false) = (rect, docks.is_empty()) {
            // 지난 배치는 크기를 먼저 맞춰 놓고 되살려야 독의 폭이 적어 둔 그대로 나온다. 본 창에 넣지 못했으면
            // 맡아 둔 배치를 그대로 두고 다음에 다시 해 본다.
            // 브라우저 독을 아직 만드는 중이면 기다린다(OBS 도 독을 다 만든 뒤에 배치를 되살린다). 먼저 되살리면
            // 나중에 생긴 독은 자리만 찾고 폭은 못 찾는다.
            let saved = if RESTORE_HOLD.load(Ordering::SeqCst) { None } else { layout().saved.take() };
            if let Some(saved) = saved {
                match qt.place_main(owner, rect) {
                    // 방금 크기를 바꿨으면 Qt 는 아직 옛 크기로 알고 있다. 그 상태로 되살리면 독이 옛 크기에 맞춰
                    // 눌린다. 다음 바퀴에 한다.
                    Some(true) | None => layout().saved = Some(saved),
                    Some(false) => {
                        if !qt.restore_state(&saved) {
                            log::warn!("지난번 독 배치를 되살리지 못했다. 처음 배치로 둔다");
                        }
                        layout().restored = true;
                    }
                }
            }
        }
        let mut open = false;
        for dock in docks {
            let dock = dock as *mut c_void;
            if qt.dock_closed(dock) {
                continue;
            }
            open = true;
            if qt.dock_floating(dock) {
                qt.settle_floating(dock, owner);
                qt.tuck(dock, owner);
            }
        }
        let placed = match rect {
            Some(rect) if on && open => qt.place_main(owner, rect).map(|moved| (rect, moved)),
            _ => None,
        };
        // 폭을 미룬 때는 독 자리를 맞추는 스레드가 곧(40ms) 다시 부른다.
        match placed {
            // 막 크기를 바꾼 참에는 Qt 가 아직 안쪽 배치를 다시 잡지 않았다. 폭은 다음 번에 잰다.
            Some((_, true)) if qt.main_shown() => last,
            Some(_) if qt.main_shown() => {
                let insets = qt.insets();
                qt.cut_hole(insets);
                // 붙은 독이 없으면 본 창을 더 줄이지 못하게 막을 까닭이 없다.
                let min = if insets == (0, 0, 0, 0) { (0, 0) } else { qt.min_size() };
                DockMetrics { insets, min }
            }
            Some((rect, _)) => {
                // 막 보인 참에는 Qt 가 아직 배치를 끝내지 않았다. 폭은 다음 번에 잰다.
                qt.show_main(rect);
                last
            }
            None => {
                qt.hide_main();
                // 열린 독이 있으면 잠깐 가린 것이다(창을 접었을 때). 본 화면이 들썩이지 않게 폭은 그대로 둔다.
                if open {
                    last
                } else {
                    DockMetrics::default()
                }
            }
        }
    };
    let changed = {
        let mut l = layout();
        let changed = l.metrics != metrics;
        l.metrics = metrics;
        changed
    };
    if changed {
        if let Some(f) = ON_INSETS.get() {
            f(metrics);
        }
    }
}

// ── 알림 영역 아이콘 ──────────────────────────────────────────────────

/// 알림 영역 아이콘의 차림표. OBS 의 것과 같은 차례다. `None` 은 가름줄.
const TRAY_MENU: [Option<&str>; 7] = [
    Some("창 숨기기"),
    Some("방송 시작"),
    Some("녹화 시작"),
    Some("다시보기 시작"),
    Some("가상 카메라 시작"),
    None,
    Some("끝내기"),
];

/// `QSystemTrayIcon::Trigger`: 아이콘을 왼쪽 단추로 한 번 눌렀다.
const TRAY_TRIGGER: i32 = 3;

/// 알림 영역 아이콘을 만든다(아직 보이지는 않는다, [`tray_show`]). `rgba` 는 아이콘 그림(한 점에 4바이트).
/// OBS 처럼 Qt 의 아이콘이라, 플러그인이 이 아이콘으로 알림을 띄울 수 있다(obs-websocket 의 접속 알림).
/// Qt 가 없으면 false 를 돌려주고, 그때는 프로그램이 제 아이콘을 쓴다.
pub fn install_tray(rgba: &[u8], width: u32, height: u32) -> bool {
    let Some(qt) = ui::qt() else {
        return false;
    };
    if state().tray != 0 {
        return true;
    }
    let (tray, actions) = ui::run_sync(|| unsafe {
        let tray = qt.new_tray(rgba, width, height, "HooK Live", tray_clicked);
        let actions = qt.tray_menu(tray, &TRAY_MENU, tray_picked, tray_opened);
        (tray as usize, actions.into_iter().map(|a| a as usize).collect::<Vec<usize>>())
    });
    let mut s = state();
    s.tray = tray;
    s.tray_actions = actions;
    true
}

/// 알림 영역 아이콘을 보이거나 숨긴다.
pub fn tray_show(on: bool) {
    let tray = state().tray;
    if tray == 0 {
        return;
    }
    ui::post(move || {
        if let Some(qt) = ui::qt() {
            unsafe { qt.tray_show(tray as *mut c_void, on) };
        }
        tray_labels();
    });
}

/// 차림표의 글자를 지금 상태에 맞춘다. 본 창을 숨기거나 꺼낸 뒤에 프로그램이 부른다.
pub fn tray_refresh() {
    if state().tray != 0 {
        ui::post(tray_labels);
    }
}

/// 화면 스레드에서 부른다.
fn tray_labels() {
    let (actions, hwnd, on) = {
        let s = state();
        (s.tray_actions.clone(), s.hwnd, [s.streaming, s.recording, s.replay, s.camera])
    };
    let Some(qt) = ui::qt() else {
        return;
    };
    let shown = hwnd != 0 && unsafe { IsWindowVisible(hwnd as _) != 0 && IsIconic(hwnd as _) == 0 };
    let pick = |on: bool, yes: &'static str, no: &'static str| if on { yes } else { no };
    let texts = [
        pick(shown, "창 숨기기", "창 보이기"),
        pick(on[0], "방송 끝", "방송 시작"),
        pick(on[1], "녹화 끝", "녹화 시작"),
        pick(on[2], "다시보기 끝", "다시보기 시작"),
        pick(on[3], "가상 카메라 끝", "가상 카메라 시작"),
        "끝내기",
    ];
    for (action, text) in actions.iter().zip(texts) {
        unsafe { qt.set_action_text(*action as *mut c_void, text) };
    }
}

fn tray_clicked(_: usize, reason: i32) {
    if reason == TRAY_TRIGGER {
        request(Request::WindowToggle);
    }
}

fn tray_opened(_: usize, _: i32) {
    tray_labels();
}

fn tray_picked(at: usize, _: i32) {
    let on = {
        let s = state();
        [s.streaming, s.recording, s.replay, s.camera]
    };
    request(match at {
        0 => Request::WindowToggle,
        1 if on[0] => Request::StreamStop,
        1 => Request::TrayStreamStart,
        2 if on[1] => Request::RecordStop,
        2 => Request::RecordStart,
        3 if on[2] => Request::ReplayStop,
        3 => Request::ReplayStart,
        4 if on[3] => Request::CameraStop,
        4 => Request::CameraStart,
        5 => Request::Quit,
        _ => return,
    });
}

/// 장면 묶음 이름 목록을 알린다. 플러그인이 "어떤 묶음이 있나"를 물을 때 쓴다.
pub fn set_collections(names: Vec<String>) {
    let changed = {
        let mut s = state();
        let changed = s.collections != names && !s.collections.is_empty();
        s.collections = names;
        changed
    };
    if changed {
        fire(event::SCENE_COLLECTION_LIST_CHANGED);
    }
}

/// 프로필 이름 목록과 지금 프로필을 알린다.
pub fn set_profiles(names: Vec<String>, current: &str) {
    let mut events = Vec::new();
    {
        let mut s = state();
        if s.profiles != names && !s.profiles.is_empty() {
            events.push(event::PROFILE_LIST_CHANGED);
        }
        s.profiles = names;
        if s.profile != current {
            // 처음 알릴 때는 바뀐 것이 아니다.
            if s.profile_named {
                events.push(event::PROFILE_CHANGED);
            }
            s.profile_named = true;
            s.profile = current.to_string();
            let profile = s.configs[0] as *mut ConfigT;
            if !profile.is_null() {
                unsafe { config_set_string(profile, c"General".as_ptr(), c"Name".as_ptr(), cs(current).as_ptr()) };
            }
        }
    }
    for e in events {
        fire(e);
    }
}

/// 방송 중이 아닐 때 플러그인에 보여 줄 송출 서비스를 정한다(프로그램의 첫 송출 대상).
/// 엔진이 켜진 뒤에 부른다. 값이 그대로면 아무것도 하지 않는다.
pub fn set_standby_service(server: &str, key: &str) {
    {
        let s = state();
        if s.standby != 0 && s.standby_info.0 == server && s.standby_info.1 == key {
            return;
        }
    }
    let settings = Data::new();
    settings.set_str("server", server);
    settings.set_str("key", key);
    let made = unsafe {
        obs::obs_service_create(
            crate::service::OBS_CUSTOM_ID.as_ptr(),
            c"default_service".as_ptr(),
            settings.as_ptr(),
            ptr::null_mut(),
        )
    };
    if made.is_null() {
        log::warn!("플러그인에 보여 줄 송출 서비스를 만들지 못했다");
        return;
    }
    let old = {
        let mut s = state();
        s.standby_info = (server.to_string(), key.to_string());
        std::mem::replace(&mut s.standby, made as usize)
    };
    if old != 0 {
        unsafe { obs::obs_service_release(old as *mut obs::obs_service_t) };
    }
}

/// 미리보기를 켰는지 알린다.
pub fn set_preview_enabled(on: bool) {
    state().preview_off = !on;
}

/// 프로필 설정 파일에 영상 크기와 프레임을 적는다. 플러그인이 그 파일에서 읽어 간다.
pub fn set_video(video: VideoSpec) {
    let profile = state().configs[0] as *mut ConfigT;
    if profile.is_null() {
        return;
    }
    unsafe {
        let num = |name: &std::ffi::CStr, value: u32| {
            config_set_uint(profile, c"Video".as_ptr(), name.as_ptr(), u64::from(value));
        };
        num(c"BaseCX", video.width);
        num(c"BaseCY", video.height);
        num(c"OutputCX", video.width);
        num(c"OutputCY", video.height);
        num(c"FPSType", 1);
        num(c"FPSInt", video.fps);
        num(c"FPSNum", video.fps);
        num(c"FPSDen", 1);
        config_set_string(profile, c"Video".as_ptr(), c"FPSCommon".as_ptr(), cs(&video.fps.to_string()).as_ptr());
        config_save(profile);
    }
}

/// 프로필 설정 파일에 적힌 영상 크기와 프레임(가로, 세로, 초당 장수). 플러그인이 고쳐 놓았을 수 있다.
pub fn video_config() -> Option<(u32, u32, u32)> {
    let profile = state().configs[0] as *mut ConfigT;
    if profile.is_null() {
        return None;
    }
    unsafe {
        let num = |name: &std::ffi::CStr| config_get_uint(profile, c"Video".as_ptr(), name.as_ptr()) as u32;
        let fps = match num(c"FPSType") {
            // 분수로 적은 경우
            2 => {
                let den = num(c"FPSDen").max(1);
                (f64::from(num(c"FPSNum")) / f64::from(den)).round() as u32
            }
            1 => num(c"FPSInt"),
            _ => st(config_get_string(profile, c"Video".as_ptr(), c"FPSCommon".as_ptr()))
                .split_whitespace()
                .next()
                .and_then(|t| t.parse::<f64>().ok())
                .map_or(0, |f| f.round() as u32),
        };
        let (width, height) = (num(c"BaseCX"), num(c"BaseCY"));
        (width > 0 && height > 0 && fps > 0).then_some((width, height, fps))
    }
}

/// 플러그인이 맡긴 되돌리기를 꺼낸다.
pub(crate) fn take_undo() -> Vec<UndoAction> {
    std::mem::take(&mut state().undo)
}

/// 창의 글자 하나를 번역한다. 플러그인이 맡긴 함수에 먼저 묻고, 없으면 OBS 화면 프로그램의 번역 표에서
/// 찾는다. 못 찾으면 null. 돌려주는 글자열은 플러그인이나 번역 표의 것이라 지우지 않는다.
pub(crate) unsafe fn translate_ui(text: *const c_char) -> *const c_char {
    let (hooks, locale) = {
        let s = state();
        (s.translators.clone(), s.locale)
    };
    for hook in hooks.iter().rev() {
        let cb: TranslateCb = std::mem::transmute(*hook);
        let mut out = ptr::null();
        if cb(text, &mut out) && !out.is_null() {
            return out;
        }
    }
    locale_text(locale, text)
}

unsafe fn locale_text(locale: usize, text: *const c_char) -> *const c_char {
    let mut out = ptr::null();
    if locale != 0 && !text.is_null() && text_lookup_getstr(locale as *mut c_void, text, &mut out) {
        return out;
    }
    ptr::null()
}

/// 주 창의 핸들. 플러그인이 대화 상자의 부모 창으로 쓴다.
pub fn set_window(hwnd: *mut c_void) {
    state().hwnd = hwnd as usize;
}

pub fn set_collection_name(name: &str) {
    state().collection = name.to_string();
}

/// 녹화 폴더를 알린다. 스크립트가 "녹화가 어디에 저장되나"를 물을 때 쓴다.
pub fn set_record_dir(dir: &Path) {
    let text = dir.display().to_string();
    let mut s = state();
    let profile = s.configs[0] as *mut ConfigT;
    if !profile.is_null() {
        let value = cs(&text);
        unsafe {
            config_set_string(profile, c"SimpleOutput".as_ptr(), c"FilePath".as_ptr(), value.as_ptr());
            config_set_string(profile, c"AdvOut".as_ptr(), c"RecFilePath".as_ptr(), value.as_ptr());
        }
    }
    s.record_dir = text;
}

pub(crate) fn screenshot_taken(path: &Path) {
    state().last_screenshot = path.display().to_string();
    fire(event::SCREENSHOT_TAKEN);
}

/// 등록된 곳에 알린다. 상태 잠금을 잡지 않은 채로 불러야 한다. OBS 처럼 화면 스레드에서 부르고,
/// 다 받을 때까지 기다린다.
pub(crate) fn fire(event: i32) {
    let list = state().events.clone();
    if list.is_empty() {
        return;
    }
    ui::run_sync(|| {
        for (cb, data) in list {
            unsafe { cb(event, data as *mut c_void) };
        }
    });
}

/// 다 불러왔다는 알림(FINISHED_LOADING)을 미루게 한다. 프로그램이 켜지면서 스크립트를 되살리기 전에 부른다:
/// OBS 에서는 스크립트가 다 올라온 뒤에 이 알림이 나간다.
pub fn hold_loading() {
    HOLD_LOADING.store(true, Ordering::SeqCst);
}

/// 미뤄 둔 "다 불러왔다" 알림을 내보낸다. 다음 상태 맞춤 때 나간다.
pub fn finish_loading() {
    HOLD_LOADING.store(false, Ordering::SeqCst);
}

static HOLD_LOADING: AtomicBool = AtomicBool::new(false);

/// "다 불러왔다"를 이미 알렸는지. 그 전은 프로그램이 켜지는 중이다.
pub(crate) fn loaded() -> bool {
    state().loaded
}

/// 송출(0), 녹화(1), 다시보기(2)를 곧 켠다(`start`)거나 끈다고 알린다. 출력에 시키기 **전에** 부른다.
/// OBS 는 "곧 켠다"를 시키기 전에, "켜졌다"를 출력이 켜진 뒤에 따로 알린다. 플러그인은 그 사이에 출력의
/// 설정을 손본다.
pub(crate) fn about_to(output: usize, start: bool) {
    let events: [[i32; 2]; 3] = [
        [event::STREAMING_STOPPING, event::STREAMING_STARTING],
        [event::RECORDING_STOPPING, event::RECORDING_STARTING],
        [event::REPLAY_BUFFER_STOPPING, event::REPLAY_BUFFER_STARTING],
    ];
    {
        let mut s = state();
        let on = [s.streaming, s.recording, s.replay];
        if !s.installed || output >= 3 || on[output] == start || s.announced[output] == Some(start) {
            return;
        }
        s.announced[output] = Some(start);
    }
    fire(events[output][usize::from(start)]);
}

/// 켠다고 알렸는데([`about_to`]) 켜지 못했다. OBS 처럼 "꺼졌다"를 알려 플러그인이 기다리지 않게 한다.
pub(crate) fn failed(output: usize) {
    let events = [event::STREAMING_STOPPED, event::RECORDING_STOPPED, event::REPLAY_BUFFER_STOPPED];
    let was = state().announced.get_mut(output).and_then(Option::take);
    if was == Some(true) {
        fire(events[output]);
    }
}

/// 고를 수 있는 전환 전부를 알린다. 플러그인이 "어떤 전환이 있나"를 물을 때 쓴다.
pub(crate) fn set_transitions(list: Vec<Source>) {
    let changed = {
        let mut s = state();
        let keys: Vec<(usize, String)> = list.iter().map(|x| (x.ptr() as usize, x.name())).collect();
        // 처음 알릴 때는 바뀐 것이 아니다.
        let changed = keys != s.transition_keys && !s.transition_keys.is_empty();
        s.transition_keys = keys;
        s.transitions = list;
        changed
    };
    if changed {
        fire(event::TRANSITION_LIST_CHANGED);
    }
}

/// 전환이 끝났다고 알린다.
pub(crate) fn transition_stopped() {
    fire(event::TRANSITION_STOPPED);
}

/// T 바의 자리(0~1023)를 알린다.
pub(crate) fn set_tbar(position: i32) {
    let position = position.clamp(0, 1023);
    let changed = std::mem::replace(&mut state().tbar, position) != position;
    if changed {
        fire(event::TBAR_VALUE_CHANGED);
    }
}

/// 플러그인이 장면 묶음 저장을 미뤄 달라고 했는지. 그동안은 자동 저장을 건너뛴다.
pub fn saves_deferred() -> bool {
    state().defer_save > 0
}

/// 전환이 끝났는지, T 바가 움직였는지 보고 알린다.
pub(crate) fn poll_transitions() {
    static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let stops = crate::transitions::transition_stops();
    if SEEN.swap(stops, Ordering::SeqCst) != stops {
        transition_stopped();
    }
    set_tbar(crate::transitions::tbar_position() as i32);
}

/// 프로필을 곧 바꾼다고 알린다. 바꾸기 전에 부른다.
pub fn profile_changing() {
    fire(event::PROFILE_CHANGING);
}

/// 지금 프로필의 이름을 `name` 으로 바꿨다고 알린다. 다른 프로필로 갈아탄 것이 아니므로
/// "프로필이 바뀌었다"는 알리지 않는다.
pub fn profile_renamed(name: &str) {
    {
        let mut s = state();
        s.profile = name.to_string();
        let profile = s.configs[0] as *mut ConfigT;
        if !profile.is_null() {
            unsafe { config_set_string(profile, c"General".as_ptr(), c"Name".as_ptr(), cs(name).as_ptr()) };
        }
    }
    fire(event::PROFILE_RENAMED);
}

/// 지금 장면 묶음의 이름을 `name` 으로 바꿨다고 알린다.
pub fn collection_renamed(name: &str) {
    state().collection = name.to_string();
    fire(event::SCENE_COLLECTION_RENAMED);
}

/// 장면 묶음을 곧 바꾼다(`changing`)거나 다 바꿨다고 알린다. 엔진이 묶음을 불러오며 알리는 것 말고,
/// 프로그램이 묶음을 베끼거나 새로 만들어 갈아탈 때 쓴다.
pub fn collection_event(changing: bool) {
    fire(if changing { event::SCENE_COLLECTION_CHANGING } else { event::SCENE_COLLECTION_CHANGED });
}

/// 장면 묶음을 저장하거나(`saving`) 불러온 뒤에, 플러그인이 제 자료를 넣고 빼게 한다.
pub(crate) fn run_saves(data: &Data, saving: bool) {
    let list = state().saves.clone();
    if list.is_empty() {
        return;
    }
    ui::run_sync(|| {
        for (cb, private) in list {
            unsafe { cb(data.as_ptr(), saving, private as *mut c_void) };
        }
    });
}

/// 장면 묶음을 불러오기 직전에 부른다.
pub(crate) fn run_preloads(data: &Data) {
    let list = state().preloads.clone();
    if list.is_empty() {
        return;
    }
    ui::run_sync(|| {
        for (cb, private) in list {
            unsafe { cb(data.as_ptr(), false, private as *mut c_void) };
        }
    });
}

/// 쥐고 있던 장면을 놓는다. 장면 묶음을 비우기 전에 불러야 소스가 제때 지워진다.
pub(crate) fn forget_sources() {
    let (scenes, program, preview) = {
        let mut s = state();
        s.scene_keys.clear();
        (std::mem::take(&mut s.scenes), s.program.take(), s.preview.take())
    };
    drop((scenes, program, preview));
}

/// 엔진이 지금 상태를 넘겨주는 꾸러미.
pub(crate) struct Now {
    pub scenes: Vec<Source>,
    pub program: Option<Source>,
    pub preview: Option<Source>,
    pub transition: Option<Source>,
    pub transition_ms: u32,
    pub studio: bool,
    pub streaming: bool,
    pub recording: bool,
    pub paused: bool,
    pub replay: bool,
    pub camera: bool,
    /// 송출, 녹화, 다시보기, 가상 카메라 출력. 없으면 null.
    pub outputs: [*mut obs::obs_output_t; 4],
    pub service: *mut obs::obs_service_t,
    pub record_path: Option<String>,
    pub last_clip: Option<String>,
}

fn source_ptr(source: &Option<Source>) -> usize {
    source.as_ref().map_or(0, |s| s.ptr() as usize)
}

/// 엔진의 상태를 받아 적고, 달라진 것을 플러그인에 알린다. 알린 것이 있으면 true.
pub(crate) fn sync(now: Now) -> bool {
    let mut events = Vec::new();
    {
        let mut s = state();
        if !s.installed {
            return false;
        }
        // 프로그램이 "아직 덜 불러왔다"고 해 두었으면([`hold_loading`]) 다 불러왔다는 알림을 미룬다.
        if !s.loaded && !HOLD_LOADING.load(Ordering::SeqCst) {
            s.loaded = true;
            events.push(event::FINISHED_LOADING);
        }
        let keys: Vec<(usize, String)> = now.scenes.iter().map(|x| (x.ptr() as usize, x.name())).collect();
        if keys != s.scene_keys {
            events.push(event::SCENE_LIST_CHANGED);
            s.scene_keys = keys;
        }
        s.scenes = now.scenes;
        if source_ptr(&now.program) != source_ptr(&s.program) {
            events.push(event::SCENE_CHANGED);
        }
        s.program = now.program;
        if now.studio != s.studio {
            events.push(if now.studio { event::STUDIO_MODE_ENABLED } else { event::STUDIO_MODE_DISABLED });
            s.studio = now.studio;
        }
        if now.studio && source_ptr(&now.preview) != source_ptr(&s.preview) {
            events.push(event::PREVIEW_SCENE_CHANGED);
        }
        s.preview = now.preview;
        if source_ptr(&now.transition) != source_ptr(&s.transition) {
            events.push(event::TRANSITION_CHANGED);
        }
        s.transition = now.transition;
        if now.transition_ms != s.transition_ms {
            events.push(event::TRANSITION_DURATION_CHANGED);
            s.transition_ms = now.transition_ms;
        }
        for (slot, output) in s.outputs.iter_mut().zip(now.outputs) {
            unsafe {
                let old = *slot as *mut obs::obs_weak_output_t;
                let same = !old.is_null() && !output.is_null() && obs::obs_weak_output_references_output(old, output);
                if !same {
                    if !old.is_null() {
                        obs::obs_weak_output_release(old);
                    }
                    *slot = if output.is_null() { 0 } else { obs::obs_output_get_weak_output(output) as usize };
                }
            }
        }
        if s.service != now.service as usize {
            unsafe {
                if s.service != 0 {
                    obs::obs_service_release(s.service as *mut obs::obs_service_t);
                }
                s.service = if now.service.is_null() { 0 } else { obs::obs_service_get_ref(now.service) as usize };
            }
        }
        // "곧 켠다/끈다"는 실제로 시키기 전에 따로 알린다([`about_to`]). 이미 알렸으면 여기서는 끝난 것만 알린다.
        let mut announced = s.announced;
        let mut flip = |at: usize, was: &mut bool, is: bool, on: [i32; 2], off: [i32; 2]| {
            if *was != is {
                let [before, after] = if is { on } else { off };
                if announced.get(at).copied().flatten() != Some(is) {
                    events.push(before);
                }
                events.push(after);
                *was = is;
            }
            if let Some(slot) = announced.get_mut(at) {
                // 켠다고 알렸는데 켜지지 않았으면 다음 바퀴에 [`failed`] 가 치운다. 뜻대로 됐으면 여기서 치운다.
                if *slot == Some(is) {
                    *slot = None;
                }
            }
        };
        flip(
            0,
            &mut s.streaming,
            now.streaming,
            [event::STREAMING_STARTING, event::STREAMING_STARTED],
            [event::STREAMING_STOPPING, event::STREAMING_STOPPED],
        );
        if s.recording && !now.recording {
            s.last_recording = s.record_path.take().unwrap_or_default();
        }
        if now.recording {
            s.record_path = now.record_path;
        }
        flip(
            1,
            &mut s.recording,
            now.recording,
            [event::RECORDING_STARTING, event::RECORDING_STARTED],
            [event::RECORDING_STOPPING, event::RECORDING_STOPPED],
        );
        flip(
            2,
            &mut s.replay,
            now.replay,
            [event::REPLAY_BUFFER_STARTING, event::REPLAY_BUFFER_STARTED],
            [event::REPLAY_BUFFER_STOPPING, event::REPLAY_BUFFER_STOPPED],
        );
        flip(
            usize::MAX,
            &mut s.camera,
            now.camera,
            [event::VIRTUALCAM_STARTED, event::VIRTUALCAM_STARTED],
            [event::VIRTUALCAM_STOPPED, event::VIRTUALCAM_STOPPED],
        );
        s.announced = announced;
        // 멈춘 채로 녹화를 끝내면 "이어짐" 알림 없이 끝난 것으로 친다(OBS 도 그렇다).
        let paused = now.paused && now.recording;
        if paused != s.paused {
            if now.recording {
                events.push(if paused { event::RECORDING_PAUSED } else { event::RECORDING_UNPAUSED });
            }
            s.paused = paused;
        }
        if let Some(clip) = now.last_clip {
            if clip != s.last_replay {
                s.last_replay = clip;
                events.push(event::REPLAY_BUFFER_SAVED);
            }
        }
    }
    events.dedup();
    for e in &events {
        fire(*e);
    }
    if !events.is_empty() {
        tray_refresh();
    }
    !events.is_empty()
}

// ── 등록과 해제 ───────────────────────────────────────────────────────

/// `obs_frontend_set_callbacks_internal` 의 C++ 이름(MSVC).
const SET_CALLBACKS: &[u8] = b"?obs_frontend_set_callbacks_internal@@YAXPEAUobs_frontend_callbacks@@@Z\0";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn set_callbacks(object: *mut c_void) -> bool {
    let mut module = GetModuleHandleW(wide("obs-frontend-api.dll").as_ptr());
    if module.is_null() {
        let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("obs-frontend-api.dll")));
        if let Some(path) = beside.filter(|p| p.exists()) {
            module = LoadLibraryW(wide(&path.display().to_string()).as_ptr());
        }
    }
    if module.is_null() {
        return false;
    }
    let Some(set) = GetProcAddress(module, SET_CALLBACKS.as_ptr()) else {
        return false;
    };
    let set: unsafe extern "C" fn(*mut c_void) = std::mem::transmute(set);
    set(object);
    true
}

unsafe fn open_config(path: &Path) -> *mut ConfigT {
    let mut config = ptr::null_mut();
    let Some(text) = path.to_str() else {
        return config;
    };
    if config_open(&mut config, cs(text).as_ptr(), CONFIG_OPEN_ALWAYS) != 0 {
        return ptr::null_mut();
    }
    config
}

/// 프런트엔드 API 를 받기 시작한다. libobs 를 켜기 **전에** 부른다: OBS 에 딸려 오는 플러그인(브라우저
/// 소스)이 불려 올라오면서 바로 이벤트를 받겠다고 등록하기 때문이다. libobs 가 켜지면 [`ready`] 를 부른다.
pub(crate) fn install(home: &Path, video: VideoSpec) {
    let dir = home.join("obs-compat");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!("OBS 호환 설정 폴더를 만들지 못했다: {e}");
    }
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    if let Some(beside) = &beside {
        // 화면 스레드와 Qt 를 먼저 띄운다. 플러그인이 불려 올라오기 전에 있어야 한다.
        ui::start(beside);
    }
    unsafe {
        // OBS 화면 프로그램의 글자. 플러그인 창의 "확인", "취소" 같은 글자가 여기서 나온다.
        let locale = beside.as_ref().map_or(ptr::null_mut(), |beside| {
            let base = beside.join("data").join("obs-studio").join("locale");
            let file = |name: &str| cs(&base.join(name).display().to_string().replace('\\', "/"));
            let lookup = text_lookup_create(file("en-US.ini").as_ptr());
            if !lookup.is_null() {
                text_lookup_add(lookup, file("ko-KR.ini").as_ptr());
            }
            lookup
        });
        let profile = open_config(&dir.join("basic.ini"));
        let app = open_config(&dir.join("global.ini"));
        let user = open_config(&dir.join("user.ini"));
        if !profile.is_null() {
            let set = |section: &std::ffi::CStr, name: &std::ffi::CStr, value: &str| {
                config_set_string(profile, section.as_ptr(), name.as_ptr(), cs(value).as_ptr());
            };
            let num = |section: &std::ffi::CStr, name: &std::ffi::CStr, value: u32| {
                config_set_uint(profile, section.as_ptr(), name.as_ptr(), u64::from(value));
            };
            set(c"General", c"Name", "HooK Live");
            set(c"Output", c"Mode", "Simple");
            set(c"SimpleOutput", c"RecFormat2", "mkv");
            set(c"AdvOut", c"RecFormat2", "mkv");
            num(c"Video", c"BaseCX", video.width);
            num(c"Video", c"BaseCY", video.height);
            num(c"Video", c"OutputCX", video.width);
            num(c"Video", c"OutputCY", video.height);
            num(c"Video", c"FPSType", 1);
            num(c"Video", c"FPSInt", video.fps);
            num(c"Video", c"FPSNum", video.fps);
            num(c"Video", c"FPSDen", 1);
            set(c"Video", c"FPSCommon", &video.fps.to_string());
            num(c"Audio", c"SampleRate", 48000);
            set(c"Audio", c"ChannelSetup", "Stereo");
            config_save(profile);
        }
        for config in [app, user] {
            if !config.is_null() {
                config_set_string(config, c"General".as_ptr(), c"Language".as_ptr(), c"ko-KR".as_ptr());
            }
        }
        {
            let mut s = state();
            s.configs = [profile as usize, app as usize, user as usize];
            s.collection = "HooK Live".into();
            s.profile = "HooK Live".into();
            s.profile_dir = dir.display().to_string();
            s.locale = locale as usize;
        }
        let object = &OBJECT as *const Object as *mut c_void;
        if set_callbacks(object) {
            state().installed = true;
            log::info!("OBS 프런트엔드 API 를 받기 시작했다");
        } else {
            log::warn!("obs-frontend-api.dll 을 찾지 못했다. 프런트엔드 API 를 쓰는 플러그인·스크립트는 반쪽만 돈다.");
        }
    }
}

/// libobs 가 켜진 뒤에 부른다. 플러그인이 "화면 스레드에서 해 달라"고 넘기는 일을 받기 시작한다.
pub(crate) fn ready() {
    UI_STOPPING.store(false, Ordering::SeqCst);
    unsafe {
        obs::obs_set_ui_task_handler(Some(ui_task));
        for (at, (name, label)) in HOTKEYS.iter().enumerate() {
            let id = obs::obs_hotkey_register_frontend(name.as_ptr(), label.as_ptr(), Some(hotkey), at as *mut c_void);
            if at == 0 {
                START_HOTKEY.store(id, Ordering::Relaxed);
            }
        }
        // OBS 는 단축키가 눌리면 그 일을 화면 스레드로 돌려서 한다. 스크립트와 플러그인은 그렇게 불릴 줄
        // 알고 짜여 있고, 원격 조종(`TriggerHotkeyByName`)은 이 길이 열려 있어야만 단축키를 누를 수 있다.
        obs::obs_hotkey_set_callback_routing_func(Some(route_hotkey), ptr::null_mut());
        obs::obs_hotkey_enable_callback_rerouting(true);
    }
    if ui::qt().is_some() {
        spawn_dock_ticker();
    }
}

unsafe extern "C" fn route_hotkey(_: *mut c_void, id: obs::obs_hotkey_id, pressed: bool) {
    ui::post(move || unsafe { obs::obs_hotkey_trigger_routed_callback(id, pressed) });
}

/// OBS 화면이 등록하는 단축키. 원격 조종 프로그램(Stream Deck 같은 것)과 스크립트가 이 이름으로
/// 누른다(obs-websocket 의 `TriggerHotkeyByName`). 이름은 OBS 와 같아야 하고, 순서는 [`hotkey`] 와 맞춘다.
const HOTKEYS: [(&std::ffi::CStr, &std::ffi::CStr); 19] = [
    (c"OBSBasic.StartStreaming", c"방송 시작"),
    (c"OBSBasic.StopStreaming", c"방송 끝"),
    (c"OBSBasic.ForceStopStreaming", c"방송 바로 끊기"),
    (c"OBSBasic.StartRecording", c"녹화 시작"),
    (c"OBSBasic.StopRecording", c"녹화 끝"),
    (c"OBSBasic.PauseRecording", c"녹화 잠깐 멈춤"),
    (c"OBSBasic.UnpauseRecording", c"녹화 이어 하기"),
    (c"OBSBasic.SplitFile", c"녹화 파일 나누기"),
    (c"OBSBasic.AddChapterMarker", c"녹화에 챕터 넣기"),
    (c"OBSBasic.StartReplayBuffer", c"다시보기 시작"),
    (c"OBSBasic.StopReplayBuffer", c"다시보기 끝"),
    (c"OBSBasic.StartVirtualCam", c"가상 카메라 시작"),
    (c"OBSBasic.StopVirtualCam", c"가상 카메라 끝"),
    (c"OBSBasic.EnablePreview", c"미리보기 켜기"),
    (c"OBSBasic.DisablePreview", c"미리보기 끄기"),
    (c"OBSBasic.EnablePreviewProgram", c"스튜디오 모드 켜기"),
    (c"OBSBasic.DisablePreviewProgram", c"스튜디오 모드 끄기"),
    (c"OBSBasic.Transition", c"장면 넘기기"),
    (c"OBSBasic.Screenshot", c"방송 화면 찍기"),
];

unsafe extern "C" fn hotkey(data: *mut c_void, _: obs::obs_hotkey_id, _: *mut obs::obs_hotkey_t, pressed: bool) {
    if !pressed {
        return;
    }
    request(match data as usize {
        0 if panel_generation().is_some() => return, // OBS 단축키로 다른 채널을 시작하지 않는다.
        0 => Request::StreamStart,
        1 => Request::StreamStop,
        2 => Request::StreamStopNow,
        3 => Request::RecordStart,
        4 => Request::RecordStop,
        5 => Request::RecordPause(true),
        6 => Request::RecordPause(false),
        7 => Request::RecordSplit,
        8 => Request::RecordChapter(String::new()),
        9 => Request::ReplayStart,
        10 => Request::ReplayStop,
        11 => Request::CameraStart,
        12 => Request::CameraStop,
        13 => Request::PreviewEnabled(true),
        14 => Request::PreviewEnabled(false),
        15 => Request::Studio(true),
        16 => Request::Studio(false),
        17 => Request::Take,
        18 => Request::Screenshot,
        _ => return,
    });
}

/// 받기를 그만둔다. libobs 를 내리기 전에 부른다.
pub(crate) fn uninstall() {
    unsafe {
        obs::obs_hotkey_enable_callback_rerouting(false);
        // OBS 32.1은 핸들러 등록 직후 set_ui_thread를 큐에 넣어 None이면 실패한다.
        // 컨텍스트가 핸들러를 해제할 때까지 종료된 UI로 새 작업을 보내지 않는다.
        UI_STOPPING.store(true, Ordering::SeqCst);
    }
    TICK_STOP.store(true, Ordering::SeqCst);
    wake_dock_ticker();
    // 알림 영역 아이콘을 거둔다. 그냥 두면 프로그램이 끝난 뒤에도 마우스를 올릴 때까지 남아 있다.
    // 본 창 안에 넣어 둔 독 자리도 숨긴다.
    let tray = state().tray;
    if let Some(qt) = ui::qt() {
        ui::call(Duration::from_millis(500), move || unsafe {
            if tray != 0 {
                qt.tray_show(tray as *mut c_void, false);
            }
            qt.hide_main();
        });
    }
    // 플러그인이 내려가기 전에 화면 스레드를 멈춘다. 그 뒤에 플러그인 창으로 메시지가 가면 안 된다.
    ui::stop();
    detach();
}

/// 받기를 그만둔다. libobs 가 켜지지 못했을 때도 부를 수 있게 libobs 의 상태는 건드리지 않는다.
pub(crate) fn detach() {
    let was = std::mem::take(&mut state().installed);
    if was {
        unsafe { set_callbacks(ptr::null_mut()) };
    }
    let old = std::mem::take(&mut *state());
    unsafe {
        // EXIT 전송, Qt 플러그인 해제, UI 종료와 콜백 분리 뒤에 회수한다.
        for config in old.configs {
            if config != 0 { config_close(config as *mut ConfigT); }
        }
        if old.locale != 0 { text_lookup_destroy(old.locale as *mut c_void); }
        for weak in old.outputs {
            if weak != 0 {
                obs::obs_weak_output_release(weak as *mut obs::obs_weak_output_t);
            }
        }
        for service in [old.service, old.standby] {
            if service != 0 {
                obs::obs_service_release(service as *mut obs::obs_service_t);
            }
        }
        for canvas in &old.canvases {
            obs::obs_canvas_release(*canvas as *mut obs::obs_canvas_t);
        }
    }
    drop(old);
    take_requests();
}

// ── "화면 스레드"에서 해 달라는 일 ────────────────────────────────────
//
// 플러그인은 `obs_queue_task(OBS_TASK_UI, …)` 로 일을 화면 스레드에 넘기곤 한다. 받을 곳이 없으면
// libobs 가 그 일을 버린다. 화면 스레드([`crate::ui`])가 차례로 처리한다.

static UI_STOPPING: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn ui_task(task: obs::obs_task_t, param: *mut c_void, wait: bool) {
    if UI_STOPPING.load(Ordering::SeqCst) { return; }
    let Some(task) = task else {
        return;
    };
    let param = param as usize;
    if wait {
        ui::run_sync(|| task(param as *mut c_void));
    } else {
        ui::post(move || task(param as *mut c_void));
    }
}

// ── 가상 함수표 ───────────────────────────────────────────────────────

/// C++ 객체의 모양: 맨 앞에 가상 함수표 포인터 하나.
#[repr(C)]
struct Object {
    vtable: *const [*const c_void; SLOTS],
}

// SAFETY: 바뀌지 않는 표를 가리킬 뿐이다.
unsafe impl Sync for Object {}

struct Table([*const c_void; SLOTS]);

// SAFETY: 함수 주소만 담긴, 바뀌지 않는 표다.
unsafe impl Sync for Table {}

const SLOTS: usize = 98;

type This = *mut c_void;

/// DARRAY(obs_source_t *) 와 같은 모양.
#[repr(C)]
struct SourceList {
    array: *mut *mut obs::obs_source_t,
    num: usize,
    capacity: usize,
}

unsafe fn push_source(list: *mut SourceList, source: &Source) {
    let Some(list) = list.as_mut() else {
        return;
    };
    if list.num == list.capacity {
        let capacity = (list.capacity * 2).max(8);
        list.array = obs::brealloc(list.array as *mut c_void, capacity * std::mem::size_of::<*mut obs::obs_source_t>())
            as *mut *mut obs::obs_source_t;
        list.capacity = capacity;
    }
    // 받는 쪽이 놓아 주므로 참조를 하나 더한다.
    *list.array.add(list.num) = obs::obs_source_get_ref(source.ptr());
    list.num += 1;
}

/// 받는 쪽이 `bfree` 로 지우는 글자열. 비어 있으면 null.
unsafe fn bstr(text: &str) -> *mut c_char {
    if text.is_empty() {
        return ptr::null_mut();
    }
    let bytes = text.as_bytes();
    let out = obs::bmalloc(bytes.len() + 1) as *mut u8;
    ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
    *out.add(bytes.len()) = 0;
    out as *mut c_char
}

unsafe fn new_ref(source: &Option<Source>) -> *mut obs::obs_source_t {
    source.as_ref().map_or(ptr::null_mut(), |s| obs::obs_source_get_ref(s.ptr()))
}

unsafe fn output_ref(slot: usize) -> *mut obs::obs_output_t {
    let weak = state().outputs[slot] as *mut obs::obs_weak_output_t;
    if weak.is_null() {
        ptr::null_mut()
    } else {
        obs::obs_weak_output_get_output(weak)
    }
}

// 아무 일도 하지 않는 칸. 인자가 몇 개든 호출한 쪽이 스택을 치우므로(x64) 한 함수로 돌려 쓴다.
unsafe extern "C" fn nop(_: This) {}
unsafe extern "C" fn destroy(this: This, _flags: u32) -> *mut c_void {
    this
}

unsafe extern "C" fn main_window(_: This) -> *mut c_void {
    ui::qt().map_or(ptr::null_mut(), |qt| qt.main_window())
}
unsafe extern "C" fn main_window_handle(_: This) -> *mut c_void {
    // OBS 는 Qt 주 창의 손잡이를 준다. Qt 가 없을 때만 이 프로그램의 창을 준다.
    match ui::qt() {
        Some(qt) => qt.main_hwnd() as *mut c_void,
        None => state().hwnd as *mut c_void,
    }
}
unsafe extern "C" fn get_scenes(_: This, list: *mut SourceList) {
    let scenes = state().scenes.clone();
    for scene in &scenes {
        push_source(list, scene);
    }
}
unsafe extern "C" fn current_scene(_: This) -> *mut obs::obs_source_t {
    new_ref(&state().program)
}
unsafe extern "C" fn set_current_scene(_: This, scene: *mut obs::obs_source_t) {
    if !scene.is_null() {
        request(Request::Scene(st(obs::obs_source_get_name(scene))));
    }
}
unsafe extern "C" fn get_transitions(_: This, list: *mut SourceList) {
    let (all, current) = {
        let s = state();
        (s.transitions.clone(), s.transition.clone())
    };
    for transition in &all {
        push_source(list, transition);
    }
    // 목록을 아직 받지 못했으면 지금 전환만이라도 준다.
    if let (true, Some(transition)) = (all.is_empty(), &current) {
        push_source(list, transition);
    }
}
unsafe extern "C" fn current_transition(_: This) -> *mut obs::obs_source_t {
    new_ref(&state().transition)
}
unsafe extern "C" fn set_current_transition(_: This, transition: *mut obs::obs_source_t) {
    if transition.is_null() {
        return;
    }
    // 목록에서 받아 간 전환이면 그 전환 그대로 고른다(같은 종류가 여럿일 수 있다). 플러그인이 스스로 만든
    // 전환이면 종류만 따른다.
    let known = state().transitions.iter().any(|t| t.ptr() == transition);
    request(if known {
        Request::TransitionNamed(st(obs::obs_source_get_name(transition)))
    } else {
        Request::Transition(st(obs::obs_source_get_id(transition)))
    });
}
unsafe extern "C" fn release_tbar(_: This) {
    request(Request::TbarRelease);
}
unsafe extern "C" fn tbar_position(_: This) -> i32 {
    state().tbar
}
unsafe extern "C" fn set_tbar_position(_: This, position: i32) {
    request(Request::Tbar(position.clamp(0, 1023)));
}
unsafe extern "C" fn defer_save_begin(_: This) {
    state().defer_save += 1;
}
unsafe extern "C" fn defer_save_end(_: This) {
    let done = {
        let mut s = state();
        s.defer_save = s.defer_save.saturating_sub(1);
        s.defer_save == 0
    };
    // 미루는 동안 건너뛴 저장을 여기서 한 번 한다.
    if done {
        request(Request::Save);
    }
}
unsafe extern "C" fn is_theme_dark(_: This) -> bool {
    THEME_DARK.load(Ordering::SeqCst)
}
unsafe extern "C" fn transition_duration(_: This) -> i32 {
    state().transition_ms as i32
}
unsafe extern "C" fn set_transition_duration(_: This, ms: i32) {
    request(Request::TransitionMs(ms.max(0) as u32));
}
unsafe extern "C" fn current_collection(_: This) -> *mut c_char {
    bstr(&state().collection.clone())
}
unsafe extern "C" fn current_profile(_: This) -> *mut c_char {
    bstr(&state().profile.clone())
}
unsafe extern "C" fn current_profile_path(_: This) -> *mut c_char {
    bstr(&state().profile_dir.clone())
}

/// MSVC 의 `std::string` 과 같은 모양(릴리스 빌드): 짧으면 안에, 길면 따로 잡은 곳에 둔다.
#[repr(C)]
struct StdString {
    buf: [u8; 16],
    size: usize,
    cap: usize,
}

/// MSVC 의 `std::vector<std::string>` 과 같은 모양(릴리스 빌드): 처음, 끝, 잡아 둔 끝.
#[repr(C)]
struct StdStrings {
    first: *mut StdString,
    last: *mut StdString,
    end: *mut StdString,
}

/// C 런타임의 `malloc`. `std::vector` 를 채울 때는 받는 쪽(obs-frontend-api.dll)이 `free` 로 지울 수
/// 있는 곳에 잡아야 한다.
fn crt_malloc() -> Option<unsafe extern "C" fn(usize) -> *mut c_void> {
    static FOUND: OnceLock<usize> = OnceLock::new();
    let addr = *FOUND.get_or_init(|| unsafe {
        let module = GetModuleHandleW(wide("ucrtbase.dll").as_ptr());
        if module.is_null() {
            return 0;
        }
        GetProcAddress(module, c"malloc".as_ptr() as *const u8).map_or(0, |f| f as usize)
    });
    (addr != 0).then(|| unsafe { std::mem::transmute(addr) })
}

/// 빈 `std::vector<std::string>` 에 이름을 채운다.
///
/// MSVC 는 4096 바이트 이상을 잡을 때 앞에 표시를 따로 둔다. 그 길을 타지 않도록 개수(120개)와
/// 이름 길이(1000 바이트)를 그 아래로 묶는다.
unsafe fn fill_strings(out: *mut StdStrings, names: &[String]) {
    let (Some(out), Some(malloc)) = (out.as_mut(), crt_malloc()) else {
        return;
    };
    if !out.first.is_null() || names.is_empty() {
        return;
    }
    let names = &names[..names.len().min(120)];
    let array = malloc(names.len() * std::mem::size_of::<StdString>()) as *mut StdString;
    if array.is_null() {
        return;
    }
    for (i, name) in names.iter().enumerate() {
        let mut len = name.len().min(1000);
        while !name.is_char_boundary(len) {
            len -= 1;
        }
        let bytes = &name.as_bytes()[..len];
        let mut text = StdString {
            buf: [0; 16],
            size: len,
            cap: 15,
        };
        if len <= 15 {
            text.buf[..len].copy_from_slice(bytes);
        } else {
            let heap = malloc(len + 1) as *mut u8;
            if heap.is_null() {
                text.size = 0;
            } else {
                ptr::copy_nonoverlapping(bytes.as_ptr(), heap, len);
                *heap.add(len) = 0;
                ptr::write(text.buf.as_mut_ptr() as *mut *mut u8, heap);
                text.cap = len;
            }
        }
        ptr::write(array.add(i), text);
    }
    out.first = array;
    out.last = array.add(names.len());
    out.end = out.last;
}

unsafe extern "C" fn get_collections(_: This, out: *mut StdStrings) {
    let names = state().collections.clone();
    fill_strings(out, &names);
}
unsafe extern "C" fn set_collection(_: This, name: *const c_char) {
    let name = st(name);
    if !name.is_empty() && name != state().collection {
        request(Request::Collection(name));
    }
}
unsafe extern "C" fn add_collection(_: This, name: *const c_char) -> bool {
    let name = st(name);
    let taken = state().collections.iter().any(|n| n.eq_ignore_ascii_case(&name));
    if name.trim().is_empty() || taken {
        return false;
    }
    request(Request::CollectionNew(name));
    true
}
unsafe extern "C" fn get_profiles(_: This, out: *mut StdStrings) {
    let names = state().profiles.clone();
    fill_strings(out, &names);
}
unsafe extern "C" fn set_profile(_: This, name: *const c_char) {
    let name = st(name);
    if !name.is_empty() && name != state().profile {
        request(Request::Profile(name));
    }
}
unsafe extern "C" fn create_profile(_: This, name: *const c_char) {
    let name = st(name);
    if !name.trim().is_empty() {
        request(Request::ProfileNew(name));
    }
}
unsafe extern "C" fn duplicate_profile(_: This, name: *const c_char) {
    let name = st(name);
    if !name.trim().is_empty() {
        request(Request::ProfileCopy(name));
    }
}
unsafe extern "C" fn delete_profile(_: This, name: *const c_char) {
    let name = st(name);
    if !name.is_empty() {
        request(Request::ProfileRemove(name));
    }
}
unsafe extern "C" fn streaming_start(_: This) {
    request(Request::StreamStart);
}
unsafe extern "C" fn streaming_stop(_: This) {
    request(Request::StreamStop);
}
unsafe extern "C" fn streaming_active(_: This) -> bool {
    state().streaming
}
unsafe extern "C" fn recording_start(_: This) {
    request(Request::RecordStart);
}
unsafe extern "C" fn recording_stop(_: This) {
    request(Request::RecordStop);
}
unsafe extern "C" fn recording_active(_: This) -> bool {
    state().recording
}
unsafe extern "C" fn recording_pause(_: This, pause: bool) {
    request(Request::RecordPause(pause));
}
unsafe extern "C" fn recording_paused(_: This) -> bool {
    state().paused
}
unsafe extern "C" fn recording_split(_: This) -> bool {
    if !state().recording {
        return false;
    }
    request(Request::RecordSplit);
    true
}
unsafe extern "C" fn recording_chapter(_: This, name: *const c_char) -> bool {
    // 챕터는 MP4(hybrid) 로 녹화할 때만 들어간다. OBS 도 그 밖에는 false 를 돌려준다.
    let output = output_ref(1);
    if output.is_null() {
        return false;
    }
    let hybrid = st(obs::obs_output_get_id(output)) == "mp4_output";
    obs::obs_output_release(output);
    if hybrid {
        request(Request::RecordChapter(st(name)));
    }
    hybrid
}
unsafe extern "C" fn replay_start(_: This) {
    request(Request::ReplayStart);
}
unsafe extern "C" fn replay_save(_: This) {
    request(Request::ReplaySave);
}
unsafe extern "C" fn replay_stop(_: This) {
    request(Request::ReplayStop);
}
unsafe extern "C" fn replay_active(_: This) -> bool {
    state().replay
}
/// 알림 영역 아이콘. 플러그인이 이것으로 알림 풍선을 띄운다. 아이콘을 숨겨 두었으면 Qt 가 띄우지 않는다.
unsafe extern "C" fn system_tray(_: This) -> *mut c_void {
    state().tray as *mut c_void
}
unsafe extern "C" fn add_tool(_: This, name: *const c_char, cb: Option<PlainCb>, private: *mut c_void) {
    if let Some(cb) = cb {
        state().tools.push(Tool {
            name: st(name),
            kind: ToolKind::Callback(cb, private as usize),
        });
    }
}
/// 도구 메뉴 항목을 `QAction *` 으로 받아 가는 길. 플러그인이 그 객체에 "눌렸을 때 할 일"을 건다.
unsafe extern "C" fn add_tool_action(_: This, name: *const c_char) -> *mut c_void {
    let Some(qt) = ui::qt() else {
        return ptr::null_mut();
    };
    let name = st(name);
    let action = ui::run_sync(|| qt.new_action(&name)) as usize;
    state().tools.push(Tool {
        name,
        kind: ToolKind::Action(action),
    });
    action as *mut c_void
}
/// 플러그인이 만든 위젯을 독으로 넣어 달라는 길. OBS 처럼 독(`QDockWidget`)에 담아 주 창에 단다.
/// 처음에는 닫혀 있고, 프로그램의 설정 화면에서 붙이거나 띄운다.
unsafe extern "C" fn add_dock(_: This, id: *const c_char, title: *const c_char, widget: *mut c_void) -> bool {
    let Some(qt) = ui::qt() else {
        return false;
    };
    let (id, title) = (st(id), st(title));
    if widget.is_null() || id.is_empty() || state().docks.iter().any(|d| d.id == id) {
        return false;
    }
    let dock = ui::run_sync(|| {
        let dock = qt.wrap_dock(widget, &id, &title);
        join_dock(qt, dock, &id);
        dock
    }) as usize;
    state().docks.push(Dock {
        id,
        title,
        widget: dock,
        owned: true,
        browser: false,
    });
    wake_dock_ticker();
    true
}

static START_HOTKEY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
static STREAMLABS_LOADED: AtomicBool = AtomicBool::new(false);

pub fn streamlabs_loaded() -> bool {
    STREAMLABS_LOADED.load(Ordering::SeqCst)
}

/// 방송 확인 화면만 연다. 최종 승인과 대상 선택은 플러그인이 맡는다.
pub fn open_streamlabs() -> Result<(), String> {
    ui::call(Duration::from_secs(4), || {
        if !streamlabs_loaded() { return Err("Streamlabs 플러그인이 준비되지 않았습니다.".into()); }
        let qt = ui::qt().ok_or("Qt 화면이 없습니다.")?;
        let dock = {
            let s = state();
            if s.streaming { return Err("송출 중에는 연결을 바꿀 수 없습니다.".into()); }
            s.docks.iter().find(|d| d.id == "controlsDock").map(|d| d.widget)
        }.ok_or("Streamlabs 설정 창이 닫혔습니다. 앱을 다시 실행하세요.")?;
        unsafe { qt.open_streamlabs(dock as *mut c_void) }
    }).ok_or("Streamlabs 응답이 늦습니다. 설정 창이 열렸는지 확인하세요.")?
}

/// r144는 post_load에서 controlsDock 없이 시작하면 종료된다.
pub(crate) unsafe fn prepare_streamlabs_controls() -> Result<(), String> {
    let qt = ui::qt().ok_or("Streamlabs에는 Qt 화면이 필요합니다.")?;
    if state().docks.iter().any(|d| d.id == "controlsDock") {
        return Err("다른 플러그인이 controlsDock을 사용하고 있습니다.".into());
    }
    let panel = qt.streamlabs_controls(|_, _| {
        let active = state().streaming;
        if active {
            request(Request::StreamStop);
        } else if let Some(generation) = panel_generation() {
            request(Request::PanelStart(generation));
        }
    })?;
    if !add_dock(ptr::null_mut(), c"controlsDock".as_ptr(), c"Streamlabs".as_ptr(), panel) {
        return Err("Streamlabs 컨트롤 독을 만들 수 없습니다.".into());
    }
    Ok(())
}

/// r144는 post_load 도중 기존 StartStreaming 단축키를 열거하면 생성 중인 객체에
/// 재진입해 멈춘다. 플러그인이 등록 알림을 구독한 직후 이 키만 다시 등록한다.
pub(crate) unsafe fn streamlabs_post_load(post: unsafe extern "C" fn()) {
    let id = START_HOTKEY.swap(usize::MAX, Ordering::Relaxed);
    if id != usize::MAX {
        obs::obs_hotkey_unregister(id);
    }
    post();
    STREAMLABS_LOADED.store(true, Ordering::SeqCst);
    if id != usize::MAX {
        let (name, label) = HOTKEYS[0];
        let new_id = obs::obs_hotkey_register_frontend(name.as_ptr(), label.as_ptr(), Some(hotkey), ptr::null_mut());
        START_HOTKEY.store(new_id, Ordering::Relaxed);
    }
}

/// 독을 주 창에 달고 지켜본다. 화면 스레드에서 부른다. 배치를 되살렸는지는 여기서(화면 스레드에서) 읽는다:
/// 되살리는 일도 이 스레드에서 하므로, 그 사이에 값이 바뀌지 않는다.
unsafe fn join_dock(qt: &ui::QtHost, dock: *mut c_void, id: &str) {
    let (restored, locked) = {
        let l = layout();
        (l.restored, l.locked)
    };
    qt.adopt_dock(dock, id, restored, locked);
    qt.watch_dock(dock, dock_gone, dock_renamed);
}
/// 플러그인이 스스로 만든 독(`QDockWidget *`)을 넣어 달라는 길.
unsafe extern "C" fn add_custom_dock(_: This, id: *const c_char, dock: *mut c_void) -> bool {
    let Some(qt) = ui::qt() else {
        return false;
    };
    let id = st(id);
    if dock.is_null() || id.is_empty() || state().docks.iter().any(|d| d.id == id) {
        return false;
    }
    let title = ui::run_sync(|| {
        join_dock(qt, dock, &id);
        qt.title(dock)
    });
    state().docks.push(Dock {
        title: if title.is_empty() { id.clone() } else { title },
        id,
        widget: dock as usize,
        owned: false,
        browser: false,
    });
    wake_dock_ticker();
    true
}
unsafe extern "C" fn remove_dock(_: This, id: *const c_char) {
    let id = st(id);
    let found = {
        let mut s = state();
        s.docks.iter().position(|d| d.id == id).map(|at| s.docks.remove(at))
    };
    if let (Some(dock), Some(qt)) = (found, ui::qt()) {
        ui::run_sync(|| {
            let widget = dock.widget as *mut c_void;
            qt.forget_dock(widget);
            if dock.owned {
                // 이쪽이 만든 독은 OBS 처럼 그 자리에서 지운다. 나중으로 미루면 플러그인이 내려간 뒤에 지워질 수 있다.
                qt.drop_dock(widget);
            } else {
                // 플러그인이 만든 독은 플러그인의 것이다. 숨기고 배치에서만 뺀다.
                qt.hide(widget);
                qt.detach_dock(widget);
            }
        });
        // 마지막 독이 빠졌으면 독 자리를 맞추는 스레드가 더 돌지 않는다. 남은 띠와 여백을 여기서 거둔다.
        queue_dock_tick();
    }
}
unsafe extern "C" fn push_translation(_: This, cb: Option<TranslateCb>) {
    if let Some(cb) = cb {
        state().translators.push(cb as usize);
    }
}
unsafe extern "C" fn pop_translation(_: This) {
    state().translators.pop();
}
unsafe extern "C" fn open_projector(
    _: This,
    kind: *const c_char,
    monitor: i32,
    geometry: *const c_char,
    name: *const c_char,
) {
    request(Request::Projector {
        kind: st(kind),
        monitor,
        name: st(name),
        rect: if geometry.is_null() { None } else { window_rect(&st(geometry)) },
    });
}

/// Qt 가 적어 둔 창 자리(`QWidget::saveGeometry` 를 base64 로 적은 글자)에서 보통 때의 창 자리를 꺼낸다.
/// 돌려주는 것은 왼쪽, 위, 너비, 높이. 모양이 다르면 `None`.
///
/// 적힌 차례(큰 끝 먼저): 표시 0x1D9D0CB(4), 큰 판·작은 판(2+2), 테두리까지의 자리(4×4), 보통 때의 자리(4×4:
/// 왼쪽, 위, 오른쪽, 아래).
fn window_rect(geometry: &str) -> Option<(i32, i32, i32, i32)> {
    let bytes = base64(geometry.trim())?;
    let word = |at: usize| bytes.get(at..at + 4).map(|b| i32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    if word(0)? as u32 != 0x1D9_D0CB {
        return None;
    }
    let (left, top, right, bottom) = (word(24)?, word(28)?, word(32)?, word(36)?);
    // Qt 의 사각형은 오른쪽·아래 끝 화소까지 센다.
    let (width, height) = (right.checked_sub(left)?.checked_add(1)?, bottom.checked_sub(top)?.checked_add(1)?);
    (width > 0 && height > 0).then_some((left, top, width, height))
}

/// base64 글자를 푼다. 모르는 글자가 섞여 있으면 `None`.
fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0u32);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b'\r' | b'\n' => continue,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}
unsafe extern "C" fn add_event(_: This, cb: Option<EventCb>, private: *mut c_void) {
    if let Some(cb) = cb {
        state().events.push((cb, private as usize));
    }
}
unsafe extern "C" fn remove_event(_: This, cb: Option<EventCb>, private: *mut c_void) {
    if let Some(cb) = cb {
        state().events.retain(|(c, p)| !(*c as usize == cb as usize && *p == private as usize));
    }
}
unsafe extern "C" fn streaming_output(_: This) -> *mut obs::obs_output_t {
    output_ref(0)
}
unsafe extern "C" fn recording_output(_: This) -> *mut obs::obs_output_t {
    output_ref(1)
}
unsafe extern "C" fn replay_output(_: This) -> *mut obs::obs_output_t {
    output_ref(2)
}
unsafe extern "C" fn virtualcam_output(_: This) -> *mut obs::obs_output_t {
    output_ref(3)
}
unsafe extern "C" fn profile_config(_: This) -> *mut c_void {
    state().configs[0] as *mut c_void
}
unsafe extern "C" fn app_config(_: This) -> *mut c_void {
    state().configs[1] as *mut c_void
}
unsafe extern "C" fn user_config(_: This) -> *mut c_void {
    state().configs[2] as *mut c_void
}
unsafe extern "C" fn save(_: This) {
    request(Request::Save);
}
unsafe extern "C" fn add_save(_: This, cb: Option<SaveCb>, private: *mut c_void) {
    if let Some(cb) = cb {
        state().saves.push((cb, private as usize));
    }
}
unsafe extern "C" fn remove_save(_: This, cb: Option<SaveCb>, private: *mut c_void) {
    if let Some(cb) = cb {
        state().saves.retain(|(c, p)| !(*c as usize == cb as usize && *p == private as usize));
    }
}
unsafe extern "C" fn add_preload(_: This, cb: Option<SaveCb>, private: *mut c_void) {
    if let Some(cb) = cb {
        state().preloads.push((cb, private as usize));
    }
}
unsafe extern "C" fn remove_preload(_: This, cb: Option<SaveCb>, private: *mut c_void) {
    if let Some(cb) = cb {
        state().preloads.retain(|(c, p)| !(*c as usize == cb as usize && *p == private as usize));
    }
}
unsafe extern "C" fn streaming_service(_: This) -> *mut obs::obs_service_t {
    let s = state();
    (if s.service != 0 { s.service } else { s.standby }) as *mut obs::obs_service_t
}
/// 서비스에 적힌 서버 주소와 스트림 키.
unsafe fn service_info(service: *mut obs::obs_service_t) -> (String, String) {
    // 0: 서버 주소, 2: 스트림 키, 10: 토큰(WHIP)
    let info = |what: u32| st(obs::obs_service_get_connect_info(service, what as _));
    let server = info(0);
    let mut key = info(2);
    if key.is_empty() {
        key = info(10);
    }
    (server, key)
}
unsafe extern "C" fn set_streaming_service(_: This, service: *mut obs::obs_service_t) {
    if service.is_null() {
        return;
    }
    let (server, key) = service_info(service);
    if !server.is_empty() {
        request(Request::Service { server, key: Hidden(key) });
    }
}
/// 플러그인이 지금 서비스의 설정을 제자리에서 고친 뒤 "저장해라"고 부른다.
unsafe extern "C" fn save_streaming_service(_: This) {
    // 플러그인이 받아 간 서비스가 고칠 대상이다: 방송 중이면 방송에 쓰는 서비스, 아니면 대기용 서비스.
    let (service, known) = {
        let s = state();
        if s.service != 0 {
            (s.service as *mut obs::obs_service_t, None)
        } else {
            (s.standby as *mut obs::obs_service_t, Some(s.standby_info.clone()))
        }
    };
    if service.is_null() {
        return;
    }
    let (server, key) = service_info(service);
    let same = known.is_some_and(|known| (server.as_str(), key.as_str()) == (known.0.as_str(), known.1.as_str()));
    if !server.is_empty() && !same {
        request(Request::Service { server, key: Hidden(key) });
    }
}
unsafe extern "C" fn studio_active(_: This) -> bool {
    state().studio
}
unsafe extern "C" fn preview_enabled(_: This) -> bool {
    !state().preview_off
}
unsafe extern "C" fn set_preview_enabled_slot(_: This, on: bool) {
    request(Request::PreviewEnabled(on));
}
unsafe extern "C" fn source_screenshot(_: This, source: *mut obs::obs_source_t) {
    if !source.is_null() {
        request(Request::SourceScreenshot(st(obs::obs_source_get_uuid(source))));
    }
}
unsafe extern "C" fn reset_video(_: This) {
    request(Request::ResetVideo);
}
unsafe fn open(what: &'static str, source: *mut obs::obs_source_t) {
    if !source.is_null() {
        request(Request::Open {
            what,
            uuid: st(obs::obs_source_get_uuid(source)),
            item: 0,
        });
    }
}
unsafe extern "C" fn open_properties(_: This, source: *mut obs::obs_source_t) {
    open("properties", source);
}
unsafe extern "C" fn open_filters(_: This, source: *mut obs::obs_source_t) {
    open("filters", source);
}
unsafe extern "C" fn open_interaction(_: This, source: *mut obs::obs_source_t) {
    open("interaction", source);
}
unsafe extern "C" fn open_transform(_: This, item: *mut obs::obs_sceneitem_t) {
    if item.is_null() {
        return;
    }
    let source = obs::obs_sceneitem_get_source(item);
    request(Request::Open {
        what: "transform",
        uuid: if source.is_null() { String::new() } else { st(obs::obs_source_get_uuid(source)) },
        item: obs::obs_sceneitem_get_id(item),
    });
}
unsafe extern "C" fn add_undo_redo(
    _: This,
    name: *const c_char,
    undo: Option<UndoCb>,
    redo: Option<UndoCb>,
    undo_data: *const c_char,
    redo_data: *const c_char,
    repeatable: bool,
) {
    let (Some(undo), Some(redo)) = (undo, redo) else {
        return;
    };
    let text = |p: *const c_char| if p.is_null() { CString::default() } else { std::ffi::CStr::from_ptr(p).to_owned() };
    state().undo.push(UndoAction {
        label: st(name),
        repeatable,
        undo,
        redo,
        undo_data: text(undo_data),
        redo_data: text(redo_data),
    });
}

/// DARRAY(obs_canvas_t *) 와 같은 모양.
#[repr(C)]
struct CanvasList {
    array: *mut *mut obs::obs_canvas_t,
    num: usize,
    capacity: usize,
}

unsafe extern "C" fn add_canvas(
    _: This,
    name: *const c_char,
    ovi: *mut obs::obs_video_info,
    flags: i32,
) -> *mut obs::obs_canvas_t {
    let canvas = obs::obs_canvas_create(name, ovi, flags as _);
    if canvas.is_null() {
        return ptr::null_mut();
    }
    // 하나는 이쪽이 쥐고, 하나를 더해 돌려준다(받는 쪽이 놓는다).
    state().canvases.push(canvas as usize);
    let out = obs::obs_canvas_get_ref(canvas);
    fire(event::CANVAS_ADDED);
    out
}
unsafe extern "C" fn remove_canvas(_: This, canvas: *mut obs::obs_canvas_t) -> bool {
    let found = {
        let mut s = state();
        s.canvases.iter().position(|c| *c == canvas as usize).map(|at| s.canvases.remove(at))
    };
    if found.is_none() {
        return false;
    }
    obs::obs_canvas_remove(canvas);
    obs::obs_canvas_release(canvas);
    fire(event::CANVAS_REMOVED);
    true
}
unsafe extern "C" fn get_canvases(_: This, list: *mut CanvasList) {
    let Some(list) = list.as_mut() else {
        return;
    };
    let canvases = state().canvases.clone();
    for canvas in canvases {
        let held = obs::obs_canvas_get_ref(canvas as *mut obs::obs_canvas_t);
        if held.is_null() {
            continue;
        }
        if list.num == list.capacity {
            let capacity = (list.capacity * 2).max(4);
            list.array = obs::brealloc(list.array as *mut c_void, capacity * std::mem::size_of::<*mut obs::obs_canvas_t>())
                as *mut *mut obs::obs_canvas_t;
            list.capacity = capacity;
        }
        *list.array.add(list.num) = held;
        list.num += 1;
    }
}
unsafe extern "C" fn set_studio(_: This, on: bool) {
    request(Request::Studio(on));
}
unsafe extern "C" fn trigger_transition(_: This) {
    request(Request::Take);
}
unsafe extern "C" fn preview_scene(_: This) -> *mut obs::obs_source_t {
    let s = state();
    if s.studio {
        new_ref(&s.preview)
    } else {
        ptr::null_mut()
    }
}
unsafe extern "C" fn set_preview_scene(_: This, scene: *mut obs::obs_source_t) {
    if !scene.is_null() {
        request(Request::PreviewScene(st(obs::obs_source_get_name(scene))));
    }
}
unsafe extern "C" fn take_screenshot(_: This) {
    request(Request::Screenshot);
}
unsafe extern "C" fn start_virtualcam(_: This) {
    request(Request::CameraStart);
}
unsafe extern "C" fn stop_virtualcam(_: This) {
    request(Request::CameraStop);
}
unsafe extern "C" fn virtualcam_active(_: This) -> bool {
    state().camera
}
unsafe extern "C" fn record_output_path(_: This) -> *mut c_char {
    bstr(&state().record_dir.clone())
}
unsafe extern "C" fn locale_string(_: This, text: *const c_char) -> *const c_char {
    // OBS 화면 프로그램의 번역 표에서 찾는다. 모르는 이름은 OBS 처럼 그대로 돌려준다.
    let locale = state().locale;
    let found = locale_text(locale, text);
    if found.is_null() {
        text
    } else {
        found
    }
}
unsafe extern "C" fn last_recording(_: This) -> *mut c_char {
    bstr(&state().last_recording.clone())
}
unsafe extern "C" fn last_screenshot(_: This) -> *mut c_char {
    bstr(&state().last_screenshot.clone())
}
unsafe extern "C" fn last_replay(_: This) -> *mut c_char {
    bstr(&state().last_replay.clone())
}

macro_rules! slot {
    ($f:expr) => {
        $f as *const c_void
    };
}

/// 칸 번호는 `obs-frontend-internal.hpp` 의 선언 순서다. 주석의 숫자가 칸 번호.
static TABLE: Table = Table([
    slot!(destroy),                 // 0  소멸자
    slot!(main_window),             // 1  get_main_window
    slot!(main_window_handle),      // 2  get_main_window_handle
    slot!(system_tray),             // 3  get_system_tray (QSystemTrayIcon *)
    slot!(get_scenes),              // 4  get_scenes
    slot!(current_scene),           // 5  get_current_scene
    slot!(set_current_scene),       // 6  set_current_scene
    slot!(get_transitions),         // 7  get_transitions
    slot!(current_transition),      // 8  get_current_transition
    slot!(set_current_transition),  // 9  set_current_transition
    slot!(transition_duration),     // 10 get_transition_duration
    slot!(set_transition_duration), // 11 set_transition_duration
    slot!(release_tbar),            // 12 release_tbar
    slot!(tbar_position),           // 13 get_tbar_position
    slot!(set_tbar_position),       // 14 set_tbar_position
    slot!(get_collections),         // 15 get_scene_collections (std::vector<std::string> 을 채운다)
    slot!(current_collection),      // 16 get_current_scene_collection
    slot!(set_collection),          // 17 set_current_scene_collection
    slot!(add_collection),          // 18 add_scene_collection
    slot!(get_profiles),            // 19 get_profiles (std::vector<std::string>)
    slot!(current_profile),         // 20 get_current_profile
    slot!(current_profile_path),    // 21 get_current_profile_path
    slot!(set_profile),             // 22 set_current_profile
    slot!(create_profile),          // 23 create_profile
    slot!(duplicate_profile),       // 24 duplicate_profile
    slot!(delete_profile),          // 25 delete_profile
    slot!(streaming_start),         // 26 streaming_start
    slot!(streaming_stop),          // 27 streaming_stop
    slot!(streaming_active),        // 28 streaming_active
    slot!(recording_start),         // 29 recording_start
    slot!(recording_stop),          // 30 recording_stop
    slot!(recording_active),        // 31 recording_active
    slot!(recording_pause),         // 32 recording_pause
    slot!(recording_paused),        // 33 recording_paused
    slot!(recording_split),         // 34 recording_split_file
    slot!(recording_chapter),       // 35 recording_add_chapter
    slot!(replay_start),            // 36 replay_buffer_start
    slot!(replay_save),             // 37 replay_buffer_save
    slot!(replay_stop),             // 38 replay_buffer_stop
    slot!(replay_active),           // 39 replay_buffer_active
    slot!(add_tool_action),         // 40 add_tools_menu_qaction
    slot!(add_tool),                // 41 add_tools_menu_item
    slot!(add_dock),                // 42 add_dock_by_id
    slot!(remove_dock),             // 43 remove_dock
    slot!(add_custom_dock),         // 44 add_custom_qdock
    slot!(add_event),               // 45 add_event_callback
    slot!(remove_event),            // 46 remove_event_callback
    slot!(streaming_output),        // 47 get_streaming_output
    slot!(recording_output),        // 48 get_recording_output
    slot!(replay_output),           // 49 get_replay_buffer_output
    slot!(profile_config),          // 50 get_profile_config
    slot!(app_config),              // 51 get_app_config
    slot!(user_config),             // 52 get_user_config
    slot!(open_projector),          // 53 open_projector
    slot!(save),                    // 54 save
    slot!(defer_save_begin),        // 55 defer_save_begin
    slot!(defer_save_end),          // 56 defer_save_end
    slot!(add_save),                // 57 add_save_callback
    slot!(remove_save),             // 58 remove_save_callback
    slot!(add_preload),             // 59 add_preload_callback
    slot!(remove_preload),          // 60 remove_preload_callback
    slot!(push_translation),        // 61 push_ui_translation
    slot!(pop_translation),         // 62 pop_ui_translation
    slot!(streaming_service),       // 63 get_streaming_service
    slot!(set_streaming_service),   // 64 set_streaming_service
    slot!(save_streaming_service),  // 65 save_streaming_service
    slot!(studio_active),           // 66 preview_program_mode_active
    slot!(set_studio),              // 67 set_preview_program_mode
    slot!(trigger_transition),      // 68 preview_program_trigger_transition
    slot!(preview_enabled),         // 69 preview_enabled
    slot!(set_preview_enabled_slot), // 70 set_preview_enabled
    slot!(preview_scene),           // 71 get_current_preview_scene
    slot!(set_preview_scene),       // 72 set_current_preview_scene
    slot!(nop),                     // 73 on_load
    slot!(nop),                     // 74 on_preload
    slot!(nop),                     // 75 on_save
    slot!(nop),                     // 76 on_event
    slot!(take_screenshot),         // 77 take_screenshot
    slot!(source_screenshot),       // 78 take_source_screenshot
    slot!(virtualcam_output),       // 79 get_virtualcam_output
    slot!(start_virtualcam),        // 80 start_virtualcam
    slot!(stop_virtualcam),         // 81 stop_virtualcam
    slot!(virtualcam_active),       // 82 virtualcam_active
    slot!(reset_video),             // 83 reset_video
    slot!(open_properties),         // 84 open_source_properties
    slot!(open_filters),            // 85 open_source_filters
    slot!(open_interaction),        // 86 open_source_interaction
    slot!(open_transform),          // 87 open_sceneitem_edit_transform
    slot!(record_output_path),      // 88 get_current_record_output_path
    slot!(locale_string),           // 89 get_locale_string
    slot!(is_theme_dark),           // 90 is_theme_dark
    slot!(last_recording),          // 91 get_last_recording
    slot!(last_screenshot),         // 92 get_last_screenshot
    slot!(last_replay),             // 93 get_last_replay
    slot!(add_undo_redo),           // 94 add_undo_redo_action
    slot!(add_canvas),              // 95 add_canvas
    slot!(remove_canvas),           // 96 remove_canvas
    slot!(get_canvases),            // 97 get_canvases
]);

static OBJECT: Object = Object { vtable: &TABLE.0 };
