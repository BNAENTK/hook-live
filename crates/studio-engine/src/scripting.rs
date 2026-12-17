//! OBS 스크립트(Lua, Python)를 돌린다.
//!
//! OBS 의 스크립트 기능은 `obs-scripting.dll` 에 들어 있고, OBS 에서는 "도구 → 스크립트" 창이 이것을
//! 부른다. 여기서는 그 DLL 을 직접 불러 같은 일을 한다. 스크립트가 쓰는 `obslua` 모듈(`obslua.dll`)은
//! 실행 파일 옆에 둔다. LuaJIT 이 실행 파일 폴더에서 모듈을 찾기 때문이다.
//!
//! Python 스크립트는 사용자가 Python 을 따로 설치하고 그 폴더를 알려 줘야 돈다(OBS 와 같다).

use std::collections::VecDeque;
use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, bail};
use serde::Serialize;
use serde_json::Value;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::props::{self, PropsDto};
use crate::raw::{cs, obs, st, Data};

type ScriptPtr = *mut c_void;
type LogFn = unsafe extern "C" fn(param: *mut c_void, script: ScriptPtr, level: i32, msg: *const c_char);

/// `obs-scripting.dll` 에서 쓰는 함수들.
struct Api {
    load: unsafe extern "C" fn() -> bool,
    unload: unsafe extern "C" fn(),
    set_log: unsafe extern "C" fn(Option<LogFn>, *mut c_void),
    load_python: unsafe extern "C" fn(*const c_char) -> bool,
    python_loaded: unsafe extern "C" fn() -> bool,
    create: unsafe extern "C" fn(*const c_char, *mut obs::obs_data_t) -> ScriptPtr,
    destroy: unsafe extern "C" fn(ScriptPtr),
    description: unsafe extern "C" fn(ScriptPtr) -> *const c_char,
    properties: unsafe extern "C" fn(ScriptPtr) -> *mut obs::obs_properties_t,
    save: unsafe extern "C" fn(ScriptPtr) -> *mut obs::obs_data_t,
    settings: unsafe extern "C" fn(ScriptPtr) -> *mut obs::obs_data_t,
    update: unsafe extern "C" fn(ScriptPtr, *mut obs::obs_data_t),
    loaded: unsafe extern "C" fn(ScriptPtr) -> bool,
    reload: unsafe extern "C" fn(ScriptPtr) -> bool,
}

extern "C" {
    /// C 런타임의 환경 변수를 바꾼다. Python 이 `getenv` 로 읽으므로 Win32 함수로는 안 보인다.
    fn _wputenv_s(name: *const u16, value: *const u16) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

impl Api {
    unsafe fn open() -> anyhow::Result<Self> {
        let dll = exe_dir()
            .map(|d| d.join("obs-scripting.dll"))
            .filter(|p| p.exists())
            .ok_or_else(|| anyhow!("스크립트 기능 파일(obs-scripting.dll)이 프로그램 폴더에 없습니다."))?;
        let module = LoadLibraryW(wide(&dll.display().to_string()).as_ptr());
        if module.is_null() {
            bail!("스크립트 기능 파일(obs-scripting.dll)을 열지 못했습니다.");
        }
        macro_rules! get {
            ($name:literal) => {{
                let found = GetProcAddress(module, concat!($name, "\0").as_ptr())
                    .ok_or_else(|| anyhow!("obs-scripting.dll 에 {} 가 없습니다.", $name))?;
                std::mem::transmute(found)
            }};
        }
        Ok(Self {
            load: get!("obs_scripting_load"),
            unload: get!("obs_scripting_unload"),
            set_log: get!("obs_scripting_set_log_callback"),
            load_python: get!("obs_scripting_load_python"),
            python_loaded: get!("obs_scripting_python_loaded"),
            create: get!("obs_script_create"),
            destroy: get!("obs_script_destroy"),
            description: get!("obs_script_get_description"),
            properties: get!("obs_script_get_properties"),
            save: get!("obs_script_save"),
            settings: get!("obs_script_get_settings"),
            update: get!("obs_script_update"),
            loaded: get!("obs_script_loaded"),
            reload: get!("obs_script_reload"),
        })
    }
}

/// 스크립트가 남긴 말(print, 오류). 최근 것만 둔다.
static LOG: Mutex<VecDeque<(usize, String)>> = Mutex::new(VecDeque::new());
const LOG_KEEP: usize = 400;

unsafe extern "C" fn on_log(_param: *mut c_void, script: ScriptPtr, level: i32, msg: *const c_char) {
    let text = st(msg);
    // libobs 의 등급: 100 오류, 200 경고, 300 정보, 400 자세히.
    let line = match level {
        l if l <= 100 => format!("[오류] {text}"),
        l if l <= 200 => format!("[경고] {text}"),
        _ => text,
    };
    log::info!("스크립트: {line}");
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if log.len() >= LOG_KEEP {
        log.pop_front();
    }
    log.push_back((script as usize, line));
}

struct Script {
    ptr: ScriptPtr,
    path: String,
}

#[derive(Serialize)]
pub struct ScriptDto {
    pub path: String,
    pub file: String,
    pub description: String,
    /// 스크립트가 오류 없이 올라왔는지.
    pub loaded: bool,
    /// lua, python
    pub lang: &'static str,
}

pub(crate) struct Scripting {
    api: Api,
    scripts: Vec<Script>,
}

fn lang_of(path: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "lua" => Some("lua"),
        "py" => Some("python"),
        _ => None,
    }
}

