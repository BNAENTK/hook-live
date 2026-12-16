// 미리보기 안에서 소스를 직접 고르고, 옮기고, 크기를 바꾸고, 자른다.
// 미리보기 그림은 libobs 가 자식 창에 그리지만 마우스는 그 창을 지나 이 요소로 온다.
// 좌표는 방송 화면(캔버스) 화소 단위로 바꿔 엔진에 넘긴다. 선택 테두리도 엔진이 그린다.
import { $, invoke } from "./api.js";

const preview = $("preview");

// 손잡이 여덟 개. 네모 안에서의 자리(0, 0.5, 1)다.
const HANDLES = [
  [0, 0], [0.5, 0], [1, 0],
  [0, 0.5], [1, 0.5],
  [0, 1], [0.5, 1], [1, 1],
];
const GRAB = 9; // 손잡이를 잡을 수 있는 거리(화면 화소)

let hooks = {
  canvas: () => ({ width: 1920, height: 1080 }),
  onSelect: () => {},
  onCommit: () => {},
  onOpen: () => {},
  onRemove: () => {},
  onError: () => {},
};

let box = null; // 고른 항목의 네모 { id, corners, locked }
let drag = null; // { mode, hx, hy, sent: {x, y} }
let pointer = null; // 마지막 마우스 자리(캔버스 좌표)와 조합 키
let busy = false;
let dirty = false;
let ending = false;

export function initEdit(given) {
  hooks = { ...hooks, ...given };
}

/** 바깥(목록, 단추)에서 고른 것이 바뀌었을 때 네모를 맞춘다. */
export function setBox(next) {
  box = next ?? null;
}

export function selectedId() {
  return box?.id ?? 0;
}

export function isDragging() {
  return drag !== null;
}

/** 엔진에서 네모를 다시 읽는다(소스 크기가 바뀌었을 수 있다). */
export async function refreshBox() {
  if (!box || drag) return;
  try {
    box = await invoke("item_box", { id: box.id });
  } catch {
    box = null;
  }
}

function scale() {
  const rect = preview.getBoundingClientRect();
  const canvas = hooks.canvas();
  return { rect, kx: canvas.width / rect.width, ky: canvas.height / rect.height };
}

function toCanvas(e) {
  const { rect, kx, ky } = scale();
  return { x: (e.clientX - rect.left) * kx, y: (e.clientY - rect.top) * ky };
}

function lerp(a, b, t) {
  return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
}

function handlePoint([hx, hy]) {
  const [tl, tr, br, bl] = box.corners;
  return lerp(lerp(tl, tr, hx), lerp(bl, br, hx), hy);
}

function handleAt(p) {
  if (!box || box.locked) return null;
  const reach = GRAB * scale().kx;
  return HANDLES.find((h) => {
    const [x, y] = handlePoint(h);
    return Math.hypot(p.x - x, p.y - y) <= reach;
  }) ?? null;
}

function inside(p) {
  if (!box) return false;
  // 볼록 사각형 안인지: 네 변에 대해 같은 쪽에 있는지 본다.
  let sign = 0;
  for (let i = 0; i < 4; i++) {
    const [ax, ay] = box.corners[i];
    const [bx, by] = box.corners[(i + 1) % 4];
    const cross = (bx - ax) * (p.y - ay) - (by - ay) * (p.x - ax);
    if (cross !== 0) {
      if (sign !== 0 && Math.sign(cross) !== sign) return false;
      sign = Math.sign(cross);
    }
  }
  return true;
}

function cursorFor(p) {
  const h = handleAt(p);
  if (h) {
    const [hx, hy] = h;
    if (hx === 0.5) return "ns-resize";
    if (hy === 0.5) return "ew-resize";
    return hx === hy ? "nwse-resize" : "nesw-resize";
  }
  return inside(p) && !box.locked ? "move" : "default";
}

// 끄는 동안 명령을 한 번에 하나씩만 보낸다. 밀린 움직임은 마지막 자리 하나로 합친다.
function pump() {
  if (busy || !drag) return;
  if (!dirty) {
    if (ending) finish();
    return;
  }
  dirty = false;
  const id = box.id;
  let call;
  if (drag.mode === "move") {
    const dx = pointer.x - drag.sent.x;
    const dy = pointer.y - drag.sent.y;
    drag.sent = { x: pointer.x, y: pointer.y };
    if (dx === 0 && dy === 0) return pump();
    call = invoke("item_move", { id, dx, dy });
  } else if (drag.mode === "crop") {
    call = invoke("item_crop", { id, hx: drag.hx, hy: drag.hy, px: pointer.x, py: pointer.y });
  } else {
    call = invoke("item_resize", { id, hx: drag.hx, hy: drag.hy, px: pointer.x, py: pointer.y, free: pointer.shift });
  }
  busy = true;
  call
    .then((next) => {
      box = next;
    })
    .catch((e) => hooks.onError(String(e)))
    .finally(() => {
      busy = false;
      pump();
    });
}

function finish() {
  const moved = drag?.moved;
  drag = null;
  ending = false;
  if (moved) hooks.onCommit();
}

preview.addEventListener("mousedown", async (e) => {
  if (e.button !== 0 || drag) return;
  preview.focus();
  const p = toCanvas(e);
  pointer = { ...p, shift: e.shiftKey };

  const h = handleAt(p);
  if (h) {
    // Alt 를 누르고 끌면 크기 대신 가장자리를 자른다.
    drag = { mode: e.altKey ? "crop" : "resize", hx: h[0], hy: h[1], sent: p, moved: false };
    e.preventDefault();
    return;
  }
  try {
    const picked = await invoke("preview_pick", { x: p.x, y: p.y });
    const changed = (picked?.id ?? 0) !== (box?.id ?? 0);
    box = picked;
    if (changed) hooks.onSelect(box?.id ?? 0);
    if (box && !box.locked && e.buttons === 1) {
      drag = { mode: "move", sent: p, moved: false };
    }
  } catch (err) {
    hooks.onError(String(err));
  }
});

window.addEventListener("mousemove", (e) => {
  const p = toCanvas(e);
  if (!drag) {
    if (e.target === preview) preview.style.cursor = cursorFor(p);
    return;
  }
  pointer = { ...p, shift: e.shiftKey };
  drag.moved = true;
  dirty = true;
  pump();
});

window.addEventListener("mouseup", () => {
  if (!drag) return;
  ending = true;
  pump();
});

preview.addEventListener("dblclick", () => {
  if (box) hooks.onOpen(box.id);
});

preview.addEventListener("keydown", async (e) => {
  if (!box || drag) return;
  const step = e.shiftKey ? 10 : 1;
  const moves = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
  if (moves[e.key]) {
    e.preventDefault();
    if (box.locked) return;
    try {
      box = await invoke("item_move", { id: box.id, dx: moves[e.key][0], dy: moves[e.key][1] });
      commitSoon();
    } catch (err) {
      hooks.onError(String(err));
    }
  } else if (e.key === "Delete") {
    e.preventDefault();
    hooks.onRemove(box.id);
  } else if (e.key === "Escape") {
    box = null;
    await invoke("item_select", { id: 0 });
    hooks.onSelect(0);
  }
});

// 화살표로 여러 번 옮길 때 저장은 멈춘 뒤 한 번만 한다.
let commitTimer = 0;
function commitSoon() {
  clearTimeout(commitTimer);
  commitTimer = setTimeout(() => hooks.onCommit(), 500);
}
