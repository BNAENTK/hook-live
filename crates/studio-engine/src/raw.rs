//! libobs 를 직접 부를 때 쓰는 작은 도구.
//!
//! libobs-wrapper 는 시작·종료에만 쓰고, 장면·소스·출력은 libobs C API 를 그대로 부른다.
//! wrapper 가 장면 삭제, 장면 항목 포인터, 캔버스, 공유 인코더 같은 것을 내주지 않기 때문이다.
//! 여기 타입들은 참조 수를 맞춰 주는 얇은 껍데기다.

use std::ffi::{c_char, CStr, CString};
use std::ptr;

pub use libobs_wrapper::sys as obs;
use serde_json::Value;

pub fn cs(s: &str) -> CString {
    CString::new(s.replace('\0', "")).expect("NUL 을 뺀 글자열")
}

/// # Safety
/// `p` 는 null 이거나 NUL 로 끝나는 글자열이어야 한다.
pub unsafe fn st(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

/// 참조 하나를 가진 `obs_data_t`.
pub struct Data(*mut obs::obs_data_t);

impl Data {
    pub fn new() -> Self {
        Self(unsafe { obs::obs_data_create() })
    }

    pub fn from_json(json: &str) -> Option<Self> {
        let p = unsafe { obs::obs_data_create_from_json(cs(json).as_ptr()) };
        (!p.is_null()).then_some(Self(p))
    }

    pub fn from_value(v: &Value) -> Option<Self> {
        Self::from_json(&v.to_string())
    }

    pub fn from_file(path: &str) -> Option<Self> {
        let p = unsafe { obs::obs_data_create_from_json_file(cs(path).as_ptr()) };
        (!p.is_null()).then_some(Self(p))
    }

    /// # Safety
    /// 호출자가 가진 참조 하나를 넘겨받는다.
    pub unsafe fn from_owned(p: *mut obs::obs_data_t) -> Option<Self> {
        (!p.is_null()).then_some(Self(p))
    }

    pub fn as_ptr(&self) -> *mut obs::obs_data_t {
        self.0
    }

    /// 사용자가 정한 값만 담은 JSON.
    pub fn json(&self) -> String {
        unsafe { st(obs::obs_data_get_json(self.0)) }
    }

    /// 기본값까지 채운 값.
    pub fn value_with_defaults(&self) -> Value {
        let json = unsafe { st(obs::obs_data_get_json_with_defaults(self.0)) };
        serde_json::from_str(&json).unwrap_or(Value::Null)
    }

    pub fn set_str(&self, key: &str, val: &str) {
        unsafe { obs::obs_data_set_string(self.0, cs(key).as_ptr(), cs(val).as_ptr()) }
    }

    pub fn set_int(&self, key: &str, val: i64) {
        unsafe { obs::obs_data_set_int(self.0, cs(key).as_ptr(), val) }
    }

    pub fn set_bool(&self, key: &str, val: bool) {
        unsafe { obs::obs_data_set_bool(self.0, cs(key).as_ptr(), val) }
    }

    pub fn set_obj(&self, key: &str, val: &Data) {
        unsafe { obs::obs_data_set_obj(self.0, cs(key).as_ptr(), val.0) }
    }

    pub fn set_array(&self, key: &str, val: &DataArray) {
        unsafe { obs::obs_data_set_array(self.0, cs(key).as_ptr(), val.0) }
    }

    pub fn set_double(&self, key: &str, val: f64) {
        unsafe { obs::obs_data_set_double(self.0, cs(key).as_ptr(), val) }
    }

    pub fn erase(&self, key: &str) {
        unsafe { obs::obs_data_erase(self.0, cs(key).as_ptr()) }
    }

    /// 담긴 값을 모두 지우고 `other` 의 값으로 채운다.
    pub fn replace_with(&self, other: &Data) {
        unsafe {
            obs::obs_data_clear(self.0);
            obs::obs_data_apply(self.0, other.0);
        }
    }

    pub fn get_str(&self, key: &str) -> String {
        unsafe { st(obs::obs_data_get_string(self.0, cs(key).as_ptr())) }
    }

    pub fn get_int(&self, key: &str) -> i64 {
        unsafe { obs::obs_data_get_int(self.0, cs(key).as_ptr()) }
    }

    pub fn get_bool(&self, key: &str) -> bool {
        unsafe { obs::obs_data_get_bool(self.0, cs(key).as_ptr()) }
    }

    /// 값이 적혀 있지 않으면 `default` 를 준다(OBS 가 "멀티뷰에 표시"를 켠 채로 시작하는 것과 같다).
    pub fn get_bool_or(&self, key: &str, default: bool) -> bool {
        unsafe {
            let key = cs(key);
            if obs::obs_data_has_user_value(self.0, key.as_ptr()) {
                obs::obs_data_get_bool(self.0, key.as_ptr())
            } else {
                default
            }
        }
    }

    pub fn get_obj(&self, key: &str) -> Option<Data> {
        unsafe { Data::from_owned(obs::obs_data_get_obj(self.0, cs(key).as_ptr())) }
    }

    pub fn get_array(&self, key: &str) -> Option<DataArray> {
        let p = unsafe { obs::obs_data_get_array(self.0, cs(key).as_ptr()) };
        (!p.is_null()).then_some(DataArray(p))
    }
}

impl Default for Data {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        unsafe { obs::obs_data_release(self.0) }
    }
}

