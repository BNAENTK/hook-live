//! 직접 입력한 RTMP 대상을 libobs에 연결한다. 플랫폼 목록 자동 갱신은 필요 없다.
use crate::raw::obs;
use std::ffi::{c_char, c_void, CStr};
use std::ptr;

pub const ID: &CStr = c"hook_rtmp";

/// OBS가 서비스 설명을 복사한다. 엔진 초기화 때 한 번만 등록한다.
pub fn register() {
    unsafe {
        let mut info: obs::obs_service_info = std::mem::zeroed();
        info.id = ID.as_ptr();
        info.get_name = Some(name);
        info.create = Some(create);
        info.destroy = Some(destroy);
        info.get_protocol = Some(protocol);
        info.get_url = Some(server);
        info.get_key = Some(key);
        info.get_connect_info = Some(connect_info);
        info.can_try_to_connect = Some(can_connect);
        obs::obs_register_service_s(&info, std::mem::size_of_val(&info));
    }
}

unsafe extern "C" fn name(_: *mut c_void) -> *const c_char {
    c"HooK Live RTMP".as_ptr()
}

// 설정은 송출 시작 때 생성하며 사용 중에는 수정하지 않는다. 참조를 하나 보유해
// 재연결을 포함한 서비스 수명 동안 문자열 주소를 유지한다.
unsafe extern "C" fn create(data: *mut obs::obs_data_t, _: *mut obs::obs_service_t) -> *mut c_void {
    obs::obs_data_addref(data);
    data.cast()
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    obs::obs_data_release(data.cast());
}

unsafe extern "C" fn server(data: *mut c_void) -> *const c_char {
    obs::obs_data_get_string(data.cast(), c"server".as_ptr())
}

unsafe extern "C" fn key(data: *mut c_void) -> *const c_char {
    obs::obs_data_get_string(data.cast(), c"key".as_ptr())
}

unsafe extern "C" fn protocol(data: *mut c_void) -> *const c_char {
    let url = server(data);
    if !url.is_null() && CStr::from_ptr(url).to_bytes().starts_with(b"rtmps://") {
        c"RTMPS".as_ptr()
    } else {
        c"RTMP".as_ptr()
    }
}

unsafe extern "C" fn connect_info(data: *mut c_void, kind: u32) -> *const c_char {
    match kind as obs::obs_service_connect_info {
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_SERVER_URL => server(data),
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_STREAM_ID => key(data),
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_USERNAME
        | obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_PASSWORD => c"".as_ptr(),
        _ => ptr::null(),
    }
}

unsafe extern "C" fn can_connect(data: *mut c_void) -> bool {
    let url = server(data);
    !url.is_null() && *url != 0
}
