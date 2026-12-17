//! 자동 업데이트.
//!
//! 1. 켤 때와 30분마다(화면이 부른다) 공개 저장소의 최신 릴리스를 본다.
//! 2. 새 판이 있으면 화면이 묻는다. 저절로 받지 않는다. 방송 중에 대역폭을 뺏으면 안 된다.
//! 3. 받겠다고 하면 설치 파일을 받아, 릴리스에 적힌 크기와 SHA-256 이 맞는지 본다.
//! 4. "다시 시작해서 설치"를 누르면 프로그램을 끄고 설치 파일을 조용히 돌린 뒤 다시 켠다.
//!    나중으로 미루면 프로그램을 끌 때 설치한다.
//!
//! 이 PC 의 정보는 보내지 않는다. 받는 곳은 `github.com/BNAENTK/hook-live` 의 릴리스뿐이다.
//! 설치 파일이 기다렸다가 덮어쓰고 다시 켜는 일은 `installer/hook-live.nsi` 가 한다.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{blocking, http, text, win, with_engine, AppState, Reply};

/// 새 버전을 찾아보는 곳(공개 저장소의 릴리스).
const RELEASES_API: &str = "https://api.github.com/repos/BNAENTK/hook-live/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/BNAENTK/hook-live/releases";
/// 설치 파일은 이 주소 아래에서만 받는다.
const ASSET_PREFIX: &str = "https://github.com/BNAENTK/hook-live/releases/download/";
/// 자동으로 안 될 때 사람이 직접 받는 주소.
const MANUAL_URL: &str = "https://github.com/BNAENTK/hook-live/releases/latest/download/HooK-Live-Setup.exe";
/// 릴리스에 올리는 설치 파일 이름의 앞부분.
const SETUP_NAME: &str = "HooK-Live-Setup";
/// 설치 파일이 이보다 크다고 적혀 있으면 받지 않는다.
const SIZE_LIMIT: u64 = 1024 * 1024 * 1024;
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// 화면에 보내는 상태.
#[derive(Clone, Serialize)]
pub struct Status {
    /// `idle`, `checking`, `available`, `not-available`, `downloading`, `downloaded`, `error`
    status: &'static str,
    current: &'static str,
    /// 새 판 번호. 아직 모르면 비어 있다.
    version: String,
    percent: u8,
    error: String,
    /// 설치해서 쓰는 프로그램인가. 폴더째 옮겨 돌리는 것은 업데이트하지 않는다.
    installed: bool,
    /// 바뀐 점을 볼 수 있는 릴리스 쪽.
    page: String,
    manual: &'static str,
}

/// 받아서 확인까지 끝낸 설치 파일.
struct Ready {
    path: PathBuf,
    sha256: [u8; 32],
}

struct Inner {
    status: &'static str,
    version: String,
    percent: u8,
    error: String,
    page: String,
    ready: Option<Ready>,
    /// 설치한 뒤 프로그램을 다시 켠다("다시 시작해서 설치"를 눌렀을 때).
    relaunch: bool,
}

static STATE: Mutex<Inner> = Mutex::new(Inner {
    status: "idle",
    version: String::new(),
    percent: 0,
    error: String::new(),
    page: String::new(),
    ready: None,
    relaunch: false,
});

fn lock() -> MutexGuard<'static, Inner> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn snapshot() -> Status {
    let inner = lock();
    Status {
        status: inner.status,
        current: CURRENT,
        version: inner.version.clone(),
        percent: inner.percent,
        error: inner.error.clone(),
        installed: install_dir().is_some(),
        page: if inner.page.is_empty() { RELEASES_PAGE.into() } else { inner.page.clone() },
        manual: MANUAL_URL,
    }
}

/// 상태를 바꾸고 화면에 알린다.
fn set(app: &AppHandle, change: impl FnOnce(&mut Inner)) {
    change(&mut lock());
    let _ = app.emit("update-status", snapshot());
}

