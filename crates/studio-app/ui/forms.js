// OBS 소스·필터의 설정 항목을 양식으로 그린다.
// 항목 목록은 엔진이 준다(props.rs). 값을 바꾸면 바로 적용하고, 그 결과로 달라진 항목을 다시 받는다.
import { el, invoke } from "./api.js";

const FONTS = ["맑은 고딕", "Pretendard", "나눔고딕", "나눔스퀘어", "굴림", "바탕", "Arial", "Segoe UI", "Impact"];

// OBS 는 색을 0xAABBGGRR 정수로 둔다.
function colorToHex(value) {
  const v = Number(value) >>> 0;
  const part = (n) => n.toString(16).padStart(2, "0");
  return `#${part(v & 255)}${part((v >>> 8) & 255)}${part((v >>> 16) & 255)}`;
}

function hexToColor(hex, alpha) {
  const n = parseInt(hex.slice(1), 16);
  const r = (n >> 16) & 255;
  const g = (n >> 8) & 255;
  const b = n & 255;
  return ((alpha << 24) | (b << 16) | (g << 8) | r) >>> 0;
}

// 모양(어떤 항목이 보이는지)과 값이 달라졌는지 견주기 위한 글자.
function shapeOf(props) {
  return JSON.stringify(
    props.map((p) => [p.name, p.kind, p.visible, p.enabled, p.options?.map((o) => o.label), p.children ? shapeOf(p.children) : 0]),
  );
}

function valuesOf(props, skip, out = {}) {
  for (const p of props) {
    if (!skip.has(p.name)) out[p.name] = p.value;
    if (p.children) valuesOf(p.children, skip, out);
  }
  return out;
}

/**
 * 설정 양식을 만든다.
 * `load()` 는 항목 목록을, `update(patch)` 와 `click(name)` 은 적용 뒤의 새 목록을 돌려줘야 한다.
 */
