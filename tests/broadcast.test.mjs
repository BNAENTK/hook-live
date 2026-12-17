// node --test tests/broadcast.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { clock, inspectBroadcast, outputStatus } from "../crates/studio-app/ui/broadcast.js";

const prefs = { stream_video_kbps: 6000, stream_audio_kbps: 160 };
const snap = {
  current: 1, program: 0, scenes: ["출력", "대기"],
  video: { width: 1280, height: 720 }, vertical: { width: 720, height: 1280 },
  main_visible: 1, vertical_visible: 1, audio: [{ muted: false, db: -5, monitoring: 0 }],
};
const target = { name: "하나", server: "rtmp://127.0.0.1/live", enabled: true, has_key: true, layout: "main" };
const portrait = { ...target, name: "둘", layout: "vertical" };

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
  const bad = { ...portrait, server: "https://example.org", has_key: false };
  const check = inspectBroadcast({ ...snap, vertical: null }, [bad], prefs);
  assert.equal(check.errors.length, 3);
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
