//! 엔진이나 플러그인이 죽었을 때: 까닭을 파일에 남기고 프로세스를 바로 끝낸다.
//!
//! libobs 는 처리되지 않은 오류를 잡아 어디서 죽었는지(스레드별 호출 순서, 불러온 모듈)를 글로 만들어
//! 준다. 기본 처리기는 그 글을 콘솔에만 찍는데, 설치해서 쓰는 프로그램에는 콘솔이 없어 흔적이 남지
//! 않는다. 그리고 처리기가 돌아가면 libobs 가 `exit(0)` 을 부른다. 죽은 스레드에서 `exit` 을 부르면
//! 다른 스레드를 모두 없앤 뒤 DLL 들의 뒷정리가 도는데, 없어진 스레드를 기다리다 영영 끝나지 않는
//! 프로세스가 남을 수 있다(실제로 겪었다: 창은 사라졌는데 프로세스가 남아 실행 파일을 쥐고 있었다).
//! 그래서 글을 파일에 적은 다음 뒷정리 없이 바로 끝낸다.

use std::ffi::{c_char, c_void, CStr};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::logfile;
use crate::raw::obs;

/// 충돌 기록 파일. 프로그램을 켤 때 정해 둔다(죽는 중에는 되도록 일을 적게 한다).
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// 충돌 기록 하나의 최대 크기. libobs 가 만드는 글은 보통 수십 KB 다.
const LIMIT: usize = 256 * 1024;

extern "C" {
    /// C 런타임(ucrt)의 `vsnprintf` 본체.
    fn __stdio_common_vsprintf(
        options: u64,
        buffer: *mut c_char,
        count: usize,
        format: *const c_char,
        locale: *mut c_void,
        args: *mut c_char,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
}

/// libobs 가 켜진 뒤에 부른다. `logs` 는 기록 폴더다.
pub(crate) fn install(logs: &Path) {
    let _ = FILE.set(logs.join("crash.log"));
    unsafe { obs::base_set_crash_handler(Some(on_crash), std::ptr::null_mut()) };
}

unsafe extern "C" fn on_crash(format: *const c_char, args: obs::va_list, _: *mut c_void) {
    let mut text = vec![0u8; LIMIT];
    // 2: 표준 snprintf 처럼 끝에 0 을 꼭 붙이고, 잘렸으면 필요한 길이를 돌려준다.
    let wrote = if format.is_null() {
        -1
    } else {
        __stdio_common_vsprintf(2, text.as_mut_ptr() as *mut c_char, text.len(), format, std::ptr::null_mut(), args)
    };
    let body = if wrote < 0 {
        "(충돌 내용을 글로 만들지 못했다)".to_string()
    } else {
        CStr::from_ptr(text.as_ptr() as *const c_char).to_string_lossy().into_owned()
    };
    if let Some(path) = FILE.get() {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "==== {} HooK Live {} ====", logfile::stamp(true), env!("CARGO_PKG_VERSION"));
            let _ = writeln!(file, "{body}\n");
            let _ = file.flush();
        }
    }
    // 뒷정리(DLL 내리기, atexit)를 돌리지 않고 끝낸다. 위 머리말 참고.
    TerminateProcess(GetCurrentProcess(), 0xC000_0409);
}
