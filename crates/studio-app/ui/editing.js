// 방송 화면의 편집 도구: 실행 취소, 복사·붙여넣기, 정렬, 변형, 묶음, 프로젝터, 스크린샷, 영상 재생 단추.
// 미리보기는 웹 위에 뜨는 창이라 그 위에 겹치는 메뉴는 가려진다. 그래서 전부 위쪽 바의 단추나 팝업으로 둔다.
import { $, el, invoke, listen, onWorkspaceEvent } from "./api.js";
import { confirmBox, choose, isModalOpen, openModal } from "./dialogs.js";
import { isDragging } from "./edit.js";
import { selection } from "./lists.js";
import { transformExtras } from "./editmore.js";
import { fillIcons, icon } from "./icons.js";
import { app, baseName, dirName, mmss, state, transitionKinds } from "./shared.js";
import { multiviewFields, projectorFields } from "./studio-settings.js";
import { BLENDS } from "./editmath.js";

/** Snapshot 을 돌려주는 편집 명령을 부르고, 고른 항목의 네모를 다시 맞춘다. */
async function edit(cmd, args = {}) {
  if (!(await app.call(cmd, args))) return false;
  await app.reselect();
  return true;
}

// ── 실행 취소, 복사·붙여넣기 ─────────────────────────────────────────

export function undo() {
  if (state.snap?.undo != null) edit("undo");
}

export function redo() {
  if (state.snap?.redo != null) edit("redo");
}

// 복사·복제·정렬은 고른 것 전부에 한다(lists.js 의 selection).
async function copyItem() {
  const ids = selection();
  if (!ids.length) return;
  if (await app.call("items_copy", { ids })) {
    app.say(ids.length > 1 ? `소스 ${ids.length}개를 복사했습니다. Ctrl+V 로 붙여 넣습니다.` : "복사했습니다. Ctrl+V 로 붙여 넣습니다.");
  }
}

/** `duplicate` 가 false 면 같은 소스를 함께 쓰고, true 면 소스까지 새로 만든다. */
function pasteItem(duplicate = false) {
  edit("item_paste", { duplicate });
}

function duplicateItem() {
  const ids = selection();
  if (ids.length) edit("items_duplicate", { ids });
}

// ── 정렬 ─────────────────────────────────────────────────────────────

function align(how) {
  const ids = selection();
  if (ids.length) edit("items_align", { ids, how });
}

// 셋 이상을 골랐으면 그것들만, 아니면 잠그지 않은 보이는 소스 전부의 사이를 같게 벌린다.
function distribute(horizontal) {
  edit("items_distribute_some", { ids: selection(), horizontal });
}

/** 고른 것 전부를 맞춘다: reset, fit, stretch, center, rot_cw, flip_h … (엔진의 arrange_item). */
export function arrange(how) {
  const ids = selection();
  if (ids.length) edit("items_arrange", { ids, how });
}

/** 고른 것 전부의 그리는 순서를 바꾼다: up, down, top, bottom. */
export function reorder(how) {
  const ids = selection();
  if (ids.length) edit("items_order", { ids, how });
}

/** 고른 소스 하나의 변형을 복사한다. */
export async function copyTransform() {
  const id = state.snap?.selected;
  if (id && selection().length <= 1 && (await app.call("transform_copy", { id }))) {
    app.say("변형을 복사했습니다. 다른 소스를 오른쪽 단추로 눌러 변형 → 변형 붙여넣기를 고르세요.");
  }
}

// ── 변형(수치 입력) ──────────────────────────────────────────────────

