// 출력과 소리에 딸린 화면: 장면별 전환, 출력 타이머, 소리 소스의 추가 설정, 자동 장면 전환.
// (전환 목록은 transitions.js, 통계 창은 stats.js, 믹서는 mixer.js.)
import { $, el, invoke, listen } from "./api.js";
import { openModal } from "./dialogs.js";
import { holdFields } from "./mixer.js";
import { app, state } from "./shared.js";
import { openStats } from "./stats.js";

// ── 장면별 전환 ──────────────────────────────────────────────────────
// 전환 목록과 전환 하나의 세부 설정은 transitions.js 가 맡는다.

/** 이 장면으로 넘어올 때만 쓰는 전환을 정한다. 전환은 이름으로 고른다(OBS 장면 모음과 같다). */
export async function openSceneTransition(idx) {
  let now = null;
  try {
    now = await invoke("scene_transition_get", { idx });
  } catch (e) {
    return app.fail(e);
  }
  const list = state.snap.studio.transitions;
  const kind = el("select", {},
    el("option", { value: "", text: "기본 전환 그대로 쓰기" }),
    list.map((t) => el("option", { value: t.name, text: t.name === t.kind_name ? t.name : `${t.name} · ${t.kind_name}` })),
  );
  kind.value = now?.name ?? "";
  const ms = el("input", { type: "number", min: 0, max: 20000, step: 50, value: now?.ms ?? state.snap.transition.ms });
  const error = el("p", { class: "msg is-error" });
  const sync = () => {
    const picked = list.find((t) => t.name === kind.value);
    ms.disabled = !picked || picked.kind === "cut_transition" || picked.fixed;
  };
  kind.addEventListener("change", sync);
  sync();

  openModal({
    title: `'${state.snap.scenes[idx]}' 장면 전환`,
    body: el("div", {},
      el("p", { class: "note", text: "이 장면으로 넘어올 때만 다른 전환을 씁니다. 스팅어처럼 영상 파일이 필요한 전환은 방송 화면 오른쪽 '장면 전환' 칸에서 먼저 추가하고 설정해 주세요." }),
      el("label", { class: "field" }, el("span", { text: "전환 효과" }), kind),
      el("label", { class: "field" }, el("span", { text: "전환 시간(ms)" }), ms),
      error,
    ),
    buttons: [
      { label: "취소" },
      {
        label: "저장", key: true,
        run: async () => {
          try {
            app.apply(await invoke("scene_transition_set", {
              idx,
              kind: kind.value || null,
              ms: Math.max(0, Math.round(Number(ms.value) || 0)),
            }));
          } catch (e) {
            error.textContent = String(e);
            return false;
          }
        },
      },
    ],
  });
}

// 통계 창은 stats.js 가 맡는다(단축키 "통계 초기화"도 거기서 받는다).

// ── 출력 타이머 ──────────────────────────────────────────────────────

// 멈출 시각(Date.now 기준 ms). 0 이면 맞춰 둔 것이 없다.
const timers = { stream: 0, record: 0 };

function left(deadline) {
  const total = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
  const h = Math.floor(total / 3600);
  const m = String(Math.floor(total / 60) % 60).padStart(2, "0");
  const s = String(total % 60).padStart(2, "0");
  return h ? `${h}:${m}:${s}` : `${m}:${s}`;
}

// 남은 시간 글자만 매초 고친다. 취소 단추를 다시 만들면 누르는 순간 놓칠 수 있다.
let timerText = null;
function drawTimerLine() {
  const line = $("timer-line");
  if (!timerText) {
    timerText = el("span");
    line.replaceChildren(
      timerText,
      el("button", {
        class: "link", type: "button", text: "취소",
        onclick: () => {
          timers.stream = 0;
          timers.record = 0;
          drawTimerLine();
        },
      }),
    );
  }
  const parts = [];
  if (timers.stream) parts.push(`${left(timers.stream)} 뒤 송출 멈춤`);
  if (timers.record) parts.push(`${left(timers.record)} 뒤 녹화 멈춤`);
  line.hidden = !parts.length;
  $("btn-timer").classList.toggle("is-on", parts.length > 0);
  timerText.textContent = parts.join(" · ");
}

