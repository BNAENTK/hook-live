//! Windows 에 직접 묻는 것들: 값 잠그기(DPAPI), 파일·폴더 고르는 창, 알림 창.

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
};
use windows_sys::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, ShellExecuteW, BIF_NEWDIALOGSTYLE,
    BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn confirm_exit(owner: *mut c_void) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO};
    unsafe {
        MessageBoxW(
            owner,
            wide("송출·녹화·다시보기 또는 가상 카메라가 작동 중입니다. 모두 중지하고 HooK Live를 닫을까요?").as_ptr(),
            wide("HooK Live 종료").as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// 값을 지금 Windows 사용자만 풀 수 있게 잠근다. 결과는 16진수 글자다.
pub fn protect(plain: &str) -> Option<String> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        let ok = CryptProtectData(
            &input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            0,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let sealed = hex(std::slice::from_raw_parts(output.pbData, output.cbData as usize));
        LocalFree(output.pbData as *mut c_void);
        Some(sealed)
    }
}

pub fn unprotect(sealed: &str) -> Option<String> {
    let bytes = unhex(sealed)?;
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        let ok = CryptUnprotectData(
            &input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            0,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let plain = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData as *mut c_void);
        String::from_utf8(plain).ok()
    }
}

/// OBS 가 쓰는 파일 종류 글자("그림 (*.png *.jpg);;모든 파일 (*.*)")를 Windows 것으로 바꾼다.
fn filter_spec(filter: &str) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    for part in filter.split(";;").map(str::trim).filter(|p| !p.is_empty()) {
        let patterns = match (part.rfind('('), part.rfind(')')) {
            (Some(open), Some(close)) if close > open => {
                part[open + 1..close].split_whitespace().collect::<Vec<_>>().join(";")
            }
            _ => "*.*".to_string(),
        };
        out.extend(part.encode_utf16());
        out.push(0);
        out.extend(patterns.encode_utf16());
        out.push(0);
    }
    if out.is_empty() {
        out.extend("모든 파일 (*.*)".encode_utf16());
        out.push(0);
        out.extend("*.*".encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

/// 파일을 고르는 창. `save` 면 저장할 이름을 묻는다. 취소하면 `None`.
pub fn pick_file(
    owner: *mut c_void,
    filter: &str,
    save: bool,
    name: &str,
    dir: Option<&str>,
) -> Option<String> {
    let dir = dir.map(wide);
    let spec = filter_spec(filter);
    let mut file = vec![0u16; 4096];
    for (slot, unit) in file.iter_mut().zip(name.encode_utf16().take(4000)) {
        *slot = unit;
    }
    // 저장할 때 확장자를 안 쓰면 붙여 줄 것. 이름에 있는 확장자를 그대로 쓴다.
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(wide);
    unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner;
        ofn.lpstrFilter = spec.as_ptr();
        ofn.lpstrFile = file.as_mut_ptr();
        ofn.nMaxFile = file.len() as u32;
        ofn.lpstrDefExt = ext.as_ref().map_or(ptr::null(), |e| e.as_ptr());
        ofn.lpstrInitialDir = dir.as_ref().map_or(ptr::null(), |d| d.as_ptr());
        ofn.Flags = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST;
        let ok = if save {
            ofn.Flags |= OFN_OVERWRITEPROMPT;
            GetSaveFileNameW(&mut ofn)
        } else {
            ofn.Flags |= OFN_FILEMUSTEXIST;
            GetOpenFileNameW(&mut ofn)
        };
        (ok != 0).then(|| from_wide(&file))
    }
}

/// 폴더를 고르는 창. 취소하면 `None`.
pub fn pick_folder(owner: *mut c_void, title: &str) -> Option<String> {
    let title = wide(title);
    let mut display = vec![0u16; 260];
    unsafe {
        let com = CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let mut info: BROWSEINFOW = std::mem::zeroed();
        info.hwndOwner = owner;
        info.pszDisplayName = display.as_mut_ptr();
        info.lpszTitle = title.as_ptr();
        info.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let pidl = SHBrowseForFolderW(&info);
        let mut picked = None;
        if !pidl.is_null() {
            let mut path = vec![0u16; 4096];
            if SHGetPathFromIDListW(pidl, path.as_mut_ptr()) != 0 {
                picked = Some(from_wide(&path));
            }
            CoTaskMemFree(pidl as *const c_void);
        }
        if com {
            CoUninitialize();
        }
        picked
    }
}

/// 탐색기로 폴더를 연다.
pub fn open(path: &Path) {
    let path = wide(&path.display().to_string());
    let verb = wide("open");
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// 기본 브라우저로 주소를 연다. `https://` 주소만 연다.
pub fn open_url(url: &str) -> bool {
    if !url.starts_with("https://") || url.contains(['"', ' ', '\r', '\n']) {
        return false;
    }
    open(Path::new(url));
    true
}

/// 추측할 수 없는 바이트. 로그인 요청을 구분하는 값에 쓴다.
pub fn random_bytes(len: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut out = vec![0u8; len];
    let status = unsafe {
        BCryptGenRandom(ptr::null_mut(), out.as_mut_ptr(), len as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
    };
    (status >= 0).then_some(out)
}

pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    use windows_sys::Win32::Security::Cryptography::BCryptHash;
    // Windows 10 부터 있는, 미리 열려 있는 SHA-256 손잡이(BCRYPT_SHA256_ALG_HANDLE).
    const SHA256: *mut c_void = 0x41 as *mut c_void;
    let mut out = [0u8; 32];
    let status = unsafe {
        BCryptHash(SHA256, ptr::null(), 0, data.as_ptr(), data.len() as u32, out.as_mut_ptr(), 32)
    };
    (status >= 0).then_some(out)
}

/// 파일의 SHA-256. 큰 파일(설치 파일)도 조금씩 읽어서 센다.
pub fn file_sha256(path: &Path) -> std::io::Result<[u8; 32]> {
    use std::io::Read;
    use windows_sys::Win32::Security::Cryptography::{
        BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData,
    };
    // 미리 열려 있는 SHA-256 손잡이(BCRYPT_SHA256_ALG_HANDLE).
    const SHA256: *mut c_void = 0x41 as *mut c_void;
    let failed = || std::io::Error::other("SHA-256 을 세지 못했습니다.");

    let mut file = std::fs::File::open(path)?;
    let mut hash: *mut c_void = ptr::null_mut();
    if unsafe { BCryptCreateHash(SHA256, &mut hash, ptr::null_mut(), 0, ptr::null(), 0, 0) } < 0 {
        return Err(failed());
    }
    let mut buf = vec![0u8; 1024 * 1024];
    let mut out = [0u8; 32];
    let result = loop {
        match file.read(&mut buf) {
            Ok(0) => break if unsafe { BCryptFinishHash(hash, out.as_mut_ptr(), 32, 0) } < 0 { Err(failed()) } else { Ok(out) },
            Ok(n) => {
                if unsafe { BCryptHashData(hash, buf.as_ptr(), n as u32, 0) } < 0 {
                    break Err(failed());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => break Err(e),
        }
    };
    unsafe {
        BCryptDestroyHash(hash);
    }
    result
}

/// 주소에 넣어도 되는 base64(채움 글자 없음).
pub fn base64url(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..=chunk.len() {
            out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// 지금 키가 눌려 있는지. 다른 프로그램을 쓰는 중에도 안다.
pub fn key_down(vk: u32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

/// 맨 앞에 나와 있는 창의 (제목, 실행 파일 이름).
pub fn foreground() -> Option<(String, String)> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut title = vec![0u16; 512];
        let len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
        let title = String::from_utf16_lossy(&title[..len]);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let mut exe = String::new();
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !process.is_null() {
            let mut path = vec![0u16; 1024];
            let mut size = path.len() as u32;
            if QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0 {
                let full = String::from_utf16_lossy(&path[..size as usize]);
                exe = full.rsplit(['\\', '/']).next().unwrap_or_default().to_string();
            }
            CloseHandle(process);
        }
        Some((title, exe))
    }
}

/// 화면이 뜨기 전에 생긴 문제를 알리는 창.
pub fn alert(message: &str) {
    let text = wide(message);
    let title = wide("HooK Live");
    unsafe {
        MessageBoxW(ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}
