//! 다른 사람이 만든 OBS 플러그인을 불러온다.
//!
//! OBS 에 딸려 오는 플러그인은 libobs-wrapper 가 엔진을 켤 때 실행 폴더의 `obs-plugins` 에서 불러온다.
//! 여기서는 그 밖의 플러그인을 찾는다. 폴더 모양은 OBS 와 같다.
//!
//! ```text
//! <플러그인 폴더>\<이름>\bin\64bit\<이름>.dll
//! <플러그인 폴더>\<이름>\data\…
//! ```
//!
//! 찾는 곳은 둘이다: `%APPDATA%\HooK Live\plugins` 와, OBS 가 쓰는 `%ProgramData%\obs-studio\plugins`.
//!
//! OBS 에 딸려 오는 플러그인 가운데 Qt 화면에 붙는 것(obs-websocket, frontend-tools, obs-vst, 캡처 카드
//! 출력 화면)은 실행 폴더의 `obs-plugins\qt` 에 따로 두고 여기서 불러온다. libobs-wrapper 는 플러그인을
//! 제 스레드에서 불러오는데, Qt 로 만든 창과 객체는 만든 스레드에 매이기 때문이다.
//!
//! 플러그인은 모두 화면 스레드([`crate::ui`])에서 불러온다. OBS 도 그렇게 한다. Qt 화면(`Qt6Widgets`,
//! `Qt6Gui`)을 쓰는 플러그인은 그 스레드에 Qt 가 떠 있을 때만 불러온다. Qt 가 없는데 창을 만들면
//! 프로그램이 통째로 죽으므로, DLL 을 열기 전에 파일을 읽어 걸러 낸다. Qt 5 로 만든 플러그인은 받지 않는다
//! (OBS 28 부터 Qt 6 이다).
//! 불러오다가 프로그램이 죽은 플러그인은 다음에 켤 때 건너뛴다(`loading.txt` 표시 파일).

use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Mutex;

use serde::Serialize;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

use crate::raw::{cs, obs, st};

#[derive(Serialize, Clone)]
pub struct PluginInfo {
    /// DLL 파일 이름에서 확장자를 뗀 것.
    pub name: String,
    pub path: String,
    /// builtin: 이 프로그램에 딸려 온 것, hook: 이 프로그램의 플러그인 폴더, obs: OBS 의 플러그인 폴더
    pub origin: &'static str,
    /// loaded, refused(Qt 화면이 필요한데 없음), blocked(전에 불러오다 죽음), failed,
    /// skipped(안전 모드나 "딸린 플러그인만"으로 켜서 건너뜀)
    pub state: &'static str,
    /// 불러오지 못한 까닭. 불러왔으면 플러그인이 스스로 적은 설명.
    pub note: String,
}

/// 이 프로그램의 플러그인 폴더.
pub fn dir(home: &Path) -> PathBuf {
    home.join("plugins")
}

fn blocked_file(home: &Path) -> PathBuf {
    dir(home).join("blocked.txt")
}

fn marker_file(home: &Path) -> PathBuf {
    dir(home).join("loading.txt")
}

fn read_blocked(home: &Path) -> Vec<String> {
    std::fs::read_to_string(blocked_file(home))
        .map(|text| text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_lowercase).collect())
        .unwrap_or_default()
}

fn write_blocked(home: &Path, list: &[String]) {
    if let Err(e) = std::fs::write(blocked_file(home), list.join("\n")) {
        log::warn!("막아 둔 플러그인 목록을 적지 못했다: {e}");
    }
}

/// 막아 둔 플러그인을 다음에 켤 때 다시 불러오게 한다.
pub fn unblock(home: &Path, name: &str) {
    let name = name.to_lowercase();
    let list: Vec<String> = read_blocked(home).into_iter().filter(|n| *n != name).collect();
    write_blocked(home, &list);
}

/// Qt 화면 라이브러리를 들이는 DLL 인지. 들여오는 DLL 이름은 파일 안에 글자 그대로 적혀 있다.
fn needs_qt_ui(file: &Path) -> std::io::Result<Option<&'static str>> {
    let bytes = std::fs::read(file)?;
    let lower: Vec<u8> = bytes.iter().map(u8::to_ascii_lowercase).collect();
    let has = |needle: &[u8]| lower.windows(needle.len()).any(|w| w == needle);
    for (needle, label) in [
        (&b"qt6widgets"[..], "Qt6Widgets"),
        (&b"qt6gui"[..], "Qt6Gui"),
        (&b"qt5widgets"[..], "Qt5Widgets"),
        (&b"qt5gui"[..], "Qt5Gui"),
    ] {
        if has(needle) {
            return Ok(Some(label));
        }
    }
    Ok(None)
}