export function createPropsForm({ load, update, click, onError }) {
  const root = el("div", { class: "props" });
  let shape = "";
  let lastProps = [];
  let pending = {};
  let timer = 0;
  let sending = Promise.resolve();

  function fail(e) {
    onError?.(String(e));
  }

  function draw(dto) {
    const active = document.activeElement;
    const name = root.contains(active) ? active.dataset.prop : null;
    const caret = name && "selectionStart" in active ? active.selectionStart : null;
    root.replaceChildren(...dto.props.map(field));
    if (!dto.props.some((p) => p.visible)) {
      root.append(el("p", { class: "hint", text: "바꿀 수 있는 설정이 없습니다." }));
    }
    if (name) {
      const again = root.querySelector(`[data-prop="${CSS.escape(name)}"]`);
      again?.focus();
      if (caret !== null && again && "selectionStart" in again) {
        try {
          again.setSelectionRange(caret, caret);
        } catch {
          // 숫자 칸처럼 글자 위치를 못 잡는 칸은 넘어간다.
        }
      }
    }
  }

  function accept(dto, sent = new Set()) {
    const nextShape = shapeOf(dto.props);
    const nextValues = JSON.stringify(valuesOf(dto.props, sent));
    // 방금 보낸 값만 달라졌다면 다시 그리지 않는다(입력 중인 칸이 튀지 않게).
    if (nextShape !== shape || nextValues !== JSON.stringify(valuesOf(lastProps, sent))) draw(dto);
    shape = nextShape;
    lastProps = dto.props;
  }

  function flush() {
    clearTimeout(timer);
    const patch = pending;
    pending = {};
    if (!Object.keys(patch).length) return;
    const sent = new Set(Object.keys(patch));
    sending = sending
      .then(() => update(patch))
      .then((dto) => accept(dto, sent))
      .catch(fail);
  }

  /** `now` 가 아니면 잠깐 모았다가 보낸다(슬라이더, 글자 입력). */
  function set(name, value, now = false) {
    pending[name] = value;
    clearTimeout(timer);
    if (now) flush();
    else timer = setTimeout(flush, 120);
  }

  function field(p) {
    if (!p.visible) return null;
    const off = !p.enabled;
    const label = (control) => el("label", { class: "field" }, el("span", { text: p.label || p.name }), control);

    switch (p.kind) {
      case "bool":
        return el(
          "label",
          { class: "check" },
          el("input", { type: "checkbox", checked: !!p.value, disabled: off, "data-prop": p.name, onchange: (e) => set(p.name, e.target.checked, true) }),
          p.label || p.name,
        );

      case "int":
      case "float": {
        const round = (v) => (p.kind === "int" ? Math.round(v) : v);
        const number = el("input", {
          type: "number", value: p.value, min: p.min, max: p.max, step: p.step || (p.kind === "int" ? 1 : 0.01), disabled: off, "data-prop": p.name,
          oninput: (e) => {
            const v = Number(e.target.value);
            if (e.target.value === "" || Number.isNaN(v)) return;
            if (range) range.value = v;
            set(p.name, round(v));
          },
        });
        let range = null;
        if (p.slider && p.min !== undefined && p.max !== undefined) {
          range = el("input", {
            type: "range", value: p.value, min: p.min, max: p.max, step: p.step || (p.kind === "int" ? 1 : 0.01), disabled: off,
            oninput: (e) => {
              number.value = e.target.value;
              set(p.name, round(Number(e.target.value)));
            },
          });
        }
        const control = range ? el("div", { class: "range-row" }, range, number) : number;
        return el("div", { class: "field" }, el("span", { text: `${p.label || p.name}${p.suffix ? ` (${p.suffix.trim()})` : ""}` }), control);
      }

      case "info":
        return el("p", { class: "note", text: [p.label, p.value].filter(Boolean).join(" ") });

      case "text": {
        const common = { value: p.value ?? "", disabled: off, spellcheck: false, "data-prop": p.name, oninput: (e) => set(p.name, e.target.value) };
        if (p.mode === "multiline") return label(el("textarea", common));
        return label(el("input", { type: p.mode === "password" ? "password" : "text", ...common }));
      }

      case "path": {
        const input = el("input", { type: "text", value: p.value ?? "", disabled: off, spellcheck: false, "data-prop": p.name, onchange: (e) => set(p.name, e.target.value, true) });
        const browse = el("button", {
          class: "btn", type: "button", text: "찾기", disabled: off,
          onclick: async () => {
            const picked = p.mode === "directory"
              ? await invoke("pick_folder", { title: p.label || "폴더 고르기" })
              : await invoke("pick_file", { filter: p.filter || "", save: p.mode === "save", name: "", dir: null });
            if (picked) {
              input.value = picked;
              set(p.name, picked, true);
            }
          },
        });
        return el("div", { class: "field" }, el("span", { text: p.label || p.name }), el("div", { class: "path-row" }, input, browse));
      }

      case "list": {
        const options = p.options ?? [];
        if (p.editable) {
          const id = `dl-${p.name}`;
          return label(
            el("span", {},
              el("input", { type: "text", value: p.value ?? "", disabled: off, "data-prop": p.name, list: id, onchange: (e) => set(p.name, e.target.value, true) }),
              el("datalist", { id }, options.map((o) => el("option", { value: String(o.value), text: o.label }))),
            ),
          );
        }
        let index = options.findIndex((o) => JSON.stringify(o.value) === JSON.stringify(p.value));
        const select = el(
          "select",
          { disabled: off, "data-prop": p.name, onchange: (e) => set(p.name, options[Number(e.target.value)].value, true) },
          index < 0 ? el("option", { value: "-1", text: "고르세요", disabled: true }) : null,
          options.map((o, i) => el("option", { value: String(i), text: o.label || String(o.value), disabled: o.disabled })),
        );
        select.value = String(index);
        return label(select);
      }

      case "color": {
        const start = Number(p.value) >>> 0;
        let alpha = p.alpha ? start >>> 24 : 255;
        const pick = el("input", { type: "color", value: colorToHex(start), disabled: off, "data-prop": p.name, oninput: () => send() });
        const slider = p.alpha
          ? el("input", { type: "range", min: 0, max: 255, value: alpha, disabled: off, title: "불투명도", oninput: (e) => { alpha = Number(e.target.value); send(); } })
          : null;
        const send = () => set(p.name, hexToColor(pick.value, alpha));
        return el("div", { class: "field" }, el("span", { text: p.label || p.name }), el("div", { class: "color-row" }, pick, slider));
      }

      case "button":
        return el("button", {
          class: "btn btn-wide row-gap", type: "button", text: p.label || p.name, disabled: off,
          onclick: () => {
            flush();
            sending = sending.then(() => click(p.name)).then((dto) => accept(dto)).catch(fail);
          },
        });

      case "font": {
        const font = { face: "맑은 고딕", size: 64, flags: 0, style: "Regular", ...(p.value ?? {}) };
        const send = () => set(p.name, { ...font }, true);
        const id = `fonts-${p.name}`;
        const flag = (bit, text) =>
          el("label", { class: "check" },
            el("input", { type: "checkbox", checked: !!(font.flags & bit), disabled: off, onchange: (e) => { font.flags = e.target.checked ? font.flags | bit : font.flags & ~bit; send(); } }),
            text);
        return el("fieldset", { class: "group" },
          el("legend", { text: p.label || "글꼴" }),
          el("div", { class: "font-row" },
            el("input", { type: "text", value: font.face, list: id, disabled: off, "data-prop": p.name, title: "글꼴 이름", onchange: (e) => { font.face = e.target.value; send(); } }),
            el("input", { type: "number", value: font.size, min: 8, max: 800, disabled: off, title: "글자 크기", onchange: (e) => { font.size = Math.max(8, Math.round(Number(e.target.value) || 64)); send(); } }),
          ),
          el("datalist", { id }, FONTS.map((f) => el("option", { value: f }))),
          el("div", { class: "row" }, flag(1, "굵게"), flag(2, "기울임")),
        );
      }

      case "editable_list": {
        const items = (Array.isArray(p.value) ? p.value : []).map((it) => ({ value: it.value, selected: false, hidden: !!it.hidden }));
        const send = () => set(p.name, items, true);
        const add = el("button", {
          class: "btn", type: "button", text: "추가", disabled: off,
          onclick: async () => {
            const picked = await invoke("pick_file", { filter: p.filter || "", save: false, name: "", dir: null });
            if (picked) {
              items.push({ value: picked, selected: false, hidden: false });
              send();
            }
          },
        });
        return el("fieldset", { class: "group" },
          el("legend", { text: p.label || p.name }),
          el("ul", { class: "items-edit" },
            items.map((it, i) =>
              el("li", {},
                el("span", { class: "name", text: String(it.value), title: String(it.value) }),
                el("button", { class: "mini", type: "button", text: "－", title: "빼기", disabled: off, onclick: () => { items.splice(i, 1); send(); } }),
              )),
          ),
          el("div", { class: "row row-gap" }, add),
        );
      }

      case "group": {
        const kids = (p.children ?? []).map(field);
        const legend = typeof p.value === "boolean"
          ? el("legend", {}, el("label", { class: "check" }, el("input", { type: "checkbox", checked: p.value, disabled: off, onchange: (e) => set(p.name, e.target.checked, true) }), p.label || p.name))
          : el("legend", { text: p.label || p.name });
        return el("fieldset", { class: "group" }, legend, kids);
      }

      default:
        return null;
    }
  }

  load().then((dto) => accept(dto)).catch(fail);

  return {
    node: root,
    /** 모아 둔 값을 지금 보낸다. 양식을 닫기 전에 부른다. */
    flush,
  };
}
