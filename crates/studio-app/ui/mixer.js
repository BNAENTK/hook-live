// 오디오 믹서: 채널별 미터(피크·크기·피크 고정·입력 피크 표시등), 숨기기, 음량 잠금, 세로 배치,
// 항목 차림표, 고급 오디오 속성 창, 소스마다 거는 눌러서 말하기·눌러서 음소거.
import { $, el, invoke } from "./api.js";
import { ask, openModal } from "./dialogs.js";
import { popup } from "./menu.js";
import { copyFilters, pasteFilters } from "./editmore.js";
import { comboOf } from "./hotkey-logic.js";
import { icon } from "./icons.js";
import { app, state } from "./shared.js";
import { onStudioPrefs, saveStudioPrefs, studio } from "./studio-prefs.js";

const FLOOR = -60;
/** 미터가 내려오는 속도(dB/초). OBS 의 빠름·보통·느림과 같은 값이다. */
const DECAY = { fast: 20 / 0.85, medium: 20 / 1.7, slow: 24 / 2.8 };
/** 피크 고정 표시가 머무는 시간과 입력 피크 표시등이 머무는 시간(ms). */
const HOLD_MS = 20000;
const LAMP_MS = 1000;
/** 크기(VU) 막대가 따라가는 시간(초). */
const VU_TIME = 0.3;

const rows = new Map(); // uuid → { bars, lamp, channels: [...], lampDb, lampAt }
let mixerSig = "";

const pos = (db) => Math.max(0, Math.min(100, ((db - FLOOR) / -FLOOR) * 100));
const dbText = (db) => (db <= FLOOR ? "-∞ dB" : `${db > 0 ? "+" : ""}${db.toFixed(1)} dB`);
const find = (uuid) => state.snap?.audio.find((a) => a.uuid === uuid);

function channel() {
  const pk = el("i", { class: "pk" });
  const vu = el("i", { class: "vu" });
  const hold = el("s");
  return { node: el("div", { class: "meter" }, pk, vu, hold), pk, vu, hold, peak: -100, mag: -100, held: -100, heldAt: 0 };
}

function setChannels(row, count) {
  row.channels = Array.from({ length: count }, channel);
  row.bars.replaceChildren(...row.channels.map((c) => c.node));
}

// ── 그리기 ───────────────────────────────────────────────────────────

/** 스튜디오 모드에서 미리보기 장면에 보이게 놓인 소스(OBS 는 이것도 믹서에 보인다). */
function previewed(s) {
  const out = new Set();
  if (s.program == null) return out;
  for (const it of s.items ?? []) {
    if (it.visible && it.audio) out.add(it.uuid);
    for (const c of it.children ?? []) if (it.visible && c.visible && c.audio) out.add(c.uuid);
  }
  return out;
}

/**
 * OBS 32.1 의 믹서(AudioMixer)와 같은 규칙으로 보일 것과 차례를 정한다.
 * 고정한 것은 늘 보인다. 숨긴 것은 "숨긴 소스 보이기"를 켰을 때만, 비활성(방송에 안 나가는) 것은
 * "비활성 소스 보이기"를 켰을 때나 스튜디오 모드의 미리보기에 있을 때 보인다.
 * 차례는 무게가 작은 것부터: 전체 장치가 아니면 +20, 고정이 아니면 +20, 숨긴 것을 뒤로 보내면 +20,
 * 비활성을 뒤로 보내면 +50(미리보기에 있으면 각각 -10). 같으면 이름 차례.
 */
