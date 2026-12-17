// 미리보기를 확대하고, 밀고, 잠그는 일과 붙기(스냅) 설정을 맡는다.
// 확대해 두면 미리보기 요소가 둘레의 자리를 꽉 채우고, 엔진이 그 안에서 캔버스를 배율대로 그린다.
// 누른 자리를 캔버스 좌표로 바꾸는 식(editmath.js 의 viewOf)은 엔진과 같다.
import { $, el, invoke } from "./api.js";
import { clampZoom, toCanvasPoint, viewOf, zoomAbout } from "./editmath.js";

const preview = $("preview");
const wrap = preview.parentElement;

let spec = { fixed: false, zoom: 1, sx: 0, sy: 0 };
// 설정 파일에서 읽기 전까지 쓰는 값. settings.rs 의 EditPrefs 기본값과 같다.
let prefs = { snap: true, snap_distance: 10, snap_screen: true, snap_sources: true, snap_center: false, spacing: true, preview_locked: false };
let hooks = {
  canvas: () => ({ width: 1920, height: 1080 }),
  refit: () => {},
  onError: () => {},
};
let tools = null; // { label, lock }
let spaceHeld = false;
let pan = null; // { x, y, sx, sy }

const dpr = () => window.devicePixelRatio || 1;

function winOf(node) {
  const rect = node.getBoundingClientRect();
  const k = dpr();
  return { rect, win: { width: Math.max(1, Math.round(rect.width * k)), height: Math.max(1, Math.round(rect.height * k)) } };
}

/** 지금 미리보기에서 캔버스가 놓인 자리. `view` 는 실제 화소 단위다. */
export function geometry() {
  const { rect, win } = winOf(preview);
  return { rect, win, view: viewOf(win, hooks.canvas(), spec) };
}

/** 마우스 자리를 캔버스 좌표로. */
export function toCanvas(e) {
  const { rect, view } = geometry();
  const k = dpr();
  return toCanvasPoint(view, (e.clientX - rect.left) * k, (e.clientY - rect.top) * k);
}

/** 화면의 1px 이 캔버스에서 얼마만 한 길이인지. 손잡이를 잡는 거리를 정할 때 쓴다. */
export function unit() {
  return dpr() / geometry().view.scale;
}

export function isViewFixed() {
  return spec.fixed;
}

/** 지금 보기 상태(창에 맞춤인지, 배율, 민 거리). 오른쪽 단추 차림표의 "미리보기 크기 조절"이 본다. */
export function viewState() {
  return { ...spec };
}

/** 확대해 두었을 때 미리보기가 차지할 크기(둘레 자리 전부). 창에 맞춤이면 null. */
export function fillSize() {
  if (!spec.fixed) return null;
  const rect = wrap.getBoundingClientRect();
  return rect.width > 1 && rect.height > 1 ? { width: rect.width, height: rect.height } : null;
}

export function editPrefs() {
  return prefs;
}

/** 끌 때 엔진에 넘길 붙기 설정. 꺼 두었거나 `off`(Ctrl 누름)면 null. */
export function snapOpts(off = false) {
  if (off || !prefs.snap) return null;
  return {
    distance: prefs.snap_distance * unit(),
    screen: prefs.snap_screen,
    sources: prefs.snap_sources,
    center: prefs.snap_center,
  };
}

export async function saveEditPrefs(patch) {
  try {
    prefs = await invoke("edit_prefs_set", { prefs: { ...prefs, ...patch } });
  } catch (e) {
    hooks.onError(String(e));
  }
  syncTools();
  return prefs;
}

/** 미리보기를 밀려고 누른 것인지(스페이스를 누른 채이거나 가운데 단추). */
export function wantsPan(e) {
  return spec.fixed && (spaceHeld || e.button === 1);
}

export function isPanning() {
  return pan !== null;
}

// 캔버스가 창 밖으로 완전히 나가 버리지 않게 민 거리를 잡아 둔다.
function clampScroll(next) {
  if (!next.fixed) return { fixed: false, zoom: next.zoom, sx: 0, sy: 0 };
  const { win } = winOf(wrap);
  const canvas = hooks.canvas();
  const zoom = clampZoom(next.zoom);
  const keep = 40 * dpr();
  const limit = (size, content) => Math.max(0, (size + content) / 2 - keep);
  const lx = limit(win.width, canvas.width * zoom);
  const ly = limit(win.height, canvas.height * zoom);
  return {
    fixed: true,
    zoom,
    sx: Math.min(lx, Math.max(-lx, next.sx || 0)),
    sy: Math.min(ly, Math.max(-ly, next.sy || 0)),
  };
}

