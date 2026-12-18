// 화면과 엔진을 잇는다. 엔진 명령은 Rust(src/main.rs)에 있다.
import { $, el, invoke, listen } from "./api.js";
import { ask, choose, confirmBox, isModalOpen, onModalChange, openModal } from "./dialogs.js";
import { createPropsForm } from "./forms.js";
import { initEdit, isDragging, refreshBox, selectedId, setBox, setPick } from "./edit.js";
import { fillSize, initView, viewChanged } from "./view.js";
import { findItem as listItem, initLists, removeItems, renameScene as renameSceneRow, renderItems, renderScenes, selectAll, selection } from "./lists.js";
import { addExisting, filterTools, initEditMore, openSceneMenu, openSourceMenu, propsExtras, removeScene, renderEditMore, sceneSource } from "./editmore.js";
import { YUKKE_OVERLAYS, yukkeUrl } from "./yukke.js";
import { clock, inspectBroadcast, outputStatus, offerTikTok, streamlabsOutput } from "./broadcast.js";
import { icon } from "./icons.js";
import { app, state } from "./shared.js";
import { initMixer, renderMixer } from "./mixer.js";
import { initTransitions, renderTransitions, takeOnDoubleClick } from "./transitions.js";
import { loadStudioPrefs } from "./studio-prefs.js";
import { cameraLabel, openCameraOutput, pickProjectorPlace } from "./studio-settings.js";
import { addSceneSource, createMediaBar, initEditing, openTransform, renderTools } from "./editing.js";
import { audioExtras, initOutputs, renderOutputs, syncAutoScene } from "./outputs.js";
import { initSettings, openSettings } from "./settings.js";
import { initRecordMore, renderRecordMore, targetMoreFields } from "./output-more.js";
import { initPlatforms, openPlatforms, renderViewers } from "./platforms.js";
import { initDecor, openDecor, renderDecor } from "./decor.js";
import { initUpdate } from "./update.js";
import { bootGeneral } from "./general.js";
import { renderChannels, openStreamlabs, finishStreamlabs, openFixed, routeControl } from "./connect.js";
import { initDocks, placeDocks } from "./docks.js";
import { initWorkspace } from "./workspace.js";

const preview = $("preview");
const wrap = preview.parentElement;
const monitor = $("monitor");
const theme = $("theme");
function setTheme(dark) {
  document.documentElement.classList.toggle("dark", dark);
  theme.setAttribute("aria-pressed", String(dark));
  $("theme-name").textContent = dark ? "라이트 모드" : "다크 모드";
  localStorage.setItem("theme", dark ? "dark" : "light");
  // 독(Qt 창)의 색과 플러그인이 묻는 "어두운 화면인가"도 같이 바꾼다.
  invoke("theme_set", { dark }).catch(() => {});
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
  // 미리보기를 확대해 두었으면 둘레의 자리를 꽉 채우고, 그 안에서 엔진이 배율대로 그린다(view.js).
  fitSurface(preview, fillSize() ?? canvas());
  viewChanged();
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
  // `previewOff` 는 단축키 "미리보기 끄기"로 끈 상태다(general.js).
  const on = state.page === "live" && !isModalOpen() && !state.previewOff && !$("page-live").classList.contains("placing-dock");
  $("preview-hidden").hidden = on;
  invoke("show_preview", { on }).catch(() => {});
  placeDocks();
  if (on) requestAnimationFrame(() => fitPreview());
}

new ResizeObserver(fitPreview).observe(wrap);
new ResizeObserver(fitPreview).observe(monitor.parentElement);
window.addEventListener("resize", fitPreview);
const restoreFloating = initWorkspace(fitPreview, syncVisibility, fail);
onModalChange(syncVisibility);

// ── 그리기 ───────────────────────────────────────────────────────────

