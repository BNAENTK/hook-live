// 화면과 엔진을 잇는다. 엔진 명령은 Rust(src/main.rs)에 있다.
import { $, el, invoke, listen } from "./api.js";
import { ask, choose, closeModal, confirmBox, isModalOpen, onModalChange, openModal } from "./dialogs.js";
import { createPropsForm } from "./forms.js";
import { initEdit, isDragging, refreshBox, selectedId, setBox } from "./edit.js";
import { YUKKE_OVERLAYS, yukkeUrl } from "./yukke.js";

const state = {
  snap: null,
  targets: [],
  prefs: null,
  page: "live",
  drawer: null, // { uuid, tab, form, filter }
  starting: false,
  yukke: false,
};

const preview = $("preview");
const wrap = preview.parentElement;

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
  const box = wrap.getBoundingClientRect();
  if (box.width < 2 || box.height < 2) return;
  const { width, height } = canvas();
  const k = Math.min(box.width / width, box.height / height);
  preview.style.setProperty("--pw", `${Math.floor(width * k)}px`);
  preview.style.setProperty("--ph", `${Math.floor(height * k)}px`);
  syncPreview();
}

// 미리보기 자리를 엔진에 알린다. 엔진은 실제 화소 단위를 쓴다.
let lastRect = "";
function syncPreview(force = false) {
  const r = preview.getBoundingClientRect();
  const s = window.devicePixelRatio || 1;
  const rect = {
    x: Math.round(r.left * s),
    y: Math.round(r.top * s),
    width: Math.round(r.width * s),
    height: Math.round(r.height * s),
  };
  const sig = JSON.stringify(rect);
  if ((!force && sig === lastRect) || rect.width === 0 || rect.height === 0) return;
  lastRect = sig;
  invoke("set_preview_rect", rect).catch(fail);
}

// 팝업이 떠 있거나 다른 화면을 볼 때는 미리보기 창을 숨긴다.
function syncVisibility() {
  const on = state.page === "live" && !isModalOpen();
  $("preview-hidden").hidden = on;
  invoke("show_preview", { on }).catch(() => {});
  if (on) requestAnimationFrame(() => fitPreview());
}

new ResizeObserver(fitPreview).observe(wrap);
window.addEventListener("resize", fitPreview);
onModalChange(syncVisibility);

// ── 그리기 ───────────────────────────────────────────────────────────

function apply(snap) {
  const sizeChanged = !state.snap || JSON.stringify(canvas()) !== JSON.stringify(canvasOf(snap));
  state.snap = snap;
  render();
  if (sizeChanged) fitPreview();
  if (snap.notice) say(snap.notice, true);
}

function canvasOf(s) {
  return s.layout === "vertical" && s.vertical ? s.vertical : s.video;
}

function render() {
  const s = state.snap;
  $("engine-info").textContent = `OBS 엔진 ${s.obs_version}`;
  const size = canvas();
  $("chip-video").textContent = `${size.width}×${size.height} · ${s.video.fps}fps`;

  const active = s.recording || s.streaming;
  $("chip-stats").hidden = !active;
  if (active) {
    const parts = [`${s.stats.fps.toFixed(0)}fps`];
    if (s.streaming) parts.push(`${s.stats.kbps.toLocaleString()}kbps`);
    if (s.stats.dropped > 0) parts.push(`끊긴 장면 ${s.stats.dropped}`);
    $("chip-stats").textContent = parts.join(" · ");
  }
  $("chip-rec").hidden = !s.recording;
  $("chip-live").hidden = !s.streaming;
  const reconnecting = s.live.some((l) => l.state === "reconnecting");
  $("chip-live").textContent = reconnecting ? "다시 연결 중…" : "● 송출 중";

  const btnRec = $("btn-rec");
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
  $("scene-remove").disabled = s.scenes.length <= 1;
}

function renderScenes() {
  const s = state.snap;
  $("scenes").replaceChildren(
    ...s.scenes.map((name, idx) =>
      el("li", {
        class: idx === s.current ? "is-on" : "",
        onclick: () => idx !== state.snap.current && call("scene_select", { idx }).then(afterSelection),
        ondblclick: () => renameScene(idx),
      }, el("span", { class: "name", text: name })),
    ),
  );
}

