//! HTTPS 요청. Windows 에 들어 있는 WinHTTP 를 그대로 쓴다(인증서 검사와 프록시 설정은 Windows 를 따른다).
//!
//! 플랫폼 공식 API, GIPHY 검색, 새 버전 확인과 받기에만 쓴다. `https://` 주소만 받는다.

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

use anyhow::{anyhow, bail};
use serde_json::Value;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};

const ACCESS_AUTOMATIC_PROXY: u32 = 4;
const FLAG_SECURE: u32 = 0x0080_0000;
const QUERY_STATUS_CODE: u32 = 19;
const QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
const ADDREQ_FLAG_ADD: u32 = 0x2000_0000;

/// JSON 응답이 이보다 크면 받지 않는다.
pub const JSON_LIMIT: usize = 4 * 1024 * 1024;

pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 열어 둔 WinHTTP 손잡이. 버릴 때 닫는다.
struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void, what: &str) -> anyhow::Result<Self> {
        if raw.is_null() {
            bail!("{what} (인터넷 연결을 확인해 주세요.)");
        }
        Ok(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

/// `https://host[:port]/path?query` 를 (host, port, path)로 나눈다.
fn split(url: &str) -> anyhow::Result<(String, u16, String)> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| anyhow!("https:// 주소만 쓸 수 있습니다."))?;
    let (authority, path) = match rest.find(['/', '?']) {
        Some(at) if rest.as_bytes()[at] == b'/' => (&rest[..at], rest[at..].to_string()),
        Some(at) => (&rest[..at], format!("/{}", &rest[at..])),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| anyhow!("주소의 포트가 잘못됐습니다."))?),
        None => (authority, 443),
    };
    if host.is_empty() || host.contains('@') {
        bail!("주소가 잘못됐습니다.");
    }
    Ok((host.to_string(), port, path))
}

/// 요청을 보내고 응답 전체를 받는다. 본문이 `limit` 를 넘으면 그만둔다.
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    limit: usize,
) -> anyhow::Result<Response> {
    let mut out = Vec::new();
    let status = exchange(method, url, headers, body, &mut |chunk| {
        if out.len() + chunk.len() > limit {
            bail!("응답이 너무 큽니다.");
        }
        out.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(Response { status, body: out })
}

/// 큰 파일을 받아 `dest` 에 쓴다. 받은 바이트 수를 `progress` 로 알린다. 응답 코드를 돌려준다.
/// 200 번대가 아니면 파일을 남기지 않는다. `limit` 를 넘으면 그만둔다.
pub fn download(url: &str, dest: &Path, limit: u64, progress: &mut dyn FnMut(u64)) -> anyhow::Result<u32> {
    use std::io::Write;
    let mut file = std::fs::File::create(dest).map_err(|e| anyhow!("받을 파일을 만들지 못했습니다: {e}"))?;
    let mut got = 0u64;
    let result = exchange("GET", url, &[], None, &mut |chunk| {
        got += chunk.len() as u64;
        if got > limit {
            bail!("파일이 예상보다 큽니다.");
        }
        file.write_all(chunk).map_err(|e| anyhow!("파일에 쓰지 못했습니다: {e}"))?;
        progress(got);
        Ok(())
    });
    let done = result.and_then(|status| {
        file.flush().map_err(|e| anyhow!("파일에 쓰지 못했습니다: {e}"))?;
        Ok(status)
    });
    drop(file);
    if !matches!(done, Ok(status) if (200..300).contains(&status)) {
        let _ = std::fs::remove_file(dest);
    }
    done
}

/// 요청을 보내고 응답 본문을 조각마다 `sink` 에 넘긴다. 응답 코드를 돌려준다.
fn exchange(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    sink: &mut dyn FnMut(&[u8]) -> anyhow::Result<()>,
) -> anyhow::Result<u32> {
    let (host, port, path) = split(url)?;
    unsafe {
        let session = Handle::new(
            WinHttpOpen(wide("HooK-Live").as_ptr(), ACCESS_AUTOMATIC_PROXY, ptr::null(), ptr::null(), 0),
            "인터넷 연결을 열지 못했습니다.",
        )?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 20_000, 30_000);
        let connect = Handle::new(
            WinHttpConnect(session.0, wide(&host).as_ptr(), port, 0),
            "서버에 연결하지 못했습니다.",
        )?;
        let req = Handle::new(
            WinHttpOpenRequest(
                connect.0,
                wide(method).as_ptr(),
                wide(&path).as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                FLAG_SECURE,
            ),
            "요청을 만들지 못했습니다.",
        )?;
        if !headers.is_empty() {
            let mut lines = String::new();
            for (name, value) in headers {
                // 줄바꿈이 끼어들면 다른 머리글을 꾸며 넣을 수 있다.
                if name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
                    bail!("요청 머리글에 쓸 수 없는 글자가 있습니다.");
                }
                lines.push_str(&format!("{name}: {value}\r\n"));
            }
            let lines = wide(&lines);
            if WinHttpAddRequestHeaders(req.0, lines.as_ptr(), u32::MAX, ADDREQ_FLAG_ADD) == 0 {
                bail!("요청 머리글을 붙이지 못했습니다.");
            }
        }
        let (data, len) = match body {
            Some(b) => (b.as_ptr() as *const c_void, b.len() as u32),
            None => (ptr::null(), 0),
        };
        if WinHttpSendRequest(req.0, ptr::null(), 0, data, len, len, 0) == 0
            || WinHttpReceiveResponse(req.0, ptr::null_mut()) == 0
        {
            bail!("{host} 에 닿지 못했습니다. 인터넷 연결을 확인해 주세요.");
        }
        let mut status = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.0,
            QUERY_STATUS_CODE | QUERY_FLAG_NUMBER,
            ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut size,
            ptr::null_mut(),
        );
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut available = 0u32;
            if WinHttpQueryDataAvailable(req.0, &mut available) == 0 {
                bail!("응답을 끝까지 받지 못했습니다.");
            }
            if available == 0 {
                break;
            }
            let want = (available as usize).min(buf.len());
            let mut read = 0u32;
            if WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, want as u32, &mut read) == 0 {
                bail!("응답을 끝까지 받지 못했습니다.");
            }
            if read == 0 {
                break;
            }
            sink(&buf[..read as usize])?;
        }
        Ok(status)
    }
}

