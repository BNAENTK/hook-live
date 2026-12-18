//! OBS 엔진이 남기는 기록을 파일에 적는다.
//!
//! 설치해서 쓰는 프로그램은 콘솔 창이 없어서, 파일로 남기지 않으면 문제가 생겼을 때 볼 것이 없다.
//! 서버 URL에 포함될 수 있는 개인 경로와 쿼리도 파일과 콘솔 양쪽에서 가린다.

use std::fs::{self, File};
use std::io::{LineWriter, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use libobs_wrapper::enums::ObsLogLevel;
use libobs_wrapper::logger::ObsLogger;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{GetCurrentThreadId, OpenThread, WaitForSingleObject, THREAD_SYNCHRONIZE};

/// 남겨 두는 기록 파일 수. 프로그램을 켤 때마다 하나씩 생긴다.
const KEEP: usize = 10;

/// libobs-wrapper 10.0.2 가 `obs_startup` 과 플러그인 불러오기 사이에 남기는 줄의 앞머리.
/// 판이 바뀌어 이 줄이 없어지면 웹 페이지 소스의 하드웨어 가속 값이 넘어가지 않는다
/// (`startup::browser_hw_accel_told` 로 알 수 있다).
const MODULES_NEXT: &str = "[libobs-wrapper]: Adding module paths";

/// The wrapper starts an actor but does not expose its JoinHandle. Keep only
/// synchronization rights on that thread, without retaining the OBS runtime.
#[derive(Debug)]
pub(crate) struct ObsThread(OwnedHandle);

impl ObsThread {
    fn current() -> Option<Self> {
        // SAFETY: OpenThread returns an owned handle on success. The caller
        // checks for null and transfers it exactly once to OwnedHandle.
        unsafe {
            let handle = OpenThread(THREAD_SYNCHRONIZE, 0, GetCurrentThreadId());
            if handle.is_null() { return None; }
            Some(Self(OwnedHandle::from_raw_handle(handle)))
        }
    }

    pub(crate) fn wait(&self, timeout: Duration) -> bool {
        let millis = timeout.as_millis().min((u32::MAX - 1) as u128) as u32;
        // SAFETY: self keeps this SYNCHRONIZE handle alive for the whole wait.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), millis) == 0 }
    }
}

#[derive(Debug)]
pub(crate) struct FileLog {
    actor: Option<mpsc::Sender<ObsThread>>,
    file: Option<LineWriter<File>>,
    /// 개발 빌드에서는 콘솔에도 같이 찍는다.
    console: bool,
}

impl FileLog {
    /// `dir` 에 새 기록 파일을 연다. 파일을 못 열어도 엔진은 켜져야 하므로 실패하지 않는다.
    pub(crate) fn open(dir: &Path) -> (Self, mpsc::Receiver<ObsThread>) {
        let file = fs::create_dir_all(dir)
            .and_then(|()| {
                prune(dir);
                let path = dir.join(format!("hook-live-{}.log", stamp(true)));
                let file = File::create(&path)?;
                // 기록 보기 창이 "지금 기록"을 찾을 수 있게 적어 둔다.
                crate::startup::set_current_log(path);
                Ok(file)
            })
            .map(LineWriter::new)
            .ok();
        let (tx, rx) = mpsc::channel();
        (Self {
            actor: Some(tx),
            file,
            console: cfg!(debug_assertions),
        }, rx)
    }
}

impl ObsLogger for FileLog {
    fn log(&mut self, level: ObsLogLevel, msg: String) {
        // libobs 가 켜진 뒤 딸린 플러그인을 불러오기 직전에 libobs-wrapper 가 남기는 줄이다. 그 사이에
        // 끼어들 자리가 여기뿐이라, 플러그인이 읽을 값을 이때 넘긴다(`startup::before_modules` 설명 참고).
        if msg.starts_with(MODULES_NEXT) {
            // ObsModules::add_paths runs synchronously on the actor at startup.
            if let Some(tx) = self.actor.take() {
                if let Some(actor) = ObsThread::current() {
                    let _ = tx.send(actor);
                }
            }
            crate::startup::before_modules();
        }
        let msg = redact_stream_urls(msg);
        let (level, msg) = shutdown_diagnostic(level, &msg);
        if self.console {
            println!("[{level:?}] {msg}");
        }
        if let Some(file) = &mut self.file {
            let _ = writeln!(file, "{} [{level:?}] {msg}", stamp(false));
        }
    }
}

#[test]
fn shutdown_waits_for_thread_exit_and_not_just_cleanup_start() {
    let (tx, rx) = mpsc::channel();
    let (finish, wait) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        tx.send(ObsThread::current().unwrap()).unwrap();
        wait.recv().unwrap();
    });
    let handle = rx.recv().unwrap();
    assert!(!handle.wait(Duration::ZERO));
    finish.send(()).unwrap();
    assert!(handle.wait(Duration::from_secs(5)));
    worker.join().unwrap();
}

