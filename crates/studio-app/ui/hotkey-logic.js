// 단축키 화면의 계산만 모았다. 화면 요소나 엔진을 쓰지 않아 시험에서 그대로 부를 수 있다.
// 키 이름과 "혼자 눌러도 되는 키"의 규칙은 엔진 쪽(src/hotkeys.rs 의 vk, alone_ok)과 같아야 한다.

const NAMED = {
  Space: "Space", PageUp: "PageUp", PageDown: "PageDown", End: "End", Home: "Home", Insert: "Insert", Delete: "Delete",
  Enter: "Enter", NumpadEnter: "Enter", Backspace: "Backspace", Pause: "Pause", ScrollLock: "ScrollLock", PrintScreen: "PrintScreen",
  ArrowLeft: "Left", ArrowUp: "Up", ArrowRight: "Right", ArrowDown: "Down",
  NumpadMultiply: "NumMultiply", NumpadAdd: "NumAdd", NumpadSubtract: "NumSubtract", NumpadDecimal: "NumDecimal", NumpadDivide: "NumDivide",
  Semicolon: ";", Equal: "=", Comma: ",", Minus: "-", Period: ".", Slash: "/", Backquote: "`",
  BracketLeft: "[", Backslash: "\\", BracketRight: "]", Quote: "'",
};

/** 조합 키 없이 혼자 눌러도 단축키가 되는 키. 글자 키는 글을 칠 때마다 걸리므로 안 된다. */
function aloneOk(key) {
  return /^F\d{1,2}$/.test(key) || key.startsWith("Num") || ["Pause", "ScrollLock", "PrintScreen"].includes(key);
}

/**
 * 누른 키를 "Ctrl+Shift+F9" 꼴로 적는다. 조합 키만 누른 상태이거나 쓸 수 없는 키면 null.
 * `single` 이면 조합 키 없이 글자 하나만 눌러도 받는다(눌러서 말하기).
 */
export function comboOf(e, single = false) {
  let key = null;
  if (/^Key[A-Z]$/.test(e.code)) key = e.code.slice(3);
  else if (/^Digit\d$/.test(e.code)) key = e.code.slice(5);
  else if (/^Numpad\d$/.test(e.code)) key = `Num${e.code.slice(6)}`;
  else if (/^F([1-9]|1\d|2[0-4])$/.test(e.code)) key = e.code;
  else key = NAMED[e.code] ?? null;
  if (!key) return null;
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win"].filter(Boolean);
  if (!mods.length && !single && !aloneOk(key)) return null;
  return [...mods, key].join("+");
}

/** 조합 글자를 견줄 수 있게 고른다: 조합 키를 Ctrl, Alt, Shift, Win 순서로 놓는다. */
export function canonical(combo) {
  const parts = String(combo ?? "").split("+").map((p) => p.trim()).filter(Boolean);
  const key = parts.filter((p) => !["Ctrl", "Alt", "Shift", "Win"].includes(p)).pop();
  if (!key) return "";
  return [...["Ctrl", "Alt", "Shift", "Win"].filter((m) => parts.includes(m)), key].join("+");
}

/** 저장된 값(글자 하나이거나 목록)을 빈 것과 겹친 것을 뺀 목록으로 고른다. */
export function combosOf(value) {
  const list = Array.isArray(value) ? value : value ? [value] : [];
  const out = [];
  for (const combo of list.map((c) => String(c).trim()).filter(Boolean)) {
    if (!out.some((had) => canonical(had) === canonical(combo))) out.push(combo);
  }
  return out;
}

/**
 * 같은 키 조합이 걸린 동작들: { "Ctrl+F9": ["record_start", "record_stop"] }.
 * 둘 이상 걸린 조합만 나온다. 시작·중지 쌍처럼 일부러 겹친 것도 들어 있다.
 */
export function overlapsOf(binds) {
  const byCombo = new Map();
  for (const [action, combos] of Object.entries(binds ?? {})) {
    for (const combo of combosOf(combos)) {
      const key = canonical(combo);
      if (!key) continue;
      if (!byCombo.has(key)) byCombo.set(key, []);
      if (!byCombo.get(key).includes(action)) byCombo.get(key).push(action);
    }
  }
  return Object.fromEntries([...byCombo].filter(([, actions]) => actions.length > 1));
}

