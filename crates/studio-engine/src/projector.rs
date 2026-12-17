//! 프로젝터: 방송 화면이나 장면을 따로 띄운 창(또는 모니터 전체)에 보여 준다. 멀티뷰도 여기 있다.
//!
//! 미리보기와 같은 방식이다. 창을 전용 스레드에서 만들고 libobs 가 거기에 직접 그린다.
//! 다른 점은 창이 혼자 떠 있고 마우스·키보드를 받는다는 것이다(Esc·두 번 누르기로 닫기,
//! 멀티뷰에서는 장면을 눌러 고르기).

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use anyhow::{anyhow, bail};
use serde::Serialize;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, GetStockObject, BLACK_BRUSH, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, MSG, SW_HIDE, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_NCCREATE, WM_SIZE,
    WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
};

use crate::preview::{fill, outline};
use crate::raw::{obs, Data, SendPtr, Source, V4};
use crate::{latest_input_id, Engine, Layout, Notify};

const WM_CLOSE_PROJECTOR: u32 = WM_APP + 2;
const CLASS_NAME: &str = "HookLiveProjector";
const VK_ESCAPE: usize = 0x1B;
const MONITORINFOF_PRIMARY: u32 = 1;
/// 한꺼번에 띄울 수 있는 창 수.
const LIMIT: usize = 6;
/// 멀티뷰 아래쪽에 놓는 장면 칸 수(4칸 × 2줄).
const CELLS: usize = 8;
/// 멀티뷰를 그릴 때 쓰는 가상 화면 크기.
const MV_W: f32 = 1920.0;
const MV_H: f32 = 1080.0;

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
    Multiview,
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

/// 멀티뷰의 `idx` 번 장면 칸: (x, y, 너비, 높이). 가상 화면 좌표.
fn cell(idx: usize) -> (f32, f32, f32, f32) {
    let (w, h) = (MV_W / 4.0, MV_H / 4.0);
    ((idx % 4) as f32 * w, MV_H / 2.0 + (idx / 4) as f32 * h, w, h)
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
        WM_KEYDOWN if wp == VK_ESCAPE => {
            close();
            0
        }
        WM_LBUTTONDBLCLK if shared.kind != Kind::Multiview => {
            close();
            0
        }
        WM_LBUTTONDOWN if shared.kind == Kind::Multiview => {
            let mut rect: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rect);
            let (cx, cy) = ((rect.right - rect.left) as f32, (rect.bottom - rect.top) as f32);
            let (x, y) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            if cx > 0.0 && cy > 0.0 {
                let (ox, oy, w, _) = fit(cx, cy, MV_W, MV_H);
                let scale = w / MV_W;
                let (vx, vy) = ((x - ox) / scale, (y - oy) / scale);
                let hit = (0..CELLS).find(|&idx| {
                    let (cx0, cy0, cw, ch) = cell(idx);
                    vx >= cx0 && vx < cx0 + cw && vy >= cy0 && vy < cy0 + ch
                });
                if let Some(idx) = hit {
                    shared.clicked.store(idx as i32, Ordering::SeqCst);
                    shared.tell();
                }
            }
            0
        }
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
        0,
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
        Kind::Scene => {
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
            view(MV_W, MV_H);
            let top_left = (0.0, 0.0, MV_W / 2.0, MV_H / 2.0);
            let top_right = (MV_W / 2.0, 0.0, MV_W / 2.0, MV_H / 2.0);
            // 왼쪽 위: 편집 중인 장면. 오른쪽 위: 지금 방송으로 나가는 화면.
            if let Some(scene) = state.scenes.get(state.current) {
                in_cell(top_left, bw, bh, || obs::obs_source_video_render(scene.ptr()));
            }
            in_cell(top_right, bw, bh, || obs::obs_render_main_texture_src_color_only());
            for (idx, scene) in state.scenes.iter().take(CELLS).enumerate() {
                let (w, h) = scene.size();
                in_cell(cell(idx), w as f32, h as f32, || obs::obs_source_video_render(scene.ptr()));
            }
            let t = 3.0;
            let frame = |c: (f32, f32, f32, f32)| outline(c.0, c.1, c.0 + c.2, c.1 + c.3, t);
            let mut plain: Vec<[f32; 4]> = Vec::new();
            plain.extend(frame(top_left));
            plain.extend(frame(top_right));
            for idx in 0..CELLS {
                plain.extend(frame(cell(idx)));
            }
            fill(&BORDER, &plain);
            if state.program < CELLS {
                fill(&LIVE, &frame(cell(state.program)));
            }
            if state.studio && state.current != state.program && state.current < CELLS {
                fill(&STAGED, &frame(cell(state.current)));
            }
            fill(&LIVE, &frame(top_right));
            let count = state.scenes.len();
            for idx in 0..count.min(CELLS) {
                draw_label(state.labels.get(idx), cell(idx));
            }
            draw_label(state.labels.get(count), top_left);
            draw_label(state.labels.get(count + 1), top_right);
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
        let rects = monitor_rects();
        let (rect, fullscreen) = match usize::try_from(monitor).ok() {
            Some(idx) => (
                rects.get(idx).ok_or_else(|| anyhow!("그 모니터를 찾지 못했습니다."))?.rect,
                true,
            ),
            None => {
                let base = rects
                    .iter()
                    .find(|m| m.primary)
                    .or(rects.first())
                    .map_or(RECT { left: 0, top: 0, right: 1280, bottom: 720 }, |m| m.rect);
                let (w, h) = if kind == Kind::Vertical { (450, 800) } else { (1024, 576) };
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
                current: 0,
                program: 0,
                studio: false,
            }),
            display: AtomicPtr::new(ptr::null_mut()),
            closed: AtomicBool::new(false),
            clicked: AtomicI32::new(-1),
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
                    state.set_scenes(self.scenes.clone());
                    state.current = self.current;
                    state.program = program;
                    state.studio = self.program.is_some();
                    let names: Vec<String> = self.scenes.iter().map(Source::name).collect();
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

    /// 닫힌 창을 치우고, 멀티뷰에서 누른 장면으로 간다. 스냅숏을 만들 때마다 부른다.
    pub(crate) fn sweep_projectors(&mut self) {
        if self.projectors.is_empty() {
            return;
        }
        let mut pick = None;
        self.projectors.retain(|projector| {
            let shared = &projector.shared;
            if shared.closed.load(Ordering::SeqCst) {
                return false;
            }
            if shared.kind == Kind::Scene {
                let gone = shared
                    .lock()
                    .scenes
                    .first()
                    .is_none_or(|scene| unsafe { obs::obs_source_removed(scene.ptr()) });
                if gone {
                    return false;
                }
            }
            let clicked = shared.clicked.swap(-1, Ordering::SeqCst);
            if clicked >= 0 {
                pick = Some(clicked as usize);
            }
            true
        });
        if let Some(idx) = pick {
            if idx < self.scenes.len() {
                let _ = self.select_scene(idx);
            }
        }
        // 장면 이름이 바뀌었으면 글자도 바꾼다.
        self.sync_projectors(false);
    }
}