function apply(snap) {
  const sizeChanged = !state.snap || JSON.stringify(canvas()) !== JSON.stringify(canvasOf(snap))
    || state.snap.layout !== snap.layout || state.snap.program !== snap.program || !!state.snap.vertical !== !!snap.vertical;
  state.snap = snap;
  if (snap.streaming) finishStreamlabs();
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
  $("page-live").classList.toggle("output-active", !!(s.streaming || s.recording || state.starting));
  const studio = s.program != null;
  const dual = !studio && !!s.vertical && state.dual;
  const next = studio && s.current !== s.program;
  $("studio").setAttribute("aria-pressed", String(studio));
  $("dual").hidden = studio || !s.vertical;
  $("dual").setAttribute("aria-pressed", String(dual));
  $("monitor-screen").hidden = !studio && !dual;
  $("screens").className = "screens" + (studio ? " studio" : dual ? " dual " + s.layout : "");
  const tools = $("screens").querySelector(".view-tools");
  const wideLabel = $(dual && s.layout === "vertical" ? "monitor-name" : "edit-name").parentElement;
  if (tools && tools.parentElement !== wideLabel) wideLabel.append(tools);
  $("edit-badge").textContent = studio ? (next ? "대기" : "출력과 동일") : "편집";
  $("edit-name").textContent = s.scenes[s.current] + (s.vertical ? s.layout === "vertical" ? " · 세로" : " · 기본" : "");
  $("monitor-badge").textContent = studio ? "출력" : s.layout === "vertical" ? "기본" : "세로";
  $("monitor-name").textContent = s.scenes[s.program ?? s.current];
  $("stage-tip").textContent = studio ? next ? "공유 소스와 믹서는 즉시 반영" : "현재 편집이 출력에 반영됩니다" : "장면 선택 시 바로 전환";
  $("take").hidden = !studio;
  $("take").disabled = !next;
  const status = outputStatus(s, state.targets);
  $("health").textContent = status;
  $("health").classList.toggle("warn", s.streaming && !status.endsWith("송출 중"));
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
  $("chip-rec").textContent =
    (s.record_paused ? "⏸ " : "") +
    (s.dual_recording ? "동시 녹화 " : s.record_layout === "vertical" ? "세로 녹화 " : "녹화 ") +
    (s.record_paused ? "일시 정지 " : "") +
    clock(s.record_seconds);
  $("chip-rec").classList.toggle("is-paused", !!s.record_paused);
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
  btnLive.textContent = state.starting ? "연결 중…" : s.streaming ? "송출 중지"
    : offerTikTok(state.streamlabs, state.targets) ? "TikTok 송출 설정" : "송출 시작";
  btnLive.disabled = state.starting;
  btnLive.classList.toggle("btn-key", !s.streaming);
  btnLive.classList.toggle("is-on", s.streaming);

  renderScenes();
  renderItems();
  renderMixer(s);
  renderTargets();
  // 전환 목록, T 바, 빠른 전환, 스튜디오 모드의 이름표·배치(transitions.js). renderStage 뒤에 불러야 한다.
  renderTransitions(s);
  $("btn-camera-out").textContent = cameraLabel();

  $("layout-seg").hidden = !s.vertical;
  const regular = state.targets.filter(t => t.enabled && !t.fixed);
  for (const b of $("broadcast-layout").querySelectorAll("button")) {
    const active = regular.length ? regular.every(t => t.layout === b.dataset.layout) : s.layout === b.dataset.layout;
    b.classList.toggle("is-on", active);
    b.setAttribute("aria-pressed", String(active));
    b.disabled = s.streaming || state.starting || changingLayout;
  }
  for (const b of $("layout-seg").querySelectorAll("button")) b.classList.toggle("is-on", b.dataset.layout === s.layout);
  for (const b of $("arrange").querySelectorAll("[data-how]")) b.disabled = !s.selected;

  const one = s.selected !== 0;
  for (const id of ["item-props", "item-filters", "item-up", "item-down", "item-remove"]) $(id).disabled = !one;
  // 더 보기 단추, 그리고 장면 묶음을 새로 불러왔을 때의 없는 파일 확인(editmore.js).
  renderEditMore(s);
  $("scene-remove").disabled = s.scenes.length <= 1 || s.program === s.current;

  // 새 모듈이 맡은 곳. 단추의 켜짐·꺼짐과 글자만 고치고 입력칸은 다시 만들지 않는다.
  renderTools(s);
  renderOutputs(s);
  renderViewers(s);
  renderDecor(s);
  renderRecordMore(s);
}

