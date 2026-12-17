// 미리보기 편집에 쓰는 셈. 화면 요소를 건드리지 않아서 따로 시험할 수 있다(tests/editmath.test.mjs).
// 확대·이동 식은 엔진(studio-engine/src/geom.rs 의 view_of)과 같아야 한다. 다르면 누른 자리가 어긋난다.

export const ZOOM_MIN = 0.05;
export const ZOOM_MAX = 16;
/** 회전 손잡이가 네모 위쪽 가운데에서 떨어진 거리(실제 화소). 엔진의 ROTATE_ARM 과 같다. */
export const ROTATE_ARM = 26;

export function clampZoom(zoom) {
  if (!Number.isFinite(zoom) || zoom <= 0) return 1;
  return Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, zoom));
}

/**
 * 캔버스가 미리보기 창의 어디에 얼마나 크게 그려지는지.
 * `win`, `canvas`: { width, height }. `spec`: { fixed, zoom, sx, sy }. 단위는 창의 실제 화소다.
 */
export function viewOf(win, canvas, spec) {
  const fit = Math.min(win.width / canvas.width, win.height / canvas.height);
  const fixed = !!spec?.fixed && Number.isFinite(spec.zoom) && spec.zoom > 0;
  const scale = fixed ? clampZoom(spec.zoom) : fit;
  const sx = fixed && Number.isFinite(spec.sx) ? spec.sx : 0;
  const sy = fixed && Number.isFinite(spec.sy) ? spec.sy : 0;
  return {
    scale,
    x: (win.width - canvas.width * scale) / 2 + sx,
    y: (win.height - canvas.height * scale) / 2 + sy,
  };
}

/** 창 안의 점(실제 화소)을 캔버스 좌표로. */
export function toCanvasPoint(view, px, py) {
  return { x: (px - view.x) / view.scale, y: (py - view.y) / view.scale };
}

/** 창 안의 점 `point` 아래에 있는 캔버스 자리가 그대로 있도록 `factor` 배 확대한 보기 상태. */
export function zoomAbout(win, canvas, spec, point, factor) {
  const before = viewOf(win, canvas, spec);
  const at = toCanvasPoint(before, point.x, point.y);
  const zoom = clampZoom(before.scale * factor);
  return {
    fixed: true,
    zoom,
    sx: point.x - at.x * zoom - (win.width - canvas.width * zoom) / 2,
    sy: point.y - at.y * zoom - (win.height - canvas.height * zoom) / 2,
  };
}

function lerp(a, b, t) {
  return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
}

/** 네모(꼭짓점 넷: 왼쪽 위, 오른쪽 위, 오른쪽 아래, 왼쪽 아래) 안의 자리 (hx, hy)(0~1)의 캔버스 좌표. */
export function handlePoint(corners, [hx, hy]) {
  const [tl, tr, br, bl] = corners;
  return lerp(lerp(tl, tr, hx), lerp(bl, br, hx), hy);
}

/** 점이 네모 안에 있는지. 돌아간 네모도 된다(네 변에 대해 같은 쪽에 있는지 본다). */
export function insideBox(corners, p) {
  let sign = 0;
  for (let i = 0; i < 4; i++) {
    const [ax, ay] = corners[i];
    const [bx, by] = corners[(i + 1) % 4];
    const cross = (bx - ax) * (p.y - ay) - (by - ay) * (p.x - ax);
    if (cross !== 0) {
      if (sign !== 0 && Math.sign(cross) !== sign) return false;
      sign = Math.sign(cross);
    }
  }
  return true;
}

/** 회전 손잡이의 캔버스 좌표. `unit` 은 실제 화소 하나의 캔버스 길이(1 / 배율). 네모가 찌그러졌으면 null. */
export function rotateHandle(corners, unit) {
  const top = handlePoint(corners, [0.5, 0]);
  const centre = handlePoint(corners, [0.5, 0.5]);
  const [ux, uy] = [top[0] - centre[0], top[1] - centre[1]];
  const len = Math.hypot(ux, uy);
  if (len < 1e-3) return null;
  const reach = ROTATE_ARM * unit;
  return [top[0] + (ux / len) * reach, top[1] + (uy / len) * reach];
}

/**
 * 목록에서 `from` 번째 줄을 `to` 번째 줄의 앞(`after` 가 거짓)이나 뒤로 끌어다 놓았을 때,
 * 옮긴 뒤 그 줄이 있게 될 자리.
 */
export function dropIndex(from, to, after) {
  let target = after ? to + 1 : to;
  if (from < target) target -= 1;
  return Math.max(0, target);
}

/** Shift 로 범위를 고를 때: `order` 에서 `a` 와 `b` 사이(둘 포함)에 있는 것들. */
export function rangeBetween(order, a, b) {
  const i = order.indexOf(a);
  const j = order.indexOf(b);
  if (i < 0 || j < 0) return j >= 0 ? [b] : [];
  return order.slice(Math.min(i, j), Math.max(i, j) + 1);
}

/** OBS 의 소스 색 표시. 값 2~9 가 미리 정한 색 1~8 이다(0 없음, 1 직접 고른 색). */
export const COLOR_PRESETS = ["#ff4444", "#ffff44", "#44ff44", "#44ffff", "#4444ff", "#ff44ff", "#444444", "#ffffff"];
/** 위 색들의 이름. 오른쪽 단추 차림표의 "색 지정"에 보인다. */
export const COLOR_NAMES = ["빨강", "노랑", "초록", "청록", "파랑", "자홍", "짙은 회색", "흰색"];

/** 혼합 모드(엔진 이름, 보여 줄 이름). OBS 의 차림표와 같은 순서다. */
export const BLENDS = [
  ["normal", "보통"],
  ["additive", "더하기"],
  ["subtract", "빼기"],
  ["screen", "스크린"],
  ["multiply", "곱하기"],
  ["lighten", "밝게"],
  ["darken", "어둡게"],
];

/** 색 표시 값을 CSS 색으로. `color` 는 OBS 가 적는 `#aarrggbb`. 표시가 없으면 빈 글자. */
export function markColor(preset, color) {
  if (preset >= 2 && preset <= 9) return COLOR_PRESETS[preset - 2];
  if (preset === 1 && /^#[0-9a-f]{8}$/i.test(color ?? "")) return `#${color.slice(3)}`;
  if (preset === 1 && /^#[0-9a-f]{6}$/i.test(color ?? "")) return color;
  return "";
}
