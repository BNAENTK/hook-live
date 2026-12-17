//! 미리보기. 주 창 안에 자식 창을 하나 만들고 libobs 가 거기에 직접 그린다.
//!
//! 자식 창은 마우스를 통과시킨다. 그래서 클릭과 끌기는 그 아래 웹 화면이 받고,
//! 고른 소스의 테두리와 손잡이는 여기서(libobs 그리기 콜백) 그린다.

use std::ffi::c_void;
use std::ptr;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use anyhow::{anyhow, bail};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW, SetParent,
    SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    GWL_EXSTYLE, GWL_STYLE, HTTRANSPARENT, IDC_ARROW, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNA, WM_APP, WM_DESTROY, WM_NCHITTEST, WNDCLASSEXW, WS_CHILD, WS_EX_COMPOSITED,
    WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

use crate::raw::{obs, SendPtr, Source, M4, V4};

/// 미리보기가 놓일 자리. 부모 창 안쪽 기준, 실제 화소 단위.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// 그리기 콜백(그래픽 스레드)과 엔진이 같이 보는 값.
pub struct PreviewShared {
    pub state: Mutex<PreviewState>,
}

pub struct PreviewState {
    /// 세로 캔버스. 없으면 null.
    pub canvas: SendPtr<obs::obs_canvas_t>,
    /// 세로 캔버스를 보여 줄지.
    pub vertical: bool,
    /// 편집 중인 장면. 고른 항목을 여기서 찾는다.
    pub scene: Option<Source>,
    staged: bool,
    /// 고른 항목. 0 이면 없음.
    pub item: i64,
    /// 안전 영역 선을 그릴지.
    pub safe: bool,
    /// 끌어 옮기는 동안 보여 줄 맞춤선: (세로선인지, 캔버스 좌표).
    pub guides: Vec<(bool, f32)>,
}

impl PreviewState {
    pub fn set_scene(&mut self, scene: Option<Source>, staged: bool) {
        if self.staged == staged && self.scene.as_ref().map(Source::ptr) == scene.as_ref().map(Source::ptr) {
            return;
        }
        // 대기 소스에는 화면 표시만 요청한다. 출력이나 오디오 믹스에 연결하지 않는다.
        unsafe {
            if let Some(old) = self.scene.as_ref().filter(|_| self.staged) {
                obs::obs_source_dec_showing(old.ptr());
            }
            if let Some(new) = scene.as_ref().filter(|_| staged) {
                obs::obs_source_inc_showing(new.ptr());
            }
        }
        self.scene = scene;
        self.staged = staged;
    }
}

impl PreviewShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(PreviewState {
                canvas: SendPtr(ptr::null_mut()),
                vertical: false,
                scene: None,
                staged: false,
                item: 0,
                safe: false,
                guides: Vec::new(),
            }),
        })
    }

    pub fn lock(&self) -> std::sync::MutexGuard<'_, PreviewState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

