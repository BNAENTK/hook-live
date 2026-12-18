// 장면 전환과 스튜디오 모드: 이름 붙인 전환 목록(추가·이름 바꾸기·삭제·설정), T 바, 빠른 전환,
// 전환 단추 옆 길이 칸, 스튜디오 모드 옵션.
import { $, el, invoke, onWorkspaceEvent } from "./api.js";
import { ask, choose, confirmBox, openModal } from "./dialogs.js";
import { createPropsForm } from "./forms.js";
import { app, state, transitionKinds } from "./shared.js";
import { onStudioPrefs, saveStudioPrefs, studio } from "./studio-prefs.js";

const T_BAR_MAX = 1023;
const MAX_MS = 20000;

const ms = (value) => Math.max(0, Math.min(MAX_MS, Math.round(Number(value) || 0)));
const infoOf = (name) => state.snap?.studio.transitions.find((t) => t.name === name);
/** 걸리는 시간을 정할 수 없는 전환(자르기, 스팅어처럼 스스로 정해진 것). */
const untimed = (t) => !t || t.kind === "cut_transition" || t.fixed;

/** 스튜디오 모드에서 장면을 두 번 누르면 방송으로 넘기는 설정이 켜져 있는지. */
export function takeOnDoubleClick() {
  return state.snap?.program != null && !!studio.prefs?.projector?.transition_on_double_click;
}

// ── 전환 설정 창 ─────────────────────────────────────────────────────

/** 이름 붙인 전환 하나의 세부 설정(스팅어 영상 파일 등)을 팝업으로 연다. */
export function openTransitionProps(name) {
  const error = el("p", { class: "msg is-error" });
  const form = createPropsForm({
    load: () => invoke("transition_named_props", { name }),
    update: (patch) => invoke("transition_named_update", { name, patch }),
    click: (prop) => invoke("transition_named_click", { name, prop }),
    onError: (text) => {
      error.textContent = String(text);
    },
  });
  openModal({
    title: `전환 설정 · ${name}`,
    body: el("div", {}, form.node, error),
    buttons: [{ label: "닫기", key: true }],
    onClose: () => form.flush(),
  });
}

async function addTransition() {
  let kinds;
  try {
    kinds = await transitionKinds();
  } catch (e) {
    return app.fail(e);
  }
  // 설정할 것이 없는 종류(자르기, 페이드)는 늘 하나씩 있으므로 더 만들지 않는다.
  const fixed = new Set(state.snap.studio.transitions.filter((t) => !t.configurable).map((t) => t.kind));
  const picked = await choose("전환 추가", kinds.filter((k) => !fixed.has(k.id)).map((k) => ({ id: k.id, name: k.name, hint: k.hint })),
    "같은 종류를 이름을 달리해 여러 개 만들 수 있습니다. 예: 스팅어 영상마다 하나씩.");
  if (!picked) return;
  const name = await ask("전환 추가", "이 전환의 이름", picked.name);
  if (!name) return;
  if (!(await app.call("transitions_add", { kind: picked.id, name }))) return;
  if (infoOf(name)?.configurable) openTransitionProps(name);
}

async function renameTransition() {
  const now = $("transition-kind").value;
  const to = await ask("전환 이름 바꾸기", "이름", now);
  if (to && to !== now) app.call("transitions_rename", { name: now, to });
}

async function removeTransition() {
  const now = $("transition-kind").value;
  if (await confirmBox("전환 삭제", `'${now}' 전환을 지웁니다. 이 전환을 쓰던 장면은 기본 전환으로 돌아가고, 이 전환으로 만든 빠른 전환 단추도 같이 지워집니다.`, "삭제")) {
    app.call("transitions_remove", { name: now });
  }
}

// ── T 바 ─────────────────────────────────────────────────────────────

let dragging = false;
let sending = Promise.resolve();
let wanted = null;