/** 켜고 끄는 한 식구. 식구끼리 같은 키를 주면 누를 때마다 번갈아 한다(OBS 와 같다). */
const FAMILIES = [
  ["stream_start", "stream_stop", "stream_force_stop"], ["record_start", "record_stop"], ["record_pause", "record_resume"],
  ["replay_start", "replay_stop"], ["camera_start", "camera_stop"], ["studio_on", "studio_off"], ["preview_on", "preview_off"],
  ["audio_mute", "audio_unmute"], ["item_show", "item_hide"], ["filter_on", "filter_off"], ["media_play", "media_pause"],
];

function splitAction(action) {
  const at = action.indexOf(":");
  return at < 0 ? [action, ""] : [action.slice(0, at), action.slice(at + 1)];
}

/** 두 동작이 같은 대상의 켜고 끄는 식구인지. 이런 겹침은 잘못이 아니라 토글이다. */
export function isPair(a, b) {
  const [headA, restA] = splitAction(a);
  const [headB, restB] = splitAction(b);
  if (restA !== restB || headA === headB) return false;
  return FAMILIES.some((family) => family.includes(headA) && family.includes(headB));
}

/** 한 조합에 걸린 동작들이 모두 서로 식구면 토글로 쓰는 것이다. */
export function isToggle(actions) {
  return actions.length > 1 && actions.every((a, i) => actions.every((b, j) => i === j || isPair(a, b)));
}

/**
 * 예전 판에서 저장한 이름을 지금 이름으로 옮긴다. 엔진이 옮기지 못한(대상 목록이 있어야 하는) 것들이다.
 * - `scene:<순번>`  → `scene:<그 자리 장면의 고유값>` (장면이 없으면 그대로 둔다)
 * - `mute:<고유값>` → `audio_mute:<고유값>` 과 `audio_unmute:<고유값>` (같은 키라 토글로 움직인다)
 * `sceneIds` 는 지금 장면들의 고유값(순서대로)이다.
 */
export function migrateSaved(saved, sceneIds = []) {
  const out = {};
  const put = (action, combos) => {
    out[action] = combosOf([...(out[action] ?? []), ...combos]);
  };
  for (const [action, value] of Object.entries(saved ?? {})) {
    const combos = combosOf(value);
    if (!combos.length) continue;
    const scene = /^scene[:_](\d{1,3})$/.exec(action);
    const mute = /^mute:(.+)$/.exec(action);
    if (scene) {
      const id = sceneIds[Number(scene[1]) - 1];
      put(id ? `scene:${id}` : `scene:${Number(scene[1])}`, combos);
    } else if (mute) {
      put(`audio_mute:${mute[1]}`, combos);
      put(`audio_unmute:${mute[1]}`, combos);
    } else {
      put(action, combos);
    }
  }
  return out;
}

/** 목록에 없는(대상이 사라졌거나 예전 방식인) 저장된 단축키의 이름. */
export function restLabel(action) {
  const [head, rest] = splitAction(action);
  if (head === "vis") return `소스 보이기 / 숨기기 · ${rest} (예전 방식: 지금 장면에서 이름으로 찾음)`;
  if (head === "scene" && /^\d{1,3}$/.test(rest)) return `장면 ${rest} (예전 방식: 지금은 없는 순번)`;
  const known = {
    scene: "장면으로 전환", audio_mute: "음소거", audio_unmute: "음소거 해제", item_show: "소스 보이기", item_hide: "소스 숨기기",
    filter_on: "필터 켜기", filter_off: "필터 끄기", media_play: "재생", media_pause: "일시 정지", media_restart: "처음부터 다시",
    media_stop: "정지", media_next: "다음", media_previous: "이전",
  };
  return known[head] ? `${known[head]} · 지금 장면 묶음에 없는 대상` : action;
}

/**
 * 보여 줄 줄을 거른다. `text` 는 이름에 들어 있는 글자, `combo` 는 걸려 있는 키 조합(둘 다 비우면 전부).
 * `onlyBound` 면 키가 걸린 줄만, `onlyClash` 면 다른 동작과 키가 겹친 줄만 남긴다.
 */
export function filterRows(rows, binds, { text = "", combo = "", onlyBound = false, onlyClash = false } = {}, clashes = new Set()) {
  const needle = text.trim().toLowerCase();
  const key = canonical(combo);
  return rows.filter((row) => {
    const combos = combosOf(binds[row.id]);
    if (needle && !`${row.label} ${row.group}`.toLowerCase().includes(needle)) return false;
    if (key && !combos.some((c) => canonical(c) === key)) return false;
    if (onlyBound && !combos.length) return false;
    if (onlyClash && !clashes.has(row.id)) return false;
    return true;
  });
}