export function mixerView(s, prefs = studio.prefs ?? {}) {
  const preview = previewed(s);
  const rows = [];
  for (const a of s.audio) {
    const global = a.global != null;
    const pinned = !!a.pinned;
    const hidden = !!a.hidden && !pinned && !global;
    const inPreview = preview.has(a.uuid);
    const active = a.active;
    let show;
    if (pinned) show = true;
    else if (a.hidden && prefs.mixer_show_hidden) show = true;
    else if (!active && prefs.mixer_show_inactive) show = !a.hidden;
    else if (active || inPreview) show = !a.hidden;
    else show = false;
    if (!show) continue;
    let weight = 0;
    if (!global) weight += 20;
    if (!pinned) weight += 20;
    if (a.hidden && prefs.mixer_keep_hidden_last) weight += inPreview ? 10 : 20;
    if (!active && prefs.mixer_keep_inactive_last) weight += inPreview ? 40 : 50;
    const cat = global ? "전체 장치" : pinned ? "고정" : hidden ? "숨김" : !active ? (inPreview ? "미리보기" : "비활성") : "";
    // 표시는 한 가지만(OBS 와 같이 전체 장치 > 고정 > 숨김 > 비활성 차례로 앞선 것).
    rows.push({ a, weight, hidden, inactive: cat === "비활성", cat });
  }
  rows.sort((x, y) => x.weight - y.weight || x.a.name.localeCompare(y.a.name, "ko", { sensitivity: "base" }));
  const hiddenCount = s.audio.filter((a) => a.hidden && !a.pinned && a.global == null).length;
  return { rows, hiddenCount };
}

/** 믹서를 그린다. 슬라이더를 끄는 중에 다시 만들면 손에서 빠지므로, 목록이 같으면 값만 고친다. */
export function renderMixer(s) {
  const list = $("mixer");
  const vertical = !!studio.prefs?.mixer_vertical;
  const { rows: view, hiddenCount } = mixerView(s);
  const audio = view.map((r) => r.a);
  syncTools(hiddenCount, vertical);
  const sig = JSON.stringify([view.map((r) => [r.a.uuid, r.a.name, r.cat, r.hidden, r.inactive]), vertical]);
  if (sig !== mixerSig) {
    mixerSig = sig;
    rows.clear();
    list.classList.add("mx");
    list.classList.toggle("is-vertical", vertical);
    list.replaceChildren(
      ...view.map(({ a, cat, hidden: dimHidden, inactive }) => {
        const bars = el("div", { class: "meter-bars" });
        const lamp = el("b", { class: "lamp", title: "입력 피크 (음량 조절과 필터를 거치기 전)" });
        const row = { bars, lamp, channels: [], lampDb: -100, lampAt: 0 };
        setChannels(row, 2);
        rows.set(a.uuid, row);
        const db = el("span", { class: "db", "data-db": a.uuid });
        return el("li", {
          "data-uuid": a.uuid,
          class: [dimHidden ? "is-hidden" : "", inactive ? "is-inactive" : ""].filter(Boolean).join(" "),
          oncontextmenu: (e) => {
            e.preventDefault();
            e.stopPropagation();
            openMenu(a.uuid);
          },
        },
          // OBS 처럼 이름을 누르면 이 소스의 차림표가 열린다.
          el("span", { class: "name", title: cat ? `${a.name} (${cat})` : a.name, onclick: () => openMenu(a.uuid) },
            a.name, cat ? el("span", { class: "cat", text: cat }) : null),
          el("div", { class: "meter-box" },
            el("div", { class: "meter-line" }, bars, lamp),
            el("input", {
              type: "range", min: FLOOR, max: 0, step: 0.5, value: a.db, title: "음량", "data-vol": a.uuid,
              oninput: (e) => {
                const value = Number(e.target.value);
                db.textContent = dbText(value);
                invoke("audio_volume", { uuid: a.uuid, db: value }).catch(app.fail);
              },
              onchange: () => app.call("commit"),
            }),
          ),
          db,
          el("button", {
            class: "mini", type: "button", "data-mute": a.uuid,
            onclick: () => app.call("audio_mute", { uuid: a.uuid, muted: !find(a.uuid)?.muted }),
          }),
          el("button", { class: "mini", type: "button", text: "⚙", title: "설정·필터", onclick: () => app.openDrawer(a.uuid) }),
          el("button", { class: "mini", type: "button", text: "⋯", title: "고정, 숨기기, 음량 잠금, 필터, 이름 바꾸기 (오른쪽 단추로도 엽니다)", "aria-label": "믹서 항목 차림표", onclick: () => openMenu(a.uuid) }),
        );
      }),
    );
    if (!audio.length) list.append(el("li", { class: "hint", text: s.audio.length ? "보이는 소리 소스가 없습니다. 오른쪽 단추로 숨긴 소스나 비활성 소스를 보이게 할 수 있습니다." : "소리 나는 소스가 없습니다." }));
  }
  for (const a of audio) {
    const slider = list.querySelector(`[data-vol="${a.uuid}"]`);
    if (slider) {
      // 고급 오디오 속성에서 0 dB 넘게 올린 소스는 슬라이더도 거기까지 늘린다.
      const max = a.db > 0 ? 26 : 0;
      if (Number(slider.max) !== max) slider.max = max;
      if (list.ownerDocument.activeElement !== slider) slider.value = a.db;
      slider.disabled = a.locked;
      slider.title = a.locked ? "음량 잠금 (오른쪽 단추 차림표에서 풉니다)" : "음량";
    }
    const db = list.querySelector(`[data-db="${a.uuid}"]`);
    if (db && list.ownerDocument.activeElement !== slider) db.textContent = dbText(a.db);
    const mute = list.querySelector(`[data-mute="${a.uuid}"]`);
    if (mute && mute.dataset.muted !== String(a.muted)) {
      mute.dataset.muted = String(a.muted);
      mute.replaceChildren(icon(a.muted ? "muted" : "volume"));
      mute.title = a.muted ? "소리 켜기" : "소리 끄기";
      mute.classList.toggle("is-off", a.muted);
    }
    list.querySelector(`li[data-uuid="${a.uuid}"]`)?.classList.toggle("is-muted", a.muted);
  }
}

