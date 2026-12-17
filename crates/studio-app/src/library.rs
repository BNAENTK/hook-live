//! 장면 묶음 여러 개와 프로필 여러 개.
//!
//! 장면 묶음은 `collections\<이름>.json`, 프로필은 `profiles\<이름>.json` 이다. 프로필에는
//! 영상·출력·단축키 같은 설정이 들어가고, 송출 대상과 플랫폼 연동은 프로필과 상관없이 하나다.
//! 지운 파일은 바로 없애지 않고 같은 폴더의 `.trash` 로 옮긴다.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};
use serde::Serialize;
use studio_engine::Snapshot;
use tauri::{AppHandle, Emitter, State};

use crate::settings::{write_json, Prefs};
use crate::{apply_extras, autosave, install_prefs, text, with_engine, with_settings, AppState, PrefsSaved, Reply};

#[derive(Serialize)]
pub struct Library {
    current: String,
    names: Vec<String>,
}

/// 파일 이름으로 쓸 수 있는 이름인지 보고 다듬어 돌려준다.
pub fn valid_name(name: &str) -> anyhow::Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("이름을 넣어 주세요.");
    }
    if name.chars().count() > 40 {
        bail!("이름은 40자까지 쓸 수 있습니다.");
    }
    if name.starts_with('.') || name.ends_with('.') || name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c)) {
        bail!("이름에 쓸 수 없는 글자가 있습니다( \\ / : * ? \" < > | ).");
    }
    // Windows 가 장치 이름으로 쓰는 것들은 파일 이름이 될 수 없다.
    let upper = name.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or_default();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n != "0" && n.bytes().all(|b| b.is_ascii_digit()));
    if matches!(stem, "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        bail!("'{name}' 은(는) Windows 가 쓰는 이름이라 쓸 수 없습니다.");
    }
    Ok(name.to_string())
}

/// 폴더에 있는 `<이름>.json` 의 이름들. `current` 는 파일이 아직 없어도 넣는다.
fn names(dir: &Path, current: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".json")?;
            // 저장하다 남은 파일(.json.tmp → 이름 끝이 .json 이 아니다)과 읽지 못해 남긴 사본은 뺀다.
            (!stem.ends_with(".broken") && valid_name(stem).is_ok()).then(|| stem.to_string())
        })
        .collect();
    if !out.iter().any(|n| n == current) {
        out.push(current.to_string());
    }
    out.sort();
    out
}

fn taken(list: &[String], name: &str) -> bool {
    // Windows 는 파일 이름의 대소문자를 가리지 않는다.
    list.iter().any(|n| n.to_lowercase() == name.to_lowercase())
}

/// 파일을 같은 폴더의 `.trash` 로 옮긴다.
fn trash(file: &Path) -> anyhow::Result<()> {
    let dir = file.parent().ok_or_else(|| anyhow!("폴더를 찾지 못했습니다."))?.join(".trash");
    std::fs::create_dir_all(&dir)?;
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("item");
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    std::fs::rename(file, dir.join(format!("{stem} {stamp}.json")))?;
    drop_backup(file);
    Ok(())
}

/// 엔진이 저장할 때 옆에 남기는 직전 사본(`<이름>.json.bak`)을 지운다. 본 파일이 떠난 뒤에는
/// 주인 없는 파일이 된다.
fn drop_backup(file: &Path) {
    let _ = std::fs::remove_file(file.with_extension("json.bak"));
}

fn current_collection(state: &AppState) -> Reply<String> {
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    Ok(guard.collection.clone())
}

fn collection_library(state: &AppState) -> Reply<Library> {
    let current = current_collection(state)?;
    Ok(Library {
        names: names(&state.dirs.collections, &current),
        current,
    })
}

/// 지금 묶음이 `name` 이라고 기억한다. 엔진에는 이미 그 묶음이 올라와 있어야 한다.
fn point_at(state: &AppState, name: &str, file: PathBuf) -> Reply<()> {
    *state.scenes.lock().map_err(|_| "장면 묶음 잠금이 깨졌습니다.".to_string())? = file;
    with_settings(state, |s| {
        s.collection = name.to_string();
        Ok(())
    })
}

// ── 장면 묶음 ─────────────────────────────────────────────────────────

#[tauri::command]
pub fn collections(state: State<AppState>) -> Reply<Library> {
    collection_library(&state)
}

