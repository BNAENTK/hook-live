//! The main WebView owns the controls. Its same-origin popups only host moved DOM nodes.
use crate::{settings, AppState};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use tauri::{
    webview::NewWindowResponse, AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize,
    WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent,
};

const PREFIX: &str = "studio-dock-";

fn title(id: &str) -> Option<&'static str> {
    Some(match id {
        "channels" => "송출 대상",
        "transitions" => "장면 전환",
        "outputs" => "녹화 · 출력 도구",
        "overlays" => "유케 오버레이",
        "properties" => "소스 설정",
        "scenes" => "장면",
        "sources" => "소스",
        "mixer" => "오디오 믹서",
        _ => return None,
    })
}

fn dock_id(url: &tauri::Url) -> Option<&str> {
    if url.scheme() != "http"
        || url.host_str() != Some("tauri.localhost")
        || url.port().is_some()
        || url.path() != "/dock.html"
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.query()?
        .strip_prefix("id=")
        .filter(|id| title(id).is_some())
}

pub fn create_main(app: &tauri::App) -> tauri::Result<()> {
    let handle = app.handle().clone();
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|c| c.label == "main")
        .expect("main");
    WebviewWindowBuilder::from_config(app, config)?
        .on_new_window(move |url, features| {
            let Some(id) = dock_id(&url) else {
                return NewWindowResponse::Deny;
            };
            let label = format!("{PREFIX}{id}");
            if handle.get_webview_window(&label).is_some()
                || handle.state::<AppState>().closing.load(Ordering::Relaxed)
            {
                return NewWindowResponse::Deny;
            }
            let (width, height) = match id {
                "mixer" => (550., 340.),
                "properties" => (420., 610.),
                "outputs" | "overlays" | "transitions" => (370., 245.),
                _ => (380., 380.),
            };
            let allowed = url.clone();
            let built = WebviewWindowBuilder::new(
                &handle,
                label,
                WebviewUrl::External("about:blank".parse().unwrap()),
            )
            .window_features(features)
            .on_navigation(move |u| u == &allowed || u.as_str() == "about:blank")
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .title(format!("{} · HooK Live", title(id).unwrap()))
            .visible(false)
            .focused(false)
            .resizable(true)
            .min_inner_size(290., 165.)
            .inner_size(width, height)
            .center()
            .build();
            match built {
                Ok(window) => NewWindowResponse::Create { window },
                Err(e) => {
                    log::warn!("도크 창 생성 실패 {id}: {e}");
                    NewWindowResponse::Deny
                }
            }
        })
        .build()?;
    Ok(())
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Bounds {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

impl Bounds {
    // Keep the title bar reachable even after changing resolution or unplugging a monitor.
    fn fits(&self, x: i32, y: i32, w: u32, h: u32) -> bool {
        let dx = self.x as i64 - x as i64;
        let dy = self.y as i64 - y as i64;
        self.w >= 280
            && self.h >= 140
            && self.w <= w
            && self.h <= h
            && dx >= -12
            && dx + 200 <= w as i64
            && dy >= 0
            && dy + 64 <= h as i64
    }
}

fn file(win: &WebviewWindow) -> std::path::PathBuf {
    win.state::<AppState>()
        .dirs
        .home
        .join(format!("{}.json", win.label()))
}

fn current_bounds(win: &WebviewWindow) -> Option<Bounds> {
    if win.is_minimized().unwrap_or(true) || win.is_maximized().unwrap_or(true) {
        return None;
    }
    let p = win.outer_position().ok()?;
    let s = win.inner_size().ok()?;
    Some(Bounds {
        x: p.x,
        y: p.y,
        w: s.width,
        h: s.height,
    })
}

fn remember(win: &WebviewWindow) {
    if let Some(b) = current_bounds(win) {
        if let Err(e) = settings::write_json(&file(win), &b) {
            log::warn!("도크 위치 저장 실패: {e}");
        }
    }
}

fn previous(win: &WebviewWindow) -> Option<Bounds> {
    serde_json::from_slice(&std::fs::read(file(win)).ok()?).ok()
}

fn restore(win: &WebviewWindow, bounds: Option<Bounds>) {
    let Some(b) = bounds.or_else(|| previous(win)) else {
        return;
    };
    if win
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .any(|m| {
            let r = m.work_area();
            b.fits(r.position.x, r.position.y, r.size.width, r.size.height)
        })
    {
        let _ = win.set_position(PhysicalPosition::new(b.x, b.y));
        let _ = win.set_size(PhysicalSize::new(b.w, b.h));
    } else {
        let _ = win.center();
    }
}

// Use the physical pointer and client origin so a drag can cross monitors with different DPI.
#[tauri::command]
pub fn dock_cursor(window: WebviewWindow) -> Option<[f64; 4]> {
    if window.label() != "main" {
        return None;
    }
    let pos = window.cursor_position().ok()?;
    let origin = window.inner_position().ok()?;
    let scale = window.scale_factor().ok()?;
    Some([
        (pos.x - origin.x as f64) / scale,
        (pos.y - origin.y as f64) / scale,
        pos.x,
        pos.y,
    ])
}

#[tauri::command]
pub fn dock_positions(window: WebviewWindow) -> std::collections::HashMap<String, Bounds> {
    let mut map = std::collections::HashMap::new();
    if window.label() == "main" {
        for (name, win) in window.app_handle().webview_windows() {
            if let Some(id) = name.strip_prefix(PREFIX) {
                if let Some(b) = current_bounds(&win).or_else(|| previous(&win)) {
                    map.insert(id.to_owned(), b);
                }
            }
        }
    }
    map
}

fn position_at(win: &WebviewWindow, [x, y]: [i32; 2]) {
    let Ok(Some(m)) = win.monitor_from_point(x as f64, y as f64) else {
        return;
    };
    let r = m.work_area();
    let Ok(size) = win.outer_size() else { return };
    let axis = |p: i32, delta: i32, start: i32, available: u32, size: u32| {
        p.saturating_sub(delta).clamp(
            start,
            start.saturating_add_unsigned(available.saturating_sub(size)),
        )
    };
    let _ = win.set_position(PhysicalPosition::new(
        axis(x, 60, r.position.x, r.size.width, size.width),
        axis(y, 15, r.position.y, r.size.height, size.height),
    ));
}

#[tauri::command]
pub fn dock_window(
    window: WebviewWindow,
    id: String,
    action: String,
    bounds: Option<Bounds>,
    point: Option<[i32; 2]>,
) -> Result<(), String> {
    if window.label() != "main" || title(&id).is_none() {
        return Err("잘못된 도크".into());
    }
    if action == "main" {
        crate::show_main(window.app_handle());
        return Ok(());
    }
    let win = window
        .get_webview_window(&format!("{PREFIX}{id}"))
        .ok_or("도크 창이 없습니다")?;
    match action.as_str() {
        "show" | "locate" | "layout" => {
            if action != "show" {
                let _ = win.unminimize();
                let _ = win.unmaximize();
            }
            if action == "locate" {
                let _ = win.center();
            } else {
                restore(&win, bounds);
                if let Some(pos) = point {
                    position_at(&win, pos);
                }
            }
            win.show().map_err(|e| e.to_string())?;
            let _ = win.set_focus();
        }
        "attach" => {
            if win.is_visible().unwrap_or(false) {
                remember(&win);
            }
            win.destroy().map_err(|e| e.to_string())?;
        }
        _ => return Err("잘못된 창 동작".into()),
    }
    Ok(())
}

pub fn on_event(window: &Window, event: &WindowEvent) {
    let Some(id) = window
        .label()
        .strip_prefix(PREFIX)
        .filter(|id| title(id).is_some())
    else {
        return;
    };
    if let WindowEvent::CloseRequested { api, .. } = event {
        if !window.state::<AppState>().closing.load(Ordering::Relaxed) {
            // Reparent the live controls before WebView2 tears down the child document.
            if window.emit_to("main", "dock-attach", id).is_ok() {
                api.prevent_close();
            }
        }
    }
}

pub fn shutdown(app: &AppHandle) {
    for (name, win) in app.webview_windows() {
        if name.starts_with(PREFIX) && win.is_visible().unwrap_or(false) {
            remember(&win);
            let _ = win.hide();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_local_docks() {
        let ok = "http://tauri.localhost/dock.html?id=sources";
        assert_eq!(dock_id(&ok.parse().unwrap()), Some("sources"));
        for bad in [
            "http://tauri.localhost/dock.html?id=other",
            "http://tauri.localhost/other.html?id=mixer",
            "https://example.com/dock.html?id=mixer",
            "http://tauri.localhost/dock.html?id=sources&next=other",
        ] {
            assert!(dock_id(&bad.parse().unwrap()).is_none());
        }
    }
    #[test]
    fn monitor_changes() {
        let b = Bounds {
            x: -1720,
            y: 50,
            w: 360,
            h: 520,
        };
        assert!(b.fits(-1920, 0, 1920, 1080));
        assert!(!b.fits(0, 0, 1920, 1080));
        assert!(!b.fits(-1920, 100, 1920, 1080));
        assert!(!b.fits(i32::MAX, i32::MIN, 1920, 1080));
    }
}