export async function openTransform() {
  const id = state.snap?.selected;
  if (!id) return;
  let t;
  let kinds;
  try {
    [t, kinds] = await Promise.all([invoke("item_transform", { id }), transitionKinds()]);
  } catch (e) {
    return app.fail(e);
  }

  const inputs = {};
  const shown = {};
  const whole = new Set(["crop_left", "crop_top", "crop_right", "crop_bottom", "show_ms", "hide_ms"]);
  const tidy = (v) => Math.round((Number(v) || 0) * 100) / 100;
  const num = (key, label, extra = {}) => {
    shown[key] = whole.has(key) ? Math.round(Number(t[key]) || 0) : tidy(t[key]);
    inputs[key] = el("input", { type: "number", step: whole.has(key) ? 1 : "any", ...extra, value: shown[key] });
    return el("label", { class: "field" }, el("span", { text: label }), inputs[key]);
  };
  const pick = (key, label, options) => {
    inputs[key] = el("select", {}, options.map(([value, text]) => el("option", { value, text })));
    const now = String(t[key] ?? "");
    if (!options.some(([value]) => value === now)) inputs[key].append(el("option", { value: now, text: now }));
    inputs[key].value = now;
    return el("label", { class: "field" }, el("span", { text: label }), inputs[key]);
  };
  const effects = [["", "없음"], ...kinds.filter((k) => k.id !== "cut_transition").map((k) => [k.id, k.name])];

  const keep = el("input", { type: "checkbox", checked: true });
  const error = el("p", { class: "msg is-error" });
  const more = transformExtras(id, t);
  const body = el("div", {},
    el("fieldset", { class: "group" },
      el("legend", { text: "위치와 크기 (방송 화면 화소)" }),
      el("div", { class: "grid4" },
        num("x", "가로 위치"), num("y", "세로 위치"),
        num("width", "너비", { min: 1 }), num("height", "높이", { min: 1 }),
      ),
      el("div", { class: "row row-gap" },
        el("label", { class: "check check-inline" }, keep, "가로세로 비율 지키기"),
        el("span", { class: "hint", text: `원본 크기 ${t.source_width}×${t.source_height}` }),
      ),
      el("div", { class: "grid4" }, num("rotation", "회전(도)", { min: -360, max: 360 })),
    ),
    el("fieldset", { class: "group" },
      el("legend", { text: "자르기 (원본 화소)" }),
      el("div", { class: "grid4" },
        num("crop_left", "왼쪽", { min: 0 }), num("crop_top", "위", { min: 0 }),
        num("crop_right", "오른쪽", { min: 0 }), num("crop_bottom", "아래", { min: 0 }),
      ),
    ),
    el("fieldset", { class: "group" },
      el("legend", { text: "겹치는 방식" }),
      pick("blend", "혼합 모드", BLENDS),
    ),
    el("fieldset", { class: "group" },
      el("legend", { text: "나타날 때와 사라질 때" }),
      el("div", { class: "grid2" },
        pick("show_kind", "나타날 때 효과", effects), num("show_ms", "길이(ms)", { min: 0, max: 10000, step: 50 }),
        pick("hide_kind", "사라질 때 효과", effects), num("hide_ms", "길이(ms)", { min: 0, max: 10000, step: 50 }),
      ),
      el("p", { class: "hint row-gap", text: "소스의 눈 단추로 보이기·숨기기를 바꿀 때 이 효과가 나옵니다." }),
    ),
    // 기준점, 뒤집기, 경계 상자, 크기 조절 필터, 혼합 방식, 효과 세부 설정, 변형 복사(editmore.js).
    ...more.nodes,
    error,
  );

  const ratio = t.height > 0 ? t.width / t.height : 0;
  inputs.width.addEventListener("input", () => {
    if (keep.checked && ratio && inputs.width.value !== "") inputs.height.value = tidy(Number(inputs.width.value) / ratio);
  });
  inputs.height.addEventListener("input", () => {
    if (keep.checked && ratio && inputs.height.value !== "") inputs.width.value = tidy(Number(inputs.height.value) * ratio);
  });

  openModal({
    title: "변형",
    wide: true,
    body,
    buttons: [
      { label: "취소" },
      {
        label: "적용", key: true,
        run: async () => {
          // 바꾼 값만 보낸다.
          const patch = {};
          for (const [key, input] of Object.entries(inputs)) {
            if (input.tagName === "SELECT") {
              if (input.value !== String(t[key] ?? "")) patch[key] = input.value;
              continue;
            }
            const value = whole.has(key) ? Math.round(Number(input.value)) : Number(input.value);
            if (input.value === "" || Number.isNaN(value)) {
              error.textContent = "숫자를 넣어 주세요.";
              input.focus();
              return false;
            }
            if (value !== shown[key]) patch[key] = value;
          }
          const extra = more.patch();
          if (!extra) {
            error.textContent = "경계 상자의 너비와 높이는 0보다 커야 합니다.";
            return false;
          }
          Object.assign(patch, extra);
          if (!Object.keys(patch).length) return;
          try {
            await invoke("item_transform_set", { id, patch });
            app.apply(await invoke("snapshot"));
            await app.reselect();
          } catch (e) {
            error.textContent = String(e);
            return false;
          }
        },
      },
    ],
  });
}