/// 참조 하나를 가진 `obs_data_array_t`.
pub struct DataArray(*mut obs::obs_data_array_t);

impl DataArray {
    pub fn new() -> Self {
        Self(unsafe { obs::obs_data_array_create() })
    }

    /// # Safety
    /// 호출자가 가진 참조 하나를 넘겨받는다.
    pub unsafe fn from_owned(p: *mut obs::obs_data_array_t) -> Option<Self> {
        (!p.is_null()).then_some(Self(p))
    }

    pub fn as_ptr(&self) -> *mut obs::obs_data_array_t {
        self.0
    }

    pub fn len(&self) -> usize {
        unsafe { obs::obs_data_array_count(self.0) }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn item(&self, idx: usize) -> Option<Data> {
        unsafe { Data::from_owned(obs::obs_data_array_item(self.0, idx)) }
    }

    pub fn push(&self, item: &Data) {
        unsafe {
            obs::obs_data_array_push_back(self.0, item.0);
        }
    }

    pub fn append(&self, other: &DataArray) {
        unsafe { obs::obs_data_array_push_back_array(self.0, other.0) }
    }
}

impl Default for DataArray {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DataArray {
    fn drop(&mut self) {
        unsafe { obs::obs_data_array_release(self.0) }
    }
}

/// 참조 하나를 가진 소스(입력·장면·필터·전환).
pub struct Source(*mut obs::obs_source_t);

impl Source {
    /// # Safety
    /// 호출자가 가진 참조 하나를 넘겨받는다.
    pub unsafe fn from_owned(p: *mut obs::obs_source_t) -> Option<Self> {
        (!p.is_null()).then_some(Self(p))
    }

    /// # Safety
    /// `p` 는 null 이거나 살아 있는 소스여야 한다. 참조를 하나 더 잡는다.
    pub unsafe fn from_borrowed(p: *mut obs::obs_source_t) -> Option<Self> {
        if p.is_null() {
            return None;
        }
        Self::from_owned(obs::obs_source_get_ref(p))
    }

    pub fn by_name(name: &str) -> Option<Self> {
        unsafe { Self::from_owned(obs::obs_get_source_by_name(cs(name).as_ptr())) }
    }

    pub fn by_uuid(uuid: &str) -> Option<Self> {
        unsafe { Self::from_owned(obs::obs_get_source_by_uuid(cs(uuid).as_ptr())) }
    }

