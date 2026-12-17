// 독(OBS 의 dock): 플러그인이 맡긴 창과 사용자가 만든 브라우저 독. OBS 처럼 창의 네 변 어디에나 붙고,
// 따로 뜨기도 한다.
//
// 독은 웹 요소가 아니라 Qt 창이다. 엔진이 Qt 의 주 창을 이 화면 위에 통째로 겹쳐 놓고 가운데를 도려내서,
// 독이 붙은 변만 보이게 한다. 이 파일이 하는 일은 셋이다: 화면이 준비됐음을 엔진에 알리고, 독이 차지한 폭
// (엔진이 알려 준다)만큼 화면 전체를 안으로 들여 그리고, 독에서 누른 단축키를 받아 화면에 넘긴다. 끌어서
// 붙이기·떼기·탭·나누기와 그 배치를 기억하는 일은 Qt 와 엔진이 한다.
import { $, el, invoke, listen } from "./api.js";
import { openModal } from "./dialogs.js";

const SIDES = ["left", "top", "right", "bottom"];
/** 화면이 이보다 좁거나 낮으면 줄여 그린다(style.css 의 .is-narrow, .is-short). 독을 뺀 크기로 잰다. */
const NARROW = 1140;
const SHORT = 720;

let docks = [];
let insets = { left: 0, top: 0, right: 0, bottom: 0 };
let sent = "";
// 엔진이 폭을 알려 올 때마다 하나씩 는다. 물음의 답이 그보다 늦게 오면 낡은 답이라 버린다.
let stamp = 0;
const watchers = new Set();

const modeOf = (dock) => (!dock.visible ? "closed" : dock.floating ? "floating" : "docked");

/** 독을 뺀 화면이 좁은지·낮은지를 표시한다. 창 전체가 넓어도 독이 붙으면 화면은 좁아진다. */
function markSize() {
  const scale = window.devicePixelRatio || 1;
  const width = window.innerWidth - (insets.left + insets.right) / scale;
  const height = window.innerHeight - (insets.top + insets.bottom) / scale;
  const root = document.documentElement;
  root.classList.toggle("is-narrow", width <= NARROW);
  root.classList.toggle("is-short", height <= SHORT);
}

/** 독이 차지한 폭(실제 화소)만큼 화면 전체를 안으로 들인다. */
function applyInsets(next) {
  const changed = SIDES.some((side) => (next?.[side] ?? 0) !== insets[side]);
  for (const side of SIDES) insets[side] = next?.[side] ?? 0;
  const scale = window.devicePixelRatio || 1;
  const root = document.documentElement;
  for (const side of SIDES) root.style.setProperty(`--dock-${side}`, `${insets[side] / scale}px`);
  markSize();
  // 화면이 옮겨졌으니 미리보기 자리도 다시 잡게 한다. 크기가 그대로면 크기 지킴이가 알아채지 못한다.
  if (changed) window.dispatchEvent(new Event("resize"));
}

/**
 * 화면이 준비됐는지를 엔진에 알린다. 독 자리의 크기는 엔진이 창에서 직접 읽는다. 물음 창이 떠도 독은 OBS 처럼
 * 그대로 둔다: 물음 창은 독 안쪽 자리에 뜬다(style.css 의 .modal-back).
 */
export function placeDocks() {
  markSize();
  const on = window.innerWidth >= 2 && window.innerHeight >= 2;
  const next = String(on);
  if (next === sent) return;
  sent = next;
  const asked = stamp;
  invoke("dock_area", { on })
    .then((reply) => {
      if (asked === stamp) applyInsets(reply);
    })
    .catch(() => {
      sent = "";
    });
}

function accept(list) {
  docks = list;
  for (const watcher of watchers) watcher(docks);
}

/** 독 하나를 어떻게 둘지 고르는 단추 셋. `after` 는 바뀐 뒤의 플러그인 상태를 받는다. */
export function dockControls(dock, after = () => {}, onError = () => {}) {
  const mode = modeOf(dock);
  const button = (value, text) =>
    el("button", {
      class: `btn${mode === value ? " is-on" : ""}`,
      type: "button",
      text,
      onclick: async () => {
        try {
          const view = await invoke("dock_set", { id: dock.id, mode: value });
          accept(view.docks);
          after(view);
        } catch (e) {
          onError(String(e));
        }
      },
    });
  return el("span", { class: "compat-actions" }, button("docked", "본 창에 붙이기"), button("floating", "따로 띄우기"), button("closed", "닫기"));
}

/** 독의 모습이 바뀔 때마다 불린다(사용자가 독을 끌어서 뗐을 때도). */
export function onDocks(watcher) {
  watchers.add(watcher);
}