fn fail(app: &AppHandle, error: String) {
    log::warn!("업데이트: {error}");
    set(app, |s| {
        s.status = "error";
        s.error = error;
    });
}

/// 설치된 폴더. 설치 파일이 놓는 `uninstall.exe` 가 옆에 있으면 설치해서 쓰는 것이다.
fn install_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join("uninstall.exe").is_file().then(|| dir.to_path_buf())
}

/// "v1.2.3" 을 숫자 묶음으로 읽는다.
fn version(text: &str) -> Vec<u64> {
    text.trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-', '+'])
        .map_while(|part| part.parse().ok())
        .collect()
}

struct Asset {
    url: String,
    size: u64,
    sha256: [u8; 32],
}

struct Release {
    version: String,
    page: String,
    asset: Option<Asset>,
}

fn hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn allowed(url: &str) -> bool {
    url.starts_with(ASSET_PREFIX) || (cfg!(feature = "update-test") && url.starts_with("file:"))
}

/// 릴리스에 붙은 파일 가운데 설치 파일을 고른다. 크기와 SHA-256 이 적혀 있어야 한다.
fn pick_asset(assets: &Value) -> Option<Asset> {
    let all = assets.as_array()?;
    let named = |want: &dyn Fn(&str) -> bool| all.iter().find(|a| a["name"].as_str().is_some_and(want));
    let found = named(&|n| n == "HooK-Live-Setup.exe")
        .or_else(|| named(&|n| n.starts_with(SETUP_NAME) && n.ends_with(".exe")))?;
    let url = found["browser_download_url"].as_str().filter(|u| allowed(u))?;
    let size = found["size"].as_u64().filter(|s| (1..=SIZE_LIMIT).contains(s))?;
    let sha256 = hex32(found["digest"].as_str()?.strip_prefix("sha256:")?)?;
    Some(Asset { url: url.to_string(), size, sha256 })
}

/// GitHub 의 릴리스 응답을 읽는다. 판 번호가 숫자와 점이 아니면 버린다(파일 이름에 쓴다).
fn parse(body: &Value) -> Option<Release> {
    let tag = body["tag_name"].as_str()?.trim().trim_start_matches(['v', 'V']);
    let plain = !tag.is_empty() && tag.len() <= 32 && tag.chars().all(|c| c.is_ascii_digit() || c == '.');
    if !plain || version(tag).is_empty() {
        return None;
    }
    let page = body["html_url"]
        .as_str()
        .filter(|u| u.starts_with("https://github.com/BNAENTK/hook-live/"))
        .unwrap_or(RELEASES_PAGE);
    Some(Release {
        version: tag.to_string(),
        page: page.to_string(),
        asset: pick_asset(&body["assets"]),
    })
}

/// 가장 새 릴리스를 읽는다. 릴리스가 아직 하나도 없으면 `None`.
fn latest() -> Result<Option<Release>, String> {
    // 시험할 때만: 릴리스 응답을 이 PC 의 파일에서 읽는다(`--features update-test`).
    #[cfg(feature = "update-test")]
    if let Some(feed) = std::env::var_os("HOOK_LIVE_UPDATE_FEED") {
        let body = std::fs::read(feed).map_err(|e| e.to_string())?;
        let body: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
        return Ok(parse(&body));
    }
    let resp = http::get(RELEASES_API, &[("Accept", "application/vnd.github+json")]).map_err(text)?;
    if resp.status == 404 {
        return Ok(None);
    }
    if !resp.ok() {
        return Err(format!("새 버전을 확인하지 못했습니다({}).", resp.status));
    }
    Ok(parse(&resp.json()))
}

fn newer(release: &Release) -> bool {
    version(&release.version) > version(CURRENT)
}

/// 파일이 릴리스에 적힌 것과 같은가.
fn intact(path: &Path, asset: &Asset) -> bool {
    path.metadata().is_ok_and(|m| m.len() == asset.size) && win::file_sha256(path).ok() == Some(asset.sha256)
}