// 끄는 동안 자리가 잇달아 온다. 앞의 것이 끝나기를 기다렸다가 가장 나중 자리만 보낸다.
function sendTbar(position) {
  const busy = wanted !== null;
  wanted = position;
  if (busy) return;
  sending = sending.then(async () => {
    while (wanted !== null) {
      const next = wanted;
      try {
        await invoke("tbar_set", { pos: next });
      } catch (e) {
        app.fail(e);
      }
      if (wanted === next) wanted = null;
    }
  });
}

async function releaseTbar() {
  if (!dragging) return;
  dragging = false;
  await sending;
  await app.call("tbar_release");
  app.afterSelection();
}

// ── 빠른 전환 ────────────────────────────────────────────────────────

function quickLabel(q) {
  const t = infoOf(q.name);
  const time = untimed(t) ? "" : ` ${q.ms}ms`;
  return q.fade_to_black ? `검은 화면으로 (${q.name}${time})` : `${q.name}${time}`;
}

function openQuickEditor() {
  const error = el("p", { class: "msg is-error" });
  const list = el("div", { class: "quick-edit" });
  const run = async (cmd, args) => {
    error.textContent = "";
    try {
      app.apply(await invoke(cmd, args));
    } catch (e) {
      error.textContent = String(e);
    }
    draw();
  };
  const pick = el("select", { "aria-label": "전환" });
  const time = el("input", { type: "number", class: "num", min: 0, max: MAX_MS, step: 50, value: 300, "aria-label": "길이(ms)" });
  const black = el("input", { type: "checkbox" });
  const draw = () => {
    const s = state.snap;
    list.replaceChildren(...s.studio.quick.map((q) => el("div", { class: "quick-row" },
      el("span", { class: "name", text: q.fade_to_black ? `검은 화면으로 · ${q.name}` : q.name }),
      el("input", {
        type: "number", class: "num", min: 0, max: MAX_MS, step: 50, value: q.ms, disabled: untimed(infoOf(q.name)), "aria-label": `${q.name} 길이(ms)`,
        onchange: (e) => run("quick_transition_duration", { id: q.id, ms: ms(e.target.value) }),
      }),
      el("span", { class: "unit", text: "ms" }),
      el("button", { class: "mini", type: "button", text: "－", title: "이 빠른 전환 삭제", onclick: () => run("quick_transition_remove", { id: q.id }) }),
    )));
    if (!s.studio.quick.length) list.append(el("p", { class: "hint", text: "빠른 전환이 없습니다. 아래에서 추가하세요." }));
    const now = pick.value;
    pick.replaceChildren(...s.studio.transitions.map((t) => el("option", { value: t.name, text: t.name })));
    if (infoOf(now)) pick.value = now;
    else {
      const fade = s.studio.transitions.find((t) => t.kind === "fade_transition");
      if (fade) pick.value = fade.name;
    }
  };
  draw();
  openModal({
    title: "빠른 전환",
    body: el("div", {},
      el("p", { class: "note", text: "스튜디오 모드에서 누르면 정해 둔 전환과 길이로 바로 넘깁니다. '검은 화면으로'는 화면을 검게 넘겼다가 다시 누르면 돌아옵니다." }),
      list,
      el("div", { class: "sep" }),
      el("div", { class: "quick-row" },
        pick, time, el("span", { class: "unit", text: "ms" }),
        el("button", {
          class: "btn", type: "button", text: "추가",
          onclick: () => run("quick_transition_add", { name: pick.value, ms: ms(time.value), fadeToBlack: black.checked }),
        }),
      ),
      el("label", { class: "check" }, black, "검은 화면으로 넘기기 (색으로 페이드)"),
      error,
    ),
    buttons: [{ label: "닫기", key: true }],
  });
}

// ── 스튜디오 모드 옵션 ───────────────────────────────────────────────

