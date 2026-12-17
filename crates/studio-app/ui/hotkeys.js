// 설정의 단축키 목록. 동작 목록은 엔진이 준다(src/actions.rs 의 표 + 지금 있는 장면·소스·필터).
// 한 동작에 키 조합을 여러 개 걸 수 있고, 이름이나 키로 걸러 볼 수 있으며, 같은 키가 겹치면 표시한다.
import { $, el, invoke } from "./api.js";
import { canonical, comboOf, combosOf, filterRows, isToggle, migrateSaved, overlapsOf, restLabel } from "./hotkey-logic.js";

const REST_GROUP = "그 밖에 저장된 단축키";

let rows = []; // [{id, label, group}]
let binds = {}; // 동작 이름 → [조합]
const labels = new Map();
const view = { text: "", combo: "", onlyBound: false, onlyClash: false };
let drawing = 0; // 가장 나중에 시작한 그리기의 번호

/** 키 하나를 받는 칸(눌러서 말하기). Esc 나 Backspace 로 비운다. */
export function keyInput(value, action, single = false) {
  return el("input", {
    type: "text", readOnly: true, value: value ?? "", placeholder: "없음", "data-action": action,
    onkeydown: (e) => {
      if (e.key === "Tab") return;
      e.preventDefault();
      if (e.key === "Escape" || e.key === "Backspace") {
        e.target.value = "";
        return;
      }
      const combo = comboOf(e, single);
      if (combo) e.target.value = combo;
    },
  });
}

// 키를 넣는 칸에 들어가 있는 동안에는 엔진이 단축키를 받지 않게 한다(OBS 와 같다).
// 받고 있으면 이미 걸린 조합은 Windows 가 가로채 칸에 들어오지 않고, 걸린 동작이 실행돼 버린다.
let paused = false;
function pauseHotkeys(on) {
  if (on === paused) return;
  paused = on;
  invoke("hotkeys_pause", { on }).catch(() => {});
}
const isKeyBox = (node) => !!node?.matches?.("#hotkeys input[data-action], #hotkeys-key, #ptt-slot input");
document.addEventListener("focusin", (e) => pauseHotkeys(isKeyBox(e.target)));
document.addEventListener("focusout", (e) => {
  if (!isKeyBox(e.relatedTarget)) pauseHotkeys(false);
});
window.addEventListener("blur", () => pauseHotkeys(false));

/** 단축키 동작의 이름(알림에 쓴다). */
export function hotkeyLabel(action) {
  const found = labels.get(action);
  return found ? `${found.group} › ${found.label}` : restLabel(action);
}

/** 화면에 있는 단축키 전부: { 동작 이름: [조합, …] }. 조합이 없는 동작은 뺀다. */
export function collectHotkeys() {
  return Object.fromEntries(Object.entries(binds).map(([action, combos]) => [action, combosOf(combos)]).filter(([, combos]) => combos.length));
}

/** 같은 키가 걸린 동작들과, 그 가운데 토글(켜기·끄기 쌍)이 아닌 "진짜 겹침"에 든 동작들. */
function clashState() {
  const overlaps = overlapsOf(binds);
  const clashes = new Set();
  const toggles = new Set();
  for (const actions of Object.values(overlaps)) {
    for (const action of actions) (isToggle(actions) ? toggles : clashes).add(action);
  }
  return { overlaps, clashes, toggles };
}

/** 조합 칸마다 겹침 표시와 설명을 다시 붙인다. */
function mark() {
  const { overlaps, clashes } = clashState();
  for (const input of $("hotkeys").querySelectorAll("input[data-action]")) {
    const action = input.dataset.action;
    const shared = overlaps[canonical(input.value)] ?? [];
    const others = shared.filter((a) => a !== action);
    const toggle = others.length > 0 && isToggle(shared);
    input.classList.toggle("is-clash", others.length > 0 && !toggle);
    input.classList.toggle("is-pair", toggle);
    input.title = !others.length
      ? "칸을 누른 뒤 쓸 키를 누르세요. Esc 로 비웁니다."
      : toggle
        ? `같은 키: ${others.map(hotkeyLabel).join(", ")} — 누를 때마다 번갈아 합니다.`
        : `같은 키가 겹쳤습니다: ${others.map(hotkeyLabel).join(", ")} — 누르면 지금 할 수 있는 것이 모두 실행됩니다.`;
  }
  const note = $("hotkeys-note");
  if (!note) return;
  const bound = Object.values(binds).filter((combos) => combos.length).length;
  note.classList.toggle("is-error", clashes.size > 0);
  note.textContent = clashes.size
    ? `단축키 ${bound}개. 서로 다른 동작 ${clashes.size}개에 같은 키가 걸려 있습니다(빨간 칸). 일부러 그런 것이 아니면 고쳐 주세요.`
    : `단축키 ${bound}개. 켜기·끄기처럼 짝인 동작에 같은 키를 주면 누를 때마다 번갈아 합니다.`;
}

