// 고급 출력 설정 화면의 셈(크기 읽기, fps 방식, 색 경고, 인코더 거르기)을 본다.
import test from "node:test";
import assert from "node:assert/strict";
import {
  COMMON_FPS, OLD_ENCODERS, colorWarning, encodersFor, fpsValue, fpsView, isTwitch, oldFormat, parseSize, scaledSizes,
} from "../crates/studio-app/ui/output-logic.js";

test("가로x세로를 읽고 짝수로 맞춘다", () => {
  assert.deepEqual(parseSize("1920x1080"), { width: 1920, height: 1080 });
  assert.deepEqual(parseSize(" 1281 X 721 "), { width: 1280, height: 720 });
  assert.deepEqual(parseSize("854×480"), { width: 854, height: 480 });
  assert.equal(parseSize("1920"), null);
  assert.equal(parseSize("1920x"), null);
  assert.equal(parseSize("16x16"), null);
  assert.equal(parseSize("9000x4000"), null);
  assert.equal(parseSize(""), null);
});

test("출력 크기 후보는 캔버스에서 시작해 줄어든다", () => {
  const sizes = scaledSizes(1920, 1080);
  assert.equal(sizes[0], "1920x1080");
  assert.ok(sizes.includes("1280x720"));
  assert.ok(sizes.includes("960x540"));
  assert.ok(sizes.includes("640x360"));
  assert.equal(new Set(sizes).size, sizes.length);
});

test("옛 설정의 정수 fps 는 그대로 읽힌다", () => {
  assert.deepEqual(fpsView(30, 0, 0), { mode: "common", common: 5, int: 30, num: 30, den: 1 });
  assert.equal(COMMON_FPS[fpsView(60, 0, 0).common][0], "60");
  assert.equal(fpsView(144, 0, 0).mode, "integer");
  assert.equal(fpsView(144, 0, 0).int, 144);
});

test("분수 fps 는 일반 값이면 목록에서, 아니면 분수 칸으로 보인다", () => {
  const ntsc = fpsView(60, 60000, 1001);
  assert.equal(ntsc.mode, "common");
  assert.equal(COMMON_FPS[ntsc.common][0], "59.94");
  const odd = fpsView(30, 30000, 1003);
  assert.deepEqual([odd.mode, odd.num, odd.den], ["fraction", 30000, 1003]);
});

test("고른 fps 를 저장 형식으로 바꾼다", () => {
  assert.deepEqual(fpsValue(60, 1), { fps: 60, fps_num: 0, fps_den: 0 });
  assert.deepEqual(fpsValue(120, 2), { fps: 60, fps_num: 0, fps_den: 0 });
  assert.deepEqual(fpsValue(60000, 1001), { fps: 60, fps_num: 60000, fps_den: 1001 });
  assert.deepEqual(fpsValue(24000, 1001), { fps: 24, fps_num: 24000, fps_den: 1001 });
  assert.equal(fpsValue(0, 1), null);
  assert.equal(fpsValue(1000, 1), null);
  assert.equal(fpsValue(30.5, 1), null);
  // 저장한 값을 다시 읽으면 같은 칸으로 돌아온다.
  for (const [, num, den] of COMMON_FPS) {
    const saved = fpsValue(num, den);
    const view = fpsView(saved.fps, saved.fps_num, saved.fps_den);
    assert.deepEqual([view.mode, COMMON_FPS[view.common][1], COMMON_FPS[view.common][2]], ["common", num, den]);
  }
});

test("색 형식과 색 공간 경고는 OBS 와 같은 조건이다", () => {
  assert.equal(colorWarning("NV12", "709"), "");
  assert.equal(colorWarning("NV12", "sRGB"), "");
  assert.match(colorWarning("I444", "709"), /주로 녹화용/);
  assert.match(colorWarning("BGRA", "601"), /주로 녹화용/);
  assert.match(colorWarning("P010", "709"), /HDR 색 공간/);
  assert.match(colorWarning("I010", "709"), /HDR 색 공간/);
  assert.equal(colorWarning("P010", "2100PQ"), "");
  assert.equal(colorWarning("P416", "2100HLG"), "");
  assert.match(colorWarning("I010", "2100PQ"), /주로 녹화용/);
  assert.match(colorWarning("NV12", "2100PQ"), /더 정밀한 색 형식/);
});

test("받는 코덱의 인코더만 남긴다", () => {
  const all = [
    { id: "obs_x264", codec: "h264", video: true },
    { id: "obs_nvenc_hevc_tex", codec: "hevc", video: true },
    { id: "ffmpeg_svt_av1", codec: "av1", video: true },
    { id: "ffmpeg_aac", codec: "aac", video: false },
    { id: "ffmpeg_opus", codec: "opus", video: false },
  ];
  assert.deepEqual(encodersFor(all, true, ["h264"]).map((e) => e.id), ["obs_x264"]);
  assert.deepEqual(encodersFor(all, true, []).length, 3);
  assert.deepEqual(encodersFor(all, false, ["h264", "aac"]).map((e) => e.id), ["ffmpeg_aac"]);
  assert.deepEqual(encodersFor(all, false, undefined).length, 2);
});

test("옛 칸으로 옮길 값과 트위치 주소 가리기", () => {
  assert.equal(oldFormat("mp4"), "mp4");
  assert.equal(oldFormat("ts"), "mkv");
  assert.equal(OLD_ENCODERS.nvenc, "obs_nvenc_h264_tex");
  assert.equal(OLD_ENCODERS.auto, undefined);
  assert.ok(isTwitch("rtmp://live.twitch.tv/app"));
  assert.ok(isTwitch("rtmps://ingest.global-contribute.live-video.net/app"));
  assert.ok(!isTwitch("rtmp://a.rtmp.youtube.com/live2"));
});