function setSpec(next) {
  spec = clampScroll(next);
  // 미리보기 요소의 크기를 먼저 맞추고(창에 맞춤 ↔ 꽉 채움) 엔진에 보기 상태를 알린다.
  hooks.refit();
  invoke("view_set", { spec }).catch((e) => hooks.onError(String(e)));
  syncTools();
}

function syncTools() {
  if (!tools) return;
  const { win } = winOf(wrap);
  const scale = viewOf(win, hooks.canvas(), spec).scale;
  tools.label.textContent = `${Math.round(scale * 100)}%`;
  tools.fit.setAttribute("aria-pressed", String(!spec.fixed));
  tools.lock.setAttribute("aria-pressed", String(prefs.preview_locked));
  preview.classList.toggle("is-locked", prefs.preview_locked);
}

/** 둘레 자리의 점 `point`(실제 화소) 아래를 그대로 두고 확대·축소한다. 점이 없으면 가운데가 기준이다. */
function zoomBy(factor, point = null) {
  const { win } = winOf(wrap);
  setSpec(zoomAbout(win, hooks.canvas(), spec, point ?? { x: win.width / 2, y: win.height / 2 }, factor));
}

/** 창에 맞춤으로 되돌린다. */
export function viewFit() {
  setSpec({ fixed: false, zoom: 1, sx: 0, sy: 0 });
}

/** 캔버스 화소 하나를 화면 화소 하나로(100%). */
export function viewActual() {
  setSpec({ fixed: true, zoom: 1, sx: 0, sy: 0 });
}

/** 송출·녹화에 나가는 크기 그대로. */
export async function viewOutput() {
  try {
    const info = await invoke("view_info");
    setSpec({ fixed: true, zoom: info.output[0] / Math.max(1, info.base[0]), sx: 0, sy: 0 });
  } catch (e) {
    hooks.onError(String(e));
  }
}

export const viewZoomIn = () => zoomBy(1.25);
export const viewZoomOut = () => zoomBy(1 / 1.25);

function typing(target) {
  return target instanceof HTMLElement && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName));
}

function buildTools() {
  // 방송 화면 칸은 늘 어두운 바탕이라, 그 칸의 단추 모양(.mode)을 쓴다.
  const button = (text, title, run, label = title) =>
    el("button", { class: "mode", type: "button", text, title, "aria-label": label, onclick: run });
  const label = el("span", { class: "view-zoom", title: "지금 배율(화면 화소 기준)", "aria-live": "off" });
  const fit = button("맞춤", "미리보기를 창에 맞추기", viewFit);
  const lock = button("잠금", "미리보기 잠금: 켜 두면 미리보기에서 소스를 잡아 옮기거나 고를 수 없습니다", () => saveEditPrefs({ preview_locked: !prefs.preview_locked }), "미리보기 잠금");
  const box = el("div", { class: "view-tools", role: "group", "aria-label": "미리보기 보기 방식" },
    button("－", "축소 (Ctrl + 휠)", viewZoomOut),
    label,
    button("＋", "확대 (Ctrl + 휠)", viewZoomIn),
    fit,
    button("100%", "캔버스 크기 그대로 보기 (확대한 뒤에는 휠이나 스페이스 + 끌기로 밉니다)", viewActual),
    button("출력", "송출·녹화에 나가는 크기로 보기", viewOutput),
    lock,
  );
  tools = { label, fit, lock };
  $("edit-name").parentElement.append(box);
}

