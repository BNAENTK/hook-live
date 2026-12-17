// 화면과 엔진을 잇는다. 엔진 명령은 Rust(src/main.rs)에 있다.
import { $, el, invoke, listen } from "./api.js";
import { ask, choose, confirmBox, isModalOpen, onModalChange, openModal } from "./dialogs.js";
import { createPropsForm } from "./forms.js";
import { initEdit, isDragging, refreshBox, selectedId, setBox } from "./edit.js";
import { YUKKE_OVERLAYS, yukkeUrl } from "./yukke.js";
import { clock, inspectBroadcast, outputStatus } from "./broadcast.js";
import { icon } from "./icons.js";
import { app, state, transitionKinds } from "./shared.js";
import { addSceneSource, createMediaBar, initEditing, renderTools, screenshot } from "./editing.js";
import { audioExtras, initOutputs, renderOutputs, syncAutoScene } from "./outputs.js";
import { initSettings, openSettings } from "./settings.js";
import { initPlatforms, openPlatforms, renderViewers } from "./platforms.js";
import { initDecor, openDecor, renderDecor } from "./decor.js";

const preview = $("preview");
const wrap = preview.parentElement;
const monitor = $("monitor");
const theme = $("theme");
function setTheme(dark) {
  document.documentElement.classList.toggle("dark", dark);
  theme.setAttribute("aria-pressed", String(dark));
  theme.textContent = dark ? "라이트 모드" : "다크 모드";
  localStorage.setItem("theme", dark ? "dark" : "light");
}
setTheme(localStorage.getItem("theme") === "dark");
theme.onclick = () => setTheme(!document.documentElement.classList.contains("dark"));

// ── 알림 줄 ──────────────────────────────────────────────────────────

function say(text, isError = false, action = null) {
  const msg = $("msg");
  msg.textContent = text;
  msg.classList.toggle("is-error", isError);
  if (action) msg.append(el("button", { class: "link", type: "button", text: action.label, onclick: action.run }));
}

const fail = (e) => say(String(e), true);

/** 엔진 명령을 부르고, 돌아온 상태로 화면을 다시 그린다. */
async function call(cmd, args = {}) {
  try {
    apply(await invoke(cmd, args));
    return true;
  } catch (e) {
    fail(e);
    return false;
  }
}

function canvas() {
  const s = state.snap;
  if (!s) return { width: 1920, height: 1080 };
  return s.layout === "vertical" && s.vertical ? s.vertical : s.video;
}

// ── 미리보기 자리 ────────────────────────────────────────────────────

// 방송 화면 비율을 지키면서 남는 자리에 가장 크게 넣는다.
function fitPreview() {
  if (state.page !== "live" || isModalOpen()) return;
  fitSurface(preview, canvas());
  const s = state.snap;
  if (s && !$("monitor-screen").hidden) {
    fitSurface(monitor, s.program != null ? canvas() : s.layout === "vertical" ? s.video : s.vertical);
  } else if (rects.has(monitor)) {
    rects.delete(monitor);
    invoke("set_preview_rect", { monitor: true, x: 0, y: 0, width: 0, height: 0 }).catch(fail);
  }
}

function fitSurface(node, { width, height }) {
  const box = node.parentElement.getBoundingClientRect();
  if (box.width < 2 || box.height < 2) return;
  const k = Math.min(box.width / width, box.height / height);
  node.style.setProperty("--pw", Math.floor(width * k) + "px");
  node.style.setProperty("--ph", Math.floor(height * k) + "px");
  syncPreview(node);
}

// 미리보기 자리를 엔진에 알린다. 엔진은 실제 화소 단위를 쓴다.
const rects = new Map();
function syncPreview(node) {
  const r = node.getBoundingClientRect();
  const s = window.devicePixelRatio || 1;
  const rect = {
    monitor: node === monitor,
    x: Math.round(r.left * s),
    y: Math.round(r.top * s),
    width: Math.round(r.width * s),
    height: Math.round(r.height * s),
  };
  const sig = JSON.stringify(rect);
  if (sig === rects.get(node) || !rect.width || !rect.height) return;
  rects.set(node, sig);
  invoke("set_preview_rect", rect).catch(e => { rects.delete(node); fail(e); });
}

// 팝업이 떠 있거나 다른 화면을 볼 때는 미리보기 창을 숨긴다.
function syncVisibility() {
  const on = state.page === "live" && !isModalOpen();
  $("preview-hidden").hidden = on;
  invoke("show_preview", { on }).catch(() => {});
  if (on) requestAnimationFrame(() => fitPreview());
}

new ResizeObserver(fitPreview).observe(wrap);
new ResizeObserver(fitPreview).observe(monitor.parentElement);
window.addEventListener("resize", fitPreview);
onModalChange(syncVisibility);

// ── 그리기 ───────────────────────────────────────────────────────────

function apply(snap) {
  const sizeChanged = !state.snap || JSON.stringify(canvas()) !== JSON.stringify(canvasOf(snap))
    || state.snap.layout !== snap.layout || state.snap.program !== snap.program || !!state.snap.vertical !== !!snap.vertical;
  state.snap = snap;
  render();
  if (sizeChanged) fitPreview();
  if (snap.saved_clip) {
    const dir = snap.saved_clip.replace(/[\\/][^\\/]*$/, "");
    say("클립 저장 완료 · " + snap.saved_clip.slice(dir.length + 1), false,
      { label: "폴더 열기", run: () => invoke("open_folder", { path: dir }).catch(fail) });
  }
  if (snap.notice) say(snap.notice, true);
}

function canvasOf(s) {
  return s.layout === "vertical" && s.vertical ? s.vertical : s.video;
}

