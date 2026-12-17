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
    pub current: String,
    pub names: Vec<String>,
}

/// 장면 묶음·프로필에 생긴 일. 일이 끝난 뒤(파일과 설정이 이미 바뀐 뒤)에 [`announce`] 로 넘어간다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// 다른 장면 묶음으로 바꿨다.
    CollectionSwitched { name: String },
    /// 빈 장면 묶음을 새로 만들어 그리로 옮겼다.
    CollectionCreated { name: String },
    /// 지금 묶음을 `to` 로 복사해 그리로 옮겼다.
    CollectionCopied { from: String, to: String },
    CollectionRenamed { from: String, to: String },
    CollectionRemoved { name: String },
    /// 다른 프로필로 바꿨다.
    ProfileSwitched { name: String },
    /// 기본값으로 빈 프로필을 만들어 그리로 옮겼다.
    ProfileCreated { name: String },
    /// 지금 프로필을 `to` 로 복사해 그리로 옮겼다.
    ProfileCopied { from: String, to: String },
    ProfileRenamed { from: String, to: String },
    ProfileRemoved { name: String },
    /// 폴더에서 프로필을 가져와 목록에 더했다(그리로 옮기지는 않는다).
    ProfileImported { name: String },
}

/// 장면 묶음·프로필의 이름 바꿈, 복사, 만들기, 지우기, 바꾸기를 다른 코드에 알리는 자리.
/// 알아야 하는 코드(플러그인에게 목록이 바뀌었다고 알려 주는 쪽 등)는 여기에 한 줄을 더해 받아 간다.
/// 엔진 잠금과 설정 잠금은 모두 풀린 상태에서 불린다.
fn announce(change: Change) {
    log::info!("장면 묶음·프로필: {change:?}");
    // 플러그인·스크립트에 OBS 와 같은 차례로 알린다. "곧 바꾼다"는 일을 하기 전에 따로 알린다
    // (`collection_copy`, `switch_profile` 등). 목록과 지금 것은 `compat` 이 곧 다시 읽어 알린다.
    use studio_engine::frontend;
    match &change {
        Change::CollectionRenamed { to, .. } => frontend::collection_renamed(to),
        Change::CollectionCopied { to, .. } => {
            frontend::set_collection_name(to);
            frontend::collection_event(false);
        }
        Change::ProfileRenamed { to, .. } => frontend::profile_renamed(to),
        _ => {}
    }
    crate::compat::names_changed();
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
    let snap = switch(&state, &name)?;
    announce(Change::CollectionSwitched { name: name.trim().to_string() });
    Ok(snap)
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
    announce(Change::CollectionCreated { name });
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
    let from = current_collection(&state)?;
    // OBS 처럼 "곧 바꾼다"를 먼저 알린다. 도중에 실패하면 "다 바꿨다"로 짝을 맞춘다.
    studio_engine::frontend::collection_event(true);
    let done = with_engine(&state, |e| {
        autosave(e, &state);
        e.save_collection(&file)?;
        Ok(e.snapshot())
    })
    .and_then(|snap| point_at(&state, &name, file).map(|()| snap));
    let snap = done.inspect_err(|_| studio_engine::frontend::collection_event(false))?;
    announce(Change::CollectionCopied { from, to: name });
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
    announce(Change::CollectionRenamed { from: current, to: name });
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
        announce(Change::CollectionSwitched { name: other.clone() });
        let _ = app.emit("engine-changed", ());
    }
    let file = state.dirs.collection(&name);
    if file.is_file() {
        trash(&file).map_err(text)?;
        announce(Change::CollectionRemoved { name });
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
    switch_profile(&app, &state, &name)
}

fn switch_profile(app: &AppHandle, state: &AppState, name: &str) -> Reply<PrefsSaved> {
    let name = valid_name(name).map_err(text)?;
    let current = save_current_profile(state)?;
    let prefs: Prefs = if name == current {
        crate::prefs_of(state)?
    } else {
        let file = state.dirs.profile(&name);
        let raw = std::fs::read_to_string(&file).map_err(|_| format!("'{name}' 프로필이 없습니다."))?;
        serde_json::from_str::<Prefs>(&raw)
            .map_err(|e| format!("'{name}' 프로필을 읽지 못했습니다: {e}"))?
            .cleaned()
            .map_err(text)?
    };
    if name != current {
        studio_engine::frontend::profile_changing();
    }
    let saved = use_prefs(app, prefs, &name)?;
    if name != current {
        announce(Change::ProfileSwitched { name });
    }
    Ok(saved)
}

/// 이 설정을 엔진에 먹이고 `name` 프로필을 쓰는 것으로 적는다.
fn use_prefs(app: &AppHandle, prefs: Prefs, name: &str) -> Reply<PrefsSaved> {
    let extras = prefs.clone();
    install_prefs(
        app,
        prefs,
        |e| apply_extras(e, &extras),
        |s, prefs| {
            s.prefs = prefs.clone();
            s.profile = name.to_string();
        },
    )
}