fn receive(url: &str, dest: &Path, limit: u64, progress: &mut dyn FnMut(u64)) -> anyhow::Result<u32> {
    #[cfg(feature = "update-test")]
    if let Some(local) = url.strip_prefix("file:") {
        progress(std::fs::copy(local, dest)?);
        return Ok(200);
    }
    http::download(url, dest, limit, progress)
}

/// 받아 두는 폴더에서 이제 쓸모없는 것을 지운다. `keep` 은 남긴다.
fn sweep(dir: &Path, keep: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(SETUP_NAME) && (n.ends_with(".exe") || n.ends_with(".part")));
        if ours && keep != Some(path.as_path()) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// 켤 때 부른다. 지난번에 받다 만 것과, 이미 설치한 판의 설치 파일을 지운다.
pub fn tidy(home: &Path) {
    let dir = home.join("updates");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let stale = match name.strip_prefix(SETUP_NAME).and_then(|n| n.strip_prefix('-')) {
            Some(rest) if rest.ends_with(".part") => true,
            Some(rest) => rest.strip_suffix(".exe").is_some_and(|v| version(v) <= version(CURRENT)),
            None => false,
        };
        if stale {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// 가장 새 판을 받아 확인한다. 새 판이 없으면 `None`.
fn fetch(app: &AppHandle, dir: &Path) -> Result<Option<Ready>, String> {
    // 누른 시각의 가장 새 판을 받는다. 켤 때 본 뒤로 더 새 판이 나왔을 수 있다.
    let Some(release) = latest()?.filter(newer) else {
        return Ok(None);
    };
    let asset = release
        .asset
        .ok_or_else(|| format!("{} 판에는 받을 수 있는 설치 파일이 없습니다.", release.version))?;
    set(app, |s| {
        s.version = release.version.clone();
        s.page = release.page.clone();
    });
    std::fs::create_dir_all(dir).map_err(|e| format!("받을 폴더를 만들지 못했습니다: {e}"))?;
    let file = dir.join(format!("{SETUP_NAME}-{}.exe", release.version));
    // 지난번에 받아 둔 것이 그대로면 다시 받지 않는다.
    if !intact(&file, &asset) {
        sweep(dir, None);
        let part = file.with_extension("part");
        let mut shown = 0u8;
        let status = receive(&asset.url, &part, asset.size, &mut |got| {
            let percent = (got.saturating_mul(100) / asset.size).min(100) as u8;
            if percent != shown {
                shown = percent;
                set(app, |s| s.percent = percent);
            }
        })
        .map_err(text)?;
        if !(200..300).contains(&status) {
            return Err(format!("설치 파일을 받지 못했습니다({status})."));
        }
        if !intact(&part, &asset) {
            let _ = std::fs::remove_file(&part);
            return Err("받은 파일이 릴리스에 적힌 것과 다릅니다. 다시 시도해 주세요.".into());
        }
        std::fs::rename(&part, &file).map_err(|e| format!("받은 파일을 옮기지 못했습니다: {e}"))?;
    }
    Ok(Some(Ready { path: file, sha256: asset.sha256 }))
}

/// 지금 상태. 화면이 켜질 때 물어본다.
#[tauri::command]
pub fn update_state() -> Status {
    snapshot()
}

/// 공개 저장소에 더 새 릴리스가 있는지 본다. 받는 중이거나 받아 둔 것이 있으면 그대로 둔다.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Reply<Status> {
    {
        let mut inner = lock();
        if matches!(inner.status, "checking" | "downloading" | "downloaded") {
            drop(inner);
            return Ok(snapshot());
        }
        inner.status = "checking";
        inner.percent = 0;
    }
    let _ = app.emit("update-status", snapshot());
    match blocking(latest).await {
        Ok(Some(release)) if newer(&release) => set(&app, |s| {
            s.status = "available";
            s.version = release.version;
            s.page = release.page;
            s.error.clear();
        }),
        Ok(_) => set(&app, |s| {
            s.status = "not-available";
            s.error.clear();
        }),
        Err(e) => fail(&app, e),
    }
    Ok(snapshot())
}

/// 새 판을 받기 시작한다. 진행은 `update-status` 로 알린다.
#[tauri::command]
pub fn update_download(app: AppHandle, state: State<AppState>) -> Reply<()> {
    if install_dir().is_none() {
        return Err("설치하지 않고 돌리는 프로그램은 업데이트하지 않습니다. 설치 파일을 직접 받아 설치해 주세요.".into());
    }
    {
        let mut inner = lock();
        if matches!(inner.status, "downloading" | "downloaded") {
            return Ok(());
        }
        inner.status = "downloading";
        inner.percent = 0;
        inner.error.clear();
    }
    let _ = app.emit("update-status", snapshot());
    let dir = state.dirs.home.join("updates");
    std::thread::spawn(move || match fetch(&app, &dir) {
        Ok(Some(ready)) => set(&app, |s| {
            s.status = "downloaded";
            s.percent = 100;
            s.ready = Some(ready);
        }),
        Ok(None) => set(&app, |s| s.status = "not-available"),
        Err(e) => fail(&app, e),
    });
    Ok(())
}

/// 프로그램을 끄고 받아 둔 판을 설치한 뒤 다시 켠다.
#[tauri::command]
pub fn update_install(app: AppHandle, state: State<AppState>) -> Reply<()> {
    if lock().ready.is_none() {
        return Err("받아 둔 설치 파일이 없습니다.".into());
    }
    if with_engine(&state, |e| Ok(e.any_output())).unwrap_or(false) {
        return Err("송출·녹화·다시보기·가상 카메라를 모두 중지한 뒤 설치할 수 있습니다. 그대로 두면 프로그램을 끌 때 설치됩니다.".into());
    }
    let window = app.get_webview_window("main").ok_or("창을 찾지 못했습니다.")?;
    lock().relaunch = true;
    // 평소 끄는 길(장면 저장, 엔진 내리기)을 그대로 탄다. 다 내려간 뒤 `on_exit` 가 설치 파일을 돌린다.
    window.close().map_err(|e| e.to_string())
}

/// 프로그램이 꺼지기 직전, 엔진이 다 내려간 뒤에 부른다. 받아 둔 판이 있으면 조용히 설치한다.
pub fn on_exit() {
    let (ready, relaunch) = {
        let mut inner = lock();
        (inner.ready.take(), inner.relaunch)
    };
    let (Some(ready), Some(dir)) = (ready, install_dir()) else {
        return;
    };
    // 받은 뒤에 파일이 바뀌었으면 돌리지 않는다.
    if win::file_sha256(&ready.path).ok() != Some(ready.sha256) {
        log::warn!("업데이트: 받아 둔 설치 파일이 바뀌어 설치하지 않는다");
        let _ = std::fs::remove_file(&ready.path);
        return;
    }
    // /S 조용히, /RUN 끝나면 다시 켜기, /D 지금 설치된 폴더(따옴표 없이 맨 뒤에 와야 한다).
    let mut installer = Command::new(&ready.path);
    installer.raw_arg("/S");
    if relaunch {
        installer.raw_arg("/RUN");
    }
    installer.raw_arg(format!("/D={}", dir.display()));
    if let Some(folder) = ready.path.parent() {
        installer.current_dir(folder);
    }
    match installer.spawn() {
        Ok(_) => log::info!("업데이트: 설치 파일을 돌렸다(다시 켜기 {relaunch})"),
        Err(e) => log::warn!("업데이트: 설치 파일을 돌리지 못했다: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DIGEST: &str = "sha256:17bafd959f4f4f1d4f75265de6468082486a1f5e53ba58930c50aeaa8e08af5f";

    fn release(tag: &str, assets: Value) -> Value {
        json!({ "tag_name": tag, "html_url": "https://github.com/BNAENTK/hook-live/releases/tag/x", "assets": assets })
    }

    fn asset(name: &str, url: &str) -> Value {
        json!({ "name": name, "browser_download_url": url, "size": 1000, "digest": DIGEST })
    }

    #[test]
    fn compares_versions() {
        assert!(version("v0.2.0") > version("0.1.9"));
        assert!(version("0.10.0") > version("0.9.3"));
        assert!(version("1.0.0") == version("v1.0.0"));
        assert!(version("0.1.0") <= version("0.1.0"));
    }

    #[test]
    fn reads_a_release() {
        let good = "https://github.com/BNAENTK/hook-live/releases/download/v0.2.0/HooK-Live-Setup.exe";
        let found = parse(&release("v0.2.0", json!([asset("notes.txt", good), asset("HooK-Live-Setup.exe", good)]))).unwrap();
        assert_eq!(found.version, "0.2.0");
        let file = found.asset.unwrap();
        assert_eq!((file.url.as_str(), file.size, file.sha256[0]), (good, 1000, 0x17));
        // 판 번호가 붙은 이름도 받는다.
        assert!(parse(&release("0.2.0", json!([asset("HooK-Live-Setup-0.2.0.exe", good)]))).unwrap().asset.is_some());
    }

    #[test]
    fn refuses_what_it_cannot_trust() {
        let good = "https://github.com/BNAENTK/hook-live/releases/download/v0.2.0/HooK-Live-Setup.exe";
        // 다른 곳의 주소.
        for bad in [
            "https://github.com/someone/else/releases/download/v9/HooK-Live-Setup.exe",
            "https://github.com.evil.example/BNAENTK/hook-live/releases/download/v9/HooK-Live-Setup.exe",
            "http://github.com/BNAENTK/hook-live/releases/download/v9/HooK-Live-Setup.exe",
        ] {
            assert!(parse(&release("v0.2.0", json!([asset("HooK-Live-Setup.exe", bad)]))).unwrap().asset.is_none());
        }
        // 확인 값이 없거나 이상한 것.
        let mut no_digest = asset("HooK-Live-Setup.exe", good);
        no_digest["digest"] = json!(null);
        assert!(parse(&release("v0.2.0", json!([no_digest]))).unwrap().asset.is_none());
        let mut short = asset("HooK-Live-Setup.exe", good);
        short["digest"] = json!("sha256:abcd");
        assert!(parse(&release("v0.2.0", json!([short]))).unwrap().asset.is_none());
        let mut huge = asset("HooK-Live-Setup.exe", good);
        huge["size"] = json!(SIZE_LIMIT + 1);
        assert!(parse(&release("v0.2.0", json!([huge]))).unwrap().asset.is_none());
        // 파일 이름에 쓸 수 없는 판 번호.
        for tag in ["", "v", "latest", "v1.0/../../x", "1.0 beta"] {
            assert!(parse(&release(tag, json!([]))).is_none(), "{tag}");
        }
    }

    #[test]
    fn tidies_old_downloads() {
        let home = std::env::temp_dir().join(format!("hook-live-update-test-{}", std::process::id()));
        let dir = home.join("updates");
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join(format!("HooK-Live-Setup-{CURRENT}.exe"));
        let part = dir.join("HooK-Live-Setup-99.0.0.part");
        let new = dir.join("HooK-Live-Setup-99.0.0.exe");
        let other = dir.join("notes.txt");
        for file in [&old, &part, &new, &other] {
            std::fs::write(file, b"x").unwrap();
        }
        tidy(&home);
        assert!(!old.exists() && !part.exists() && new.exists() && other.exists());
        sweep(&dir, Some(&new));
        assert!(new.exists() && other.exists());
        sweep(&dir, None);
        assert!(!new.exists() && other.exists());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