impl Scripting {
    pub fn start() -> anyhow::Result<Self> {
        unsafe {
            let api = Api::open()?;
            (api.set_log)(Some(on_log), std::ptr::null_mut());
            if !(api.load)() {
                bail!("스크립트 기능을 시작하지 못했습니다.");
            }
            Ok(Self { api, scripts: Vec::new() })
        }
    }

    /// Python 을 쓸 수 있게 한다. `dir` 은 `python3x.dll` 이 있는 Python 설치 폴더다.
    pub fn enable_python(&mut self, dir: &str) -> anyhow::Result<()> {
        unsafe {
            if (self.api.python_loaded)() {
                return Ok(());
            }
            if !Path::new(dir).is_dir() {
                bail!("Python 폴더가 없습니다: {dir}");
            }
            // `obspython` 모듈이 있는 곳을 Python 이 찾게 한다.
            if let Some(modules) = exe_dir().map(|d| d.join("data").join("obs-scripting").join("64bit")) {
                _wputenv_s(wide("PYTHONPATH").as_ptr(), wide(&modules.display().to_string()).as_ptr());
            }
            if !(self.api.load_python)(cs(dir).as_ptr()) {
                bail!("Python 을 불러오지 못했습니다. 고른 폴더에 python3xx.dll 이 있어야 하고, 64비트이며 OBS 엔진이 받는 판이어야 합니다(3.12 는 되고 3.14 는 안 됩니다).");
            }
            Ok(())
        }
    }

    pub fn python_ready(&self) -> bool {
        unsafe { (self.api.python_loaded)() }
    }

    pub fn add(&mut self, path: &str, settings: Option<&Value>) -> anyhow::Result<()> {
        let lang = lang_of(path).ok_or_else(|| anyhow!("Lua(.lua) 또는 Python(.py) 스크립트만 넣을 수 있습니다."))?;
        if !Path::new(path).is_file() {
            bail!("스크립트 파일이 없습니다: {path}");
        }
        if self.scripts.iter().any(|s| s.path.eq_ignore_ascii_case(path)) {
            bail!("이미 넣은 스크립트입니다.");
        }
        if lang == "python" && !self.python_ready() {
            bail!("Python 스크립트는 설정에서 Python 설치 폴더를 먼저 정해야 합니다.");
        }
        let data = settings.and_then(Data::from_value).unwrap_or_default();
        let ptr = unsafe { (self.api.create)(cs(path).as_ptr(), data.as_ptr()) };
        if ptr.is_null() {
            bail!("스크립트를 불러오지 못했습니다. 스크립트 기록을 확인해 주세요.");
        }
        self.scripts.push(Script { ptr, path: path.to_string() });
        Ok(())
    }

    fn at(&self, idx: usize) -> anyhow::Result<&Script> {
        self.scripts.get(idx).ok_or_else(|| anyhow!("그런 스크립트가 없습니다."))
    }