function renderItems() {
  const s = state.snap;
  $("items").replaceChildren(
    ...s.items.map((it) =>
      el("li", {
        class: it.id === s.selected ? "is-on" : "",
        onclick: () => selectItem(it.id),
        ondblclick: () => openDrawer(it.uuid),
      },
        el("button", {
          class: `mini${it.visible ? "" : " is-off"}`, type: "button", text: "👁", title: it.visible ? "숨기기" : "보이기",
          onclick: (e) => { e.stopPropagation(); call("item_visible", { id: it.id, on: !it.visible }); },
        }),
        el("button", {
          class: `mini${it.locked ? "" : " is-off"}`, type: "button", text: "🔒", title: it.locked ? "잠금 풀기" : "잠그기(미리보기에서 안 잡힘)",
          onclick: (e) => { e.stopPropagation(); call("item_locked", { id: it.id, on: !it.locked }).then(refreshBox); },
        }),
        el("span", { class: "name", text: it.name, title: it.name }),
      ),
    ),
  );
  if (!s.items.length) $("items").append(el("li", { class: "sub", text: "소스가 없습니다. ＋ 를 눌러 추가하세요." }));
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
        meters.set(a.uuid, { bar, shown: -100 });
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
    if (mute) {
      mute.textContent = a.muted ? "🔇" : "🔊";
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
        ? el("span", { class: `state ${live.state === "live" ? "is-live" : "is-bad"}`, text: live.state === "live" ? `${live.kbps.toLocaleString()}k` : "다시 연결" })
        : !t.has_key ? el("span", { class: "state is-bad", text: "키 없음" }) : null;
      return el("li", { onclick: () => editTarget(t) },
        el("input", {
          type: "checkbox", checked: t.enabled, disabled: s.streaming, title: "이 대상으로 송출",
          onclick: (e) => e.stopPropagation(),
          onchange: async (e) => {
            state.targets = await invoke("target_enable", { id: t.id, on: e.target.checked });
            renderTargets();
          },
        }),
        el("span", { class: "name", text: t.name, title: t.server }),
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
  const picked = await choose("소스 추가", kinds);
  if (!picked) return;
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

function sourceName(uuid) {
  const s = state.snap;
  return s.items.find((x) => x.uuid === uuid)?.name ?? s.audio.find((x) => x.uuid === uuid)?.name ?? "소스";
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
  fitPreview();
}

// 고른 소스가 바뀌면 열려 있는 설정 칸도 따라간다. 소스가 사라졌으면 닫는다.
function syncDrawerToSelection() {
  if (!state.drawer) return;
  const s = state.snap;
  const it = itemById(s.selected);
  if (it && it.uuid !== state.drawer.uuid) return openDrawer(it.uuid, state.drawer.tab);
  const alive = s.items.some((x) => x.uuid === state.drawer.uuid) || s.audio.some((x) => x.uuid === state.drawer.uuid);
  if (!alive) closeDrawer();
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
    body.replaceChildren(...extra, d.form.node);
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
setInterval(async () => {
  if (state.page !== "live" || document.hidden || !meters.size) return;
  let levels;
  try {
    levels = await invoke("levels");
  } catch {
    return;
  }
  for (const [uuid, m] of meters) {
    const db = levels[uuid] ?? -100;
    m.shown = Math.max(db, m.shown - 2.5);
    const width = m.bar.parentElement.clientWidth;
    if (width) m.bar.style.backgroundSize = `${width}px 100%`;
    m.bar.style.width = `${Math.max(0, Math.min(100, ((m.shown + 60) / 60) * 100))}%`;
  }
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
    if (p.id !== "custom") {
      if (!name.value.trim() || PLATFORMS.some((x) => x.name === name.value.trim())) name.value = p.name;
      if (p.server) server.value = p.server;
    }
  });

  const body = el("div", {},
    target ? null : el("label", { class: "field" }, el("span", { text: "플랫폼" }), platform),
    target ? null : hint,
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

async function toggleStream() {
  if (state.starting) return;
  if (state.snap.streaming) {
    say("송출을 멈추는 중…");
    if (await call("stream_stop")) say("송출을 멈췄습니다.");
    return;
  }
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

async function toggleRecord() {
  if (state.snap.recording) {
    try {
      const stopped = await invoke("record_stop");
      apply(stopped.snap);
      const dir = stopped.path.replace(/[\\/][^\\/]*$/, "");
      say(`녹화를 저장했습니다: ${stopped.path}`, false, { label: "폴더 열기", run: () => invoke("open_folder", { path: dir }).catch(fail) });
    } catch (e) {
      fail(e);
    }
    return;
  }
  if (await call("record_start")) say("녹화를 시작했습니다.");
}

$("btn-live").addEventListener("click", toggleStream);
$("btn-rec").addEventListener("click", toggleRecord);

// ── 장면 전환 ────────────────────────────────────────────────────────

async function initTransition() {
  const kinds = await invoke("transition_kinds");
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

// ── 설정 화면 ────────────────────────────────────────────────────────

const CANVASES = [[1920, 1080], [1280, 720], [2560, 1440], [3840, 2160], [1080, 1920]];
const HOTKEY_ACTIONS = [
  ["toggle_stream", "송출 시작 / 중지"],
  ["toggle_record", "녹화 시작 / 중지"],
  ...Array.from({ length: 6 }, (_, i) => [`scene_${i + 1}`, `장면 ${i + 1}(으)로 바꾸기`]),
];

function setSay(text, isError = false) {
  $("set-msg").textContent = text;
  $("set-msg").classList.toggle("is-error", isError);
}

// 누른 키를 "Ctrl+Shift+F9" 꼴로 적는다. 조합 키만 누른 상태면 null.
function comboOf(e) {
  let key = null;
  if (/^Key[A-Z]$/.test(e.code)) key = e.code.slice(3);
  else if (/^Digit\d$/.test(e.code)) key = e.code.slice(5);
  else if (/^Numpad\d$/.test(e.code)) key = `Num${e.code.slice(6)}`;
  else if (/^F\d{1,2}$/.test(e.code)) key = e.code;
  else if (["Space", "PageUp", "PageDown", "End", "Home", "Insert", "Delete"].includes(e.code)) key = e.code;
  if (!key) return null;
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win"].filter(Boolean);
  if (!mods.length && !/^F\d/.test(key)) return null;
  return [...mods, key].join("+");
}

function fillSettings() {
  const p = state.prefs;
  const sizes = CANVASES.some(([w, h]) => w === p.video.width && h === p.video.height) ? CANVASES : [...CANVASES, [p.video.width, p.video.height]];
  $("set-canvas").replaceChildren(...sizes.map(([w, h]) => el("option", { value: `${w}x${h}`, text: `${w} × ${h}${h > w ? " (세로)" : ""}` })));
  $("set-canvas").value = `${p.video.width}x${p.video.height}`;
  $("set-fps").value = String(p.video.fps);
  if ($("set-fps").value !== String(p.video.fps)) {
    $("set-fps").append(el("option", { text: String(p.video.fps) }));
    $("set-fps").value = String(p.video.fps);
  }
  $("set-vertical").checked = p.vertical;
  $("set-stream-vb").value = p.stream_video_kbps;
  $("set-stream-ab").value = String(p.stream_audio_kbps);
  $("set-hw").checked = p.prefer_hardware;
  $("set-rec-dir").value = p.record_dir;
  $("set-rec-format").replaceChildren(...["mp4", "mkv", "mov", "flv"].map((f) => el("option", { value: f, text: f })));
  $("set-rec-format").value = p.record_format;
  $("set-rec-vb").value = p.record_video_kbps;

  $("hotkeys").replaceChildren(
    ...HOTKEY_ACTIONS.flatMap(([action, label]) => [
      el("span", { text: label }),
      el("input", {
        type: "text", readOnly: true, value: p.hotkeys[action] ?? "", placeholder: "없음", "data-action": action,
        onkeydown: (e) => {
          e.preventDefault();
          if (e.key === "Escape" || e.key === "Backspace") {
            e.target.value = "";
            return;
          }
          const combo = comboOf(e);
          if (combo) e.target.value = combo;
        },
      }),
    ]),
  );
  $("about").textContent = `HooK Live 0.1.0 · OBS 엔진(libobs) ${state.snap?.obs_version ?? ""} · GPL-3.0 자유 소프트웨어입니다. 소스 코드와 라이선스 전문은 프로그램 폴더의 COPYING 과 THIRD-PARTY 파일을 보세요.`;
}

async function saveSettings() {
  const [width, height] = $("set-canvas").value.split("x").map(Number);
  const hotkeys = {};
  for (const input of $("hotkeys").querySelectorAll("input")) {
    if (input.value) hotkeys[input.dataset.action] = input.value;
  }
  const prefs = {
    ...state.prefs,
    video: { width, height, fps: Number($("set-fps").value) },
    vertical: $("set-vertical").checked,
    stream_video_kbps: Math.round(Number($("set-stream-vb").value) || 6000),
    stream_audio_kbps: Number($("set-stream-ab").value),
    prefer_hardware: $("set-hw").checked,
    record_dir: $("set-rec-dir").value,
    record_format: $("set-rec-format").value,
    record_video_kbps: Math.round(Number($("set-rec-vb").value) || 12000),
    hotkeys,
  };
  try {
    const saved = await invoke("prefs_save", { prefs });
    state.prefs = saved.prefs;
    apply(saved.snap);
    fillSettings();
    if (saved.failed_hotkeys.length) {
      const names = saved.failed_hotkeys.map((a) => HOTKEY_ACTIONS.find(([id]) => id === a)?.[1] ?? a);
      setSay(`저장했습니다. 다만 이 단축키는 다른 프로그램이 쓰고 있어 잡지 못했습니다: ${names.join(", ")}`, true);
    } else {
      setSay("저장했습니다.");
    }
  } catch (e) {
    setSay(String(e), true);
  }
}

$("set-save").addEventListener("click", saveSettings);
$("set-rec-browse").addEventListener("click", async () => {
  const picked = await invoke("pick_folder", { title: "녹화 파일을 저장할 폴더" });
  if (picked) $("set-rec-dir").value = picked;
});
$("set-rec-open").addEventListener("click", () => invoke("open_folder", { path: $("set-rec-dir").value }).catch((e) => setSay(String(e), true)));

const JSON_FILTER = "장면 묶음 (*.json);;모든 파일 (*.*)";

$("col-export").addEventListener("click", async () => {
  const path = await invoke("pick_file", { filter: JSON_FILTER, save: true, name: "HooK Live 장면.json", dir: null });
  if (!path) return;
  try {
    await invoke("collection_export", { path });
    setSay(`내보냈습니다: ${path}`);
  } catch (e) {
    setSay(String(e), true);
  }
});

async function importCollection(dir) {
  const path = await invoke("pick_file", { filter: JSON_FILTER, save: false, name: "", dir });
  if (!path) return;
  setSay("불러오는 중…");
  try {
    apply(await invoke("collection_import", { path }));
    setBox(null);
    closeDrawer();
    setSay(`불러왔습니다. 장면 ${state.snap.scenes.length}개.`);
  } catch (e) {
    setSay(String(e), true);
  }
}

// 파일 창은 Windows 창이라 미리보기를 가릴 필요가 없지만, 그 앞의 확인 팝업은 웹 요소다.
$("col-import").addEventListener("click", async () => {
  if (await confirmBox("장면 묶음 불러오기", "지금 있는 장면과 소스를 모두 지우고 파일의 것으로 바꿉니다. 필요하면 먼저 '파일로 내보내기'로 보관하세요.", "불러오기")) importCollection(null);
});
$("col-import-obs").addEventListener("click", async () => {
  if (!(await confirmBox("OBS 장면 묶음 가져오기", "지금 있는 장면과 소스를 모두 지우고 OBS 의 장면 모음으로 바꿉니다. OBS 전용 플러그인으로 만든 소스는 빠질 수 있습니다.", "가져오기"))) return;
  importCollection(await invoke("obs_scenes_dir"));
});

// ── 화면 전환, 단축키 ────────────────────────────────────────────────

for (const b of document.querySelectorAll(".rail-item")) {
  b.addEventListener("click", () => {
    state.page = b.dataset.page;
    for (const x of document.querySelectorAll(".rail-item")) x.classList.toggle("is-on", x === b);
    $("page-live").hidden = state.page !== "live";
    $("page-settings").hidden = state.page !== "settings";
    if (state.page === "settings") {
      setSay("");
      invoke("prefs_get").then((prefs) => {
        state.prefs = prefs;
        fillSettings();
      }).catch((e) => setSay(String(e), true));
    }
    syncVisibility();
  });
}

listen("hotkey", (e) => {
  const action = e.payload;
  if (action === "toggle_stream") toggleStream();
  else if (action === "toggle_record") toggleRecord();
  else if (action.startsWith("scene_")) {
    const idx = Number(action.slice(6)) - 1;
    if (idx < state.snap.scenes.length) call("scene_select", { idx }).then(afterSelection);
  }
});

// ── 시작 ─────────────────────────────────────────────────────────────

async function tick() {
  if (isDragging()) return;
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
    setInterval(tick, 1000);
    setInterval(probeYukke, 5000);
  } catch (e) {
    $("engine-info").textContent = "엔진 오류";
    fail(e);
  }
}

start();