struct Found {
    name: String,
    dll: PathBuf,
    data: PathBuf,
    origin: &'static str,
}

fn scan(root: &Path, origin: &'static str, out: &mut Vec<Found>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let folder = entry.path();
        let Ok(bins) = std::fs::read_dir(folder.join("bin").join("64bit")) else {
            continue;
        };
        for bin in bins.flatten() {
            let dll = bin.path();
            if !dll.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
                continue;
            }
            let Some(name) = dll.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
                continue;
            };
            out.push(Found {
                name,
                dll,
                data: folder.join("data"),
                origin,
            });
        }
    }
}

/// 이 프로그램에 딸려 온, Qt 화면에 붙는 플러그인. DLL 은 `obs-plugins\qt` 에, 자료는 다른 내장
/// 플러그인과 같이 `data\obs-plugins\<이름>` 에 있다.
fn scan_bundled(beside: &Path, out: &mut Vec<Found>) {
    let Ok(entries) = std::fs::read_dir(beside.join("obs-plugins").join("qt")) else {
        return;
    };
    let mut list: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    list.sort();
    for dll in list {
        if !dll.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
            continue;
        }
        let Some(name) = dll.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        out.push(Found {
            data: beside.join("data").join("obs-plugins").join(&name),
            name,
            dll,
            origin: "builtin",
        });
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 이 프로그램에 딸려 온 Qt 플러그인 가운데 불러온 것: (libobs 의 모듈 객체, `obs_module_unload` 주소).
/// 닫을 때 화면 스레드에서 내리려고 적어 둔다([`unload_ui_modules`]).
static UI_MODULES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

unsafe fn export(dll: &Path, name: &std::ffi::CStr) -> Option<usize> {
    let handle = GetModuleHandleW(wide(&dll.display().to_string()).as_ptr());
    if handle.is_null() {
        return None;
    }
    GetProcAddress(handle, name.as_ptr() as *const u8).map(|f| f as usize)
}

/// 플러그인의 `obs_module_post_load` 를 부른다. OBS 는 모든 플러그인을 불러온 뒤에 한 번씩 부른다.
/// 플러그인은 이때 다른 플러그인에 말을 건다(예: obs-websocket 에 제 요청을 등록한다).
unsafe fn post_load(dll: &Path) {
    if let Some(post) = export(dll, c"obs_module_post_load") {
        let post: unsafe extern "C" fn() = std::mem::transmute(post);
        if dll.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("sl-browser-plugin")) {
            crate::frontend::streamlabs_post_load(post);
        } else {
            post();
        }
    }
}

unsafe extern "C" fn unloaded() {}

/// 딸려 온 Qt 플러그인을 화면 스레드에서 내린다. libobs 를 내리기 전에, 화면 스레드가 살아 있을 때 부른다.
///
/// libobs 는 꺼질 때 제 스레드에서 플러그인을 내리는데, 플러그인은 그때 제 창과 타이머를 지운다. Qt 는
/// 그것을 만든 스레드에서 지우기를 바란다(OBS 에서는 둘이 같은 스레드다). 그래서 여기서 먼저 내리고,
/// libobs 가 한 번 더 내리지 않게 모듈 객체에 적힌 `unload` 주소를 빈 함수로 바꿔 둔다. 그 칸은 객체
/// 앞쪽에서 플러그인의 `obs_module_unload` 주소와 똑같은 값을 찾아 정한다. 못 찾으면 건드리지 않는다
/// (그러면 전처럼 libobs 가 내린다).
pub(crate) fn unload_ui_modules() {
    let list = std::mem::take(&mut *UI_MODULES.lock().unwrap_or_else(|e| e.into_inner()));
    if list.is_empty() {
        return;
    }
    let total = list.len();
    let mut done = 0;
    crate::ui::run_sync(|| unsafe {
        // 불러온 순서의 거꾸로 내린다.
        for (module, unload) in list.into_iter().rev() {
            let slots = module as *mut usize;
            // `struct obs_module` 은 포인터 칸이 18개를 넘는다. unload 는 그 앞쪽(8번째쯤)에 있다.
            let Some(at) = (0..12).find(|i| *slots.add(*i) == unload) else {
                continue;
            };
            *slots.add(at) = unloaded as *const () as usize;
            let unload: unsafe extern "C" fn() = std::mem::transmute(unload);
            unload();
            done += 1;
        }
    });
    if done < total {
        log::warn!("Qt 플러그인 {total}개 가운데 {done}개만 화면 스레드에서 내렸다. 나머지는 libobs 가 내린다");
    } else {
        log::info!("Qt 플러그인 {done}개를 화면 스레드에서 내렸다");
    }
}