async function checkTimers() {
  const s = state.snap;
  if (!s) return;
  // 송출·녹화가 멈췄으면 타이머도 지운다.
  if (timers.stream && !s.streaming) timers.stream = 0;
  if (timers.record && !s.recording) timers.record = 0;
  const now = Date.now();
  if (timers.stream && now >= timers.stream && !state.starting) {
    timers.stream = 0;
    state.starting = true;
    app.render();
    app.say("타이머가 끝나 송출을 멈추는 중…");
    if (await app.call("stream_stop")) app.say("타이머가 끝나 송출을 멈췄습니다.");
    state.starting = false;
    app.render();
  }
  if (timers.record && now >= timers.record && !state.recordingBusy) {
    timers.record = 0;
    app.say("타이머가 끝나 녹화를 멈춥니다.");
    await app.toggleRecord(true);
  }
  drawTimerLine();
}

function openTimer() {
  const s = state.snap;
  const row = (key, label, running) => {
    const on = el("input", { type: "checkbox", checked: timers[key] > 0, disabled: !running });
    const minutes = el("input", {
      type: "number", min: 1, max: 1440, step: 1, disabled: !running,
      value: timers[key] ? Math.max(1, Math.ceil((timers[key] - Date.now()) / 60000)) : 60,
    });
    minutes.addEventListener("input", () => {
      on.checked = true;
    });
    const node = el("div", { class: "timer-row" },
      el("label", { class: "check check-inline" }, on, label),
      minutes,
      el("span", { class: "unit", text: running ? "분 뒤" : "분 뒤 · 지금은 꺼져 있음" }),
    );
    return { node, on, minutes };
  };
  const stream = row("stream", "송출 멈춤", s.streaming);
  const record = row("record", "녹화 멈춤", s.recording);
  const error = el("p", { class: "msg is-error" });

  openModal({
    title: "출력 타이머",
    body: el("div", {},
      el("p", { class: "note", text: "정한 시간이 지나면 송출이나 녹화를 알아서 멈춥니다. 송출·녹화를 시작한 뒤에 맞출 수 있고, 직접 멈추면 타이머도 사라집니다." }),
      stream.node,
      record.node,
      error,
    ),
    buttons: [
      { label: "취소" },
      {
        label: "맞추기", key: true,
        run: () => {
          for (const [key, r] of [["stream", stream], ["record", record]]) {
            if (r.on.disabled) continue;
            if (!r.on.checked) {
              timers[key] = 0;
              continue;
            }
            const minutes = Math.round(Number(r.minutes.value));
            if (!(minutes >= 1 && minutes <= 1440)) {
              error.textContent = "시간은 1분에서 1440분(하루) 사이로 넣어 주세요.";
              return false;
            }
            timers[key] = Date.now() + minutes * 60000;
          }
          drawTimerLine();
        },
      },
    ],
  });
}

// ── 소리 소스의 추가 설정 ────────────────────────────────────────────

function balanceText(value) {
  if (Math.abs(value - 0.5) < 0.005) return "가운데";
  const amount = Math.round(Math.abs(value - 0.5) * 200);
  return value < 0.5 ? `왼쪽 ${amount}%` : `오른쪽 ${amount}%`;
}

