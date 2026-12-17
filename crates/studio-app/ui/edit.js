// 미리보기 안에서 소스를 직접 고르고, 옮기고, 크기를 바꾸고, 돌리고, 자른다.
// 미리보기 그림은 libobs 가 자식 창에 그리지만 마우스는 그 창을 지나 이 요소로 온다.
// 좌표는 방송 화면(캔버스) 화소 단위로 바꿔 엔진에 넘긴다. 선택 테두리·손잡이·맞춤선도 엔진이 그린다.
//
// 고르는 법은 OBS 와 같다: 누르면 하나, Ctrl·Shift 를 누른 채 누르면 더하거나 빼고,
// 빈 곳에서 끌면 네모에 걸친 것을 모두 고른다. 여럿을 골랐으면 함께 움직인다.
import { $, invoke } from "./api.js";
import { handlePoint, insideBox, rotateHandle } from "./editmath.js";
import { editPrefs, isPanning, snapOpts, toCanvas, unit, wantsPan } from "./view.js";

const preview = $("preview");

// 손잡이 여덟 개. 네모 안에서의 자리(0, 0.5, 1)다.
const HANDLES = [
  [0, 0], [0.5, 0], [1, 0],
  [0, 0.5], [1, 0.5],
  [0, 1], [0.5, 1], [1, 1],
];
const GRAB = 9; // 손잡이를 잡을 수 있는 거리(화면 화소)
const SLOP = 3; // 이만큼 움직이기 전에는 끌기가 아니라 누르기로 본다(화면 화소)

let hooks = {
  onSelect: () => {},
  onCommit: () => {},
  onSnapshot: () => {},
  onOpen: () => {},
  onRemove: () => {},
  onError: () => {},
};

// 고른 것: 대표(손잡이가 붙는 것)의 id, 고른 것 전부의 id, 그 네모들 { id, corners, locked }.
let sel = { primary: 0, ids: [], boxes: [] };
let press = null; // 눌렀지만 아직 누르기인지 끌기인지 모르는 상태
let drag = null; // 끄는 중: { mode: move | band | resize | crop | rotate, ... }
let pointer = null; // 마지막 마우스 자리(캔버스 좌표)와 조합 키
let busy = false;
let dirty = false;
let ending = false;

export function initEdit(given) {
  hooks = { ...hooks, ...given };
}

function primaryBox() {
  return sel.boxes.find((b) => b.id === sel.primary) ?? null;
}

function same(a, b) {
  return a.length === b.length && a.every((v, i) => v === b[i]);
}

/** 엔진이 돌려준 고른 것 묶음(PickDto)을 받아들인다. 고른 것이 달라졌으면 바깥에 알린다. */
function accept(dto, quiet = false) {
  const changed = dto.primary !== sel.primary || !same(dto.ids, sel.ids);
  sel = { primary: dto.primary, ids: dto.ids, boxes: dto.boxes };
  if (changed && !quiet) hooks.onSelect(sel.primary, sel.ids);
}

/** 바깥(목록, 단추)에서 고른 것이 바뀌었을 때 네모를 맞춘다. 네모 하나나 null 을 받는다. */
export function setBox(next) {
  sel = next ? { primary: next.id, ids: [next.id], boxes: [next] } : { primary: 0, ids: [], boxes: [] };
}

/** 바깥에서 여럿을 골랐을 때(PickDto). */
export function setPick(dto) {
  accept(dto, true);
}

export function selectedId() {
  return sel.primary;
}

export function selectedIds() {
  return sel.ids;
}

export function isDragging() {
  return drag !== null || press !== null;
}

/** 엔진에서 네모를 다시 읽는다(소스 크기가 바뀌었거나 다른 곳에서 고른 것이 바뀌었을 수 있다). */
export async function refreshBox() {
  if (drag || press) return;
  try {
    const dto = await invoke("selection_boxes");
    if (!drag && !press) accept(dto, true);
  } catch {
    sel = { primary: 0, ids: [], boxes: [] };
  }
}

function near(point, p, reach) {
  return !!point && Math.hypot(p.x - point[0], p.y - point[1]) <= reach;
}

function handleAt(p) {
  const box = primaryBox();
  if (!box || box.locked) return null;
  const reach = GRAB * unit();
  return HANDLES.find((h) => near(handlePoint(box.corners, h), p, reach)) ?? null;
}

function rotateAt(p) {
  const box = primaryBox();
  if (!box || box.locked) return false;
  const k = unit();
  return near(rotateHandle(box.corners, k), p, GRAB * k);
}

function cursorFor(p) {
  if (editPrefs().preview_locked) return "default";
  if (rotateAt(p)) return "crosshair";
  const h = handleAt(p);
  if (h) {
    const [hx, hy] = h;
    if (hx === 0.5) return "ns-resize";
    if (hy === 0.5) return "ew-resize";
    return hx === hy ? "nwse-resize" : "nesw-resize";
  }
  return sel.boxes.some((b) => !b.locked && insideBox(b.corners, p)) ? "move" : "default";
}

