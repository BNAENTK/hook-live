//! 뒤에서 계속 지켜보는 일: 눌러서 말하기 키, 맨 앞에 나온 창.
//!
//! 눌러서 말하기는 키를 가로채지 않고 눌려 있는지만 본다. 그래서 채팅을 치는 중에도
//! 글자가 그대로 들어간다. 맨 앞 창은 화면이 켜 달라고 했을 때만 본다(자동 장면 전환용).

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

use crate::{with_engine, win, AppState};

const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;

/// 키 조합을 숫자 하나로 접는다. 0 이면 안 쓴다.
pub fn pack(combo: &str) -> u32 {
    match crate::hotkeys::parse_hold(combo) {
        Some((mods, vk)) => vk | (mods[0] as u32) << 16 | (mods[1] as u32) << 17 | (mods[2] as u32) << 18,
        None => 0,
    }
}

pub(crate) fn held(packed: u32) -> bool {
    let vk = packed & 0xFFFF;
    vk != 0
        && win::key_down(vk)
        && (packed & 1 << 16 == 0 || win::key_down(VK_CONTROL))
        && (packed & 1 << 17 == 0 || win::key_down(VK_SHIFT))
        && (packed & 1 << 18 == 0 || win::key_down(VK_MENU))
}

pub fn emit_foreground(app: &AppHandle) -> Option<(String, String)> {
    let now = win::foreground()?;
    let _ = app.emit("foreground", json!({ "title": now.0, "exe": now.1 }));
    Some(now)
}

pub fn spawn(app: AppHandle) {
    std::thread::spawn(move || {
        let mut talking = false;
        // 소스마다 따로 건 눌러서 말하기·눌러서 음소거 키.
        let mut holds = crate::mixer_more::HoldWatch::default();
        let mut last: Option<(String, String)> = None;
        let mut tick = 0u32;
        loop {
            std::thread::sleep(Duration::from_millis(30));
            let state = app.state::<AppState>();
            if state.closing.load(Ordering::SeqCst) {
                break;
            }
            let down = held(state.ptt_key.load(Ordering::Relaxed));
            if down != talking {
                talking = down;
                if with_engine(&state, |e| Ok(e.push_to_talk(down))).unwrap_or(false) {
                    let _ = app.emit("engine-changed", ());
                }
            }
            holds.tick(&app, &state);
            tick = tick.wrapping_add(1);
            if tick % 16 != 0 {
                continue;
            }
            if !state.foreground.load(Ordering::Relaxed) {
                last = None;
            } else if win::foreground() != last {
                last = emit_foreground(&app);
            }
        }
    });
}