/** 독에서 누른 단축키(엔진이 가상 키로 알려 준다)를 이 화면에서 누른 것처럼 넘긴다. */
function relayKey({ key, ctrl, shift }) {
  let name;
  let code;
  if (key >= 0x41 && key <= 0x5a) {
    const letter = String.fromCharCode(key);
    name = shift ? letter : letter.toLowerCase();
    code = `Key${letter}`;
  } else if (key >= 0x30 && key <= 0x39) {
    name = String.fromCharCode(key);
    code = `Digit${name}`;
  } else {
    name = { 0x1b: "Escape", 0x2e: "Delete", 0x71: "F2" }[key];
    code = name;
  }
  if (!name) return;
  const target = document.activeElement ?? document.body;
  target.dispatchEvent(new KeyboardEvent("keydown", { key: name, code, ctrlKey: ctrl, shiftKey: shift, bubbles: true, cancelable: true }));
}

// OBS 의 '독' 메뉴 자리. 독을 보이고 숨기고, 잠그고, 배치를 처음으로 돌리고, 브라우저 독을 만든다.
async function openPicker() {
  let view;
  try {
    view = await invoke("compat_state");
  } catch (e) {
    view = { docks, browser_docks: [], dock_locked: false, dock_side: false, qt: false };
  }
  accept(view.docks);
  const list = el("ul", { class: "compat-list" });
  const error = el("p", { class: "msg is-error" });
  const fail = (text) => {
    error.textContent = text;
  };
  const take = (next) => {
    view = next;
    accept(view.docks);
  };
  const run = async (name, args) => {
    fail("");
    try {
      const next = await invoke(name, args);
      if (next?.docks) take(next);
    } catch (e) {
      fail(String(e));
    }
  };
  const draw = () => {
    const mine = new Set((view.browser_docks ?? []).map((d) => d.id));
    list.replaceChildren(
      ...(docks.length === 0 ? [el("li", { class: "hint", text: "아직 독이 없습니다. 독을 넣는 플러그인을 넣거나, 아래에서 브라우저 독을 만드세요." })] : []),
      ...docks.map((dock) =>
        el(
          "li",
          { class: "compat-row" },
          el(
            "div",
            { class: "compat-main" },
            el("b", { text: dock.title }),
            dockControls(dock, take, fail),
            ...(mine.has(dock.id) ? [el("button", { class: "btn", type: "button", text: "지우기", onclick: () => run("browser_dock_remove", { id: dock.id }) })] : []),
          ),
        ),
      ),
    );
  };
  draw();
  watchers.add(draw);

  const check = (text, on, change) => {
    const box = el("input", { type: "checkbox" });
    box.checked = !!on;
    box.addEventListener("change", () => change(box.checked));
    return el("label", { class: "check" }, box, el("span", { text }));
  };
  const options = el(
    "div",
    { class: "dock-options" },
    check("독 잠그기 (끌어서 옮기거나 떼거나 닫지 못하게)", view.dock_locked, (locked) => run("docks_lock", { locked })),
    check("옆 독이 창 높이를 다 쓰기", view.dock_side, (on) => run("docks_side", { on })),
    el("button", { class: "btn", type: "button", text: "독 배치 초기화", onclick: () => run("docks_reset") }),
  );

  const title = el("input", { type: "text", placeholder: "이름 (예: 채팅)", maxlength: "60" });
  const url = el("input", { type: "url", placeholder: "https://…" });
  const add = el("button", {
    class: "btn",
    type: "button",
    text: "브라우저 독 만들기",
    onclick: async () => {
      add.disabled = true;
      await run("browser_dock_add", { title: title.value, url: url.value });
      add.disabled = false;
      if (!error.textContent) {
        title.value = "";
        url.value = "";
      }
    },
  });
  const browser = el(
    "div",
    { class: "dock-browser" },
    el("b", { text: "사용자 지정 브라우저 독" }),
    el("p", { class: "hint", text: "웹 주소 하나를 독으로 띄웁니다. 채팅 창이나 방송 관리 화면을 옆에 붙여 둘 때 씁니다." }),
    el("div", { class: "dock-browser-row" }, title, url, add),
  );

  openModal({
    title: "독",
    body: el(
      "div",
      {},
      el("p", { class: "hint", text: "독의 제목을 끌어서 창의 왼쪽·오른쪽·위·아래 어디에나 붙일 수 있습니다. 다른 독 위에 놓으면 탭으로 겹칩니다. 배치는 다음에 켤 때 그대로 돌아옵니다." }),
      list,
      options,
      ...(view.qt === false ? [el("p", { class: "hint", text: "Qt 화면이 떠 있지 않아 독을 쓸 수 없습니다." })] : [browser]),
      error,
    ),
    buttons: [{ label: "닫기", key: true }],
    onClose: () => watchers.delete(draw),
  });
}

export async function initDocks() {
  $("docks-pick").hidden = false;
  $("docks-pick").addEventListener("click", openPicker);
  window.addEventListener("resize", placeDocks);
  listen("docks-changed", (e) => accept(e.payload));
  listen("dock-insets", (e) => {
    stamp += 1;
    applyInsets(e.payload);
  });
  listen("dock-key", (e) => relayKey(e.payload));
  try {
    accept((await invoke("compat_state")).docks);
  } catch {
    // 플러그인 쪽이 준비되지 않았으면 독 없이 간다.
  }
  placeDocks();
}
