//! 화면 스레드. OBS 에서 Qt 화면 프로그램이 하던 자리를 맡는다.
//!
//! OBS 플러그인은 "화면 스레드"가 하나 있다고 믿고 만든다. 그 스레드에서 플러그인이 불려 올라오고,
//! 창을 만들고, 알림을 받고, `obs_queue_task(OBS_TASK_UI, …)` 로 넘긴 일이 돈다. Qt 로 만든 객체는
//! 만든 스레드의 메시지 줄에 매이므로, 이 스레드가 없으면 창을 띄우는 플러그인(obs-websocket 의 설정 창,
//! VST 편집 창, 독)은 죽거나 멈춘다.
//!
//! 여기서는 전용 스레드 하나를 띄우고 그 안에 Qt 프로그램 객체(`QApplication`)와 보이지 않는 주 창
//! (`QMainWindow`)을 만든다. Qt 는 OBS 배포본에 든 DLL 을 그대로 쓴다. C++ 컴파일러가 없어도 되도록
//! Qt 함수는 DLL 이 내보내는 C++ 이름(MSVC)으로 직접 찾아 부른다. **Qt 판(6.8)이 바뀌면 이름과 객체
//! 크기를 다시 확인해야 한다.**
//!
//! Qt 파일이 없으면(`platforms\qwindows.dll`) Qt 없이 메시지 줄만 돈다. 그때는 Qt 화면에 붙는
//! 플러그인을 불러오지 않는다([`qt`] 가 `None`).
//!
//! 다른 스레드가 이 스레드에 일을 넘기는 길은 셋이다: 끝날 때까지 기다리는 [`run_sync`], 던져 놓고
//! 가는 [`post`], 정해진 시간만 기다리는 [`call`]. 이 스레드는 엔진 잠금을 잡지 않는다. 그래서 엔진
//! 잠금을 쥔 채로 [`run_sync`] 를 불러도 서로 물리지 않는다.

use std::ffi::{c_char, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, MapWindowPoints, SetWindowRgn, RGN_DIFF};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, GW_HWNDNEXT,
    GetParent, GetWindow, GetWindowRect,
    GetWindowLongPtrW, IsGUIThread, IsIconic, IsWindowVisible, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, GWLP_HWNDPARENT, GWL_STYLE, GW_CHILD, HWND_MESSAGE, HWND_TOP,
    MSG, PM_NOREMOVE, PM_REMOVE, QS_SENDMESSAGE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_CLOSE, WNDCLASSW, WS_CLIPSIBLINGS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetAncestor, IsChild, SetWindowsHookExW, GA_ROOT, WH_GETMESSAGE, WM_KEYDOWN, WM_NULL,
};

#[link(name = "user32")]
extern "system" {
    /// 그 창이 놓인 모니터의 배율(96 이 100%).
    fn GetDpiForWindow(hwnd: HWND) -> u32;
    fn GetKeyState(key: i32) -> i16;
}

#[link(name = "imm32")]
extern "system" {
    fn ImmGetContext(hwnd: HWND) -> *mut c_void;
    fn ImmReleaseContext(hwnd: HWND, context: *mut c_void) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

/// 주 창에 달아 둔 독(`QDockWidget *`). 독에서 누른 단축키를 가려낼 때 본다.
static KNOWN_DOCKS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// 독에서 누른 단축키를 받을 함수: 가상 키, Ctrl, Shift.
static ON_DOCK_KEY: OnceLock<Box<dyn Fn(u32, bool, bool) + Send + Sync>> = OnceLock::new();

/// 독에 초점이 있을 때 누른 프로그램 단축키(Ctrl+Z 따위)를 받을 함수를 정한다. 화면 스레드에서 불린다.
pub(crate) fn on_dock_key(f: impl Fn(u32, bool, bool) + Send + Sync + 'static) {
    let _ = ON_DOCK_KEY.set(Box::new(f));
}

/// 독에서 누른 키가 프로그램의 단축키인지 보고, 그렇다면 본 화면으로 넘긴다. 넘겼으면 true.
///
/// OBS 에서는 독이 주 창의 일부라 독을 누른 뒤에도 Ctrl+Z 같은 주 창의 단축키가 먹는다. 여기서는 본 화면이
/// 웹이라 키가 Qt 창에서 멈춘다. 그래서 독(붙은 것과 떠 있는 것)으로 온 키 가운데 단축키 꼴인 것만 골라
/// 넘긴다. 글자를 입력받는 칸에 초점이 있으면 넘기지 않는다: Qt 는 그런 칸에서만 그 창의 한글 입력기를
/// 켜 두므로, 입력기가 켜져 있는지로 알아본다.
unsafe fn dock_shortcut(msg: &MSG) -> bool {
    const VK_ESCAPE: u32 = 0x1B;
    const VK_DELETE: u32 = 0x2E;
    const VK_F2: u32 = 0x71;
    let Some(qt) = qt() else {
        return false;
    };
    let Some(send) = ON_DOCK_KEY.get() else {
        return false;
    };
    let key = msg.wParam as u32;
    let down = |vk: i32| GetKeyState(vk) < 0;
    let (ctrl, shift, alt) = (down(0x11), down(0x10), down(0x12));
    let letter = (0x30..=0x39).contains(&key) || (0x41..=0x5A).contains(&key);
    let shortcut = !alt && ((ctrl && letter) || (!ctrl && matches!(key, VK_ESCAPE | VK_DELETE | VK_F2)));
    if !shortcut {
        return false;
    }
    // 주 창이나 그 안의 창(붙은 독은 속에 브라우저가 있으면 제 창을 따로 갖는다), 떠 있는 독과 그 안의 창.
    let ours = msg.hwnd as usize == qt.hwnd || IsChild(qt.hwnd as HWND, msg.hwnd) != 0 || {
        let root = GetAncestor(msg.hwnd, GA_ROOT) as usize;
        let docks = KNOWN_DOCKS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        docks.into_iter().any(|dock| {
            (qt.api.dock_floating)(dock as *mut c_void) && (qt.api.widget_win_id)(dock as *mut c_void) == root
        })
    };
    if !ours {
        return false;
    }
    let ime = ImmGetContext(msg.hwnd);
    if !ime.is_null() {
        ImmReleaseContext(msg.hwnd, ime);
        return false;
    }
    send(key, ctrl, shift);
    true
}

static STREAMLABS_CLOSE: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);

/// 첫 WM_CLOSE는 직접 전달한다. r144가 정리를 끝내고 다시 게시하는 WM_CLOSE만
/// 메시지 큐에서 관찰한다. 기다리는 쪽은 엔진을 내리는 스레드다.
pub(crate) fn close_streamlabs() {
    let Some(qt) = qt() else { return };
    let (tx, rx) = mpsc::channel();
    *STREAMLABS_CLOSE.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    run_sync(|| unsafe { SendMessageW(qt.main_hwnd() as HWND, WM_CLOSE, 0, 0) });
    if rx.recv_timeout(Duration::from_secs(3)).is_err() {
        STREAMLABS_CLOSE.lock().unwrap_or_else(|e| e.into_inner()).take();
        log::warn!("Streamlabs 창 닫기 완료 신호가 오지 않았습니다.");
    }
}

/// 화면 스레드가 메시지를 꺼낼 때마다 불린다. 독에서 누른 단축키를 가로채 본 화면으로 넘긴다.
unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && wparam == PM_REMOVE as usize {
        let msg = &mut *(lparam as *mut MSG);
        if msg.message == WM_CLOSE && qt().is_some_and(|qt| qt.main_hwnd() == msg.hwnd as usize) {
            if let Some(tx) = STREAMLABS_CLOSE.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(());
            }
        }
        if msg.message == WM_KEYDOWN && dock_shortcut(msg) {
            // 넘긴 키는 Qt 로 보내지 않는다.
            msg.message = WM_NULL;
        }
    }
    CallNextHookEx(ptr::null_mut(), code, wparam, lparam)
}

type Job = Box<dyn FnOnce() + Send + 'static>;

const WM_JOB: u32 = WM_APP + 0x51;

struct Shared {
    hwnd: usize,
    thread: ThreadId,
    qt: Option<QtHost>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();
/// 스레드가 내려갔는지. 일을 넘기는 쪽과 내리는 쪽이 이 잠금으로 순서를 맞춘다.
static STOPPED: Mutex<bool> = Mutex::new(false);
static FINISHED: Mutex<Option<mpsc::Receiver<()>>> = Mutex::new(None);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 지금 화면 스레드 안인지.
pub(crate) fn on_thread() -> bool {
    SHARED.get().is_some_and(|s| s.thread == std::thread::current().id())
}

/// Qt 가 떠 있으면 그 손잡이.
pub(crate) fn qt() -> Option<&'static QtHost> {
    SHARED.get().and_then(|s| s.qt.as_ref())
}

/// Qt 화면에 붙는 플러그인을 불러올 수 있는지.
pub fn qt_ready() -> bool {
    qt().is_some()
}

fn try_post(job: Job) -> Result<(), Job> {
    let Some(shared) = SHARED.get() else {
        return Err(job);
    };
    let stopped = STOPPED.lock().unwrap_or_else(|e| e.into_inner());
    if *stopped {
        return Err(job);
    }
    let raw = Box::into_raw(Box::new(job));
    // SAFETY: 받는 쪽(wndproc)이 이 포인터를 한 번만 되찾는다. 보내지 못했으면 여기서 되찾는다.
    unsafe {
        if PostMessageW(shared.hwnd as HWND, WM_JOB, 0, raw as LPARAM) == 0 {
            return Err(*Box::from_raw(raw));
        }
    }
    Ok(())
}

/// 다른 스레드가 이 스레드의 창에 "보내고 답을 기다리는" 메시지를 지금 받아 준다. 줄에 선 메시지는 건드리지 않는다.
/// 창이 없는 스레드에서는 아무 일도 하지 않는다.
///
/// 화면 스레드의 창(독 자리)이 프로그램의 본 창 안에 붙어 있어서, 화면 스레드가 본 창에 메시지를 보내고
/// 답을 기다리는 일이 생긴다(누를 때의 활성화, 포커스 옮기기). 그때 본 창의 스레드가 화면 스레드나 엔진 잠금을
/// 기다리며 멈춰 있으면 서로 기다리다 굳는다. 그래서 본 창의 스레드는 기다리는 동안 이것을 부른다.
pub fn serve_sent_messages() {
    unsafe {
        if IsGUIThread(0) != 0 {
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE | (QS_SENDMESSAGE << 16));
        }
    }
}

/// 화면 스레드의 답을 기다린다. `limit` 이 없으면 끝까지 기다린다. 기다리는 동안 [`serve_sent_messages`] 를 돌린다.
fn wait<T>(rx: &mpsc::Receiver<T>, limit: Option<Duration>) -> Option<T> {
    if unsafe { IsGUIThread(0) } == 0 {
        return match limit {
            Some(limit) => rx.recv_timeout(limit).ok(),
            None => rx.recv().ok(),
        };
    }
    let start = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(2)) {
            Ok(value) => return Some(value),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if limit.is_some_and(|limit| start.elapsed() >= limit) {
            return None;
        }
        serve_sent_messages();
    }
}

