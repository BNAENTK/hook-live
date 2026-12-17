//! 직접 입력한 송출 대상을 libobs에 연결한다. 플랫폼 목록 자동 갱신은 필요 없다.
//!
//! 서버 주소의 앞머리로 보내는 방식을 가른다(OBS 의 "사용자 지정" 서비스와 같은 규칙):
//! `rtmp://`·`rtmps://` 는 RTMP, `srt://` 는 SRT, `rist://` 는 RIST, `http(s)://` 는 WHIP(WebRTC),
//! 그 가운데 `.m3u8` 이 든 주소는 HLS 다.
use crate::raw::obs;
use std::ffi::{c_char, c_void, CStr};
use std::ptr;

pub const ID: &CStr = c"hook_rtmp";

/// 송출 방식.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Protocol {
    Rtmp,
    Rtmps,
    Srt,
    Rist,
    Whip,
    Hls,
}

impl Protocol {
    /// 서버 주소에서 방식을 읽는다. 모르는 주소면 `None`.
    pub fn parse(url: &str) -> Option<Self> {
        let lower = url.trim().to_ascii_lowercase();
        if lower.starts_with("rtmps://") {
            Some(Self::Rtmps)
        } else if lower.starts_with("rtmp://") {
            Some(Self::Rtmp)
        } else if lower.starts_with("srt://") {
            Some(Self::Srt)
        } else if lower.starts_with("rist://") {
            Some(Self::Rist)
        } else if lower.starts_with("https://") || lower.starts_with("http://") {
            match lower.contains(".m3u8") {
                true => Some(Self::Hls),
                false => Some(Self::Whip),
            }
        } else {
            None
        }
    }

    /// libobs 가 쓰는 방식 이름.
    fn name(self) -> &'static CStr {
        match self {
            Self::Rtmp => c"RTMP",
            Self::Rtmps => c"RTMPS",
            Self::Srt => c"SRT",
            Self::Rist => c"RIST",
            Self::Whip => c"WHIP",
            Self::Hls => c"HLS",
        }
    }

    /// 이 방식으로 보내는 libobs 출력의 이름.
    pub(crate) fn output(self) -> &'static str {
        match self {
            Self::Rtmp | Self::Rtmps => "rtmp_output",
            Self::Srt | Self::Rist => "ffmpeg_mpegts_muxer",
            Self::Whip => "whip_output",
            Self::Hls => "ffmpeg_hls_muxer",
        }
    }
}

/// 받아 주는 서버 주소의 앞머리를 사람이 읽을 글로.
pub const ADDRESS_HELP: &str = "rtmp://, rtmps://, srt://, rist://, https://(WHIP, 주소에 .m3u8 이 있으면 HLS)";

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
        // OBS 의 "사용자 지정" 서비스와 같은 이름으로도 등록한다. 설정 모양(server, key)이 같아서,
        // 플러그인이 그 이름으로 서비스를 만들어 넘겨도(obs-websocket 의 SetStreamServiceSettings) 받는다.
        info.id = OBS_CUSTOM_ID.as_ptr();
        obs::obs_register_service_s(&info, std::mem::size_of_val(&info));
    }
}

pub(crate) const OBS_CUSTOM_ID: &CStr = c"rtmp_custom";

unsafe extern "C" fn name(_: *mut c_void) -> *const c_char {
    c"HooK Live".as_ptr()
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

unsafe fn protocol_of(data: *mut c_void) -> Protocol {
    let url = server(data);
    if url.is_null() {
        return Protocol::Rtmp;
    }
    Protocol::parse(&CStr::from_ptr(url).to_string_lossy()).unwrap_or(Protocol::Rtmp)
}

unsafe extern "C" fn protocol(data: *mut c_void) -> *const c_char {
    protocol_of(data).name().as_ptr()
}

// 스트림 키 한 칸을 방식마다 OBS 와 같은 자리에 넣는다: RTMP·HLS 는 스트림 키, SRT 는 stream id,
// RIST 는 암호문, WHIP 는 토큰. SRT 의 암호문은 주소 뒤에 `?passphrase=` 로 적는다.
unsafe extern "C" fn connect_info(data: *mut c_void, kind: u32) -> *const c_char {
    let how = protocol_of(data);
    match kind as obs::obs_service_connect_info {
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_SERVER_URL => server(data),
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_STREAM_ID => match how {
            Protocol::Whip => ptr::null(),
            _ => key(data),
        },
        // 인증을 쓰는 서버(사용자 지정 RTMP 서버의 사용자 이름·암호). 넣지 않았으면 빈 글자다.
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_USERNAME => {
            obs::obs_data_get_string(data.cast(), c"username".as_ptr())
        }
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_PASSWORD => {
            obs::obs_data_get_string(data.cast(), c"password".as_ptr())
        }
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_ENCRYPT_PASSPHRASE => match how {
            Protocol::Rist => key(data),
            Protocol::Srt => c"".as_ptr(),
            _ => ptr::null(),
        },
        obs::obs_service_connect_info_OBS_SERVICE_CONNECT_INFO_BEARER_TOKEN => match how {
            Protocol::Whip => key(data),
            _ => ptr::null(),
        },
        _ => ptr::null(),
    }
}

unsafe extern "C" fn can_connect(data: *mut c_void) -> bool {
    let url = server(data);
    !url.is_null() && *url != 0
}

#[cfg(test)]
mod tests {
    use super::Protocol;

    #[test]
    fn parses_protocol_from_address() {
        assert_eq!(Protocol::parse("rtmp://a/b"), Some(Protocol::Rtmp));
        assert_eq!(Protocol::parse("RTMPS://a/b"), Some(Protocol::Rtmps));
        assert_eq!(Protocol::parse(" srt://127.0.0.1:9000?mode=caller"), Some(Protocol::Srt));
        assert_eq!(Protocol::parse("rist://127.0.0.1:9000"), Some(Protocol::Rist));
        assert_eq!(Protocol::parse("https://host/whip/endpoint"), Some(Protocol::Whip));
        assert_eq!(Protocol::parse("https://host/http_upload_hls?cid={stream_key}&file=out.m3u8"), Some(Protocol::Hls));
        assert_eq!(Protocol::parse("ftp://host"), None);
        assert_eq!(Protocol::parse("한글"), None);
        assert_eq!(Protocol::parse(""), None);
    }
}