const history = [];
let lastSample = -Infinity;
function renderStage(s) {
  const studio = s.program != null;
  const dual = !studio && !!s.vertical && state.dual;
  const next = studio && s.current !== s.program;
  $("studio").setAttribute("aria-pressed", String(studio));
  $("dual").hidden = studio || !s.vertical;
  $("dual").setAttribute("aria-pressed", String(dual));
  $("monitor-screen").hidden = !studio && !dual;
  $("screens").className = "screens" + (studio ? " studio" : dual ? " dual " + s.layout : "");
  $("edit-badge").textContent = studio ? (next ? "대기" : "출력과 동일") : "편집";
  $("edit-name").textContent = s.scenes[s.current] + (s.vertical ? s.layout === "vertical" ? " · 세로" : " · 기본" : "");
  $("monitor-badge").textContent = studio ? "출력" : s.layout === "vertical" ? "기본" : "세로";
  $("monitor-name").textContent = s.scenes[s.program ?? s.current];
  $("stage-tip").textContent = studio ? next ? "공유 소스와 믹서는 즉시 반영" : "현재 편집이 출력에 반영됩니다" : "장면 선택 시 바로 전환";
  $("take").hidden = !studio;
  $("take").disabled = !next;
  const status = outputStatus(s, state.targets);
  $("health").textContent = status;
  $("health").classList.toggle("warn", s.streaming && status !== "송출 중");
  $("video-rate").textContent = s.stats.fps.toFixed(1) + " fps" + (s.streaming ? " · " + s.stats.kbps.toLocaleString() + " kbps" : "");
  $("dropped").textContent = s.streaming ? "손실 " + s.stats.dropped + " 프레임" : "";
  $("dropped").classList.toggle("warn", s.stats.dropped > 0);
  $("trend").hidden = !s.streaming;
  const now = performance.now();
  if (!s.streaming) { history.length = 0; lastSample = -Infinity; }
  else if (now - lastSample >= 900) {
    lastSample = now;
    history.push([now, s.stats.kbps]);
    while (history[0][0] < now - 60000) history.shift();
    const peak = Math.max(1, ...history.map(p => p[1]));
    $("rate-line").setAttribute("points", history.map(([t, rate]) =>
      (120 - (now - t) / 500) + "," + (22 - rate / peak * 20)).join(" "));
  }
}

$("studio").onclick = () => call("studio_mode", { on: state.snap.program == null }).then(afterSelection);
$("dual").onclick = () => {
  state.dual = !state.dual;
  localStorage.setItem("dual", state.dual ? "on" : "off");
  renderStage(state.snap);
  fitPreview();
};
$("take").onclick = () => call("take_scene").then(afterSelection);

function render() {
  const s = state.snap;
  renderStage(s);
  $("engine-info").textContent = `OBS 엔진 ${s.obs_version}`;
  const size = canvas();
  $("chip-video").textContent = `${size.width}×${size.height} · ${s.video.fps}fps`;

  $("chip-rec").hidden = !s.recording;
  $("chip-rec").textContent = (s.dual_recording ? "동시 녹화 " : s.record_layout === "vertical" ? "세로 녹화 " : "녹화 ") + clock(s.record_seconds);
  $("chip-live").hidden = !s.streaming;
  $("chip-live").textContent = outputStatus(s, state.targets) + " " + clock(s.stream_seconds);
  $("rec-layout").hidden = !s.vertical;
  if (!s.vertical || s.recording) $("rec-layout").value = s.dual_recording ? "both" : s.record_layout || "main";
  const replay = !!s.replay_seconds;
  for (const [id, active, text] of [
    ["btn-camera", s.camera_active, s.camera_active ? "가상 카메라 중지" : "가상 카메라 시작"],
    ["btn-replay", replay, replay ? "다시보기 끄기" : "다시보기 켜기"],
  ]) {
    const node = $(id);
    node.classList.toggle("is-on", active);
    node.setAttribute("aria-pressed", String(active));
    node.disabled = state.outputBusy || (id === "btn-replay" && s.saving_clip);
    node.textContent = text;
  }
  $("btn-clip").disabled = !replay || state.outputBusy || s.saving_clip;
  $("btn-clip").textContent = s.saving_clip ? "저장 중…" : "클립 저장";
  $("btn-clip").title = replay ? "최근 최대 " + s.replay_seconds + "초 클립 저장" : "다시보기를 켠 후 저장할 수 있습니다.";
  $("rec-layout").disabled = s.recording || state.recordingBusy;
  $("btn-add-target").disabled = s.streaming || state.starting;
  $("inspect").disabled = s.streaming || state.starting;

  const btnRec = $("btn-rec");
  btnRec.disabled = state.recordingBusy;
  btnRec.textContent = s.recording ? "녹화 중지" : "녹화 시작";
  btnRec.classList.toggle("is-on", s.recording);
  const btnLive = $("btn-live");
  btnLive.textContent = state.starting ? "연결 중…" : s.streaming ? "송출 중지" : "송출 시작";
  btnLive.disabled = state.starting;
  btnLive.classList.toggle("btn-key", !s.streaming);
  btnLive.classList.toggle("is-on", s.streaming);

  renderScenes();
  renderItems();
  renderMixer();
  renderTargets();
  renderTransition();

  $("layout-seg").hidden = !s.vertical;
  for (const b of $("layout-seg").querySelectorAll("button")) b.classList.toggle("is-on", b.dataset.layout === s.layout);
  for (const b of $("arrange").querySelectorAll("[data-how]")) b.disabled = !s.selected;

  const one = s.selected !== 0;
  for (const id of ["item-props", "item-filters", "item-up", "item-down", "item-remove"]) $(id).disabled = !one;
  $("scene-remove").disabled = s.scenes.length <= 1 || s.program === s.current;

  // 새 모듈이 맡은 곳. 단추의 켜짐·꺼짐과 글자만 고치고 입력칸은 다시 만들지 않는다.
  renderTools(s);
  renderOutputs(s);
  renderViewers(s);
  renderDecor(s);
}

let sceneSignature = "";
function renderScenes() {
  const s = state.snap;
  const signature = JSON.stringify([s.scenes, s.current, s.program]);
  if (signature === sceneSignature) return;
  sceneSignature = signature;
  $("scenes").replaceChildren(
    ...s.scenes.map((name, idx) =>
      el("li", {
        class: idx === s.current ? "is-on" : "",
        tabIndex: 0, role: "button", "aria-pressed": String(idx === s.current),
        onkeydown: e => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            e.currentTarget.click();
          }
        },
        onclick: () => idx !== state.snap.current && call("scene_select", { idx }).then(afterSelection),
        ondblclick: () => renameScene(idx),
      }, el("span", { class: "name", text: name }),
      idx === s.program ? el("b", { class: "program-tag", text: "출력" }) : null),
    ),
  );
}

let itemSignature = "";
// 펼쳐 둔 묶음(항목 id). Snapshot 이 다시 와도 접히지 않게 따로 기억한다.
const openGroups = new Set();

function renderItems() {
  const s = state.snap;
  const signature = JSON.stringify([s.current, s.layout, s.selected, s.items, [...openGroups]]);
  if (signature === itemSignature) return;
  itemSignature = signature;
  $("items").replaceChildren(...s.items.flatMap(itemRows));
  if (!s.items.length) $("items").append(el("li", { class: "sub", text: "소스가 없습니다. ＋ 를 눌러 추가하세요." }));
}