/// 일을 화면 스레드에 던져 놓는다. 스레드가 없으면 그 자리에서 한다.
pub(crate) fn post(f: impl FnOnce() + Send + 'static) {
    if on_thread() {
        f();
        return;
    }
    if let Err(job) = try_post(Box::new(f)) {
        job();
    }
}

/// 일을 화면 스레드의 줄 끝에 세운다. 화면 스레드 안에서 불러도 그 자리에서 하지 않고 줄에 세운다.
/// 스레드가 없거나 이미 내려갔으면 일을 버리고 false 를 돌려준다.
///
/// Qt 객체를 만지는 일은 이것으로 넘긴다. [`post`] 는 스레드가 내려간 뒤에는 부른 스레드에서 일을 돌리는데,
/// Qt 객체는 제 스레드 밖에서 만지면 안 되기 때문이다.
pub(crate) fn defer(f: impl FnOnce() + Send + 'static) -> bool {
    try_post(Box::new(f)).is_ok()
}

/// 일을 화면 스레드에서 하고 끝날 때까지 기다린다. 이미 그 스레드면 그 자리에서 한다.
///
/// 넘기는 일이 화면 스레드에서 오래 걸리면(플러그인이 물음 창을 띄우고 기다리는 경우) 부른 쪽도 그동안
/// 멈춘다. 그런 일이 생길 수 있는 곳(단추 누르기)은 [`call`] 을 쓴다.
pub(crate) fn run_sync<R>(f: impl FnOnce() -> R) -> R {
    if on_thread() || SHARED.get().is_none() {
        return f();
    }
    let mut todo = Some(f);
    let mut result: Option<R> = None;
    let (tx, rx) = mpsc::sync_channel::<()>(1);
    {
        let todo_at = &mut todo as *mut Option<_> as usize;
        let result_at = &mut result as *mut Option<R> as usize;
        fn take<F: FnOnce() -> R, R>(todo: *mut Option<F>, result: *mut Option<R>) {
            // SAFETY: 부른 쪽이 끝 신호를 받을 때까지 스택에서 기다리므로 두 포인터가 살아 있다.
            unsafe {
                if let Some(f) = (*todo).take() {
                    *result = Some(f());
                }
            }
        }
        // 형을 지우려고 한 번 감싼다. `take` 는 `f` 의 형을 아는 채로 굳는다.
        fn erase<F: FnOnce() -> R, R>(_: &Option<F>, todo: usize, result: usize) -> impl FnOnce() {
            move || take::<F, R>(todo as *mut Option<F>, result as *mut Option<R>)
        }
        let run = erase(&todo, todo_at, result_at);
        let job: Box<dyn FnOnce() + '_> = Box::new(move || {
            let _ = catch_unwind(AssertUnwindSafe(run));
            let _ = tx.send(());
        });
        // SAFETY: 수명과 Send 를 지운다. 아래에서 일이 끝나거나 버려질 때까지 기다리므로, 빌린 것이
        // 살아 있는 동안에만 쓰인다. 두 스레드가 같은 것을 동시에 만지지도 않는다.
        let job: Job = unsafe { std::mem::transmute(job) };
        match try_post(job) {
            // 끝났거나, 스레드가 내려가며 일을 버렸다(그러면 보내는 쪽이 사라져 Err 가 온다).
            Ok(()) => drop(wait(&rx, None)),
            Err(job) => drop(job),
        }
    }
    match (result, todo) {
        (Some(result), _) => result,
        // 화면 스레드가 하지 못했다. 여기서 한다.
        (None, Some(f)) => f(),
        (None, None) => panic!("화면 스레드에 넘긴 일이 중간에 멈췄다"),
    }
}

