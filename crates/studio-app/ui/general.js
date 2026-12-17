// 일반·접근성 설정과 도구(기록 보기, 폴더 열기, 안전 모드). 프로필과 상관없이 하나다(src/general_more.rs).
// 방송 화면 쪽 일도 여기서 받는다: 단축키 결과 알림, 미리보기 켜고 끄기, 켜면서 생긴 일 알리기.
import { $, el, invoke, listen } from "./api.js";
import { confirmBox, openModal } from "./dialogs.js";
import { app, state } from "./shared.js";
import { loadHotkeyLabels } from "./hotkeys.js";

// ── 색 ───────────────────────────────────────────────────────────────

/** 색 묶음. `obs` 와 `colorblind` 는 OBS Studio 의 접근성 설정에 있는 값이다. */
export const COLOR_PRESETS = {
  default: { meter_green: "#1B7F4B", meter_yellow: "#C48A00", meter_red: "#D90038", select: "#D90038", crop: "#00FF00", hover: "#007FFF" },
  obs: { meter_green: "#4CFF4C", meter_yellow: "#FFFF4C", meter_red: "#FF4C4C", select: "#FF0000", crop: "#00FF00", hover: "#007FFF" },
  colorblind: { meter_green: "#942E74", meter_yellow: "#F94933", meter_red: "#63ACBE", select: "#F94933", crop: "#C956FF", hover: "#449BB0" },
};

const COLOR_FIELDS = [
  ["meter_green", "acc-meter-green"], ["meter_yellow", "acc-meter-yellow"], ["meter_red", "acc-meter-red"],
  ["select", "acc-select"], ["crop", "acc-crop"], ["hover", "acc-hover"],
];

/** 설정의 색 값에서 실제로 쓸 색을 고른다(묶음을 골랐으면 묶음의 색, 직접 고르기면 적힌 색). */
export function resolveColors(colors) {
  const preset = COLOR_PRESETS[colors?.preset];
  return preset ? { ...preset } : Object.fromEntries(COLOR_FIELDS.map(([key]) => [key, colors?.[key] ?? COLOR_PRESETS.default[key]]));
}

/** 색을 화면에 먹인다. 미리보기의 테두리 색은 엔진이 그리므로 엔진에도 알린다. */
function applyColors(colors) {
  const c = resolveColors(colors);
  const root = document.documentElement.style;
  root.setProperty("--meter-green", c.meter_green);
  root.setProperty("--meter-yellow", c.meter_yellow);
  root.setProperty("--meter-red", c.meter_red);
  root.setProperty("--select", c.select);
  // 미리보기 쪽 명령이 아직 없는 빌드에서도 나머지는 되게 실패는 넘긴다.
  invoke("preview_colors", { select: c.select, crop: c.crop, hover: c.hover }).catch(() => {});
}

// ── 설정 칸 ──────────────────────────────────────────────────────────

const CHECKS = [
  ["confirm_stream_start", "gen-confirm-start"], ["confirm_stream_stop", "gen-confirm-stop"], ["confirm_record_stop", "gen-confirm-rec-stop"],
  ["record_with_stream", "gen-rec-with-stream"], ["keep_record_after_stream", "gen-rec-keep"],
  ["replay_with_stream", "gen-replay-with-stream"], ["keep_replay_after_stream", "gen-replay-keep"],
  ["start_hidden", "gen-start-hidden"], ["warn_exit_active", "gen-warn-exit"], ["browser_hw_accel", "gen-hwaccel"],
];

let filled = false; // 설정 칸에 저장된 값을 채웠는지

function syncFields() {
  $("gen-rec-keep").disabled = !$("gen-rec-with-stream").checked;
  $("gen-replay-keep").disabled = !$("gen-replay-with-stream").checked;
  const custom = $("acc-preset").value === "custom";
  for (const [, id] of COLOR_FIELDS) $(id).disabled = !custom;
}

function fillColors(colors) {
  const shown = resolveColors(colors);
  for (const [key, id] of COLOR_FIELDS) $(id).value = shown[key].toLowerCase();
}

function fill(g) {
  for (const [key, id] of CHECKS) $(id).checked = !!g[key];
  $("gen-hotkey-focus").value = g.hotkey_focus;
  $("gen-priority").value = g.priority;
  $("acc-preset").value = g.colors.preset;
  fillColors(g.colors);
  syncFields();
}

function collect() {
  const colors = { preset: $("acc-preset").value };
  for (const [key, id] of COLOR_FIELDS) colors[key] = $(id).value.toUpperCase();
  const g = { ...(state.general ?? {}), hotkey_focus: $("gen-hotkey-focus").value, priority: $("gen-priority").value, colors };
  for (const [key, id] of CHECKS) g[key] = $(id).checked;
  return g;
}