// 항목 한 줄. 묶음이면 접고 펴는 단추가 붙고, 펼쳐 두었으면 안에 든 소스가 아래에 이어진다.
function itemRows(it) {
  const s = state.snap;
  const open = !!it.group && openGroups.has(it.id);
  const row = el("li", {
    class: it.id === s.selected ? "is-on" : "",
    onclick: () => selectItem(it.id),
    ondblclick: () => openDrawer(it.uuid),
  },
    it.group
      ? el("button", {
        class: "mini", type: "button", title: open ? "묶음 접기" : "묶음 펼치기", "aria-expanded": String(open),
        onclick: (e) => {
          e.stopPropagation();
          if (open) openGroups.delete(it.id);
          else openGroups.add(it.id);
          renderItems();
        },
      }, icon(open ? "chevDown" : "chevRight"))
      : null,
    el("button", {
      class: `mini${it.visible ? "" : " is-off"}`, type: "button", title: it.visible ? "숨기기" : "보이기",
      onclick: (e) => { e.stopPropagation(); call("item_visible", { id: it.id, on: !it.visible }); },
    }, icon(it.visible ? "eye" : "hidden")),
    el("button", {
      class: `mini${it.locked ? "" : " is-off"}`, type: "button", title: it.locked ? "잠금 풀기" : "잠그기(미리보기에서 안 잡힘)",
      onclick: (e) => { e.stopPropagation(); call("item_locked", { id: it.id, on: !it.locked }).then(refreshBox); },
    }, icon(it.locked ? "locked" : "unlocked")),
    el("span", { class: "name", text: it.name, title: it.name }),
    it.group ? el("span", { class: "sub", text: `묶음 ${it.children?.length ?? 0}` }) : null,
  );
  if (!open) return [row];
  const kids = (it.children ?? []).map((child) =>
    el("li", { class: "child", title: "두 번 누르면 설정을 엽니다", ondblclick: () => openDrawer(child.uuid) },
      el("button", {
        class: `mini${child.visible ? "" : " is-off"}`, type: "button", title: child.visible ? "숨기기" : "보이기",
        onclick: (e) => { e.stopPropagation(); call("child_visible", { group: it.id, id: child.id, on: !child.visible }); },
      }, icon(child.visible ? "eye" : "hidden")),
      el("span", { class: "name", text: child.name, title: child.name }),
    ));
  if (!kids.length) kids.push(el("li", { class: "child sub", text: "묶음이 비어 있습니다." }));
  return [row, ...kids];
}

// 믹서는 슬라이더를 끄는 중에 다시 만들면 손에서 빠진다. 목록이 같으면 값만 고친다.
let mixerSig = "";
const meters = new Map(); // uuid → { bar, shown }

function renderMixer() {
  const audio = state.snap.audio;
  const sig = JSON.stringify(audio.map((a) => [a.uuid, a.name]));
  if (sig !== mixerSig) {
    mixerSig = sig;
    meters.clear();
    $("mixer").replaceChildren(
      ...audio.map((a) => {
        const bar = el("i");
        meters.set(a.uuid, { bar, shown: -100, since: performance.now(), signal: -Infinity, peak: -Infinity });
        const db = el("span", { class: "db", "data-db": a.uuid });
        return el("li", { "data-uuid": a.uuid },
          el("span", { class: "name", text: a.name, title: a.name }),
          el("div", { class: "meter-box" },
            el("div", { class: "meter" }, bar),
            el("input", {
              type: "range", min: -60, max: 0, step: 0.5, value: a.db, title: "음량", "data-vol": a.uuid,
              oninput: (e) => {
                const value = Number(e.target.value);
                db.textContent = dbText(value);
                invoke("audio_volume", { uuid: a.uuid, db: value }).catch(fail);
              },
              onchange: () => call("commit"),
            }),
          ),
          db,
          el("button", {
            class: "mini", type: "button", "data-mute": a.uuid,
            onclick: () => call("audio_mute", { uuid: a.uuid, muted: !state.snap.audio.find((x) => x.uuid === a.uuid)?.muted }),
          }),
          el("button", { class: "mini", type: "button", text: "⚙", title: "설정·필터", onclick: () => openDrawer(a.uuid) }),
        );
      }),
    );
    if (!audio.length) $("mixer").append(el("li", { class: "hint", text: "소리 나는 소스가 없습니다." }));
  }
  for (const a of audio) {
    const slider = $("mixer").querySelector(`[data-vol="${a.uuid}"]`);
    if (slider && document.activeElement !== slider) slider.value = a.db;
    const db = $("mixer").querySelector(`[data-db="${a.uuid}"]`);
    if (db && document.activeElement !== slider) db.textContent = dbText(a.db);
    const mute = $("mixer").querySelector(`[data-mute="${a.uuid}"]`);
    if (mute && mute.dataset.muted !== String(a.muted)) {
      mute.dataset.muted = String(a.muted);
      mute.replaceChildren(icon(a.muted ? "muted" : "volume"));
      mute.title = a.muted ? "소리 켜기" : "소리 끄기";
      mute.classList.toggle("is-off", a.muted);
    }
  }
}

function dbText(db) {
  return db <= -60 ? "-∞ dB" : `${db.toFixed(1)} dB`;
}

function renderTargets() {
  const s = state.snap;
  const stateOf = (id) => s.live.find((l) => l.id === id);
  $("targets-empty").hidden = state.targets.length > 0;
  $("targets").replaceChildren(
    ...state.targets.map((t) => {
      const live = stateOf(t.id);
      const status = live
        ? live.state === "waiting"
          ? el("span", { class: "state", text: "지연 대기", title: "송출 지연 시간만큼 기다린 뒤 나갑니다" })
          : el("span", { class: `state ${live.state === "live" ? "is-live" : "is-bad"}`, text: live.state === "live" ? `${live.kbps.toLocaleString()}k` : "다시 연결" })
        : s.streaming && t.enabled ? el("span", { class: "state is-bad", text: "연결 실패" })
        : !t.has_key ? el("span", { class: "state is-bad", text: "키 없음" }) : null;
      return el("li", { onclick: () => !s.streaming && !state.starting && editTarget(t) },
        el("input", {
          type: "checkbox", checked: t.enabled, disabled: s.streaming || state.starting, title: "이 대상으로 송출",
          onclick: (e) => e.stopPropagation(),
          onchange: async (e) => {
            state.targets = await invoke("target_enable", { id: t.id, on: e.target.checked });
            renderTargets();
          },
        }),
        el("span", { class: "name", text: t.name, title: t.name }),
        s.vertical ? el("span", { class: "sub", text: t.layout === "vertical" ? "세로" : "가로" }) : null,
        status,
      );
    }),
  );
}