const WM_CLOSE_PREVIEW: u32 = WM_APP + 1;
const CLASS_NAME: &str = "HookLivePreview";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // 마우스는 아래 웹 화면이 받게 한다.
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_CLOSE_PREVIEW => {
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

/// 자식 창을 만든다. 이 함수를 부른 스레드가 창의 메시지를 돌려야 한다.
unsafe fn create_window(parent: HWND, rect: PreviewRect) -> anyhow::Result<HWND> {
    let instance = GetModuleHandleW(ptr::null());
    let class = wide(CLASS_NAME);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: ptr::null_mut(),
        hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    // 이미 등록돼 있으면 0 을 돌려주는데, 그때는 창 만들기가 그대로 성공한다.
    RegisterClassExW(&wc);

    // 떠 있는 창으로 만든 뒤 자식으로 붙인다(obs-studio-node, libobs-wrapper 와 같은 순서).
    // 처음부터 자식으로 만들면 겹친 창(layered) 설정이 먹지 않는 윈도우 판이 있다.
    let title = wide("HooK Live preview");
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_VISIBLE,
        rect.x,
        rect.y,
        rect.width as i32,
        rect.height as i32,
        ptr::null_mut(),
        ptr::null_mut(),
        instance,
        ptr::null(),
    );
    if hwnd.is_null() {
        bail!("미리보기 창을 만들지 못했습니다: {}", std::io::Error::last_os_error());
    }
    SetParent(hwnd, parent);
    let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
    SetWindowLongPtrW(
        hwnd,
        GWL_STYLE,
        (style & !(WS_POPUP as isize)) | WS_CHILD as isize,
    );
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    SetWindowLongPtrW(
        hwnd,
        GWL_EXSTYLE,
        ex | (WS_EX_TRANSPARENT | WS_EX_COMPOSITED) as isize,
    );
    SetWindowPos(
        hwnd,
        ptr::null_mut(),
        rect.x,
        rect.y,
        rect.width as i32,
        rect.height as i32,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    Ok(hwnd)
}

pub struct Preview {
    hwnd: SendPtr<c_void>,
    thread: Option<JoinHandle<()>>,
    display: *mut obs::obs_display_t,
    shared: Arc<PreviewShared>,
    rect: PreviewRect,
    visible: bool,
}

impl Preview {
    /// # Safety
    /// `parent` 는 살아 있는 창이어야 하고, 이 값을 내려놓기 전에 닫히면 안 된다.
    pub unsafe fn create(
        parent: *mut c_void,
        rect: PreviewRect,
        shared: Arc<PreviewShared>,
    ) -> anyhow::Result<Self> {
        let parent = SendPtr(parent);
        let (tx, rx) = mpsc::channel::<anyhow::Result<SendPtr<c_void>>>();
        // 창은 만든 스레드가 메시지를 돌려야 해서 전용 스레드를 둔다.
        let thread = thread::Builder::new()
            .name("preview-window".into())
            .spawn(move || unsafe {
                let parent = parent;
                let made = create_window(parent.0, rect).map(SendPtr);
                let ok = made.is_ok();
                if tx.send(made).is_err() || !ok {
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            })?;
        let hwnd = rx
            .recv()
            .map_err(|_| anyhow!("미리보기 창 스레드가 응답하지 않습니다."))??;

        let init = obs::gs_init_data {
            window: obs::gs_window { hwnd: hwnd.0 },
            cx: rect.width,
            cy: rect.height,
            num_backbuffers: 0,
            format: obs::gs_color_format_GS_BGRA,
            zsformat: obs::gs_zstencil_format_GS_ZS_NONE,
            adapter: 0,
        };
        let display = obs::obs_display_create(&init, 0xFF00_0000);
        if display.is_null() {
            PostMessageW(hwnd.0, WM_CLOSE_PREVIEW, 0, 0);
            let _ = thread.join();
            bail!("미리보기 화면을 만들지 못했습니다.");
        }
        obs::obs_display_add_draw_callback(
            display,
            Some(draw),
            Arc::as_ptr(&shared) as *mut c_void,
        );
        Ok(Self {
            hwnd,
            thread: Some(thread),
            display,
            shared,
            rect,
            visible: true,
        })
    }

    pub fn place(&mut self, rect: PreviewRect) {
        if rect == self.rect {
            return;
        }
        self.rect = rect;
        unsafe {
            SetWindowPos(
                self.hwnd.0,
                ptr::null_mut(),
                rect.x,
                rect.y,
                rect.width as i32,
                rect.height as i32,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            obs::obs_display_resize(self.display, rect.width, rect.height);
        }
    }

    /// 웹 화면의 팝업이 위에 떠야 할 때 숨긴다. 자식 창은 웹 요소보다 항상 위에 그려지기 때문이다.
    pub fn show(&mut self, on: bool) {
        if on == self.visible {
            return;
        }
        self.visible = on;
        unsafe {
            obs::obs_display_set_enabled(self.display, on);
            ShowWindowAsync(self.hwnd.0, if on { SW_SHOWNA } else { SW_HIDE });
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        unsafe {
            // 콜백을 떼는 호출은 그리는 중인 콜백이 끝날 때까지 기다린다.
            obs::obs_display_remove_draw_callback(
                self.display,
                Some(draw),
                Arc::as_ptr(&self.shared) as *mut c_void,
            );
            obs::obs_display_destroy(self.display);
            PostMessageW(self.hwnd.0, WM_CLOSE_PREVIEW, 0, 0);
        }
        // 창 스레드를 기다리지 않는다. 자식 창을 없애는 동안 Windows 가 부모 창의 스레드에
        // 메시지를 보내고 답을 기다리는데, 프로그램을 닫을 때는 그 스레드가 바로 여기서
        // 기다리고 있어 서로 물린다. 화면(display)은 위에서 이미 없앴으니 남은 일은 창 하나를
        // 닫는 것뿐이고, 스레드는 그 뒤 스스로 끝난다.
        drop(self.thread.take());
    }
}

/// 테두리 색(유케 강조색 #D90038).
const EDGE: V4 = V4([0.851, 0.0, 0.22, 1.0]);
const KNOB: V4 = V4([1.0, 1.0, 1.0, 1.0]);

unsafe extern "C" fn draw(param: *mut c_void, cx: u32, cy: u32) {
    let shared = &*(param as *const PreviewShared);
    let state = shared.lock();
    if cx == 0 || cy == 0 {
        return;
    }
    let vertical = state.vertical && !state.canvas.0.is_null();
    let mut ovi: obs::obs_video_info = std::mem::zeroed();
    let ok = if vertical {
        obs::obs_canvas_get_video_info(state.canvas.0, &mut ovi)
    } else {
        obs::obs_get_video_info(&mut ovi)
    };
    if !ok || ovi.base_width == 0 || ovi.base_height == 0 {
        return;
    }
    let (bw, bh) = (ovi.base_width as f32, ovi.base_height as f32);
    let scale = (cx as f32 / bw).min(cy as f32 / bh);
    let (w, h) = (bw * scale, bh * scale);

    obs::gs_viewport_push();
    obs::gs_projection_push();
    obs::gs_ortho(0.0, bw, 0.0, bh, -100.0, 100.0);
    obs::gs_set_viewport(
        ((cx as f32 - w) / 2.0).round() as i32,
        ((cy as f32 - h) / 2.0).round() as i32,
        w.round().max(1.0) as i32,
        h.round().max(1.0) as i32,
    );
    if state.staged {
        if let Some(scene) = &state.scene {
            obs::obs_source_video_render(scene.ptr());
        }
    } else if vertical {
        obs::obs_render_canvas_texture_src_color_only(state.canvas.0);
    } else {
        obs::obs_render_main_texture_src_color_only();
    }
    if state.item != 0 {
        if let Some(scene) = &state.scene {
            let scene = obs::obs_scene_from_source(scene.ptr());
            let item = if scene.is_null() {
                ptr::null_mut()
            } else {
                obs::obs_scene_find_sceneitem_by_id(scene, state.item)
            };
            if !item.is_null() {
                let mut m = M4::default();
                obs::obs_sceneitem_get_box_transform(item, m.as_obs());
                draw_selection(&m, scale);
            }
        }
    }
    if state.safe {
        draw_safe_area(bw, bh, scale);
    }
    if !state.guides.is_empty() {
        let half = 0.5 / scale;
        let quads: Vec<[f32; 4]> = state
            .guides
            .iter()
            .map(|&(upright, at)| match upright {
                true => [at - half, 0.0, at + half, bh],
                false => [0.0, at - half, bw, at + half],
            })
            .collect();
        fill(&GUIDE, &quads);
    }
    obs::gs_projection_pop();
    obs::gs_viewport_pop();
}

/// 맞춤선 색(밝은 하늘색). 테두리 색과 겹쳐도 구별된다.
const GUIDE: V4 = V4([0.2, 0.85, 1.0, 1.0]);
const SAFE: V4 = V4([1.0, 1.0, 1.0, 0.55]);

/// 네모 `[x0, y0, x1, y1]` 들을 한 가지 색으로 채운다.
pub(crate) unsafe fn fill(color_value: &V4, quads: &[[f32; 4]]) {
    let solid = obs::obs_get_base_effect(obs::obs_base_effect_OBS_EFFECT_SOLID);
    if solid.is_null() {
        return;
    }
    let color = obs::gs_effect_get_param_by_name(solid, c"color".as_ptr());
    let tech = obs::gs_effect_get_technique(solid, c"Solid".as_ptr());
    if color.is_null() || tech.is_null() {
        return;
    }
    // 비치는 색도 쓰므로 섞기를 켜고 그린다.
    obs::gs_blend_state_push();
    obs::gs_enable_blending(true);
    obs::gs_blend_function(
        obs::gs_blend_type_GS_BLEND_SRCALPHA,
        obs::gs_blend_type_GS_BLEND_INVSRCALPHA,
    );
    obs::gs_effect_set_vec4(color, color_value.as_obs());
    obs::gs_technique_begin(tech);
    obs::gs_technique_begin_pass(tech, 0);
    for q in quads {
        obs::gs_render_start(true);
        obs::gs_vertex2f(q[0], q[1]);
        obs::gs_vertex2f(q[2], q[1]);
        obs::gs_vertex2f(q[0], q[3]);
        obs::gs_vertex2f(q[2], q[3]);
        obs::gs_render_stop(obs::gs_draw_mode_GS_TRISTRIP);
    }
    obs::gs_technique_end_pass(tech);
    obs::gs_technique_end(tech);
    obs::gs_blend_state_pop();
}

/// 네모의 테두리만 그리는 네 줄.
pub(crate) fn outline(x0: f32, y0: f32, x1: f32, y1: f32, t: f32) -> [[f32; 4]; 4] {
    [
        [x0, y0, x1, y0 + t],
        [x0, y1 - t, x1, y1],
        [x0, y0, x0 + t, y1],
        [x1 - t, y0, x1, y1],
    ]
}

/// 안전 영역: 바깥 선(화면의 93%)은 움직임이 잘리지 않는 범위, 안쪽 선(80%)은 글자를 두기 좋은 범위다.
/// 가운데에는 십자 표시를 둔다.
unsafe fn draw_safe_area(bw: f32, bh: f32, scale: f32) {
    let t = 1.0 / scale;
    let mut quads: Vec<[f32; 4]> = Vec::new();
    for margin in [0.035, 0.1] {
        let (mx, my) = (bw * margin, bh * margin);
        quads.extend(outline(mx, my, bw - mx, bh - my, t));
    }
    let (cx, cy, arm) = (bw / 2.0, bh / 2.0, bh * 0.03);
    quads.push([cx - arm, cy - t / 2.0, cx + arm, cy + t / 2.0]);
    quads.push([cx - t / 2.0, cy - arm, cx + t / 2.0, cy + arm]);
    fill(&SAFE, &quads);
}

/// 고른 항목의 테두리와 손잡이 8개. 좌표는 캔버스 단위, 굵기는 화면 화소 기준으로 맞춘다.
unsafe fn draw_selection(m: &M4, scale: f32) {
    let solid = obs::obs_get_base_effect(obs::obs_base_effect_OBS_EFFECT_SOLID);
    if solid.is_null() {
        return;
    }
    let color = obs::gs_effect_get_param_by_name(solid, c"color".as_ptr());
    let tech = obs::gs_effect_get_technique(solid, c"Solid".as_ptr());
    if color.is_null() || tech.is_null() {
        return;
    }
    let corners = [
        m.apply(0.0, 0.0),
        m.apply(1.0, 0.0),
        m.apply(1.0, 1.0),
        m.apply(0.0, 1.0),
    ];
    let half = 1.0 / scale; // 굵기 2 화소
    let knob = 5.0 / scale;
    let mut knobs = Vec::with_capacity(8);
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        knobs.push(a);
        knobs.push(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0));
    }

    obs::gs_effect_set_vec4(color, EDGE.as_obs());
    obs::gs_technique_begin(tech);
    obs::gs_technique_begin_pass(tech, 0);
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-3 {
            continue;
        }
        let (nx, ny) = (-dy / len * half, dx / len * half);
        obs::gs_render_start(true);
        obs::gs_vertex2f(a.0 + nx, a.1 + ny);
        obs::gs_vertex2f(a.0 - nx, a.1 - ny);
        obs::gs_vertex2f(b.0 + nx, b.1 + ny);
        obs::gs_vertex2f(b.0 - nx, b.1 - ny);
        obs::gs_render_stop(obs::gs_draw_mode_GS_TRISTRIP);
    }
    for &(x, y) in &knobs {
        square(x, y, knob);
    }
    obs::gs_technique_end_pass(tech);
    obs::gs_technique_end(tech);

    obs::gs_effect_set_vec4(color, KNOB.as_obs());
    obs::gs_technique_begin(tech);
    obs::gs_technique_begin_pass(tech, 0);
    for &(x, y) in &knobs {
        square(x, y, knob - 1.5 / scale);
    }
    obs::gs_technique_end_pass(tech);
    obs::gs_technique_end(tech);
}

unsafe fn square(x: f32, y: f32, r: f32) {
    obs::gs_render_start(true);
    obs::gs_vertex2f(x - r, y - r);
    obs::gs_vertex2f(x + r, y - r);
    obs::gs_vertex2f(x - r, y + r);
    obs::gs_vertex2f(x + r, y + r);
    obs::gs_render_stop(obs::gs_draw_mode_GS_TRISTRIP);
}