pub fn get(url: &str, headers: &[(&str, &str)]) -> anyhow::Result<Response> {
    request("GET", url, headers, None, JSON_LIMIT)
}

/// `application/x-www-form-urlencoded` 로 보낸다.
pub fn post_form(url: &str, headers: &[(&str, &str)], pairs: &[(&str, &str)]) -> anyhow::Result<Response> {
    let body = form(pairs);
    let mut all = vec![("Content-Type", "application/x-www-form-urlencoded")];
    all.extend_from_slice(headers);
    request("POST", url, &all, Some(body.as_bytes()), JSON_LIMIT)
}

/// JSON 본문을 보낸다. `method` 는 POST, PATCH, PUT.
pub fn send_json(method: &str, url: &str, headers: &[(&str, &str)], body: &Value) -> anyhow::Result<Response> {
    let text = body.to_string();
    let mut all = vec![("Content-Type", "application/json")];
    all.extend_from_slice(headers);
    request(method, url, &all, Some(text.as_bytes()), JSON_LIMIT)
}

/// 주소에 넣을 수 있게 글자를 바꾼다.
pub fn enc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// `%XX` 와 `+` 를 원래 글자로 돌린다.
pub fn dec(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_urls() {
        assert_eq!(split("https://a.b/c?d=1").unwrap(), ("a.b".into(), 443, "/c?d=1".into()));
        assert_eq!(split("https://a.b:8443").unwrap(), ("a.b".into(), 8443, "/".into()));
        assert_eq!(split("https://a.b?x=1").unwrap(), ("a.b".into(), 443, "/?x=1".into()));
        assert!(split("http://a.b/").is_err());
        assert!(split("https://user@a.b/").is_err());
    }

    #[test]
    fn encodes_and_decodes() {
        assert_eq!(enc("가 b&c"), "%EA%B0%80%20b%26c");
        assert_eq!(dec("%EA%B0%80+b%26c"), "가 b&c");
        assert_eq!(dec("100%"), "100%");
    }
}
