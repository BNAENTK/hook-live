//! 다른 프로그램을 쓰는 중에도 듣는 단축키.
//!
//! `RegisterHotKey` 는 등록한 스레드의 메시지 줄로 알려 주므로 전용 스레드를 하나 둔다.
//! 같은 조합은 한 번만 등록할 수 있어서, 조합마다 한 번 등록하고 그 조합에 걸린 동작 이름을
//! 모두 적어 둔다. 키가 눌리면 동작 이름들을 일하는 스레드로 넘기고, 거기서 `actions::fire` 가
//! 지금 해당되는 것만 실행한다(송출 시작은 몇 초 걸리므로 메시지 줄을 막지 않으려고 스레드를 나눴다).
//!
//! "단축키 초점 동작" 설정에 따라, 이 프로그램이 앞에 있을 때나 없을 때는 등록을 풀어 둔다.
//! 풀어 둔 동안에는 그 키가 다른 프로그램에 그대로 간다.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};

use tauri::AppHandle;
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, PeekMessageW, PostThreadMessageW, SetTimer, MSG,
    PM_NOREMOVE, WM_APP, WM_HOTKEY, WM_TIMER, WM_USER,
};

use crate::settings::Combos;

const WM_REBIND: u32 = WM_APP + 2;
/// 받을지 말지를 지금 바로 다시 보라는 알림(타이머를 기다리지 않게).
const WM_CHECK: u32 = WM_APP + 3;

/// 앞에 있는 창이 바뀌었는지 보는 간격(ms).
const FOCUS_POLL_MS: u32 = 250;

/// 느린 동작(송출 시작) 뒤에 밀려 있던 키 입력은 이만큼 지나면 버린다. 기다리다 한 번 더 누른 키가
/// 뒤늦게 "중지"로 먹으면 안 된다.
const STALE: Duration = Duration::from_millis(1500);

/// (동작 이름, 그 동작에 건 조합들)
pub type Binds = Vec<(String, Vec<String>)>;

/// 단축키 초점 동작. OBS 의 같은 설정과 뜻이 같다.
pub const FOCUS_MODES: [&str; 3] = [
    // 늘 받는다.
    "never",
    // 이 프로그램이 앞에 있을 때는 단축키를 끈다.
    "in_focus",
    // 이 프로그램이 앞에 없을 때는 단축키를 끈다.
    "out_of_focus",
];

static FOCUS: AtomicU8 = AtomicU8::new(0);

/// 단축키 초점 동작을 바꾼다. 모르는 값은 "늘 받기"로 본다. 다음 확인 때(¼초 안)부터 먹는다.
pub fn set_focus_mode(mode: &str) {
    let idx = FOCUS_MODES.iter().position(|m| *m == mode).unwrap_or(0);
    FOCUS.store(idx as u8, Ordering::Relaxed);
}

/// 설정 화면에서 단축키 칸에 키를 넣는 중인지. 그동안은 단축키를 받지 않는다(OBS 와 같다).
/// 받으면 이미 걸려 있는 조합은 Windows 가 가로채 칸에 들어오지 않고, 걸린 동작이 실행돼 버린다.
static PAUSED: AtomicBool = AtomicBool::new(false);

/// 단축키 스레드의 번호. 상태가 바뀌었을 때 바로 다시 보라고 알리는 데 쓴다.
static THREAD: AtomicU32 = AtomicU32::new(0);

/// 화면이 단축키 칸에 들어가거나 나올 때 부른다.
#[tauri::command]
pub fn hotkeys_pause(on: bool) {
    PAUSED.store(on, Ordering::Relaxed);
    let thread = THREAD.load(Ordering::Relaxed);
    if thread != 0 {
        unsafe {
            PostThreadMessageW(thread, WM_CHECK, 0, 0);
        }
    }
}

/// 지금 단축키를 Windows 에 걸어 둬야 하는지.
fn active() -> bool {
    !PAUSED.load(Ordering::Relaxed) && wanted(FOCUS.load(Ordering::Relaxed), focused())
}

/// 지금 단축키를 받아야 하는지. `focused` 는 이 프로그램의 창이 앞에 있는지다.
fn wanted(mode: u8, focused: bool) -> bool {
    match mode {
        1 => !focused,
        2 => focused,
        _ => true,
    }
}

fn focused() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        // 플러그인 독, 프로젝터, 채팅 창도 이 프로세스의 창이라 "앞에 있다"로 친다.
        pid == GetCurrentProcessId()
    }
}