function hwNote() {
  const l = state.launch;
  if (!l) return;
  const now = l.browser_hw_accel_failed
    ? "이번 실행에서는 엔진에 값을 넘기지 못해 꺼진 채로 돌고 있습니다."
    : `지금은 ${l.browser_hw_accel ? "켜진" : "꺼진"} 채로 돌고 있습니다.`;
  $("gen-hwaccel-note").textContent = `프로그램을 다시 켠 뒤부터 먹습니다. ${now} 웹 페이지 소스가 검게 나오거나 깜빡이면 꺼 보세요.`;
}

function safeNote() {
  const l = state.launch;
  if (!l) return;
  const base = "따로 넣은 플러그인, 스크립트, 원격 조종(WebSocket) 없이 켭니다. 플러그인 때문에 프로그램이 죽거나 멈추는지 가려낼 때 씁니다.";
  $("safe-state").textContent = l.safe_mode
    ? `지금 안전 모드입니다. ${base} 원인을 찾았으면 평소대로 다시 시작하세요.`
    : l.only_bundled_plugins
      ? `지금은 따로 넣은 플러그인만 빼고 켠 상태입니다(--only-bundled-plugins). ${base}`
      : base;
  $("normal-restart").hidden = !l.safe_mode && !l.only_bundled_plugins;
  $("safe-restart").hidden = l.safe_mode;
}

/** 설정 화면을 열 때: 저장된 값을 다시 읽어 채운다. */
export async function loadGeneral() {
  try {
    state.general = await invoke("general_get");
    fill(state.general);
    filled = true;
    // 지난번에 색을 고르기만 하고 저장하지 않았으면 저장된 색으로 되돌린다.
    applyColors(state.general.colors);
    hwNote();
    safeNote();
  } catch (e) {
    $("tools-msg").textContent = String(e);
  }
}

/** "설정 저장"을 누를 때: 일반·접근성 설정을 저장하고 바로 먹인다. 실패하면 던진다. */
export async function saveGeneral() {
  // 값을 읽어 와 채우지 못했으면 빈 칸으로 덮어쓰지 않는다.
  if (!filled) return;
  state.general = await invoke("general_save", { general: collect() });
  fill(state.general);
  applyColors(state.general.colors);
}

// ── 기록 ─────────────────────────────────────────────────────────────

const KIND_TEXT = { engine: "방송 엔진 기록", app: "프로그램 기록", crash: "충돌 기록" };

function when(seconds) {
  return seconds ? new Date(seconds * 1000).toLocaleString("ko-KR", { dateStyle: "short", timeStyle: "short" }) : "";
}

