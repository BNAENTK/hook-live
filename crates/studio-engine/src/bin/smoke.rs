//! 화면 없이 엔진만 돌려 보는 시험.
//!
//! `smoke [녹화 초]` : 기본 장면을 만들고, 소스·필터·배치·저장·불러오기·세로 화면·녹화를 차례로 해 본다.
//! 결과 파일은 임시 폴더에 쓰고 끝나면 지운다.

use std::time::Duration;

use serde_json::json;
use studio_engine::{EncodeSettings, Engine, Layout, VideoSpec};

fn main() -> anyhow::Result<()> {
    env_logger::init();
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
    let enc = EncodeSettings { video_kbps: 6000, audio_kbps: 160, prefer_hardware: true };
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