/// 다른 장면 묶음으로 바꾼다. 지금 묶음은 먼저 저장한다. 송출·녹화 중에는 바꿀 수 없다.
fn switch(state: &AppState, name: &str) -> Reply<Snapshot> {
    let name = valid_name(name).map_err(text)?;
    let file = state.dirs.collection(&name);
    if !file.is_file() {
        return Err(format!("'{name}' 장면 묶음이 없습니다."));
    }
    let snap = with_engine(state, |e| {
        autosave(e, state);
        e.load_collection(&file)?;
        e.clear_history();
        Ok(e.snapshot())
    })?;
    point_at(state, &name, file)?;
    Ok(snap)
}

#[tauri::command]
pub fn collection_switch(state: State<AppState>, name: String) -> Reply<Snapshot> {
    if name.trim() == current_collection(&state)? {
        return with_engine(&state, |e| Ok(e.snapshot()));
    }
    switch(&state, &name)
}

/// 화면 캡처 하나만 든 새 묶음을 만들어 그리로 옮긴다.
#[tauri::command]
pub fn collection_new(state: State<AppState>, name: String) -> Reply<Snapshot> {
    let name = valid_name(&name).map_err(text)?;
    if taken(&collection_library(&state)?.names, &name) {
        return Err(format!("'{name}' 장면 묶음이 이미 있습니다."));
    }
    let file = state.dirs.collection(&name);
    let snap = with_engine(&state, |e| {
        if e.any_output() {
            bail!("송출·녹화·다시보기·가상 카메라를 모두 중지한 뒤 새 묶음을 만들 수 있습니다.");
        }
        autosave(e, &state);
        e.default_collection()?;
        e.clear_history();
        e.save_collection(&file)?;
        Ok(e.snapshot())
    })?;
    point_at(&state, &name, file)?;
    Ok(snap)
}

/// 지금 묶음을 새 이름으로 하나 더 만들어 그리로 옮긴다.
#[tauri::command]
pub fn collection_copy(state: State<AppState>, name: String) -> Reply<Snapshot> {
    let name = valid_name(&name).map_err(text)?;
    if taken(&collection_library(&state)?.names, &name) {
        return Err(format!("'{name}' 장면 묶음이 이미 있습니다."));
    }
    let file = state.dirs.collection(&name);
    let snap = with_engine(&state, |e| {
        autosave(e, &state);
        e.save_collection(&file)?;
        Ok(e.snapshot())
    })?;
    point_at(&state, &name, file)?;
    Ok(snap)
}

/// 지금 묶음의 이름을 바꾼다.
#[tauri::command]
pub fn collection_rename(state: State<AppState>, name: String) -> Reply<Library> {
    let name = valid_name(&name).map_err(text)?;
    let current = current_collection(&state)?;
    if name == current {
        return collection_library(&state);
    }
    // 대소문자만 바꾸는 것은 같은 파일이라 괜찮다.
    if name.to_lowercase() != current.to_lowercase() && taken(&collection_library(&state)?.names, &name) {
        return Err(format!("'{name}' 장면 묶음이 이미 있습니다."));
    }
    let (from, to) = (state.dirs.collection(&current), state.dirs.collection(&name));
    with_engine(&state, |e| {
        e.save_collection(&from)?;
        std::fs::rename(&from, &to)?;
        drop_backup(&from);
        Ok(())
    })?;
    point_at(&state, &name, to)?;
    collection_library(&state)
}

/// 묶음을 지운다(`.trash` 로 옮긴다). 지금 쓰는 묶음이면 다른 묶음으로 먼저 옮긴다.
#[tauri::command]
pub fn collection_remove(app: AppHandle, state: State<AppState>, name: String) -> Reply<Library> {
    let name = valid_name(&name).map_err(text)?;
    let lib = collection_library(&state)?;
    if !lib.names.contains(&name) {
        return Err(format!("'{name}' 장면 묶음이 없습니다."));
    }
    if name == lib.current {
        let other = lib
            .names
            .iter()
            .find(|n| **n != name && state.dirs.collection(n).is_file())
            .ok_or("장면 묶음이 하나뿐이라 지울 수 없습니다.")?;
        switch(&state, other)?;
        let _ = app.emit("engine-changed", ());
    }
    let file = state.dirs.collection(&name);
    if file.is_file() {
        trash(&file).map_err(text)?;
    }
    collection_library(&state)
}

// ── 프로필 ────────────────────────────────────────────────────────────

