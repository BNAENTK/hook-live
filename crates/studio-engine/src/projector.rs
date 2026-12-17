//! 프로젝터: 방송 화면이나 장면을 따로 띄운 창(또는 모니터 전체)에 보여 준다. 멀티뷰도 여기 있다.
//!
//! 미리보기와 같은 방식이다. 창을 전용 스레드에서 만들고 libobs 가 거기에 직접 그린다.
//! 다른 점은 창이 혼자 떠 있고 마우스·키보드를 받는다는 것이다(Esc·두 번 누르기로 닫기,
//! 멀티뷰에서는 장면을 눌러 고르기).
//!
//! 소스 하나만 띄우는 창도 여기 있다. 그 가운데 "상호작용" 창은 OBS 의 상호작용 창과 같은 일을 한다:
//! 창에서 받은 마우스와 키보드를 소스에 그대로 넘겨, 웹 페이지 소스 안의 단추를 누르거나 글을 칠 수 있다.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, GetStockObject, ScreenToClient, BLACK_BRUSH, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetWindowRect, SetCursor, SetForegroundWindow,
    SetWindowPos, TrackPopupMenu, GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST, MF_CHECKED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_SETCURSOR, WS_EX_TOPMOST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, MSG, PM_REMOVE, SW_HIDE, WM_APP, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCREATE, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE, WM_SYSCHAR,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
};

use crate::preview::{fill, outline};
use crate::raw::{cs, obs, Data, SendPtr, Source, V4};
use crate::{latest_input_id, Engine, Layout, Notify};

const WM_CLOSE_PROJECTOR: u32 = WM_APP + 2;
/// 마우스가 창을 벗어났다는 알림. `TrackMouseEvent` 를 걸어 두어야 온다.
const WM_MOUSELEAVE: u32 = 0x02A3;
const CLASS_NAME: &str = "HookLiveProjector";
const VK_ESCAPE: usize = 0x1B;
const MONITORINFOF_PRIMARY: u32 = 1;
/// "항상 위"를 켜거나 끄라는 알림. wParam 이 0 이 아니면 켠다.
const WM_SET_TOPMOST: u32 = WM_APP + 3;
/// 마우스가 창 안쪽(제목 줄·테두리가 아닌 곳)에 있다는 `WM_SETCURSOR` 의 표시.
const HTCLIENT: u32 = 1;
/// 한꺼번에 띄울 수 있는 창 수.
const LIMIT: usize = 6;
/// 멀티뷰를 그릴 때 쓰는 가상 화면 크기.
/// 장면의 숨은 설정에 적는 "멀티뷰에 표시". OBS 와 같은 이름이라 장면 모음이 서로 통한다.
const SHOW_IN_MULTIVIEW: &str = "show_in_multiview";
const MV_W: f32 = 1920.0;
const MV_H: f32 = 1080.0;

/// 오른쪽 단추 차림표의 항목 번호. 전체 화면은 `MENU_MONITOR + 모니터 번호` 다.
const MENU_WINDOW: usize = 1;
const MENU_TOP: usize = 2;
const MENU_CLOSE: usize = 3;
const MENU_MONITOR: usize = 100;

/// 프로젝터와 멀티뷰의 선택. OBS 설정의 같은 항목과 뜻이 같다.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct ProjectorOptions {
    /// 프로젝터 위에서는 마우스 커서를 숨긴다.
    pub hide_cursor: bool,
    /// 프로젝터 창을 늘 다른 창 위에 둔다.
    pub always_on_top: bool,
    /// 모니터 하나에는 전체 화면 프로젝터를 하나만 둔다. 새로 띄우면 먼저 있던 것을 닫는다.
    pub limit_one_fullscreen: bool,
    /// 멀티뷰 배치: top8, bottom8, left8, right8, top18, top24, scenes4, scenes9, scenes16, scenes25.
    pub multiview_layout: String,
    /// 멀티뷰에 장면 이름을 적는다.
    pub multiview_labels: bool,
    /// 멀티뷰의 미리보기·방송 칸에 안전 영역 선을 그린다.
    pub multiview_safe_areas: bool,
    /// 멀티뷰에서 장면을 누르면 그 장면으로 바꾼다.
    pub multiview_click: bool,
    /// 스튜디오 모드에서 장면을 두 번 누르면 방송으로 넘긴다.
    pub transition_on_double_click: bool,
}

impl Default for ProjectorOptions {
    fn default() -> Self {
        Self {
            hide_cursor: false,
            always_on_top: false,
            limit_one_fullscreen: false,
            multiview_layout: "top8".into(),
            multiview_labels: true,
            multiview_safe_areas: true,
            multiview_click: true,
            transition_on_double_click: false,
        }
    }
}

/// 창 스레드와 그리기 콜백이 읽는 선택. 엔진 잠금과 따로 둔다.
static OPTIONS: Mutex<Option<ProjectorOptions>> = Mutex::new(None);

fn options() -> ProjectorOptions {
    OPTIONS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// 끝낼 때 적어 두었다가 다음에 되살리는 프로젝터 하나.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct SavedProjector {
    /// program, preview, vertical, scene, source, multiview
    pub kind: String,
    /// 전체 화면이면 모니터 번호, 창이면 -1.
    pub monitor: i32,
    /// `kind` 가 scene·source 일 때 그 이름.
    pub name: String,
    /// 창으로 띄웠을 때의 자리: 왼쪽, 위, 오른쪽, 아래. 전체 화면이면 쓰지 않는다.
    pub rect: [i32; 4],
    pub always_on_top: bool,
}

type Cell = (f32, f32, f32, f32);

/// 멀티뷰 배치.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Grid {
    Top8,
    Bottom8,
    Left8,
    Right8,
    Top18,
    Top24,
    /// 장면만 n × n 으로.
    Scenes(usize),
}

impl Grid {
    fn parse(name: &str) -> Self {
        match name {
            "bottom8" => Grid::Bottom8,
            "left8" => Grid::Left8,
            "right8" => Grid::Right8,
            "top18" => Grid::Top18,
            "top24" => Grid::Top24,
            "scenes4" => Grid::Scenes(2),
            "scenes9" => Grid::Scenes(3),
            "scenes16" => Grid::Scenes(4),
            "scenes25" => Grid::Scenes(5),
            _ => Grid::Top8,
        }
    }

    /// 장면 칸 수.
    fn cells(self) -> usize {
        match self {
            Grid::Top8 | Grid::Bottom8 | Grid::Left8 | Grid::Right8 => 8,
            Grid::Top18 => 18,
            Grid::Top24 => 24,
            Grid::Scenes(n) => n * n,
        }
    }

    /// 미리보기 칸과 방송 칸. 장면만 보이는 배치에는 없다.
    fn stage(self) -> Option<(Cell, Cell)> {
        let (hw, hh) = (MV_W / 2.0, MV_H / 2.0);
        match self {
            Grid::Top8 | Grid::Top18 => Some(((0.0, 0.0, hw, hh), (hw, 0.0, hw, hh))),
            Grid::Bottom8 => Some(((0.0, hh, hw, hh), (hw, hh, hw, hh))),
            Grid::Left8 => Some(((0.0, 0.0, hw, hh), (0.0, hh, hw, hh))),
            Grid::Right8 => Some(((hw, 0.0, hw, hh), (hw, hh, hw, hh))),
            Grid::Top24 => {
                let (w, h) = (MV_W / 3.0, MV_H / 3.0);
                Some(((MV_W / 6.0, 0.0, w, h), (MV_W / 2.0, 0.0, w, h)))
            }
            Grid::Scenes(_) => None,
        }
    }