// ── 미터 ─────────────────────────────────────────────────────────────

let lastTick = 0;
async function tick() {
  if (!rows.size) return;
  const doc = $("mixer").ownerDocument;
  if (doc.hidden || (doc === document && state.page !== "live")) return;
  let levels;
  try {
    levels = await invoke("levels_detail");
  } catch {
    return;
  }
  const now = performance.now();
  // 화면을 떠났다 돌아오면 그 사이의 시간으로 내려오지 않게 한다.
  const dt = Math.min(0.25, (now - lastTick) / 1000);
  lastTick = now;
  const fall = (DECAY[studio.prefs?.meter_decay] ?? DECAY.fast) * dt;
  const vertical = $("mixer").classList.contains("is-vertical");
  for (const [uuid, row] of rows) {
    const m = levels[uuid];
    const count = Math.max(1, Math.min(8, m?.peak.length ?? row.channels.length));
    if (count !== row.channels.length) setChannels(row, count);
    // 색 띠가 막대 길이에 따라 늘어나지 않게, 미터 전체 길이를 알려 준다.
    const length = vertical ? row.bars.clientHeight : row.bars.clientWidth;
    if (length && row.length !== length) {
      row.length = length;
      row.bars.style.setProperty("--ml", `${length}px`);
    }
    let input = -100;
    row.channels.forEach((c, ch) => {
      const peak = m?.peak[ch] ?? -100;
      const mag = m?.magnitude[ch] ?? -100;
      input = Math.max(input, m?.input[ch] ?? -100);
      c.peak = Math.max(peak, c.peak - fall);
      c.mag += (Math.max(FLOOR, mag) - c.mag) * Math.min(1, dt / VU_TIME);
      if (peak >= c.held || now - c.heldAt > HOLD_MS) {
        c.held = peak;
        c.heldAt = now;
      }
      c.pk.style.setProperty("--v", pos(c.peak).toFixed(1));
      c.vu.style.setProperty("--v", pos(Math.min(c.mag, c.peak)).toFixed(1));
      c.hold.style.setProperty("--v", pos(c.held).toFixed(1));
      c.hold.hidden = c.held <= FLOOR;
      c.hold.classList.toggle("is-clip", c.held >= -0.5);
    });
    if (input >= row.lampDb || now - row.lampAt > LAMP_MS) {
      row.lampDb = input;
      row.lampAt = now;
    }
    const level = row.lampDb >= -0.5 ? "clip" : row.lampDb >= -9 ? "hot" : row.lampDb >= -20 ? "warn" : row.lampDb > -50 ? "ok" : "";
    if (row.lamp.dataset.level !== level) row.lamp.dataset.level = level;
  }
}

// ── 차림표 (OBS 32.1 의 VolumeControl·AudioMixer 차림표와 같은 구성) ──

