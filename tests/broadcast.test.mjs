// node --test tests/broadcast.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { clock, inspectBroadcast, outputStatus, offerTikTok, streamlabsOutput } from "../crates/studio-app/ui/broadcast.js";
import { recordingBudget } from "../crates/studio-app/ui/output-logic.js";

const prefs = { stream_video_kbps: 6000, stream_audio_kbps: 160 };
const snap = {
  current: 1, program: 0, scenes: ["출력", "대기"],
  video: { width: 1280, height: 720 }, vertical: { width: 720, height: 1280 },
  main_visible: 1, vertical_visible: 1, audio: [{ muted: false, db: -5, monitoring: 0 }],
};
const target = { name: "하나", server: "rtmp://127.0.0.1/live", enabled: true, has_key: true, layout: "main" };
const portrait = { ...target, name: "둘", layout: "vertical" };

test("TikTok과 세로 송출의 트랙·화질·음소거 경고를 따로 계산한다", () => {
  const s = { ...snap, fixed_sources: [{}], fixed_size: { width: 1080, height: 1920 },
    vertical: { width: 720, height: 1280 }, audio: [{ name: "mic", db: -10, tracks: 5 }] };
  const p = { ...prefs, stream_track: 1, output: { tiktok_track: 2, vertical_track: 3, tiktok_short_edge: 720,
    tiktok_kbps: 3500, track_kbps: [160, 96, 128] } };
  const report = inspectBroadcast(s, [target, portrait, { ...target, name: "TikTok", fixed: true }], p);
  assert.deepEqual(report.destinations.map(d => d.track), [1, 3, 2]);
  assert.equal(report.destinations[2].size, "720×1280");
  assert.equal(report.destinations[2].kbps, 3596);
  assert.equal(report.destinations[1].kbps, (p.vertical_video_kbps || p.stream_video_kbps) + 128);
  assert.match(report.warnings.join(), /TikTok.*트랙 2/);
});

test("녹화 용량은 모든 트랙을 더하고 다시보기 메모리는 첫 트랙만 계산한다", () => {
  const b = recordingBudget("cbr", 12000, [160, 320], 600, 256);
  assert.equal(b.gb, 5.616);
  assert.equal(b.mb, 870);
  assert.equal(b.limited, true);
  assert.equal(recordingBudget("cqp", 12000, [160], 30, 256), null);
});

test("플러그인이 준비되고 켜 둔 수동 대상이 없을 때만 기본 버튼으로 TikTok을 연다", () => {
  assert.equal(offerTikTok(false, []), false);
  assert.equal(offerTikTok(true, []), true);
  assert.equal(offerTikTok(true, [{ ...target, enabled: false }]), true);
  assert.equal(offerTikTok(true, [target]), false);
});

test("Streamlabs 송출 점검은 서버와 키를 요구하지 않는다", () => {
  const report = inspectBroadcast(snap, [{ name: "TikTok", enabled: true, streamlabs: true, layout: "main" }], prefs);
  assert.deepEqual(report.errors, []);
  assert.equal(report.destinations[0].size, "1280×720");
  assert.equal(report.kbps, 6160);
  const active = { streaming: true, live: [{ id: "streamlabs-session", state: "live", kbps: 6000 }] };
  assert.equal(streamlabsOutput(active).kbps, 6000);
  assert.equal(outputStatus(active, [target, portrait]), "Streamlabs 송출 중");
  active.live[0].state = "reconnecting";
  assert.equal(outputStatus(active, [target]), "다시 연결 중");
});

test("TikTok은 출력 소스 없이는 차단하고 일반 채널과 별도로 해상도를 표시한다", () => {
  const fixed = { ...portrait, fixed: true, name: "TikTok" };
  assert.match(inspectBroadcast(snap, [fixed], prefs).errors.join(), /TikTok에 표시/);
  const report = inspectBroadcast({ ...snap, vertical: null, fixed_sources: [{ name: "Camera" }],
    fixed_size: { width: 720, height: 1280 } }, [fixed, target], prefs);
  assert.deepEqual(report.errors, []);
  assert.deepEqual(report.destinations.map(t => t.size), ["720×1280", "1280×720"]);
  assert.equal(outputStatus({ streaming: true, live: [{ id: "streamlabs-session" }, { id: "a" }] }, []), "2곳 동시송출 중");
});

test("대기 장면과 실제 출력, 방향별 업로드 예산을 구별한다", () => {
  const targets = [target, portrait, { ...target, enabled: false, has_key: false }];
  const check = inspectBroadcast(snap, targets, { ...prefs, vertical_video_kbps: 2800 });
  assert.equal(check.scene, "출력");
  assert.equal(check.errors.length, 0);
  assert.equal(check.warnings.length, 1);
  assert.equal(check.kbps, 9120);
  assert.equal(inspectBroadcast(snap, targets, prefs).kbps, 12320);
});

test("대상 없음, 키 누락, 꺼진 세로 화면과 잘못된 서버를 차단한다", () => {
  assert.equal(inspectBroadcast(snap, [], prefs).errors.length, 1);
  const bad = { ...portrait, server: "ftp://example.org", has_key: false };
  const check = inspectBroadcast({ ...snap, vertical: null }, [bad], prefs);
  assert.equal(check.errors.length, 3);
});

test("SRT·RIST·WHIP 주소를 받고, 키가 필요 없는 방식은 키 없이 통과시킨다", () => {
  for (const server of ["srt://127.0.0.1:9000", "rist://127.0.0.1:9000", "https://example.org/whip"]) {
    const open = { ...target, server, has_key: false, needs_key: false };
    assert.equal(inspectBroadcast(snap, [open], prefs).errors.length, 0, server);
  }
  const rtmp = { ...target, has_key: false, needs_key: true };
  assert.equal(inspectBroadcast(snap, [rtmp], prefs).errors.length, 1);
});

test("음소거와 모니터 전용, 빈 화면은 경고만 표시한다", () => {
  const audio = [{ muted: true, db: 0 }, { db: -60 }, { db: 0, monitoring: 1 }];
  const check = inspectBroadcast({ ...snap, audio, program: null, vertical_visible: 0 }, [portrait], prefs);
  assert.equal(check.errors.length, 0);
  assert.equal(check.warnings.length, 2);
});

test("재연결과 일부 연결 실패를 구분하고 24시간 이상을 표시한다", () => {
  const state = { streaming: true, live: [{ state: "live" }] };
  assert.equal(outputStatus(state, [target, portrait]), "일부 연결 실패");
  assert.equal(outputStatus(state, [target]), "송출 중");
  state.live[0].state = "reconnecting";
  assert.equal(outputStatus(state, [target]), "다시 연결 중");
  assert.equal(clock(90061), "25:01:01");
});

test("출력 밖 소스를 제외하고 실제 신호 경고를 구분한다", () => {
  const scene = { ...snap, current: 0, audio: [{ ...snap.audio[0], uuid: "a", name: "마이크", active: true }] };
  const check = signal => inspectBroadcast(scene, [target], prefs, new Map([["a", signal]])).warnings;
  assert.match(check({ silent: true })[0], /5초/);
  assert.match(check({ hot: true })[0], /마이크/);
  assert.deepEqual(check({}), []);
  scene.audio[0].active = false;
  assert.match(check({})[0], /장치/);
});
