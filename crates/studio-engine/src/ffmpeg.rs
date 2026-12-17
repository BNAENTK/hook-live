//! 프로그램에 든 FFmpeg 이 아는 컨테이너 형식과 인코더의 목록.
//!
//! 사용자 지정 FFmpeg 출력의 고르기 칸을 채우는 데 쓴다(OBS 도 같은 목록을 보여 준다). FFmpeg 의 DLL 은
//! obs-ffmpeg 플러그인이 이미 불러 두었으므로 거기서 함수를 찾아 부른다. 구조체는 앞머리의 몇 칸만 읽는데,
//! 그 자리는 FFmpeg 판(major)마다 달라질 수 있어 아는 판의 DLL 일 때만 읽는다. 다른 판이면 빈 목록을
//! 돌려주고, 화면은 이름을 직접 적는 칸으로 남는다.

use std::ffi::{c_char, c_int, c_void, CStr};

use serde::Serialize;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};

/// 구조체 자리를 확인해 둔 판. OBS 32.1 에 든 FFmpeg 7 이다.
const AVFORMAT: &str = "avformat-61.dll";
const AVCODEC: &str = "avcodec-61.dll";

const MEDIA_VIDEO: c_int = 0;
const MEDIA_AUDIO: c_int = 1;
/// `FF_COMPLIANCE_NORMAL`.
const COMPLIANCE_NORMAL: c_int = 0;

/// `AVOutputFormat` 의 앞머리.
#[repr(C)]
struct OutputFormat {
    name: *const c_char,
    long_name: *const c_char,
    mime_type: *const c_char,
    extensions: *const c_char,
    audio_codec: c_int,
    video_codec: c_int,
}

/// `AVCodec` 의 앞머리.
#[repr(C)]
struct Codec {
    name: *const c_char,
    long_name: *const c_char,
    kind: c_int,
    id: c_int,
}

type MuxerIterate = unsafe extern "C" fn(*mut *mut c_void) -> *const OutputFormat;
type CodecIterate = unsafe extern "C" fn(*mut *mut c_void) -> *const Codec;
type IsEncoder = unsafe extern "C" fn(*const Codec) -> c_int;
type QueryCodec = unsafe extern "C" fn(*const OutputFormat, c_int, c_int) -> c_int;

struct Lib {
    muxer_iterate: MuxerIterate,
    codec_iterate: CodecIterate,
    is_encoder: IsEncoder,
    query_codec: QueryCodec,
}

#[derive(Clone, Debug, Serialize)]
pub struct FormatInfo {
    pub name: String,
    pub long_name: String,
    /// 이 형식이 흔히 쓰는 확장자. 없으면 비어 있다.
    pub extension: String,
    /// 영상·소리의 기본 코덱이 있는지. 한쪽만 있으면 그쪽만 담는 형식이다.
    pub video: bool,
    pub audio: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct CodecInfo {
    pub name: String,
    pub long_name: String,
    pub video: bool,
    /// 고른 형식이 기본으로 쓰는 코덱의 인코더인지.
    pub default: bool,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn symbol(dll: &str, name: &CStr) -> Option<usize> {
    let mut module = GetModuleHandleW(wide(dll).as_ptr());
    if module.is_null() {
        let beside = std::env::current_exe().ok()?.parent()?.join(dll);
        if !beside.exists() {
            return None;
        }
        module = LoadLibraryW(wide(&beside.display().to_string()).as_ptr());
        if module.is_null() {
            return None;
        }
    }
    GetProcAddress(module, name.as_ptr() as *const u8).map(|f| f as usize)
}

fn lib() -> Option<Lib> {
    unsafe {
        Some(Lib {
            muxer_iterate: std::mem::transmute::<usize, MuxerIterate>(symbol(AVFORMAT, c"av_muxer_iterate")?),
            query_codec: std::mem::transmute::<usize, QueryCodec>(symbol(AVFORMAT, c"avformat_query_codec")?),
            codec_iterate: std::mem::transmute::<usize, CodecIterate>(symbol(AVCODEC, c"av_codec_iterate")?),
            is_encoder: std::mem::transmute::<usize, IsEncoder>(symbol(AVCODEC, c"av_codec_is_encoder")?),
        })
    }
}

unsafe fn text(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

unsafe fn muxers(lib: &Lib) -> Vec<*const OutputFormat> {
    let mut cursor: *mut c_void = std::ptr::null_mut();
    let mut out = Vec::new();
    loop {
        let format = (lib.muxer_iterate)(&mut cursor);
        if format.is_null() {
            return out;
        }
        out.push(format);
    }
}

/// FFmpeg 이 쓸 수 있는 컨테이너 형식 전부. 이름 순이다.
pub fn formats() -> Vec<FormatInfo> {
    let Some(lib) = lib() else {
        return Vec::new();
    };
    let mut out: Vec<FormatInfo> = unsafe {
        muxers(&lib)
            .into_iter()
            .map(|f| FormatInfo {
                name: text((*f).name),
                long_name: text((*f).long_name),
                extension: text((*f).extensions).split(',').next().unwrap_or("").trim().to_string(),
                video: (*f).video_codec != 0,
                audio: (*f).audio_codec != 0,
            })
            .filter(|f| !f.name.is_empty())
            .collect()
    };
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// `format` 형식에 담을 수 있는 영상·소리 인코더. 형식을 비워 두면(또는 모르는 이름이면) 인코더 전부다.
pub fn encoders(format: &str) -> Vec<CodecInfo> {
    let Some(lib) = lib() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    unsafe {
        let target = match format.trim() {
            "" => None,
            name => muxers(&lib).into_iter().find(|&f| text((*f).name).split(',').any(|n| n == name)),
        };
        let mut cursor: *mut c_void = std::ptr::null_mut();
        loop {
            let codec = (lib.codec_iterate)(&mut cursor);
            if codec.is_null() {
                break;
            }
            let (kind, id) = ((*codec).kind, (*codec).id);
            if (lib.is_encoder)(codec) == 0 || !matches!(kind, MEDIA_VIDEO | MEDIA_AUDIO) {
                continue;
            }
            let default = match target {
                Some(f) => {
                    if (lib.query_codec)(f, id, COMPLIANCE_NORMAL) != 1 {
                        continue;
                    }
                    id == if kind == MEDIA_VIDEO { (*f).video_codec } else { (*f).audio_codec }
                }
                None => false,
            };
            out.push(CodecInfo { name: text((*codec).name), long_name: text((*codec).long_name), video: kind == MEDIA_VIDEO, default });
        }
    }
    out.retain(|c| !c.name.is_empty());
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name && a.video == b.video);
    out
}