/** 소스 하나의 차림표. 오른쪽 단추, 이름 누르기, ⋯ 단추에서 연다. */
async function openMenu(uuid) {
  const a = find(uuid);
  if (!a) return;
  const global = a.global != null;
  let filters = [];
  try {
    filters = await invoke("filters", { uuid });
  } catch {
    filters = [];
  }
  const lines = [
    { label: "모두 숨김 해제", run: () => app.call("mixer_show_all") },
    "-",
    { label: a.pinned ? "고정 풀기" : "고정", disabled: global, run: () => app.call("mixer_pin", { uuid, pinned: !a.pinned }) },
    { label: a.hidden && !global ? "숨김 해제" : "숨기기", disabled: global || a.pinned, run: () => app.call("mixer_hide", { uuid, hidden: !a.hidden }) },
    { label: "음량 잠금", checked: !!a.locked, run: () => app.call("volume_lock", { uuid, locked: !a.locked }) },
    "-",
    { label: "필터 복사", disabled: !filters.length, run: () => copyFilters(uuid) },
    { label: "필터 붙여넣기", disabled: !state.snap.edit?.filter_clip, run: () => pasteFilters([uuid]) },
    "-",
    {
      label: "이름 바꾸기…",
      run: async () => {
        const name = await ask("오디오 소스 이름 바꾸기", "오디오 소스의 이름을 넣어 주세요", a.name);
        if (name && name !== a.name) app.call("source_rename", { uuid, name });
      },
    },
    "-",
    { label: "필터", run: () => app.openDrawer(uuid, "filters") },
    { label: "속성", run: () => app.openDrawer(uuid) },
  ];
  try {
    await popup(lines);
  } catch (e) {
    app.fail(e);
  }
}

/** 믹서 설정 하나를 뒤집는다. */
function flip(key) {
  return saveStudioPrefs((p) => {
    p[key] = !p[key];
  });
}

function toggleLayout() {
  return flip("mixer_vertical");
}

/** 믹서의 빈 곳(오른쪽 단추)과 도구 줄의 "옵션" 단추가 여는 차림표. */
async function openMixerMenu() {
  const p = studio.prefs ?? {};
  const side = p.mixer_vertical ? "오른쪽에" : "아래에";
  try {
    await popup([
      { label: "모두 숨김 해제", run: () => app.call("mixer_show_all") },
      "-",
      { label: "숨긴 소스 보이기", checked: !!p.mixer_show_hidden, run: () => flip("mixer_show_hidden") },
      { label: "비활성 소스 보이기", checked: !!p.mixer_show_inactive, run: () => flip("mixer_show_inactive") },
      { label: `숨긴 소스를 ${side} 두기`, checked: !!p.mixer_keep_hidden_last, run: () => flip("mixer_keep_hidden_last") },
      { label: `비활성 소스를 ${side} 두기`, checked: !!p.mixer_keep_inactive_last, run: () => flip("mixer_keep_inactive_last") },
    ]);
  } catch (e) {
    app.fail(e);
  }
}

// 도구 줄: 숨긴 소스 수(누르면 숨긴 소스 보이기), 가로·세로 배치, 고급 오디오 속성, 옵션. OBS 32.1 과 같다.
let tools = null;
function syncTools(hiddenCount, vertical) {
  if (!tools) return;
  const on = !!studio.prefs?.mixer_show_hidden;
  tools.hidden.textContent = `숨김 ${hiddenCount}개`;
  tools.hidden.disabled = hiddenCount === 0;
  tools.hidden.setAttribute("aria-pressed", String(on && hiddenCount > 0));
  tools.layout.textContent = vertical ? "세로" : "가로";
  tools.layout.title = vertical ? "세로 배치 (누르면 가로로)" : "가로 배치 (누르면 세로로)";
}

/** 미터가 내려오는 속도와 피크 재는 방식. 설정 화면에서도 같은 칸을 쓴다. */
export function meterFields() {
  const p = studio.prefs ?? {};
  const decay = el("select", {
    onchange: (e) => saveStudioPrefs((x) => {
      x.meter_decay = e.target.value;
    }),
  },
    el("option", { value: "fast", text: "빠름" }),
    el("option", { value: "medium", text: "보통 (Type I PPM)" }),
    el("option", { value: "slow", text: "느림 (Type II PPM)" }),
  );
  decay.value = p.meter_decay ?? "fast";
  const peak = el("select", {
    onchange: (e) => saveStudioPrefs((x) => {
      x.meter_true_peak = e.target.value === "true";
    }),
  },
    el("option", { value: "sample", text: "샘플 피크" }),
    el("option", { value: "true", text: "트루 피크 (CPU 를 더 씁니다)" }),
  );
  peak.value = p.meter_true_peak ? "true" : "sample";
  return [
    el("label", { class: "field" }, el("span", { text: "미터가 내려오는 속도" }), decay),
    el("label", { class: "field" }, el("span", { text: "피크 재는 방식" }), peak),
  ];
}

