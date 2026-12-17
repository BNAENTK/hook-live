//! 장면 모음을 불러온 뒤 "없는 파일" 찾기.
//!
//! 플러그인이 스스로 알려 준다(`obs_source_get_missing_files`). 그림·미디어·슬라이드 쇼처럼 파일을 쓰는
//! 소스가 지금 그 파일이 없다고 답하면, 새 경로를 받아 플러그인의 함수로 바꿔 준다.

use std::ffi::c_void;

use serde::{Deserialize, Serialize};

use crate::raw::{cs, obs, st, Source};
use crate::Engine;

#[derive(Serialize)]
pub struct MissingDto {
    /// 그 파일을 쓰는 소스의 이름.
    pub source: String,
    /// 찾지 못한 경로.
    pub path: String,
}

#[derive(Deserialize)]
pub struct MissingFix {
    pub source: String,
    pub path: String,
    /// 새 경로.
    pub new_path: String,
}

unsafe extern "C" fn gather(param: *mut c_void, source: *mut obs::obs_source_t) -> bool {
    let all = param as *mut obs::obs_missing_files_t;
    let own = obs::obs_source_get_missing_files(source);
    if !own.is_null() {
        obs::obs_missing_files_append(all, own);
        obs::obs_missing_files_destroy(own);
    }
    true
}

/// 모든 소스에 물어 없는 파일을 모은 뒤 `each` 에 하나씩 넘긴다. 목록은 여기서 만들고 여기서 없앤다.
/// 목록 안의 항목은 소스를 참조 없이 가리키므로 오래 들고 있으면 안 된다.
fn with_missing(mut each: impl FnMut(*mut obs::obs_missing_file_t, String, String)) {
    unsafe {
        let files = obs::obs_missing_files_create();
        if files.is_null() {
            return;
        }
        // 소스가 지워지지 않게 붙잡아 둔 채로 묻는다.
        let mut held: Vec<Source> = Vec::new();
        unsafe extern "C" fn hold(param: *mut c_void, source: *mut obs::obs_source_t) -> bool {
            if let Some(source) = Source::from_borrowed(source) {
                (*(param as *mut Vec<Source>)).push(source);
            }
            true
        }
        obs::obs_enum_all_sources(Some(hold), &mut held as *mut Vec<Source> as *mut c_void);
        for source in &held {
            gather(files as *mut c_void, source.ptr());
        }
        for idx in 0..obs::obs_missing_files_count(files) {
            let file = obs::obs_missing_files_get_file(files, idx as i32);
            if file.is_null() {
                continue;
            }
            each(
                file,
                st(obs::obs_missing_file_get_source_name(file)),
                st(obs::obs_missing_file_get_path(file)),
            );
        }
        obs::obs_missing_files_destroy(files);
        drop(held);
    }
}

impl Engine {
    /// 지금 찾지 못하는 파일 목록.
    pub fn missing_files(&self) -> Vec<MissingDto> {
        let mut out = Vec::new();
        with_missing(|_, source, path| out.push(MissingDto { source, path }));
        out
    }

    /// 없는 파일을 새 경로로 바꾼다. 바꾼 수를 돌려준다.
    pub fn replace_missing(&mut self, fixes: &[MissingFix]) -> usize {
        let mut done = 0;
        with_missing(|file, source, path| {
            let found = fixes
                .iter()
                .find(|fix| fix.source == source && fix.path == path && !fix.new_path.trim().is_empty());
            if let Some(fix) = found {
                unsafe { obs::obs_missing_file_issue_callback(file, cs(&fix.new_path).as_ptr()) };
                done += 1;
            }
        });
        done
    }
}
