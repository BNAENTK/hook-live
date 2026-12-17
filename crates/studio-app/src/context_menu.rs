//! 오른쪽 단추 차림표. 윈도우의 진짜 차림표로 띄운다.
//!
//! 웹 화면 안에 그린 차림표는 미리보기(웹 화면 위에 놓인 자식 창) 뒤로 들어가 보이지 않는다. 그래서
//! OBS 처럼 마우스 자리에 뜨는 운영체제의 차림표를 쓴다. OBS 의 소스 차림표처럼 하위 차림표, 체크 표시,
//! 색 견본(목록 색 표시)을 넣을 수 있다.

use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;
use tauri::image::Image;
use tauri::menu::{
    CheckMenuItem, ContextMenu, IconMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use tauri::{AppHandle, Window, Wry};

use crate::Reply;

/// 이 차림표가 만든 줄의 번호 앞에 붙는 말. 트레이 차림표의 줄과 섞이지 않게 한다.
const PREFIX: &str = "ctx:";

/// 차림표가 닫힌 뒤 "무엇을 골랐다"는 알림이 오기를 기다리는 시간. 고르지 않고 닫았으면 알림이 오지 않는다.
const PICK_WAIT: Duration = Duration::from_millis(400);

/// 색 견본 그림의 한 변(화소).
const SWATCH: u32 = 16;

/// 지금 떠 있는 차림표가 고른 것을 받을 곳.
static WAITING: Mutex<Option<Sender<String>>> = Mutex::new(None);

#[derive(Deserialize)]
pub struct Line {
    /// 고르면 돌려줄 값. 나눔줄과 하위 차림표는 비워 둔다.
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: String,
    /// 오른쪽에 옅게 보여 줄 말(단축키 등).
    #[serde(default)]
    hint: String,
    #[serde(default)]
    separator: bool,
    #[serde(default)]
    disabled: bool,
    /// 체크 표시를 붙일 줄이면 그 상태.
    #[serde(default)]
    checked: Option<bool>,
    /// 앞에 색 견본을 그릴 줄이면 그 색(`#rrggbb`).
    #[serde(default)]
    color: Option<String>,
    /// 있으면 이 줄은 하위 차림표다.
    #[serde(default)]
    items: Option<Vec<Line>>,
}

/// 줄을 붙일 곳: 맨 위 차림표이거나 하위 차림표.
enum Parent<'a> {
    Top(&'a Menu<Wry>),
    Sub(&'a Submenu<Wry>),
}

impl Parent<'_> {
    fn append(&self, item: &dyn IsMenuItem<Wry>) -> tauri::Result<()> {
        match self {
            Parent::Top(menu) => menu.append(item),
            Parent::Sub(menu) => menu.append(item),
        }
    }
}

/// 차림표의 줄을 골랐을 때 불린다. 프로그램을 켤 때 한 번 건다.
pub fn on_event(_: &AppHandle, event: MenuEvent) {
    let Some(id) = event.id().as_ref().strip_prefix(PREFIX) else {
        return;
    };
    if let Some(waiting) = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = waiting.send(id.to_string());
    }
}

/// `#rrggbb` 를 한 색으로 칠한 네모 그림(RGBA)으로. 읽지 못하면 None.
fn swatch_rgba(color: &str) -> Option<Vec<u8>> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    let (r, g, b) = (byte(0)?, byte(2)?, byte(4)?);
    let mut rgba = Vec::with_capacity((SWATCH * SWATCH * 4) as usize);
    for y in 0..SWATCH {
        for x in 0..SWATCH {
            // 밝은 색도 보이게 가장자리 한 줄은 회색으로 둘러 준다.
            let edge = x == 0 || y == 0 || x == SWATCH - 1 || y == SWATCH - 1;
            rgba.extend_from_slice(&if edge { [128, 128, 128, 255] } else { [r, g, b, 255] });
        }
    }
    Some(rgba)
}

fn add(app: &AppHandle, parent: &Parent, line: &Line) -> tauri::Result<()> {
    if line.separator {
        return parent.append(&PredefinedMenuItem::separator(app)?);
    }
    // 탭 뒤의 글자는 윈도우가 오른쪽에 붙여 보여 준다. `&` 는 밑줄 표시로 읽히므로 겹쳐 적는다.
    let label = line.label.replace('&', "&&");
    let text = if line.hint.is_empty() { label } else { format!("{label}\t{}", line.hint.replace('&', "&&")) };
    let enabled = !line.disabled;
    if let Some(items) = &line.items {
        let sub = Submenu::new(app, text, enabled)?;
        for child in items {
            add(app, &Parent::Sub(&sub), child)?;
        }
        return parent.append(&sub);
    }
    let id = format!("{PREFIX}{}", line.id);
    if let Some(checked) = line.checked {
        return parent.append(&CheckMenuItem::with_id(app, id, text, enabled, checked, None::<&str>)?);
    }
    if let Some(rgba) = line.color.as_deref().and_then(swatch_rgba) {
        let icon = Image::new_owned(rgba, SWATCH, SWATCH);
        return parent.append(&IconMenuItem::with_id(app, id, text, enabled, Some(icon), None::<&str>)?);
    }
    parent.append(&MenuItem::with_id(app, id, text, enabled, None::<&str>)?)
}

/// 마우스 자리에 차림표를 띄우고, 고른 줄의 `id` 를 돌려준다. 고르지 않고 닫으면 `None`.
#[tauri::command]
pub async fn context_menu(app: AppHandle, window: Window, items: Vec<Line>) -> Reply<Option<String>> {
    let fail = |e: tauri::Error| format!("차림표를 띄우지 못했습니다: {e}");
    let menu = Menu::new(&app).map_err(fail)?;
    for line in &items {
        add(&app, &Parent::Top(&menu), line).map_err(fail)?;
    }
    let (tx, rx) = channel();
    *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    // 차림표가 닫힐 때까지 여기서 기다린다. 고른 것은 닫힌 뒤에 따로 알려 온다.
    let shown = menu.popup(window);
    let picked = match shown {
        Ok(()) => rx.recv_timeout(PICK_WAIT).ok(),
        Err(_) => None,
    };
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).take();
    shown.map_err(fail)?;
    Ok(picked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swatch_reads_hex_and_rejects_the_rest() {
        let rgba = swatch_rgba("#ff0000").expect("빨강");
        assert_eq!(rgba.len(), (SWATCH * SWATCH * 4) as usize);
        // 가운데 화소는 고른 색, 가장자리는 회색.
        let at = |x: u32, y: u32| &rgba[((y * SWATCH + x) * 4) as usize..][..4];
        assert_eq!(at(8, 8), &[255, 0, 0, 255]);
        assert_eq!(at(0, 0), &[128, 128, 128, 255]);
        assert!(swatch_rgba("ff0000").is_none());
        assert!(swatch_rgba("#ff00").is_none());
        assert!(swatch_rgba("#gg0000").is_none());
        assert!(swatch_rgba("#가나").is_none());
    }

    #[test]
    fn nested_lines_deserialize() {
        let lines: Vec<Line> = serde_json::from_str(
            r##"[{"label":"순서","items":[{"id":"up","label":"위로"},{"separator":true}]},
                {"id":"c","label":"빨강","color":"#ff0000"},{"id":"k","label":"잠금","checked":true}]"##,
        )
        .unwrap();
        assert_eq!(lines[0].items.as_ref().map(Vec::len), Some(2));
        assert_eq!(lines[1].color.as_deref(), Some("#ff0000"));
        assert_eq!(lines[2].checked, Some(true));
    }
}