// ── 고급 오디오 속성 ─────────────────────────────────────────────────

const toPercent = (db) => (db <= FLOOR ? 0 : Math.round(10 ** (db / 20) * 1000) / 10);
const toDb = (percent) => (percent <= 0 ? -100 : 20 * Math.log10(percent / 100));

export function openAdvancedAudio() {
  const p = studio.prefs ?? {};
  const view = { percent: !!p.volume_percent, activeOnly: !!p.active_only };
  const error = el("p", { class: "msg is-error" });
  const body = el("tbody");
  const run = async (cmd, args) => {
    error.textContent = "";
    try {
      const out = await invoke(cmd, args);
      if (out?.audio) app.apply(out);
      return true;
    } catch (e) {
      error.textContent = String(e);
      return false;
    }
  };

  const draw = () => {
    const audio = (state.snap?.audio ?? []).filter((a) => !view.activeOnly || a.active);
    body.replaceChildren(...audio.map((a) => {
      const volume = el("input", {
        type: "number", class: "num",
        min: view.percent ? 0 : -100, max: view.percent ? 2000 : 26, step: view.percent ? 1 : 0.1,
        value: view.percent ? toPercent(a.db) : a.db <= FLOOR ? -100 : Number(a.db.toFixed(1)),
        "aria-label": `${a.name} 음량`,
        onchange: async (e) => {
          const raw = Number(e.target.value);
          if (!Number.isFinite(raw)) return draw();
          const db = Math.min(26, view.percent ? toDb(raw) : raw);
          if (await run("audio_volume", { uuid: a.uuid, db })) await app.call("commit");
          draw();
        },
      });
      const balance = el("input", {
        type: "range", min: 0, max: 1, step: 0.01, value: a.balance ?? 0.5, "aria-label": `${a.name} 밸런스`,
        title: "두 번 누르면 가운데로",
        oninput: (e) => invoke("audio_balance", { uuid: a.uuid, value: Number(e.target.value) }).catch(app.fail),
        onchange: () => app.call("commit"),
        ondblclick: async (e) => {
          e.target.value = 0.5;
          await run("audio_balance", { uuid: a.uuid, value: 0.5 });
          app.call("commit");
        },
      });
      const sync = el("input", {
        type: "number", class: "num", min: -950, max: 20000, step: 1, value: a.sync_ms, "aria-label": `${a.name} 싱크 오프셋`,
        onchange: async (e) => {
          await run("audio_sync", { uuid: a.uuid, ms: Math.round(Number(e.target.value) || 0) });
          draw();
        },
      });
      const monitor = el("select", {
        "aria-label": `${a.name} 모니터링`,
        onchange: (e) => run("audio_monitor", { uuid: a.uuid, mode: Number(e.target.value) }),
      },
        el("option", { value: "0", text: "끔" }),
        el("option", { value: "1", text: "나만 듣기" }),
        el("option", { value: "2", text: "듣기 + 방송" }),
      );
      monitor.value = String(a.monitoring);
      const boxes = Array.from({ length: 6 }, (_, i) =>
        el("input", {
          type: "checkbox", checked: !!((a.tracks ?? 63) & (1 << i)), title: `트랙 ${i + 1}`, "aria-label": `${a.name} 트랙 ${i + 1}`,
          onchange: () => run("audio_tracks", { uuid: a.uuid, mask: boxes.reduce((sum, box, bit) => sum | (box.checked ? 1 << bit : 0), 0) }),
        }));
      const hold = [a.ptt ? "말하기" : "", a.ptm ? "음소거" : ""].filter(Boolean).join("·");
      return el("tr", { class: a.active ? "" : "is-idle" },
        el("th", { scope: "row", text: a.name, title: a.name }),
        el("td", { text: a.active ? (a.muted ? "음소거" : "활성") : "비활성" }),
        el("td", {}, volume),
        el("td", {}, el("input", {
          type: "checkbox", checked: !!a.mono, "aria-label": `${a.name} 모노`,
          onchange: (e) => run("audio_mono", { uuid: a.uuid, on: e.target.checked }),
        })),
        el("td", {}, balance),
        el("td", {}, sync),
        el("td", {}, monitor),
        el("td", { class: "adv-tracks" }, boxes),
        el("td", {}, el("button", {
          class: "mini", type: "button", text: hold || "설정", title: "눌러서 말하기 · 눌러서 음소거",
          onclick: () => openHold(a.uuid, openAdvancedAudio),
        })),
      );
    }));
    if (!audio.length) body.append(el("tr", {}, el("td", { colSpan: 9, class: "hint", text: "보여 줄 소리 소스가 없습니다." })));
  };
  draw();

  const unit = el("select", {
    "aria-label": "음량 단위",
    onchange: (e) => {
      view.percent = e.target.value === "percent";
      saveStudioPrefs((x) => {
        x.volume_percent = view.percent;
      });
      head.textContent = view.percent ? "음량 (%)" : "음량 (dB)";
      draw();
    },
  }, el("option", { value: "db", text: "dB" }), el("option", { value: "percent", text: "%" }));
  unit.value = view.percent ? "percent" : "db";
  const head = el("th", { scope: "col", text: view.percent ? "음량 (%)" : "음량 (dB)" });

  openModal({
    title: "고급 오디오 속성",
    wide: true,
    body: el("div", { class: "adv-audio" },
      el("div", { class: "row row-gap" },
        el("label", { class: "check check-inline" },
          el("input", {
            type: "checkbox", checked: view.activeOnly,
            onchange: (e) => {
              view.activeOnly = e.target.checked;
              saveStudioPrefs((x) => {
                x.active_only = view.activeOnly;
              });
              draw();
            },
          }),
          "활성 소스만",
        ),
        el("label", { class: "check check-inline" }, "음량 단위", unit),
      ),
      el("div", { class: "adv-scroll scroll" },
        el("table", { class: "adv-table" },
          el("thead", {}, el("tr", {},
            el("th", { scope: "col", text: "이름" }),
            el("th", { scope: "col", text: "상태" }),
            head,
            el("th", { scope: "col", text: "모노" }),
            el("th", { scope: "col", text: "밸런스" }),
            el("th", { scope: "col", text: "싱크 (ms)" }),
            el("th", { scope: "col", text: "모니터링" }),
            el("th", { scope: "col", text: "트랙 1~6" }),
            el("th", { scope: "col", text: "눌러서" }),
          )),
          body,
        ),
      ),
      el("p", { class: "hint", text: "음량은 0 dB(100%)를 넘겨 +26 dB(약 2000%)까지 키울 수 있습니다. 믹서에서 숨긴 소스도 여기에는 나옵니다." }),
      error,
    ),
    buttons: [{ label: "닫기", key: true }],
  });
}

