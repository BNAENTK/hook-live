use crate::{with_engine, AppState, Layout, Reply, Target, TargetSpec};
use std::sync::Mutex;
use tauri::State;

#[tauri::command]
pub fn source_route(
    state: State<AppState>,
    scene: String,
    uuid: String,
    on: bool,
) -> Reply<studio_engine::Snapshot> {
    with_engine(&state, |e| {
        e.set_source_route(&scene, &uuid, on)?;
        crate::autosave(e, &state);
        Ok(e.snapshot())
    })
}

#[tauri::command]
pub fn fixed_preview(state: State<AppState>, portrait: bool) -> Reply<tauri::ipc::Response> {
    with_engine(&state, |e| e.fixed_preview(portrait)).map(tauri::ipc::Response::new)
}

#[tauri::command]
pub fn fixed_set(state: State<AppState>, portrait: bool) -> Reply<studio_engine::Snapshot> {
    with_engine(&state, |e| {
        e.set_fixed(portrait)?;
        crate::autosave(e, &state);
        Ok(e.snapshot())
    })
}

pub fn protected(t: &Target) -> bool {
    t.platform.eq_ignore_ascii_case("tiktok")
        || t.name.contains("틱톡")
        || t.name.to_lowercase().contains("tiktok")
        || t.server.to_ascii_lowercase().contains("tiktok")
        || t.server.to_ascii_lowercase().contains("musical.ly")
}

// Only this panel opening may authorize extra destinations. Never inherit all enabled targets.
static PANEL: Mutex<Option<(u64, Vec<Target>)>> = Mutex::new(None);

fn selected(saved: &[Target], ids: &[String]) -> Reply<Vec<Target>> {
    let mut result = vec![];
    for id in ids {
        let mut matches = saved.iter().filter(|t| &t.id == id);
        let t = matches.next().ok_or("동시송출 대상이 삭제됐습니다.")?;
        if !t.enabled
            || protected(t)
            || id == "streamlabs-session"
            || matches.next().is_some()
            || result.iter().any(|other: &Target| other.id == *id)
        {
            return Err("동시송출 대상을 다시 확인하세요.".into());
        }
        result.push(t.clone());
    }
    Ok(result)
}

pub fn panel(state: &AppState, generation: Option<u64>, ids: &[String]) -> Reply<()> {
    let mut plan = PANEL.lock().map_err(|_| "TikTok 송출 대상 잠금 실패")?;
    let Some(generation) = generation else {
        *plan = None;
        return Ok(());
    };
    if plan.as_ref().is_some_and(|(g, _)| *g == generation) {
        return Ok(());
    }
    let guard = state
        .settings
        .lock()
        .map_err(|_| "설정을 읽을 수 없습니다.")?;
    *plan = Some((generation, selected(&guard.targets, ids)?));
    Ok(())
}

pub fn companions(generation: u64) -> Reply<Vec<Target>> {
    let mut plan = PANEL.lock().map_err(|_| "TikTok 송출 대상 잠금 실패")?;
    if plan.as_ref().is_none_or(|(g, _)| *g != generation) {
        return Err("TikTok 패널을 다시 열어 주세요.".into());
    }
    Ok(plan.take().unwrap().1)
}

pub fn session_specs(
    saved: &[Target],
    mut spec: TargetSpec,
    extra: &[Target],
) -> Reply<Vec<TargetSpec>> {
    let ids: Vec<_> = extra.iter().map(|t| t.id.clone()).collect();
    if selected(saved, &ids)? != extra {
        return Err("동시송출 대상이 바뀌었습니다. 다시 선택하세요.".into());
    }
    spec.fixed = true;
    spec.layout = Layout::Main;
    let mut specs = crate::stream_specs(saved, Some(spec))?;
    specs.extend(crate::stream_specs(extra, None)?);
    Ok(specs)
}

#[test]
fn explicit_companions_only() {
    let target = |id: &str| Target {
        id: id.into(),
        name: id.into(),
        platform: String::new(),
        enabled: true,
        key: String::new(),
        server: "srt://example.test:8000".into(),
        layout: Layout::Main,
    };
    let saved = [target("a"), target("b"), target("TikTok")];
    let session = || TargetSpec {
        id: "streamlabs-session".into(),
        name: "Streamlabs".into(),
        fixed: false,
        server: "rtmps://example.test/live".into(),
        key: "sample".into(),
        layout: Layout::Main,
    };
    let picks = selected(&saved, &["b".into()]).unwrap();
    let specs = session_specs(&saved, session(), &picks).unwrap();
    assert!(specs[0].fixed && !specs[1].fixed && specs[1].id == "b" && specs.len() == 2);
    assert!(selected(&saved, &["TikTok".into()]).is_err());
    assert!(selected(&saved, &["a".into(), "a".into()]).is_err());
    let mut changed = saved.clone();
    changed[1].server = "rtmp://example.test/live".into();
    assert!(session_specs(&changed, session(), &picks).is_err());
    changed[1].enabled = false;
    assert!(selected(&changed, &["b".into()]).is_err());
    changed[0].server = "rtmp://push.tiktok.com/live".into();
    assert!(protected(&changed[0]));
}