let transitionReady = false;
function renderTransition() {
  if (!transitionReady) return;
  const t = state.snap.transition;
  if (document.activeElement !== $("transition-kind")) $("transition-kind").value = t.kind;
  if (document.activeElement !== $("transition-ms")) $("transition-ms").value = t.ms;
  $("transition-ms").disabled = t.kind === "cut_transition";
}

// ── 장면 ─────────────────────────────────────────────────────────────

async function renameScene(idx) {
  const name = await ask("장면 이름 바꾸기", "이름", state.snap.scenes[idx]);
  if (name) call("scene_rename", { idx, name });
}

$("scene-add").addEventListener("click", async () => {
  const name = await ask("장면 추가", "이름", `장면 ${state.snap.scenes.length + 1}`);
  if (name) call("scene_add", { name }).then(afterSelection);
});
$("scene-rename").addEventListener("click", () => renameScene(state.snap.current));
$("scene-remove").addEventListener("click", async () => {
  const name = state.snap.scenes[state.snap.current];
  if (await confirmBox("장면 삭제", `'${name}' 장면을 지웁니다. 이 장면에만 있던 소스도 함께 사라집니다.`, "삭제")) {
    call("scene_remove", { idx: state.snap.current }).then(afterSelection);
  }
});

// 장면이나 화면 방향이 바뀌면 고른 것이 풀린다.
function afterSelection() {
  setBox(null);
  syncDrawerToSelection();
}

// 실행 취소·붙여넣기처럼 엔진이 고른 것을 바꿨을 수 있을 때 네모를 다시 읽는다.
async function reselect() {
  const id = state.snap?.selected ?? 0;
  try {
    setBox(id ? await invoke("item_box", { id }) : null);
  } catch {
    setBox(null);
  }
  syncDrawerToSelection();
}

// ── 소스 ─────────────────────────────────────────────────────────────

function itemById(id) {
  return state.snap.items.find((it) => it.id === id);
}

async function selectItem(id) {
  try {
    setBox(await invoke("item_select", { id }));
    state.snap.selected = selectedId();
    render();
    syncDrawerToSelection();
  } catch (e) {
    fail(e);
  }
}

// 종류마다 처음 넣어 줄 값. 없으면 OBS 기본값으로 만든다.
function firstSettings(kind) {
  const { width, height } = canvas();
  if (kind === "browser_source") return { url: "about:blank", width, height };
  if (kind === "text_gdiplus") return { text: "글자를 입력하세요", font: { face: "맑은 고딕", size: 96, flags: 0, style: "Regular" } };
  if (kind === "color_source") return { width, height };
  return null;
}

async function addSource(kind, name = "", settings = firstSettings(kind)) {
  try {
    const added = await invoke("source_add", { kind, name, settings });
    apply(added.snap);
    setBox(added.snap.selected ? await invoke("item_box", { id: added.snap.selected }) : null);
    return added.uuid;
  } catch (e) {
    fail(e);
    return null;
  }
}

$("item-add").addEventListener("click", async () => {
  const kinds = await invoke("source_kinds");
  // 다른 장면을 통째로 소스처럼 넣는 것은 종류가 아니라 따로 고르는 흐름이다.
  const scene = { id: "__scene", name: "다른 장면", hint: "장면 안에 장면 넣기" };
  const picked = await choose("소스 추가", state.snap.scenes.length > 1 ? [...kinds, scene] : kinds);
  if (!picked) return;
  if (picked.id === scene.id) return addSceneSource();
  const uuid = await addSource(picked.id);
  if (uuid) openDrawer(uuid);
});

$("item-props").addEventListener("click", () => {
  const it = itemById(state.snap.selected);
  if (it) openDrawer(it.uuid);
});
$("item-filters").addEventListener("click", () => {
  const it = itemById(state.snap.selected);
  if (it) openDrawer(it.uuid, "filters");
});
$("item-up").addEventListener("click", () => call("item_order", { id: state.snap.selected, how: "up" }));
$("item-down").addEventListener("click", () => call("item_order", { id: state.snap.selected, how: "down" }));
$("item-remove").addEventListener("click", () => removeItem(state.snap.selected));

async function removeItem(id) {
  const it = itemById(id);
  if (!it) return;
  if (!(await confirmBox("소스 삭제", `'${it.name}' 을(를) 이 장면에서 지웁니다.`, "삭제"))) return;
  setBox(null);
  await call("item_remove", { id });
  syncDrawerToSelection();
}

for (const b of $("arrange").querySelectorAll("[data-how]")) {
  b.addEventListener("click", async () => {
    const id = state.snap.selected;
    if (!id) return;
    try {
      setBox(await invoke("item_arrange", { id, how: b.dataset.how }));
    } catch (e) {
      fail(e);
    }
  });
}

for (const b of $("layout-seg").querySelectorAll("button")) {
  b.addEventListener("click", () => call("layout_set", { layout: b.dataset.layout }).then(afterSelection));
}

initEdit({
  canvas,
  onSelect: (id) => {
    state.snap.selected = id;
    render();
    syncDrawerToSelection();
  },
  onCommit: () => call("commit"),
  onOpen: (id) => {
    const it = itemById(id);
    if (it) openDrawer(it.uuid);
  },
  onRemove: removeItem,
  onError: fail,
});

// ── 소스 설정 칸 ─────────────────────────────────────────────────────

// 장면 항목, 묶음 안의 소스, 믹서의 소리 소스 가운데서 찾는다.
function findSource(uuid) {
  const s = state.snap;
  return s.items.find((x) => x.uuid === uuid)
    ?? s.items.flatMap((x) => x.children ?? []).find((x) => x.uuid === uuid)
    ?? s.audio.find((x) => x.uuid === uuid)
    ?? null;
}

function sourceName(uuid) {
  return findSource(uuid)?.name ?? "소스";
}

function openDrawer(uuid, tab = "props") {
  state.drawer?.form?.flush();
  state.drawer = { uuid, tab, form: null, filter: null };
  $("drawer").hidden = false;
  $("drawer").parentElement.classList.add("has-drawer");
  drawDrawer();
  fitPreview();
}