// ── 스크린샷 ─────────────────────────────────────────────────────────

export async function screenshot() {
  try {
    const path = await invoke("screenshot");
    app.say(`스크린샷 저장 · ${baseName(path)}`, false, {
      label: "폴더 열기",
      run: () => invoke("open_folder", { path: dirName(path) }).catch(app.fail),
    });
  } catch (e) {
    app.fail(e);
  }
}

// ── 프로젝터 ─────────────────────────────────────────────────────────

async function openProjector() {
  const s = state.snap;
  let screens = [];
  try {
    screens = await invoke("monitors");
  } catch (e) {
    return app.fail(e);
  }
  const kind = el("select", {},
    el("option", { value: "program", text: "출력 화면 (시청자가 보는 화면)" }),
    el("option", { value: "preview", text: "편집 화면" }),
    s.vertical ? el("option", { value: "vertical", text: "세로 화면" }) : null,
    el("option", { value: "scene", text: "장면 하나" }),
    el("option", { value: "multiview", text: "멀티뷰 (장면 여러 개를 한눈에)" }),
  );
  const scene = el("select", {}, s.scenes.map((name, idx) => el("option", { value: String(idx), text: name })));
  scene.value = String(s.current);
  const sceneField = el("label", { class: "field", hidden: true }, el("span", { text: "보여 줄 장면" }), scene);
  kind.addEventListener("change", () => {
    sceneField.hidden = kind.value !== "scene";
  });
  const where = el("select", {},
    el("option", { value: "", text: "창으로 띄우기" }),
    screens.map((m) => el("option", {
      value: String(m.index),
      text: `전체 화면 · ${m.name || `모니터 ${m.index + 1}`} (${m.width}×${m.height})${m.primary ? " · 주 모니터" : ""}`,
    })),
  );
  const error = el("p", { class: "msg is-error" });
  const open = s.projectors ?? 0;

  const buttons = [];
  if (open > 0) {
    buttons.push({
      label: `열린 프로젝터 모두 닫기 (${open}개)`, danger: true,
      run: async () => {
        try {
          app.apply(await invoke("projector_close"));
        } catch (e) {
          error.textContent = String(e);
          return false;
        }
      },
    });
  }
  buttons.push({ label: "취소" });
  buttons.push({
    label: "열기", key: true,
    run: async () => {
      try {
        app.apply(await invoke("projector_open", {
          kind: kind.value,
          monitor: where.value === "" ? null : Number(where.value),
          scene: kind.value === "scene" ? Number(scene.value) : null,
        }));
      } catch (e) {
        error.textContent = String(e);
        return false;
      }
    },
  });

  openModal({
    title: "프로젝터",
    body: el("div", {},
      el("p", { class: "note", text: "방송 화면을 다른 모니터나 따로 뜬 창에 크게 띄웁니다. 전체 화면 프로젝터는 Esc 를 누르거나 두 번 눌러 닫습니다. 멀티뷰에서 장면을 누르면 그 장면으로 바뀝니다." }),
      el("label", { class: "field" }, el("span", { text: "띄울 화면" }), kind),
      sceneField,
      el("label", { class: "field" }, el("span", { text: "띄울 곳" }), where),
      error,
      // 커서 숨기기·항상 위·멀티뷰 배치 등. 고르는 대로 바로 저장되고 열려 있는 프로젝터에도 먹는다.
      el("details", { class: "more" },
        el("summary", { text: "프로젝터·멀티뷰 옵션" }),
        ...projectorFields(),
        el("div", { class: "sep" }),
        ...multiviewFields(),
        el("p", { class: "hint", text: "프로젝터 창을 오른쪽 단추로 누르면 창↔전체 화면, 항상 위, 닫기를 고를 수 있습니다." }),
      ),
    ),
    buttons,
  });
}

// ── 묶음 ─────────────────────────────────────────────────────────────

