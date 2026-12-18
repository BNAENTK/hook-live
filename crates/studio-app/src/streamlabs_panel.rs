//! Streamlabs r144의 Qt 창을 HooK의 자식 영역에 둔다. 로그인과 LIVE 확인은
//! 공식 플러그인의 브라우저가 그대로 처리하며 웹 문서와 인증 값은 읽지 않는다.

use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, RECT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    },
    UI::WindowsAndMessaging::*,
};

use crate::Reply;
use windows_sys::Win32::Graphics::Gdi::MapWindowPoints;

static HOST: AtomicUsize = AtomicUsize::new(0);
static READY: AtomicBool = AtomicBool::new(false);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

// 실행 파일 이름만으로 다른 앱이 실행한 Streamlabs 창을 가져오지 않는다.
unsafe fn own_browser(pid: u32, expected: &Path) -> bool {
    let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if snapshot == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut entry: PROCESSENTRY32W = std::mem::zeroed();
    entry.dwSize = std::mem::size_of_val(&entry) as u32;
    let mut found = Process32FirstW(snapshot, &mut entry);
    while found != 0 && entry.th32ProcessID != pid {
        found = Process32NextW(snapshot, &mut entry);
    }
    CloseHandle(snapshot);
    if found == 0 || entry.th32ParentProcessID != std::process::id() {
        return false;
    }
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if process.is_null() {
        return false;
    }
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
    CloseHandle(process);
    ok != 0
        && String::from_utf16_lossy(&path[..len as usize])
            .eq_ignore_ascii_case(&expected.to_string_lossy())
}

unsafe fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    pid
}

unsafe fn find_browser(expected: &Path) -> Option<(HWND, u32)> {
    let mut window = null_mut();
    let class = wide("Qt683QWindowIcon");
    let title = wide("Streamlabs");
    loop {
        window = FindWindowExW(null_mut(), window, class.as_ptr(), title.as_ptr());
        if window.is_null() {
            return None;
        }
        let pid = pid_of(window);
        if own_browser(pid, expected) {
            return Some((window, pid));
        }
    }
}

// Qt가 독립 창 테두리의 폭을 빼고 배치할 때도 CEF 내용을 잘리지 않게 맞춘다.
unsafe fn fit(hwnd: HWND, parent: HWND, width: i32, height: i32) {
    let mut r = RECT::default();
    if GetWindowRect(hwnd, &mut r) == 0 {
        return;
    }
    MapWindowPoints(null_mut(), parent, (&mut r as *mut RECT).cast(), 2);
    if (r.left, r.top, r.right, r.bottom) != (0, 0, width, height) {
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS,
        );
    }
}

