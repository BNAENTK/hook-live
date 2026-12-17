// 가운데 뜨는 팝업. 열려 있는 동안 미리보기는 숨긴다(미리보기 자식 창이 웹 요소를 가리기 때문).
import { $, el } from "./api.js";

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