// 장면 목록과 소스 목록은 lists.js 가 그린다(여럿 고르기, 줄에서 이름 바꾸기, 끌어서 순서 바꾸기, 묶음 안의 소스).

// 오디오 믹서는 mixer.js 가 그린다(채널별 미터, 숨기기, 잠금, 세로 배치, 고급 오디오 속성).

function renderTargets() {
  const s = state.snap;
  renderChannels();
  const stateOf = (id) => s.live.find((l) => l.id === id);
  const session = streamlabsOutput(s);
  syncRoute(s);
  const fixed = s.fixed_sources?.map(x => x.name).join(" · ");
  $("fixed-screen").disabled = !!state.starting;
  $("fixed-screen").title = fixed ? "TikTok 출력 · " + fixed : "TikTok에 표시할 소스와 동시송출 채널 선택";
  const vertical = s.fixed_size && s.fixed_size.height > s.fixed_size.width;
  $("fixed-label").textContent = fixed ? (vertical ? "세로 · " : "가로 · ") + fixed : session ? "검은 화면" : "표시 설정 ›";
  $("targets-empty").hidden = state.targets.length > 0 || !!session;
  $("targets-empty").textContent = state.streamlabs
    ? "위쪽 틱톡에서 계정을 연결하면 키 없이 송출할 수 있습니다."
    : "위에서 방송할 플랫폼을 선택하세요. ＋로 서버 주소와 스트림 키를 직접 넣을 수 있습니다.";
  $("targets").replaceChildren(
    ...(session ? [el("li", {},
      el("span", { class: "name", text: "TikTok · " + (fixed ? "장면 연동" : "검은 화면") }),
      el("span", { class: "state " + (session.state === "live" ? "is-live" : ""), text:
        session.state === "live" ? session.kbps.toLocaleString() + "k" :
        session.state === "waiting" ? "지연 대기" : "다시 연결" }))] : []),
    ...state.targets.map((t) => {
      const live = stateOf(t.id);
      const status = live
        ? live.state === "waiting"
          ? el("span", { class: "state", text: "지연 대기", title: "송출 지연 시간만큼 기다린 뒤 나갑니다" })
          : el("span", { class: `state ${live.state === "live" ? "is-live" : "is-bad"}`, text: live.state === "live" ? `${live.kbps.toLocaleString()}k` : "다시 연결" })
        : session ? el("span", { class: "sub", text: "송출 제외" })
        : s.streaming && t.enabled ? el("span", { class: "state is-bad", text: "연결 실패" })
        : t.needs_key && !t.has_key ? el("span", { class: "state is-bad", text: "키 없음" }) : null;
      return el("li", { onclick: () => !s.streaming && !state.starting && editTarget(t) },
        el("input", {
          type: "checkbox", checked: s.streaming ? !!live : t.enabled, disabled: s.streaming || state.starting, title: "이 대상으로 송출",
          onclick: (e) => e.stopPropagation(),
          onchange: async (e) => {
            state.targets = await invoke("target_enable", { id: t.id, on: e.target.checked });
            renderTargets();
          },
        }),
        el("span", { class: "name", text: t.name, title: t.name }),
        t.fixed ? el("span", { class: "sub", text: fixed ? "장면 연동" : "설정 필요" }) :
          s.vertical ? el("span", { class: "sub", text: t.layout === "vertical" ? "세로" : "가로" }) : null,
        status,
      );
    }),
  );
}

// ── 장면 ─────────────────────────────────────────────────────────────

// 장면 이름은 목록의 줄에서 바로 바꾼다(lists.js).
function renameScene(idx) {
  renameSceneRow(idx);
}

$("scene-add").addEventListener("click", async () => {
  const name = await ask("장면 추가", "이름", `장면 ${state.snap.scenes.length + 1}`);
  if (name) call("scene_add", { name }).then(afterSelection);
});
$("scene-rename").addEventListener("click", () => renameScene(state.snap.current));
$("scene-remove").addEventListener("click", () => removeScene(state.snap.current));

// 장면이나 화면 방향이 바뀌면 고른 것이 풀린다.
function afterSelection() {
  setBox(null);
  syncDrawerToSelection();
}

