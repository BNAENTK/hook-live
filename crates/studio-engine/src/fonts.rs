//! 이 컴퓨터에 깔린 글꼴 이름. 글꼴 설정 항목의 목록에 쓴다.

use std::ptr;

use windows_sys::Win32::Foundation::LPARAM;
use windows_sys::Win32::Graphics::Gdi::{
    EnumFontFamiliesExW, GetDC, ReleaseDC, DEFAULT_CHARSET, LOGFONTW, TEXTMETRICW,
};

unsafe extern "system" fn each(font: *const LOGFONTW, _metric: *const TEXTMETRICW, _kind: u32, param: LPARAM) -> i32 {
    let names = &mut *(param as *mut Vec<String>);
    let face = &(*font).lfFaceName;
    let len = face.iter().position(|&c| c == 0).unwrap_or(face.len());
    let name = String::from_utf16_lossy(&face[..len]);
    // '@' 로 시작하는 것은 세로쓰기용 짝이라 목록에 두 번 나올 뿐이다.
    if !name.is_empty() && !name.starts_with('@') {
        names.push(name);
    }
    1
}

/// 깔린 글꼴의 이름을 가나다순으로 돌려준다. 읽지 못하면 빈 목록이다.
pub fn installed_fonts() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    unsafe {
        let dc = GetDC(ptr::null_mut());
        if dc.is_null() {
            return names;
        }
        let mut want: LOGFONTW = std::mem::zeroed();
        want.lfCharSet = DEFAULT_CHARSET as _;
        EnumFontFamiliesExW(dc, &want, Some(each), &mut names as *mut Vec<String> as LPARAM, 0);
        ReleaseDC(ptr::null_mut(), dc);
    }
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}