async function groupOrUngroup() {
  const s = state.snap;
  const picked = s.items.find((it) => it.id === s.selected);
  if (picked?.group) {
    if (await confirmBox("묶음 풀기", `'${picked.name}' 묶음을 풉니다. 안에 든 소스는 장면에 그대로 남습니다.`, "풀기")) {
      edit("item_ungroup", { id: picked.id });
    }
    return;
  }
  const loose = s.items.filter((it) => !it.group);
  if (!loose.length) return app.say("묶을 소스가 없습니다.", true);

  const boxes = loose.map((it) => ({
    it,
    // 여럿을 골라 두었으면 그것들이 미리 체크되어 나온다.
    input: el("input", { type: "checkbox", checked: selection().includes(it.id) }),
  }));
  const name = el("input", { type: "text", value: "묶음", spellcheck: false });
  const error = el("p", { class: "msg is-error" });
  openModal({
    title: "소스 묶기",
    body: el("div", {},
      el("p", { class: "note", text: "고른 소스를 한 덩어리로 묶어 함께 옮기고 숨깁니다. 묶음 안에 묶음은 넣을 수 없습니다." }),
      el("label", { class: "field" }, el("span", { text: "묶음 이름" }), name),
      el("div", { class: "pick-list" }, boxes.map(({ it, input }) => el("label", { class: "check" }, input, it.name))),
      error,
    ),
    buttons: [
      { label: "취소" },
      {
        label: "묶기", key: true,
        run: async () => {
          const ids = boxes.filter((b) => b.input.checked).map((b) => b.it.id);
          if (!ids.length) {
            error.textContent = "묶을 소스를 하나 이상 골라 주세요.";
            return false;
          }
          try {
            app.apply(await invoke("item_group", { ids, name: name.value.trim() || "묶음" }));
            await app.reselect();
          } catch (e) {
            error.textContent = String(e);
            return false;
          }
        },
      },
    ],
  });
}

// ── 장면 안에 장면 ───────────────────────────────────────────────────

/** 다른 장면을 지금 장면 안에 소스로 넣는다. */
export async function addSceneSource() {
  const s = state.snap;
  const others = s.scenes.map((name, idx) => ({ id: idx, name })).filter((c) => c.id !== s.current);
  if (!others.length) return app.say("넣을 다른 장면이 없습니다. 장면을 먼저 하나 더 만들어 주세요.", true);
  const picked = await choose("넣을 장면 고르기", others, "고른 장면이 통째로 지금 장면 안에 소스 하나로 들어갑니다. 그 장면을 고치면 여기에도 바로 반영됩니다.");
  if (picked) edit("scene_source_add", { idx: picked.id });
}

// ── 영상·음악 파일 재생 단추 ─────────────────────────────────────────

const MEDIA_STATES = {
  playing: "재생 중", paused: "일시정지", stopped: "정지", ended: "끝남",
  opening: "여는 중", buffering: "불러오는 중", error: "오류", none: "",
};

/**
 * 소스 설정 칸 위에 놓는 재생 단추 줄. 조작할 수 없는 소스면 안 보인다.
 * 칸에 붙어 있는 동안만 1초마다 상태를 읽고, 떼어지면 스스로 멈춘다.
 */