// 마우스 아래에 있는 항목의 테두리(엔진이 그린다). 한 번에 하나씩만 묻고, 밀린 것은 마지막 자리만 묻는다.
let hovered = 0;
let hoverBusy = false;
let hoverNext; // undefined: 밀린 것 없음 · null: 지우기 · { x, y }: 그 자리
function hoverAt(p) {
  hoverNext = p;
  if (hoverBusy) return;
  const next = hoverNext;
  hoverNext = undefined;
  if (next === null && !hovered) return;
  hoverBusy = true;
  (next ? invoke("preview_hover", { x: next.x, y: next.y }) : invoke("preview_hover_item", { id: 0 }).then(() => 0))
    .then((id) => {
      hovered = id;
    })
    .catch(() => {})
    .finally(() => {
      hoverBusy = false;
      if (hoverNext !== undefined) hoverAt(hoverNext);
    });
}

// 끄는 동안 명령을 한 번에 하나씩만 보낸다. 밀린 움직임은 마지막 자리 하나로 합친다.
function pump() {
  if (busy || !drag || drag.ready === false) return;
  if (!dirty) {
    if (ending) finish();
    return;
  }
  dirty = false;
  const id = sel.primary;
  const mode = drag.mode;
  let call;
  if (mode === "move") {
    // 끌기 시작한 자리에서 마우스가 움직인 만큼을 보낸다. 엔진이 고른 것 전체를 감싸는 네모를
    // 화면 가장자리·가운데·다른 소스에 붙이고 맞춤선을 그린다. Ctrl 을 누르면 붙지 않는다.
    call = invoke("drag_move", { dx: pointer.x - drag.start.x, dy: pointer.y - drag.start.y, snap: snapOpts(pointer.ctrl) });
  } else if (mode === "band") {
    call = invoke("preview_band", { x0: drag.start.x, y0: drag.start.y, x1: pointer.x, y1: pointer.y, base: drag.base });
  } else if (mode === "rotate") {
    call = invoke("rotate_to", { id, px: pointer.x, py: pointer.y, shift: pointer.shift, ctrl: pointer.ctrl });
  } else if (mode === "crop") {
    call = invoke("item_crop", { id, hx: drag.hx, hy: drag.hy, px: pointer.x, py: pointer.y });
  } else {
    call = invoke("item_resize_snap", { id, hx: drag.hx, hy: drag.hy, px: pointer.x, py: pointer.y, shift: pointer.shift, snap: snapOpts(pointer.ctrl) });
  }
  busy = true;
  call
    .then((next) => {
      if (mode === "move") accept(next, true);
      else if (mode === "band") accept(next);
      else sel = { ...sel, boxes: sel.boxes.map((b) => (b.id === next.id ? next : b)) };
    })
    .catch((e) => hooks.onError(String(e)))
    .finally(() => {
      busy = false;
      pump();
    });
}

function finish() {
  const done = drag;
  drag = null;
  ending = false;
  if (!done) return;
  // 옮기기·돌리기는 엔진이 끌기를 끝내며 저장하고, 고르기 네모는 지우기만 한다.
  const end = done.mode === "move" || done.mode === "rotate" ? "drag_end" : done.mode === "band" ? "preview_band_end" : null;
  if (!end) {
    if (done.moved) hooks.onCommit();
    return;
  }
  invoke(end)
    .then((snap) => hooks.onSnapshot(snap))
    .catch((e) => hooks.onError(String(e)));
}

/** 누른 것이 끌기로 바뀌었다. 무엇을 눌렀는지에 따라 옮기기나 네모로 고르기를 시작한다. */
function beginDrag(pr) {
  if (pr.hit === 0) {
    drag = { mode: "band", start: pr.p, base: pr.mod ? [...sel.ids] : [], moved: true };
    dirty = true;
    pump();
    return;
  }
  const mine = { mode: "move", start: pr.p, ready: false, moved: true };
  drag = mine;
  (async () => {
    // Ctrl·Shift 를 누른 채 아직 고르지 않은 것을 끌면, 그것을 더한 뒤 함께 옮긴다.
    if (pr.mod && !sel.ids.includes(pr.hit)) {
      accept(await invoke("preview_pick_multi", { x: pr.p.x, y: pr.p.y, mode: "toggle" }));
    }
    const ids = sel.boxes.filter((b) => !b.locked).map((b) => b.id);
    if (!ids.length) throw null;
    await invoke("drag_begin", { ids });
    mine.ready = true;
    dirty = true;
    pump();
  })().catch((e) => {
    if (drag === mine) {
      drag = null;
      ending = false;
    }
    if (e) hooks.onError(String(e));
  });
}

/** 움직이지 않고 뗐다: 누르기. */
function click(pr) {
  // Ctrl·Shift 는 더하거나 빼고, 그냥 누르면 여럿을 골라 두었더라도 누른 것 하나만 남긴다.
  const mode = pr.mod ? "toggle" : sel.ids.length > 1 ? "replace" : null;
  if (!mode) return;
  invoke("preview_pick_multi", { x: pr.p.x, y: pr.p.y, mode })
    .then((dto) => accept(dto))
    .catch((e) => hooks.onError(String(e)));
}