// libobs-wrapper 10.0.2 assumes that the data-path array always leaks, even
// appending its explanation to a clean shutdown. Keep the measured count.
fn shutdown_diagnostic(level: ObsLogLevel, msg: &str) -> (ObsLogLevel, &str) {
    const NOTICE: &str = " (this is an issue in the OBS source code that cannot be fixed)";
    match msg.strip_suffix(NOTICE) {
        Some(line @ "Number of memory leaks: 0") => (level, line),
        Some(line @ "Number of memory leaks: 1") => (ObsLogLevel::Error, line),
        _ => (level, msg),
    }
}

#[test]
fn shutdown_diagnostic_preserves_counts_and_reports_one_leak() {
    for count in [0, 1] {
        let line = format!("Number of memory leaks: {count}");
        let raw = format!("{line} (this is an issue in the OBS source code that cannot be fixed)");
        let (level, msg) = shutdown_diagnostic(ObsLogLevel::Info, &raw);
        assert_eq!(msg, line);
        assert_eq!(matches!(level, ObsLogLevel::Error), count == 1);
    }
    let raw = "Number of memory leaks: 2";
    let (level, msg) = shutdown_diagnostic(ObsLogLevel::Error, raw);
    assert!(matches!(level, ObsLogLevel::Error));
    assert_eq!(msg, raw);
}

fn redact_stream_urls(mut msg: String) -> String {
    // Streamlabs r144가 로그인 중 여러 줄짜리 HTTP 요청을 통째로 남길 수 있다.
    // 헤더 다음 줄에 이어지는 값도 남기지 않도록 메시지 단위로 버린다.
    let mut lower = msg.to_ascii_lowercase();
    if ["cookie:", "authorization:", "bearer ", "access_token", "refresh_token", "id_token",
        "client_secret", "oauth_token", "redirect_uri=", "code_verifier=", "stream_key", "streamkey="]
        .iter().any(|s| lower.contains(s))
        || msg.split_ascii_whitespace().any(|s| s.len() >= 256)
    {
        return "[인증 관련 기록 생략]".into();
    }
    let mut start = 0;
    while let Some(offset) = lower[start..].find("rtmp") {
        let i = start + offset;
        if lower[i..].starts_with("rtmp://") || lower[i..].starts_with("rtmps://") {
            let end = msg[i..].find(char::is_whitespace).map_or(msg.len(), |n| i + n);
            msg.replace_range(i..end, "[RTMP]");
            lower.replace_range(i..end, "[RTMP]");
            start = i + "[RTMP]".len();
        } else {
            start = i + 4;
        }
    }
    msg
}

#[test]
fn drops_request_headers_and_long_opaque_values() {
    for msg in ["GET / HTTP/1.1\r\ncOoKie: synthetic\r\nmore".to_owned(),
                "Authorization: Bearer synthetic".to_owned(), "x".repeat(300)] {
        assert_eq!(redact_stream_urls(msg), "[인증 관련 기록 생략]");
    }
}

#[test]
fn hides_ingest_addresses() {
    let line = "rtmp stream 연결 rtmps://example.test/live?abc=123 및 RTMP://example.test/path";
    assert_eq!(redact_stream_urls(line.into()), "rtmp stream 연결 [RTMP] 및 [RTMP]");
}

/// 오래된 기록 파일을 지워 [`KEEP`] 개 아래로 맞춘다.
fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut logs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("hook-live-") && n.ends_with(".log"))
        })
        .collect();
    // 이름에 날짜와 시각이 들어 있어서 이름 순서가 곧 시간 순서다.
    logs.sort();
    let extra = (logs.len() + 1).saturating_sub(KEEP);
    for old in logs.into_iter().take(extra) {
        let _ = fs::remove_file(old);
    }
}

/// 지금 시각. 파일 이름용이면 날짜까지, 아니면 시:분:초.밀리초.
pub(crate) fn stamp(for_name: bool) -> String {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    if for_name {
        format!(
            "{:04}-{:02}-{:02}-{:02}-{:02}-{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        )
    } else {
        format!(
            "{:02}:{:02}:{:02}.{:03}",
            t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
        )
    }
}
