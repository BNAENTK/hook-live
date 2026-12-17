//! 화면 없이 엔진만 돌려 보는 시험.
//!
//! `smoke [녹화 초]` : 기본 장면을 만들고, 소스·필터·배치·저장·불러오기·세로 화면·녹화를 차례로 해 본다.
//! 결과 파일은 임시 폴더에 쓰고 끝나면 지운다.
//! `smoke --studio`는 두 색상으로 장면 전환, 동시 녹화와 다시보기를 확인한다.
//! `smoke --edit`는 실행 취소, 복사, 묶음, 수치 변형, 맞춤, 템플릿, 워터마크, 화면 찍기, 프로젝터,
//! 인코더 세부 설정 녹화와 mp4 로 옮겨 담기, 배경음악을 확인한다.
//! `smoke --loopback <port>`는 로컬 RTMP 수신기에 단색 화면을 4초간 전송한다.

use std::time::Duration;

use serde_json::json;
use studio_engine::{
    EncodeSettings, Engine, Layout, RateControl, RecordOptions, TransformPatch, VideoSpec, WatermarkSpec,
};

fn main() -> anyhow::Result<()> {
    env_logger::init();
    if std::env::args().nth(1).as_deref() == Some("--loopback") {
        return loopback();
    }
    if std::env::args().nth(1).as_deref() == Some("--studio") {
        return studio_check();
    }
    if std::env::args().nth(1).as_deref() == Some("--edit") {
        return edit_check();
    }
    let secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(3);
    let dir = std::env::temp_dir().join("hook-live-smoke");
    std::fs::create_dir_all(&dir)?;

    let mut engine = Engine::start(VideoSpec::default(), &dir)?;
    engine.default_collection()?;
    let snap = engine.snapshot();
    println!("libobs {} / 장면 {:?}", snap.obs_version, snap.scenes);
    println!("항목 {:?}", snap.items.iter().map(|i| (&i.name, &i.kind)).collect::<Vec<_>>());
    println!("소리 {:?}", snap.audio.iter().map(|a| (&a.name, a.global)).collect::<Vec<_>>());
    println!("소스 종류 {:?}", engine.source_kinds().iter().map(|k| format!("{}={}", k.id, k.name)).collect::<Vec<_>>());
    println!("전환 {:?}", engine.transition_kinds().iter().map(|k| k.id.clone()).collect::<Vec<_>>());

    // 소스 추가, 설정, 필터
    let color = engine.add_source("color_source", "배경", Some(&json!({ "width": 400, "height": 300 })))?;
    let props = engine.source_props(&color)?;
    println!("배경 설정 항목 {:?}", props.props.iter().map(|p| format!("{}:{}", p.name, p.kind)).collect::<Vec<_>>());
    engine.update_source(&color, &json!({ "width": 640 }))?;
    let kinds = engine.filter_kinds(&color)?;
    println!("영상 필터 {}개: {:?}", kinds.len(), kinds.iter().take(4).map(|k| k.name.clone()).collect::<Vec<_>>());
    let filter = engine.add_filter(&color, "color_filter_v2")?;
    println!("필터 {:?}", engine.filters(&color)?.iter().map(|f| (&f.name, f.enabled)).collect::<Vec<_>>());
    engine.set_filter_enabled(&color, &filter, false)?;

    // 배치: 고르고, 옮기고, 크기 바꾸고, 화면에 맞추기
    let item = engine.items().iter().find(|i| i.uuid == color).map(|i| i.id).expect("배경 항목");
    let b = engine.select_item(item).expect("상자");
    println!("처음 상자 {:?}", b.corners);
    let b = engine.move_item(item, 100.0, 50.0)?;
    println!("옮긴 뒤   {:?}", b.corners);
    let b = engine.resize_item(item, 1.0, 1.0, 1100.0, 700.0, false)?;
    println!("키운 뒤   {:?}", b.corners);
    let hit = engine.pick(200.0, 150.0).map(|b| b.id);
    println!("(200,150) 에서 고른 항목 = {hit:?} (배경은 {item})");
    let b = engine.arrange_item(item, "rotate")?;
    println!("돌린 뒤   {:?}", b.corners);
    engine.reorder_item(item, "bottom")?;
    println!("순서 {:?}", engine.items().iter().map(|i| i.name.clone()).collect::<Vec<_>>());

    // 장면, 세로 화면
    engine.add_scene("게임")?;
    engine.add_source("text_gdiplus", "제목", Some(&json!({ "text": "HooK Live" })))?;
    engine.set_vertical(true)?;
    engine.set_layout(Layout::Vertical);
    let snap = engine.snapshot();
    println!("세로 {:?} / 세로 장면 항목 {:?}", snap.vertical.map(|v| (v.width, v.height)), snap.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>());
    engine.set_layout(Layout::Main);

    // 저장하고 다시 불러오기
    let file = dir.join("scenes.json");
    engine.save_collection(&file)?;
    let before = engine.snapshot();
    engine.load_collection(&file)?;
    let after = engine.snapshot();
    println!("저장 전 장면 {:?} 현재 {} / 불러온 뒤 {:?} 현재 {}", before.scenes, before.current, after.scenes, after.current);
    engine.select_scene(0)?;
    let names: Vec<String> = engine.items().iter().map(|i| i.name.clone()).collect();
    println!("불러온 뒤 첫 장면 항목 {names:?} / 필터 {:?}", engine.items().iter().find(|i| i.name == "배경").map(|i| engine.filters(&i.uuid).map(|f| f.len()).unwrap_or(0)));
    println!("불러온 뒤 소리 {:?}", after.audio.iter().map(|a| (&a.name, a.global)).collect::<Vec<_>>());

    // 녹화
    let video = dir.join("smoke.mp4");
    let enc = EncodeSettings::simple(6000, 160, true);
    engine.start_recording(&video, "mp4", enc)?;
    std::thread::sleep(Duration::from_secs(secs));
    println!("소리 크기 {:?}", engine.levels().read());
    let snap = engine.snapshot();
    println!("녹화 중 {} fps {:.1}", snap.recording, snap.stats.fps);
    let path = engine.stop_recording()?;
    println!("녹화 파일 {} ({} 바이트)", path.display(), std::fs::metadata(&path)?.len());

    engine.set_vertical(false)?;
    drop(engine);
    println!("엔진 종료 완료");
    if std::env::var_os("SMOKE_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(())
}

// Never load the user's scenes, devices or streaming configuration in this check.
fn loopback() -> anyhow::Result<()> {
    let port: u16 = std::env::args().nth(2).ok_or_else(|| anyhow::anyhow!("missing port"))?.parse()?;
    anyhow::ensure!(port >= 1024);
    let dir = std::env::temp_dir().join(format!("hook-loopback-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let mut engine = Engine::start(VideoSpec { width: 360, height: 640, fps: 24 }, &dir)?;
    engine.add_scene("Test")?;
    engine.add_source("color_source", "Color", Some(&json!({
        "width": 360, "height": 640, "color": 0xff704020u32
    })))?;
    let target = studio_engine::TargetSpec {
        id: "local".into(), name: "loopback".into(), layout: Layout::Main,
        server: format!("rtmp://127.0.0.1:{port}/live"), key: "test".into(),
    };
    let enc = EncodeSettings::simple(600, 96, false);
    let report = engine.start_stream(&[target], enc)?;
    anyhow::ensure!(report.len() == 1 && report[0].1.is_none() && engine.streaming());
    std::thread::sleep(Duration::from_secs(4));
    engine.stop_stream()?;
    anyhow::ensure!(!engine.streaming());
    drop(engine);
    println!("Loopback output stopped");
    Ok(())
}

fn studio_check() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("hook-studio-check-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let mut e = Engine::start(VideoSpec { width: 1280, height: 720, fps: 30 }, &dir)?;
    e.set_vertical(true)?;
    e.add_scene("A")?;
    e.add_source("color_source", "Red", Some(&json!({
        "width": 1280, "height": 1280, "color": 0xff0000ffu32
    })))?;
    e.studio_mode(true);
    e.add_scene("B")?;
    e.add_source("color_source", "Green", Some(&json!({
        "width": 1280, "height": 1280, "color": 0xff00ff00u32
    })))?;
    let s = e.snapshot();
    assert_eq!((s.program, s.current), (Some(0), 1));
    assert_eq!((s.main_visible, s.vertical_visible), (1, 1));
    assert!(e.remove_scene(0).is_err());
    let file = dir.join("portrait.mkv");
    let enc = EncodeSettings::simple(3000, 128, false);
    e.record_layout(&file, "mkv", enc, Layout::Vertical, Default::default())?;
    assert!(e.set_vertical(false).is_err());
    std::thread::sleep(Duration::from_secs(1));
    e.take_scene()?;
    let s = e.snapshot();
    assert_eq!((s.program, s.current), (Some(1), 0));
    assert_eq!(s.record_layout, Some(Layout::Vertical));
    std::thread::sleep(Duration::from_secs(1));
    e.stop_recording()?;
    assert!(file.metadata()?.len() > 0);
    let scenes = dir.join("collection.json");
    e.save_collection(&scenes)?;
    e.set_vertical(false)?;
    e.set_vertical(true)?;
    e.load_collection(&scenes)?;
    let s = e.snapshot();
    assert_eq!((s.program, s.current, s.vertical_visible), (None, 1, 1));
    let main = dir.join("main.mkv");
    let second = dir.join("vertical.mkv");
    assert!(e.record_pair(&main, &file, "mkv", enc, Default::default()).is_err());
    assert!(!e.recording() && !main.exists());
    e.record_pair(&main, &second, "mkv", enc, Default::default())?;
    assert!(e.snapshot().dual_recording);
    assert!(e.set_vertical(false).is_err());
    assert!(e.record_layout(&main, "mkv", enc, Layout::Main, Default::default()).is_err());
    e.start_replay(&dir, 10, enc)?;
    assert!(e.save_replay().is_err());
    assert!(e.start_replay(&dir, 10, enc).is_err());
    std::thread::sleep(Duration::from_secs(3));
    e.save_replay()?;
    assert!(e.save_replay().is_err());
    assert!(e.stop_replay().is_err());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let clip = loop {
        if let Some(path) = e.snapshot().saved_clip {
            break std::path::PathBuf::from(path);
        }
        anyhow::ensure!(std::time::Instant::now() < deadline, "클립 저장 시간 초과");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(clip.starts_with(&dir) && clip.metadata()?.len() > 0);
    e.stop_recording()?;
    assert!(e.any_output() && !e.recording());
    assert!(main.metadata()?.len() > 0 && second.metadata()?.len() > 0);
    e.stop_replay()?;
    assert!(!e.any_output());
    drop(e);
    println!("스튜디오 시험 통과. 세로 녹화 파일 {}", file.display());
    if std::env::var_os("SMOKE_KEEP").is_none() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}

/// 편집·꾸미기·출력 세부 기능을 차례로 돌려 본다. 창이 잠깐 떴다 닫힌다(프로젝터).
fn edit_check() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("hook-edit-check-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let mut e = Engine::start(VideoSpec { width: 1280, height: 720, fps: 30 }, &dir)?;
    e.set_vertical(true)?;
    e.add_scene("A")?;
    let count = |e: &Engine| e.items().len();

    // 실행 취소와 다시 실행
    assert!(e.mark("소스 추가", "add"));
    let red = e.add_source("color_source", "Red", Some(&json!({
        "width": 400, "height": 300, "color": 0xff0000ffu32
    })))?;
    assert_eq!(count(&e), 1);
    e.undo()?;
    assert_eq!(count(&e), 0);
    assert!(e.snapshot().redo.is_some());
    e.redo()?;
    assert_eq!(e.items().iter().map(|i| i.uuid.clone()).collect::<Vec<_>>(), vec![red.clone()]);
    let id = e.items()[0].id;

    // 수치로 놓기, 혼합 모드, 나타나기 효과
    let t = e.set_item_transform(id, &TransformPatch {
        x: Some(100.0), y: Some(50.0), width: Some(800.0), height: Some(200.0),
        blend: Some("screen".into()), show_kind: Some("fade_transition".into()), show_ms: Some(400),
        ..Default::default()
    })?;
    assert!((t.x - 100.0).abs() < 0.5 && (t.width - 800.0).abs() < 0.5 && (t.height - 200.0).abs() < 0.5);
    assert_eq!((t.blend.as_str(), t.show_kind.as_str(), t.show_ms), ("screen", "fade_transition", 400));
    e.mark("옮기기", "move");
    e.set_item_transform(id, &TransformPatch { x: Some(0.0), ..Default::default() })?;
    e.undo()?;
    let id = e.items()[0].id;
    let t = e.item_transform(id)?;
    assert!((t.x - 100.0).abs() < 0.5, "되돌린 뒤 x = {}", t.x);
    assert_eq!(t.blend, "screen");

    // 복사, 붙여넣기, 복제
    e.copy_item(id)?;
    e.paste_item(false)?;
    e.duplicate_item(id)?;
    assert_eq!(count(&e), 3);
    e.set_layout(Layout::Vertical);
    assert_eq!(count(&e), 3, "세로 짝에도 따라 들어가야 한다");
    e.set_layout(Layout::Main);

    // 묶음
    let ids: Vec<i64> = e.items().iter().take(2).map(|i| i.id).collect();
    e.mark("묶기", "group");
    e.group_items(&ids, "묶음")?;
    let items = e.items();
    let group = items.iter().find(|i| i.group).expect("묶음");
    assert_eq!((items.len(), group.children.len()), (2, 2));
    e.set_child_visible(group.id, group.children[0].id, false)?;
    assert!(!e.items().iter().find(|i| i.group).unwrap().children[0].visible);
    e.undo()?;
    assert_eq!(count(&e), 3, "묶기를 되돌리면 셋으로 돌아와야 한다");
    let ids: Vec<i64> = e.items().iter().take(2).map(|i| i.id).collect();
    e.group_items(&ids, "묶음")?;
    let group = e.items().iter().find(|i| i.group).map(|i| i.id).unwrap();
    e.ungroup_item(group)?;
    assert_eq!(count(&e), 3);

    // 정렬, 균등 배치, 맞춤선
    let id = e.items()[0].id;
    let b = e.align_item(id, "right")?;
    let right = b.corners.iter().map(|c| c[0]).fold(f32::MIN, f32::max);
    assert!((right - 1280.0).abs() < 0.5, "오른쪽 맞춤 뒤 {right}");
    e.distribute_items(true)?;
    let b = e.move_item_to(id, 5.0, 6.0, 8.0)?;
    let (left, top) = (
        b.corners.iter().map(|c| c[0]).fold(f32::MAX, f32::min),
        b.corners.iter().map(|c| c[1]).fold(f32::MAX, f32::min),
    );
    assert!(left.abs() < 0.5 && top.abs() < 0.5, "가장자리에 붙어야 한다: {left}, {top}");
    e.clear_guides();
    e.set_safe_area(true);

    // 장면 복제·순서·장면 안에 장면·장면별 전환
    let current = e.snapshot().current;
    e.duplicate_scene(current)?;
    let snap = e.snapshot();
    assert!(snap.scenes.iter().any(|s| s == "A 복사"));
    assert_eq!(count(&e), 3);
    e.move_scene(snap.current, true)?;
    e.add_scene("B")?;
    let a = e.snapshot().scenes.iter().position(|s| s == "A").unwrap();
    e.add_scene_source(a)?;
    assert_eq!(e.items()[0].kind, "scene");
    let current = e.snapshot().current;
    assert!(e.add_scene_source(current).is_err());
    e.set_scene_transition(a, Some("cut_transition"), 0)?;
    assert_eq!(e.scene_transition(a)?.map(|t| t.kind), Some("cut_transition".to_string()));
    e.select_scene(a)?;
    e.set_scene_transition(a, None, 0)?;
    assert!(e.scene_transition(a)?.is_none());
    let stinger = e.transition_props("obs_stinger_transition")?;
    println!("스팅어 설정 항목 {}개", stinger.props.len());

    // 템플릿과 글자 꾸밈
    let before = e.snapshot().scenes.len();
    let templates = e.templates();
    for t in &templates {
        e.apply_template(&t.id)?;
    }
    let snap = e.snapshot();
    assert_eq!(snap.scenes.len(), before + templates.len());
    println!("템플릿 뒤 장면 {:?}", snap.scenes);
    for s in e.text_styles() {
        e.add_text_style(&s.id, "HooK Live")?;
    }
    println!("NVIDIA 필터 {:?}", e.nvidia_filters().iter().map(|k| k.id.clone()).collect::<Vec<_>>());

    // 화면 찍기, 워터마크
    std::thread::sleep(Duration::from_millis(700));
    let shot = dir.join("shot.png");
    e.screenshot(&shot)?;
    assert!(shot.metadata()?.len() > 1000);
    e.set_watermark(Some(WatermarkSpec { path: shot.to_string_lossy().into_owned(), ..Default::default() }))?;
    assert!(e.set_watermark(Some(WatermarkSpec { path: "Z:/없는 파일.png".into(), ..Default::default() })).is_err());
    e.set_layout(Layout::Vertical);
    std::thread::sleep(Duration::from_millis(300));
    let tall = dir.join("shot-vertical.png");
    e.screenshot(&tall)?;
    assert!(tall.metadata()?.len() > 1000);
    e.set_layout(Layout::Main);

    // 프로젝터
    println!("모니터 {:?}", studio_engine::monitors().iter().map(|m| m.name.clone()).collect::<Vec<_>>());
    e.open_projector("multiview", -1, 0)?;
    e.open_projector("program", -1, 0)?;
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(e.snapshot().projectors, 2);
    e.close_projectors();
    assert_eq!(e.snapshot().projectors, 0);

    // 인코더 세부 설정, 트랙 둘, 크기 줄이기, 파일 나누기 옵션으로 녹화한 뒤 mp4 로 옮겨 담기
    println!("인코더 {:?}", studio_engine::encoder_choices());
    let file = dir.join("detail.mkv");
    let mut enc = EncodeSettings::simple(2500, 128, false);
    enc.rate = RateControl::Vbr;
    enc.keyint_sec = 1;
    enc.height = 360;
    enc.tracks = 0b11;
    e.record_layout(&file, "mkv", enc, Layout::Main, RecordOptions { split_minutes: 30 })?;
    std::thread::sleep(Duration::from_secs(3));
    let stats = e.snapshot().stats;
    println!("통계 cpu {} 메모리 {}MB 프레임 {}ms 그린 {} 밀린 {}", stats.cpu, stats.memory_mb, stats.frame_ms, stats.rendered, stats.lagged);
    assert!(stats.memory_mb > 0 && stats.rendered > 0);
    let recorded = e.stop_recording()?;
    assert!(recorded.metadata()?.len() > 0, "녹화 파일이 비었다");
    let mp4 = studio_engine::remux(&recorded)?;
    assert!(mp4.metadata()?.len() > 0);
    println!("녹화 {} → {}", recorded.display(), mp4.display());

    // 영상 소스 재생 조작, 배경음악
    let clip = e.add_source("ffmpeg_source", "영상", Some(&json!({
        "local_file": mp4.to_string_lossy().replace('\\', "/"), "is_local_file": true, "looping": true
    })))?;
    std::thread::sleep(Duration::from_millis(800));
    let m = e.media_state(&clip)?;
    println!("영상 상태 {} {}/{}ms", m.state, m.time_ms, m.duration_ms);
    assert!(m.controllable);
    assert!(e.media_action(&clip, "pause", 0)?.controllable);
    assert!(e.media_action(&red, "pause", 0).is_err());
    e.set_bgm(vec![mp4.to_string_lossy().into_owned()], false);
    assert!(e.play_bgm(0)?.playing);
    e.set_bgm_volume(-20.0);
    std::thread::sleep(Duration::from_millis(500));
    assert!(e.snapshot().bgm.is_some_and(|b| b.playing && b.count == 1));
    e.stop_bgm();
    assert!(!e.bgm_state().playing);

    // 눌러서 말하기, 균형, 모노, 트랙
    if let Some(uuid) = e.snapshot().audio.first().map(|a| a.uuid.clone()) {
        e.set_balance(&uuid, 0.25)?;
        e.set_mono(&uuid, true)?;
        e.set_tracks(&uuid, 0b101)?;
        e.set_push_to_talk(&uuid, true)?;
        let dto = e.snapshot().audio.into_iter().find(|x| x.uuid == uuid).unwrap();
        assert!((dto.balance - 0.25).abs() < 0.01 && dto.mono && dto.tracks == 0b101 && dto.ptt && dto.muted);
        assert!(e.push_to_talk(true));
        assert!(!e.snapshot().audio.into_iter().find(|x| x.uuid == uuid).unwrap().muted);
    } else {
        println!("소리 소스가 없어 소리 설정 시험은 건너뛴다");
    }

    // 저장하고 다시 불러와도 묶음이 남는지
    e.select_scene(a)?;
    let ids: Vec<i64> = e.items().iter().take(2).map(|i| i.id).collect();
    e.group_items(&ids, "저장할 묶음")?;
    let scenes = dir.join("collection.json");
    e.save_collection(&scenes)?;
    let before = e.snapshot().scenes;
    e.load_collection(&scenes)?;
    assert_eq!(e.snapshot().scenes, before);
    e.select_scene(a)?;
    assert!(e.items().iter().any(|i| i.group && i.children.len() == 2));

    e.set_watermark(None)?;
    drop(e);
    println!("편집 시험 통과");
    if std::env::var_os("SMOKE_KEEP").is_none() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}