// 설정 화면 '일반'의 "소스 붙이기" 칸. 고르는 대로 바로 저장한다.
function buildPrefs() {
  const slot = $("edit-prefs-slot");
  if (!slot) return;
  const check = (key, text) => {
    const input = el("input", { type: "checkbox", checked: !!prefs[key], onchange: () => saveEditPrefs({ [key]: input.checked }).then(sync) });
    return { input, node: el("label", { class: "check" }, input, text) };
  };
  const snap = check("snap", "소스를 끌 때 가장자리에 붙이기");
  const screen = check("snap_screen", "화면 가장자리에 붙이기");
  const sources = check("snap_sources", "다른 소스의 가장자리에 붙이기");
  const center = check("snap_center", "화면의 가로·세로 가운데에 붙이기");
  const spacing = check("spacing", "고른 소스와 화면 가장자리 사이의 거리 보이기");
  const distance = el("input", {
    type: "number", min: 1, max: 100, step: 0.5, value: prefs.snap_distance,
    onchange: () => saveEditPrefs({ snap_distance: Number(distance.value) || 10 }).then(sync),
  });
  function sync() {
    snap.input.checked = prefs.snap;
    screen.input.checked = prefs.snap_screen;
    sources.input.checked = prefs.snap_sources;
    center.input.checked = prefs.snap_center;
    spacing.input.checked = prefs.spacing;
    distance.value = prefs.snap_distance;
    for (const node of [screen.input, sources.input, center.input, distance]) node.disabled = !prefs.snap;
  }
  slot.replaceChildren(
    snap.node,
    el("label", { class: "field" }, el("span", { text: "붙는 거리 (화면 화소)" }), distance),
    screen.node, sources.node, center.node,
    el("p", { class: "hint row-gap", text: "끄는 동안 Ctrl 을 누르고 있으면 잠깐 붙지 않습니다. 크기를 바꿀 때도 같은 설정으로 붙습니다." }),
    spacing.node,
  );
  sync();
}

export async function initView(given) {
  hooks = { ...hooks, ...given };
  buildTools();
  try {
    prefs = await invoke("edit_prefs_get");
  } catch (e) {
    hooks.onError(String(e));
  }
  syncTools();
  buildPrefs();
}

/** 창 크기나 캔버스가 바뀌었을 때 배율 표시를 맞춘다. */
export function viewChanged() {
  if (spec.fixed) {
    const fixed = clampScroll(spec);
    if (fixed.sx !== spec.sx || fixed.sy !== spec.sy) {
      spec = fixed;
      invoke("view_set", { spec }).catch(() => {});
    }
  }
  syncTools();
}

// Ctrl + 휠은 마우스 자리를 기준으로 확대하고, 확대해 둔 상태의 휠은 민다(Shift 는 가로로).
preview.addEventListener("wheel", (e) => {
  if (e.ctrlKey) {
    e.preventDefault();
    const { rect } = winOf(wrap);
    const k = dpr();
    zoomBy(e.deltaY < 0 ? 1.1 : 1 / 1.1, { x: (e.clientX - rect.left) * k, y: (e.clientY - rect.top) * k });
    return;
  }
  if (!spec.fixed) return;
  e.preventDefault();
  const step = (e.deltaMode === 1 ? 40 : 1) * dpr();
  const dx = (e.shiftKey ? e.deltaY : e.deltaX) * step;
  const dy = (e.shiftKey ? 0 : e.deltaY) * step;
  setSpec({ ...spec, sx: spec.sx - dx, sy: spec.sy - dy });
}, { passive: false });

window.addEventListener("keydown", (e) => {
  if (e.code !== "Space" || typing(e.target)) return;
  if (document.activeElement === preview || e.target === document.body) {
    if (spec.fixed) {
      spaceHeld = true;
      preview.classList.add("is-pan");
      e.preventDefault();
    }
  }
});
window.addEventListener("keyup", (e) => {
  if (e.code !== "Space") return;
  spaceHeld = false;
  if (!pan) preview.classList.remove("is-pan");
});
window.addEventListener("blur", () => {
  spaceHeld = false;
  pan = null;
  preview.classList.remove("is-pan");
});

// edit.js 보다 먼저 받아서(capture), 밀려고 누른 것이면 소스를 고르지 않게 한다.
preview.addEventListener("mousedown", (e) => {
  if (!wantsPan(e) || (e.button !== 0 && e.button !== 1)) return;
  pan = { x: e.clientX, y: e.clientY, sx: spec.sx, sy: spec.sy };
  preview.classList.add("is-pan");
  e.preventDefault();
  e.stopImmediatePropagation();
}, true);
window.addEventListener("mousemove", (e) => {
  if (!pan) return;
  const k = dpr();
  setSpec({ ...spec, sx: pan.sx + (e.clientX - pan.x) * k, sy: pan.sy + (e.clientY - pan.y) * k });
});
window.addEventListener("mouseup", () => {
  if (!pan) return;
  pan = null;
  if (!spaceHeld) preview.classList.remove("is-pan");
});