unsafe fn attach(host: HWND, child: HWND, pid: u32) {
    ShowWindowAsync(child, SW_HIDE);
    let cef_name = wide("CefBrowserWindow");
    // Qt의 초기 레이아웃이 끝날 때까지 기다린다. Tauri 스레드에서는 기다리지 않는다.
    let began = Instant::now();
    while FindWindowExW(child, null_mut(), cef_name.as_ptr(), null()).is_null() {
        if HOST.load(SeqCst) == 0
            || pid_of(child) != pid
            || began.elapsed() > Duration::from_secs(20)
        {
            return;
        }
        if IsWindowVisible(child) != 0 {
            ShowWindowAsync(child, SW_HIDE);
        }
        thread::sleep(Duration::from_millis(25));
    }
    if pid_of(child) != pid || HOST.load(SeqCst) == 0 {
        return;
    }
    let style = GetWindowLongW(child, GWL_STYLE) as u32;
    let ex = GetWindowLongW(child, GWL_EXSTYLE) as u32;
    SetWindowLongW(
        child,
        GWL_STYLE,
        ((style & !(WS_POPUP | WS_OVERLAPPEDWINDOW | WS_MINIMIZE | WS_MAXIMIZE)) | WS_CHILD) as i32,
    );
    SetWindowLongW(
        child,
        GWL_EXSTYLE,
        ((ex & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW) as i32,
    );
    SetParent(child, host);
    if GetParent(child) != host {
        SetWindowLongW(child, GWL_STYLE, style as i32);
        SetWindowLongW(child, GWL_EXSTYLE, ex as i32);
        ShowWindowAsync(child, SW_HIDE);
        return;
    }
    SetWindowPos(
        child,
        HWND_TOP,
        0,
        0,
        1100,
        660,
        SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
    );
    READY.store(true, SeqCst);
    while HOST.load(SeqCst) != 0 && pid_of(child) == pid && GetParent(child) == host {
        if IsWindowVisible(host) != 0 {
            let mut r = RECT::default();
            if GetClientRect(host, &mut r) != 0 && r.right > 0 && r.bottom > 0 {
                if IsIconic(child) != 0 {
                    ShowWindowAsync(child, SW_RESTORE);
                } else if IsWindowVisible(child) == 0 {
                    ShowWindowAsync(child, SW_SHOWNOACTIVATE);
                }
                fit(child, host, r.right, r.bottom);
                let cef = FindWindowExW(child, null_mut(), cef_name.as_ptr(), null());
                if !cef.is_null() && pid_of(cef) == pid {
                    fit(cef, child, r.right, r.bottom);
                }
            }
            thread::sleep(Duration::from_millis(60));
        } else {
            thread::sleep(Duration::from_millis(160));
        }
    }
    READY.store(false, SeqCst);
}

pub fn install(owner: HWND, home: &Path) {
    let launch = crate::cli::get();
    if launch.safe_mode || launch.only_bundled_plugins {
        return;
    }
    let exe: PathBuf = home.join(r"plugins\sl-browser-plugin\bin\64bit\sl-browser.exe");
    if owner.is_null() || !exe.is_file() {
        return;
    }
    // 지금은 숨긴 상태다. 플러그인이 스스로 show()해도 별도 창이 되지 않는다.
    let host = unsafe {
        CreateWindowExW(
            0,
            wide("STATIC").as_ptr(),
            null(),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            1100,
            660,
            owner,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    if host.is_null() {
        return;
    }
    HOST.store(host as usize, SeqCst);
    thread::spawn(move || {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(45) {
            let host = HOST.load(SeqCst) as HWND;
            if host.is_null() {
                return;
            }
            if let Some((window, pid)) = unsafe { find_browser(&exe) } {
                unsafe { attach(host, window, pid) };
                if HOST.load(SeqCst) == 0 {
                    return;
                }
                thread::sleep(Duration::from_millis(300));
            }
            thread::sleep(Duration::from_millis(16));
        }
    });
}

pub fn installed() -> bool {
    HOST.load(SeqCst) != 0
}

pub fn shutdown() {
    studio_engine::frontend::set_panel_open(false);
    let host = HOST.swap(0, SeqCst) as HWND;
    READY.store(false, SeqCst);
    if !host.is_null() {
        unsafe {
            ShowWindowAsync(host, SW_HIDE);
        }
    }
}

pub fn visible() -> bool {
    let host = HOST.load(SeqCst) as HWND;
    !host.is_null() && READY.load(SeqCst) && unsafe { IsWindowVisible(host) != 0 }
}

#[derive(serde::Deserialize)]
pub struct Bounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[tauri::command]
pub fn streamlabs_panel(state: tauri::State<crate::AppState>, bounds: Option<Bounds>, companions: Option<Vec<String>>) -> Reply<bool> {
    let host = HOST.load(SeqCst) as HWND;
    if host.is_null() {
        return Err("Streamlabs 화면을 준비하지 못했습니다.".into());
    }
    let Some(b) = bounds else {
        studio_engine::frontend::set_panel_open(false);
        crate::fixed::panel(&state, None, &[])?;
        unsafe {
            ShowWindow(host, SW_HIDE);
        }
        return Ok(false);
    };
    if !READY.load(SeqCst) {
        return Ok(false);
    }
    let mut client = RECT::default();
    if unsafe { GetClientRect(GetParent(host), &mut client) } == 0
        || !b.fits(client.right, client.bottom)
    {
        return Err("표시 영역을 확인하세요.".into());
    }
    let ok = unsafe {
        SetWindowPos(
            host,
            HWND_TOP,
            b.x,
            b.y,
            b.width,
            b.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    };
    if ok == 0 {
        return Err("Streamlabs 화면을 표시할 수 없습니다.".into());
    }
    studio_engine::frontend::set_panel_open(true);
    if let Err(err) = crate::fixed::panel(&state, studio_engine::frontend::panel_generation(), &companions.unwrap_or_default()) {
        studio_engine::frontend::set_panel_open(false);
        unsafe { ShowWindow(host, SW_HIDE); }
        return Err(err);
    }
    Ok(true)
}

impl Bounds {
    fn fits(&self, w: i32, h: i32) -> bool {
        self.width > 0
            && self.height > 0
            && self.x >= 0
            && self.y >= 0
            && self
                .x
                .checked_add(self.width)
                .is_some_and(|x| x <= w.saturating_add(1))
            && self
                .y
                .checked_add(self.height)
                .is_some_and(|y| y <= h.saturating_add(1))
    }
}

#[test]
fn panel_stays_inside_hook_window() {
    let mut b = Bounds {
        x: 12,
        y: 68,
        width: 936,
        height: 540,
    };
    assert!(b.fits(960, 620));
    b.x = -1;
    assert!(!b.fits(960, 620));
    b.x = 12;
    b.height = 0;
    assert!(!b.fits(960, 620));
    b.height = i32::MAX;
    assert!(!b.fits(960, 620));
}