export function createMediaBar(uuid) {
  let media = null;
  let seeking = false;
  const toggle = el("button", { class: "mini", type: "button", onclick: () => act(media?.state === "playing" ? "pause" : "play") });
  const restart = el("button", { class: "mini", type: "button", title: "처음부터", "aria-label": "처음부터", onclick: () => act("restart") }, icon("restart"));
  const stop = el("button", { class: "mini", type: "button", title: "정지", "aria-label": "정지", onclick: () => act("stop") }, icon("stop"));
  const time = el("span", { class: "media-time" });
  const seek = el("input", { type: "range", min: 0, max: 0, step: 100, value: 0, title: "재생 위치", "aria-label": "재생 위치" });
  // 재생 목록이 있는 소스(VLC 비디오 소스)에는 이전·다음 곡 단추를 붙인다.
  const kind = (state.snap?.items ?? []).flatMap((it) => [it, ...(it.children ?? [])]).find((it) => it.uuid === uuid)?.kind;
  const listed = kind === "vlc_source";
  const previous = el("button", { class: "mini", type: "button", title: "이전 항목", "aria-label": "이전 항목", hidden: !listed, onclick: () => act("previous") }, icon("next"));
  previous.firstElementChild?.style.setProperty("transform", "scaleX(-1)");
  const next = el("button", { class: "mini", type: "button", title: "다음 항목", "aria-label": "다음 항목", hidden: !listed, onclick: () => act("next") }, icon("next"));
  const node = el("div", { class: "media-bar", hidden: true },
    el("div", { class: "media-row" }, previous, toggle, restart, stop, next, time),
    seek,
    el("div", { class: "sep" }),
  );

  function label(position) {
    const text = MEDIA_STATES[media.state] ?? "";
    time.textContent = `${mmss(position)} / ${mmss(media.duration_ms)}${text ? ` · ${text}` : ""}`;
  }

  function show(next) {
    media = next;
    node.hidden = !media.controllable;
    if (!media.controllable) return;
    const playing = media.state === "playing";
    toggle.replaceChildren(icon(playing ? "pause" : "play"));
    toggle.title = playing ? "일시정지" : "재생";
    toggle.setAttribute("aria-label", toggle.title);
    seek.disabled = !(media.duration_ms > 0);
    if (!seeking) {
      seek.max = Math.max(0, media.duration_ms);
      seek.value = media.time_ms;
      label(media.time_ms);
    }
  }

  async function act(action, value = null) {
    try {
      show(await invoke("media_action", { uuid, action, value }));
    } catch (e) {
      app.fail(e);
    }
  }

  async function poll() {
    if (state.page !== "live" || document.hidden) return;
    try {
      show(await invoke("media_state", { uuid }));
    } catch {
      node.hidden = true;
    }
  }

  seek.addEventListener("pointerdown", () => {
    seeking = true;
  });
  seek.addEventListener("input", () => {
    seeking = true;
    if (media) label(Number(seek.value));
  });
  seek.addEventListener("change", async () => {
    await act("seek", Math.round(Number(seek.value)));
    seeking = false;
  });
  seek.addEventListener("pointerup", () => setTimeout(() => (seeking = false), 400));

  poll();
  const timer = setInterval(() => {
    if (!node.isConnected) return clearInterval(timer);
    poll();
  }, 1000);
  return node;
}

// ── 그리기, 연결 ─────────────────────────────────────────────────────

function setButton(id, disabled, title) {
  const node = $(id);
  node.disabled = disabled;
  if (title) {
    node.title = title;
    node.setAttribute("aria-label", title);
  }
}

/** Snapshot 이 올 때마다 단추의 켜짐·꺼짐만 고친다(다시 만들지 않는다). */
export function renderTools(s) {
  const one = !!s.selected;
  setButton("tb-undo", s.undo == null, s.undo ? `실행 취소: ${s.undo} (Ctrl+Z)` : "실행 취소 (Ctrl+Z)");
  setButton("tb-redo", s.redo == null, s.redo ? `다시 실행: ${s.redo} (Ctrl+Y)` : "다시 실행 (Ctrl+Y)");
  for (const b of $("arrange").querySelectorAll("[data-need]")) b.disabled = !one;
  $("tb-dist-h").disabled = s.items.length < 3;
  $("tb-dist-v").disabled = s.items.length < 3;

  const safe = !!s.safe_area;
  $("tb-safe").setAttribute("aria-pressed", String(safe));
  $("tb-safe").classList.toggle("is-on", safe);

  const open = s.projectors ?? 0;
  $("tb-projector").classList.toggle("is-on", open > 0);
  $("tb-projector").title = open > 0 ? `프로젝터 (${open}개 열림)` : "프로젝터 (다른 모니터·창에 띄우기)";

  $("scene-up").disabled = s.current <= 0;
  $("scene-down").disabled = s.current >= s.scenes.length - 1;

  const picked = s.items.find((it) => it.id === s.selected);
  const group = $("item-group");
  group.title = picked?.group ? "묶음 풀기" : "소스 묶기";
  group.setAttribute("aria-label", group.title);
  group.classList.toggle("is-on", !!picked?.group);
  group.disabled = !s.items.length;
}

// 글자를 넣는 칸에서는 편집 단축키를 가로채지 않는다.
function typing(target) {
  if (!target?.tagName) return false;
  if (target.isContentEditable || target.tagName === "TEXTAREA" || target.tagName === "SELECT") return true;
  return target.tagName === "INPUT" && !["range", "checkbox", "radio", "button"].includes(target.type);
}