    /// `idx` 번 장면 칸: (x, y, 너비, 높이). 가상 화면 좌표.
    fn cell(self, idx: usize) -> Cell {
        let (qw, qh) = (MV_W / 4.0, MV_H / 4.0);
        let (sw, sh) = (MV_W / 6.0, MV_H / 6.0);
        match self {
            Grid::Top8 => ((idx % 4) as f32 * qw, MV_H / 2.0 + (idx / 4) as f32 * qh, qw, qh),
            Grid::Bottom8 => ((idx % 4) as f32 * qw, (idx / 4) as f32 * qh, qw, qh),
            Grid::Left8 => (MV_W / 2.0 + (idx % 2) as f32 * qw, (idx / 2) as f32 * qh, qw, qh),
            Grid::Right8 => ((idx % 2) as f32 * qw, (idx / 2) as f32 * qh, qw, qh),
            Grid::Top18 => ((idx % 6) as f32 * sw, MV_H / 2.0 + (idx / 6) as f32 * sh, sw, sh),
            Grid::Top24 => ((idx % 6) as f32 * sw, MV_H / 3.0 + (idx / 6) as f32 * sh, sw, sh),
            Grid::Scenes(n) => {
                let (w, h) = (MV_W / n as f32, MV_H / n as f32);
                ((idx % n) as f32 * w, (idx / n) as f32 * h, w, h)
            }
        }
    }
}

#[derive(Serialize)]
pub struct MonitorDto {
    pub index: usize,
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub primary: bool,
}

struct MonitorRect {
    rect: RECT,
    primary: bool,
}

unsafe extern "system" fn on_monitor(monitor: HMONITOR, _dc: HDC, _rect: *mut RECT, param: LPARAM) -> i32 {
    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(monitor, &mut info) != 0 {
        (*(param as *mut Vec<MonitorRect>)).push(MonitorRect {
            rect: info.rcMonitor,
            primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    1
}

fn monitor_rects() -> Vec<MonitorRect> {
    let mut out: Vec<MonitorRect> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(on_monitor),
            &mut out as *mut Vec<_> as LPARAM,
        );
    }
    out
}

/// 연결된 모니터 목록.
pub fn monitors() -> Vec<MonitorDto> {
    monitor_rects()
        .into_iter()
        .enumerate()
        .map(|(index, m)| {
            let (width, height) = (m.rect.right - m.rect.left, m.rect.bottom - m.rect.top);
            MonitorDto {
                index,
                name: format!(
                    "모니터 {} ({width}×{height}){}",
                    index + 1,
                    if m.primary { " · 주 모니터" } else { "" }
                ),
                width,
                height,
                primary: m.primary,
            }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// 방송으로 나가는 가로 화면.
    Program,
    /// 편집 중인 장면(스튜디오 모드의 대기 화면).
    Preview,
    /// 방송으로 나가는 세로 화면.
    Vertical,
    /// 정해 둔 장면 하나.
    Scene,
    /// 소스 하나.
    Source,
    /// 소스 하나를 띄우고, 창에서 받은 마우스·키보드를 그 소스에 넘긴다(OBS 의 "상호작용").
    Interact,
    Multiview,
}

impl Kind {
    /// 정해 둔 소스 하나만 그리는 창인지. 그 소스가 사라지면 창도 닫는다.
    fn single(self) -> bool {
        matches!(self, Kind::Scene | Kind::Source | Kind::Interact)
    }
}

struct State {
    canvas: SendPtr<obs::obs_canvas_t>,
    /// `Preview` 가 세로 장면을 보여 주는 중인지.
    vertical: bool,
    /// 보여 줄 장면. `Preview`·`Scene` 은 하나, `Multiview` 는 장면 목록.
    scenes: Vec<Source>,
    names: Vec<String>,
    /// 장면 이름 글자. 그다음 둘은 "편집"·"방송".
    labels: Vec<Source>,
    /// `Multiview`: 칸 번호 → 장면 번호. "멀티뷰에 표시"를 끈 장면은 빠진다.
    map: Vec<usize>,
    /// 칸 번호로 센 편집 중인 장면과 방송 장면. 멀티뷰에 없으면 `usize::MAX`.
    current: usize,
    program: usize,
    studio: bool,
}

impl State {
    /// 화면에 그리는 동안 소스가 돌아가도록 "보이는 중" 표시를 맞춘다.
    fn set_scenes(&mut self, scenes: Vec<Source>) {
        let same = self.scenes.len() == scenes.len()
            && self.scenes.iter().zip(&scenes).all(|(a, b)| a.ptr() == b.ptr());
        if same {
            return;
        }
        unsafe {
            for scene in &scenes {
                obs::obs_source_inc_showing(scene.ptr());
            }
            for scene in &self.scenes {
                obs::obs_source_dec_showing(scene.ptr());
            }
        }
        self.scenes = scenes;
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.set_scenes(Vec::new());
    }
}

struct Shared {
    kind: Kind,
    state: Mutex<State>,
    display: AtomicPtr<obs::obs_display_t>,
    closed: AtomicBool,
    /// 멀티뷰에서 누른 장면 번호. 없으면 -1.
    clicked: AtomicI32,
    /// 멀티뷰에서 두 번 누른 장면 번호. 없으면 -1.
    double: AtomicI32,
    /// 상호작용 창: 마우스가 나갈 때 알려 달라고 걸어 두었는지.
    tracking: AtomicBool,
    /// 전체 화면으로 덮고 있는 모니터 번호. 창이면 -1.
    monitor: AtomicI32,
    /// 늘 다른 창 위에 두는지.
    top: AtomicBool,
    /// 창으로 돌아갈 때의 크기.
    window_size: (i32, i32),
    /// 되살릴 때 찾을 이름(장면·소스 프로젝터).
    saved_name: String,
    notify: Option<Notify>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tell(&self) {
        if let Some(notify) = &self.notify {
            notify();
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 창 안에서 `bw:bh` 비율로 가장 크게 들어가는 자리: (x, y, 너비, 높이).
fn fit(cx: f32, cy: f32, bw: f32, bh: f32) -> (f32, f32, f32, f32) {
    let scale = (cx / bw).min(cy / bh);
    let (w, h) = (bw * scale, bh * scale);
    ((cx - w) / 2.0, (cy - h) / 2.0, w, h)
}

/// 멀티뷰 창 안의 자리(창 좌표)가 몇 번 장면 칸인지.
unsafe fn multiview_hit(hwnd: HWND, lp: LPARAM) -> Option<usize> {
    let mut rect: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rect);
    let (cx, cy) = ((rect.right - rect.left) as f32, (rect.bottom - rect.top) as f32);
    let (x, y) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
    if cx <= 0.0 || cy <= 0.0 {
        return None;
    }
    let (ox, oy, w, _) = fit(cx, cy, MV_W, MV_H);
    let scale = w / MV_W;
    let (vx, vy) = ((x - ox) / scale, (y - oy) / scale);
    let grid = Grid::parse(&options().multiview_layout);
    (0..grid.cells()).find(|&idx| {
        let (cx0, cy0, cw, ch) = grid.cell(idx);
        vx >= cx0 && vx < cx0 + cw && vy >= cy0 && vy < cy0 + ch
    })
}

/// 창을 모니터 전체로 펴거나(`monitor` 가 0 이상) 보통 창으로 되돌린다. 창 스레드에서 부른다.
unsafe fn set_fullscreen(shared: &Shared, hwnd: HWND, monitor: i32) {
    let rects = monitor_rects();
    match usize::try_from(monitor).ok().and_then(|idx| rects.get(idx)) {
        Some(target) => {
            let r = target.rect;
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE) as isize);
            SetWindowPos(hwnd, ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOZORDER);
            shared.monitor.store(monitor, Ordering::SeqCst);
        }
        None => {
            // 지금 있던 모니터 가운데에 창으로 놓는다.
            let mut now: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut now);
            let (w, h) = shared.window_size;
            let left = now.left + ((now.right - now.left - w) / 2).max(0);
            let top = now.top + ((now.bottom - now.top - h) / 2).max(0);
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE) as isize);
            SetWindowPos(hwnd, ptr::null_mut(), left, top, w, h, SWP_FRAMECHANGED | SWP_NOZORDER);
            shared.monitor.store(-1, Ordering::SeqCst);
        }
    }
}