function sizeText(bytes) {
  return bytes >= 1024 * 1024 ? `${(bytes / 1024 / 1024).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

function logTitle(file) {
  return `${file.current ? "지금 기록 · " : ""}${KIND_TEXT[file.kind] ?? file.kind} · ${when(file.modified)} · ${sizeText(file.size)}`;
}

/** 기록 보기 창. `pick` 은 목록에서 처음 보여 줄 파일을 고른다. */
async function openLogs(pick) {
  let files = [];
  try {
    files = await invoke("logs_list");
  } catch (e) {
    return say(String(e), true);
  }
  const first = pick(files);
  if (!first) return say(files.length ? "그런 기록이 없습니다. 충돌 기록은 프로그램이 죽었을 때만 생깁니다." : "기록 파일이 아직 없습니다.");

  const select = el("select", { "aria-label": "볼 기록" }, files.map((f) => el("option", { value: f.name, text: logTitle(f) })));
  select.value = first.name;
  const text = el("textarea", { class: "log-text", readOnly: true, spellcheck: false, wrap: "off", "aria-label": "기록 내용" });
  const note = el("p", { class: "hint", role: "status" });
  const show = async () => {
    text.value = "읽는 중…";
    try {
      const got = await invoke("log_read", { name: select.value });
      text.value = got.text || "(비어 있습니다)";
      note.textContent = got.cut ? "파일이 커서 끝부분만 보여 줍니다. 전체는 기록 폴더에서 여세요." : "";
      text.scrollTop = text.scrollHeight;
    } catch (e) {
      text.value = String(e);
    }
  };
  select.addEventListener("change", show);
  openModal({
    title: "기록 보기",
    wide: true,
    body: el("div", { class: "log-view" }, select, text, note),
    buttons: [
      {
        label: "클립보드에 복사",
        run: async () => {
          try {
            await navigator.clipboard.writeText(text.value);
            note.textContent = "복사했습니다. 도움을 청할 곳에 붙여 넣으세요.";
          } catch {
            // 권한이 없을 때를 대비해 통째로 골라 준다(Ctrl+C 로 복사).
            text.select();
            note.textContent = "복사하지 못했습니다. 글이 모두 골라졌으니 Ctrl+C 를 누르세요.";
          }
          return false;
        },
      },
      { label: "다시 읽기", run: () => show().then(() => false) },
      { label: "기록 폴더 열기", run: () => openFolder("logs").then(() => false) },
      { label: "닫기", key: true },
    ],
  });
  show();
}

async function openFolder(which) {
  try {
    await invoke("folder_open", { which });
  } catch (e) {
    say(String(e), true);
  }
}

/** 설정 화면에서는 저장 줄 옆이 아니라 이 묶음의 알림 줄에 적는다. */
function say(text, isError = false) {
  const msg = $("tools-msg");
  msg.textContent = text;
  msg.classList.toggle("is-error", isError);
}

async function restart(safe) {
  const title = safe ? "안전 모드로 다시 시작" : "다시 시작";
  const text = safe
    ? "프로그램을 껐다가 안전 모드로 다시 켭니다. 따로 넣은 플러그인, 스크립트, 원격 조종 없이 켜집니다."
    : "프로그램을 껐다가 평소대로 다시 켭니다.";
  if (!(await confirmBox(title, text, "다시 시작"))) return;
  try {
    await invoke("restart_app", { safe });
  } catch (e) {
    // 왼쪽 메뉴의 표시에서 눌렀을 수도 있으니 두 곳에 다 알린다.
    say(String(e), true);
    app.say(String(e), true);
  }
}

export function initGeneral() {
  for (const id of ["gen-rec-with-stream", "gen-replay-with-stream"]) $(id).addEventListener("change", syncFields);
  $("acc-preset").addEventListener("change", () => {
    // 직접 고르기로 바꾸면 방금 보던 색에서 시작한다.
    if ($("acc-preset").value !== "custom") fillColors({ preset: $("acc-preset").value });
    syncFields();
    applyColors(collect().colors);
  });
  // 색은 고르는 대로 바로 보여 준다. 저장하지 않고 나가면 다음에 켤 때 저장된 색으로 돌아간다.
  for (const [, id] of COLOR_FIELDS) $(id).addEventListener("input", () => applyColors(collect().colors));

  $("log-current").addEventListener("click", () => openLogs((files) => files.find((f) => f.current) ?? files[0]));
  $("log-past").addEventListener("click", () => openLogs((files) => files.find((f) => f.kind === "engine" && !f.current)));
  $("log-crash").addEventListener("click", () => openLogs((files) => files.find((f) => f.kind === "crash")));
  $("log-folder").addEventListener("click", () => openFolder("logs"));
  $("folder-settings").addEventListener("click", () => openFolder("settings"));
  $("folder-logs").addEventListener("click", () => openFolder("logs"));
  $("folder-plugins").addEventListener("click", () => openFolder("plugins"));
  $("safe-restart").addEventListener("click", () => restart(true));
  $("normal-restart").addEventListener("click", () => restart(false));
}

// ── 방송 화면 ────────────────────────────────────────────────────────

/** 안전 모드로 켰으면 왼쪽 메뉴에 늘 보이는 표시를 단다. 누르면 평소대로 다시 시작할지 묻는다. */
function safeBadge(launch) {
  if (!launch.safe_mode && !launch.only_bundled_plugins) return;
  const what = launch.safe_mode
    ? "안전 모드: 따로 넣은 플러그인, 스크립트, 원격 조종(WebSocket) 없이 켰습니다."
    : "따로 넣은 플러그인 없이 켰습니다(--only-bundled-plugins).";
  if (launch.safe_mode) document.title = "HooK Live (안전 모드)";
  const badge = el("button", {
    class: "safe-badge", type: "button", text: launch.safe_mode ? "안전 모드" : "딸린 플러그인만",
    title: `${what} 누르면 평소대로 다시 시작합니다.`, onclick: () => restart(false),
  });
  const foot = $("engine-info");
  if (foot) foot.before(badge);
  app.say(`${what} 평소대로 켜려면 설정 › 도구·기록에서 다시 시작하세요.`);
}

/** 프로그램이 켜질 때 한 번: 설정을 읽어 먹이고, 엔진이 알려 주는 일을 받기 시작한다. */
export async function bootGeneral() {
  listen("hotkey-done", (e) => {
    const { message, folder, error } = e.payload ?? {};
    if (!message) return;
    app.say(message, !!error, folder ? { label: "폴더 열기", run: () => invoke("open_folder", { path: folder }).catch(app.fail) } : null);
  });
  listen("preview-enabled", (e) => {
    state.previewOff = e.payload === false;
    app.syncVisibility();
  });
  // 단축키로 녹화를 시작할 때도 화면에서 고른 "녹화할 화면"을 따르게 엔진에 알려 둔다.
  const recMode = () => invoke("record_mode_set", { mode: $("rec-layout").value || "main" }).catch(() => {});
  $("rec-layout").addEventListener("change", recMode);
  recMode();
  loadHotkeyLabels();

  try {
    state.general = await invoke("general_get");
    applyColors(state.general.colors);
  } catch (e) {
    console.warn("일반 설정을 읽지 못했다", e);
  }
  try {
    state.previewOff = !(await invoke("preview_enabled"));
    if (state.previewOff) app.syncVisibility();
    state.launch = await invoke("launch_state");
    safeBadge(state.launch);
    if (state.launch.notes?.length) app.say(state.launch.notes.join(" / "), true);
  } catch (e) {
    console.warn("시작 상태를 읽지 못했다", e);
  }
}