function closeDrawer() {
  if (!state.drawer) return;
  state.drawer.form?.flush();
  state.drawer = null;
  $("drawer").hidden = true;
  $("drawer").parentElement.classList.remove("has-drawer");
  // 비워야 재생 단추 줄의 1초 갱신이 멈춘다.
  $("drawer-body").replaceChildren();
  fitPreview();
}

// 고른 소스가 바뀌면 열려 있는 설정 칸도 따라간다. 소스가 사라졌으면 닫는다.
function syncDrawerToSelection() {
  if (!state.drawer) return;
  const s = state.snap;
  const it = itemById(s.selected);
  if (it && it.uuid !== state.drawer.uuid) return openDrawer(it.uuid, state.drawer.tab);
  if (!findSource(state.drawer.uuid)) closeDrawer();
}

async function drawDrawer() {
  const d = state.drawer;
  if (!d) return;
  $("drawer-title").textContent = sourceName(d.uuid);
  for (const b of $("drawer-tabs").querySelectorAll("button")) b.classList.toggle("is-on", b.dataset.tab === d.tab);
  const body = $("drawer-body");

  if (d.tab === "props") {
    const audio = state.snap.audio.find((a) => a.uuid === d.uuid);
    d.form = createPropsForm({
      load: () => invoke("source_props", { uuid: d.uuid }),
      update: (patch) => invoke("source_update", { uuid: d.uuid, patch }),
      click: (name) => invoke("source_button", { uuid: d.uuid, name }),
      onError: fail,
    });
    const extra = [];
    if (audio) {
      const select = el("select", { onchange: (e) => call("audio_monitor", { uuid: d.uuid, mode: Number(e.target.value) }) },
        el("option", { value: "0", text: "듣지 않음" }),
        el("option", { value: "1", text: "나만 듣기(방송에는 안 나감)" }),
        el("option", { value: "2", text: "듣기 + 방송" }),
      );
      select.value = String(audio.monitoring);
      extra.push(el("label", { class: "field" }, el("span", { text: "내 스피커로 듣기" }), select));
      const sync = el("input", {
        type: "number", min: -950, max: 20000, step: 1, value: audio.sync_ms,
        onchange: async () => {
          if (!sync.value || !sync.reportValidity() ||
              !await call("audio_sync", { uuid: d.uuid, ms: Number(sync.value) })) {
            sync.value = state.snap.audio.find(a => a.uuid === d.uuid)?.sync_ms ?? 0;
          }
        },
      });
      extra.push(el("label", { class: "field" }, el("span", { text: "오디오 싱크 보정 (ms)" }), sync,
        el("small", { class: "hint", text: " 양수로 늦추고 음수로 앞당깁니다." })));
      // 좌우 균형, 모노, 트랙, 눌러서 말하기
      extra.push(...audioExtras(d.uuid, audio));
      if (audio.global) {
        extra.push(el("button", {
          class: "btn btn-danger row-gap", type: "button", text: "이 소리 장치 삭제",
          onclick: async () => {
            if (await confirmBox("소리 장치 삭제", `'${audio.name}' 을(를) 믹서에서 지웁니다.`, "삭제")) {
              await call("audio_remove", { uuid: d.uuid });
              closeDrawer();
            }
          },
        }));
      }
      extra.push(el("div", { class: "sep" }));
    }
    // 영상·음악 파일 소스면 맨 위에 재생 단추 줄이 나온다(조작할 수 없는 소스면 스스로 숨는다).
    body.replaceChildren(createMediaBar(d.uuid), ...extra, d.form.node);
    return;
  }

  // 필터
  d.form = null;
  let filters = [];
  let kinds = [];
  try {
    [filters, kinds] = await Promise.all([invoke("filters", { uuid: d.uuid }), invoke("filter_kinds", { uuid: d.uuid })]);
  } catch (e) {
    fail(e);
  }
  if (state.drawer !== d) return;
  if (!filters.some((f) => f.uuid === d.filter)) d.filter = filters[0]?.uuid ?? null;

  const act = async (cmd, args) => {
    await call(cmd, { uuid: d.uuid, ...args });
    drawDrawer();
  };
  const list = el("ul", { class: "filter-list" },
    filters.map((f) =>
      el("li", { class: f.uuid === d.filter ? "is-on" : "", onclick: () => { d.filter = f.uuid; drawDrawer(); } },
        el("input", { type: "checkbox", checked: f.enabled, title: "켜기/끄기", onclick: (e) => e.stopPropagation(), onchange: (e) => act("filter_enable", { filter: f.uuid, on: e.target.checked }) }),
        el("span", { class: "name", text: f.name }),
        el("button", { class: "mini", type: "button", text: "▲", title: "먼저 적용", onclick: (e) => { e.stopPropagation(); act("filter_move", { filter: f.uuid, up: true }); } }),
        el("button", { class: "mini", type: "button", text: "▼", title: "나중에 적용", onclick: (e) => { e.stopPropagation(); act("filter_move", { filter: f.uuid, up: false }); } }),
        el("button", { class: "mini", type: "button", text: "－", title: "필터 삭제", onclick: (e) => { e.stopPropagation(); act("filter_remove", { filter: f.uuid }); } }),
      )),
  );
  const adder = el("select", {
    onchange: async (e) => {
      const kind = e.target.value;
      if (!kind) return;
      try {
        d.filter = await invoke("filter_add", { uuid: d.uuid, kind });
      } catch (err) {
        fail(err);
      }
      drawDrawer();
    },
  }, el("option", { value: "", text: "＋ 필터 추가…" }), kinds.map((k) => el("option", { value: k.id, text: `${k.name} (${k.hint})` })));

  const parts = [el("label", { class: "field" }, adder), list];
  if (!filters.length) parts.push(el("p", { class: "hint", text: "걸어 둔 필터가 없습니다. 크로마 키, 색 보정, 잡음 줄이기 같은 효과를 여기서 겁니다." }));
  if (d.filter) {
    const filter = d.filter;
    d.form = createPropsForm({
      load: () => invoke("filter_props", { uuid: d.uuid, filter }),
      update: (patch) => invoke("filter_update", { uuid: d.uuid, filter, patch }),
      click: () => invoke("filter_props", { uuid: d.uuid, filter }),
      onError: fail,
    });
    parts.push(el("div", { class: "sep" }), d.form.node);
  }
  body.replaceChildren(...parts);
}