/// 플러그인 하나를 불러온다. 실패하면 까닭을 돌려준다.
unsafe fn load_one(found: &Found) -> Result<String, String> {
    let streamlabs = found.name.eq_ignore_ascii_case("sl-browser-plugin");
    if streamlabs {
        if found.origin != "hook" {
            return Err("HooK Live 틱톡 연결 화면에서 호환되는 Streamlabs를 설치하세요.".into());
        }
        let bin = found.dll.parent().ok_or("Streamlabs 폴더가 없습니다.")?;
        for file in ["sl-browser.exe", "sl-browser-page.exe", "platforms/qwindows.dll", "icudtl.dat", "resources.pak"] {
            if !bin.join(file).is_file() {
                return Err(format!("Streamlabs 실행 파일 또는 화면 구성 파일이 없습니다. {file}"));
            }
        }
    }
    let (Some(dll), Some(data)) = (found.dll.to_str(), found.data.to_str()) else {
        return Err("경로를 글자로 바꿀 수 없습니다.".into());
    };
    // libobs 는 경로의 마지막 `/` 뒤를 플러그인 이름으로 삼는다. `\` 로 주면 경로 전체가 이름이 되어
    // 플러그인의 설정 폴더가 엉뚱한 곳에 생긴다.
    let (dll, data) = (&dll.replace('\\', "/"), &data.replace('\\', "/"));
    let mut module: *mut obs::obs_module_t = ptr::null_mut();
    let code = obs::obs_open_module(&mut module, cs(dll).as_ptr(), cs(data).as_ptr());
    if code != obs::MODULE_SUCCESS as i32 || module.is_null() {
        return Err(match code {
            obs::MODULE_FILE_NOT_FOUND => "DLL 을 열지 못했습니다. 이 플러그인이 쓰는 다른 DLL 이 없을 수 있습니다.".into(),
            obs::MODULE_MISSING_EXPORTS => "OBS 플러그인이 아닙니다.".into(),
            obs::MODULE_INCOMPATIBLE_VER => "이 프로그램의 OBS 엔진보다 새 판에 맞춰 만든 플러그인입니다.".into(),
            obs::MODULE_HARDCODED_SKIP => "OBS 가 불러오지 않기로 정해 둔 플러그인입니다.".into(),
            _ => format!("불러오지 못했습니다(코드 {code})."),
        });
    }
    if !obs::obs_init_module(module) {
        return Err("플러그인이 시작을 거절했습니다(필요한 장치나 프로그램이 없을 수 있습니다).".into());
    }
    if streamlabs {
        crate::frontend::prepare_streamlabs_controls()?;
    }
    // frontend-tools 는 먼저 내리지 않는다. 그 플러그인은 내려갈 때 스크립트 기능을 통째로 내리는데,
    // 영상 스레드가 도는 중에 그러면 Python 의 틱 콜백이 방금 없어진 잠금을 잡아 프로그램이 죽는다
    // (충돌 기록으로 확인했다). libobs 는 영상 스레드를 멈춘 뒤에 플러그인을 내리므로 거기에 맡긴다.
    // 이 플러그인의 창은 그 전에, 끝낸다는 알림(`OBS_FRONTEND_EVENT_EXIT`)을 받을 때 스스로 지운다.
    // Streamlabs도 Qt에서 만든 창과 보조 프로세스를 UI 루프가 살아 있을 때 정리한다.
    if streamlabs || (found.origin == "builtin" && found.name != "frontend-tools") {
        if let Some(unload) = export(&found.dll, c"obs_module_unload") {
            UI_MODULES.lock().unwrap_or_else(|e| e.into_inner()).push((module as usize, unload));
        }
    }
    let about = st(obs::obs_get_module_description(module));
    let title = st(obs::obs_get_module_name(module));
    Ok(match (title.is_empty(), about.is_empty()) {
        (false, false) => format!("{title} — {about}"),
        (false, true) => title,
        _ => about,
    })
}