/// 한 번 등록하는 조합과 거기에 걸린 동작들.
#[derive(Debug, PartialEq, Eq)]
struct Slot {
    mods: u32,
    vk: u32,
    actions: Vec<String>,
}

/// 조합이 같은 것끼리 모은다. 읽지 못한 조합이 있는 동작 이름은 따로 돌려준다.
fn slots(binds: &Binds) -> (Vec<Slot>, Vec<String>) {
    let mut out: Vec<Slot> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    for (action, combos) in binds {
        for combo in combos.iter().filter(|c| !c.trim().is_empty()) {
            let Some((mods, vk)) = parse(combo) else {
                if !unreadable.contains(action) {
                    unreadable.push(action.clone());
                }
                continue;
            };
            match out.iter_mut().find(|s| s.mods == mods && s.vk == vk) {
                Some(slot) => {
                    if !slot.actions.contains(action) {
                        slot.actions.push(action.clone());
                    }
                }
                None => out.push(Slot { mods, vk, actions: vec![action.clone()] }),
            }
        }
    }
    (out, unreadable)
}

/// 설정에 저장된 단축키를 걸 수 있는 모양으로 바꾼다. 예전 이름은 지금 이름으로 옮긴다.
pub fn binds_of(saved: &BTreeMap<String, Combos>) -> Binds {
    crate::actions::migrated(saved.clone())
        .into_iter()
        .map(|(action, combos)| (action, combos.0))
        .collect()
}

pub struct Hotkeys {
    thread_id: u32,
    tx: Sender<(Binds, Sender<Vec<String>>)>,
}

