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
    if std::env::args().nth(1).as_deref() == Some("--split") {
        return split_loopback();
    }
    if std::env::args().nth(1).as_deref() == Some("--loopback") {
        return loopback();
    }
    if std::env::args().nth(1).as_deref() == Some("--studio") {
        return studio_check();
    }
    if std::env::args().nth(1).as_deref() == Some("--edit") {
        return edit_check();
    }
    if std::env::args().nth(1).as_deref() == Some("--more") {
        return more_check();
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

/// `smoke --more [rtmp 포트]` : 고급 출력 설정을 화면 없이 확인한다. 인코더 열거와 설정 항목, 녹화 형식 전부,
/// 파일 이름 형식, 일시 정지·나누기·챕터, 사용자 지정 FFmpeg 출력, 분수 fps 와 출력 크기, x264 부하 시험.
/// 포트를 주면 그 포트의 로컬 RTMP 수신기로 대역폭 시험과 네트워크 설정을 먹인 송출도 해 본다.
/// 사용자의 장면·장치·송출 설정은 읽지 않고, 파일은 임시 폴더에 쓰고 끝나면 지운다.
fn more_check() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("hook-more-check-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    // 중간에 실패해도 시험 파일은 남기지 않는다.
    let result = more_run(&dir);
    if std::env::var_os("SMOKE_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    } else {
        println!("시험 파일을 남겼다: {}", dir.display());
    }
    result
}

fn more_run(dir: &std::path::Path) -> anyhow::Result<()> {
    use studio_engine::more::{self, EncoderPick, FfmpegOut, Network, RecordFile, ScaleFilter, SplitMode, TargetMore};
    use studio_engine::{OutputMore, StartOptions, VideoMore};

    let dir = dir.to_path_buf();
    // 켤 때만 정할 수 있는 값: 59.94fps, 출력 크기 줄이기, 44.1kHz.
    let options = StartOptions {
        video: VideoMore { out_width: 1280, out_height: 720, fps_num: 60_000, fps_den: 1001, ..VideoMore::default() },
        sample_rate: 44_100,
        speakers: "stereo".into(),
        // `SMOKE_OPENGL` 을 주면 OpenGL 렌더러로 같은 확인을 돌린다.
        opengl: std::env::var_os("SMOKE_OPENGL").is_some(),
    };
    let canvas = VideoSpec { width: 1920, height: 1080, fps: 60 };
    let mut e = Engine::start_with(canvas, &dir, &options)?;
    e.add_scene("Test")?;
    e.add_source("color_source", "Color", Some(&json!({ "width": 1920, "height": 1080, "color": 0xff704020u32 })))?;
    println!("OpenGL 렌더러 파일 있음: {}", more::opengl_available());

    // 인코더 열거와 설정 항목.
    let encoders = more::encoders();
    for enc in &encoders {
        let form = more::encoder_form(&enc.id, &json!({}));
        let shown = match &form {
            Ok(form) => format!("항목 {}개 {:?}", form.props.len(), form.props.iter().take(6).map(|p| p.name.clone()).collect::<Vec<_>>()),
            Err(e) => format!("설정 항목을 읽지 못함: {e:#}"),
        };
        println!("{} {} [{}] {} / {shown}", if enc.video { "영상" } else { "소리" }, enc.id, enc.codec, enc.name);
    }
    anyhow::ensure!(encoders.iter().any(|x| x.id == "obs_x264" && x.video && x.codec == "h264"));
    anyhow::ensure!(encoders.iter().any(|x| x.id == "ffmpeg_aac" && !x.video));
    let seed = more::encoder_seed("obs_x264", &EncodeSettings::simple(6000, 160, false));
    println!("x264 간단 설정을 옮긴 값 {seed}");
    anyhow::ensure!(seed["bitrate"] == 6000);
    let form = more::encoder_form("obs_x264", &json!({ "bitrate": 3210, "rate_control": "CRF" }))?;
    anyhow::ensure!(form.settings["bitrate"] == 3210 && form.settings["rate_control"] == "CRF");
    println!("그래픽 카드 인코더 {:?}", more::hardware_encoders());

    // 형식, 네트워크, 송출 코덱, 파일 이름.
    let containers = more::containers();
    println!("녹화 형식 {:?}", containers.iter().map(|c| c.id).collect::<Vec<_>>());
    let (ips, families) = more::network_choices();
    println!("바인드 IP {}개 / IP 계열 {:?}", ips.len(), families.iter().map(|f| f.value.clone()).collect::<Vec<_>>());
    for server in ["rtmp://a/live", "srt://a:1", "rist://a:1", "https://a/whip", "https://a/live.m3u8"] {
        println!("{server} 가 받는 코덱 {:?}", more::stream_codecs(server));
    }
    let name = more::file_name("%CCYY-%MM-%DD %hh-%mm-%ss", "mkv", true);
    println!("파일 이름 {name}");
    anyhow::ensure!(name.ends_with(".mkv") && !name.contains(' ') && !name.contains('%'));
    anyhow::ensure!(more::file_name("a %CCYY", "mp4", false).starts_with("a 20"));

    // 형식마다 1초씩 녹화한다. x264 에 따로 정한 설정과 출력 크기 다시 맞추기, 소리 트랙 이름을 같이 먹인다.
    let simple = EncodeSettings::simple(3000, 128, false);
    let mut vbr = simple;
    vbr.rate = RateControl::Vbr;
    vbr.max_kbps = 4500;
    vbr.keyint_sec = 1;
    vbr.tracks = 3;
    for id in ["obs_qsv11_v2", "obs_nvenc_h264_tex"] {
        anyhow::ensure!(more::encoder_seed(id, &vbr)["max_bitrate"] == 4500);
    }
    anyhow::ensure!(more::encoder_seed("h264_texture_amf", &vbr)["ffmpeg_opts"] == "PeakBitrate=4500000 VBVBufferSize=4500000");
    let path = dir.join("vbr-tracks.mkv");
    e.record_layout(&path, "mkv", vbr, Layout::Main, RecordOptions::default())?;
    std::thread::sleep(Duration::from_millis(3400));
    anyhow::ensure!(e.stop_recording()?.metadata()?.len() > 0);
    let pick = EncoderPick {
        id: "obs_x264".into(),
        settings: json!({ "rate_control": "CRF", "crf": 30, "preset": "ultrafast", "keyint_sec": 1 }),
        width: 640,
        height: 360,
        filter: ScaleFilter::Area,
    };
    for c in &containers {
        let file = RecordFile { container: c.id.into(), split: SplitMode::Manual, ..RecordFile::default() };
        let more = OutputMore {
            record: pick.clone(),
            track_names: vec!["마이크".into()],
            track_kbps: vec![96],
            file,
            ..OutputMore::default()
        };
        e.set_output_more(more);
        let path = dir.join(format!("{}.{}", c.id, c.ext));
        e.record_layout(&path, "mkv", simple, Layout::Main, RecordOptions::default())?;
        let state = e.record_state();
        std::thread::sleep(Duration::from_millis(1200));
        if state.can_chapter {
            e.add_chapter("둘째 장")?;
        }
        if state.can_pause {
            e.pause_recording(true)?;
            anyhow::ensure!(e.record_state().paused);
            std::thread::sleep(Duration::from_millis(300));
            e.pause_recording(false)?;
        }
        let split = state.can_split && e.split_recording().is_ok();
        std::thread::sleep(Duration::from_millis(1200));
        let done = e.stop_recording()?;
        let files = std::fs::read_dir(&dir)?.filter_map(|f| f.ok()).filter(|f| f.path().extension().is_some_and(|x| x == c.ext)).count();
        println!(
            "{} 녹화 {} 바이트 / 일시 정지 {} 나누기 {}({}) 챕터 {} / 이 확장자 파일 {}개",
            c.id,
            done.metadata()?.len(),
            state.can_pause,
            state.can_split,
            split,
            state.can_chapter,
            files
        );
        anyhow::ensure!(done.metadata()?.len() > 0);
        anyhow::ensure!(!e.record_state().recording);
    }

    // 코덱이 맞지 않는 조합은 시작 전에 막는다: FLV 에 Opus.
    if encoders.iter().any(|x| x.id == "ffmpeg_opus") {
        e.set_output_more(OutputMore {
            record_audio: "ffmpeg_opus".into(),
            file: RecordFile { container: "flv".into(), ..RecordFile::default() },
            ..OutputMore::default()
        });
        let refused = e.record_layout(&dir.join("bad.flv"), "flv", simple, Layout::Main, RecordOptions::default());
        println!("FLV + Opus 는 거절: {}", refused.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default());
        anyhow::ensure!(refused.is_err() && !e.recording());
    }

    // 사용자 지정 FFmpeg 출력.
    let custom = dir.join("custom.mkv");
    e.set_output_more(OutputMore {
        ffmpeg: FfmpegOut {
            enabled: true,
            extension: "mkv".into(),
            format: "matroska".into(),
            video_encoder: "libx264".into(),
            video_kbps: 1500,
            gop: 60,
            video_settings: "preset=ultrafast".into(),
            width: 640,
            height: 360,
            audio_encoder: "aac".into(),
            ..FfmpegOut::default()
        },
        ..OutputMore::default()
    });
    e.record_layout(&custom, "mkv", simple, Layout::Main, RecordOptions::default())?;
    let state = e.record_state();
    std::thread::sleep(Duration::from_secs(2));
    e.stop_recording()?;
    println!("FFmpeg 출력 {} 바이트 / 일시 정지 {} 나누기 {}", custom.metadata()?.len(), state.can_pause, state.can_split);
    anyhow::ensure!(custom.metadata()?.len() > 0);

    // 다시보기: 앞말·뒷말과 이름 형식, 메모리 한도.
    e.set_output_more(OutputMore {
        file: RecordFile {
            name_format: "%CCYY%MM%DD".into(),
            replay_prefix: "앞".into(),
            replay_suffix: "뒤".into(),
            no_spaces: true,
            overwrite: true,
            replay_mb: 64,
            ..RecordFile::default()
        },
        ..OutputMore::default()
    });
    e.start_replay(&dir, 600, simple)?;
    anyhow::ensure!(e.snapshot().replay_seconds == Some(600));
    std::thread::sleep(Duration::from_secs(2));
    e.save_replay()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while e.snapshot().saved_clip.is_none() {
        anyhow::ensure!(std::time::Instant::now() < deadline, "클립 저장 시간 초과");
        std::thread::sleep(Duration::from_millis(50));
    }
    e.stop_replay()?;
    let replays: Vec<String> = std::fs::read_dir(&dir)?
        .filter_map(|f| f.ok())
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('앞'))
        .collect();
    println!("다시보기 파일 {replays:?}");
    anyhow::ensure!(replays.iter().any(|n| n.contains('뒤') && !n.contains(' ')));

    // 영상 값 바꾸기: 색 형식·범위와 출력 크기. 같은 값을 다시 넣으면 그대로다.
    e.set_output_more(OutputMore::default());
    let changed = VideoMore { format: "I444".into(), space: "sRGB".into(), range: "full".into(), ..VideoMore::default() };
    e.set_video_full(VideoSpec { width: 1280, height: 720, fps: 30 }, &changed)?;
    e.set_video_full(VideoSpec { width: 1280, height: 720, fps: 30 }, &changed)?;
    let path = dir.join("i444.mkv");
    e.record_layout(&path, "mkv", simple, Layout::Main, RecordOptions::default())?;
    anyhow::ensure!(e.set_video_full(canvas, &VideoMore::default()).is_err(), "녹화 중에는 영상 설정을 바꾸지 못한다");
    std::thread::sleep(Duration::from_secs(1));
    e.stop_recording()?;
    println!("I444 전체 범위 녹화 {} 바이트", path.metadata()?.len());
    e.set_video_full(VideoSpec { width: 1280, height: 720, fps: 30 }, &VideoMore::default())?;

    // x264 부하 시험.
    let probe = e.probe_x264(640, 360, 1, 1500)?;
    std::thread::sleep(Duration::from_secs(2));
    let result = probe.finish();
    println!("x264 부하 시험: {:.1}초 동안 {}장 가운데 {}장 건너뜀 {:?}", result.seconds, result.frames, result.skipped, result.error);
    anyhow::ensure!(result.frames > 0 && result.error.is_none());

    // 로컬 수신기가 있으면 대역폭 시험과, 네트워크 설정·인증을 먹인 송출.
    if let Some(port) = std::env::args().nth(2).and_then(|p| p.parse::<u16>().ok()).filter(|p| *p >= 1024) {
        let target = studio_engine::TargetSpec {
            fixed: false,
            id: "local".into(),
            name: "loopback".into(),
            layout: Layout::Main,
            server: format!("rtmp://127.0.0.1:{port}/live"),
            key: "test".into(),
        };
        let probe = e.probe_bandwidth(&target, TargetMore::default(), 2000)?;
        std::thread::sleep(Duration::from_secs(4));
        let result = probe.finish();
        println!("대역폭 시험: {} kbps, 버린 프레임 {} {:?}", result.kbps, result.dropped, result.error);
        anyhow::ensure!(result.kbps > 0);
        std::thread::sleep(Duration::from_secs(2));
        e.set_output_more(OutputMore {
            stream: pick.clone(),
            network: Network { dynamic_bitrate: true, low_latency: true, max_retries: 3, retry_sec: 1, ..Network::default() },
            vod_track: 2,
            targets: [("local".to_string(), TargetMore { username: "user".into(), password: "pass".into(), bwtest: true })].into(),
            ..OutputMore::default()
        });
        let report = e.start_stream(&[target], simple)?;
        anyhow::ensure!(report.len() == 1 && report[0].1.is_none() && e.streaming(), "송출 시작: {report:?}");
        std::thread::sleep(Duration::from_secs(3));
        e.stop_stream()?;
        println!("고급 설정을 먹인 송출을 마쳤다");
    }

    drop(e);
    println!("고급 출력 확인 완료");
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
        fixed: false,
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

// Two localhost receivers. Switch program, change permissions live, then delete the last source.
fn split_loopback() -> anyhow::Result<()> {
    let port: u16 = std::env::args().nth(2).ok_or_else(|| anyhow::anyhow!("missing port"))?.parse()?;
    anyhow::ensure!((1024..65535).contains(&port));
    let dir = std::env::temp_dir().join(format!("hook-fixed-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let mut e = Engine::start(VideoSpec { width: 640, height: 360, fps: 24 }, &dir)?;
    let portrait_main = std::env::args().nth(3).as_deref()==Some("vertical");
    let fixture = std::env::args().nth(4).as_deref()==Some("overlay-fixture");
    let targets = [false, true].map(|fixed| studio_engine::TargetSpec {
        id: fixed.to_string(), name: fixed.to_string(), layout: if !fixed && portrait_main {Layout::Vertical} else {Layout::Main}, fixed,
        server: format!("rtmp://127.0.0.1:{}/live", port + u16::from(fixed)), key: "test".into(),
    });
    let enc = EncodeSettings::simple(650, 96, false);
    let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
    let color = |rgb: u32| json!({"width":640, "height":360, "color":rgb});
    e.add_scene("Test")?;
    e.add_source("color_source", "Color", Some(&color(0xff0000ff)))?;
    let red = e.items().remove(0);
    let key = e.route_id();
    e.set_source_route(&key, &red.uuid, false)?;
    anyhow::ensure!(e.start_stream(&targets, enc).is_err());
    e.set_source_route(&key, &red.uuid, true)?;
    let path = dir.join("board.html");
    std::fs::write(&path, "<body style='background:#00ff00!important'>LOCAL TEST BOARD</body>")?;
    e.add_source("browser_source", "Camera", Some(&json!({
        "width":640, "height":360, "is_local_file":true, "local_file":path, "css":""
    })))?;
    let web = e.items().into_iter().find(|it| it.kind == "browser_source").unwrap();

    anyhow::ensure!(e.set_source_route(&key, &web.uuid, true).is_err());
    e.set_fixed(!portrait_main)?;
    let timer = if fixture {
        let uuid = e.add_source("browser_source", "Local timer", Some(&json!({
            "width":640, "height":360, "url":"http://localhost:18191/overlay/countdown?page=countdown", "css":""
        })))?;
        anyhow::ensure!(!e.source_routes().iter().find(|s| s.uuid == uuid).unwrap().enabled);
        e.set_source_route(&key, &uuid, true)?;
        Some(uuid)
    } else {None};
    let file = dir.join("split.json");
    e.save_collection(&file)?;
    e.load_collection(&file)?;
    anyhow::ensure!(e.route_id()==key && e.snapshot().fixed_sources[0].uuid==red.uuid);
    anyhow::ensure!(e.snapshot().fixed_size.width == if portrait_main {640} else {360});
    if let Some(id) = &timer {
        anyhow::ensure!(e.source_routes().iter().any(|s| s.uuid == *id && s.enabled));
        e.set_source_route(&key, id, false)?;
    }
    if portrait_main {e.set_vertical(true)?;}
    // Use two synthetic tones on disjoint mixes. Never open a capture device.
    if let Some(folder) = std::env::var_os("HOOK_SPLIT_TONES") {
        for (tone, mask) in [(440, if portrait_main { 4 } else { 1 }), (880, 2)] {
            let wav = std::path::Path::new(&folder).join(format!("{tone}.wav"));
            let audio = e.add_source("ffmpeg_source", &format!("Tone {tone}"), Some(&json!({
                "local_file": wav.to_string_lossy().replace('\\', "/"), "is_local_file": true, "looping": true
            })))?;
            e.set_tracks(&audio, mask)?;
        }
        e.set_output_more(studio_engine::OutputMore {
            tiktok_track: 2, vertical_track: 3, tiktok_kbps: 550, tiktok_short_edge: 288,
            ..Default::default()
        });
    }
    wait(2400);
    let preview = e.fixed_preview(!portrait_main)?;
    let center = preview.len()/2 + if portrait_main {480*2} else {270*2};
    anyhow::ensure!(preview[center] > 200 && preview[center+1] < 30, "preview {:?}", &preview[center..center+4]);
    let report = e.start_stream(&targets, enc)?;
    anyhow::ensure!(report.len() == 2 && report.iter().all(|r| r.1.is_none()), "{report:?}");
    wait(1100);
    if let Some(id) = &timer {
        e.set_source_route(&key, id, true)?;
        wait(800);
        e.set_source_route(&key, id, false)?;
        wait(700);
        e.set_source_route(&key, id, true)?;
        wait(700);
        e.update_source(id, &json!({"url":"http://localhost:18191/overlay/excel-board?page=excel"}))?;
        wait(1000);
        anyhow::ensure!(e.set_source_route(&key, id, true).is_err());
        anyhow::ensure!(e.snapshot().fixed_sources.len()==1);
    }
    e.studio_mode(true);
    e.add_scene("Next")?;
    let magenta=e.add_source("color_source", "Magenta", Some(&color(0xffff00ff)))?;
    let blue=e.add_source("color_source", "Blue", Some(&color(0xffff0000)))?;
    let next=e.route_id();
    anyhow::ensure!(e.set_source_route(&key,&blue,false).is_err());
    e.set_source_route(&next,&blue,false)?;
    anyhow::ensure!(e.snapshot().fixed_sources[0].uuid==red.uuid);
    wait(600);
    e.take_scene()?;
    anyhow::ensure!(e.snapshot().fixed_sources[0].uuid==magenta);
    wait(1300);
    e.set_source_route(&next,&magenta,false)?;
    anyhow::ensure!(e.snapshot().fixed_sources.is_empty());
    wait(800);
    e.set_source_route(&next,&magenta,true)?;
    wait(800);
    e.select_scene(0)?;
    e.take_scene()?;
    wait(900);
    e.select_scene(0)?;
    e.remove_item(red.id)?;
    anyhow::ensure!(e.snapshot().fixed_sources.is_empty());
    wait(1000);
    e.stop_stream()?;
    anyhow::ensure!(e.start_stream(&targets, enc).is_err());
    println!("Split loopback stopped");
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
    // 맞바꾸기는 전환이 끝난 뒤에 한다. 넘어가는 동안 미리보기는 넘기는 장면 그대로다.
    let s = e.snapshot();
    assert_eq!((s.program, s.current), (Some(1), 1));
    settle(&mut e);
    let s = e.snapshot();
    assert_eq!((s.program, s.current), (Some(1), 0));
    assert_eq!(s.record_layout, Some(Layout::Vertical));
    std::thread::sleep(Duration::from_secs(1));
    e.stop_recording()?;
    assert!(file.metadata()?.len() > 0);
    transitions_check(&mut e)?;
    let s = e.snapshot();
    assert_eq!((s.program, s.current), (Some(1), 0));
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

/// 넘어가는 중이 끝날 때까지 기다린다.
fn settle(e: &mut Engine) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while e.transitioning() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(30));
    }
    std::thread::sleep(Duration::from_millis(60));
    // 프로그램에서는 짧은 간격으로 도는 일이 이것을 부른다.
    e.settle_transition();
}

/// 이름 붙인 전환, T 바, 빠른 전환, 스튜디오 모드 옵션. 스튜디오 모드에서 방송 1번 · 미리보기 0번
/// 장면인 채로 불리고, 같은 상태로 돌려놓고 끝낸다.
fn transitions_check(e: &mut Engine) -> anyhow::Result<()> {
    settle(e);
    let studio = e.snapshot().studio;
    println!("전환 {:?} / 지금 {}", studio.transitions.iter().map(|t| format!("{}({})", t.name, t.kind)).collect::<Vec<_>>(), studio.current);
    assert!(studio.transitions.iter().any(|t| t.kind == "cut_transition" && !t.configurable));
    assert!(studio.transitions.iter().any(|t| t.kind == "fade_transition" && t.name == studio.current));
    assert_eq!(studio.quick.len(), 3);
    assert!(studio.options.swap_scenes && studio.options.duplicate_scene && !studio.options.duplicate_sources);

    // 이름 붙여 만들기, 이름 바꾸기, 설정, 고르기, 지우기
    let slide = e.add_transition("slide_transition", "옆으로")?;
    assert_eq!(slide, "옆으로");
    assert!(e.add_transition("slide_transition", "옆으로").is_err());
    let auto = e.add_transition("swipe_transition", "")?;
    e.rename_transition("옆으로", "밀기")?;
    assert!(e.rename_transition(&studio.current, "다른 이름").is_err(), "기본 전환은 이름을 못 바꾼다");
    assert!(e.remove_transition(&studio.current).is_err(), "기본 전환은 못 지운다");
    let (props, _) = e.update_transition("밀기", &json!({ "direction": "up" }))?;
    assert!(!props.props.is_empty());
    e.set_current_transition("밀기")?;
    e.set_transition_ms(200);
    let t = e.snapshot().transition;
    assert_eq!((t.name.as_str(), t.kind.as_str(), t.ms), ("밀기", "slide_transition", 200));
    e.set_scene_transition(0, Some("밀기"), 150)?;
    assert_eq!(e.scene_transition(0)?.map(|t| (t.name, t.ms)), Some(("밀기".to_string(), 150)));
    let quick = e.add_quick_transition("밀기", 250, false)?;
    e.rename_transition("밀기", "밀어서")?;
    assert_eq!(e.scene_transition(0)?.map(|t| t.name), Some("밀어서".to_string()));
    assert!(e.quick_transitions().iter().any(|q| q.id == quick && q.name == "밀어서"));

    // 넘기기: 맞바꾸기를 끄면 미리보기 장면이 그대로 남는다.
    let stops = studio_engine::transition_stops();
    e.set_studio_options(studio_engine::StudioOptions { swap_scenes: false, ..studio.options });
    e.take_scene()?;
    assert!(e.transitioning(), "밀기 전환이 돌고 있어야 한다");
    settle(e);
    assert!(studio_engine::transition_stops() > stops, "전환이 끝났다는 신호가 와야 한다");
    let s = e.snapshot();
    assert_eq!((s.program, s.current), (Some(0), 0));
    e.set_studio_options(studio.options);

    // 빠른 전환
    e.select_scene(1)?;
    e.trigger_quick_transition(quick)?;
    settle(e);
    let s = e.snapshot();
    assert_eq!((s.program, s.current), (Some(1), 0));
    let black = e.quick_transitions().into_iter().find(|q| q.fade_to_black).expect("검은 화면 빠른 전환");
    e.trigger_quick_transition(black.id)?;
    settle(e);
    let s = e.snapshot();
    assert!(s.studio.black);
    // 검은 화면으로 넘길 때는 맞바꾸지 않는다(OBS 와 같다).
    assert_eq!((s.program, s.current), (Some(0), 0));
    e.trigger_quick_transition(black.id)?;
    settle(e);
    assert!(!e.snapshot().studio.black);
    e.select_scene(1)?;
    e.set_quick_transition_ms(quick, 400)?;
    e.remove_quick_transition(quick)?;
    assert!(e.remove_quick_transition(quick).is_err());

    // T 바: 끝까지 밀고 놓으면 넘어가고, 조금 밀다 놓으면 되돌아간다.
    e.set_tbar(300)?;
    let s = e.snapshot();
    assert!(s.studio.tbar_active && s.studio.tbar == 300 && studio_engine::tbar_position() == 300);
    e.set_tbar(40)?;
    e.release_tbar()?;
    let s = e.snapshot();
    assert!(!s.studio.tbar_active && s.studio.tbar == 0);
    assert_eq!((s.program, s.current), (Some(0), 1));
    e.set_tbar(600)?;
    e.set_tbar(studio_engine::T_BAR_MAX)?;
    e.release_tbar()?;
    settle(e);
    let s = e.snapshot();
    assert!(!s.studio.tbar_active);
    assert_eq!((s.program, s.current), (Some(1), 0));

    // 저장하고 불러오면 전환 목록, 고른 전환, 빠른 전환, 장면별 전환이 남는다.
    let file = std::env::temp_dir().join(format!("hook-transitions-{}.json", std::process::id()));
    e.save_collection(&file)?;
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    assert!(saved["transitions"].as_array().is_some_and(|l| l.iter().any(|t| t["name"] == "밀어서" && t["id"] == "slide_transition")));
    assert_eq!(saved["current_transition"], "밀어서");
    assert_eq!(saved["transition_duration"], 200);
    assert_eq!(saved["quick_transitions"].as_array().map(Vec::len), Some(3));
    e.remove_transition(&auto)?;
    e.remove_transition("밀어서")?;
    assert!(e.scene_transition(0)?.is_none(), "지운 전환을 쓰던 장면은 기본 전환으로 돌아간다");
    assert!(e.snapshot().studio.transitions.iter().all(|t| t.name != "밀어서"));
    e.load_collection(&file)?;
    std::fs::remove_file(&file)?;
    let s = e.snapshot();
    assert_eq!(s.transition.name, "밀어서");
    assert_eq!(s.transition.ms, 200);
    assert!(s.studio.transitions.iter().any(|t| t.name == auto));
    assert_eq!(e.scene_transition(0)?.map(|t| (t.name, t.ms)), Some(("밀어서".to_string(), 150)));
    let after: serde_json::Value = serde_json::from_str(&e.update_transition("밀어서", &json!({}))?.1)?;
    assert_eq!(after["direction"], "up", "전환 설정이 남아야 한다");

    // 처음 상태로: 페이드, 스튜디오 모드, 방송 1번 · 미리보기 0번
    e.set_scene_transition(0, None, 0)?;
    e.set_current_transition("fade_transition")?;
    e.set_transition_ms(300);
    let s = e.snapshot();
    assert_eq!((s.program, s.current), (None, 1));
    e.studio_mode(true);
    e.select_scene(0)?;
    println!("전환 시험 통과");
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
    // 빈 묶음(OBS 의 "소스 추가 → 그룹"). 예전에는 힙이 깨져 프로그램이 죽었다.
    e.group_items(&[], "빈 묶음")?;
    let empty = e.items().into_iter().find(|i| i.group).expect("빈 묶음");
    assert!(empty.children.is_empty());
    e.remove_item(empty.id)?;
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
    e.duplicate_scene(current, None)?;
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
    // 멀티뷰 배치를 하나씩 그려 본다. 이름표와 안전 영역도 껐다 켠다.
    let options = e.projector_options();
    for (n, layout) in ["bottom8", "left8", "right8", "top18", "top24", "scenes4", "scenes9", "scenes16", "scenes25", "top8"].into_iter().enumerate() {
        e.set_projector_options(studio_engine::ProjectorOptions {
            multiview_layout: layout.into(),
            multiview_labels: n % 2 == 0,
            multiview_safe_areas: n % 2 == 1,
            always_on_top: n % 2 == 0,
            hide_cursor: true,
            ..options.clone()
        });
        std::thread::sleep(Duration::from_millis(120));
    }
    e.set_projector_options(options.clone());
    assert_eq!(e.projector_options(), options);
    // 장면 차림표의 "멀티뷰에 표시": 끈 장면은 멀티뷰 칸에서 빠지고, 다시 켜면 돌아온다.
    assert!(e.scene_in_multiview(0)?);
    e.set_scene_in_multiview(0, false)?;
    assert!(!e.scene_in_multiview(0)?);
    std::thread::sleep(Duration::from_millis(200));
    e.set_scene_in_multiview(0, true)?;
    assert!(e.scene_in_multiview(0)?);
    let saved = e.saved_projectors();
    println!("적어 둔 프로젝터 {saved:?}");
    assert_eq!(saved.iter().map(|p| p.kind.as_str()).collect::<Vec<_>>(), ["multiview", "program"]);
    assert!(saved.iter().all(|p| p.monitor == -1 && p.rect[2] > p.rect[0]));
    e.close_projectors();
    assert_eq!(e.snapshot().projectors, 0);
    assert_eq!(e.restore_projectors(&saved), 2);
    std::thread::sleep(Duration::from_millis(300));
    let again = e.saved_projectors();
    assert_eq!(again.iter().map(|p| p.rect).collect::<Vec<_>>(), saved.iter().map(|p| p.rect).collect::<Vec<_>>());
    // 모니터 하나에 전체 화면 프로젝터를 하나만 두는 옵션
    e.close_projectors();
    e.set_projector_options(studio_engine::ProjectorOptions { limit_one_fullscreen: true, ..options.clone() });
    e.open_projector("program", 0, 0)?;
    e.open_projector("preview", 0, 0)?;
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(e.snapshot().projectors, 1);
    assert_eq!(e.saved_projectors()[0].kind, "preview");
    e.set_projector_options(options);
    e.close_projectors();
    assert_eq!(e.snapshot().projectors, 0);

    // 듣기 장치
    let devices = e.monitoring_devices();
    println!("듣기 장치 {:?}", devices.iter().map(|d| d.name.clone()).collect::<Vec<_>>());
    assert_eq!(devices[0].id, "default");
    e.set_monitoring_device("default")?;
    assert_eq!(e.monitoring_device(), "default");
    assert!(e.set_monitoring_device("없는 장치").is_err());

    // 가상 카메라로 내보낼 것 고르기. 가상 카메라가 등록돼 있지 않은 PC 에서는 켜는 것만 건너뛴다.
    use studio_engine::CameraOutput;
    assert!(e.set_camera_output(CameraOutput { kind: "scene".into(), name: "없는 장면".into() }).is_err());
    assert_eq!(e.camera_output(), CameraOutput::default());
    for (kind, name) in [("preview", ""), ("scene", "A"), ("source", "Red"), ("program", "")] {
        e.set_camera_output(CameraOutput { kind: kind.into(), name: name.into() })?;
        match e.camera(true) {
            Ok(()) => {
                std::thread::sleep(Duration::from_millis(400));
                assert!(e.snapshot().camera_active);
                // 켜진 채로 장면을 바꾸고, 내보낼 것도 바꿔 본다.
                let now = e.snapshot().current;
                e.select_scene(now)?;
                e.set_camera_output(CameraOutput { kind: "preview".into(), name: String::new() })?;
                std::thread::sleep(Duration::from_millis(200));
                e.camera(false)?;
                assert!(!e.snapshot().camera_active);
                println!("가상 카메라 {kind} 내보내기 확인");
            }
            Err(err) => {
                println!("가상 카메라를 켜지 못해 건너뛴다: {err:#}");
                break;
            }
        }
    }
    e.set_camera_output(CameraOutput::default())?;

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
    // 통계 창: 출력별 수치와 초기화
    e.stats_detail();
    std::thread::sleep(Duration::from_millis(1200));
    let detail = e.stats_detail();
    println!(
        "통계 창: 그린 {} 밀린 {} 인코딩 {} 건너뜀 {} 디스크 {}GB 남은 녹화 {:?}분 출력 {:?}",
        detail.rendered, detail.lagged, detail.encoded, detail.skipped, detail.disk_free_gb, detail.disk_full_minutes,
        detail.outputs.iter().map(|o| format!("{} {} {} {}프레임 {}MB {}kbps", o.kind, o.name, o.status, o.frames, o.megabytes, o.kbps)).collect::<Vec<_>>()
    );
    assert!(detail.rendered > 0 && detail.outputs.iter().any(|o| o.kind == "record" && o.status == "active" && o.frames > 0));
    e.reset_stats();
    let zero = e.stats_detail();
    assert!(zero.rendered == 0 && zero.outputs.iter().all(|o| o.frames == 0), "초기화 뒤에는 0 부터 다시 센다");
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
        let find = |e: &mut Engine| e.snapshot().audio.into_iter().find(|x| x.uuid == uuid).unwrap();
        let dto = find(&mut e);
        // 눌러서 말하기는 libobs 가 맡는다. 음소거 단추와는 따로 논다.
        assert!((dto.balance - 0.25).abs() < 0.01 && dto.mono && dto.tracks == 0b101 && dto.ptt && !dto.muted);
        println!("공용 눌러서 말하기 키가 먹은 소스가 있나: {}", e.push_to_talk(true));
        e.push_to_talk(false);
        // 소스마다 따로: 지연, 제 키, 눌러서 음소거
        e.set_hold(&uuid, true, true, 250, "F13")?;
        e.set_hold(&uuid, false, true, 120, "F14")?;
        let dto = find(&mut e);
        assert!(dto.ptt && dto.ptt_delay == 250 && dto.ptt_key == "F13");
        assert!(dto.ptm && dto.ptm_delay == 120 && dto.ptm_key == "F14");
        let keys = studio_engine::hold_keys();
        assert!(keys.iter().any(|k| k.uuid == uuid && k.talk && k.combo == "F13"));
        assert!(keys.iter().any(|k| k.uuid == uuid && !k.talk && k.combo == "F14"));
        // 제 키가 있는 소스는 공용 키를 따르지 않는다.
        assert!(!e.push_to_talk(true));
        println!("소스별 눌러서 말하기 키 누르기: {:?}", e.hold_key(&uuid, true, true).map_err(|e| e.to_string()));
        let _ = e.hold_key(&uuid, true, false);
        e.set_hold(&uuid, true, false, 0, "")?;
        e.set_hold(&uuid, false, false, 0, "")?;
        // 키 목록은 스냅숏을 만들 때 다시 짠다.
        let dto = find(&mut e);
        assert!(!dto.ptt && !dto.ptm);
        assert!(studio_engine::hold_keys().iter().all(|k| k.uuid != uuid));
        // 믹서에서 숨기기, 음량 잠금, 0dB 넘는 증폭
        e.set_mixer_hidden(&uuid, true)?;
        e.set_volume_locked(&uuid, true)?;
        e.set_volume(&uuid, 12.0)?;
        let dto = find(&mut e);
        assert!(dto.hidden && dto.locked && (dto.db - 12.0).abs() < 0.1, "숨김 {} 잠금 {} dB {}", dto.hidden, dto.locked, dto.db);
        e.set_volume(&uuid, 99.0)?;
        assert!((find(&mut e).db - 26.0).abs() < 0.1);
        e.show_all_in_mixer();
        e.set_volume_locked(&uuid, false)?;
        e.set_volume(&uuid, 0.0)?;
        let dto = find(&mut e);
        assert!(!dto.hidden && !dto.locked && dto.db.abs() < 0.1);
        // 채널별 미터
        e.set_true_peak(true);
        std::thread::sleep(Duration::from_millis(300));
        let meters = e.levels().read_channels();
        println!("채널별 미터 {}개, 첫 소스 채널 {:?}", meters.len(), meters.get(&uuid).map(|m| m.peak.len()));
        e.set_true_peak(false);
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
