// 미리보기 편집 셈(확대·이동, 손잡이, 목록 끌어다 놓기)이 엔진의 식과 맞는지 본다.
import test from "node:test";
import assert from "node:assert/strict";
import {
  ROTATE_ARM, clampZoom, dropIndex, handlePoint, insideBox, markColor, rangeBetween, rotateHandle,
  toCanvasPoint, viewOf, zoomAbout,
} from "../crates/studio-app/ui/editmath.js";

const canvas = { width: 1920, height: 1080 };

test("창에 맞춤이면 가운데에 꽉 차게 놓인다", () => {
  const view = viewOf({ width: 960, height: 600 }, canvas, { fixed: false, zoom: 3, sx: 50, sy: 50 });
  assert.equal(view.scale, 0.5);
  assert.equal(view.x, 0);
  assert.equal(view.y, 30);
});

test("확대해 두면 배율과 민 거리를 그대로 쓴다", () => {
  const view = viewOf({ width: 1000, height: 500 }, canvas, { fixed: true, zoom: 1, sx: 10, sy: -20 });
  assert.equal(view.scale, 1);
  assert.equal(view.x, (1000 - 1920) / 2 + 10);
  assert.equal(view.y, (500 - 1080) / 2 - 20);
  assert.deepEqual(toCanvasPoint(view, view.x + 100, view.y + 50), { x: 100, y: 50 });
});

test("배율은 범위 안으로 잘린다", () => {
  assert.equal(clampZoom(1000), 16);
  assert.equal(clampZoom(0.0001), 0.05);
  assert.equal(clampZoom(NaN), 1);
});

test("마우스 자리를 기준으로 확대하면 그 아래의 캔버스 자리가 그대로다", () => {
  const win = { width: 960, height: 540 };
  const point = { x: 300, y: 200 };
  const before = toCanvasPoint(viewOf(win, canvas, { fixed: false }), point.x, point.y);
  const spec = zoomAbout(win, canvas, { fixed: false }, point, 2);
  assert.equal(spec.fixed, true);
  assert.equal(spec.zoom, 1);
  const after = toCanvasPoint(viewOf(win, canvas, spec), point.x, point.y);
  assert.ok(Math.abs(after.x - before.x) < 1e-6);
  assert.ok(Math.abs(after.y - before.y) < 1e-6);
});

test("손잡이 자리와 네모 안인지", () => {
  const box = [[100, 100], [300, 100], [300, 200], [100, 200]];
  assert.deepEqual(handlePoint(box, [0.5, 0]), [200, 100]);
  assert.deepEqual(handlePoint(box, [1, 1]), [300, 200]);
  assert.equal(insideBox(box, { x: 150, y: 150 }), true);
  assert.equal(insideBox(box, { x: 50, y: 150 }), false);
  // 45도 돌린 네모
  const turned = [[0, -10], [10, 0], [0, 10], [-10, 0]];
  assert.equal(insideBox(turned, { x: 0, y: 0 }), true);
  assert.equal(insideBox(turned, { x: 9, y: 9 }), false);
});

test("회전 손잡이는 위쪽 가운데에서 바깥으로 뻗는다", () => {
  const box = [[100, 100], [300, 100], [300, 200], [100, 200]];
  assert.deepEqual(rotateHandle(box, 2), [200, 100 - ROTATE_ARM * 2]);
  // 상하로 뒤집힌 네모는 "위쪽" 변이 화면 아래에 있다.
  const flipped = [[100, 200], [300, 200], [300, 100], [100, 100]];
  assert.deepEqual(rotateHandle(flipped, 1), [200, 200 + ROTATE_ARM]);
  assert.equal(rotateHandle([[0, 0], [0, 0], [0, 0], [0, 0]], 1), null);
});

test("끌어다 놓은 뒤의 자리", () => {
  // 0 번째를 3 번째의 뒤로: 하나가 빠지므로 3 번째 자리에 들어간다.
  assert.equal(dropIndex(0, 3, true), 3);
  assert.equal(dropIndex(0, 3, false), 2);
  assert.equal(dropIndex(3, 0, false), 0);
  assert.equal(dropIndex(3, 0, true), 1);
  assert.equal(dropIndex(2, 2, false), 2);
  assert.equal(dropIndex(2, 2, true), 2);
});

test("Shift 로 범위 고르기", () => {
  const order = [5, 9, 2, 7, 1];
  assert.deepEqual(rangeBetween(order, 9, 7), [9, 2, 7]);
  assert.deepEqual(rangeBetween(order, 7, 9), [9, 2, 7]);
  assert.deepEqual(rangeBetween(order, 100, 2), [2]);
  assert.deepEqual(rangeBetween(order, 2, 100), []);
});

test("색 표시", () => {
  assert.equal(markColor(0, ""), "");
  assert.equal(markColor(2, ""), "#ff4444");
  assert.equal(markColor(9, ""), "#ffffff");
  assert.equal(markColor(1, "#ff112233"), "#112233");
  assert.equal(markColor(1, "엉뚱한 값"), "");
});
