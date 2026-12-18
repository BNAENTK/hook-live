// 가운데 뜨는 팝업. 열려 있는 동안 미리보기는 숨긴다(미리보기 자식 창이 웹 요소를 가리기 때문).
import { $, el, invoke, floatingPanels, onWorkspaceEvent } from "./api.js";

let onChange = () => {};
let closer = null;
let restoreFocus = null;

/** 팝업이 열리고 닫힐 때 불린다. 미리보기를 숨기고 되살리는 데 쓴다. */
export function onModalChange(fn) {
  onChange = fn;
}

export function isModalOpen() {
  return !$("modal").hidden;
}

/**
 * 팝업을 연다. `buttons` 의 `run` 이 false 를 돌려주면 닫지 않는다.
 * 닫힐 때(✕, Esc, 단추) `onClose` 가 한 번 불린다.
 */
export function openModal({ title, body, buttons = [], wide = false, onClose }) {
  closeModal();
  restoreFocus = document.activeElement;
  for (const [id, panel] of floatingPanels) {
    panel.ownerDocument.body.inert = true;
    if (panel.ownerDocument.hasFocus()) {
      restoreFocus = panel.ownerDocument.activeElement;
      invoke("dock_window", { id, action: "main" }).catch(() => {});
    }
  }
  for (const node of document.querySelectorAll("main, nav")) node.inert = true;
  $("modal-title").textContent = title;
  $("modal").querySelector(".modal").classList.toggle("is-wide", wide);
  $("modal-body").replaceChildren(body);
  $("modal-foot").replaceChildren(
    ...buttons.map((b) =>
      el("button", {
        class: `btn${b.key ? " btn-key" : ""}${b.danger ? " btn-danger" : ""}`,
        type: "button",
        text: b.label,
        onclick: async (e) => {
          const button = e.currentTarget;
          button.disabled = true;
          let keep = false;
          try {
            keep = (await b.run?.()) === false;
          } finally {
            button.disabled = false;
          }
          if (!keep && button.isConnected) closeModal();
        },
      }),
    ),
  );
  closer = onClose ?? null;
  $("modal").hidden = false;
  onChange();
  const first = $("modal-body").querySelector("input, select, textarea, button") ?? $("modal-foot").querySelector("button") ?? $("modal-close");
  first?.focus();
  if (first?.select && first.type !== "password") first.select();
}

export function closeModal() {
  if ($("modal").hidden) return;
  $("modal").hidden = true;
  for (const panel of floatingPanels.values()) panel.ownerDocument.body.inert = false;
  for (const node of document.querySelectorAll("main, nav")) node.inert = false;
  restoreFocus?.focus({ preventScroll: true });
  restoreFocus = null;
  $("modal-body").replaceChildren();
  const done = closer;
  closer = null;
  done?.();
  onChange();
}

$("modal-close").addEventListener("click", closeModal);
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && isModalOpen()) {
    e.stopPropagation();
    closeModal();
  }
});

/** 오른쪽 단추를 누른 때. 그 직후에 여는 고르기 창은 차림표로 띄운다([`choose`]). */
let rightClickAt = -Infinity;
const RIGHT_CLICK_WINDOW = 500;
onWorkspaceEvent("contextmenu", () => void (rightClickAt = performance.now()), true);

/** 마우스 자리에 운영체제의 차림표를 띄우고 고른 것을 돌려준다. 고르지 않고 닫으면 null. */
async function nativeMenu(choices) {
  const items = choices.map((c, i) =>
    c.sep ? { separator: true } : { id: String(i), label: c.name, hint: c.hint ?? "", disabled: !!c.disabled },
  );
  const id = await invoke("context_menu", { items });
  return id == null ? null : (choices[Number(id)] ?? null);
}

/** 글자 한 줄을 묻는다. 취소하면 null. */
export function ask(title, label, value = "") {
  return new Promise((resolve) => {
    let answer = null;
    const input = el("input", { type: "text", value, spellcheck: false });
    const confirm = () => {
      answer = input.value.trim();
      closeModal();
    };
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") confirm();
    });
    openModal({
      title,
      body: el("label", { class: "field" }, el("span", { text: label }), input),
      buttons: [
        { label: "취소" },
        { label: "확인", key: true, run: () => void (answer = input.value.trim()) },
      ],
      onClose: () => resolve(answer || null),
    });
  });
}

/** 되돌릴 수 없는 일을 하기 전에 묻는다. */
export function confirmBox(title, text, okLabel = "확인") {
  return new Promise((resolve) => {
    let yes = false;
    openModal({
      title,
      body: el("p", { text }),
      buttons: [
        { label: "취소" },
        { label: okLabel, key: true, run: () => void (yes = true) },
      ],
      onClose: () => resolve(yes),
    });
  });
}

/** 여러 개 가운데 하나를 고른다. `choices`: [{ id, name, hint }]. 취소하면 null. */
export function choose(title, choices, note = "") {
  // 오른쪽 단추를 눌러 연 것이면 OBS 처럼 마우스 자리에 운영체제의 차림표로 띄운다. 웹 화면 안에 그린
  // 차림표는 미리보기 창 뒤로 들어가 보이지 않기 때문이다. 띄우지 못하면 아래의 팝업으로 넘어간다.
  if (performance.now() - rightClickAt < RIGHT_CLICK_WINDOW) {
    rightClickAt = -Infinity;
    return nativeMenu(choices).catch(() => choose(title, choices, note));
  }
  choices = choices.filter((c) => !c.sep);
  return new Promise((resolve) => {
    let picked = null;
    const grid = el(
      "div",
      { class: "kinds" },
      choices.map((c) =>
        el(
          "button",
          {
            type: "button",
            onclick: () => {
              picked = c;
              closeModal();
            },
          },
          el("b", { text: c.name }),
          c.hint ? el("span", { text: c.hint }) : null,
        ),
      ),
    );
    openModal({
      title,
      wide: choices.length > 8,
      body: el("div", {}, note ? el("p", { class: "note", text: note }) : null, grid),
      onClose: () => resolve(picked),
    });
  });
}