/// 기본값으로 빈 프로필을 만들어 그리로 옮긴다(OBS 의 "새로 만들기").
/// 영상 크기가 지금과 달라지므로 송출·녹화 중에는 만들 수 없다.
#[tauri::command]
pub fn profile_create(app: AppHandle, state: State<AppState>, name: String) -> Reply<PrefsSaved> {
    let name = valid_name(&name).map_err(text)?;
    if taken(&profile_library(&state)?.names, &name) {
        return Err(format!("'{name}' 프로필이 이미 있습니다."));
    }
    save_current_profile(&state)?;
    studio_engine::frontend::profile_changing();
    // 엔진이 받아 준 뒤에야 파일을 만든다. 거절되면 아무것도 남지 않는다.
    let saved = use_prefs(&app, Prefs::default(), &name)?;
    save_current_profile(&state)?;
    announce(Change::ProfileCreated { name });
    Ok(saved)
}

/// 지금 프로필의 이름을 바꾼다.
#[tauri::command]
pub fn profile_rename(state: State<AppState>, name: String) -> Reply<Library> {
    let name = valid_name(&name).map_err(text)?;
    let current = save_current_profile(&state)?;
    if name == current {
        return profile_library(&state);
    }
    // 대소문자만 바꾸는 것은 같은 파일이라 괜찮다.
    if name.to_lowercase() != current.to_lowercase() && taken(&profile_library(&state)?.names, &name) {
        return Err(format!("'{name}' 프로필이 이미 있습니다."));
    }
    let (from, to) = (state.dirs.profile(&current), state.dirs.profile(&name));
    std::fs::rename(&from, &to).map_err(|e| format!("프로필 파일의 이름을 바꾸지 못했습니다: {e}"))?;
    with_settings(&state, |s| {
        s.profile = name.clone();
        Ok(())
    })?;
    announce(Change::ProfileRenamed { from: current, to: name });
    profile_library(&state)
}

#[derive(Serialize)]
pub struct ProfileDeleted {
    library: Library,
    /// 지금 쓰던 프로필을 지웠으면 옮겨 간 프로필의 설정.
    switched: Option<PrefsSaved>,
}

/// 프로필을 지운다(`.trash` 로 옮긴다). 지금 쓰는 프로필이면 다른 프로필로 먼저 옮긴다.
/// 프로필이 하나뿐이면 지울 수 없다.
#[tauri::command]
pub fn profile_delete(app: AppHandle, state: State<AppState>, name: String) -> Reply<ProfileDeleted> {
    let name = valid_name(&name).map_err(text)?;
    let lib = profile_library(&state)?;
    if !lib.names.contains(&name) {
        return Err(format!("'{name}' 프로필이 없습니다."));
    }
    let mut switched = None;
    if name == lib.current {
        // 지금 프로필의 값을 제 파일에 적어 둔다. 휴지통에 들어가는 것이 마지막 값이어야 한다.
        save_current_profile(&state)?;
        let other = lib
            .names
            .iter()
            .find(|n| **n != name && state.dirs.profile(n).is_file())
            .ok_or("프로필이 하나뿐이라 지울 수 없습니다.")?;
        switched = Some(switch_profile(&app, &state, other)?);
    }
    let file = state.dirs.profile(&name);
    if file.is_file() {
        trash(&file).map_err(text)?;
        announce(Change::ProfileRemoved { name });
    }
    Ok(ProfileDeleted { library: profile_library(&state)?, switched })
}

/// 내보낸 프로필 폴더 안의 설정 파일 이름.
const PROFILE_FILE: &str = "profile.json";

/// 다른 PC 로 가져갈 수 있게 다듬는다: 이 Windows 계정으로만 풀리는 잠근 키는 뺀다.
fn portable(mut prefs: Prefs) -> Prefs {
    prefs.giphy_key.clear();
    prefs
}

/// `dir\<이름>\profile.json` 으로 내보낸다. 만든 폴더를 돌려준다.
fn export_to(dir: &Path, name: &str, prefs: &Prefs) -> anyhow::Result<PathBuf> {
    if !dir.is_dir() {
        bail!("내보낼 폴더가 없습니다.");
    }
    let folder = dir.join(name);
    if folder.join(PROFILE_FILE).exists() {
        bail!("그 폴더에 '{name}' 프로필이 이미 있습니다. 다른 폴더를 고르거나 먼저 지워 주세요.");
    }
    std::fs::create_dir_all(&folder)?;
    write_json(&folder.join(PROFILE_FILE), &portable(prefs.clone()))?;
    Ok(folder)
}

