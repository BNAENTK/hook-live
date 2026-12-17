//! OBS 엔진이 남기는 기록을 파일에 적는다.
//!
//! 설치해서 쓰는 프로그램은 콘솔 창이 없어서, 파일로 남기지 않으면 문제가 생겼을 때 볼 것이 없다.
//! 서버 URL에 포함될 수 있는 개인 경로와 쿼리도 파일과 콘솔 양쪽에서 가린다.

use std::fs::{self, File};
use std::io::{LineWriter, Write};
use std::path::{Path, PathBuf};

use libobs_wrapper::enums::ObsLogLevel;
use libobs_wrapper::logger::ObsLogger;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

/// 남겨 두는 기록 파일 수. 프로그램을 켤 때마다 하나씩 생긴다.
const KEEP: usize = 10;

/// libobs-wrapper 10.0.2 가 `obs_startup` 과 플러그인 불러오기 사이에 남기는 줄의 앞머리.
/// 판이 바뀌어 이 줄이 없어지면 웹 페이지 소스의 하드웨어 가속 값이 넘어가지 않는다
/// (`startup::browser_hw_accel_told` 로 알 수 있다).
const MODULES_NEXT: &str = "[libobs-wrapper]: Adding module paths";

#[derive(Debug)]
pub(crate) struct FileLog {
    file: Option<LineWriter<File>>,
    /// 개발 빌드에서는 콘솔에도 같이 찍는다.
    console: bool,
}

impl FileLog {
    /// `dir` 에 새 기록 파일을 연다. 파일을 못 열어도 엔진은 켜져야 하므로 실패하지 않는다.
    pub(crate) fn open(dir: &Path) -> Self {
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
        Self {
            file,
            console: cfg!(debug_assertions),
        }
    }
}

impl ObsLogger for FileLog {
    fn log(&mut self, level: ObsLogLevel, msg: String) {
        // libobs 가 켜진 뒤 딸린 플러그인을 불러오기 직전에 libobs-wrapper 가 남기는 줄이다. 그 사이에
        // 끼어들 자리가 여기뿐이라, 플러그인이 읽을 값을 이때 넘긴다(`startup::before_modules` 설명 참고).
        if msg.starts_with(MODULES_NEXT) {
            crate::startup::before_modules();
        }
        let msg = redact_stream_urls(msg);
        if self.console {
            println!("[{level:?}] {msg}");
        }
        if let Some(file) = &mut self.file {
            let _ = writeln!(file, "{} [{level:?}] {msg}", stamp(false));
        }
    }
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