impl Hotkeys {
    pub fn spawn(app: AppHandle) -> Self {
        let (tx, rx) = channel::<(Binds, Sender<Vec<String>>)>();
        let (ready_tx, ready_rx) = channel::<u32>();
        let (fire_tx, fire_rx) = channel::<(Vec<String>, Instant)>();
        // 일하는 스레드: 눌린 키에 걸린 동작을 실행한다.
        std::thread::spawn(move || {
            for (actions, pressed) in fire_rx {
                if pressed.elapsed() < STALE {
                    crate::actions::fire(&app, &actions);
                }
            }
        });
        std::thread::spawn(move || unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // 메시지 줄을 먼저 만들어 두어야 PostThreadMessage 가 닿는다.
            PeekMessageW(&mut msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
            THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
            let _ = ready_tx.send(GetCurrentThreadId());
            // 창 없이 건 타이머는 이 스레드의 메시지 줄로 WM_TIMER 를 보낸다.
            SetTimer(std::ptr::null_mut(), 0, FOCUS_POLL_MS, None);
            let mut bound: Vec<Slot> = Vec::new();
            // 지금 Windows 에 등록해 둔 상태인지.
            let mut on = false;
            // 등록하고, 잡지 못한 조합에 걸린 동작 이름을 돌려준다.
            let register = |bound: &[Slot]| -> Vec<String> {
                let mut failed = Vec::new();
                for (id, slot) in bound.iter().enumerate() {
                    if RegisterHotKey(std::ptr::null_mut(), id as i32, slot.mods | MOD_NOREPEAT, slot.vk) == 0 {
                        for action in &slot.actions {
                            if !failed.contains(action) {
                                failed.push(action.clone());
                            }
                        }
                    }
                }
                failed
            };
            let release = |bound: &[Slot]| {
                for id in 0..bound.len() {
                    UnregisterHotKey(std::ptr::null_mut(), id as i32);
                }
            };
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                match msg.message {
                    WM_HOTKEY => {
                        if let Some(slot) = bound.get(msg.wParam) {
                            let _ = fire_tx.send((slot.actions.clone(), Instant::now()));
                        }
                    }
                    WM_TIMER | WM_CHECK => {
                        let want = active();
                        if want != on {
                            on = want;
                            if on {
                                register(&bound);
                            } else {
                                release(&bound);
                            }
                        }
                    }
                    WM_REBIND => {
                        let Ok((binds, reply)) = rx.try_recv() else {
                            continue;
                        };
                        if on {
                            release(&bound);
                        }
                        let (next, mut failed) = slots(&binds);
                        bound = next;
                        on = active();
                        // 초점 설정 때문에 지금 꺼 둔 상태면 다른 프로그램과 겹치는지는 알 수 없다.
                        if on {
                            for action in register(&bound) {
                                if !failed.contains(&action) {
                                    failed.push(action);
                                }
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
    // 글을 쓸 때 누르지 않는 키(F1~F24, 숫자판, Pause 등)는 하나만으로도 건다.
    (mods != 0 || alone_ok(key)).then_some((mods, key))
}

/// 조합 키 없이 하나만 눌러도 단축키로 삼을 수 있는 키. 설정 화면(`hotkeys.js`)의 규칙과 같아야 한다.
fn alone_ok(key: u32) -> bool {
    (0x70..=0x87).contains(&key) // F1~F24
        || (0x60..=0x6F).contains(&key) // 숫자판
        || matches!(key, 0x13 | 0x91 | 0x2C) // Pause, ScrollLock, PrintScreen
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
        "Backspace" => 0x08,
        "Tab" => 0x09,
        "Enter" => 0x0D,
        "Pause" => 0x13,
        "Space" => 0x20,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "Left" => 0x25,
        "Up" => 0x26,
        "Right" => 0x27,
        "Down" => 0x28,
        "PrintScreen" => 0x2C,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "NumMultiply" => 0x6A,
        "NumAdd" => 0x6B,
        "NumSubtract" => 0x6D,
        "NumDecimal" => 0x6E,
        "NumDivide" => 0x6F,
        "ScrollLock" => 0x91,
        // 글쇠에 찍힌 기호 그대로 적는다(미국 배열 기준). `+` 는 조합을 잇는 글자라 `=` 로 적는다.
        ";" => 0xBA,
        "=" => 0xBB,
        "," => 0xBC,
        "-" => 0xBD,
        "." => 0xBE,
        "/" => 0xBF,
        "`" => 0xC0,
        "[" => 0xDB,
        "\\" => 0xDC,
        "]" => 0xDD,
        "'" => 0xDE,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binds(list: &[(&str, &[&str])]) -> Binds {
        list.iter().map(|(action, combos)| (action.to_string(), combos.iter().map(|c| c.to_string()).collect())).collect()
    }

    #[test]
    fn reads_combos() {
        assert_eq!(parse("Ctrl+Shift+F9"), Some((MOD_CONTROL | MOD_SHIFT, 0x78)));
        assert_eq!(parse("F13"), Some((0, 0x7C)));
        assert_eq!(parse("Alt+Left"), Some((MOD_ALT, 0x25)));
        assert_eq!(parse("Ctrl+["), Some((MOD_CONTROL, 0xDB)));
        assert_eq!(parse("NumAdd"), Some((0, 0x6B)));
        assert_eq!(parse("Num5"), Some((0, 0x65)));
        // 글자 하나만으로는 걸지 않는다.
        for bad in ["A", "5", "Space", "Enter", "Left", "/", "", "Ctrl", "Ctrl+없는키", "F25"] {
            assert_eq!(parse(bad), None, "{bad:?} 는 걸지 않는다");
        }
        // 눌러서 말하기는 글자 하나도 받는다.
        assert_eq!(parse_hold("V"), Some(([false; 3], 0x56)));
        assert_eq!(parse_hold("Ctrl+Space"), Some(([true, false, false], 0x20)));
    }

    #[test]
    fn same_combo_is_registered_once_with_every_action() {
        let (got, unreadable) = slots(&binds(&[
            ("record_start", &["Ctrl+F9", "F8"]),
            ("record_stop", &["Ctrl+F9"]),
            ("screenshot", &["F8", "", "  "]),
            ("stats_reset", &["Q"]),
            ("replay_save", &["Shift+Ctrl+F9"]),
        ]));
        assert_eq!(unreadable, ["stats_reset"]);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], Slot { mods: MOD_CONTROL, vk: 0x78, actions: vec!["record_start".into(), "record_stop".into()] });
        assert_eq!(got[1].actions, ["record_start", "screenshot"]);
        // 조합 키를 적은 순서는 상관없지만, 조합 키가 다르면 다른 조합이다.
        assert_eq!(got[2], Slot { mods: MOD_CONTROL | MOD_SHIFT, vk: 0x78, actions: vec!["replay_save".into()] });
    }

    #[test]
    fn focus_setting_decides_when_keys_are_taken() {
        assert!(wanted(0, true) && wanted(0, false));
        assert!(!wanted(1, true) && wanted(1, false));
        assert!(wanted(2, true) && !wanted(2, false));
        // 모르는 값은 늘 받는다.
        assert!(wanted(9, true) && wanted(9, false));
    }

    #[test]
    fn saved_binds_use_current_names() {
        let saved: BTreeMap<String, Combos> =
            [("toggle_record".to_string(), Combos(vec!["F9".into()]))].into_iter().collect();
        let got = binds_of(&saved);
        assert_eq!(got, binds(&[("record_start", &["F9"]), ("record_stop", &["F9"])]));
    }
}