// ── 눌러서 말하기 · 눌러서 음소거 ────────────────────────────────────

// 키 칸에 들어가 있는 동안에는 엔진이 단축키를 받지 않게 한다. 받고 있으면 이미 걸린 조합은
// Windows 가 가로채 칸에 들어오지 않고, 걸린 동작이 실행돼 버린다(설정의 단축키 칸과 같다).
let keysPaused = false;
let pauseWatch = 0;
function pauseKeys(on) {
  if (on === keysPaused) return;
  keysPaused = on;
  invoke("hotkeys_pause", { on }).catch(() => {});
  clearInterval(pauseWatch);
  // 칸이 든 창이 닫히면 blur 가 오지 않는다. 칸을 떠났는지 스스로 살펴 꼭 다시 켠다.
  if (on) pauseWatch = setInterval(() => $("drawer").ownerDocument.activeElement?.classList.contains("hold-key") || pauseKeys(false), 400);
}

function keyBox(value) {
  return el("input", {
    type: "text", readOnly: true, value: value ?? "", placeholder: "없음", class: "hold-key",
    onfocus: () => pauseKeys(true),
    onblur: () => pauseKeys(false),
    onkeydown: (e) => {
      if (e.key === "Tab") return;
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape" || e.key === "Backspace") {
        e.target.value = "";
        e.target.dispatchEvent(new Event("change"));
        return;
      }
      const combo = comboOf(e, true);
      if (combo) {
        e.target.value = combo;
        e.target.dispatchEvent(new Event("change"));
      }
    },
  });
}