// 실행 취소·붙여넣기처럼 엔진이 고른 것을 바꿨을 수 있을 때 네모를 다시 읽는다.
async function reselect() {
  try {
    // 여럿을 골랐을 수 있으므로 고른 것 전부의 네모를 읽는다.
    setPick(await invoke("selection_boxes"));
  } catch {
    setBox(null);
  }
  syncDrawerToSelection();
}

// ── 소스 ─────────────────────────────────────────────────────────────

// 장면에 바로 놓인 항목과 묶음 안의 항목(열쇠가 묶음 번호와 섞여 있다) 모두에서 찾는다.
function itemById(id) {
  return listItem(id)?.item;
}

async function selectItem(id) {
  try {
    setBox(await invoke("item_select", { id }));
    state.snap.selected = selectedId();
    if (state.snap.edit) state.snap.edit.selection = selectedId() ? [selectedId()] : [];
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
  // 이미 만들어 둔 소스를 이 장면에도 놓는 것(같은 소스를 함께 쓴다)도 따로 고르는 흐름이다.
  const existing = { id: "__existing", name: "이미 있는 소스", hint: "다른 장면의 소스를 함께 쓰기" };
  const picked = await choose("소스 추가", state.snap.scenes.length > 1 ? [...kinds, existing, scene] : [...kinds, existing]);
  if (!picked) return;
  if (picked.id === scene.id) return addSceneSource();
  if (picked.id === existing.id) return addExisting();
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
// 순서·삭제·맞춤은 고른 것 전부에 한다(여럿을 골랐으면 서로의 위아래는 그대로 둔다).
$("item-up").addEventListener("click", () => call("items_order", { ids: selection(), how: "up" }).then(reselect));
$("item-down").addEventListener("click", () => call("items_order", { ids: selection(), how: "down" }).then(reselect));
$("item-remove").addEventListener("click", () => removeItems(selection()));

for (const b of $("arrange").querySelectorAll("[data-how]")) {
  b.addEventListener("click", async () => {
    const ids = selection();
    if (!ids.length) return;
    if (await call("items_arrange", { ids, how: b.dataset.how })) reselect();
  });
}

let changingLayout = false;
for (const b of $("broadcast-layout").querySelectorAll("button")) {
  b.addEventListener("click", async () => {
    if (changingLayout || state.snap.streaming || isModalOpen()) return;
    const layout = b.dataset.layout;
    const changed = state.targets.filter(t => t.enabled && !t.fixed && t.layout !== layout);
    if (changed.length && !await confirmBox(b.textContent,
      changed.map(t => t.name).join(", ") + "의 송출 방향을 바꿀까요? TikTok 방향은 따로 유지됩니다.", "방향 변경")) return;
    changingLayout = true;
    render();
    try {
      const [snap, targets] = await invoke("broadcast_layout", { layout, ids: changed.map(t => t.id) });
      state.targets = targets;
      state.prefs.vertical = !!snap.vertical;
      if (!snap.recording) $("rec-layout").value = layout;
      apply(snap);
      afterSelection();
      say(b.textContent + " · TikTok 방향은 ‘TikTok 화면 분리’에서 따로 선택합니다.");
    } catch (err) { fail(err); }
    finally { changingLayout = false; render(); }
  });
}
for (const b of $("layout-seg").querySelectorAll("button")) {
  b.addEventListener("click", () => call("layout_set", { layout: b.dataset.layout }).then(afterSelection));
}

initEdit({
  onSelect: (id, ids) => {
    state.snap.selected = id;
    state.snap.edit = { ...(state.snap.edit ?? {}), selection: ids ?? (id ? [id] : []) };
    render();
    syncDrawerToSelection();
  },
  onCommit: () => call("commit"),
  // 끌어 옮기기·돌리기·네모로 고르기가 끝나면 엔진이 저장한 뒤의 상태를 돌려준다.
  onSnapshot: (snap) => {
    apply(snap);
    reselect();
  },
  onSelectAll: selectAll,
  onOpen: (id) => {
    const it = itemById(id);
    if (it) openDrawer(it.uuid);
  },
  onRemove: removeItems,
  onError: fail,
});
initLists({
  itemMenu: (row) => openSourceMenu({ row }),
  sceneMenu: openSceneMenu,
  sceneRemove: removeScene,
  // 스튜디오 모드에서 "장면을 두 번 눌러 전환"을 켰으면 두 번 눌러 출력으로 넘긴다(OBS 와 같다).
  sceneDouble: () => {
    if (!takeOnDoubleClick()) return false;
    call("take_scene").then(afterSelection);
    return true;
  },
});
initEditMore();

// ── 소스 설정 칸 ─────────────────────────────────────────────────────

// 장면 항목, 묶음 안의 소스, 믹서의 소리 소스 가운데서 찾는다.
function findSource(uuid) {
  const s = state.snap;
  return s.items.find((x) => x.uuid === uuid)
    ?? s.items.flatMap((x) => x.children ?? []).find((x) => x.uuid === uuid)
    ?? s.audio.find((x) => x.uuid === uuid)
    // 장면에도 필터를 건다. 장면 필터를 열어 둔 것이면 장면의 이름이 온다(editmore.js).
    ?? sceneSource(uuid)
    ?? null;
}

function sourceName(uuid) {
  return findSource(uuid)?.name ?? "소스";
}

function openDrawer(uuid, tab = "props") {
  if ($("page-live").classList.contains("focus-preview")) $("focus-preview").click();
  state.drawer?.form?.flush();
  state.drawer = { uuid, tab, form: null, filter: null };
  $("drawer").hidden = false;
  $("page-live").querySelector(".work").classList.add("has-drawer");
  drawDrawer();
  fitPreview();
}

function closeDrawer() {
  if (!state.drawer) return;
  state.drawer.form?.flush();
  state.drawer = null;
  $("drawer").hidden = true;
  $("page-live").querySelector(".work").classList.remove("has-drawer");
  // 비워야 재생 단추 줄의 1초 갱신이 멈춘다.
  $("drawer-body").replaceChildren();
  fitPreview();
}

// 고른 소스가 바뀌면 열려 있는 설정 칸도 따라간다. 소스가 사라졌으면 닫는다.
function syncDrawerToSelection() {
  if (!state.drawer) return;
  // 장면 필터를 보고 있을 때는 소스를 골라도 따라가지 않는다.
  if (sceneSource(state.drawer.uuid)) return;
  const s = state.snap;
  const it = itemById(s.selected);
  if (it && it.uuid !== state.drawer.uuid) return openDrawer(it.uuid, state.drawer.tab);
  if (!findSource(state.drawer.uuid)) closeDrawer();
}

function syncRoute(s) {
  const d = state.drawer;
  if (!d?.routeBox || !d.routeBox.isConnected) return;
  const route = s.source_routes?.find(r => r.uuid === d.uuid);
  const key = JSON.stringify([s.route_id, route]);
  if (d.routeKey === key) return;
  d.routeKey = key;
  d.routeBox.replaceChildren(...(route ? [routeControl(route, s.route_id, null, true)] : []));
}

async function drawDrawer() {
  const d = state.drawer;
  if (!d) return;
  $("drawer-title").textContent = sourceName(d.uuid);
  syncDrawerViews(d);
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
    // 맨 아래에는 기본값으로 되돌리기, 디인터레이스, 이 소스만 스크린샷이 붙는다(editmore.js).
    d.routeBox = el("div", { class: "route-box" });
    d.routeKey = null;
    body.replaceChildren(d.routeBox, createMediaBar(d.uuid), ...extra, d.form.node, propsExtras(d));
    syncRoute(state.snap);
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

  // 목록 아래의 도구 줄: 필터 이름 바꾸기, 기본값으로, 복사와 붙여넣기(editmore.js).
  const parts = [el("label", { class: "field" }, adder), list, filterTools(d, filters, drawDrawer)];
  if (!filters.length) parts.push(el("p", { class: "hint", text: "걸어 둔 필터가 없습니다. 크로마 키, 색 보정, 잡음 줄이기 같은 효과를 여기서 겁니다." }));
  if (d.filter) {
    const filter = d.filter;
    d.form = createPropsForm({
      load: () => invoke("filter_props", { uuid: d.uuid, filter }),
      update: (patch) => invoke("filter_update", { uuid: d.uuid, filter, patch }),
      // 필터 설정 안의 단추(예: 다시 불러오기)를 실제로 누른다.
      click: (name) => invoke("filter_button", { uuid: d.uuid, filter, name }),
      onError: fail,
    });
    parts.push(el("div", { class: "sep" }), d.form.node);
  }
  body.replaceChildren(...parts);
}

$("drawer-close").addEventListener("click", closeDrawer);
// 소스만 따로 띄우기와 상호작용 창. 화면이 없는 소스(소리 장치)에는 단추가 나오지 않는다.
for (const [id, interact] of [["drawer-view", false], ["drawer-interact", true]]) {
  $(id).addEventListener("click", async () => {
    const d = state.drawer;
    if (!d) return;
    // 상호작용 창은 늘 창으로 뜬다. 소스만 띄우는 프로젝터는 창과 전체 화면(모니터) 가운데 고른다.
    const place = interact ? { monitor: null } : await pickProjectorPlace(`'${sourceName(d.uuid)}' 띄울 곳`);
    if (place) call("source_view", { uuid: d.uuid, monitor: place.monitor, interact });
  });
}
async function syncDrawerViews(d) {
  $("drawer-view").hidden = true;
  $("drawer-interact").hidden = true;
  const caps = await invoke("source_caps", { uuid: d.uuid }).catch(() => null);
  if (!caps || state.drawer !== d) return;
  $("drawer-view").hidden = !caps.video;
  $("drawer-interact").hidden = !caps.interactive;
}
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

// 소리 크기 표시(미터)는 mixer.js 가 맡는다.

// ── 송출 대상 ────────────────────────────────────────────────────────

/** 서버 주소와 스트림 키를 직접 넣는 창. 플랫폼 단추로 만든 대상도 여기서 고칠 수 있다. */
function editTarget(target = null) {
  const s = state.snap;
  const name = el("input", { type: "text", value: target?.name ?? "", spellcheck: false, placeholder: "예: 내 방송 서버" });
  const server = el("input", { type: "text", value: target?.server ?? "", spellcheck: false, placeholder: "rtmp://… · srt://… · https://…(WHIP) · https://….m3u8(HLS)" });
  const key = el("input", { type: "password", value: "", autocomplete: "off", placeholder: target?.has_key ? "저장된 키를 그대로 씁니다. 바꿀 때만 입력" : "스트림 키" });
  const layout = el("select", {},
    el("option", { value: "main", text: `가로 화면 (${s.video.width}×${s.video.height})` }),
    s.vertical ? el("option", { value: "vertical", text: `세로 화면 (${s.vertical.width}×${s.vertical.height})` }) : null,
  );
  layout.value = (target?.layout ?? s.layout) === "vertical" && s.vertical ? "vertical" : "main";
  const error = el("p", { class: "msg is-error" });
  const more = targetMoreFields(target, server);

  const body = el("div", {},
    target ? null : el("p", { class: "note", text: "서버 주소와 스트림 키를 넣습니다. 방송 플랫폼은 송출 대상의 플랫폼 단추로 연결하는 편이 쉽습니다." }),
    el("label", { class: "field" }, el("span", { text: "이름" }), name),
    el("label", { class: "field" }, el("span", { text: "서버 주소" }), server),
    el("label", { class: "field" }, el("span", { text: "스트림 키" }), key),
    el("p", { class: "hint", text: "주소의 앞머리로 보내는 방식이 정해집니다: rtmp:// · rtmps:// (스트림 키), srt:// (키 칸은 stream id, 비워도 됨), rist:// (키 칸은 암호문), https:// 는 WebRTC(WHIP, 키 칸은 토큰). https:// 주소에 .m3u8 이 들어 있으면 HLS 로 올립니다(예: https://서버/경로/master.m3u8, 유튜브 HLS 인제스트 주소)." }),
    target?.fixed ? el("p", { class: "note", text: "방송 방향과 소스는 TikTok 화면 분리에서 선택합니다." }) :
      el("label", { class: "field" }, el("span", { text: "보낼 화면" }), layout),
    // 사용자 이름·암호와 트위치 대역폭 시험 모드(output-more.js).
    ...more.nodes,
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
          platform: target?.platform ?? "",
        });
        renderTargets();
        await more.save(state.targets);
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

// `quiet` 는 설정에서 "송출 전 확인"을 껐을 때다. 송출할 수 없는 문제가 없으면 창을 띄우지 않는다.
function checkBeforeLive(quiet = false, tiktok = false) {
  const now = performance.now();
  const signals = new Map([...meters].map(([uuid, m]) => [uuid, {
    silent: now - lastMeterRead < 1000 && now - Math.max(m.since, m.signal) >= 5000,
    hot: now - m.peak < 5000,
  }]));
  const targets = tiktok ? [{ name: "TikTok", layout: "main", enabled: true, streamlabs: true, fixed: true }] : state.targets;
  const report = inspectBroadcast(state.snap, targets, state.prefs, signals);
  if (quiet && !report.errors.length) return Promise.resolve(true);
  const body = el("div", { class: "checklist" },
    el("h3", { text: "출력 장면 · " + report.scene }),
    ...report.destinations.map(d => el("div", { class: "check-dest" },
      el("strong", { text: d.name }), el("span", { text: d.host }),
      el("b", { text: d.size + " · 트랙 " + d.track + " · " + d.kbps.toLocaleString() + " kbps" }))),
    el("p", { class: "note", text: "설정 기준 총 업로드 약 " + (report.kbps / 1000).toFixed(2) + " Mbps · " + state.snap.video.fps + " fps" }),
    ...report.errors.map(text => el("p", { class: "check-error", text })),
    ...report.warnings.map(text => el("p", { class: "check-warn", text })),
    el("p", { class: "hint", text: "이 단계에서는 서버에 연결하지 않습니다. 소스의 실제 영상과 믹서 신호를 확인하세요." }),
  );
  return new Promise(resolve => {
    let accepted = false;
    const buttons = [{ label: "돌아가기" }];
    if (!report.errors.length) buttons.push({
      label: tiktok ? "TikTok 송출 설정" : report.destinations.length + "곳에 송출 시작", key: true, run: () => { accepted = true; },
    });
    openModal({ title: "송출 전 확인", body, buttons, onClose: () => resolve(accepted) });
  });
}

async function toggleStream(event) {
  if (state.starting || isModalOpen() || !state.snap) return;
  if (state.snap.streaming) {
    const asks = state.general?.confirm_stream_stop !== false;
    if (asks && !(await confirmBox("송출 중지", "연결된 모든 대상의 송출을 중지할까요? 녹화는 계속됩니다.", "송출 중지"))) return;
    if (!state.snap.streaming) return;
    state.starting = true;
    $("btn-live").disabled = true;
    say("송출을 멈추는 중…");
    if (await call("stream_stop")) say("송출을 멈췄습니다.");
    state.starting = false;
    render();
    return;
  }
  if (offerTikTok(state.streamlabs, state.targets)) {
    if (!state.snap.fixed_sources?.length) return openFixed();
    if (event?.currentTarget === $("inspect") && !(await checkBeforeLive(false, true))) return;
    return openStreamlabs();
  }
  if (!state.snap.fixed_sources?.length && state.targets.some(t => t.enabled && t.fixed)) return openFixed();
  if (!(await checkBeforeLive(state.general?.confirm_stream_start === false))) return;
  if (state.starting || state.snap.streaming) return;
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
    await recordAction(force);
  } finally {
    state.recordingBusy = false;
    render();
  }
}

async function recordAction(force = false) {
  if (state.snap.recording) {
    // 설정에서 켰을 때만 묻는다. 출력 타이머(`force`)가 멈출 때는 묻지 않는다.
    if (!force && state.general?.confirm_record_stop) {
      if (!(await confirmBox("녹화 중지", "녹화를 멈추고 파일을 저장할까요?", "녹화 중지"))) return;
      if (!state.snap.recording) return;
    }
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
      if (camera) say(enabled ? `${cameraLabel()} 전송 중 · 다른 앱에서 OBS Virtual Camera를 선택하세요. 소리는 따로 설정하세요.` : "가상 카메라를 중지했습니다.");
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
$("btn-camera-out").onclick = () => openCameraOutput();

$("btn-live").addEventListener("click", toggleStream);
$("fixed-screen").addEventListener("click", () => openFixed());
$("inspect").addEventListener("click", toggleStream);
$("btn-rec").addEventListener("click", () => toggleRecord());

// 장면 전환 칸(전환 목록, T 바, 빠른 전환)은 transitions.js 가 맡는다.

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
  const uuid = await addSource("browser_source", `유케 ${picked.name}`, { url: yukkeUrl(picked.overlay), width, height });
  if (uuid) openDrawer(uuid);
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

// 단축키는 엔진 쪽(src/actions.rs 의 표)이 바로 실행한다. 어느 화면에 있든, 팝업이 떠 있든 된다.
// 화면은 결과만 받아 알린다(general.js 의 "hotkey-done").

// ── OBS 플러그인·스크립트가 시킨 일 ──────────────────────────────────
// 원격 조종 프로그램이나 스크립트가 "이 소스의 설정 창을 열어라" 같은 일을 시키면 엔진이 알려 준다.

/** 장면 항목을 번호로, 없으면 소스로 찾는다. 묶음 안의 항목도 본다. */
function findItem(items, item, uuid) {
  const all = (items ?? []).flatMap((i) => [i, ...(i.children ?? [])]);
  return all.find((i) => item > 0 && i.id === item) ?? all.find((i) => i.uuid === uuid);
}

listen("compat-open", async (e) => {
  const { what, uuid, item } = e.payload ?? {};
  if (!uuid || !state.snap) return;
  showPage("live");
  if (what === "transform") {
    const found = findItem(state.snap.items, Number(item) || 0, uuid);
    if (!found) return say("그 소스는 지금 장면에 없어 변형 창을 열지 못했습니다.", true);
    await selectItem(found.id);
    openTransform();
  } else {
    // 속성은 설정 칸에서, 필터는 필터 탭에서 다룬다(상호작용은 엔진이 따로 창을 띄운다).
    openDrawer(uuid, what === "filters" ? "filters" : "props");
  }
});

listen("targets-changed", async () => {
  try {
    state.targets = await invoke("targets_get");
    renderTargets();
    renderChannels();
  } catch (e) {
    fail(e);
  }
});

listen("prefs-changed", async () => {
  try {
    state.prefs = await invoke("prefs_get");
    apply(await invoke("snapshot"));
    loadStudioPrefs();
    syncAutoScene();
  } catch (e) {
    fail(e);
  }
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
  // 고른 소스가 바뀐 뒤 열려 있는 설정 칸을 따라가게 한다(lists.js).
  syncDrawer: syncDrawerToSelection,
  resetSelection: () => {
    setBox(null);
    closeDrawer();
  },
  showPage,
  openDrawer,
  addSource,
  renderTargets,
  editTarget,
  toggleRecord,
  syncVisibility,
  // 설정을 저장하거나 프로필을 바꾼 뒤: 자동 장면 전환 감시를 설정에 맞춘다.
  prefsChanged: () => syncAutoScene(),
});

// 단추 연결은 바로 한다. 엔진 상태가 필요한 것(initOutputs, initPlatforms)은 start() 에서 한다.
initEditing();
initSettings();
// 녹화 단추 옆의 일시 정지·나누기·챕터 단추.
initRecordMore();
initDecor();
// 믹서와 전환 칸은 첫 그리기(render) 전에 단추와 T 바를 만들어 두어야 한다.
initMixer();
initTransitions();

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
    [state.prefs, state.targets, state.streamlabs] = await Promise.all([
      invoke("prefs_get"), invoke("targets_get"), invoke("streamlabs_available").catch(() => false),
    ]);
    apply(await invoke("snapshot"));
    // 믹서 배치·미터·스튜디오 모드 옵션(설정의 studio 칸). 읽으면 알아서 다시 그린다.
    await loadStudioPrefs();
    // 미리보기 확대 단추와 붙기 설정(view.js). 엔진이 뜬 뒤에 설정을 읽는다.
    await initView({ canvas, refit: fitPreview, onError: fail });
    render();
    fitPreview();
    syncVisibility();
    probeYukke();
    initOutputs();
    initPlatforms();
    initUpdate();
    bootGeneral();
    initDocks();
    restoreFloating();
    setInterval(tick, 1000);
    setInterval(probeYukke, 5000);
  } catch (e) {
    $("engine-info").textContent = "엔진 오류";
    fail(e);
  }
}

start();
