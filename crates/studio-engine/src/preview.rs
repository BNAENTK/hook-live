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

use crate::geom::{self, Rect, ViewSpec};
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
    /// 고른 항목 전부(묶음 안의 항목은 `child_key`). `item` 이 0 이면 쓰지 않는다.
    pub items: Vec<i64>,
    /// 확대·이동 상태. 기본은 창에 맞춤.
    pub view: ViewSpec,
    /// 끌어서 여럿을 고르는 네모(캔버스 좌표 `[x0, y0, x1, y1]`).
    pub band: Option<[f32; 4]>,
    /// 고른 항목과 화면 가장자리 사이의 거리를 보여 줄지.
    pub spacing: bool,
    /// 마우스가 올라가 있는 항목(고르지 않은 것). 0 이면 없음.
    pub hover: i64,
    /// 테두리 색: 고른 항목, 자른 쪽, 마우스를 올린 항목. 설정의 접근성 칸에서 바꾼다.
    pub select_color: V4,
    pub crop_color: V4,
    pub hover_color: V4,
}

/// `#RRGGBB` 글자를 불투명한 색으로 바꾼다. 모양이 다르면 None.
pub fn parse_color(hex: &str) -> Option<V4> {
    let hex = hex.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let part = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok().map(|v| v as f32 / 255.0);
    Some(V4([part(0)?, part(2)?, part(4)?, 1.0]))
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
        // 장면이 바뀌면 마우스 아래에 있던 항목은 더 이상 그 항목이 아니다.
        self.hover = 0;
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
                items: Vec::new(),
                view: ViewSpec::default(),
                band: None,
                spacing: false,
                hover: 0,
                select_color: EDGE,
                crop_color: CROP_EDGE,
                hover_color: HOVER_EDGE,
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

/// 테두리 색(유케 강조색 #D90038). 설정에서 바꾸기 전의 기본값이다.
const EDGE: V4 = V4([0.851, 0.0, 0.22, 1.0]);
/// 자른 쪽 테두리(#00FF00)와 마우스를 올린 항목의 테두리(#007FFF). OBS 의 기본값과 같다.
const CROP_EDGE: V4 = V4([0.0, 1.0, 0.0, 1.0]);
const HOVER_EDGE: V4 = V4([0.0, 0.498, 1.0, 1.0]);
const KNOB: V4 = V4([1.0, 1.0, 1.0, 1.0]);

/// 항목의 어느 쪽이 잘려 있는지: 위, 오른쪽, 아래, 왼쪽(테두리를 그리는 순서와 같다).
unsafe fn cropped_sides(item: *mut obs::obs_sceneitem_t) -> [bool; 4] {
    let mut crop: obs::obs_sceneitem_crop = std::mem::zeroed();
    obs::obs_sceneitem_get_crop(item, &mut crop);
    [crop.top > 0, crop.right > 0, crop.bottom > 0, crop.left > 0]
}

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
    // 창에 맞춤이면 가운데에 꽉 차게, 확대해 두었으면 그 배율과 민 거리대로 그린다.
    let view = geom::view_of((cx as f32, cy as f32), (bw, bh), &state.view);
    let scale = view.scale;
    let (w, h) = (bw * scale, bh * scale);

    obs::gs_viewport_push();
    obs::gs_projection_push();
    obs::gs_ortho(0.0, bw, 0.0, bh, -100.0, 100.0);
    obs::gs_set_viewport(
        view.x.round() as i32,
        view.y.round() as i32,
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
    let select = Edges { edge: state.select_color, crop: state.crop_color };
    // 마우스를 올린 항목은 고르기 전에 테두리만 보여 준다. 이미 고른 것이면 고른 테두리가 대신한다.
    if state.hover != 0 && state.hover != state.item && !state.items.contains(&state.hover) {
        if let Some(scene) = &state.scene {
            let item = crate::items::find_item(scene, state.hover);
            if !item.is_null() {
                let hover = Edges { edge: state.hover_color, crop: state.hover_color };
                draw_selection(&crate::items::canvas_box(scene, item), scale, false, &hover, [false; 4]);
            }
        }
    }
    if state.item != 0 {
        if let Some(scene) = &state.scene {
            // 같이 고른 것은 테두리만, 대표로 고른 것은 손잡이까지 그린다.
            for &key in state.items.iter().filter(|&&key| key != state.item) {
                let item = crate::items::find_item(scene, key);
                if !item.is_null() {
                    draw_selection(&crate::items::canvas_box(scene, item), scale, false, &select, cropped_sides(item));
                }
            }
            let item = crate::items::find_item(scene, state.item);
            if !item.is_null() {
                let m = crate::items::canvas_box(scene, item);
                draw_selection(&m, scale, true, &select, cropped_sides(item));
                if state.spacing && state.items.len() <= 1 {
                    draw_spacing(&m, bw, bh, scale);
                }
            }
        }
    }
    if let Some([x0, y0, x1, y1]) = state.band {
        let (l, t, r, b) = (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
        // 고르는 네모의 속은 테두리 색을 옅게 깐다.
        let [red, green, blue, _] = state.select_color.0;
        fill(&V4([red, green, blue, BAND_ALPHA]), &[[l, t, r, b]]);
        fill(&state.select_color, &outline(l, t, r, b, 1.0 / scale));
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
    if state.view.fixed {
        // 확대해서 화면이 창 밖으로 나갔으면 어디를 보고 있는지 가장자리에 막대로 보여 준다.
        // 창의 화소를 그대로 좌표로 쓴다.
        let (fx, fy) = (cx as f32, cy as f32);
        obs::gs_ortho(0.0, fx, 0.0, fy, -100.0, 100.0);
        obs::gs_set_viewport(0, 0, cx as i32, cy as i32);
        let mut bars: Vec<[f32; 4]> = Vec::new();
        if let Some((start, len)) = geom::scroll_thumb(fx, w, view.x) {
            bars.push([start, fy - 5.0, start + len, fy - 1.0]);
        }
        if let Some((start, len)) = geom::scroll_thumb(fy, h, view.y) {
            bars.push([fx - 5.0, start, fx - 1.0, start + len]);
        }
        if !bars.is_empty() {
            fill(&SAFE, &bars);
        }
    }
    // 다음 영상 변환 패스는 자체 정점 버퍼 없이 그린다. 미리보기의
    // 선택 테두리와 안내선에 쓴 버퍼를 D3D11에 남기지 않는다.
    obs::gs_load_vertexbuffer(ptr::null_mut());
    obs::gs_load_indexbuffer(ptr::null_mut());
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

/// 끌어서 고르는 네모의 속이 비치는 정도.
const BAND_ALPHA: f32 = 0.18;
/// 거리 표시 색(밝은 초록). 맞춤선·테두리와 구별된다.
const SPACING: V4 = V4([0.45, 1.0, 0.55, 1.0]);

/// 회전 손잡이가 네모 위쪽 가운데에서 떨어져 있는 거리(화면 화소). 화면(JS)의 값과 같아야 한다.
pub const ROTATE_ARM: f32 = 26.0;

/// 일곱 토막 숫자: 위, 오른쪽 위, 오른쪽 아래, 아래, 왼쪽 아래, 왼쪽 위, 가운데.
const DIGITS: [u8; 10] = [
    0b0111111, 0b0000110, 0b1011011, 0b1001111, 0b1100110, 0b1101101, 0b1111101, 0b0000111, 0b1111111,
    0b1101111,
];

/// 숫자 `value` 를 `(x, y)` 를 가운데로 해서 그릴 네모들. `unit` 은 화면 화소 하나의 캔버스 길이다.
/// 글꼴 없이 토막 숫자로 그린다(그리기 콜백 안에서는 글자 소스를 만들 수 없다).
fn digit_quads(value: u32, x: f32, y: f32, unit: f32) -> Vec<[f32; 4]> {
    let text = value.to_string();
    let (w, h, t, gap) = (6.0 * unit, 10.0 * unit, 1.5 * unit, 3.0 * unit);
    let total = text.len() as f32 * w + (text.len() as f32 - 1.0) * gap;
    let mut left = x - total / 2.0;
    let top = y - h / 2.0;
    let mut out = Vec::new();
    for ch in text.bytes() {
        let bits = DIGITS[(ch - b'0') as usize];
        let (r, mid, bottom) = (left + w, top + h / 2.0, top + h);
        let parts = [
            [left, top, r, top + t],
            [r - t, top, r, mid],
            [r - t, mid, r, bottom],
            [left, bottom - t, r, bottom],
            [left, mid, left + t, bottom],
            [left, top, left + t, mid],
            [left, mid - t / 2.0, r, mid + t / 2.0],
        ];
        for (n, part) in parts.iter().enumerate() {
            if bits & (1 << n) != 0 {
                out.push(*part);
            }
        }
        left += w + gap;
    }
    out
}

/// 고른 항목에서 화면 네 가장자리까지의 거리를 선과 숫자(캔버스 화소)로 보여 준다.
/// 항목이 화면 밖으로 나간 쪽은 그리지 않는다.
unsafe fn draw_spacing(m: &M4, bw: f32, bh: f32, scale: f32) {
    let corners = [m.apply(0.0, 0.0), m.apply(1.0, 0.0), m.apply(1.0, 1.0), m.apply(0.0, 1.0)];
    let Some(own) = Rect::around(&corners) else {
        return;
    };
    let unit = 1.0 / scale;
    let half = unit / 2.0;
    let (cx, cy) = (own.cx().clamp(0.0, bw), own.cy().clamp(0.0, bh));
    let mut lines: Vec<[f32; 4]> = Vec::new();
    let mut digits: Vec<[f32; 4]> = Vec::new();
    // (거리, 선, 숫자 자리)
    let sides = [
        (own.l, [0.0, cy - half, own.l, cy + half], (own.l / 2.0, cy - 9.0 * unit)),
        (bw - own.r, [own.r, cy - half, bw, cy + half], ((own.r + bw) / 2.0, cy - 9.0 * unit)),
        (own.t, [cx - half, 0.0, cx + half, own.t], (cx + 16.0 * unit, own.t / 2.0)),
        (bh - own.b, [cx - half, own.b, cx + half, bh], (cx + 16.0 * unit, (own.b + bh) / 2.0)),
    ];
    for (gap, line, at) in sides {
        // 너무 좁으면 숫자가 겹쳐서 읽을 수 없다.
        if gap < 1.0 {
            continue;
        }
        lines.push(line);
        if gap * scale >= 24.0 {
            digits.extend(digit_quads(gap.round() as u32, at.0, at.1, unit));
        }
    }
    if !lines.is_empty() {
        fill(&SPACING, &lines);
        fill(&SPACING, &digits);
    }
}

/// 테두리를 그릴 색: 보통 쪽과 잘린 쪽.
struct Edges {
    edge: V4,
    crop: V4,
}

/// 고른 항목의 테두리. `primary` 면 손잡이 8개와 회전 손잡이도 그린다.
/// `cropped` 는 잘린 쪽(위, 오른쪽, 아래, 왼쪽)이고, 그쪽 변은 자르기 색으로 그린다(OBS 와 같다).
/// 좌표는 캔버스 단위, 굵기는 화면 화소 기준으로 맞춘다.
unsafe fn draw_selection(m: &M4, scale: f32, primary: bool, colors: &Edges, cropped: [bool; 4]) {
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
    let mut knobs = Vec::with_capacity(9);
    // 회전 손잡이: 위쪽 가운데에서 바깥으로 뻗은 짧은 선과 그 끝의 손잡이.
    let mut arm: Option<((f32, f32), (f32, f32))> = None;
    if primary {
        for i in 0..4 {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            knobs.push(a);
            knobs.push(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0));
        }
        let top = ((corners[0].0 + corners[1].0) / 2.0, (corners[0].1 + corners[1].1) / 2.0);
        let centre = m.apply(0.5, 0.5);
        let (ux, uy) = (top.0 - centre.0, top.1 - centre.1);
        let len = (ux * ux + uy * uy).sqrt();
        if len > 1e-3 {
            let reach = ROTATE_ARM / scale;
            let tip = (top.0 + ux / len * reach, top.1 + uy / len * reach);
            arm = Some((top, tip));
            knobs.push(tip);
        }
    }

    // 변 하나를 굵기 있는 띠로 그린다.
    let line = |a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-3 {
            return;
        }
        let (nx, ny) = (-dy / len * half, dx / len * half);
        obs::gs_render_start(true);
        obs::gs_vertex2f(a.0 + nx, a.1 + ny);
        obs::gs_vertex2f(a.0 - nx, a.1 - ny);
        obs::gs_vertex2f(b.0 + nx, b.1 + ny);
        obs::gs_vertex2f(b.0 - nx, b.1 - ny);
        obs::gs_render_stop(obs::gs_draw_mode_GS_TRISTRIP);
    };

    obs::gs_effect_set_vec4(color, colors.edge.as_obs());
    obs::gs_technique_begin(tech);
    obs::gs_technique_begin_pass(tech, 0);
    for i in (0..4).filter(|&i| !cropped[i]) {
        line(corners[i], corners[(i + 1) % 4]);
    }
    if let Some((a, b)) = arm {
        line(a, b);
    }
    for &(x, y) in &knobs {
        square(x, y, knob);
    }
    obs::gs_technique_end_pass(tech);
    obs::gs_technique_end(tech);

    if cropped.contains(&true) {
        obs::gs_effect_set_vec4(color, colors.crop.as_obs());
        obs::gs_technique_begin(tech);
        obs::gs_technique_begin_pass(tech, 0);
        for i in (0..4).filter(|&i| cropped[i]) {
            line(corners[i], corners[(i + 1) % 4]);
        }
        obs::gs_technique_end_pass(tech);
        obs::gs_technique_end(tech);
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_read_from_hex() {
        assert_eq!(parse_color("#FF0000"), Some(V4([1.0, 0.0, 0.0, 1.0])));
        assert_eq!(parse_color(" #00ff00 "), Some(V4([0.0, 1.0, 0.0, 1.0])));
        let blue = parse_color("#007FFF").unwrap();
        assert!((blue.0[1] - 127.0 / 255.0).abs() < 1e-6);
        assert_eq!(blue.0[3], 1.0);
    }

    #[test]
    fn broken_colors_are_refused() {
        for bad in ["", "#", "FF0000", "#FF00", "#GG0000", "#FF00000", "#가나"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
    }

    #[test]
    fn default_colors_match_the_settings_defaults() {
        // 설정의 기본값(general_more.rs 의 Colors)과 같아야 처음 켰을 때 색이 튀지 않는다.
        assert_eq!(parse_color("#00FF00"), Some(CROP_EDGE));
        let edge = parse_color("#D90038").unwrap();
        assert!(edge.0.iter().zip(EDGE.0).all(|(a, b)| (a - b).abs() < 0.01));
    }
}