export function initEditing() {
  fillIcons();

  $("tb-undo").addEventListener("click", undo);
  $("tb-redo").addEventListener("click", redo);
  $("tb-copy").addEventListener("click", copyItem);
  $("tb-paste").addEventListener("click", (e) => pasteItem(e.shiftKey));
  $("tb-dup").addEventListener("click", duplicateItem);
  for (const b of $("arrange").querySelectorAll("[data-align]")) {
    b.addEventListener("click", () => align(b.dataset.align));
  }
  $("tb-dist-h").addEventListener("click", () => distribute(true));
  $("tb-dist-v").addEventListener("click", () => distribute(false));
  $("tb-transform").addEventListener("click", openTransform);
  $("tb-safe").addEventListener("click", () => app.call("safe_area", { on: !state.snap.safe_area }));
  $("tb-shot").addEventListener("click", screenshot);
  $("tb-projector").addEventListener("click", openProjector);

  $("scene-dup").addEventListener("click", () => app.call("scene_duplicate", { idx: state.snap.current }).then(app.afterSelection));
  $("scene-up").addEventListener("click", () => app.call("scene_move", { idx: state.snap.current, up: true }));
  $("scene-down").addEventListener("click", () => app.call("scene_move", { idx: state.snap.current, up: false }));
  $("item-group").addEventListener("click", groupOrUngroup);

  // 창에 포커스가 있고, 글자 입력 중이 아니고, 팝업이 없을 때만 듣는다.
  // 한글 입력 상태에서도 되도록 글자(e.key)가 아니라 자판 자리(e.code)를 본다.
  onWorkspaceEvent("keydown", (e) => {
    if (!e.ctrlKey || e.altKey || e.metaKey) return;
    if (!state.snap || state.page !== "live" || isModalOpen() || isDragging() || typing(e.target)) return;
    if (e.code === "KeyZ") {
      e.preventDefault();
      if (e.shiftKey) redo();
      else undo();
    } else if (e.code === "KeyY") {
      e.preventDefault();
      redo();
    } else if (e.code === "KeyC" && e.shiftKey) {
      // OBS 와 같은 변형 단축키: Ctrl+Shift+C 변형 복사, Ctrl+E 변형 편집, Ctrl+R 초기화,
      // Ctrl+F 화면에 맞추기, Ctrl+S 화면에 늘리기, Ctrl+화살표·Home·End 순서.
      e.preventDefault();
      copyTransform();
    } else if (e.code === "KeyE" && !e.shiftKey) {
      e.preventDefault();
      openTransform();
    } else if ((e.code === "KeyR" || e.code === "KeyF" || e.code === "KeyS") && !e.shiftKey) {
      e.preventDefault();
      arrange({ KeyR: "reset", KeyF: "fit", KeyS: "stretch" }[e.code]);
    } else if (["ArrowUp", "ArrowDown", "Home", "End"].includes(e.key) && !e.shiftKey) {
      e.preventDefault();
      reorder({ ArrowUp: "up", ArrowDown: "down", Home: "top", End: "bottom" }[e.key]);
    } else if (e.code === "KeyC") {
      // 알림 줄의 글자를 긁어 둔 상태면 글자 복사를 그대로 둔다.
      if (String(e.currentTarget.getSelection() ?? "")) return;
      e.preventDefault();
      copyItem();
    } else if (e.code === "KeyV") {
      e.preventDefault();
      pasteItem(e.shiftKey);
    } else if (e.code === "KeyD") {
      e.preventDefault();
      duplicateItem();
    }
  });

  // 멀티뷰에서 장면을 누르는 등 엔진 쪽에서 상태가 바뀌면 알려 준다.
  listen("engine-changed", async () => {
    if (isDragging()) return;
    try {
      app.apply(await invoke("snapshot"));
      await app.reselect();
    } catch {
      // 창을 닫는 중이면 넘어간다.
    }
  });

  // 녹화가 끝난 뒤 mkv 를 mp4 로 옮겨 담는 일은 뒤에서 한다. 끝나면 알려 준다.
  listen("remux-done", (e) => {
    const { path, error } = e.payload ?? {};
    if (error) {
      app.say(`mp4 로 옮겨 담지 못했습니다: ${error}`, true);
    } else if (path) {
      app.say(`mp4 로 옮겨 담았습니다 · ${baseName(path)}`, false, {
        label: "폴더 열기",
        run: () => invoke("open_folder", { path: dirName(path) }).catch(app.fail),
      });
    }
  });
}