/** 스튜디오 모드의 선택 칸들. 설정 화면에서도 같은 칸을 쓴다. */
export function studioOptionFields() {
  const p = studio.prefs ?? { options: {}, projector: {} };
  const box = (checked, text, change, hint = "") => {
    const input = el("input", {
      type: "checkbox", checked: !!checked,
      onchange: async (e) => {
        if (!(await saveStudioPrefs((x) => change(x, e.target.checked)))) e.target.checked = !e.target.checked;
        sync();
      },
    });
    return { input, node: el("label", { class: "check" }, input, el("span", {}, text, hint ? el("small", { class: "hint", text: ` ${hint}` }) : null)) };
  };
  const swap = box(p.options.swap_scenes, "전환 뒤 미리보기와 출력 장면 맞바꾸기", (x, on) => {
    x.options.swap_scenes = on;
  });
  const copy = box(p.options.duplicate_scene, "장면 복제", (x, on) => {
    x.options.duplicate_scene = on;
  }, "미리보기에서 고친 배치는 전환해야 출력에 나갑니다.");
  const sources = box(p.options.duplicate_sources, "소스 복제", (x, on) => {
    x.options.duplicate_sources = on;
  }, "소스 설정을 고친 것도 전환해야 출력에 나갑니다.");
  const double = box(p.projector.transition_on_double_click, "장면을 두 번 눌러 전환", (x, on) => {
    x.projector.transition_on_double_click = on;
  }, "장면 목록과 멀티뷰에서.");
  const stacked = box(p.vertical_layout, "세로 배치 (미리보기 위, 출력 아래)", (x, on) => {
    x.vertical_layout = on;
  });
  const labels = box(p.labels, "미리보기·출력 이름표 보이기", (x, on) => {
    x.labels = on;
  });
  const sync = () => {
    sources.input.disabled = !copy.input.checked;
  };
  sync();
  return [swap, copy, sources, double, stacked, labels].map((b) => b.node);
}

function openStudioOptions() {
  openModal({
    title: "스튜디오 모드 옵션",
    body: el("div", {}, ...studioOptionFields()),
    buttons: [{ label: "닫기", key: true }],
  });
}

// ── 그리기 ───────────────────────────────────────────────────────────

let listSig = "";
let quickSig = "";

export function renderTransitions(s) {
  const select = $("transition-kind");
  const sig = JSON.stringify(s.studio.transitions.map((t) => [t.name, t.kind]));
  if (sig !== listSig) {
    listSig = sig;
    select.replaceChildren(...s.studio.transitions.map((t) =>
      el("option", { value: t.name, text: t.name === t.kind_name ? t.name : `${t.name} · ${t.kind_name}` })));
    select.value = s.studio.current;
  }
  if (select.ownerDocument.activeElement !== select) select.value = s.studio.current;
  const current = infoOf(s.studio.current);
  const time = $("transition-ms");
  if (time.ownerDocument.activeElement !== time) time.value = s.transition.ms;
  time.disabled = untimed(current);
  $("transition-props").disabled = !current?.configurable;
  $("transition-rename").disabled = !current?.configurable;
  $("transition-remove").disabled = !current?.configurable;

  const on = s.program != null;
  const prefs = studio.prefs;
  // 방송 화면 칸: 세로 배치와 이름표. renderStage 가 class 를 다시 쓴 뒤에 덧붙인다.
  const screens = $("screens");
  screens.classList.toggle("stacked", on && !!prefs?.vertical_layout);
  screens.classList.toggle("no-labels", on && prefs?.labels === false);
  const tools = $("studio-tools");
  tools.hidden = !on;
  const takeMs = $("take-ms");
  takeMs.hidden = !on;
  $("take-ms-unit").hidden = !on;
  if (!on) return;

  // 사본을 내보내는 중이면 같은 장면이어도 넘겨야 고친 것이 출력에 나간다.
  const copies = s.studio.options.duplicate_scene;
  const next = s.current !== s.program;
  $("take").disabled = !(next || copies || s.studio.black);
  $("edit-badge").textContent = "미리보기";
  $("monitor-badge").textContent = s.studio.black ? "출력 · 검은 화면" : "출력";
  $("stage-tip").textContent = copies
    ? "미리보기에서 고친 것은 전환해야 출력에 나갑니다"
    : next ? "공유 소스와 믹서는 즉시 반영" : "현재 편집이 출력에 반영됩니다";
  if (document.activeElement !== takeMs) takeMs.value = s.transition.ms;
  takeMs.disabled = untimed(current);

  const bar = $("tbar");
  if (!dragging) bar.value = s.studio.tbar_active ? s.studio.tbar : 0;
  const sigQuick = JSON.stringify([s.studio.quick, s.studio.transitions.map((t) => [t.name, t.kind, t.fixed]), s.studio.black]);
  if (sigQuick !== quickSig) {
    quickSig = sigQuick;
    $("quick-list").replaceChildren(...s.studio.quick.map((q) =>
      el("button", {
        class: `btn quick${q.fade_to_black && s.studio.black ? " is-on" : ""}`, type: "button", text: quickLabel(q),
        title: q.fade_to_black ? "화면을 검게 넘깁니다. 다시 누르면 돌아옵니다." : "이 전환으로 미리보기 장면을 출력으로 넘깁니다.",
        onclick: () => app.call("quick_transition_run", { id: q.id }).then(app.afterSelection),
      })));
  }
}