    pub fn remove(&mut self, idx: usize) -> anyhow::Result<()> {
        self.at(idx)?;
        let script = self.scripts.remove(idx);
        unsafe { (self.api.destroy)(script.ptr) };
        LOG.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, _)| *p != script.ptr as usize);
        Ok(())
    }

    pub fn reload(&mut self, idx: usize) -> anyhow::Result<()> {
        let script = self.at(idx)?;
        if !unsafe { (self.api.reload)(script.ptr) } {
            bail!("스크립트를 다시 불러오지 못했습니다. 스크립트 기록을 확인해 주세요.");
        }
        Ok(())
    }

    pub fn list(&self) -> Vec<ScriptDto> {
        self.scripts
            .iter()
            .map(|s| ScriptDto {
                file: Path::new(&s.path).file_name().and_then(|n| n.to_str()).unwrap_or(&s.path).to_string(),
                description: unsafe { st((self.api.description)(s.ptr)) },
                loaded: unsafe { (self.api.loaded)(s.ptr) },
                lang: lang_of(&s.path).unwrap_or("lua"),
                path: s.path.clone(),
            })
            .collect()
    }

    /// 저장해 둘 것: 스크립트 경로와 설정 값.
    pub fn saved(&self) -> Vec<(String, Value)> {
        self.scripts
            .iter()
            .map(|s| {
                let json = unsafe { Data::from_owned((self.api.save)(s.ptr)) }.map(|d| d.json()).unwrap_or_default();
                (s.path.clone(), serde_json::from_str(&json).unwrap_or(Value::Null))
            })
            .collect()
    }

    pub fn props(&self, idx: usize) -> anyhow::Result<PropsDto> {
        let script = self.at(idx)?;
        unsafe {
            let settings = Data::from_owned((self.api.settings)(script.ptr)).unwrap_or_default();
            let raw = (self.api.properties)(script.ptr);
            let list = if raw.is_null() {
                Vec::new()
            } else {
                let list = props::read(raw, &settings);
                obs::obs_properties_destroy(raw);
                list
            };
            Ok(PropsDto {
                uuid: idx.to_string(),
                name: Path::new(&script.path).file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string(),
                kind: "script".into(),
                props: list,
            })
        }
    }

    pub fn update(&self, idx: usize, patch: &Value) -> anyhow::Result<()> {
        let script = self.at(idx)?;
        if !patch.is_object() {
            bail!("설정 값의 모양이 잘못되었습니다.");
        }
        let data = Data::from_value(patch).ok_or_else(|| anyhow!("설정 값을 읽지 못했습니다."))?;
        unsafe { (self.api.update)(script.ptr, data.as_ptr()) };
        Ok(())
    }

    pub fn click(&self, idx: usize, name: &str) -> anyhow::Result<()> {
        let script = self.at(idx)?;
        unsafe {
            let raw = (self.api.properties)(script.ptr);
            if raw.is_null() {
                bail!("이 스크립트에는 설정 항목이 없습니다.");
            }
            let prop = obs::obs_properties_get(raw, cs(name).as_ptr());
            let found = !prop.is_null();
            if found {
                obs::obs_property_button_clicked(prop, script.ptr);
            }
            obs::obs_properties_destroy(raw);
            if !found {
                bail!("단추를 찾지 못했습니다.");
            }
        }
        Ok(())
    }

    /// 이 스크립트가 남긴 말. 스크립트에 딸리지 않은 말(불러오다 난 오류)도 같이 준다.
    pub fn log(&self, idx: usize) -> anyhow::Result<Vec<String>> {
        let ptr = self.at(idx)?.ptr as usize;
        let log = LOG.lock().unwrap_or_else(|e| e.into_inner());
        Ok(log.iter().filter(|(p, _)| *p == ptr || *p == 0).map(|(_, line)| line.clone()).collect())
    }
}

impl Drop for Scripting {
    fn drop(&mut self) {
        unsafe {
            for script in self.scripts.drain(..) {
                (self.api.destroy)(script.ptr);
            }
            // Python 을 올린 뒤에는 `obs_scripting_unload` 를 부르지 않는다. 그 함수는 Python 쪽 잠금을
            // 먼저 없앤 다음에야 영상 스레드의 틱 콜백을 떼는데, 그 사이에 틱이 돌면 없어진 잠금을 잡아
            // 프로그램이 죽는다. OBS 는 영상 스레드를 멈춘 뒤에 부르지만 여기서는 엔진이 아직 돌고 있다.
            // 스크립트는 위에서 다 내렸다. 스크립트 기능 자체는 libobs 가 영상 스레드를 멈춘 뒤
            // frontend-tools 를 내릴 때 같이 내려간다(그 플러그인이 없으면 종료와 함께 사라진다).
            if (self.api.python_loaded)() {
                log::info!("Python 을 올려 두었으므로 스크립트 기능은 프로그램이 끝날 때 함께 내린다");
            } else {
                (self.api.unload)();
            }
            (self.api.set_log)(None, std::ptr::null_mut());
        }
    }
}