/** 소스 하나의 눌러서 말하기·눌러서 음소거 칸. `onError` 로 실패를 알린다. */
export function holdFields(uuid, onError = app.fail) {
  const a = find(uuid);
  if (!a) return [];
  const part = (talk) => {
    const on = el("input", { type: "checkbox", checked: talk ? !!a.ptt : !!a.ptm });
    const delay = el("input", { type: "number", class: "num", min: 0, max: 60000, step: 10, value: (talk ? a.ptt_delay : a.ptm_delay) ?? 0, "aria-label": "지연(ms)" });
    const key = keyBox(talk ? a.ptt_key : a.ptm_key);
    const send = async () => {
      try {
        app.apply(await invoke("audio_hold", {
          uuid, talk, on: on.checked,
          delay: Math.max(0, Math.round(Number(delay.value) || 0)),
          key: key.value,
        }));
      } catch (e) {
        onError(e);
        const now = find(uuid);
        if (now) {
          on.checked = talk ? !!now.ptt : !!now.ptm;
          key.value = (talk ? now.ptt_key : now.ptm_key) ?? "";
        }
      }
    };
    for (const node of [on, delay, key]) node.addEventListener("change", send);
    return el("div", { class: "hold" },
      el("label", { class: "check check-inline" }, on, talk ? "눌러서 말하기" : "눌러서 음소거"),
      el("label", { class: "hold-part" }, el("span", { text: "키" }), key),
      el("label", { class: "hold-part" }, el("span", { text: "지연" }), delay, el("span", { class: "unit", text: "ms" })),
    );
  };
  const shared = state.prefs?.ptt_key;
  return [
    part(true),
    part(false),
    el("p", {
      class: "hint row-gap",
      text: "키 칸을 누른 뒤 쓸 키를 누릅니다(Esc 로 비움). 키를 누르는 동안만 소리가 나가거나 막히고, 지연은 키를 뗀 뒤에도 이어지는 시간입니다. "
        + (shared
          ? `눌러서 말하기의 키를 비워 두면 설정의 공용 키(${shared})를 씁니다.`
          : "눌러서 말하기의 키를 비워 두면 설정 › 소리·단축키의 공용 키를 씁니다(아직 정하지 않았습니다)."),
    }),
  ];
}

function openHold(uuid, back) {
  const a = find(uuid);
  if (!a) return;
  const error = el("p", { class: "msg is-error" });
  openModal({
    title: `'${a.name}' 눌러서 말하기 · 눌러서 음소거`,
    body: el("div", {}, ...holdFields(uuid, (e) => {
      error.textContent = String(e);
    }), error),
    buttons: [{ label: "닫기", key: true, run: () => void setTimeout(back, 0) }],
  });
}

// ── 연결 ─────────────────────────────────────────────────────────────

export function initMixer() {
  tools = {
    hidden: el("button", { class: "mini", type: "button", title: "숨긴 소스 보이기", "aria-pressed": "false", onclick: () => flip("mixer_show_hidden") }),
    layout: el("button", { class: "mini", type: "button", onclick: toggleLayout }),
  };
  $("audio-add").before(
    tools.hidden,
    tools.layout,
    el("button", { class: "mini", type: "button", text: "고급", title: "고급 오디오 속성", onclick: openAdvancedAudio }),
    el("button", { class: "mini", type: "button", text: "⋯", title: "옵션: 숨긴 소스·비활성 소스 보이기, 뒤로 보내기", "aria-label": "믹서 옵션", onclick: openMixerMenu }),
  );
  // 믹서의 빈 곳을 오른쪽 단추로 누르면 옵션 차림표(OBS 와 같다).
  $("mixer").addEventListener("contextmenu", (e) => {
    if (e.target.closest?.("li[data-uuid]")) return;
    e.preventDefault();
    openMixerMenu();
  });
  onStudioPrefs(() => {
    if (state.snap) renderMixer(state.snap);
  });
  setInterval(tick, 50);
}