/// 일을 화면 스레드에서 하되 `wait` 까지만 기다린다. 그 안에 끝나지 않으면 `None` 을 돌려주고,
/// 일은 화면 스레드에서 마저 돈다. 그래서 일이 쓰는 것은 일이 통째로 가져가야 한다.
pub(crate) fn call<R: Send + 'static>(wait: Duration, f: impl FnOnce() -> R + Send + 'static) -> Option<R> {
    if on_thread() || SHARED.get().is_none() {
        return Some(f());
    }
    let (tx, rx) = mpsc::sync_channel::<R>(1);
    let job: Job = Box::new(move || {
        if let Ok(value) = catch_unwind(AssertUnwindSafe(f)) {
            let _ = tx.send(value);
        }
    });
    match try_post(job) {
        Ok(()) => self::wait(&rx, Some(wait)),
        Err(job) => {
            job();
            rx.try_recv().ok()
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_JOB {
        // SAFETY: `try_post` 가 `Box::into_raw` 로 넘긴 포인터다.
        let job = *Box::from_raw(lparam as *mut Job);
        if catch_unwind(AssertUnwindSafe(job)).is_err() {
            log::error!("화면 스레드에서 돌던 일이 실패했다");
        }
        return 0;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// 화면 스레드를 띄운다. `dir` 은 실행 파일이 있는 폴더(Qt DLL 과 `platforms` 가 있는 곳)다.
/// libobs 를 켜기 전에 부른다. Qt 는 처음 Qt 를 만진 스레드를 주 스레드로 삼기 때문이다.
pub(crate) fn start(dir: &Path) {
    if SHARED.get().is_some() {
        return;
    }
    let dir = dir.to_path_buf();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Option<Shared>>(1);
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new().name("obs-ui".into()).spawn(move || unsafe {
        let class = wide("HookLiveUiTasks");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(ptr::null()),
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            ptr::null_mut(),
            wc.hInstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            log::warn!("화면 스레드의 창을 만들지 못했다: {}", std::io::Error::last_os_error());
            let _ = ready_tx.send(None);
            return;
        }
        let qt = match QtHost::create(&dir) {
            Ok(qt) => {
                log::info!("Qt 화면을 띄웠다. Qt 에 붙는 OBS 플러그인을 불러올 수 있다");
                Some(qt)
            }
            Err(why) => {
                log::warn!("Qt 화면을 띄우지 못했다: {why}. Qt 에 붙는 플러그인은 불러오지 않는다");
                None
            }
        };
        let exec = qt.as_ref().map(|q| q.api.core_exec);
        let _ = ready_tx.send(Some(Shared {
            hwnd: hwnd as usize,
            thread: std::thread::current().id(),
            qt,
        }));
        match exec {
            Some(exec) => {
                // 독에서 누른 단축키를 가려내려고 이 스레드의 메시지를 먼저 본다. 스레드와 함께 사라진다.
                SetWindowsHookExW(WH_GETMESSAGE, Some(key_hook), ptr::null_mut(), GetCurrentThreadId());
                exec();
            }
            None => {
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        // 이제부터 오는 일은 넘기는 쪽이 제자리에서 한다. 이미 줄에 선 일은 여기서 마저 한다.
        *STOPPED.lock().unwrap_or_else(|e| e.into_inner()) = true;
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, hwnd, WM_JOB, WM_JOB, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        }
        DestroyWindow(hwnd);
        let _ = done_tx.send(());
    });
    if let Err(e) = spawned {
        log::warn!("화면 스레드를 만들지 못했다: {e}");
        return;
    }
    if let Ok(Some(shared)) = ready_rx.recv() {
        let _ = SHARED.set(shared);
        *FINISHED.lock().unwrap_or_else(|e| e.into_inner()) = Some(done_rx);
    }
}

/// 화면 스레드를 내린다. libobs 가 플러그인을 내리기 전에 부른다: 그 뒤에는 플러그인이 만든 창의
/// 코드가 사라지므로, 그 창에 메시지가 가면 안 된다. Qt 객체는 지우지 않고 둔다(프로세스가 곧 끝난다).
pub(crate) fn stop() {
    let Some(shared) = SHARED.get() else {
        return;
    };
    let quit = shared.qt.as_ref().map(|q| q.api.core_quit);
    let asked = try_post(Box::new(move || unsafe {
        match quit {
            Some(quit) => quit(),
            None => PostQuitMessage(0),
        }
    }));
    if asked.is_err() {
        return;
    }
    let done = FINISHED.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(done) = done {
        if done.recv_timeout(Duration::from_secs(3)).is_err() {
            log::warn!("화면 스레드가 3초 안에 내려가지 않았다(플러그인 창이 닫히지 않았을 수 있다)");
        }
    }
}

// ── Qt ────────────────────────────────────────────────────────────────

/// `QString` 과 같은 모양(Qt 6): 자료 머리, 글자, 길이.
#[repr(C)]
pub(crate) struct QString {
    d: *mut c_void,
    ptr: *mut u16,
    size: isize,
}

impl QString {
    fn null() -> Self {
        Self {
            d: ptr::null_mut(),
            ptr: ptr::null_mut(),
            size: 0,
        }
    }
}

/// `QByteArray` 와 같은 모양(Qt 6).
#[repr(C)]
struct QByteArray {
    d: *mut c_void,
    ptr: *const c_char,
    size: isize,
}

type Obj = *mut c_void;

/// DLL 에서 찾아 둔 Qt 함수들. 이름은 MSVC 가 붙인 C++ 이름이다.
#[derive(Clone, Copy)]
struct Api {
    malloc: unsafe extern "C" fn(usize) -> *mut c_void,
    string_from_utf8: unsafe extern "C" fn(*mut QString, *const c_char, isize) -> *mut QString,
    string_drop: unsafe extern "C" fn(*mut QString),
    string_to_utf8: unsafe extern "C" fn(*const QString, *mut QByteArray) -> *mut QByteArray,
    bytes_drop: unsafe extern "C" fn(*mut QByteArray),
    core_set_attribute: unsafe extern "C" fn(i32, bool),
    core_exec: unsafe extern "C" fn() -> i32,
    core_quit: unsafe extern "C" fn(),
    translator_new: unsafe extern "C" fn(Obj, Obj) -> Obj,
    install_translator: unsafe extern "C" fn(Obj) -> bool,
    translate_addr: usize,
    is_empty_addr: usize,
    message_handler: Option<unsafe extern "C" fn(MessageHandler) -> *mut c_void>,
    action_new: unsafe extern "C" fn(Obj, *const QString, Obj) -> Obj,
    action_trigger: unsafe extern "C" fn(Obj),
    quit_on_last_window: unsafe extern "C" fn(bool),
    color_new: unsafe extern "C" fn(*mut c_void, i32, i32, i32, i32) -> *mut c_void,
    palette_new: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) -> *mut c_void,
    app_new: unsafe extern "C" fn(Obj, *mut i32, *mut *mut c_char, i32) -> Obj,
    app_set_style: unsafe extern "C" fn(*const QString) -> *mut c_void,
    app_set_palette: unsafe extern "C" fn(*const c_void, *const c_char),
    widget_set_palette: unsafe extern "C" fn(Obj, *const c_void),
    main_window_new: unsafe extern "C" fn(Obj, Obj, u32) -> Obj,
    main_add_dock: unsafe extern "C" fn(Obj, i32, Obj),
    dock_set_floating: unsafe extern "C" fn(Obj, bool),
    widget_set_title: unsafe extern "C" fn(Obj, *const QString),
    widget_title: unsafe extern "C" fn(Obj, *mut QString) -> *mut QString,
    widget_show: unsafe extern "C" fn(Obj),
    widget_hide: unsafe extern "C" fn(Obj),
    widget_raise: unsafe extern "C" fn(Obj),
    widget_activate: unsafe extern "C" fn(Obj),
    widget_visible: unsafe extern "C" fn(Obj) -> bool,
    widget_win_id: unsafe extern "C" fn(Obj) -> usize,
    /// `QObject::connectImpl`. 첫 인자는 돌려줄 `QMetaObject::Connection` 을 받을 자리다.
    connect: unsafe extern "C" fn(
        *mut *mut c_void,
        Obj,
        *mut *mut c_void,
        Obj,
        *mut *mut c_void,
        *mut Slot,
        i32,
        *const i32,
        *const c_void,
    ) -> *mut *mut c_void,
    connection_drop: unsafe extern "C" fn(*mut *mut c_void),
    action_set_text: unsafe extern "C" fn(Obj, *const QString),
    /// 신호 함수의 주소와 그 클래스의 메타 객체. 신호를 찾을 때 쓴다.
    action_triggered: usize,
    action_meta: usize,
    image_new: unsafe extern "C" fn(*mut c_void, *const u8, i32, i32, i32, *const c_void, *mut c_void) -> *mut c_void,
    image_drop: unsafe extern "C" fn(*mut c_void),
    pixmap_from_image: unsafe extern "C" fn(*mut c_void, *const c_void, i32) -> *mut c_void,
    pixmap_drop: unsafe extern "C" fn(*mut c_void),
    icon_new: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void,
    tray_new: unsafe extern "C" fn(Obj, Obj) -> Obj,
    tray_set_icon: unsafe extern "C" fn(Obj, *const c_void),
    tray_set_tip: unsafe extern "C" fn(Obj, *const QString),
    tray_set_menu: unsafe extern "C" fn(Obj, Obj),
    tray_set_visible: unsafe extern "C" fn(Obj, bool),
    tray_activated: usize,
    tray_meta: usize,
    menu_new: unsafe extern "C" fn(Obj, Obj) -> Obj,
    menu_separator: unsafe extern "C" fn(Obj) -> Obj,
    menu_about_to_show: usize,
    menu_meta: usize,
    widget_add_action: unsafe extern "C" fn(Obj, Obj),
    widget_handle: unsafe extern "C" fn(Obj) -> Obj,
    widget_hidden: unsafe extern "C" fn(Obj) -> bool,
    window_from_id: unsafe extern "C" fn(usize) -> Obj,
    window_set_parent: unsafe extern "C" fn(Obj, Obj),
    object_set_name: unsafe extern "C" fn(Obj, *const QString),
    dock_new: unsafe extern "C" fn(Obj, *const QString, Obj, u32) -> Obj,
    dock_set_widget: unsafe extern "C" fn(Obj, Obj),
    dock_floating: unsafe extern "C" fn(Obj) -> bool,
    main_set_nesting: unsafe extern "C" fn(Obj, bool),
    widget_new: unsafe extern "C" fn(Obj, Obj, u32) -> Obj,
    widget_set_min: unsafe extern "C" fn(Obj, i32, i32),
    main_set_central: unsafe extern "C" fn(Obj, Obj),
    main_save_state: unsafe extern "C" fn(Obj, *mut QByteArray, i32) -> *mut QByteArray,
    main_restore_state: unsafe extern "C" fn(Obj, *const QByteArray, i32) -> bool,
    main_restore_dock: unsafe extern "C" fn(Obj, Obj) -> bool,
    bytes_new: unsafe extern "C" fn(*mut QByteArray, *const c_char, isize) -> *mut QByteArray,
    object_name: unsafe extern "C" fn(Obj, *mut QString) -> *mut QString,
    free: unsafe extern "C" fn(*mut c_void),
    /// `QObject::destroyed`, `QObject::objectNameChanged` 신호와 `QObject` 의 메타 객체.
    object_destroyed: usize,
    object_name_changed: usize,
    object_meta: usize,
    dock_set_features: unsafe extern "C" fn(Obj, i32),
    dock_drop: unsafe extern "C" fn(Obj),
    main_set_corner: unsafe extern "C" fn(Obj, i32, i32),
    main_remove_dock: unsafe extern "C" fn(Obj, Obj),
    /// `QWidget::minimumSizeHint`. 클래스를 값으로 돌려주므로 둘째 인자가 돌려줄 자리다.
    widget_min_hint: unsafe extern "C" fn(Obj, *mut [i32; 2]) -> *mut [i32; 2],
    widget_min: unsafe extern "C" fn(Obj, *mut [i32; 2]) -> *mut [i32; 2],
    widget_size: unsafe extern "C" fn(Obj, *mut [i32; 2]) -> *mut [i32; 2],
    widget_resize: unsafe extern "C" fn(Obj, i32, i32),
    palette_drop: unsafe extern "C" fn(*mut c_void),
}

/// Qt 신호에 거는 "받는 쪽". 앞의 두 칸은 Qt 6 의 `QSlotObjectBase` 와 모양이 같다(참조 수, 함수).
/// Qt 는 이 객체를 스스로 지우지 않고 `run` 에 "지워라"(0)를 넘긴다.
#[repr(C)]
struct Slot {
    refs: i32,
    run: unsafe extern "C" fn(which: i32, this: *mut Slot, receiver: Obj, args: *mut *mut c_void, ret: *mut bool),
    /// 신호가 오면 부를 함수. 둘째 인자는 신호의 첫 인자(정수)이고, 읽지 않는 신호면 0 이다.
    f: fn(usize, i32),
    tag: usize,
    int_arg: bool,
}

unsafe extern "C" fn slot_run(which: i32, this: *mut Slot, _receiver: Obj, args: *mut *mut c_void, ret: *mut bool) {
    match which {
        // Destroy
        0 => drop(Box::from_raw(this)),
        // Call: args[0] 은 돌려줄 값의 자리, args[1] 부터 신호의 인자다.
        1 => {
            let slot = &*this;
            let mut value = 0;
            if slot.int_arg && !args.is_null() && !(*args.add(1)).is_null() {
                value = *(*args.add(1) as *const i32);
            }
            let (f, tag) = (slot.f, slot.tag);
            if catch_unwind(move || f(tag, value)).is_err() {
                log::error!("Qt 신호를 받던 일이 실패했다");
            }
        }
        // Compare: 함수 포인터로 건 연결이 아니라 같을 수 없다.
        2 => {
            if !ret.is_null() {
                *ret = false;
            }
        }
        _ => {}
    }
}

type MessageHandler = unsafe extern "C" fn(i32, *const c_void, *const QString);

unsafe fn library(dir: &Path, name: &str) -> Result<*mut c_void, String> {
    let mut module = GetModuleHandleW(wide(name).as_ptr());
    if module.is_null() {
        module = LoadLibraryW(wide(&dir.join(name).display().to_string()).as_ptr());
    }
    if module.is_null() {
        return Err(format!("{name} 을 열지 못했다"));
    }
    Ok(module)
}

unsafe fn find(module: *mut c_void, name: &'static [u8]) -> Result<usize, String> {
    debug_assert!(name.ends_with(b"\0"));
    match GetProcAddress(module, name.as_ptr()) {
        Some(f) => Ok(f as usize),
        None => Err(format!("Qt 함수 {} 를 찾지 못했다", String::from_utf8_lossy(&name[..name.len() - 1]))),
    }
}

impl Api {
    unsafe fn load(dir: &Path) -> Result<Self, String> {
        let core = library(dir, "Qt6Core.dll")?;
        let gui = library(dir, "Qt6Gui.dll")?;
        let widgets = library(dir, "Qt6Widgets.dll")?;
        let crt = library(dir, "ucrtbase.dll")?;
        macro_rules! f {
            ($module:expr, $name:literal) => {
                std::mem::transmute::<usize, _>(find($module, concat!($name, "\0").as_bytes())?)
            };
        }
        Ok(Self {
            malloc: f!(crt, "malloc"),
            string_from_utf8: f!(core, "?fromUtf8@QString@@SA?AV1@PEBD_J@Z"),
            string_drop: f!(core, "??1QString@@QEAA@XZ"),
            string_to_utf8: f!(core, "?toUtf8@QString@@QEGBA?AVQByteArray@@XZ"),
            bytes_drop: f!(core, "??1QByteArray@@QEAA@XZ"),
            core_set_attribute: f!(core, "?setAttribute@QCoreApplication@@SAXW4ApplicationAttribute@Qt@@_N@Z"),
            core_exec: f!(core, "?exec@QCoreApplication@@SAHXZ"),
            core_quit: f!(core, "?quit@QCoreApplication@@SAXXZ"),
            translator_new: f!(core, "??0QTranslator@@QEAA@PEAVQObject@@@Z"),
            install_translator: f!(core, "?installTranslator@QCoreApplication@@SA_NPEAVQTranslator@@@Z"),
            translate_addr: find(core, b"?translate@QTranslator@@UEBA?AVQString@@PEBD00H@Z\0")?,
            is_empty_addr: find(core, b"?isEmpty@QTranslator@@UEBA_NXZ\0")?,
            message_handler: GetProcAddress(
                core,
                b"?qInstallMessageHandler@@YAP6AXW4QtMsgType@@AEBVQMessageLogContext@@AEBVQString@@@ZP6AX012@Z@Z\0".as_ptr(),
            )
            .map(|f| std::mem::transmute(f)),
            action_new: f!(gui, "??0QAction@@QEAA@AEBVQString@@PEAVQObject@@@Z"),
            action_trigger: f!(gui, "?trigger@QAction@@QEAAXXZ"),
            quit_on_last_window: f!(gui, "?setQuitOnLastWindowClosed@QGuiApplication@@SAX_N@Z"),
            color_new: f!(gui, "??0QColor@@QEAA@HHHH@Z"),
            palette_new: f!(gui, "??0QPalette@@QEAA@AEBVQColor@@0@Z"),
            app_new: f!(widgets, "??0QApplication@@QEAA@AEAHPEAPEADH@Z"),
            app_set_style: f!(widgets, "?setStyle@QApplication@@SAPEAVQStyle@@AEBVQString@@@Z"),
            app_set_palette: f!(widgets, "?setPalette@QApplication@@SAXAEBVQPalette@@PEBD@Z"),
            widget_set_palette: f!(widgets, "?setPalette@QWidget@@QEAAXAEBVQPalette@@@Z"),
            main_window_new: f!(widgets, "??0QMainWindow@@QEAA@PEAVQWidget@@V?$QFlags@W4WindowType@Qt@@@@@Z"),
            main_add_dock: f!(widgets, "?addDockWidget@QMainWindow@@QEAAXW4DockWidgetArea@Qt@@PEAVQDockWidget@@@Z"),
            dock_set_floating: f!(widgets, "?setFloating@QDockWidget@@QEAAX_N@Z"),
            widget_set_title: f!(widgets, "?setWindowTitle@QWidget@@QEAAXAEBVQString@@@Z"),
            widget_title: f!(widgets, "?windowTitle@QWidget@@QEBA?AVQString@@XZ"),
            widget_show: f!(widgets, "?show@QWidget@@QEAAXXZ"),
            widget_hide: f!(widgets, "?hide@QWidget@@QEAAXXZ"),
            widget_raise: f!(widgets, "?raise@QWidget@@QEAAXXZ"),
            widget_activate: f!(widgets, "?activateWindow@QWidget@@QEAAXXZ"),
            widget_visible: f!(widgets, "?isVisible@QWidget@@QEBA_NXZ"),
            widget_win_id: f!(widgets, "?winId@QWidget@@QEBA_KXZ"),
            connect: f!(
                core,
                "?connectImpl@QObject@@CA?AVConnection@QMetaObject@@PEBV1@PEAPEAX01PEAVQSlotObjectBase@QtPrivate@@W4ConnectionType@Qt@@PEBHPEBU3@@Z"
            ),
            connection_drop: f!(core, "??1Connection@QMetaObject@@QEAA@XZ"),
            action_set_text: f!(gui, "?setText@QAction@@QEAAXAEBVQString@@@Z"),
            action_triggered: find(gui, b"?triggered@QAction@@QEAAX_N@Z\0")?,
            action_meta: find(gui, b"?staticMetaObject@QAction@@2UQMetaObject@@B\0")?,
            image_new: f!(gui, "??0QImage@@QEAA@PEBEHHW4Format@0@P6AXPEAX@Z2@Z"),
            image_drop: f!(gui, "??1QImage@@UEAA@XZ"),
            pixmap_from_image: f!(gui, "?fromImage@QPixmap@@SA?AV1@AEBVQImage@@V?$QFlags@W4ImageConversionFlag@Qt@@@@@Z"),
            pixmap_drop: f!(gui, "??1QPixmap@@UEAA@XZ"),
            icon_new: f!(gui, "??0QIcon@@QEAA@AEBVQPixmap@@@Z"),
            tray_new: f!(widgets, "??0QSystemTrayIcon@@QEAA@PEAVQObject@@@Z"),
            tray_set_icon: f!(widgets, "?setIcon@QSystemTrayIcon@@QEAAXAEBVQIcon@@@Z"),
            tray_set_tip: f!(widgets, "?setToolTip@QSystemTrayIcon@@QEAAXAEBVQString@@@Z"),
            tray_set_menu: f!(widgets, "?setContextMenu@QSystemTrayIcon@@QEAAXPEAVQMenu@@@Z"),
            tray_set_visible: f!(widgets, "?setVisible@QSystemTrayIcon@@QEAAX_N@Z"),
            tray_activated: find(widgets, b"?activated@QSystemTrayIcon@@QEAAXW4ActivationReason@1@@Z\0")?,
            tray_meta: find(widgets, b"?staticMetaObject@QSystemTrayIcon@@2UQMetaObject@@B\0")?,
            menu_new: f!(widgets, "??0QMenu@@QEAA@PEAVQWidget@@@Z"),
            menu_separator: f!(widgets, "?addSeparator@QMenu@@QEAAPEAVQAction@@XZ"),
            menu_about_to_show: find(widgets, b"?aboutToShow@QMenu@@QEAAXXZ\0")?,
            menu_meta: find(widgets, b"?staticMetaObject@QMenu@@2UQMetaObject@@B\0")?,
            widget_add_action: f!(widgets, "?addAction@QWidget@@QEAAXPEAVQAction@@@Z"),
            widget_handle: f!(widgets, "?windowHandle@QWidget@@QEBAPEAVQWindow@@XZ"),
            widget_hidden: f!(widgets, "?isHidden@QWidget@@QEBA_NXZ"),
            window_from_id: f!(gui, "?fromWinId@QWindow@@SAPEAV1@_K@Z"),
            window_set_parent: f!(gui, "?setParent@QWindow@@QEAAXPEAV1@@Z"),
            object_set_name: f!(core, "?setObjectName@QObject@@QEAAXAEBVQString@@@Z"),
            dock_new: f!(widgets, "??0QDockWidget@@QEAA@AEBVQString@@PEAVQWidget@@V?$QFlags@W4WindowType@Qt@@@@@Z"),
            dock_set_widget: f!(widgets, "?setWidget@QDockWidget@@QEAAXPEAVQWidget@@@Z"),
            dock_floating: f!(widgets, "?isFloating@QDockWidget@@QEBA_NXZ"),
            main_set_nesting: f!(widgets, "?setDockNestingEnabled@QMainWindow@@QEAAX_N@Z"),
            widget_new: f!(widgets, "??0QWidget@@QEAA@PEAV0@V?$QFlags@W4WindowType@Qt@@@@@Z"),
            widget_set_min: f!(widgets, "?setMinimumSize@QWidget@@QEAAXHH@Z"),
            main_set_central: f!(widgets, "?setCentralWidget@QMainWindow@@QEAAXPEAVQWidget@@@Z"),
            main_save_state: f!(widgets, "?saveState@QMainWindow@@QEBA?AVQByteArray@@H@Z"),
            main_restore_state: f!(widgets, "?restoreState@QMainWindow@@QEAA_NAEBVQByteArray@@H@Z"),
            main_restore_dock: f!(widgets, "?restoreDockWidget@QMainWindow@@QEAA_NPEAVQDockWidget@@@Z"),
            bytes_new: f!(core, "??0QByteArray@@QEAA@PEBD_J@Z"),
            object_name: f!(core, "?objectName@QObject@@QEBA?AVQString@@XZ"),
            free: f!(crt, "free"),
            object_destroyed: find(core, b"?destroyed@QObject@@QEAAXPEAV1@@Z\0")?,
            object_name_changed: find(core, b"?objectNameChanged@QObject@@QEAAXAEBVQString@@UQPrivateSignal@1@@Z\0")?,
            object_meta: find(core, b"?staticMetaObject@QObject@@2UQMetaObject@@B\0")?,
            dock_set_features: f!(
                widgets,
                "?setFeatures@QDockWidget@@QEAAXV?$QFlags@W4DockWidgetFeature@QDockWidget@@@@@Z"
            ),
            dock_drop: f!(widgets, "??1QDockWidget@@UEAA@XZ"),
            main_set_corner: f!(widgets, "?setCorner@QMainWindow@@QEAAXW4Corner@Qt@@W4DockWidgetArea@3@@Z"),
            main_remove_dock: f!(widgets, "?removeDockWidget@QMainWindow@@QEAAXPEAVQDockWidget@@@Z"),
            widget_min_hint: f!(widgets, "?minimumSizeHint@QWidget@@UEBA?AVQSize@@XZ"),
            widget_min: f!(widgets, "?minimumSize@QWidget@@QEBA?AVQSize@@XZ"),
            widget_size: f!(widgets, "?size@QWidget@@QEBA?AVQSize@@XZ"),
            widget_resize: f!(widgets, "?resize@QWidget@@QEAAXHH@Z"),
            palette_drop: f!(gui, "??1QPalette@@QEAA@XZ"),
        })
    }
}

/// Qt 가 컴파일될 때의 판 번호(6.8.3). `QApplication` 을 만들 때 넘긴다.
const QT_VERSION: i32 = 0x06_08_03;
/// `Qt::AA_PluginApplication`: Qt 가 프로세스 전체 설정(DPI 방식 등)을 건드리지 않게 한다.
const AA_PLUGIN_APPLICATION: i32 = 5;
/// 주 창을 프로그램의 본 창 안에 넣었는지.
static EMBEDDED: AtomicBool = AtomicBool::new(false);

/// `lparam` 창의 바로 아래 자식 창에 "위에 겹친 형제 창 자리는 그리지 않는다"(WS_CLIPSIBLINGS)를 켠다.
unsafe extern "system" fn clip_sibling(hwnd: HWND, lparam: LPARAM) -> i32 {
    if GetParent(hwnd) == lparam as HWND {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if style & WS_CLIPSIBLINGS as isize == 0 {
            SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_CLIPSIBLINGS as isize);
            // 바꾼 모양을 창이 다시 읽게 한다.
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            SetWindowPos(hwnd, ptr::null_mut(), 0, 0, 0, 0, keep);
        }
    }
    1
}
/// `Qt::FramelessWindowHint`: 테두리와 제목 줄이 없는 창.
const FRAMELESS: u32 = 0x800;
/// `Qt::DockWidgetArea`: 독이 붙는 변.
const DOCK_LEFT: i32 = 1;
const DOCK_RIGHT: i32 = 2;
const DOCK_TOP: i32 = 4;
const DOCK_BOTTOM: i32 = 8;
/// 풀려 있는 독이 할 수 있는 것: 닫기(1), 옮기기(2), 떼기(4). OBS 가 쓰는 값과 같다.
const DOCK_FEATURES: i32 = 1 | 2 | 4;
/// 본 창이 숨어 있어서 같이 감춰 둔 떠 있는 독과 그 창 손잡이.
static TUCKED: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
/// 독 자리를 본 창에 넣지 못했다는 경고를 이미 남겼는지(자리를 자주 맞추므로 한 번만 남긴다).
static EMBED_WARNED: AtomicBool = AtomicBool::new(false);
/// 독 배치를 적을 때 붙이는 판 번호. 배치를 적는 방식을 바꾸면 올린다(예전 것은 버려진다).
const DOCK_STATE_VERSION: i32 = 1;
/// 가운데 빈 칸(본 화면이 보이는 자리)의 가장 작은 크기. 독을 아무리 넓혀도 이만큼은 남는다.
const CENTRAL_MIN: (i32, i32) = (760, 460);
/// 본 창에 막 붙인 독: (독, 원래의 최소 크기, 남은 틱). 떠 있을 때의 크기를 지키려고 최소 크기를 잠깐
/// 올려 둔 것이다. 틱이 다 지나면 원래대로 돌린다(그 뒤로는 사용자가 줄일 수 있다).
static PINNED: Mutex<Vec<(usize, (i32, i32), u8)>> = Mutex::new(Vec::new());
/// 한 번도 띄운 적 없는 독과, Qt 가 처음 잡아 준 자리. 처음 띄울 때 그 자리 그대로면 본 창 가운데로 옮긴다.
static FRESH: Mutex<Vec<(usize, (i32, i32))>> = Mutex::new(Vec::new());
/// 마지막으로 도려낸 모양: 주 창 크기와 테두리 폭.
static HOLE: Mutex<Option<(i32, i32, (i32, i32, i32, i32))>> = Mutex::new(None);
/// `QImage::Format_RGBA8888`
const FORMAT_RGBA8888: i32 = 17;

/// 떠 있는 Qt. 화면 스레드에서만 만진다.
pub(crate) struct QtHost {
    api: Api,
    main: usize,
    hwnd: usize,
    /// 주 창 가운데의 빈 위젯의 창 손잡이. 독은 이 둘레(네 변)에 붙는다.
    central: usize,
}

// SAFETY: 안의 포인터는 화면 스레드에서만 쓴다. 다른 스레드는 손잡이를 들고만 있다.
unsafe impl Send for QtHost {}
unsafe impl Sync for QtHost {}

static mut ARGC: i32 = 1;
static mut ARGV: [*mut c_char; 2] = [ptr::null_mut(), ptr::null_mut()];

unsafe extern "C" fn qt_message(kind: i32, _context: *const c_void, text: *const QString) {
    let Some(qt) = qt() else {
        return;
    };
    let line = qt.read(text);
    // 화면 스레드를 내린 뒤에는 Qt 가 남은 객체를 다른 스레드에서 치우며 타이머 경고를 낸다.
    // 프로세스가 끝나는 길이라 문제가 아니므로 경고로 올리지 않는다.
    let stopped = *STOPPED.lock().unwrap_or_else(|e| e.into_inner());
    match kind {
        // QtDebugMsg, QtInfoMsg
        0 | 4 => log::debug!("Qt: {line}"),
        _ if stopped => log::debug!("Qt(종료 중): {line}"),
        1 => log::warn!("Qt: {line}"),
        _ => log::error!("Qt: {line}"),
    }
}

/// 번역기가 불릴 때: Qt 가 창의 글자를 바꿔 달라고 묻는다. OBS 는 플러그인이 맡긴 번역 함수와
/// 제 번역 표에서 찾아 준다. 못 찾으면 빈 글자열을 돌려주고, 그러면 Qt 가 원래 글자를 쓴다.
unsafe extern "C" fn translate(
    _this: Obj,
    out: *mut QString,
    _context: *const c_char,
    source: *const c_char,
    _disambiguation: *const c_char,
    _n: i32,
) -> *mut QString {
    ptr::write(out, QString::null());
    if source.is_null() {
        return out;
    }
    let found = crate::frontend::translate_ui(source);
    if !found.is_null() {
        if let Some(qt) = qt() {
            (qt.api.string_from_utf8)(out, found, CStr::from_ptr(found).to_bytes().len() as isize);
        }
    }
    out
}

unsafe extern "C" fn translator_not_empty(_this: Obj) -> bool {
    false
}

impl QtHost {
    unsafe fn create(dir: &Path) -> Result<Self, String> {
        // 이 파일이 없으면 Qt 가 "플랫폼 플러그인이 없다"며 프로그램을 통째로 끝낸다.
        if !dir.join("platforms").join("qwindows.dll").is_file() {
            return Err("platforms\\qwindows.dll 이 없다".into());
        }
        let api = Api::load(dir)?;
        if let Some(install) = api.message_handler {
            install(qt_message);
        }
        (api.core_set_attribute)(AA_PLUGIN_APPLICATION, true);
        // 프로그램 이름 한 칸. Qt 가 끝까지 들고 있으므로 지우지 않는다.
        let name = Box::leak(Box::new(*b"HooK Live\0"));
        let argv = ptr::addr_of_mut!(ARGV);
        (*argv)[0] = name.as_mut_ptr() as *mut c_char;
        let app = (api.malloc)(64);
        ptr::write_bytes(app as *mut u8, 0, 64);
        (api.app_new)(app, ptr::addr_of_mut!(ARGC), argv as *mut *mut c_char, QT_VERSION);
        // 플러그인 창 하나를 닫았다고 Qt 가 스스로 끝나면 안 된다.
        (api.quit_on_last_window)(false);

        let mut host = Self { api, main: 0, hwnd: 0, central: 0 };
        // OBS 처럼 어두운 화면으로 맞춘다. 플러그인은 "어두운 테마인가"를 물어 색을 고른다.
        let style = host.string("Fusion");
        (api.app_set_style)(&style);
        host.drop_string(style);
        host.set_theme(true);

        host.install_translator();

        let main = (api.malloc)(256);
        ptr::write_bytes(main as *mut u8, 0, 256);
        // 테두리 없는 창으로 만든다. 독을 붙일 때 이 창을 프로그램의 본 창 안에 넣기 때문이다([`QtHost::embed_main`]).
        (api.main_window_new)(main, ptr::null_mut(), FRAMELESS);
        let title = host.string("HooK Live");
        (api.widget_set_title)(main, &title);
        host.drop_string(title);
        // OBS 처럼 독을 위아래·좌우로 나누어 놓을 수 있게 한다.
        (api.main_set_nesting)(main, true);
        host.main = main as usize;
        // 가운데에 빈 위젯을 둔다. OBS 에서 미리보기가 있는 자리이고, 여기서는 본 화면(웹)이 비쳐 보일 자리다.
        // 이것이 있어야 독이 창의 네 변에 나뉘어 붙는다(없으면 독이 창을 다 차지한다).
        let central = (api.malloc)(128);
        ptr::write_bytes(central as *mut u8, 0, 128);
        (api.widget_new)(central, ptr::null_mut(), 0);
        (api.widget_set_min)(central, CENTRAL_MIN.0, CENTRAL_MIN.1);
        (api.main_set_central)(main, central);
        // 보이지는 않지만 창 손잡이는 만들어 둔다. 플러그인이 그 손잡이를 물어 온다.
        host.hwnd = (api.widget_win_id)(main);
        // 빈 칸의 자리를 실제 화소로 읽으려고 이것도 창으로 만든다.
        host.central = (api.widget_win_id)(central);
        Ok(host)
    }

    /// `QTranslator` 를 하나 만들고, 그 가상 함수표를 베껴 `translate` 와 `isEmpty` 칸만 바꿔 끼운다.
    /// 칸 번호는 DLL 이 내보내는 함수 주소와 견주어 찾는다. 찾지 못하면 번역기를 달지 않는다.
    unsafe fn install_translator(&self) {
        let object = (self.api.malloc)(64);
        ptr::write_bytes(object as *mut u8, 0, 64);
        (self.api.translator_new)(object, ptr::null_mut());
        let table = *(object as *const *const usize);
        let slot = |addr: usize| (0..24).find(|i| *table.add(*i) == addr);
        let (Some(translate_at), Some(empty_at)) = (slot(self.api.translate_addr), slot(self.api.is_empty_addr)) else {
            log::warn!("Qt 번역기의 함수 칸을 찾지 못했다. 플러그인 창의 글자가 번역되지 않는다");
            return;
        };
        if empty_at != translate_at + 1 || translate_at < 11 {
            log::warn!("Qt 번역기의 함수 칸이 예상과 다르다({translate_at}, {empty_at})");
            return;
        }
        // 표 앞의 한 칸(형 정보)까지 베낀다.
        let len = empty_at + 2;
        let copy: &'static mut [usize] = Box::leak(vec![0usize; len].into_boxed_slice());
        ptr::copy_nonoverlapping(table.sub(1), copy.as_mut_ptr(), len);
        copy[translate_at + 1] = translate as *const () as usize;
        copy[empty_at + 1] = translator_not_empty as *const () as usize;
        *(object as *mut *const usize) = copy.as_ptr().add(1);
        (self.api.install_translator)(object);
    }

    /// Qt 창(독, 플러그인 창)의 색을 어두운 쪽이나 밝은 쪽으로 맞춘다. 프로그램의 화면 색을 따라간다.
    pub(crate) unsafe fn set_theme(&self, dark: bool) {
        let (button, window) = if dark { ((58, 60, 68), (30, 31, 36)) } else { ((232, 234, 239), (247, 248, 250)) };
        let mut button_color = [0u8; 16];
        let mut window_color = [0u8; 16];
        (self.api.color_new)(button_color.as_mut_ptr() as *mut c_void, button.0, button.1, button.2, 255);
        (self.api.color_new)(window_color.as_mut_ptr() as *mut c_void, window.0, window.1, window.2, 255);
        // Qt 는 넘긴 색 묶음을 베껴 간다. 그래서 여기서 만든 것은 바로 지운다.
        let mut palette = [0u64; 8];
        let palette = palette.as_mut_ptr() as *mut c_void;
        (self.api.palette_new)(palette, button_color.as_ptr() as *const c_void, window_color.as_ptr() as *const c_void);
        (self.api.app_set_palette)(palette, ptr::null());
        // 이미 떠 있는 창은 프로그램 색이 바뀌어도 따라오지 않았다(실제로 확인: 밝은 색으로 바꿔도 독이 어두운
        // 채였다). 주 창과 독에는 직접 넣어 준다. 그 안의 위젯은 물려받는다.
        if self.main != 0 {
            let docks = KNOWN_DOCKS.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for widget in std::iter::once(self.main).chain(docks) {
                (self.api.widget_set_palette)(widget as *mut c_void, palette);
            }
        }
        (self.api.palette_drop)(palette);
    }

    unsafe fn string(&self, text: &str) -> QString {
        let mut out = QString::null();
        (self.api.string_from_utf8)(&mut out, text.as_ptr() as *const c_char, text.len() as isize);
        out
    }

    unsafe fn drop_string(&self, mut text: QString) {
        (self.api.string_drop)(&mut text);
    }

    unsafe fn read(&self, text: *const QString) -> String {
        if text.is_null() {
            return String::new();
        }
        let mut bytes = QByteArray {
            d: ptr::null_mut(),
            ptr: ptr::null(),
            size: 0,
        };
        (self.api.string_to_utf8)(text, &mut bytes);
        let out = if bytes.ptr.is_null() || bytes.size <= 0 {
            String::new()
        } else {
            String::from_utf8_lossy(std::slice::from_raw_parts(bytes.ptr as *const u8, bytes.size as usize)).into_owned()
        };
        (self.api.bytes_drop)(&mut bytes);
        out
    }

    /// 보이지 않는 주 창(`QMainWindow *`). 플러그인이 제 창의 부모로 쓴다.
    pub(crate) fn main_window(&self) -> *mut c_void {
        self.main as *mut c_void
    }

    /// 주 창의 윈도우 손잡이.
    pub(crate) fn main_hwnd(&self) -> usize {
        self.hwnd
    }

    /// 도구 메뉴 항목 하나(`QAction *`). 플러그인이 "눌렸을 때 할 일"을 여기에 건다.
    pub(crate) unsafe fn new_action(&self, text: &str) -> *mut c_void {
        let object = (self.api.malloc)(64);
        ptr::write_bytes(object as *mut u8, 0, 64);
        let text = self.string(text);
        (self.api.action_new)(object, &text, self.main_window());
        self.drop_string(text);
        object
    }

    pub(crate) unsafe fn trigger(&self, action: *mut c_void) {
        (self.api.action_trigger)(action);
    }

    /// Qt 신호를 Rust 함수에 건다. `signal` 은 신호 함수의 주소, `meta` 는 그 신호를 선언한 클래스의
    /// 메타 객체다. `int_arg` 면 신호의 첫 인자(정수)를 `f` 의 둘째 인자로 넘긴다.
    unsafe fn connect(&self, sender: Obj, signal: usize, meta: usize, int_arg: bool, tag: usize, f: fn(usize, i32)) -> bool {
        let slot = Box::into_raw(Box::new(Slot {
            refs: 1,
            run: slot_run,
            f,
            tag,
            int_arg,
        }));
        // 멤버 함수 포인터가 든 자리. 여러 클래스를 물려받은 클래스(QMenu)는 두 칸(주소, 보정값)이다.
        let mut member = [signal, 0usize];
        let mut connection: *mut c_void = ptr::null_mut();
        // 받는 객체를 보내는 객체로 둔다. 그러면 보내는 객체가 사라질 때 연결도 사라진다.
        (self.api.connect)(
            &mut connection,
            sender,
            member.as_mut_ptr() as *mut *mut c_void,
            sender,
            ptr::null_mut(),
            slot,
            0,
            ptr::null(),
            meta as *const c_void,
        );
        // 실패하면 Qt 가 `slot` 을 지운다(`slot_run` 에 0 을 넘긴다).
        let made = !connection.is_null();
        (self.api.connection_drop)(&mut connection);
        made
    }

    /// 알림 영역 아이콘(`QSystemTrayIcon *`)을 만든다. 아직 보이지는 않는다. `rgba` 는 한 점에 4바이트.
    /// 아이콘을 누르면 `on_click(0, 누른 방식)` 이 불린다(방식은 Qt 의 `ActivationReason`).
    pub(crate) unsafe fn new_tray(&self, rgba: &[u8], width: u32, height: u32, tip: &str, on_click: fn(usize, i32)) -> Obj {
        let tray = (self.api.malloc)(64);
        ptr::write_bytes(tray as *mut u8, 0, 64);
        (self.api.tray_new)(tray, self.main_window());
        if width > 0 && height > 0 && rgba.len() >= (width * height * 4) as usize {
            // QImage 는 넘긴 점들을 빌려 쓰기만 한다. QPixmap 으로 옮길 때 베껴 가므로 그 뒤에는 필요 없다.
            let mut image = [0u64; 8];
            let mut pixmap = [0u64; 8];
            let image = image.as_mut_ptr() as *mut c_void;
            let pixmap = pixmap.as_mut_ptr() as *mut c_void;
            (self.api.image_new)(image, rgba.as_ptr(), width as i32, height as i32, FORMAT_RGBA8888, ptr::null(), ptr::null_mut());
            (self.api.pixmap_from_image)(pixmap, image, 0);
            // QIcon 은 지우지 않고 둔다(작고, 트레이가 끝까지 쓴다).
            let icon = (self.api.malloc)(16);
            ptr::write_bytes(icon as *mut u8, 0, 16);
            (self.api.icon_new)(icon, pixmap);
            (self.api.tray_set_icon)(tray, icon);
            (self.api.pixmap_drop)(pixmap);
            (self.api.image_drop)(image);
        }
        let tip = self.string(tip);
        (self.api.tray_set_tip)(tray, &tip);
        self.drop_string(tip);
        if !self.connect(tray, self.api.tray_activated, self.api.tray_meta, true, 0, on_click) {
            log::warn!("알림 영역 아이콘의 누름 신호를 걸지 못했다");
        }
        tray
    }

    /// 알림 영역 아이콘을 오른쪽 단추로 누르면 뜨는 차림표를 만든다. 항목을 누르면 `on_pick(번호, 0)`,
    /// 차림표가 뜨기 직전에 `on_open(0, 0)` 이 불린다. 돌려주는 것은 항목들(`QAction *`)이다.
    pub(crate) unsafe fn tray_menu(
        &self,
        tray: Obj,
        labels: &[Option<&str>],
        on_pick: fn(usize, i32),
        on_open: fn(usize, i32),
    ) -> Vec<Obj> {
        let menu = (self.api.malloc)(256);
        ptr::write_bytes(menu as *mut u8, 0, 256);
        (self.api.menu_new)(menu, self.main_window());
        let mut actions = Vec::new();
        for label in labels {
            let Some(label) = label else {
                (self.api.menu_separator)(menu);
                continue;
            };
            let action = (self.api.malloc)(64);
            ptr::write_bytes(action as *mut u8, 0, 64);
            let text = self.string(label);
            (self.api.action_new)(action, &text, menu);
            self.drop_string(text);
            (self.api.widget_add_action)(menu, action);
            self.connect(action, self.api.action_triggered, self.api.action_meta, false, actions.len(), on_pick);
            actions.push(action);
        }
        self.connect(menu, self.api.menu_about_to_show, self.api.menu_meta, false, 0, on_open);
        (self.api.tray_set_menu)(tray, menu);
        actions
    }

    pub(crate) unsafe fn set_action_text(&self, action: Obj, text: &str) {
        let text = self.string(text);
        (self.api.action_set_text)(action, &text);
        self.drop_string(text);
    }

    pub(crate) unsafe fn tray_show(&self, tray: Obj, on: bool) {
        (self.api.tray_set_visible)(tray, on);
    }

    /// Streamlabs는 OBS의 기존 송출 버튼을 숨기고 같은 레이아웃에 자체 버튼을 넣는다.
    /// 이 위젯은 해당 모듈이 있을 때만 Qt 스레드에서 만든다.
    pub(crate) unsafe fn streamlabs_controls(&self, on_toggle: fn(usize, i32)) -> Result<Obj, String> {
        let widgets = GetModuleHandleW(wide("Qt6Widgets.dll").as_ptr());
        if widgets.is_null() {
            return Err("Qt6Widgets가 필요합니다.".into());
        }
        type New = unsafe extern "C" fn(Obj, Obj) -> Obj;
        let layout_new: New = std::mem::transmute(find(widgets, b"??0QVBoxLayout@@QEAA@PEAVQWidget@@@Z\0")?);
        let button_new: unsafe extern "C" fn(Obj, *const QString, Obj) -> Obj =
            std::mem::transmute(find(widgets, b"??0QPushButton@@QEAA@AEBVQString@@PEAVQWidget@@@Z\0")?);
        let clicked = find(widgets, b"?clicked@QAbstractButton@@QEAAX_N@Z\0")?;
        let meta = find(widgets, b"?staticMetaObject@QAbstractButton@@2UQMetaObject@@B\0")?;
        let alloc = || {
            let object = (self.api.malloc)(256);
            ptr::write_bytes(object as *mut u8, 0, 256);
            object
        };
        let panel = alloc();
        (self.api.widget_new)(panel, self.main_window(), 0);
        self.set_name(panel, "hookStreamlabsControls");
        let layout = alloc();
        layout_new(layout, panel);
        self.set_name(layout, "buttonsVLayout");
        let button = alloc();
        let label = self.string("Streamlabs 송출 설정");
        button_new(button, &label, panel);
        self.drop_string(label);
        self.set_name(button, "streamButton");
        (self.api.widget_hide)(button);
        if !self.connect(button, clicked, meta, false, 0, on_toggle) {
            return Err("Streamlabs 송출 버튼을 연결할 수 없습니다.".into());
        }
        Ok(panel)
    }

    /// r144가 controlsDock에 추가한 설정 버튼만 누른다. 원래의 streamButton은
    /// 송출 자체를 토글하므로 대체 버튼으로 사용하지 않는다.
    pub(crate) unsafe fn open_streamlabs(&self, dock: Obj) -> Result<(), String> {
        let widgets = GetModuleHandleW(wide("Qt6Widgets.dll").as_ptr());
        let core = GetModuleHandleW(wide("Qt6Core.dll").as_ptr());
        if widgets.is_null() || core.is_null() {
            return Err("Qt 화면을 불러오지 못했습니다.".into());
        }
        // QObject::children()은 Qt 6 QList의 내부 자료를 참조로 돌려준다.
        #[repr(C)]
        struct Children { _data: Obj, items: *const Obj, len: isize }
        let children: unsafe extern "C" fn(Obj) -> *const Children =
            std::mem::transmute(find(core, b"?children@QObject@@QEBAAEBV?$QList@PEAVQObject@@@@XZ\0")?);
        let inherits: unsafe extern "C" fn(Obj, *const c_char) -> bool =
            std::mem::transmute(find(core, b"?inherits@QObject@@QEBA_NPEBD@Z\0")?);
        let enabled: unsafe extern "C" fn(Obj) -> bool =
            std::mem::transmute(find(widgets, b"?isEnabled@QWidget@@QEBA_NXZ\0")?);
        let click: unsafe extern "C" fn(Obj) =
            std::mem::transmute(find(widgets, b"?click@QAbstractButton@@QEAAXXZ\0")?);
        let missing = "Streamlabs 설정 버튼을 준비 중입니다. 잠시 후 다시 시도하세요.";
        let members = |parent| -> Result<Vec<Obj>, &str> {
            let list = children(parent).as_ref().ok_or(missing)?;
            if !(1..=64).contains(&list.len) || list.items.is_null() { return Err(missing); }
            Ok(std::slice::from_raw_parts(list.items, list.len as usize)
                .iter().copied().filter(|obj| !obj.is_null()).collect())
        };
        let panel = members(dock)?.into_iter()
            .find(|&obj| self.name(obj) == "hookStreamlabsControls").ok_or(missing)?;
        let mut buttons = members(panel)?.into_iter()
            .filter(|&obj| inherits(obj, c"QPushButton".as_ptr())
                && self.name(obj) != "streamButton");
        let button = buttons.next().ok_or(missing)?;
        if buttons.next().is_some() || !enabled(button) { return Err(missing.into()); }
        click(button);
        Ok(())
    }

    /// 플러그인이 독에 넣어 달라고 준 위젯을 독(`QDockWidget`)에 담아 주 창에 단다. OBS 가 하는 것과 같다.
    /// 돌려주는 것은 그 독이다(아직 보이지는 않는다).
    pub(crate) unsafe fn wrap_dock(&self, widget: *mut c_void, id: &str, title: &str) -> *mut c_void {
        let dock = (self.api.malloc)(128);
        ptr::write_bytes(dock as *mut u8, 0, 128);
        let text = self.string(title);
        (self.api.dock_new)(dock, &text, self.main_window(), 0);
        self.drop_string(text);
        let name = self.string(id);
        (self.api.object_set_name)(dock, &name);
        self.drop_string(name);
        (self.api.dock_set_widget)(dock, widget);
        dock
    }

    /// 독(`QDockWidget *`)을 주 창에 단다. 이쪽이 만든 독도, 플러그인이 스스로 만든 독도 이 길로 온다.
    ///
    /// 배치를 적고 되살릴 때 Qt 가 독을 이름으로 찾으므로 이름을 늘 `id` 로 둔다(OBS 도 그렇게 덮어쓴다).
    /// `restored` 면 지난 배치를 이미 되살린 뒤다. 그때는 Qt 가 기억해 둔 자리에 놓아 보고
    /// (`restoreDockWidget`), 기억해 둔 자리가 없을 때만 새 독으로 단다. 순서를 거꾸로 하면 같은 독이 배치에
    /// 두 번 들어간다. 새 독은 OBS 처럼 떼어서 숨겨 둔다.
    pub(crate) unsafe fn adopt_dock(&self, dock: *mut c_void, id: &str, restored: bool, locked: bool) {
        self.set_name(dock, id);
        self.lock_dock(dock, locked);
        {
            let mut known = KNOWN_DOCKS.lock().unwrap_or_else(|e| e.into_inner());
            if !known.contains(&(dock as usize)) {
                known.push(dock as usize);
            }
        }
        if restored && (self.api.main_restore_dock)(self.main_window(), dock) {
            return;
        }
        self.reset_dock(dock);
    }

    /// 독을 처음 모습으로 돌린다: 오른쪽 자리에 달고, 떼어서, 숨긴다. 처음 띄울 때 본 창 가운데에 뜬다.
    pub(crate) unsafe fn reset_dock(&self, dock: *mut c_void) {
        (self.api.main_add_dock)(self.main_window(), DOCK_RIGHT, dock);
        (self.api.dock_set_floating)(dock, true);
        (self.api.widget_hide)(dock);
        let mut at: RECT = std::mem::zeroed();
        GetWindowRect((self.api.widget_win_id)(dock) as HWND, &mut at);
        let mut fresh = FRESH.lock().unwrap_or_else(|e| e.into_inner());
        fresh.retain(|(known, _)| *known != dock as usize);
        fresh.push((dock as usize, (at.left, at.top)));
    }

    /// 객체의 이름(`objectName`).
    pub(crate) unsafe fn name(&self, object: *mut c_void) -> String {
        let mut name = QString::null();
        (self.api.object_name)(object, &mut name);
        let out = self.read(&name);
        self.drop_string(name);
        out
    }

    /// 객체의 이름을 정한다. 이미 그 이름이면 아무것도 하지 않는다(이름이 바뀌었다는 신호가 다시 돌지 않게).
    pub(crate) unsafe fn set_name(&self, object: *mut c_void, name: &str) {
        if self.name(object) == name {
            return;
        }
        let name = self.string(name);
        (self.api.object_set_name)(object, &name);
        self.drop_string(name);
    }

    /// 독이 사라질 때와 이름이 바뀔 때 부를 함수를 건다. 둘 다 독의 포인터를 첫 인자로 받는다.
    ///
    /// 플러그인은 제 독을 알리지 않고 지울 수 있다(내려가면서 지운다). OBS 는 이것을 `QPointer` 로 알아챈다.
    /// 여기서는 `destroyed` 신호를 받아 목록에서 뺀다. 이름을 지키는 것도 OBS 와 같다: 배치를 이름으로
    /// 되살리므로 플러그인이 나중에 이름을 바꾸면 되돌려 놓는다.
    pub(crate) unsafe fn watch_dock(&self, dock: *mut c_void, on_gone: fn(usize, i32), on_renamed: fn(usize, i32)) {
        let meta = self.api.object_meta;
        if !self.connect(dock, self.api.object_destroyed, meta, false, dock as usize, on_gone) {
            log::warn!("독이 사라지는 것을 알리는 신호를 걸지 못했다");
        }
        self.connect(dock, self.api.object_name_changed, meta, false, dock as usize, on_renamed);
    }

    /// 독이 빠질 때 적어 둔 것을 지운다.
    pub(crate) fn forget_dock(&self, dock: *mut c_void) {
        FRESH.lock().unwrap_or_else(|e| e.into_inner()).retain(|(known, _)| *known != dock as usize);
        TUCKED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(known, _)| *known != dock as usize);
        KNOWN_DOCKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|known| *known != dock as usize);
        PINNED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(known, ..)| *known != dock as usize);
    }

    /// 독의 크기와 최소 크기를 정한다(배율을 곱하기 전의 값). 브라우저 독을 만들 때 OBS 와 같은 값으로 쓴다.
    pub(crate) unsafe fn size_dock(&self, dock: *mut c_void, size: (i32, i32), min: (i32, i32)) {
        (self.api.widget_set_min)(dock, min.0, min.1);
        (self.api.widget_resize)(dock, size.0, size.1);
    }

    /// 떠 있던 독을 붙이기 직전에 부른다. 붙은 뒤에도 떠 있을 때의 크기가 되도록 최소 크기를 잠깐 올린다.
    /// Qt 는 단추로 붙인 독을 속 위젯이 바라는 크기로 놓는데, 바라는 크기가 없는 위젯(브라우저)은 띠처럼
    /// 좁게 붙는다. 끌어서 붙일 때는 Qt 가 떠 있던 크기를 쓰므로 그것과 맞춘다.
    unsafe fn pin_size(&self, dock: *mut c_void) {
        let (mut size, mut min, mut whole) = ([0i32; 2], [0i32; 2], [0i32; 2]);
        (self.api.widget_size)(dock, &mut size);
        (self.api.widget_min)(dock, &mut min);
        (self.api.widget_size)(self.main_window(), &mut whole);
        // 가운데 빈 칸의 최소 크기는 남긴다.
        let room = (whole[0] - CENTRAL_MIN.0, whole[1] - CENTRAL_MIN.1);
        let want = (size[0].min(room.0).max(min[0]), size[1].min(room.1).max(min[1]));
        if want == (min[0], min[1]) {
            return;
        }
        let mut pinned = PINNED.lock().unwrap_or_else(|e| e.into_inner());
        if pinned.iter().any(|(known, ..)| *known == dock as usize) {
            return;
        }
        pinned.push((dock as usize, (min[0], min[1]), 4));
        (self.api.widget_set_min)(dock, want.0, want.1);
    }

    /// 자리를 맞출 때마다 부른다. 붙이면서 올려 둔 최소 크기를 원래대로 돌린다([`QtHost::pin_size`]).
    pub(crate) unsafe fn relax_pins(&self) {
        let mut pinned = PINNED.lock().unwrap_or_else(|e| e.into_inner());
        pinned.retain_mut(|(dock, min, left)| {
            *left = left.saturating_sub(1);
            if *left > 0 {
                return true;
            }
            (self.api.widget_set_min)(*dock as *mut c_void, min.0, min.1);
            false
        });
    }

    /// 독을 주 창의 배치에서 뺀다(지우지는 않는다). 플러그인이 스스로 만든 독을 뺄 때 쓴다.
    pub(crate) unsafe fn detach_dock(&self, dock: *mut c_void) {
        (self.api.main_remove_dock)(self.main_window(), dock);
    }

    /// 이쪽이 만든 독([`QtHost::wrap_dock`])을 그 자리에서 지운다. 안에 담긴 플러그인의 위젯도 같이 지워진다.
    /// OBS 가 독을 뺄 때 바로 지우는 것과 같다. 나중에 지우면 플러그인이 내려간 뒤에 위젯의 코드가 불린다.
    pub(crate) unsafe fn drop_dock(&self, dock: *mut c_void) {
        (self.api.dock_drop)(dock);
        (self.api.free)(dock);
    }

    /// 독을 잠그거나 푼다. 잠그면 끌어서 옮기거나, 떼거나, 닫을 수 없다(OBS 의 "독 잠그기").
    pub(crate) unsafe fn lock_dock(&self, dock: *mut c_void, locked: bool) {
        (self.api.dock_set_features)(dock, if locked { 0 } else { DOCK_FEATURES });
    }

    /// 옆(왼쪽·오른쪽) 독이 창의 높이를 다 쓰게 할지. 아니면 위·아래 독이 창의 너비를 다 쓴다
    /// (OBS 의 "옆 독 전체 높이").
    pub(crate) unsafe fn side_docks(&self, side: bool) {
        // 모서리 넷(왼쪽 위, 오른쪽 위, 왼쪽 아래, 오른쪽 아래)을 어느 변의 독이 차지할지 정한다.
        let owners = if side { [DOCK_LEFT, DOCK_RIGHT, DOCK_LEFT, DOCK_RIGHT] } else { [DOCK_TOP, DOCK_TOP, DOCK_BOTTOM, DOCK_BOTTOM] };
        for (corner, area) in owners.into_iter().enumerate() {
            (self.api.main_set_corner)(self.main_window(), corner as i32, area);
        }
    }

    /// 주 창이 줄어들 수 있는 가장 작은 크기(실제 화소): 가운데 빈 칸과 붙은 독들이 저마다 필요한 만큼이다.
    pub(crate) unsafe fn min_size(&self) -> (i32, i32) {
        let mut size = [0i32; 2];
        (self.api.widget_min_hint)(self.main_window(), &mut size);
        // Qt 의 크기는 배율을 곱하기 전의 값이다.
        let dpi = GetDpiForWindow(self.hwnd as HWND).max(96) as i64;
        let scale = |v: i32| ((v.max(0) as i64 * dpi + 95) / 96) as i32;
        (scale(size[0]), scale(size[1]))
    }

    /// 본 창 안쪽의 크기(실제 화소). 창이 접혀 있거나 크기가 없으면 `None`.
    pub(crate) unsafe fn client_size(&self, owner: usize) -> Option<(i32, i32)> {
        let mut full: RECT = std::mem::zeroed();
        if IsIconic(owner as HWND) != 0 || GetClientRect(owner as HWND, &mut full) == 0 {
            return None;
        }
        (full.right > 0 && full.bottom > 0).then_some((full.right, full.bottom))
    }

    /// 본 창이 숨어 있는 동안(알림 영역으로 숨겼을 때) 떠 있는 독도 같이 감추고, 다시 보이면 되돌린다.
    /// OBS 에서는 떠 있는 독이 주 창에 딸려 같이 숨는다. 여기서는 본 창과 Qt 창이 남남이라 직접 한다.
    /// Qt 에게는 계속 "보이는 독"이라, 배치를 적을 때 닫은 것으로 적히지 않는다.
    pub(crate) unsafe fn tuck(&self, dock: *mut c_void, owner: usize) {
        let hwnd = (self.api.widget_win_id)(dock) as HWND;
        if hwnd.is_null() {
            return;
        }
        let shown = IsWindowVisible(owner as HWND) != 0;
        let mut tucked = TUCKED.lock().unwrap_or_else(|e| e.into_inner());
        let at = tucked.iter().position(|(known, _)| *known == dock as usize);
        match (shown, at) {
            (false, None) if IsWindowVisible(hwnd) != 0 => {
                ShowWindow(hwnd, SW_HIDE);
                tucked.push((dock as usize, hwnd as usize));
            }
            (true, Some(at)) => {
                tucked.swap_remove(at);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            _ => {}
        }
    }

    /// 지금 독 배치(붙은 변, 탭, 나눔, 크기, 떠 있는 독의 자리, 닫힘)를 적는다. OBS 의 `DockState` 와 같은 것이다.
    pub(crate) unsafe fn save_state(&self) -> Vec<u8> {
        let mut bytes = QByteArray { d: ptr::null_mut(), ptr: ptr::null(), size: 0 };
        (self.api.main_save_state)(self.main_window(), &mut bytes, DOCK_STATE_VERSION);
        let out = if bytes.ptr.is_null() || bytes.size <= 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(bytes.ptr as *const u8, bytes.size as usize).to_vec()
        };
        (self.api.bytes_drop)(&mut bytes);
        out
    }

    /// 적어 둔 독 배치를 되살린다. 지금 없는 독의 자리는 Qt 가 기억해 두었다가 [`QtHost::restore_dock`] 때 쓴다.
    ///
    /// 주 창이 숨어 있으면 Qt 는 창의 크기를 아직 모른다(처음 만든 크기 640×480 으로 안다. Win32 로 바꾼 크기는
    /// 창이 보일 때에야 받아들인다). 그 상태로 되살리면 창이 보이는 순간 독이 그 작은 크기에 맞춰 최소 폭으로
    /// 눌리고, 이어서 창이 커질 때 늘어난 자리는 가운데만 갖는다. 그래서 실제 크기를 먼저 알려 준다.
    pub(crate) unsafe fn restore_state(&self, data: &[u8]) -> bool {
        if !(self.api.widget_visible)(self.main_window()) {
            let mut real: RECT = std::mem::zeroed();
            GetWindowRect(self.hwnd as HWND, &mut real);
            // Qt 의 크기는 배율을 뺀 값이다.
            let dpi = i64::from(GetDpiForWindow(self.hwnd as HWND).max(96));
            let logical = |px: i32| ((i64::from(px) * 96 + dpi / 2) / dpi) as i32;
            (self.api.widget_resize)(self.main_window(), logical(real.right - real.left), logical(real.bottom - real.top));
        }
        let mut bytes = QByteArray { d: ptr::null_mut(), ptr: ptr::null(), size: 0 };
        (self.api.bytes_new)(&mut bytes, data.as_ptr() as *const c_char, data.len() as isize);
        let ok = (self.api.main_restore_state)(self.main_window(), &bytes, DOCK_STATE_VERSION);
        (self.api.bytes_drop)(&mut bytes);
        ok
    }

    /// 독을 보인다. `floating` 이면 따로 뜨는 창으로, 아니면 주 창 안에 붙여서.
    pub(crate) unsafe fn dock_place(&self, dock: *mut c_void, floating: bool) {
        if (self.api.dock_floating)(dock) != floating {
            if !floating {
                self.pin_size(dock);
            }
            (self.api.dock_set_floating)(dock, floating);
        }
        (self.api.widget_show)(dock);
        if floating {
            (self.api.widget_raise)(dock);
            (self.api.widget_activate)(dock);
        }
    }

    /// 독이 따로 떠 있는지.
    pub(crate) unsafe fn dock_floating(&self, dock: *mut c_void) -> bool {
        (self.api.dock_floating)(dock)
    }

    /// 따로 떠 있는 독을 손본다. 떠 있고 보이는 독에만 부른다.
    /// - 본 창(`owner`)에 딸린 창으로 만든다. OBS 처럼 본 창보다 앞에 떠 있게 된다. 주 창이 본 창의 자식 창이
    ///   된 뒤로는 Qt 가 이 관계를 스스로 맺지 못해서("must be a top level window") 여기서 맺어 준다.
    /// - 처음 띄운 독이 Qt 가 잡아 준 자리 그대로면 본 창 가운데로 옮긴다. 그 자리는 본 창과 상관없이
    ///   잡혀서 다른 모니터일 수도 있다. 사용자가 끌어다 놓았거나 되살린 자리는 건드리지 않는다.
    pub(crate) unsafe fn settle_floating(&self, dock: *mut c_void, owner: usize) {
        let hwnd = (self.api.widget_win_id)(dock) as HWND;
        if hwnd.is_null() {
            return;
        }
        if GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) != owner as isize {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner as isize);
        }
        let origin = {
            let mut fresh = FRESH.lock().unwrap_or_else(|e| e.into_inner());
            fresh.iter().position(|(known, _)| *known == dock as usize).map(|at| fresh.swap_remove(at).1)
        };
        let Some(origin) = origin else {
            return;
        };
        let (mut at, mut over): (RECT, RECT) = (std::mem::zeroed(), std::mem::zeroed());
        if GetWindowRect(hwnd, &mut at) == 0 || GetWindowRect(owner as HWND, &mut over) == 0 {
            return;
        }
        if (at.left, at.top) == origin {
            let x = over.left + ((over.right - over.left) - (at.right - at.left)) / 2;
            let y = over.top + ((over.bottom - over.top) - (at.bottom - at.top)) / 2;
            SetWindowPos(hwnd, ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    /// 독을 닫아 두었는지. 주 창이 숨어 있어서 안 보이는 것은 닫은 것이 아니다.
    pub(crate) unsafe fn dock_closed(&self, dock: *mut c_void) -> bool {
        (self.api.widget_hidden)(dock)
    }

    /// 주 창을 프로그램의 본 창(`parent`) 안에 넣고, 그 안의 자리(실제 화소)에 놓는다. 보이게 하지는 않는다.
    /// 넣는 일은 처음 한 번만 한다. 넣지 못했으면 `None`, 넣었으면 이번에 자리를 옮겼는지를 돌려준다.
    /// 자리를 옮긴 참에는 Qt 가 아직 안쪽 배치를 다시 잡지 않았다(다음 메시지 바퀴에서 한다).
    pub(crate) unsafe fn place_main(&self, parent: usize, rect: (i32, i32, i32, i32)) -> Option<bool> {
        if !EMBEDDED.swap(true, Ordering::SeqCst) {
            let window = (self.api.widget_handle)(self.main_window());
            let host = (self.api.window_from_id)(parent);
            if window.is_null() || host.is_null() {
                if !EMBED_WARNED.swap(true, Ordering::SeqCst) {
                    log::warn!("독 자리를 본 창에 넣지 못했다");
                }
                EMBEDDED.store(false, Ordering::SeqCst);
                return None;
            }
            (self.api.window_set_parent)(window, host);
        }
        // 본 창의 다른 자식 창(웹 화면, 미리보기)이 이 창 자리를 피해서 그리게 하고, 이 창을 그 위에 둔다.
        // 이것이 없으면 웹 화면이 그 위를 덮어 독이 보이지 않는다. 자식 창은 나중에도 생기므로(스튜디오 모드의
        // 미리보기) 부를 때마다 살핀다. 이 창이 이미 맨 위여도 살펴야 한다: 본 창에 넣는 순간 이 창이 맨 위가
        // 되므로, 맨 위가 아닐 때만 살피면 웹 화면에는 끝내 걸리지 않는다. 그러면 웹 화면이 독을 덮는다
        // (속에 브라우저가 든 독처럼 제 창을 가진 독이 붙었을 때 독 자리가 빈 채로 보였다).
        let mut child = GetWindow(parent as HWND, GW_CHILD);
        while !child.is_null() {
            if child != self.hwnd as HWND {
                clip_sibling(child, parent as LPARAM);
            }
            child = GetWindow(child, GW_HWNDNEXT);
        }
        if GetWindow(parent as HWND, GW_CHILD) != self.hwnd as HWND {
            SetWindowPos(self.hwnd as HWND, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        let mut now: RECT = std::mem::zeroed();
        GetWindowRect(self.hwnd as HWND, &mut now);
        MapWindowPoints(ptr::null_mut(), parent as HWND, &mut now as *mut RECT as *mut POINT, 2);
        let (width, height) = (rect.2.max(1), rect.3.max(1));
        let moved = (now.left, now.top, now.right - now.left, now.bottom - now.top) != (rect.0, rect.1, width, height);
        if moved {
            // 자리는 Win32 로 정한다. Qt 로 정하면 화면 배율을 다시 계산해야 한다. Qt 는 이 변화를 받아 따라온다.
            SetWindowPos(self.hwnd as HWND, HWND_TOP, rect.0, rect.1, width, height, SWP_NOACTIVATE);
        }
        Some(moved)
    }

    /// 주 창이 보이는지.
    pub(crate) unsafe fn main_shown(&self) -> bool {
        (self.api.widget_visible)(self.main_window())
    }

    /// 놓아 둔 주 창을 보인다. 보이기 전에 통째로 가려 두어, 본 화면을 한순간이라도 덮지 않게 한다.
    /// 실제로 보일 자리는 [`QtHost::cut_hole`] 이 연다.
    pub(crate) unsafe fn show_main(&self, rect: (i32, i32, i32, i32)) {
        if self.main_shown() {
            return;
        }
        SetWindowRgn(self.hwnd as HWND, CreateRectRgn(0, 0, 0, 0), 0);
        *HOLE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        (self.api.widget_show)(self.main_window());
        // 보이게 하면서 Qt 가 예전 크기로 되돌릴 수 있어 한 번 더 놓는다.
        SetWindowPos(self.hwnd as HWND, HWND_TOP, rect.0, rect.1, rect.2.max(1), rect.3.max(1), SWP_NOACTIVATE);
    }

    /// 가운데 빈 칸 둘레의 폭: 왼쪽, 위, 오른쪽, 아래(실제 화소). 독이 붙은 변만 0 보다 크다.
    pub(crate) unsafe fn insets(&self) -> (i32, i32, i32, i32) {
        let (mut full, mut hole): (RECT, RECT) = (std::mem::zeroed(), std::mem::zeroed());
        GetClientRect(self.hwnd as HWND, &mut full);
        GetWindowRect(self.central as HWND, &mut hole);
        MapWindowPoints(ptr::null_mut(), self.hwnd as HWND, &mut hole as *mut RECT as *mut POINT, 2);
        (hole.left.max(0), hole.top.max(0), (full.right - hole.right).max(0), (full.bottom - hole.bottom).max(0))
    }

    /// 주 창에서 가운데 빈 칸을 도려낸다. 도려낸 자리로는 본 화면(웹)이 보이고 마우스도 그리로 간다.
    /// 남는 것은 독이 붙은 변과 그 가름줄뿐이다. 붙은 독이 없으면 주 창은 통째로 안 보이지만 Qt 에게는
    /// 떠 있는 창이라, 떠 있는 독을 끌어오면 붙일 자리를 잡아 준다.
    pub(crate) unsafe fn cut_hole(&self, insets: (i32, i32, i32, i32)) {
        let mut full: RECT = std::mem::zeroed();
        GetClientRect(self.hwnd as HWND, &mut full);
        let shape = (full.right, full.bottom, insets);
        let mut last = HOLE.lock().unwrap_or_else(|e| e.into_inner());
        if *last == Some(shape) {
            return;
        }
        *last = Some(shape);
        let region = CreateRectRgn(0, 0, full.right, full.bottom);
        let hole = CreateRectRgn(insets.0, insets.1, full.right - insets.2, full.bottom - insets.3);
        CombineRgn(region, region, hole, RGN_DIFF);
        DeleteObject(hole);
        // 넘긴 뒤로는 창이 이 모양을 갖는다(지우지 않는다).
        SetWindowRgn(self.hwnd as HWND, region, 1);
    }

    /// 주 창(독 자리)을 숨긴다. 따로 떠 있는 독은 그대로 있다.
    pub(crate) unsafe fn hide_main(&self) {
        if EMBEDDED.load(Ordering::SeqCst) && (self.api.widget_visible)(self.main_window()) {
            (self.api.widget_hide)(self.main_window());
        }
    }

    pub(crate) unsafe fn title(&self, widget: *mut c_void) -> String {
        let mut text = QString::null();
        (self.api.widget_title)(widget, &mut text);
        let out = self.read(&text);
        self.drop_string(text);
        out
    }

    pub(crate) unsafe fn hide(&self, widget: *mut c_void) {
        (self.api.widget_hide)(widget);
    }
}