    pub fn create(id: &str, name: &str, settings: Option<&Data>) -> Option<Self> {
        let settings = settings.map_or(ptr::null_mut(), Data::as_ptr);
        // OBS 처럼 화면 스레드에서 만든다. Qt 객체를 품는 소스(VST 필터 등)는 만든 스레드의 메시지 줄에
        // 매이므로, 다른 스레드에서 만들면 그 소스의 창이 뜨지 않는다.
        crate::ui::run_sync(|| unsafe {
            Self::from_owned(obs::obs_source_create(
                cs(id).as_ptr(),
                cs(name).as_ptr(),
                settings,
                ptr::null_mut(),
            ))
        })
    }

    /// 저장 목록과 이름 찾기에 나오지 않는 소스.
    pub fn create_private(id: &str, name: &str, settings: Option<&Data>) -> Option<Self> {
        let settings = settings.map_or(ptr::null_mut(), Data::as_ptr);
        crate::ui::run_sync(|| unsafe {
            Self::from_owned(obs::obs_source_create_private(
                cs(id).as_ptr(),
                cs(name).as_ptr(),
                settings,
            ))
        })
    }

    pub fn ptr(&self) -> *mut obs::obs_source_t {
        self.0
    }

    pub fn name(&self) -> String {
        unsafe { st(obs::obs_source_get_name(self.0)) }
    }

    pub fn set_name(&self, name: &str) {
        unsafe { obs::obs_source_set_name(self.0, cs(name).as_ptr()) }
    }

    pub fn uuid(&self) -> String {
        unsafe { st(obs::obs_source_get_uuid(self.0)) }
    }

    /// 판 번호가 붙은 종류 이름(예: `text_gdiplus_v3`).
    pub fn id(&self) -> String {
        unsafe { st(obs::obs_source_get_id(self.0)) }
    }

    /// 판 번호를 뗀 종류 이름(예: `text_gdiplus`).
    pub fn kind(&self) -> String {
        unsafe { st(obs::obs_source_get_unversioned_id(self.0)) }
    }

    pub fn flags(&self) -> u32 {
        unsafe { obs::obs_source_get_output_flags(self.0) }
    }

    pub fn has_video(&self) -> bool {
        self.flags() & obs::OBS_SOURCE_VIDEO != 0
    }

    pub fn has_audio(&self) -> bool {
        self.flags() & obs::OBS_SOURCE_AUDIO != 0
    }

    pub fn is_scene(&self) -> bool {
        unsafe { obs::obs_source_is_scene(self.0) && !obs::obs_source_is_group(self.0) }
    }

    pub fn size(&self) -> (u32, u32) {
        unsafe {
            (
                obs::obs_source_get_width(self.0),
                obs::obs_source_get_height(self.0),
            )
        }
    }

    pub fn settings(&self) -> Data {
        unsafe { Data::from_owned(obs::obs_source_get_settings(self.0)) }.unwrap_or_default()
    }

    pub fn update(&self, settings: &Data) {
        unsafe { obs::obs_source_update(self.0, settings.as_ptr()) }
    }

    /// 저장 파일에 들어가는 모양 그대로(설정, 필터, 음량 포함).
    pub fn saved(&self) -> Option<Data> {
        unsafe { Data::from_owned(obs::obs_save_source(self.0)) }
    }

    /// 설정 창에는 나오지 않는 숨은 설정. 저장 파일에는 같이 들어간다.
    pub fn private_settings(&self) -> Data {
        unsafe { Data::from_owned(obs::obs_source_get_private_settings(self.0)) }.unwrap_or_default()
    }