/// 내보낸 프로필 폴더를 읽는다. 이름은 폴더 이름이다.
fn import_from(folder: &Path) -> anyhow::Result<(String, Prefs)> {
    let file = folder.join(PROFILE_FILE);
    if !file.is_file() {
        if folder.join("basic.ini").is_file() {
            bail!("OBS Studio 의 프로필 폴더입니다. HooK Live 에서 내보낸 프로필 폴더(안에 {PROFILE_FILE} 이 있는 폴더)만 가져올 수 있습니다.");
        }
        bail!("이 폴더에는 프로필이 없습니다. 내보낼 때 만들어진 폴더(안에 {PROFILE_FILE} 이 있는 폴더)를 골라 주세요.");
    }
    let name = folder.file_name().and_then(|n| n.to_str()).ok_or_else(|| anyhow!("폴더 이름을 읽지 못했습니다."))?;
    let name = valid_name(name)?;
    let raw = std::fs::read_to_string(&file)?;
    let prefs = serde_json::from_str::<Prefs>(&raw).map_err(|e| anyhow!("프로필 파일을 읽지 못했습니다: {e}"))?;
    Ok((name, portable(prefs).cleaned()?))
}

/// 지금 프로필을 고른 폴더에 `<이름>\profile.json` 으로 내보낸다(OBS 처럼 폴더째로).
#[tauri::command]
pub fn profile_export(state: State<AppState>, dir: String) -> Reply<String> {
    let name = save_current_profile(&state)?;
    let prefs = crate::prefs_of(&state)?;
    let folder = export_to(Path::new(&dir), &name, &prefs).map_err(text)?;
    Ok(folder.display().to_string())
}

/// 내보낸 프로필 폴더를 가져와 목록에 더한다. 지금 쓰는 프로필은 바꾸지 않는다.
#[tauri::command]
pub fn profile_import(state: State<AppState>, dir: String) -> Reply<Library> {
    let (name, prefs) = import_from(Path::new(&dir)).map_err(text)?;
    if taken(&profile_library(&state)?.names, &name) {
        return Err(format!("'{name}' 프로필이 이미 있습니다. 폴더 이름을 바꾼 뒤 다시 가져와 주세요."));
    }
    write_json(&state.dirs.profile(&name), &prefs).map_err(text)?;
    announce(Change::ProfileImported { name });
    profile_library(&state)
}

/// 지금 설정 그대로 새 프로필을 만들어 그리로 옮긴다.
#[tauri::command]
pub fn profile_new(state: State<AppState>, name: String) -> Reply<Library> {
    let name = valid_name(&name).map_err(text)?;
    if taken(&profile_library(&state)?.names, &name) {
        return Err(format!("'{name}' 프로필이 이미 있습니다."));
    }
    let from = save_current_profile(&state)?;
    studio_engine::frontend::profile_changing();
    with_settings(&state, |s| {
        write_json(&state.dirs.profile(&name), &s.prefs)?;
        s.profile = name.clone();
        Ok(())
    })?;
    announce(Change::ProfileCopied { from, to: name });
    profile_library(&state)
}

/// 지금 프로필을 새 이름으로 복제해 그리로 옮긴다(OBS 의 "복제"). [`profile_new`] 와 같은 일이다.
#[tauri::command]
pub fn profile_duplicate(state: State<AppState>, name: String) -> Reply<Library> {
    profile_new(state, name)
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
    announce(Change::ProfileRemoved { name });
    profile_library(&state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_folder_round_trip() {
        let dir = std::env::temp_dir().join(format!("hook-profile-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut prefs = Prefs::default();
        prefs.stream_video_kbps = 4321;
        prefs.giphy_key = "잠근값".into();
        prefs.hotkeys.insert("toggle_record".into(), crate::settings::Combos(vec!["F9".into()]));

        let folder = export_to(&dir, "게임 방송", &prefs).unwrap();
        assert_eq!(folder, dir.join("게임 방송"));
        assert!(folder.join(PROFILE_FILE).is_file());
        // 같은 자리에 두 번 내보내면 덮어쓰지 않고 거절한다.
        assert!(export_to(&dir, "게임 방송", &prefs).is_err());
        assert!(export_to(&dir.join("없는 폴더"), "x", &prefs).is_err());

        let (name, back) = import_from(&folder).unwrap();
        assert_eq!(name, "게임 방송");
        assert_eq!(back.stream_video_kbps, 4321);
        // 이 PC 에서만 풀리는 키는 따라가지 않는다.
        assert!(back.giphy_key.is_empty());
        // 예전 이름의 단축키는 지금 이름으로 읽힌다.
        assert!(back.hotkeys.contains_key("record_start") && back.hotkeys.contains_key("record_stop"));

        // 프로필 폴더가 아닌 곳은 까닭을 알려 주며 거절한다.
        assert!(import_from(&dir).is_err());
        let obs = dir.join("OBS 프로필");
        std::fs::create_dir_all(&obs).unwrap();
        std::fs::write(obs.join("basic.ini"), "[General]\n").unwrap();
        let refused = import_from(&obs).map(|_| ()).unwrap_err();
        assert!(format!("{refused:#}").contains("OBS"));
        std::fs::remove_dir_all(dir).unwrap();
    }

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