$("drawer-close").addEventListener("click", closeDrawer);
$("drawer-rename").addEventListener("click", async () => {
  const d = state.drawer;
  if (!d) return;
  const name = await ask("이름 바꾸기", "이름", sourceName(d.uuid));
  if (name && (await call("source_rename", { uuid: d.uuid, name }))) $("drawer-title").textContent = name;
});
for (const b of $("drawer-tabs").querySelectorAll("button")) {
  b.addEventListener("click", () => {
    if (!state.drawer || state.drawer.tab === b.dataset.tab) return;
    state.drawer.form?.flush();
    state.drawer.tab = b.dataset.tab;
    drawDrawer();
  });
}

// ── 소리 ─────────────────────────────────────────────────────────────

$("audio-add").addEventListener("click", async () => {
  const picked = await choose("소리 장치 추가", [
    { id: "mic", name: "마이크", hint: "마이크, 오디오 인터페이스 입력" },
    { id: "desktop", name: "데스크톱 소리", hint: "스피커·헤드폰으로 나오는 소리" },
  ], "여기서 추가한 장치는 장면을 바꿔도 계속 켜져 있습니다. 장면마다 다른 소리는 소스 추가에서 넣으세요.");
  if (!picked) return;
  try {
    const added = await invoke("audio_add", { mic: picked.id === "mic" });
    apply(added.snap);
    openDrawer(added.uuid);
  } catch (e) {
    fail(e);
  }
});

// 소리 크기 표시. 올라갈 때는 바로, 내려갈 때는 천천히.
let lastMeterRead = 0;
setInterval(async () => {
  if (state.page !== "live" || document.hidden || !meters.size) return;
  let levels;
  try {
    levels = await invoke("levels");
  } catch {
    return;
  }
  const now = performance.now();
  for (const [uuid, m] of meters) {
    const db = levels[uuid] ?? -100;
    if (now - lastMeterRead > 1000) m.since = now;
    if (db > -60) m.signal = now;
    if (db >= -0.5) m.peak = now;
    const hot = now - m.peak < 2000;
    m.bar.parentElement.classList.toggle("hot", hot);
    m.shown = Math.max(db, m.shown - 2.5);
    const width = m.bar.parentElement.clientWidth;
    if (width && m.width !== width) {
      m.width = width;
      m.bar.style.backgroundSize = `${width}px 100%`;
    }
    m.bar.style.width = `${Math.max(0, Math.min(100, ((m.shown + 60) / 60) * 100))}%`;
  }
  lastMeterRead = now;
}, 70);

// ── 송출 대상 ────────────────────────────────────────────────────────

const PLATFORMS = [
  { id: "custom", name: "직접 입력", server: "", hint: "서버 주소(rtmp:// 또는 rtmps://)와 스트림 키를 넣습니다." },
  { id: "youtube", name: "유튜브", server: "rtmp://a.rtmp.youtube.com/live2", hint: "유튜브 스튜디오 › 라이브 스트리밍 › 스트림 키를 복사해 넣습니다." },
  { id: "twitch", name: "트위치", server: "rtmp://live.twitch.tv/app", hint: "크리에이터 대시보드 › 설정 › 방송 › 기본 스트림 키를 복사해 넣습니다." },
  { id: "tiktok", name: "틱톡", server: "", hint: "틱톡 LIVE 센터의 '스트림 설정'에 나오는 서버 URL 과 스트림 키를 그대로 붙여 넣습니다. 키는 방송마다 새로 나올 수 있습니다." },
  { id: "chzzk", name: "치지직", server: "", hint: "치지직 스튜디오 › 방송 설정에 나오는 스트림 URL 과 스트림 키를 붙여 넣습니다." },
  { id: "soop", name: "SOOP", server: "", hint: "SOOP 방송국 대시보드 › 방송 설정에 나오는 스트림 URL 과 스트림 키를 붙여 넣습니다." },
];

function editTarget(target = null) {
  const s = state.snap;
  const platform = el("select", {}, PLATFORMS.map((p) => el("option", { value: p.id, text: p.name })));
  const hint = el("p", { class: "note", text: PLATFORMS[0].hint });
  const center = el("button", { class: "link", type: "button", text: "TikTok LIVE 센터 열기 ↗", hidden: true,
    onclick: () => invoke("tiktok_center").catch(fail) });
  const login = el("button", { class: "link", type: "button", text: "TikTok 로그인 확인 ↗", hidden: true,
    onclick: async () => {
      login.disabled = true;
      loginNote.textContent = "브라우저에서 로그인 결과를 기다리는 중입니다.";
      try {
        await invoke("tiktok_login");
        loginNote.textContent = "계정 인증 확인 완료. 방송을 시작하려면 LIVE 센터의 서버 주소와 키가 필요합니다.";
      } catch (err) {
        loginNote.textContent = String(err);
      } finally {
        login.disabled = false;
      }
    } });
  const loginNote = el("p", { class: "note", role: "status", hidden: true });
  let loginAvailable = false;
  if (!target) invoke("tiktok_login_available").then(ready => {
    loginAvailable = ready;
    login.hidden = !ready || center.hidden;
  }).catch(() => {}); // Optional component. The existing LIVE Center path stays available.
  const name = el("input", { type: "text", value: target?.name ?? "", spellcheck: false });
  const server = el("input", { type: "text", value: target?.server ?? "", spellcheck: false, placeholder: "rtmp://…" });
  const key = el("input", { type: "password", value: "", autocomplete: "off", placeholder: target?.has_key ? "저장된 키를 그대로 씁니다. 바꿀 때만 입력" : "스트림 키" });
  const layout = el("select", {},
    el("option", { value: "main", text: `가로 화면 (${s.video.width}×${s.video.height})` }),
    s.vertical ? el("option", { value: "vertical", text: `세로 화면 (${s.vertical.width}×${s.vertical.height})` }) : null,
  );
  layout.value = target?.layout === "vertical" && s.vertical ? "vertical" : "main";
  const error = el("p", { class: "msg is-error" });

  platform.addEventListener("change", () => {
    const p = PLATFORMS.find((x) => x.id === platform.value);
    hint.textContent = p.hint;
    center.hidden = p.id !== "tiktok";
    login.hidden = !loginAvailable || center.hidden;
    loginNote.hidden = center.hidden;
    if (p.id === "tiktok" && s.vertical) layout.value = "vertical";
    if (p.id !== "custom") {
      server.value = p.server;
      key.value = "";
      if (!name.value.trim() || PLATFORMS.some((x) => x.name === name.value.trim())) name.value = p.name;
    }
  });

  const body = el("div", {},
    target ? null : el("label", { class: "field" }, el("span", { text: "플랫폼" }), platform),
    target ? null : hint,
    target ? null : center,
    target ? null : login,
    target ? null : loginNote,
    el("label", { class: "field" }, el("span", { text: "이름" }), name),
    el("label", { class: "field" }, el("span", { text: "서버 주소" }), server),
    el("label", { class: "field" }, el("span", { text: "스트림 키" }), key),
    el("label", { class: "field" }, el("span", { text: "보낼 화면" }), layout),
    s.vertical ? null : el("p", { class: "hint", text: "세로 화면으로 보내려면 설정 › 영상에서 '세로 화면도 함께 출력'을 켜세요." }),
    el("p", { class: "hint", text: "스트림 키는 이 PC 의 Windows 계정으로만 풀 수 있게 잠가서 저장합니다." }),
    error,
  );

  const buttons = [];
  if (target) {
    buttons.push({
      label: "삭제", danger: true,
      run: async () => {
        state.targets = await invoke("target_remove", { id: target.id });
        renderTargets();
      },
    });
  }
  buttons.push({ label: "취소" });
  buttons.push({
    label: "저장", key: true,
    run: async () => {
      try {
        state.targets = await invoke("target_save", {
          id: target?.id ?? null,
          name: name.value,
          server: server.value,
          key: key.value || null,
          layout: layout.value,
          enabled: target?.enabled ?? true,
        });
        renderTargets();
      } catch (e) {
        error.textContent = String(e);
        return false;
      }
    },
  });
  openModal({ title: target ? "송출 대상 고치기" : "송출 대상 추가", body, buttons });
}