    /// 저장 목록에서 빼고, 이 소스를 쓰는 장면 항목들도 떨어져 나가게 한다.
    pub fn remove(&self) {
        unsafe { obs::obs_source_remove(self.0) }
    }
}

// SAFETY: 소스는 참조 수로 관리되고 libobs 가 스레드 안전하게 다룬다.
unsafe impl Send for Source {}

impl Clone for Source {
    fn clone(&self) -> Self {
        // 우리가 참조를 하나 들고 있으니 소스는 살아 있고, 그래서 참조를 더 잡는 데 실패하지 않는다.
        Self(unsafe { obs::obs_source_get_ref(self.0) })
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe { obs::obs_source_release(self.0) }
    }
}

/// `vec2` 를 만든다.
pub fn v2(x: f32, y: f32) -> obs::vec2 {
    // SAFETY: vec2 는 f32 두 개짜리 공용체다.
    unsafe { std::mem::transmute::<[f32; 2], obs::vec2>([x, y]) }
}

pub fn xy(v: &obs::vec2) -> (f32, f32) {
    // SAFETY: 공용체의 어느 쪽으로 읽어도 f32 두 개다.
    let p = unsafe { v.__bindgen_anon_1.ptr };
    (p[0], p[1])
}

/// libobs 의 `matrix4` 와 같은 모양. 바인딩에는 속이 비어 있어서 따로 둔다.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default, Debug)]
pub struct M4 {
    pub x: [f32; 4],
    pub y: [f32; 4],
    pub z: [f32; 4],
    pub t: [f32; 4],
}

impl M4 {
    pub fn as_obs(&mut self) -> *mut obs::matrix4 {
        self as *mut M4 as *mut obs::matrix4
    }

    /// 단위 좌표 → 캔버스 좌표.
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            x * self.x[0] + y * self.y[0] + self.t[0],
            x * self.x[1] + y * self.y[1] + self.t[1],
        )
    }

    /// 캔버스 좌표 → 단위 좌표. 넓이가 없는 상자는 `None`.
    pub fn invert(&self, px: f32, py: f32) -> Option<(f32, f32)> {
        let (a, b, c, d) = (self.x[0], self.x[1], self.y[0], self.y[1]);
        let det = a * d - b * c;
        if det.abs() < 1e-6 {
            return None;
        }
        let (dx, dy) = (px - self.t[0], py - self.t[1]);
        Some(((d * dx - c * dy) / det, (a * dy - b * dx) / det))
    }

    /// 이 변환을 먼저 하고 `outer` 를 이어서 하는 변환. 묶음 안 항목의 네모를 캔버스 좌표로 옮길 때 쓴다.
    pub fn then(&self, outer: &M4) -> M4 {
        let turn = |v: &[f32; 4]| {
            [
                v[0] * outer.x[0] + v[1] * outer.y[0],
                v[0] * outer.x[1] + v[1] * outer.y[1],
                0.0,
                0.0,
            ]
        };
        let (tx, ty) = outer.apply(self.t[0], self.t[1]);
        M4 {
            x: turn(&self.x),
            y: turn(&self.y),
            z: [0.0, 0.0, 1.0, 0.0],
            t: [tx, ty, 0.0, 1.0],
        }
    }

    /// 캔버스에서 잰 거리 `(dx, dy)` 를 이 변환 안쪽의 거리로 바꾼다(자리 옮김은 빼고 돌림·늘림만 되돌린다).
    pub fn unturn(&self, dx: f32, dy: f32) -> Option<(f32, f32)> {
        let (a, b, c, d) = (self.x[0], self.x[1], self.y[0], self.y[1]);
        let det = a * d - b * c;
        if det.abs() < 1e-6 {
            return None;
        }
        Some(((d * dx - c * dy) / det, (a * dy - b * dx) / det))
    }
}

/// 16 바이트 정렬된 `vec4`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C, align(16))]
pub struct V4(pub [f32; 4]);

impl V4 {
    pub fn as_obs(&self) -> *const obs::vec4 {
        self as *const V4 as *const obs::vec4
    }
}

/// 다른 스레드로 넘겨도 되는 포인터. libobs 객체는 스레드 안전하게 만들어져 있다.
#[derive(Clone, Copy)]
pub struct SendPtr<T>(pub *mut T);
unsafe impl<T> Send for SendPtr<T> {}
unsafe impl<T> Sync for SendPtr<T> {}

/// `id` 가 등록된 종류 목록에 있는지 본다. `list` 는 `obs_enum_*_types` 중 하나.
pub fn enum_ids(list: unsafe extern "C" fn(usize, *mut *const c_char) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut idx = 0;
    loop {
        let mut id: *const c_char = ptr::null();
        if !unsafe { list(idx, &mut id) } {
            break;
        }
        out.push(unsafe { st(id) });
        idx += 1;
    }
    out
}
