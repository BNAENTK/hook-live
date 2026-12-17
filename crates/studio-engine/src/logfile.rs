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
                File::create(dir.join(format!("hook-live-{}.log", stamp(true))))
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
    let mut start = 0;
    while let Some(offset) = msg[start..].find("rtmp") {
        let i = start + offset;
        if msg[i..].starts_with("rtmp://") || msg[i..].starts_with("rtmps://") {
            let end = msg[i..].find(char::is_whitespace).map_or(msg.len(), |n| i + n);
            msg.replace_range(i..end, "[RTMP]");
            start = i + "[RTMP]".len();
        } else {
            start = i + 4;
        }
    }
    msg
}

#[test]
fn hides_ingest_addresses() {
    let line = "rtmp stream 연결 rtmps://example.test/live?abc=123 및 rtmp://example.test/path";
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
fn stamp(for_name: bool) -> String {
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