unsafe fn set_topmost(shared: &Shared, hwnd: HWND, on: bool) {
    shared.top.store(on, Ordering::SeqCst);
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
}

/// 오른쪽 단추 차림표를 띄우고 고른 일을 한다. 닫기를 골랐으면 true.
unsafe fn context_menu(shared: &Shared, hwnd: HWND) -> bool {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return false;
    }
    let screens = CreatePopupMenu();
    let rects = monitor_rects();
    let now = shared.monitor.load(Ordering::SeqCst);
    for (idx, m) in rects.iter().enumerate() {
        let name = wide(&format!(
            "모니터 {} ({}×{}){}",
            idx + 1,
            m.rect.right - m.rect.left,
            m.rect.bottom - m.rect.top,
            if m.primary { " · 주 모니터" } else { "" }
        ));
        let checked = if now == idx as i32 { MF_CHECKED } else { 0 };
        AppendMenuW(screens, MF_STRING | checked, MENU_MONITOR + idx, name.as_ptr());
    }
    AppendMenuW(menu, MF_POPUP, screens as usize, wide("전체 화면").as_ptr());
    if now >= 0 {
        AppendMenuW(menu, MF_STRING, MENU_WINDOW, wide("창으로").as_ptr());
    }
    let top = if shared.top.load(Ordering::SeqCst) { MF_CHECKED } else { 0 };
    AppendMenuW(menu, MF_STRING | top, MENU_TOP, wide("항상 위").as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    AppendMenuW(menu, MF_STRING, MENU_CLOSE, wide("닫기").as_ptr());
    let mut at = POINT { x: 0, y: 0 };
    GetCursorPos(&mut at);
    // 차림표 밖을 눌렀을 때 닫히려면 이 창이 앞에 있어야 한다.
    SetForegroundWindow(hwnd);
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, at.x, at.y, 0, hwnd, ptr::null()) as usize;
    // 딸린 차림표(모니터 목록)도 같이 없어진다.
    DestroyMenu(menu);
    match picked {
        MENU_CLOSE => return true,
        MENU_TOP => set_topmost(shared, hwnd, !shared.top.load(Ordering::SeqCst)),
        MENU_WINDOW => set_fullscreen(shared, hwnd, -1),
        id if id >= MENU_MONITOR => set_fullscreen(shared, hwnd, (id - MENU_MONITOR) as i32),
        _ => {}
    }
    false
}

// libobs 의 상호작용 표시(obs_interaction_flags).
const KEY_CAPS: u32 = 1;
const KEY_SHIFT: u32 = 1 << 1;
const KEY_CONTROL: u32 = 1 << 2;
const KEY_ALT: u32 = 1 << 3;
const MOUSE_LEFT: u32 = 1 << 4;
const MOUSE_MIDDLE: u32 = 1 << 5;
const MOUSE_RIGHT: u32 = 1 << 6;
const KEY_NUMLOCK: u32 = 1 << 8;

/// 지금 눌려 있는 보조 키와 마우스 단추.
unsafe fn modifiers() -> u32 {
    let down = |vk: i32| GetKeyState(vk) < 0;
    let on = |vk: i32| GetKeyState(vk) & 1 != 0;
    let mut flags = 0;
    for (hit, flag) in [
        (on(0x14), KEY_CAPS),
        (down(0x10), KEY_SHIFT),
        (down(0x11), KEY_CONTROL),
        (down(0x12), KEY_ALT),
        (down(0x01), MOUSE_LEFT),
        (down(0x04), MOUSE_MIDDLE),
        (down(0x02), MOUSE_RIGHT),
        (on(0x90), KEY_NUMLOCK),
    ] {
        if hit {
            flags |= flag;
        }
    }
    flags
}

/// 창 안의 자리를 소스 안의 자리로 바꾼다. 둘째 값은 그 자리가 소스 위인지.
unsafe fn to_source(hwnd: HWND, source: &Source, x: i32, y: i32) -> (obs::obs_mouse_event, bool) {
    let mut rect: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rect);
    let (cx, cy) = ((rect.right - rect.left) as f32, (rect.bottom - rect.top) as f32);
    let (sw, sh) = source.size();
    let mut event = obs::obs_mouse_event {
        modifiers: modifiers(),
        x: 0,
        y: 0,
    };
    if cx <= 0.0 || cy <= 0.0 || sw == 0 || sh == 0 {
        return (event, false);
    }
    let (ox, oy, w, _) = fit(cx, cy, sw as f32, sh as f32);
    let scale = w / sw as f32;
    event.x = ((x as f32 - ox) / scale).floor() as i32;
    event.y = ((y as f32 - oy) / scale).floor() as i32;
    let inside = event.x >= 0 && event.y >= 0 && event.x < sw as i32 && event.y < sh as i32;
    (event, inside)
}

/// 키 하나를 소스에 넘긴다. `text` 는 그 키가 만든 글자(없으면 빈 글자열).
unsafe fn send_key(source: &Source, vkey: u32, scancode: u32, text: &str, up: bool) {
    // 받는 쪽(웹 페이지 소스)은 글자 포인터가 비어 있지 않다고 믿고 쓴다.
    let text = cs(text);
    let event = obs::obs_key_event {
        modifiers: modifiers(),
        text: text.as_ptr() as *mut _,
        native_modifiers: 0,
        native_scancode: scancode,
        native_vkey: vkey,
    };
    obs::obs_source_send_key_click(source.ptr(), &event, up);
}