function settle() {
  const pr = press;
  if (!pr?.ready) return;
  if (pr.moved && !pr.up) {
    press = null;
    beginDrag(pr);
  } else if (pr.up) {
    press = null;
    click(pr);
  }
}

preview.addEventListener("mousedown", async (e) => {
  if (e.button !== 0 || drag || press || wantsPan(e) || isPanning()) return;
  preview.focus();
  if (editPrefs().preview_locked) return;
  const p = toCanvas(e);
  pointer = { ...p, shift: e.shiftKey, ctrl: e.ctrlKey };
  hoverAt(null);

  if (rotateAt(p)) {
    const mine = { mode: "rotate", ready: false, moved: false };
    drag = mine;
    e.preventDefault();
    invoke("rotate_begin", { id: sel.primary })
      .then(() => {
        mine.ready = true;
        pump();
      })
      .catch((err) => {
        if (drag === mine) drag = null;
        ending = false;
        hooks.onError(String(err));
      });
    return;
  }
  const h = handleAt(p);
  if (h) {
    // Alt 를 누르고 끌면 크기 대신 가장자리를 자른다.
    drag = { mode: e.altKey ? "crop" : "resize", hx: h[0], hy: h[1], moved: false };
    e.preventDefault();
    return;
  }

  const mod = e.ctrlKey || e.shiftKey;
  const mine = { p, cx: e.clientX, cy: e.clientY, mod, hit: 0, ready: false, moved: false, up: false };
  press = mine;
  try {
    // 조합 키 없이 누르면 바로 고른다(이미 고른 것을 눌렀으면 여럿을 그대로 둔다).
    // 조합 키가 있으면 무엇이 있는지만 보고, 뗄 때 더하거나 뺀다.
    const dto = await invoke("preview_pick_multi", { x: p.x, y: p.y, mode: mod ? "probe" : "keep" });
    if (press !== mine) return;
    if (!mod) accept(dto);
    mine.hit = dto.hit;
    mine.ready = true;
    settle();
  } catch (err) {
    if (press === mine) press = null;
    hooks.onError(String(err));
  }
});

window.addEventListener("mousemove", (e) => {
  if (isPanning()) return;
  if (press) {
    if (Math.hypot(e.clientX - press.cx, e.clientY - press.cy) > SLOP) {
      pointer = { ...toCanvas(e), shift: e.shiftKey, ctrl: e.ctrlKey };
      press.moved = true;
      settle();
    }
    return;
  }
  if (!drag) {
    if (e.target === preview) {
      const p = toCanvas(e);
      preview.style.cursor = cursorFor(p);
      hoverAt(editPrefs().preview_locked ? null : p);
    } else if (!e.target?.closest?.("#items")) {
      // 소스 목록 위에서는 목록이 스스로 그 줄의 테두리를 보여 준다(lists.js).
      hoverAt(null);
    }
    return;
  }
  pointer = { ...toCanvas(e), shift: e.shiftKey, ctrl: e.ctrlKey };
  drag.moved = true;
  dirty = true;
  pump();
});

window.addEventListener("mouseup", () => {
  if (press) {
    press.up = true;
    settle();
    return;
  }
  if (!drag) return;
  ending = true;
  pump();
});

preview.addEventListener("dblclick", () => {
  if (sel.primary && !editPrefs().preview_locked) hooks.onOpen(sel.primary);
});

preview.addEventListener("keydown", async (e) => {
  if (drag || press) return;
  // 전체 고르기는 고른 것이 없어도 된다.
  if ((e.ctrlKey || e.metaKey) && e.code === "KeyA") {
    e.preventDefault();
    hooks.onSelectAll?.();
    return;
  }
  if (!sel.primary) return;
  const step = e.shiftKey ? 10 : 1;
  const moves = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
  // Ctrl+위·아래는 순서 바꾸기다(editing.js). 밀기는 Ctrl 없이만 한다.
  if (moves[e.key] && !e.ctrlKey && !e.metaKey) {
    e.preventDefault();
    const ids = sel.boxes.filter((b) => !b.locked).map((b) => b.id);
    if (!ids.length) return;
    try {
      accept(await invoke("items_nudge", { ids, dx: moves[e.key][0], dy: moves[e.key][1] }), true);
      commitSoon();
    } catch (err) {
      hooks.onError(String(err));
    }
  } else if (e.key === "Delete") {
    e.preventDefault();
    hooks.onRemove([...sel.ids]);
  } else if (e.key === "Escape") {
    try {
      accept(await invoke("items_select", { ids: [], primary: 0 }));
    } catch (err) {
      hooks.onError(String(err));
    }
  }
});

// 화살표로 여러 번 옮길 때 저장은 멈춘 뒤 한 번만 한다.
let commitTimer = 0;
function commitSoon() {
  clearTimeout(commitTimer);
  commitTimer = setTimeout(() => hooks.onCommit(), 500);
}