/// 플러그인 폴더를 훑어 불러온다. `obs_too` 면 OBS 의 플러그인 폴더도 본다.
pub(crate) fn load_all(home: &Path, obs_too: bool) -> Vec<PluginInfo> {
    let own = dir(home);
    if let Err(e) = std::fs::create_dir_all(&own) {
        log::warn!("플러그인 폴더를 만들지 못했다: {e}");
    }
    let mut blocked = read_blocked(home);
    // 지난번에 불러오다 프로그램이 죽었으면 표시 파일이 남아 있다.
    let marker = marker_file(home);
    if let Ok(name) = std::fs::read_to_string(&marker) {
        let name = name.trim().to_lowercase();
        if !name.is_empty() && !blocked.contains(&name) {
            log::warn!("플러그인 '{name}' 을 불러오다 프로그램이 꺼졌었다. 이제부터 건너뛴다.");
            blocked.push(name);
            write_blocked(home, &blocked);
        }
        let _ = std::fs::remove_file(&marker);
    }

    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let qt = crate::ui::qt_ready();
    let mode = crate::startup::plugin_mode();
    let mut found = Vec::new();
    if let Some(beside) = &beside {
        scan_bundled(beside, &mut found);
    }
    scan(&own, "hook", &mut found);
    if obs_too {
        if let Some(base) = std::env::var_os("ProgramData") {
            scan(&PathBuf::from(base).join("obs-studio").join("plugins"), "obs", &mut found);
        }
    }
    // 이 프로그램에 이미 들어 있는 플러그인과 같은 파일은 다시 불러오지 않는다(소스 종류가 겹친다).
    let builtin = beside.as_ref().map(|d| d.join("obs-plugins").join("64bit"));
    let mut seen: Vec<String> = Vec::new();
    let mut loaded: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for item in found {
        let key = item.name.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        if builtin.as_ref().is_some_and(|dir| dir.join(format!("{}.dll", item.name)).exists()) {
            continue;
        }
        seen.push(key.clone());
        let mut info = PluginInfo {
            name: item.name.clone(),
            path: item.dll.display().to_string(),
            origin: item.origin,
            state: "failed",
            note: String::new(),
        };
        if !crate::startup::allows(mode, item.origin, &item.name) {
            // 안전 모드나 "딸린 플러그인만"으로 켰을 때는 DLL 을 열어 보지도 않는다.
            info.state = "skipped";
            info.note = if mode == crate::startup::PluginMode::Safe {
                "안전 모드로 켜서 불러오지 않았습니다.".into()
            } else {
                "딸린 플러그인만 불러오도록 켜서 불러오지 않았습니다.".into()
            };
        } else if blocked.contains(&key) {
            info.state = "blocked";
            info.note = "지난번에 이 플러그인을 불러오다 프로그램이 꺼져서 막아 두었습니다.".into();
        } else {
            match needs_qt_ui(&item.dll) {
                Err(e) => info.note = format!("파일을 읽지 못했습니다: {e}"),
                Ok(Some(lib)) if lib.starts_with("Qt5") => {
                    info.state = "refused";
                    info.note = format!("옛 OBS(27 이하, {lib})에 맞춰 만든 플러그인입니다. OBS 28 이상용으로 받아 주세요.");
                }
                Ok(Some(lib)) if !qt => {
                    info.state = "refused";
                    info.note = format!("OBS 화면(Qt, {lib})에 붙는 플러그인인데 Qt 화면을 띄우지 못해 불러오지 않습니다.");
                }
                Ok(_) => {
                    let _ = std::fs::write(&marker, &key);
                    // OBS 처럼 화면 스레드에서 불러온다. 플러그인이 이때 창과 메뉴 항목을 만든다.
                    match crate::ui::run_sync(|| unsafe { load_one(&item) }) {
                        Ok(note) => {
                            info.state = "loaded";
                            info.note = note;
                            loaded.push(item.dll.clone());
                        }
                        Err(why) => info.note = why,
                    }
                    let _ = std::fs::remove_file(&marker);
                }
            }
        }
        log::info!("플러그인 {}: {} ({})", info.name, info.state, info.note);
        out.push(info);
    }
    if !loaded.is_empty() {
        // OBS 처럼 다 불러온 뒤에 한 번씩 부른다. 엔진이 켜질 때 먼저 올라온 내장 플러그인은 이미 한 번
        // 불렸다. 그 가운데 웹 페이지 소스(obs-browser)는 그때 obs-websocket 을 찾다가 없어서 그만두었으므로
        // 한 번 더 불러 준다(그 플러그인의 post_load 는 obs-websocket 에 요청 하나를 등록하는 일뿐이다).
        crate::ui::run_sync(|| unsafe {
            for dll in &loaded {
                post_load(dll);
            }
            if let Some(browser) = builtin.as_ref().map(|d| d.join("obs-browser.dll")) {
                post_load(&browser);
            }
        });
    }
    out
}

/// 등록된 입력 소스 종류 전부: (지금 쓰는 판의 이름, 판 번호를 뗀 이름).
pub(crate) fn input_types() -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let mut idx = 0;
        loop {
            let (mut id, mut plain) = (ptr::null(), ptr::null());
            if !obs::obs_enum_input_types2(idx, &mut id, &mut plain) {
                break;
            }
            out.push((st(id), st(plain)));
            idx += 1;
        }
    }
    out
}