$("btn-add-target").addEventListener("click", () => editTarget());

// ── 송출과 녹화 ──────────────────────────────────────────────────────

function checkBeforeLive() {
  const now = performance.now();
  const signals = new Map([...meters].map(([uuid, m]) => [uuid, {
    silent: now - lastMeterRead < 1000 && now - Math.max(m.since, m.signal) >= 5000,
    hot: now - m.peak < 5000,
  }]));
  const report = inspectBroadcast(state.snap, state.targets, state.prefs, signals);
  const body = el("div", { class: "checklist" },
    el("h3", { text: "출력 장면 · " + report.scene }),
    ...report.destinations.map(d => el("div", { class: "check-dest" },
      el("strong", { text: d.name }), el("span", { text: d.host }),
      el("b", { text: d.size + " · " + d.kbps.toLocaleString() + " kbps" }))),
    el("p", { class: "note", text: "설정 기준 총 업로드 약 " + (report.kbps / 1000).toFixed(2) + " Mbps · " + state.snap.video.fps + " fps" }),
    ...report.errors.map(text => el("p", { class: "check-error", text })),
    ...report.warnings.map(text => el("p", { class: "check-warn", text })),
    el("p", { class: "hint", text: "이 단계에서는 서버에 연결하지 않습니다. 소스의 실제 영상과 믹서 신호를 확인하세요." }),
  );
  return new Promise(resolve => {
    let accepted = false;
    const buttons = [{ label: "돌아가기" }];
    if (!report.errors.length) buttons.push({
      label: report.destinations.length + "곳에 송출 시작", key: true, run: () => { accepted = true; },
    });
    openModal({ title: "송출 전 확인", body, buttons, onClose: () => resolve(accepted) });
  });
}

async function toggleStream() {
  if (state.starting || isModalOpen() || !state.snap) return;
  if (state.snap.streaming) {
    if (!(await confirmBox("송출 중지", "연결된 모든 대상의 송출을 중지할까요? 녹화는 계속됩니다.", "송출 중지"))) return;
    if (!state.snap.streaming) return;
    state.starting = true;
    $("btn-live").disabled = true;
    say("송출을 멈추는 중…");
    if (await call("stream_stop")) say("송출을 멈췄습니다.");
    state.starting = false;
    render();
    return;
  }
  if (!(await checkBeforeLive())) return;
  state.starting = true;
  render();
  say("서버에 연결하는 중…");
  try {
    const started = await invoke("stream_start");
    state.starting = false;
    apply(started.snap);
    const bad = started.results.filter((r) => r.error);
    if (bad.length) say(`송출을 시작했지만 일부는 연결하지 못했습니다. ${bad.map((r) => `${r.name}: ${r.error}`).join(" / ")}`, true);
    else say(`송출을 시작했습니다(${started.results.length}곳).`);
  } catch (e) {
    state.starting = false;
    render();
    fail(e);
  }
}

// `force` 는 출력 타이머가 쓴다. 팝업이 떠 있어도 녹화를 멈춰야 하기 때문이다.
async function toggleRecord(force = false) {
  if (state.recordingBusy || (!force && isModalOpen()) || !state.snap) return;
  state.recordingBusy = true;
  try {
    render();
    await recordAction();
  } finally {
    state.recordingBusy = false;
    render();
  }
}

async function recordAction() {
  if (state.snap.recording) {
    try {
      const both = state.snap.dual_recording;
      const stopped = await invoke("record_stop");
      apply(stopped.snap);
      const dir = stopped.path.replace(/[\\/][^\\/]*$/, "");
      say(both ? "가로·세로 녹화 파일 2개를 저장했습니다." : "녹화 저장 완료 · " + stopped.path, false, { label: "폴더 열기", run: () => invoke("open_folder", { path: dir }).catch(fail) });
    } catch (e) {
      fail(e);
    }
    return;
  }
  const mode = $("rec-layout").value;
  const both = mode === "both";
  if (await call("record_start", { layout: both ? "main" : mode, both })) {
    say(both ? "가로·세로를 두 파일로 녹화합니다." : (mode === "vertical" ? "세로" : "기본") + " 화면 녹화를 시작했습니다.");
  }
}

async function extraOutput(cmd) {
  if (!state.snap || state.outputBusy || isModalOpen()) return;
  state.outputBusy = true;
  render();
  try {
    if (cmd === "replay_save") {
      if (!state.snap.replay_seconds) return say("다시보기를 먼저 켜세요.", true);
      if (await call(cmd) && state.snap.saving_clip) say("최근 영상을 저장하고 있습니다.");
      return;
    }
    const camera = cmd === "camera_toggle";
    const enabled = !(camera ? state.snap.camera_active : state.snap.replay_seconds);
    if (await call(cmd, { enabled })) {
      if (camera) say(enabled ? "기본 화면 전송 중 · 다른 앱에서 OBS Virtual Camera를 선택하세요. 소리는 따로 설정하세요." : "가상 카메라를 중지했습니다.");
      else say(enabled ? "기본 화면의 최근 " + state.snap.replay_seconds + "초를 보관합니다." : "다시보기 버퍼를 비웠습니다.");
    }
  } finally {
    state.outputBusy = false;
    render();
  }
}

