//! 다른 프로그램을 쓰는 중에도 듣는 단축키.
//!
//! `RegisterHotKey` 는 등록한 스레드의 메시지 줄로 알려 주므로 전용 스레드를 하나 둔다.
//! 키가 눌리면 화면에 `hotkey` 이벤트로 동작 이름을 보낸다. 실제 동작은 화면이
//! 단추를 눌렀을 때와 같은 길로 한다.

use std::sync::mpsc::{channel, Sender};

use tauri::{AppHandle, Emitter};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY, WM_USER,
};

const WM_REBIND: u32 = WM_APP + 2;

type Binds = Vec<(String, String)>;

pub struct Hotkeys {
    thread_id: u32,
    tx: Sender<(Binds, Sender<Vec<String>>)>,
}

impl Hotkeys {
    pub fn spawn(app: AppHandle) -> Self {
        let (tx, rx) = channel::<(Binds, Sender<Vec<String>>)>();
        let (ready_tx, ready_rx) = channel::<u32>();
        std::thread::spawn(move || unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // 메시지 줄을 먼저 만들어 두어야 PostThreadMessage 가 닿는다.
            PeekMessageW(&mut msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
            let _ = ready_tx.send(GetCurrentThreadId());
            let mut actions: Vec<String> = Vec::new();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                match msg.message {
                    WM_HOTKEY => {
                        if let Some(action) = actions.get(msg.wParam) {
                            let _ = app.emit("hotkey", action.clone());
                        }
                    }
                    WM_REBIND => {
                        let Ok((binds, reply)) = rx.try_recv() else {
                            continue;
                        };
                        for id in 0..actions.len() {
                            UnregisterHotKey(std::ptr::null_mut(), id as i32);
                        }
                        actions.clear();
                        let mut failed = Vec::new();
                        for (action, combo) in binds {
                            let ok = parse(&combo).is_some_and(|(mods, vk)| {
                                RegisterHotKey(
                                    std::ptr::null_mut(),
                                    actions.len() as i32,
                                    mods | MOD_NOREPEAT,
                                    vk,
                                ) != 0
                            });
                            if ok {
                                actions.push(action);
                            } else {
                                failed.push(action);
                            }
                        }
                        let _ = reply.send(failed);
                    }
                    _ => {}
                }
            }
        });
        Self {
            thread_id: ready_rx.recv().unwrap_or(0),
            tx,
        }
    }

    /// 단축키를 통째로 다시 건다. 잡지 못한 동작 이름을 돌려준다
    /// (다른 프로그램이 이미 쓰는 조합이거나 읽을 수 없는 조합).
    pub fn bind(&self, binds: Binds) -> Vec<String> {
        if self.thread_id == 0 {
            return binds.into_iter().map(|(action, _)| action).collect();
        }
        let (reply_tx, reply_rx) = channel();
        if self.tx.send((binds, reply_tx)).is_err() {
            return Vec::new();
        }
        unsafe {
            PostThreadMessageW(self.thread_id, WM_REBIND, 0, 0);
        }
        reply_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_default()
    }
}

/// 눌러서 말하기 키를 읽는다. 글자 하나만이어도 된다(누르고 있는 동안만 보므로
/// 다른 프로그램의 입력을 가로채지 않는다). 돌려주는 값은 (Ctrl, Shift, Alt 를 같이 눌러야 하는지, 가상 키 코드).
pub fn parse_hold(combo: &str) -> Option<([bool; 3], u32)> {
    let mut mods = [false; 3];
    let mut key = None;
    for part in combo.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part {
            "Ctrl" => mods[0] = true,
            "Shift" => mods[1] = true,
            "Alt" => mods[2] = true,
            other => key = Some(vk(other)?),
        }
    }
    Some((mods, key?))
}

/// "Ctrl+Shift+F9" 같은 글자를 (조합 키, 가상 키 코드)로 바꾼다.
fn parse(combo: &str) -> Option<(u32, u32)> {
    let mut mods = 0u32;
    let mut key = None;
    for part in combo.split('+').map(str::trim) {
        match part {
            "Ctrl" => mods |= MOD_CONTROL,
            "Shift" => mods |= MOD_SHIFT,
            "Alt" => mods |= MOD_ALT,
            "Win" => mods |= MOD_WIN,
            other => key = Some(vk(other)?),
        }
    }
    let key = key?;
    // 글자·숫자 하나만으로는 걸지 않는다. 채팅을 치다가 방송이 꺼지면 안 된다.
    let function_key = (0x70..=0x87).contains(&key);
    (mods != 0 || function_key).then_some((mods, key))
}

fn vk(name: &str) -> Option<u32> {
    let bytes = name.as_bytes();
    if bytes.len() == 1 && (bytes[0].is_ascii_uppercase() || bytes[0].is_ascii_digit()) {
        return Some(bytes[0] as u32);
    }
    if let Some(n) = name.strip_prefix("Num").and_then(|n| n.parse::<u32>().ok()) {
        return (n <= 9).then_some(0x60 + n);
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(0x6F + n);
    }
    Some(match name {
        "Space" => 0x20,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        _ => return None,
    })
}