/** 소스 설정 칸에 넣을 소리 설정(좌우 균형, 모노, 트랙, 눌러서 말하기). */
export function audioExtras(uuid, audio) {
  const start = audio.balance ?? 0.5;
  const where = el("span", { class: "unit", text: balanceText(start) });
  const send = (value) => invoke("audio_balance", { uuid, value }).catch(app.fail);
  const balance = el("input", {
    type: "range", min: 0, max: 1, step: 0.01, value: start, "aria-label": "좌우 균형",
    oninput: (e) => {
      const value = Number(e.target.value);
      where.textContent = balanceText(value);
      send(value);
    },
    onchange: () => app.call("commit"),
  });
  const center = el("button", {
    class: "mini", type: "button", text: "가운데로",
    onclick: async () => {
      balance.value = 0.5;
      where.textContent = balanceText(0.5);
      await send(0.5);
      app.call("commit");
    },
  });

  const tracks = audio.tracks ?? 63;
  const boxes = Array.from({ length: 6 }, (_, i) =>
    el("input", {
      type: "checkbox", checked: !!(tracks & (1 << i)),
      onchange: () => {
        const mask = boxes.reduce((sum, box, bit) => sum | (box.checked ? 1 << bit : 0), 0);
        app.call("audio_tracks", { uuid, mask });
      },
    }));

  return [
    el("div", { class: "field" },
      el("span", { text: "좌우 균형" }),
      el("div", { class: "balance-row" }, balance, where, center),
    ),
    el("label", { class: "check" },
      el("input", { type: "checkbox", checked: !!audio.mono, onchange: (e) => app.call("audio_mono", { uuid, on: e.target.checked }) }),
      "모노로 합치기 (왼쪽·오른쪽을 하나로)",
    ),
    el("div", { class: "field" },
      el("span", { text: "내보낼 소리 트랙" }),
      el("div", { class: "tracks" }, boxes.map((box, i) => el("label", { class: "check" }, box, String(i + 1)))),
      el("small", { class: "hint", text: "송출과 녹화가 어느 트랙을 쓸지는 설정 화면에서 고릅니다." }),
    ),
    // 눌러서 말하기·눌러서 음소거: 켜기, 지연, 이 소스만의 키(mixer.js).
    ...holdFields(uuid),
  ];
}

// ── 자동 장면 전환 ───────────────────────────────────────────────────

let watching = false;

/** 설정이 바뀌면 앞 창 감시를 켜거나 끈다. */
export async function syncAutoScene() {
  const on = !!state.prefs?.auto_scene?.enabled;
  if (on === watching) return;
  try {
    await invoke("foreground_watch", { on });
    watching = on;
  } catch (e) {
    if (on) app.fail(e);
  }
}

function onForeground(payload) {
  const auto = state.prefs?.auto_scene;
  const s = state.snap;
  if (!auto?.enabled || !s || !payload) return;
  const title = String(payload.title ?? "").toLowerCase();
  const exe = String(payload.exe ?? "").toLowerCase();
  // 이 프로그램 자기 창으로 돌아온 것은 무시한다(장면을 고치러 온 것이므로).
  if (title === "hook live" || /hook[-_ ]?live|studio-app/.test(exe)) return;
  const rule = (auto.rules ?? []).find((r) => {
    const word = String(r.title ?? "").trim().toLowerCase();
    return word && (title.includes(word) || exe.includes(word));
  });
  const name = rule ? rule.scene : auto.fallback;
  if (!name) return;
  const idx = s.scenes.indexOf(name);
  if (idx < 0 || idx === s.current) return;
  app.call("scene_select", { idx }).then(app.afterSelection);
}

// ── 그리기, 연결 ─────────────────────────────────────────────────────

export function renderOutputs(s) {
  if (timers.stream && !s.streaming) timers.stream = 0;
  if (timers.record && !s.recording) timers.record = 0;
  drawTimerLine();
}

export function initOutputs() {
  $("btn-stats").addEventListener("click", openStats);
  $("btn-timer").addEventListener("click", openTimer);
  $("scene-trans").addEventListener("click", () => openSceneTransition(state.snap.current));

  setInterval(checkTimers, 1000);
  listen("foreground", (e) => onForeground(e.payload));
  syncAutoScene();
}