$("btn-replay").onclick = () => extraOutput("replay_toggle");
$("btn-clip").onclick = () => extraOutput("replay_save");
$("btn-camera").onclick = () => extraOutput("camera_toggle");

$("btn-live").addEventListener("click", toggleStream);
$("inspect").addEventListener("click", toggleStream);
$("btn-rec").addEventListener("click", () => toggleRecord());

// ── 장면 전환 ────────────────────────────────────────────────────────

async function initTransition() {
  const kinds = await transitionKinds();
  $("transition-kind").replaceChildren(...kinds.map((k) => el("option", { value: k.id, text: k.name })));
  transitionReady = true;
  const send = () => call("transition_set", { kind: $("transition-kind").value, ms: Math.max(0, Math.round(Number($("transition-ms").value) || 0)) });
  $("transition-kind").addEventListener("change", send);
  $("transition-ms").addEventListener("change", send);
}

// ── 유케 오버레이 ────────────────────────────────────────────────────

async function probeYukke() {
  state.yukke = await invoke("yukke_running").catch(() => false);
  $("yukke-dot").classList.toggle("is-on", state.yukke);
  $("yukke-state").textContent = state.yukke
    ? "유케가 켜져 있습니다. 오버레이를 장면에 바로 넣을 수 있습니다."
    : "유케가 꺼져 있습니다. 유케를 켜면 넣어 둔 오버레이가 나옵니다.";
}

$("btn-yukke").addEventListener("click", async () => {
  const note = state.yukke
    ? "고른 오버레이를 지금 장면에 화면 크기 그대로 넣습니다. 넣은 뒤 미리보기에서 끌어 위치와 크기를 맞추세요."
    : "유케가 꺼져 있어 지금은 빈 화면으로 들어갑니다. 유케를 켠 뒤 소스 설정에서 '현재 페이지의 캐시 새로고침'을 누르면 나옵니다.";
  const picked = await choose("유케 오버레이 추가", YUKKE_OVERLAYS.map((o) => ({ id: o.page, name: o.name, overlay: o })), note);
  if (!picked) return;
  const { width, height } = canvas();
  await addSource("browser_source", `유케 ${picked.name}`, { url: yukkeUrl(picked.overlay), width, height });
});

// ── 화면 전환, 단축키 ────────────────────────────────────────────────

// 왼쪽 메뉴의 화면으로 간다. 화면 요소의 id 는 `page-<이름>` 이다.
// (다크 모드 단추도 .rail-item 이라 data-page 가 있는 것만 고른다.)
function showPage(name) {
  state.page = name;
  for (const x of document.querySelectorAll(".rail-item[data-page]")) x.classList.toggle("is-on", x.dataset.page === name);
  for (const page of document.querySelectorAll("main.page")) page.hidden = page.id !== `page-${name}`;
  if (name === "settings") openSettings();
  else if (name === "platforms") openPlatforms();
  else if (name === "decor") openDecor();
  syncVisibility();
}

for (const b of document.querySelectorAll(".rail-item[data-page]")) {
  b.addEventListener("click", () => showPage(b.dataset.page));
}

// 단축키 동작의 목록과 처리는 화면 몫이다. 엔진은 저장된 이름을 그대로 돌려준다.
listen("hotkey", async (e) => {
  const s = state.snap;
  if (!s) return;
  const action = String(e.payload);

  // 어느 화면에 있든, 팝업이 떠 있든 바로 되는 동작
  if (action === "screenshot") return void screenshot();
  const scene = /^scene[:_](\d+)$/.exec(action); // 예전 이름 scene_1 도 받는다
  if (scene) {
    const idx = Number(scene[1]) - 1;
    if (idx < s.scenes.length) call("scene_select", { idx }).then(afterSelection);
    return;
  }
  if (action.startsWith("mute:")) {
    const audio = s.audio.find((a) => a.uuid === action.slice(5));
    if (audio) call("audio_mute", { uuid: audio.uuid, muted: !audio.muted });
    return;
  }
  if (action.startsWith("vis:")) {
    // 지금 장면에서 그 이름의 항목을 보이거나 숨긴다.
    const name = action.slice(4);
    for (const it of s.items.filter((x) => x.name === name)) {
      await call("item_visible", { id: it.id, on: !it.visible });
    }
    return;
  }

  if (isModalOpen() || state.page !== "live") return;
  if (action === "toggle_stream") toggleStream();
  else if (action === "toggle_record") toggleRecord();
  else if (["camera_toggle", "replay_toggle", "replay_save"].includes(action)) extraOutput(action);
  else if (action === "take_scene" && !$("take").hidden && !$("take").disabled) $("take").click();
});

// ── 다른 모듈에 내주는 도우미 ────────────────────────────────────────

Object.assign(app, {
  call,
  apply,
  say,
  fail,
  render,
  reselect,
  afterSelection,
  resetSelection: () => {
    setBox(null);
    closeDrawer();
  },
  showPage,
  openDrawer,
  addSource,
  renderTargets,
  toggleRecord,
  // 설정을 저장하거나 프로필을 바꾼 뒤: 자동 장면 전환 감시를 설정에 맞춘다.
  prefsChanged: () => syncAutoScene(),
});

// 단추 연결은 바로 한다. 엔진 상태가 필요한 것(initOutputs, initPlatforms)은 start() 에서 한다.
initEditing();
initSettings();
initDecor();

// ── 시작 ─────────────────────────────────────────────────────────────

async function tick() {
  if (isDragging() || state.starting || state.recordingBusy || state.outputBusy) return;
  try {
    apply(await invoke("snapshot"));
    await refreshBox();
  } catch {
    // 창을 닫는 중이면 엔진이 먼저 내려간다. 조용히 넘어간다.
  }
}

async function start() {
  try {
    [state.prefs, state.targets] = await Promise.all([invoke("prefs_get"), invoke("targets_get")]);
    apply(await invoke("snapshot"));
    await initTransition();
    render();
    fitPreview();
    syncVisibility();
    probeYukke();
    initOutputs();
    initPlatforms();
    setInterval(tick, 1000);
    setInterval(probeYukke, 5000);
  } catch (e) {
    $("engine-info").textContent = "엔진 오류";
    fail(e);
  }
}

start();