fn profile_library(state: &AppState) -> Reply<Library> {
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    Ok(Library {
        names: names(&state.dirs.profiles, &guard.profile),
        current: guard.profile.clone(),
    })
}

/// 지금 설정을 지금 프로필 파일에 적는다.
fn save_current_profile(state: &AppState) -> Reply<String> {
    let guard = state.settings.lock().map_err(|_| "설정 잠금이 깨졌습니다.".to_string())?;
    write_json(&state.dirs.profile(&guard.profile), &guard.prefs).map_err(text)?;
    Ok(guard.profile.clone())
}

#[tauri::command]
pub fn profiles(state: State<AppState>) -> Reply<Library> {
    profile_library(&state)
}

/// 다른 프로필의 설정으로 바꾼다. 영상 크기가 달라지면 송출·녹화 중에는 바꿀 수 없다.
#[tauri::command]
pub fn profile_switch(app: AppHandle, state: State<AppState>, name: String) -> Reply<PrefsSaved> {
    let name = valid_name(&name).map_err(text)?;
    let current = save_current_profile(&state)?;
    let prefs: Prefs = if name == current {
        crate::prefs_of(&state)?
    } else {
        let file = state.dirs.profile(&name);
        let raw = std::fs::read_to_string(&file).map_err(|_| format!("'{name}' 프로필이 없습니다."))?;
        serde_json::from_str::<Prefs>(&raw)
            .map_err(|e| format!("'{name}' 프로필을 읽지 못했습니다: {e}"))?
            .cleaned()
            .map_err(text)?
    };
    let extras = prefs.clone();
    install_prefs(
        &app,
        prefs,
        |e| apply_extras(e, &extras),
        |s, prefs| {
            s.prefs = prefs.clone();
            s.profile = name.clone();
        },
    )
}

/// 지금 설정 그대로 새 프로필을 만들어 그리로 옮긴다.
#[tauri::command]
pub fn profile_new(state: State<AppState>, name: String) -> Reply<Library> {
    let name = valid_name(&name).map_err(text)?;
    if taken(&profile_library(&state)?.names, &name) {
        return Err(format!("'{name}' 프로필이 이미 있습니다."));
    }
    save_current_profile(&state)?;
    with_settings(&state, |s| {
        write_json(&state.dirs.profile(&name), &s.prefs)?;
        s.profile = name.clone();
        Ok(())
    })?;
    profile_library(&state)
}

/// 프로필을 지운다(`.trash` 로 옮긴다). 지금 쓰는 프로필은 지울 수 없다.
#[tauri::command]
pub fn profile_remove(state: State<AppState>, name: String) -> Reply<Library> {
    let name = valid_name(&name).map_err(text)?;
    let lib = profile_library(&state)?;
    if name == lib.current {
        return Err("지금 쓰는 프로필은 지울 수 없습니다. 다른 프로필로 바꾼 뒤 지워 주세요.".into());
    }
    let file = state.dirs.profile(&name);
    if !file.is_file() {
        return Err(format!("'{name}' 프로필이 없습니다."));
    }
    trash(&file).map_err(text)?;
    profile_library(&state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_must_be_safe_file_names() {
        assert_eq!(valid_name("  게임 방송 ").unwrap(), "게임 방송");
        for bad in ["", " ", "a/b", "..", "a\\b", "x:y", ".hidden", "끝.", "CON", "com1", "nul.txt", "a\nb"] {
            assert!(valid_name(bad).is_err(), "{bad:?} 는 거절해야 한다");
        }
        assert!(valid_name("COM10").is_ok());
        assert!(valid_name(&"가".repeat(41)).is_err());
    }

    #[test]
    fn lists_only_real_entries() {
        let dir = std::env::temp_dir().join(format!("hook-library-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".trash")).unwrap();
        for file in ["기본.json", "게임.json", "게임.json.bak", "게임.broken.json", "쓰다만.json.tmp", "메모.txt", ".trash/옛것.json"] {
            std::fs::write(dir.join(file), "{}").unwrap();
        }
        assert_eq!(names(&dir, "새것"), ["게임", "기본", "새것"]);
        assert!(taken(&names(&dir, "기본"), "게임"));
        trash(&dir.join("게임.json")).unwrap();
        assert_eq!(names(&dir, "기본"), ["기본"]);
        assert!(!dir.join("게임.json.bak").exists(), "직전 사본도 같이 치운다");
        assert_eq!(std::fs::read_dir(dir.join(".trash")).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