// ── 연결 ─────────────────────────────────────────────────────────────

export function initTransitions() {
  const select = $("transition-kind");
  select.addEventListener("change", () => app.call("transitions_select", { name: select.value }));
  $("transition-ms").addEventListener("change", (e) => app.call("transitions_duration", { ms: ms(e.target.value) }));
  $("transition-props").addEventListener("click", () => select.value && openTransitionProps(select.value));
  $("transition-add").addEventListener("click", addTransition);
  $("transition-rename").addEventListener("click", renameTransition);
  $("transition-remove").addEventListener("click", removeTransition);

  // 전환 단추 옆의 길이 칸.
  $("take").before(
    el("input", {
      id: "take-ms", type: "number", min: 0, max: MAX_MS, step: 50, hidden: true, title: "전환에 걸리는 시간(ms)", "aria-label": "전환 시간(ms)",
      onchange: (e) => app.call("transitions_duration", { ms: ms(e.target.value) }),
    }),
    el("span", { id: "take-ms-unit", class: "stage-tip", text: "ms", hidden: true }),
  );

  const bar = el("input", {
    id: "tbar", type: "range", min: 0, max: T_BAR_MAX, step: 1, value: 0, "aria-label": "T 바",
    title: "끌어서 손으로 넘깁니다. 끝까지 밀고 놓으면 전환이 끝나고, 처음으로 되돌려 놓으면 없던 일이 됩니다.",
    oninput: (e) => {
      dragging = true;
      sendTbar(Number(e.target.value));
    },
    onchange: releaseTbar,
  });
  // 창 밖에서 손을 떼도 놓은 것으로 친다.
  onWorkspaceEvent("pointerup", () => dragging && setTimeout(releaseTbar, 0));
  $("studio-tools").append(
    el("div", { class: "tbar-row" }, el("span", { class: "unit", text: "T 바" }), bar),
    el("div", { class: "panel-head quick-head" },
      el("h2", { text: "빠른 전환" }),
      el("div", { class: "tools" },
        el("button", { class: "mini", type: "button", text: "✎", title: "빠른 전환 추가·삭제·길이", "aria-label": "빠른 전환 편집", onclick: openQuickEditor }),
        el("button", { class: "mini", type: "button", text: "옵션", title: "맞바꾸기, 장면 복제, 세로 배치 등", onclick: openStudioOptions }),
      ),
    ),
    el("div", { class: "quick-list", id: "quick-list" }),
  );
  onStudioPrefs(() => {
    if (state.snap) app.render();
  });
}