/// 상호작용 창이 받은 메시지를 소스에 넘긴다. 넘겼으면 `Some`.
unsafe fn interact(shared: &Shared, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let source = shared.lock().scenes.first().cloned()?;
    let at = |lp: LPARAM| ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_MOUSEMOVE => {
            if !shared.tracking.swap(true, Ordering::SeqCst) {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
            }
            let (x, y) = at(lp);
            let (event, inside) = to_source(hwnd, &source, x, y);
            obs::obs_source_send_mouse_move(source.ptr(), &event, !inside);
        }
        WM_MOUSELEAVE => {
            shared.tracking.store(false, Ordering::SeqCst);
            let event = obs::obs_mouse_event {
                modifiers: modifiers(),
                x: 0,
                y: 0,
            };
            obs::obs_source_send_mouse_move(source.ptr(), &event, true);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK
        | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_RBUTTONDBLCLK => {
            // libobs 의 단추 번호: 왼쪽 0, 가운데 1, 오른쪽 2.
            let button = match msg {
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK => 0,
                WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK => 1,
                _ => 2,
            };
            let up = matches!(msg, WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP);
            let twice = matches!(msg, WM_LBUTTONDBLCLK | WM_MBUTTONDBLCLK | WM_RBUTTONDBLCLK);
            let (x, y) = at(lp);
            let (event, inside) = to_source(hwnd, &source, x, y);
            if up {
                ReleaseCapture();
            } else {
                // 끄는 동안 창 밖으로 나가도 놓는 순간을 받는다.
                SetCapture(hwnd);
                SetFocus(hwnd);
            }
            // 놓는 것은 소스 밖에서 놓아도 알려야 끌기가 끝난다.
            if inside || up {
                obs::obs_source_send_mouse_click(source.ptr(), &event, button, up, if twice { 2 } else { 1 });
            }
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            // 굴림은 창이 아니라 화면 기준 자리로 온다.
            let (x, y) = at(lp);
            let mut point = POINT { x, y };
            ScreenToClient(hwnd, &mut point);
            let (event, inside) = to_source(hwnd, &source, point.x, point.y);
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            if inside {
                let (dx, dy) = if msg == WM_MOUSEHWHEEL { (delta, 0) } else { (0, delta) };
                obs::obs_source_send_mouse_wheel(source.ptr(), &event, dx, dy);
            }
        }
        WM_SETFOCUS => obs::obs_source_send_focus(source.ptr(), true),
        WM_KILLFOCUS => obs::obs_source_send_focus(source.ptr(), false),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // 이 키가 글자를 만들었으면 그 글자가 바로 뒤에 줄 서 있다. 꺼내서 한 번에 넘긴다(OBS 와 같다).
            let mut next: MSG = std::mem::zeroed();
            let mut text = String::new();
            let char_msg = if msg == WM_KEYDOWN { WM_CHAR } else { WM_SYSCHAR };
            if PeekMessageW(&mut next, hwnd, char_msg, char_msg, PM_REMOVE) != 0 {
                text = String::from_utf16_lossy(&[next.wParam as u16]);
            }
            send_key(&source, wp as u32, ((lp >> 16) & 0xFF) as u32, &text, false);
            // Alt 조합은 창의 차림표로도 가야 한다(Alt+F4).
            if msg == WM_SYSKEYDOWN {
                return None;
            }
        }
        WM_KEYUP | WM_SYSKEYUP => {
            send_key(&source, wp as u32, ((lp >> 16) & 0xFF) as u32, "", true);
            if msg == WM_SYSKEYUP {
                return None;
            }
        }
        // 한글 입력기처럼 키 누름 없이 글자만 오는 경우.
        WM_CHAR => send_key(&source, 0, 0, &String::from_utf16_lossy(&[wp as u16]), false),
        _ => return None,
    }
    Some(0)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let create = &*(lp as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let shared = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared;
    if shared.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let shared = &*shared;
    // 닫을 때는 창을 숨기기만 하고 엔진에 알린다. 창은 엔진이 화면(display)을 없앤 뒤에 닫힌다.
    let close = || {
        if !shared.closed.swap(true, Ordering::SeqCst) {
            ShowWindow(hwnd, SW_HIDE);
            shared.tell();
        }
    };
    match msg {
        WM_SIZE => {
            let (w, h) = ((lp & 0xFFFF) as u32, ((lp >> 16) & 0xFFFF) as u32);
            let display = shared.display.load(Ordering::SeqCst);
            if !display.is_null() && w > 0 && h > 0 {
                obs::obs_display_resize(display, w, h);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_CLOSE => {
            close();
            0
        }
        WM_CLOSE_PROJECTOR => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        WM_SET_TOPMOST => {
            set_topmost(shared, hwnd, wp != 0);
            0
        }
        // 커서 숨기기는 화면을 보여 주는 창에만 먹는다. 소스를 조작하는 창에서는 커서가 보여야 한다.
        WM_SETCURSOR
            if shared.kind != Kind::Interact && (lp & 0xFFFF) as u32 == HTCLIENT && options().hide_cursor =>
        {
            SetCursor(ptr::null_mut());
            1
        }
        // 상호작용 창은 Esc 와 두 번 누르기도 소스에 넘긴다. 닫기는 창의 닫기 단추로 한다.
        _ if shared.kind == Kind::Interact => match interact(shared, hwnd, msg, wp, lp) {
            Some(result) => result,
            None => DefWindowProcW(hwnd, msg, wp, lp),
        },
        WM_KEYDOWN if wp == VK_ESCAPE => {
            close();
            0
        }
        WM_LBUTTONDBLCLK if shared.kind != Kind::Multiview => {
            close();
            0
        }
        WM_LBUTTONDOWN if shared.kind == Kind::Multiview => {
            if let Some(idx) = multiview_hit(hwnd, lp) {
                shared.clicked.store(idx as i32, Ordering::SeqCst);
                shared.tell();
            }
            0
        }
        // 두 번째 누름은 이 메시지로 온다. 스튜디오 모드에서 방송으로 넘기는 데 쓴다.
        WM_LBUTTONDBLCLK if shared.kind == Kind::Multiview => {
            if let Some(idx) = multiview_hit(hwnd, lp) {
                shared.double.store(idx as i32, Ordering::SeqCst);
                shared.tell();
            }
            0
        }
        WM_RBUTTONUP => {
            if context_menu(shared, hwnd) {
                close();
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 창을 만든다. 돌려주는 값은 (창, 안쪽 너비, 안쪽 높이).
unsafe fn create_window(
    shared: *const Shared,
    rect: RECT,
    fullscreen: bool,
    title: &str,
) -> anyhow::Result<(HWND, u32, u32)> {
    let instance = GetModuleHandleW(ptr::null());
    let class = wide(CLASS_NAME);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: ptr::null_mut(),
        hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
        hbrBackground: GetStockObject(BLACK_BRUSH),
        lpszMenuName: ptr::null(),
        lpszClassName: class.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    // 이미 등록돼 있으면 0 을 돌려주는데, 그때는 창 만들기가 그대로 성공한다.
    RegisterClassExW(&wc);
    let title = wide(title);
    let style = if fullscreen { WS_POPUP } else { WS_OVERLAPPEDWINDOW } | WS_VISIBLE;
    let hwnd = CreateWindowExW(
        if (*shared).top.load(Ordering::SeqCst) { WS_EX_TOPMOST } else { 0 },
        class.as_ptr(),
        title.as_ptr(),
        style,
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
        ptr::null_mut(),
        ptr::null_mut(),
        instance,
        shared as *const c_void,
    );
    if hwnd.is_null() {
        bail!("프로젝터 창을 만들지 못했습니다: {}", std::io::Error::last_os_error());
    }
    let mut client: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut client);
    Ok((
        hwnd,
        (client.right - client.left).max(1) as u32,
        (client.bottom - client.top).max(1) as u32,
    ))
}

pub(crate) struct Projector {
    hwnd: SendPtr<c_void>,
    thread: Option<JoinHandle<()>>,
    display: *mut obs::obs_display_t,
    shared: Arc<Shared>,
}

impl Projector {
    unsafe fn create(shared: Arc<Shared>, rect: RECT, fullscreen: bool, title: String) -> anyhow::Result<Self> {
        let (tx, rx) = mpsc::channel::<anyhow::Result<(SendPtr<c_void>, u32, u32)>>();
        // 창 스레드도 공유 값을 하나 들고 있는다. 창이 살아 있는 동안 창 함수가 이것을 본다.
        let for_window = shared.clone();
        let thread = thread::Builder::new()
            .name("projector-window".into())
            .spawn(move || unsafe {
                let made = create_window(Arc::as_ptr(&for_window), rect, fullscreen, &title)
                    .map(|(hwnd, w, h)| (SendPtr(hwnd), w, h));
                let ok = made.is_ok();
                if tx.send(made).is_err() || !ok {
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                drop(for_window);
            })?;
        let (hwnd, width, height) = rx
            .recv()
            .map_err(|_| anyhow!("프로젝터 창 스레드가 응답하지 않습니다."))??;
        let init = obs::gs_init_data {
            window: obs::gs_window { hwnd: hwnd.0 },
            cx: width,
            cy: height,
            num_backbuffers: 0,
            format: obs::gs_color_format_GS_BGRA,
            zsformat: obs::gs_zstencil_format_GS_ZS_NONE,
            adapter: 0,
        };
        let display = obs::obs_display_create(&init, 0xFF00_0000);
        if display.is_null() {
            PostMessageW(hwnd.0, WM_CLOSE_PROJECTOR, 0, 0);
            let _ = thread.join();
            bail!("프로젝터 화면을 만들지 못했습니다.");
        }
        shared.display.store(display, Ordering::SeqCst);
        obs::obs_display_add_draw_callback(display, Some(draw), Arc::as_ptr(&shared) as *mut c_void);
        Ok(Self {
            hwnd,
            thread: Some(thread),
            display,
            shared,
        })
    }

    /// 세로 캔버스가 있어야 하는 창인지.
    pub fn needs_canvas(&self) -> bool {
        self.shared.kind == Kind::Vertical
    }
}

impl Drop for Projector {
    fn drop(&mut self) {
        unsafe {
            self.shared.display.store(ptr::null_mut(), Ordering::SeqCst);
            // 콜백을 떼는 호출은 그리는 중인 콜백이 끝날 때까지 기다린다.
            obs::obs_display_remove_draw_callback(
                self.display,
                Some(draw),
                Arc::as_ptr(&self.shared) as *mut c_void,
            );
            obs::obs_display_destroy(self.display);
            PostMessageW(self.hwnd.0, WM_CLOSE_PROJECTOR, 0, 0);
        }
        // 장면에 걸어 둔 "보이는 중" 표시는 libobs 가 살아 있는 지금 푼다.
        let mut state = self.shared.lock();
        state.set_scenes(Vec::new());
        state.labels.clear();
        drop(state);
        // 미리보기와 같은 까닭으로 창 스레드는 기다리지 않는다.
        drop(self.thread.take());
    }
}

const BORDER: V4 = V4([0.16, 0.16, 0.18, 1.0]);
const LIVE: V4 = V4([0.851, 0.0, 0.22, 1.0]);
const STAGED: V4 = V4([0.2, 0.8, 0.4, 1.0]);
const LABEL_BACK: V4 = V4([0.0, 0.0, 0.0, 0.65]);
const SAFE: V4 = V4([1.0, 1.0, 1.0, 0.55]);

unsafe fn main_size() -> Option<(f32, f32)> {
    let mut ovi: obs::obs_video_info = std::mem::zeroed();
    (obs::obs_get_video_info(&mut ovi) && ovi.base_width > 0 && ovi.base_height > 0)
        .then_some((ovi.base_width as f32, ovi.base_height as f32))
}

unsafe fn canvas_size(canvas: *mut obs::obs_canvas_t) -> Option<(f32, f32)> {
    if canvas.is_null() {
        return None;
    }
    let mut ovi: obs::obs_video_info = std::mem::zeroed();
    (obs::obs_canvas_get_video_info(canvas, &mut ovi) && ovi.base_width > 0 && ovi.base_height > 0)
        .then_some((ovi.base_width as f32, ovi.base_height as f32))
}

/// `(x, y, w, h)` 칸 안에 `bw × bh` 그림을 비율대로 맞춰 그린다.
unsafe fn in_cell(cell: (f32, f32, f32, f32), bw: f32, bh: f32, render: impl FnOnce()) {
    if bw <= 0.0 || bh <= 0.0 {
        return;
    }
    let (ox, oy, w, _) = fit(cell.2, cell.3, bw, bh);
    let scale = w / bw;
    obs::gs_matrix_push();
    obs::gs_matrix_translate3f(cell.0 + ox, cell.1 + oy, 0.0);
    obs::gs_matrix_scale3f(scale, scale, 1.0);
    render();
    obs::gs_matrix_pop();
}

/// 안전 영역 선. 바깥 선(93%)은 움직임이 잘리지 않는 범위, 안쪽 선(80%)은 글자를 두기 좋은 범위다.
unsafe fn draw_safe_areas(cell: Cell) {
    let mut quads: Vec<[f32; 4]> = Vec::new();
    for margin in [0.035, 0.1] {
        let (mx, my) = (cell.2 * margin, cell.3 * margin);
        quads.extend(outline(cell.0 + mx, cell.1 + my, cell.0 + cell.2 - mx, cell.1 + cell.3 - my, 1.5));
    }
    fill(&SAFE, &quads);
}

unsafe fn draw_label(label: Option<&Source>, cell: (f32, f32, f32, f32)) {
    let Some(label) = label else {
        return;
    };
    let (tw, th) = label.size();
    if tw == 0 || th == 0 {
        return;
    }
    let height = cell.3 * 0.12;
    let scale = (height / th as f32).min((cell.2 - 16.0) / tw as f32);
    let (w, h) = (tw as f32 * scale, th as f32 * scale);
    let (x, y) = (cell.0 + 6.0, cell.1 + cell.3 - h - 8.0);
    fill(&LABEL_BACK, &[[x, y - 2.0, x + w + 12.0, y + h + 2.0]]);
    obs::gs_matrix_push();
    obs::gs_matrix_translate3f(x + 6.0, y, 0.0);
    obs::gs_matrix_scale3f(scale, scale, 1.0);
    obs::obs_source_video_render(label.ptr());
    obs::gs_matrix_pop();
}

unsafe extern "C" fn draw(param: *mut c_void, cx: u32, cy: u32) {
    let shared = &*(param as *const Shared);
    if cx == 0 || cy == 0 || shared.closed.load(Ordering::SeqCst) {
        return;
    }
    let state = shared.lock();
    let (cxf, cyf) = (cx as f32, cy as f32);
    let view = |bw: f32, bh: f32| {
        let (x, y, w, h) = fit(cxf, cyf, bw, bh);
        obs::gs_viewport_push();
        obs::gs_projection_push();
        obs::gs_ortho(0.0, bw, 0.0, bh, -100.0, 100.0);
        obs::gs_set_viewport(x.round() as i32, y.round() as i32, w.round().max(1.0) as i32, h.round().max(1.0) as i32);
    };
    let done = || {
        // 미리보기와 같이 다음 영상 변환에 멀티뷰 테두리의 버퍼를 넘기지 않는다.
        obs::gs_load_vertexbuffer(ptr::null_mut());
        obs::gs_load_indexbuffer(ptr::null_mut());
        obs::gs_projection_pop();
        obs::gs_viewport_pop();
    };
    match shared.kind {
        Kind::Program => {
            if let Some((bw, bh)) = main_size() {
                view(bw, bh);
                obs::obs_render_main_texture_src_color_only();
                done();
            }
        }
        Kind::Vertical => {
            if let Some((bw, bh)) = canvas_size(state.canvas.0) {
                view(bw, bh);
                obs::obs_render_canvas_texture_src_color_only(state.canvas.0);
                done();
            }
        }
        Kind::Preview => {
            let size = match state.vertical {
                true => canvas_size(state.canvas.0),
                false => main_size(),
            };
            if let (Some((bw, bh)), Some(scene)) = (size, state.scenes.first()) {
                view(bw, bh);
                obs::obs_source_video_render(scene.ptr());
                done();
            }
        }
        Kind::Scene | Kind::Source | Kind::Interact => {
            if let Some(scene) = state.scenes.first() {
                let (w, h) = scene.size();
                if w > 0 && h > 0 {
                    view(w as f32, h as f32);
                    obs::obs_source_video_render(scene.ptr());
                    done();
                }
            }
        }
        Kind::Multiview => {
            let Some((bw, bh)) = main_size() else {
                return;
            };
            let opts = options();
            let grid = Grid::parse(&opts.multiview_layout);
            let cells = grid.cells();
            let stage = grid.stage();
            view(MV_W, MV_H);
            // 미리보기 칸: 편집 중인 장면. 방송 칸: 지금 방송으로 나가는 화면.
            if let Some((preview, program)) = stage {
                if let Some(scene) = state.scenes.get(state.current) {
                    in_cell(preview, bw, bh, || obs::obs_source_video_render(scene.ptr()));
                }
                in_cell(program, bw, bh, || obs::obs_render_main_texture_src_color_only());
            }
            for (idx, scene) in state.scenes.iter().take(cells).enumerate() {
                let (w, h) = scene.size();
                in_cell(grid.cell(idx), w as f32, h as f32, || obs::obs_source_video_render(scene.ptr()));
            }
            // 장면 칸이 작은 배치에서는 테두리도 가늘게 한다.
            let t = if cells > 8 { 2.0 } else { 3.0 };
            let frame = |c: Cell| outline(c.0, c.1, c.0 + c.2, c.1 + c.3, t);
            let mut plain: Vec<[f32; 4]> = Vec::new();
            if let Some((preview, program)) = stage {
                plain.extend(frame(preview));
                plain.extend(frame(program));
            }
            for idx in 0..cells {
                plain.extend(frame(grid.cell(idx)));
            }
            fill(&BORDER, &plain);
            if state.program < cells {
                fill(&LIVE, &frame(grid.cell(state.program)));
            }
            if state.studio && state.current != state.program && state.current < cells {
                fill(&STAGED, &frame(grid.cell(state.current)));
            }
            if let Some((preview, program)) = stage {
                fill(&LIVE, &frame(program));
                if opts.multiview_safe_areas {
                    draw_safe_areas(preview);
                    draw_safe_areas(program);
                }
            }
            if opts.multiview_labels {
                let count = state.scenes.len();
                for idx in 0..count.min(cells) {
                    draw_label(state.labels.get(idx), grid.cell(idx));
                }
                if let Some((preview, program)) = stage {
                    draw_label(state.labels.get(count), preview);
                    draw_label(state.labels.get(count + 1), program);
                }
            }
            done();
        }
    }
}

/// 멀티뷰에 쓰는 글자 한 줄. 글자 소스가 없는 환경이면 `None`.
fn label(text: &str) -> Option<Source> {
    let id = latest_input_id("text_gdiplus")?;
    let font = Data::new();
    font.set_str("face", "Malgun Gothic");
    font.set_int("size", 64);
    font.set_int("flags", 1);
    let settings = Data::new();
    settings.set_str("text", text);
    settings.set_obj("font", &font);
    Source::create_private(&id, "멀티뷰 글자", Some(&settings))
}

impl Engine {
    /// `kind`: program, preview, vertical, scene, multiview.
    /// `monitor` 가 0 이상이면 그 모니터 전체에, 음수면 보통 창으로 띄운다. `scene` 은 `kind` 가 scene 일 때만 쓴다.
    pub fn open_projector(&mut self, kind: &str, monitor: i32, scene: usize) -> anyhow::Result<()> {
        if self.projectors.len() >= LIMIT {
            bail!("프로젝터 창은 {LIMIT}개까지 띄울 수 있습니다.");
        }
        let (kind, title, scenes) = match kind {
            "program" => (Kind::Program, "방송 화면".to_string(), Vec::new()),
            "preview" => (Kind::Preview, "편집 화면".to_string(), Vec::new()),
            "vertical" => {
                if self.vertical.is_none() {
                    bail!("세로 화면을 먼저 켜 주세요.");
                }
                (Kind::Vertical, "세로 방송 화면".to_string(), Vec::new())
            }
            "scene" => {
                let scene = self.scene_at(scene)?.clone();
                (Kind::Scene, scene.name(), vec![scene])
            }
            "multiview" => (Kind::Multiview, "멀티뷰".to_string(), Vec::new()),
            _ => bail!("그런 프로젝터 종류가 없습니다."),
        };
        let size = if kind == Kind::Vertical { (450, 800) } else { (1024, 576) };
        self.launch(kind, title, scenes, monitor, size)
    }

    /// 프로젝터와 멀티뷰의 선택.
    pub fn projector_options(&self) -> ProjectorOptions {
        options()
    }

    /// 프로젝터와 멀티뷰의 선택을 바꾼다. "항상 위"는 떠 있는 창에도 바로 먹인다.
    pub fn set_projector_options(&mut self, new: ProjectorOptions) {
        let before = OPTIONS.lock().unwrap_or_else(|e| e.into_inner()).replace(new.clone()).unwrap_or_default();
        if before.always_on_top != new.always_on_top {
            for projector in &self.projectors {
                // 창을 만든 스레드가 바꿔야 하므로 알림으로 보낸다.
                unsafe { PostMessageW(projector.hwnd.0, WM_SET_TOPMOST, new.always_on_top as usize, 0) };
            }
        }
    }

    /// 지금 떠 있는 프로젝터들. 끝낼 때 적어 두었다가 다음에 `restore_projectors` 로 되살린다.
    /// 소스를 조작하는 창은 적지 않는다.
    pub fn saved_projectors(&self) -> Vec<SavedProjector> {
        self.projectors
            .iter()
            .filter(|p| !p.shared.closed.load(Ordering::SeqCst))
            .filter_map(|p| {
                let kind = match p.shared.kind {
                    Kind::Program => "program",
                    Kind::Preview => "preview",
                    Kind::Vertical => "vertical",
                    Kind::Scene => "scene",
                    Kind::Source => "source",
                    Kind::Multiview => "multiview",
                    Kind::Interact => return None,
                };
                let mut rect: RECT = unsafe { std::mem::zeroed() };
                unsafe { GetWindowRect(p.hwnd.0, &mut rect) };
                Some(SavedProjector {
                    kind: kind.to_string(),
                    monitor: p.shared.monitor.load(Ordering::SeqCst),
                    name: p.shared.saved_name.clone(),
                    rect: [rect.left, rect.top, rect.right, rect.bottom],
                    always_on_top: p.shared.top.load(Ordering::SeqCst),
                })
            })
            .collect()
    }

    /// 적어 둔 프로젝터를 되살린다. 되살리지 못한 것(없어진 장면, 뽑힌 모니터)은 건너뛴다.
    /// 돌려주는 값은 되살린 창 수.
    pub fn restore_projectors(&mut self, list: &[SavedProjector]) -> usize {
        let mut opened = 0;
        for saved in list {
            let before = self.projectors.len();
            let result = match saved.kind.as_str() {
                "scene" => match self.scenes.iter().position(|s| s.name() == saved.name) {
                    Some(idx) => self.open_projector("scene", saved.monitor, idx),
                    None => Err(anyhow!("'{}' 장면이 없습니다.", saved.name)),
                },
                "source" => self.open_source_view_named(&saved.name, saved.monitor),
                kind => self.open_projector(kind, saved.monitor, 0),
            };
            match result {
                Ok(()) if self.projectors.len() > before => {
                    opened += 1;
                    let Some(projector) = self.projectors.last() else { continue };
                    let [left, top, right, bottom] = saved.rect;
                    let on_screen = monitor_rects().iter().any(|m| {
                        left < m.rect.right - 40 && right > m.rect.left + 40 && top < m.rect.bottom - 40 && top >= m.rect.top - 8
                    });
                    unsafe {
                        // 창이었으면 있던 자리에 놓는다. 그 자리가 지금 모니터 밖이면 새 자리에 둔다.
                        if saved.monitor < 0 && right - left >= 160 && bottom - top >= 120 && on_screen {
                            SetWindowPos(projector.hwnd.0, ptr::null_mut(), left, top, right - left, bottom - top, SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                        if saved.always_on_top != projector.shared.top.load(Ordering::SeqCst) {
                            PostMessageW(projector.hwnd.0, WM_SET_TOPMOST, saved.always_on_top as usize, 0);
                        }
                    }
                }
                Ok(()) => {}
                Err(e) => log::warn!("프로젝터를 되살리지 못했다: {e:#}"),
            }
        }
        opened
    }

    /// 소스 하나를 따로 띄운다. `interact` 면 그 창에서 소스를 조작할 수 있다(OBS 의 "상호작용").
    /// `monitor` 가 0 이상이면 그 모니터 전체에 띄운다.
    pub fn open_source_view(&mut self, uuid: &str, monitor: i32, interact: bool) -> anyhow::Result<()> {
        let source = Source::by_uuid(uuid).ok_or_else(|| anyhow!("그 소스를 찾지 못했습니다."))?;
        if !source.has_video() {
            bail!("'{}' 은(는) 화면이 없는 소스입니다.", source.name());
        }
        if interact && source.flags() & obs::OBS_SOURCE_INTERACTION == 0 {
            bail!("'{}' 은(는) 마우스·키보드를 받지 않는 소스입니다.", source.name());
        }
        // 같은 소스의 상호작용 창은 하나만 둔다.
        if interact
            && self.projectors.iter().any(|p| {
                p.shared.kind == Kind::Interact && p.shared.lock().scenes.first().is_some_and(|s| s.ptr() == source.ptr())
            })
        {
            bail!("'{}' 의 상호작용 창이 이미 떠 있습니다.", source.name());
        }
        // 창을 소스 비율에 맞춘다. 크기를 아직 모르는 소스(불러오는 중인 웹 페이지)는 16:9 로 연다.
        let (sw, sh) = match source.size() {
            (0, _) | (_, 0) => (16.0, 9.0),
            (w, h) => (w as f32, h as f32),
        };
        let (_, _, w, h) = fit(1024.0, 640.0, sw, sh);
        let size = (w.round().max(320.0) as i32, h.round().max(200.0) as i32);
        let (kind, title) = match interact {
            true => (Kind::Interact, format!("{} · 상호작용", source.name())),
            false => (Kind::Source, source.name()),
        };
        self.launch(kind, title, vec![source], monitor, size)
    }

    /// 이름으로 찾은 소스를 따로 띄운다. 플러그인이 소스 프로젝터를 열어 달라고 할 때 쓴다.
    pub fn open_source_view_named(&mut self, name: &str, monitor: i32) -> anyhow::Result<()> {
        let uuid = Source::by_name(name).ok_or_else(|| anyhow!("'{name}' 소스가 없습니다."))?.uuid();
        self.open_source_view(&uuid, monitor, false)
    }

    /// 방금 띄운 프로젝터 창의 안쪽(그림이 나오는 자리)을 이 자리(왼쪽, 위, 너비, 높이; 화면 좌표)에 놓는다.
    /// 플러그인이 창의 자리를 적어 넘겼을 때 쓴다(OBS 의 `obs_frontend_open_projector` 의 geometry).
    /// 모니터 전체에 띄운 창은 그대로 둔다.
    pub fn place_last_projector(&mut self, rect: (i32, i32, i32, i32)) {
        let Some(projector) = self.projectors.last() else {
            return;
        };
        let (left, top, width, height) = rect;
        if projector.shared.monitor.load(Ordering::SeqCst) >= 0 || width < 64 || height < 64 {
            return;
        }
        unsafe {
            // 창틀의 두께를 재서 바깥 크기로 바꾼다. 옆·아래 틀은 두께가 같고 나머지가 제목 줄이다.
            let (mut outer, mut inner): (RECT, RECT) = (std::mem::zeroed(), std::mem::zeroed());
            GetWindowRect(projector.hwnd.0, &mut outer);
            GetClientRect(projector.hwnd.0, &mut inner);
            let extra_w = ((outer.right - outer.left) - (inner.right - inner.left)).max(0);
            let extra_h = ((outer.bottom - outer.top) - (inner.bottom - inner.top)).max(0);
            let side = extra_w / 2;
            SetWindowPos(
                projector.hwnd.0,
                ptr::null_mut(),
                left - side,
                top - (extra_h - side).max(0),
                width + extra_w,
                height + extra_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// 그 소스를 따로 띄울 수 있는지(화면이 있는지)와, 마우스·키보드를 받는지(상호작용 창을 열 수 있는지).
    pub fn source_caps(&self, uuid: &str) -> (bool, bool) {
        Source::by_uuid(uuid).map_or((false, false), |s| {
            let video = s.has_video();
            (video, video && s.flags() & obs::OBS_SOURCE_INTERACTION != 0)
        })
    }

    /// 그 소스의 설정 칸에 고칠 것이 있는지(`obs_source_configurable`).
    pub fn source_configurable(&self, uuid: &str) -> bool {
        Source::by_uuid(uuid).is_some_and(|s| unsafe { obs::obs_source_configurable(s.ptr()) })
    }

    /// 창을 하나 띄운다. `size` 는 보통 창으로 띄울 때의 크기.
    fn launch(
        &mut self,
        kind: Kind,
        title: String,
        scenes: Vec<Source>,
        monitor: i32,
        size: (i32, i32),
    ) -> anyhow::Result<()> {
        let opts = options();
        let rects = monitor_rects();
        let (rect, fullscreen) = match usize::try_from(monitor).ok() {
            Some(idx) => {
                let rect = rects.get(idx).ok_or_else(|| anyhow!("그 모니터를 찾지 못했습니다."))?.rect;
                // 모니터 하나에 전체 화면 프로젝터를 하나만 두기로 했으면 먼저 있던 것을 닫는다.
                if opts.limit_one_fullscreen {
                    self.projectors.retain(|p| p.shared.monitor.load(Ordering::SeqCst) != monitor);
                }
                (rect, true)
            }
            None => {
                let base = rects
                    .iter()
                    .find(|m| m.primary)
                    .or(rects.first())
                    .map_or(RECT { left: 0, top: 0, right: 1280, bottom: 720 }, |m| m.rect);
                let (w, h) = size;
                let step = 32 * self.projectors.len() as i32;
                let left = base.left + ((base.right - base.left - w) / 2).max(0) + step;
                let top = base.top + ((base.bottom - base.top - h) / 2).max(0) + step;
                (RECT { left, top, right: left + w, bottom: top + h }, false)
            }
        };
        let shared = Arc::new(Shared {
            kind,
            state: Mutex::new(State {
                canvas: SendPtr(ptr::null_mut()),
                vertical: false,
                scenes: Vec::new(),
                names: Vec::new(),
                labels: Vec::new(),
                map: Vec::new(),
                current: 0,
                program: 0,
                studio: false,
            }),
            display: AtomicPtr::new(ptr::null_mut()),
            closed: AtomicBool::new(false),
            clicked: AtomicI32::new(-1),
            double: AtomicI32::new(-1),
            tracking: AtomicBool::new(false),
            monitor: AtomicI32::new(if fullscreen { monitor } else { -1 }),
            // 소스를 조작하는 창은 다른 창을 가리면 불편하므로 "항상 위"를 따르지 않는다.
            top: AtomicBool::new(opts.always_on_top && kind != Kind::Interact),
            window_size: size,
            saved_name: match kind.single() {
                true => scenes.first().map(Source::name).unwrap_or_default(),
                false => String::new(),
            },
            notify: self.notify.clone(),
        });
        shared.lock().set_scenes(scenes);
        let projector = unsafe { Projector::create(shared, rect, fullscreen, format!("HooK Live · {title}")) }?;
        self.projectors.push(projector);
        self.sync_projectors(false);
        Ok(())
    }

    pub fn close_projectors(&mut self) {
        self.projectors.clear();
    }

    /// 프로젝터가 보는 값을 지금 상태에 맞춘다. `drop_canvas` 면 세로 캔버스를 곧 없앨 것이므로 놓게 한다.
    pub(crate) fn sync_projectors(&self, drop_canvas: bool) {
        // 가상 카메라가 미리보기 장면을 내보내는 중이면 같이 따라가게 한다. 장면이 바뀌는 길은
        // 모두 여기를 지난다.
        self.sync_camera();
        if self.projectors.is_empty() {
            return;
        }
        let canvas = match (&self.vertical, drop_canvas) {
            (Some(v), false) => v.canvas,
            _ => ptr::null_mut(),
        };
        let program = self.program_index();
        for projector in &self.projectors {
            let mut state = projector.shared.lock();
            state.canvas = SendPtr(canvas);
            match projector.shared.kind {
                Kind::Preview => {
                    let vertical = self.layout == Layout::Vertical && !canvas.is_null();
                    let scene = match (drop_canvas, vertical) {
                        (true, _) | (false, false) => self.scenes.get(self.current).cloned(),
                        (false, true) => self.vertical_scene(self.current),
                    };
                    state.vertical = vertical;
                    state.set_scenes(scene.into_iter().collect());
                }
                Kind::Multiview => {
                    // OBS 처럼 장면 차림표의 "멀티뷰에 표시"를 끈 장면은 칸에서 뺀다(기본은 켜짐).
                    let map: Vec<usize> = (0..self.scenes.len())
                        .filter(|&idx| self.scenes[idx].private_settings().get_bool_or(SHOW_IN_MULTIVIEW, true))
                        .collect();
                    let cell_of = |idx: usize| map.iter().position(|&m| m == idx).unwrap_or(usize::MAX);
                    state.set_scenes(map.iter().map(|&idx| self.scenes[idx].clone()).collect());
                    state.current = cell_of(self.current);
                    state.program = cell_of(program);
                    state.studio = self.program.is_some();
                    let names: Vec<String> = state.scenes.iter().map(Source::name).collect();
                    state.map = map;
                    if names != state.names {
                        state.labels = names
                            .iter()
                            .map(String::as_str)
                            .chain(["편집", "방송"])
                            .filter_map(label)
                            .collect();
                        state.names = names;
                    }
                }
                _ => {}
            }
        }
    }

    /// 장면이 멀티뷰에 나오는지(OBS 장면 차림표의 "멀티뷰에 표시"). 적어 두지 않았으면 나온다.
    pub fn scene_in_multiview(&self, idx: usize) -> anyhow::Result<bool> {
        let scene = self.scenes.get(idx).ok_or_else(|| anyhow!("그런 장면이 없습니다."))?;
        Ok(scene.private_settings().get_bool_or(SHOW_IN_MULTIVIEW, true))
    }

    pub fn set_scene_in_multiview(&mut self, idx: usize, on: bool) -> anyhow::Result<()> {
        let scene = self.scenes.get(idx).ok_or_else(|| anyhow!("그런 장면이 없습니다."))?;
        scene.private_settings().set_bool(SHOW_IN_MULTIVIEW, on);
        self.sync_projectors(false);
        Ok(())
    }

    /// 닫힌 창을 치우고, 멀티뷰에서 누른 장면으로 간다. 스냅숏을 만들 때마다 부른다.
    pub(crate) fn sweep_projectors(&mut self) {
        if self.projectors.is_empty() {
            return;
        }
        let opts = options();
        let mut pick = None;
        let mut take = None;
        self.projectors.retain(|projector| {
            let shared = &projector.shared;
            if shared.closed.load(Ordering::SeqCst) {
                return false;
            }
            if shared.kind.single() {
                let gone = shared
                    .lock()
                    .scenes
                    .first()
                    .is_none_or(|scene| unsafe { obs::obs_source_removed(scene.ptr()) });
                if gone {
                    return false;
                }
            }
            // 누른 것은 늘 비워 둔다. "눌러서 장면 바꾸기"를 껐으면 버린다.
            // 누른 칸 번호는 장면 번호로 바꾼다(멀티뷰에서 뺀 장면이 있으면 둘이 다르다).
            let clicked = shared.clicked.swap(-1, Ordering::SeqCst);
            let double = shared.double.swap(-1, Ordering::SeqCst);
            let scene_of = |cell: i32| -> Option<usize> {
                let cell = usize::try_from(cell).ok()?;
                match shared.kind {
                    Kind::Multiview => shared.lock().map.get(cell).copied(),
                    _ => Some(cell),
                }
            };
            if clicked >= 0 && opts.multiview_click {
                pick = scene_of(clicked);
            }
            if double >= 0 && opts.multiview_click && opts.transition_on_double_click {
                take = scene_of(double);
            }
            true
        });
        if let Some(idx) = pick.or(take) {
            if idx < self.scenes.len() {
                let _ = self.select_scene(idx);
            }
        }
        // 스튜디오 모드에서 두 번 누르면 그 장면을 방송으로 넘긴다(OBS 의 같은 설정).
        if let Some(idx) = take {
            if self.program.is_some() && idx < self.scenes.len() && self.current == idx {
                if let Err(e) = self.take_scene() {
                    log::warn!("멀티뷰에서 장면을 넘기지 못했다: {e:#}");
                }
            }
        }
        // 장면 이름이 바뀌었으면 글자도 바꾼다.
        self.sync_projectors(false);
    }
}