/** 한 동작의 조합 칸들. */
function keysCell(row) {
  const cell = el("div", { class: "hk-keys", "data-row": row.id });
  const redraw = (focus) => {
    const combos = binds[row.id] ?? [];
    // 빈 칸 하나는 늘 둔다(아직 조합이 없을 때, 또는 "추가"를 눌렀을 때).
    const slots = combos.length ? combos : [""];
    cell.replaceChildren(
      ...slots.map((combo, i) =>
        el("span", { class: "hk-key" },
          el("input", {
            type: "text", readOnly: true, value: combo, placeholder: "없음", "data-action": row.id, "aria-label": `${row.label} 단축키 ${i + 1}`,
            onkeydown: (e) => {
              if (e.key === "Tab") return;
              e.preventDefault();
              if (e.key === "Escape" || (e.key === "Backspace" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey)) return set(i, "");
              const next = comboOf(e);
              if (next) set(i, next);
            },
          }),
          combos.length > 1 || combo ? el("button", { class: "mini", type: "button", text: "×", title: "이 키 지우기", "aria-label": `${row.label} 단축키 ${i + 1} 지우기`, onclick: () => set(i, "") }) : null,
        )),
      el("button", {
        class: "mini", type: "button", text: "＋", title: "키 하나 더 걸기", "aria-label": `${row.label} 에 키 하나 더 걸기`, disabled: !combos.length || combos.length >= 4,
        onclick: () => {
          binds[row.id] = [...(binds[row.id] ?? []), ""];
          redraw(binds[row.id].length - 1);
        },
      }),
    );
    if (focus !== undefined) cell.querySelectorAll("input")[focus]?.focus();
  };
  const set = (index, combo) => {
    const list = [...(binds[row.id] ?? [])];
    if (combo) {
      // 같은 동작에 같은 키를 두 번 걸 까닭은 없다.
      if (list.some((had, i) => i !== index && canonical(had) === canonical(combo))) return;
      list[index] = combo;
    } else {
      list.splice(index, 1);
    }
    binds[row.id] = list;
    redraw(Math.min(index, Math.max(0, list.length - 1)));
    mark();
  };
  redraw();
  return cell;
}

function draw() {
  // "추가"만 누르고 키를 주지 않은 빈 칸은 다시 그릴 때 치운다.
  for (const [action, combos] of Object.entries(binds)) binds[action] = combos.filter(Boolean);
  const { clashes, toggles } = clashState();
  const shown = filterRows(rows, binds, view, new Set([...clashes, ...toggles]));
  const nodes = [];
  let group = null;
  for (const row of shown) {
    if (row.group !== group) {
      group = row.group;
      nodes.push(el("b", { class: "hotkeys-head", text: group }));
    }
    nodes.push(el("span", { text: row.label, title: row.label }), keysCell(row));
  }
  if (!shown.length) nodes.push(el("p", { class: "hint hotkeys-head", text: rows.length ? "맞는 단축키가 없습니다. 찾는 말이나 키를 지워 보세요." : "단축키 목록을 읽지 못했습니다." }));
  $("hotkeys").replaceChildren(...nodes);
  mark();
}

/** 찾기 줄. 한 번만 만든다. */
function toolbar() {
  if ($("hotkeys-tools")) return;
  const keyFilter = el("input", {
    type: "text", readOnly: true, placeholder: "키로 찾기 (칸을 누르고 키 누르기)", "aria-label": "키로 찾기", id: "hotkeys-key",
    onkeydown: (e) => {
      if (e.key === "Tab") return;
      e.preventDefault();
      const combo = e.key === "Escape" || e.key === "Backspace" ? "" : comboOf(e, true);
      if (combo === null) return;
      view.combo = combo;
      e.target.value = combo;
      draw();
    },
  });
  const check = (key, text) =>
    el("label", { class: "check" },
      el("input", {
        type: "checkbox", checked: view[key],
        onchange: (e) => {
          view[key] = e.target.checked;
          draw();
        },
      }),
      text);
  const tools = el("div", { class: "hotkeys-tools", id: "hotkeys-tools" },
    el("input", {
      type: "search", placeholder: "이름으로 찾기 (예: 녹화, 장면 이름)", "aria-label": "이름으로 찾기", spellcheck: false, id: "hotkeys-find",
      oninput: (e) => {
        view.text = e.target.value;
        draw();
      },
    }),
    keyFilter,
    check("onlyBound", "키가 걸린 것만"),
    check("onlyClash", "겹친 것만"),
  );
  $("hotkeys").before(tools, el("p", { class: "hint", id: "hotkeys-note", role: "status" }));
}

/**
 * 단축키 목록을 그린다. `saved` 는 설정에 저장된 값({동작: [조합]} — 예전 판의 글자 하나도 받는다).
 * 엔진에서 목록을 받아 오므로 기다려야 한다.
 */
export async function drawHotkeys(saved) {
  toolbar();
  // 목록이 오기 전에 저장을 눌러도 저장된 값이 그대로 나가게 먼저 채워 둔다.
  binds = migrateSaved(saved, []);
  const turn = ++drawing;
  let catalog = { rows: [], scenes: [] };
  try {
    catalog = await invoke("hotkey_catalog");
  } catch (e) {
    console.warn("단축키 목록을 읽지 못했다", e);
  }
  // 기다리는 사이에 다시 그리라는 요청이 왔으면 그쪽에 맡긴다.
  if (turn !== drawing) return;
  binds = migrateSaved(saved, catalog.scenes);
  const known = new Set(catalog.rows.map((row) => row.id));
  // 목록에 없는 것(지운 장면·소스의 단축키, 예전 방식)도 보여 줘야 지울 수 있다.
  const rest = Object.keys(binds).filter((action) => !known.has(action)).map((action) => ({ id: action, label: restLabel(action), group: REST_GROUP }));
  rows = [...catalog.rows, ...rest];
  labels.clear();
  for (const row of rows) labels.set(row.id, row);
  draw();
}

/** 화면에 알림을 띄울 때 쓸 이름을 미리 채워 둔다(설정 화면을 열지 않아도 이름이 나오게). */
export async function loadHotkeyLabels() {
  try {
    const catalog = await invoke("hotkey_catalog");
    for (const row of catalog.rows) labels.set(row.id, row);
  } catch {
    // 이름이 없으면 저장된 이름 그대로 보인다.
  }
}
