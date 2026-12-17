// 설정 화면. 값은 prefs 한 덩어리로 읽고 저장한다.
// 저장할 때는 방금 읽은 prefs 를 그대로 펼친 뒤 이 화면의 값만 덮어쓴다(모르는 키와 다른 화면이 바꾼 값을 지키려고).
import { $, el, invoke } from "./api.js";
import { ask, choose, confirmBox } from "./dialogs.js";
import { app, dirName, state } from "./shared.js";

const CANVASES = [[1920, 1080], [1280, 720], [2560, 1440], [3840, 2160], [1080, 1920]];
const HEIGHTS = [[0, "방송 화면 크기 그대로"], [1080, "1080p 로 줄이기"], [720, "720p 로 줄이기"], [480, "480p 로 줄이기"], [360, "360p 로 줄이기"]];
const RATES = [["cbr", "고정 비트레이트 (CBR)"], ["vbr", "가변 비트레이트 (VBR)"], ["cqp", "품질 고정 (CQP)"]];
const SPEEDS = [["fast", "빠름 (PC 부담 적음)"], ["balanced", "균형"], ["quality", "화질 우선 (PC 부담 큼)"]];

const BASE_ACTIONS = [
  ["toggle_stream", "송출 시작 / 중지"],
  ["toggle_record", "녹화 시작 / 중지"],
  ["replay_save", "다시보기 클립 저장"],
  ["replay_toggle", "다시보기 켜기 / 끄기"],
  ["camera_toggle", "가상 카메라 시작 / 중지"],
  ["take_scene", "대기 장면을 출력으로 전환 (스튜디오 모드)"],
  ["screenshot", "스크린샷 찍기"],
];

let encoders = null; // 이 PC 에서 쓸 수 있는 인코더 [{id, name}]
let rules = []; // 편집 중인 자동 장면 규칙 [{title, scene}]
let section = "video";

function setSay(text, isError = false, action = null) {
  const msg = $("set-msg");
  msg.textContent = text;
  msg.classList.toggle("is-error", isError);
  if (action) msg.append(el("button", { class: "link", type: "button", text: action.label, onclick: action.run }));
}

// ── 작은 도구 ────────────────────────────────────────────────────────

function fillSelect(node, options, value) {
  const now = String(value);
  node.replaceChildren(...options.map(([v, text]) => el("option", { value: String(v), text })));
  if (!options.some(([v]) => String(v) === now)) node.append(el("option", { value: now, text: now }));
  node.value = now;
}

function clamp(id, low, high, fallback) {
  const raw = $(id).value;
  const value = raw === "" ? fallback : Math.round(Number(raw));
  return Number.isNaN(value) ? fallback : Math.max(low, Math.min(high, value));
}

async function loadEncoders() {
  if (encoders) return;
  try {
    encoders = await invoke("encoders");
  } catch {
    encoders = [];
  }
}

function encoderOptions() {
  return [["auto", "자동 (이 PC 에 맞게 고름)"], ...(encoders ?? []).filter((e) => e.id !== "auto").map((e) => [e.id, e.name])];
}

// ── 단축키 ───────────────────────────────────────────────────────────

/**
 * 누른 키를 "Ctrl+Shift+F9" 꼴로 적는다. 조합 키만 누른 상태면 null.
 * `single` 이면 조합 키 없이 글자 하나만 눌러도 받는다(눌러서 말하기).
 */
function comboOf(e, single = false) {
  let key = null;
  if (/^Key[A-Z]$/.test(e.code)) key = e.code.slice(3);
  else if (/^Digit\d$/.test(e.code)) key = e.code.slice(5);
  else if (/^Numpad\d$/.test(e.code)) key = `Num${e.code.slice(6)}`;
  else if (/^F\d{1,2}$/.test(e.code)) key = e.code;
  else if (["Space", "PageUp", "PageDown", "End", "Home", "Insert", "Delete"].includes(e.code)) key = e.code;
  if (!key) return null;
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win"].filter(Boolean);
  if (!mods.length && !single && !/^F\d/.test(key)) return null;
  return [...mods, key].join("+");
}

function keyInput(value, action, single = false) {
  return el("input", {
    type: "text", readOnly: true, value: value ?? "", placeholder: "없음", "data-action": action,
    onkeydown: (e) => {
      if (e.key === "Tab") return;
      e.preventDefault();
      if (e.key === "Escape" || e.key === "Backspace") {
        e.target.value = "";
        return;
      }
      const combo = comboOf(e, single);
      if (combo) e.target.value = combo;
    },
  });
}

// 예전 이름(scene_1)으로 저장된 단축키를 새 이름(scene:1)으로 옮긴다.
function migrated(hotkeys) {
  const out = {};
  for (const [action, combo] of Object.entries(hotkeys ?? {})) {
    const old = /^scene_(\d+)$/.exec(action);
    const name = old ? `scene:${old[1]}` : action;
    if (!(name in out) || !old) out[name] = combo;
  }
  return out;
}

function restLabel(action) {
  if (action.startsWith("vis:")) return `소스 보이기 / 숨기기 · ${action.slice(4)} (다른 장면)`;
  if (action.startsWith("mute:")) return "소리 끄기 / 켜기 · 지금 믹서에 없는 소리";
  return action;
}

// 동작 목록은 화면이 정한다. 엔진은 받은 이름을 그대로 걸어 주기만 한다.
function hotkeyGroups(saved) {
  const s = state.snap;
  const scenes = s?.scenes ?? [];
  const names = [...new Set((s?.items ?? []).map((it) => it.name))];
  const groups = [
    ["방송", BASE_ACTIONS],
    ["장면 바로 가기", Array.from({ length: 9 }, (_, i) => [`scene:${i + 1}`, scenes[i] ? `장면 ${i + 1} · ${scenes[i]}` : `장면 ${i + 1}`])],
    ["소리 끄기 / 켜기", (s?.audio ?? []).map((a) => [`mute:${a.uuid}`, a.name])],
    ["소스 보이기 / 숨기기 (지금 장면)", names.map((name) => [`vis:${name}`, name])],
  ];
  const known = new Set(groups.flatMap(([, rows]) => rows.map(([action]) => action)));
  const rest = Object.keys(saved).filter((action) => !known.has(action)).map((action) => [action, restLabel(action)]);
  if (rest.length) groups.push(["그 밖에 저장된 단축키", rest]);
  return groups.filter(([, rows]) => rows.length);
}

/** 단축키 동작의 이름(알림에 쓴다). */
export function hotkeyLabel(action) {
  for (const [, rows] of hotkeyGroups(migrated(state.prefs?.hotkeys))) {
    const found = rows.find(([id]) => id === action);
    if (found) return found[1];
  }
  return restLabel(action);
}

function drawHotkeys() {
  const saved = migrated(state.prefs.hotkeys);
  $("hotkeys").replaceChildren(
    ...hotkeyGroups(saved).flatMap(([title, rows]) => [
      el("b", { class: "hotkeys-head", text: title }),
      ...rows.flatMap(([action, label]) => [el("span", { text: label, title: label }), keyInput(saved[action], action)]),
    ]),
  );
}

// ── 자동 장면 전환 규칙 ──────────────────────────────────────────────

function sceneSelect(value, none) {
  const scenes = state.snap?.scenes ?? [];
  const options = scenes.map((name) => [name, name]);
  if (none) options.unshift(["", none]);
  if (value && !scenes.includes(value)) options.push([value, `${value} (없는 장면)`]);
  const node = el("select", {});
  node.replaceChildren(...options.map(([v, text]) => el("option", { value: v, text })));
  node.value = value ?? "";
  return node;
}

function drawRules() {
  $("auto-rules").replaceChildren(
    ...rules.map((rule, i) => {
      const scene = sceneSelect(rule.scene || (state.snap?.scenes[0] ?? ""));
      rule.scene = scene.value;
      scene.addEventListener("change", () => {
        rule.scene = scene.value;
      });
      return el("div", { class: "rule-row" },
        el("input", {
          type: "text", value: rule.title, spellcheck: false, placeholder: "창 제목에 들어 있는 글자", "aria-label": "창 제목에 들어 있는 글자",
          oninput: (e) => {
            rule.title = e.target.value;
          },
        }),
        scene,
        el("button", {
          class: "mini", type: "button", text: "▲", title: "먼저 보기", disabled: i === 0,
          onclick: () => {
            [rules[i - 1], rules[i]] = [rules[i], rules[i - 1]];
            drawRules();
          },
        }),
        el("button", {
          class: "mini", type: "button", text: "－", title: "규칙 삭제",
          onclick: () => {
            rules.splice(i, 1);
            drawRules();
          },
        }),
      );
    }),
  );
  if (!rules.length) $("auto-rules").append(el("p", { class: "hint row-gap", text: "규칙이 없습니다. 아래 단추로 추가하세요." }));
}

// ── 채우기, 저장 ─────────────────────────────────────────────────────

function syncFields() {
  const streamCqp = $("set-stream-rate").value === "cqp";
  $("f-stream-vb").hidden = streamCqp;
  $("f-vertical-vb").hidden = streamCqp;
  $("f-stream-cqp").hidden = !streamCqp;
  const recCqp = $("set-rec-rate").value === "cqp";
  $("f-rec-vb").hidden = recCqp;
  $("f-rec-cqp").hidden = !recCqp;
  // '그래픽 카드 먼저'는 인코더를 자동으로 둘 때만 쓰인다.
  const auto = $("set-stream-enc").value === "auto" || $("set-rec-enc").value === "auto";
  $("set-hw").disabled = !auto;
  $("f-hw").classList.toggle("is-dim", !auto);
  $("f-rec-remux").hidden = $("set-rec-format").value !== "mkv";
}

function fill() {
  const p = state.prefs;
  const sizes = CANVASES.some(([w, h]) => w === p.video.width && h === p.video.height) ? CANVASES : [...CANVASES, [p.video.width, p.video.height]];
  $("set-canvas").replaceChildren(...sizes.map(([w, h]) => el("option", { value: `${w}x${h}`, text: `${w} × ${h}${h > w ? " (세로)" : ""}` })));
  $("set-canvas").value = `${p.video.width}x${p.video.height}`;
  fillSelect($("set-fps"), [[30, "30"], [60, "60"]], p.video.fps);
  $("set-vertical").checked = p.vertical;

  // 송출
  fillSelect($("set-stream-enc"), encoderOptions(), p.stream_encoder ?? "auto");
  fillSelect($("set-stream-rate"), RATES, p.stream_rate ?? "cbr");
  $("set-stream-vb").value = p.stream_video_kbps;
  $("set-stream-cqp").value = p.stream_cqp ?? 23;
  $("set-vertical-vb").value = p.vertical_video_kbps ?? "";
  fillSelect($("set-stream-ab"), [96, 128, 160, 192, 320].map((v) => [v, String(v)]), p.stream_audio_kbps);
  $("set-stream-keyint").value = p.stream_keyint ?? 2;
  fillSelect($("set-stream-speed"), SPEEDS, p.stream_speed ?? "balanced");
  fillSelect($("set-stream-height"), HEIGHTS, p.stream_height ?? 0);
  $("set-stream-delay").value = p.stream_delay ?? 0;
  fillSelect($("set-stream-track"), Array.from({ length: 6 }, (_, i) => [i + 1, `트랙 ${i + 1}`]), p.stream_track ?? 1);
  $("set-hw").checked = !!p.prefer_hardware;

  // 녹화
  $("set-rec-dir").value = p.record_dir;
  fillSelect($("set-rec-format"), ["mp4", "mkv", "mov", "flv"].map((f) => [f, f]), p.record_format);
  fillSelect($("set-rec-enc"), encoderOptions(), p.record_encoder ?? "auto");
  fillSelect($("set-rec-rate"), RATES, p.record_rate ?? "cbr");
  $("set-rec-vb").value = p.record_video_kbps;
  $("set-rec-cqp").value = p.record_cqp ?? 20;
  fillSelect($("set-rec-speed"), SPEEDS, p.record_speed ?? "balanced");
  fillSelect($("set-rec-height"), HEIGHTS, p.record_height ?? 0);
  const mask = p.record_tracks ?? 1;
  $("set-rec-tracks").replaceChildren(
    ...Array.from({ length: 6 }, (_, i) =>
      el("label", { class: "check" }, el("input", { type: "checkbox", checked: !!(mask & (1 << i)), "data-bit": String(i) }), String(i + 1))),
  );
  $("set-rec-split").value = p.record_split_min ?? 0;
  $("set-rec-remux").checked = !!p.record_remux;
  $("set-replay").value = p.replay_seconds;

  // 소리·단축키
  $("ptt-slot").replaceChildren(keyInput(p.ptt_key ?? "", "ptt", true));
  drawHotkeys();

  // 자동화
  const auto = p.auto_scene ?? { enabled: false, rules: [], fallback: "" };
  $("auto-on").checked = !!auto.enabled;
  rules = (auto.rules ?? []).map((r) => ({ title: r.title ?? "", scene: r.scene ?? "" }));
  drawRules();
  $("auto-fallback-slot").replaceChildren(sceneSelect(auto.fallback ?? "", "바꾸지 않음"));
  $("set-tray").checked = !!p.tray_minimize;

  // 정보
  $("set-update").checked = !!p.update_check;
  $("about").textContent = `HooK Live · OBS 엔진(libobs) ${state.snap?.obs_version ?? ""} · GPL-3.0 자유 소프트웨어입니다. 소스 코드와 라이선스 전문은 프로그램 폴더의 COPYING 과 THIRD-PARTY 파일을 보세요.`;

  syncFields();
}

async function save() {
  const [width, height] = $("set-canvas").value.split("x").map(Number);
  const hotkeys = {};
  for (const input of $("hotkeys").querySelectorAll("input")) {
    if (input.value) hotkeys[input.dataset.action] = input.value;
  }
  let tracks = 0;
  for (const box of $("set-rec-tracks").querySelectorAll("input")) {
    if (box.checked) tracks |= 1 << Number(box.dataset.bit);
  }
  try {
    // 꾸미기 화면 등에서 그사이 바뀐 값(워터마크, 배경음악)을 덮어쓰지 않게 지금 값을 다시 읽는다.
    const fresh = await invoke("prefs_get");
    const prefs = {
      ...fresh,
      video: { width, height, fps: Number($("set-fps").value) },
      vertical: $("set-vertical").checked,

      stream_encoder: $("set-stream-enc").value,
      stream_rate: $("set-stream-rate").value,
      stream_video_kbps: clamp("set-stream-vb", 500, 51000, 6000),
      stream_cqp: clamp("set-stream-cqp", 1, 51, 23),
      vertical_video_kbps: $("set-vertical-vb").value === "" ? null : clamp("set-vertical-vb", 500, 51000, 6000),
      stream_audio_kbps: Number($("set-stream-ab").value),
      stream_keyint: clamp("set-stream-keyint", 1, 10, 2),
      stream_speed: $("set-stream-speed").value,
      stream_height: Number($("set-stream-height").value) || 0,
      stream_delay: clamp("set-stream-delay", 0, 1800, 0),
      stream_track: Number($("set-stream-track").value) || 1,
      prefer_hardware: $("set-hw").checked,

      record_dir: $("set-rec-dir").value,
      record_format: $("set-rec-format").value,
      record_encoder: $("set-rec-enc").value,
      record_rate: $("set-rec-rate").value,
      record_video_kbps: clamp("set-rec-vb", 500, 100000, 12000),
      record_cqp: clamp("set-rec-cqp", 1, 51, 20),
      record_speed: $("set-rec-speed").value,
      record_height: Number($("set-rec-height").value) || 0,
      record_tracks: tracks || 1,
      record_split_min: clamp("set-rec-split", 0, 1440, 0),
      record_remux: $("set-rec-remux").checked,
      replay_seconds: clamp("set-replay", 5, 120, 30),

      ptt_key: $("ptt-slot").querySelector("input")?.value ?? "",
      hotkeys,

      auto_scene: {
        enabled: $("auto-on").checked,
        rules: rules.filter((r) => r.title.trim() && r.scene).map((r) => ({ title: r.title.trim(), scene: r.scene })),
        fallback: $("auto-fallback-slot").querySelector("select")?.value ?? "",
      },
      tray_minimize: $("set-tray").checked,
      update_check: $("set-update").checked,
    };
    const saved = await invoke("prefs_save", { prefs });
    state.prefs = saved.prefs;
    app.apply(saved.snap);
    fill();
    app.prefsChanged();
    if (saved.failed_hotkeys?.length) {
      setSay(`저장했습니다. 다만 이 단축키는 다른 프로그램이 쓰고 있어 잡지 못했습니다: ${saved.failed_hotkeys.map(hotkeyLabel).join(", ")}`, true);
    } else {
      setSay("저장했습니다.");
    }
  } catch (e) {
    setSay(String(e), true);
  }
}

// ── 장면 묶음, 프로필 ────────────────────────────────────────────────

let collections = { current: "", names: [] };
let profiles = { current: "", names: [] };

function drawCollections(next) {
  collections = next;
  fillSelect($("col-select"), next.names.map((name) => [name, name]), next.current);
  $("col-remove").disabled = next.names.length <= 1;
}

function drawProfiles(next) {
  profiles = next;
  fillSelect($("profile-select"), next.names.map((name) => [name, name]), next.current);
  $("profile-remove").disabled = next.names.length <= 1;
}

async function loadLibrary() {
  try {
    drawCollections(await invoke("collections"));
    drawProfiles(await invoke("profiles"));
  } catch (e) {
    setSay(String(e), true);
  }
}

/** 장면 묶음을 통째로 바꾸는 명령. 끝나면 고른 것을 풀고 목록을 다시 읽는다. */
async function swapCollection(cmd, name, done) {
  try {
    app.apply(await invoke(cmd, { name }));
    app.resetSelection();
    setSay(done);
  } catch (e) {
    setSay(String(e), true);
  }
  await loadLibrary();
}

function applyProfile(switched) {
  state.prefs = switched.prefs;
  app.apply(switched.snap);
  fill();
  app.prefsChanged();
  if (switched.failed_hotkeys?.length) {
    setSay(`프로필을 바꿨습니다. 다만 이 단축키는 잡지 못했습니다: ${switched.failed_hotkeys.map(hotkeyLabel).join(", ")}`, true);
  } else {
    setSay("프로필을 바꿨습니다.");
  }
}

const JSON_FILTER = "장면 묶음 (*.json);;모든 파일 (*.*)";

async function importCollection(dir) {
  const path = await invoke("pick_file", { filter: JSON_FILTER, save: false, name: "", dir });
  if (!path) return;
  setSay("불러오는 중…");
  try {
    app.apply(await invoke("collection_import", { path }));
    app.resetSelection();
    setSay(`불러왔습니다. 장면 ${state.snap.scenes.length}개.`);
  } catch (e) {
    setSay(String(e), true);
  }
}

// ── 연결 ─────────────────────────────────────────────────────────────

function showSection(name) {
  section = name;
  for (const b of $("set-nav").querySelectorAll("button")) b.classList.toggle("is-on", b.dataset.sec === name);
  for (const panel of $("set-body").querySelectorAll("[data-sec]")) panel.hidden = panel.dataset.sec !== name;
  $("set-body").scrollTop = 0;
}

/** 설정 화면을 열 때 부른다. 값을 다시 읽어 채운다. */
export async function openSettings() {
  setSay("");
  showSection(section);
  try {
    const [prefs] = await Promise.all([invoke("prefs_get"), loadEncoders()]);
    state.prefs = prefs;
    fill();
  } catch (e) {
    setSay(String(e), true);
  }
  loadLibrary();
}

export function initSettings() {
  for (const b of $("set-nav").querySelectorAll("button")) b.addEventListener("click", () => showSection(b.dataset.sec));
  for (const id of ["set-stream-rate", "set-rec-rate", "set-stream-enc", "set-rec-enc", "set-rec-format"]) {
    $(id).addEventListener("change", syncFields);
  }

  $("set-save").addEventListener("click", save);
  $("set-rec-browse").addEventListener("click", async () => {
    const picked = await invoke("pick_folder", { title: "녹화 파일을 저장할 폴더" });
    if (picked) $("set-rec-dir").value = picked;
  });
  $("set-rec-open").addEventListener("click", () => invoke("open_folder", { path: $("set-rec-dir").value }).catch((e) => setSay(String(e), true)));

  // 녹화 파일을 mp4 로 바꾸기. 파일이 크면 오래 걸린다.
  $("remux-run").addEventListener("click", async () => {
    const button = $("remux-run");
    const note = $("remux-msg");
    const path = await invoke("pick_file", {
      filter: "녹화 파일 (*.mkv *.flv *.mov);;모든 파일 (*.*)", save: false, name: "", dir: state.prefs?.record_dir || null,
    }).catch(() => null);
    if (!path) return;
    button.disabled = true;
    button.textContent = "바꾸는 중…";
    note.classList.remove("is-error");
    note.textContent = "mp4 로 바꾸고 있습니다. 파일이 크면 몇 분 걸릴 수 있습니다. 원본 파일은 그대로 둡니다.";
    try {
      const made = await invoke("remux", { path });
      note.textContent = `mp4 로 바꿨습니다: ${made}`;
      note.append(el("button", { class: "link", type: "button", text: "폴더 열기", onclick: () => invoke("open_folder", { path: dirName(made) }).catch(() => {}) }));
    } catch (e) {
      note.classList.add("is-error");
      note.textContent = String(e);
    } finally {
      button.disabled = false;
      button.textContent = "녹화 파일 mp4 로 바꾸기";
    }
  });

  $("auto-add").addEventListener("click", () => {
    rules.push({ title: "", scene: state.snap?.scenes[0] ?? "" });
    drawRules();
    $("auto-rules").querySelector(".rule-row:last-child input")?.focus();
  });

  // 장면 묶음
  $("col-select").addEventListener("change", () => swapCollection("collection_switch", $("col-select").value, "장면 묶음을 바꿨습니다."));
  $("col-new").addEventListener("click", async () => {
    const name = await ask("새 장면 묶음", "이름", `장면 묶음 ${collections.names.length + 1}`);
    if (name) swapCollection("collection_new", name, `빈 장면 묶음 '${name}' 을(를) 만들었습니다.`);
  });
  $("col-copy").addEventListener("click", async () => {
    const name = await ask("장면 묶음 복사", "새 이름", `${collections.current} 복사`);
    if (name) swapCollection("collection_copy", name, `'${name}' (으)로 복사했습니다.`);
  });
  $("col-rename").addEventListener("click", async () => {
    const name = await ask("장면 묶음 이름 바꾸기", "이름", collections.current);
    if (!name || name === collections.current) return;
    try {
      drawCollections(await invoke("collection_rename", { name }));
      setSay("이름을 바꿨습니다.");
    } catch (e) {
      setSay(String(e), true);
    }
  });
  $("col-remove").addEventListener("click", async () => {
    const others = collections.names.filter((name) => name !== collections.current).map((name) => ({ id: name, name }));
    if (!others.length) return;
    const picked = await choose("지울 장면 묶음", others, "지금 쓰는 장면 묶음은 지울 수 없습니다. 지우려면 먼저 다른 것으로 바꾸세요.");
    if (!picked) return;
    if (!(await confirmBox("장면 묶음 삭제", `'${picked.name}' 장면 묶음을 지웁니다. 안에 든 장면과 소스 배치가 모두 사라지고 되돌릴 수 없습니다.`, "삭제"))) return;
    try {
      drawCollections(await invoke("collection_remove", { name: picked.name }));
      setSay(`'${picked.name}' 을(를) 지웠습니다.`);
    } catch (e) {
      setSay(String(e), true);
    }
  });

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
  // 파일 창은 Windows 창이라 미리보기를 가릴 필요가 없지만, 그 앞의 확인 팝업은 웹 요소다.
  $("col-import").addEventListener("click", async () => {
    if (await confirmBox("장면 묶음 불러오기", "지금 있는 장면과 소스를 모두 지우고 파일의 것으로 바꿉니다. 필요하면 먼저 '파일로 내보내기'로 보관하세요.", "불러오기")) importCollection(null);
  });
  $("col-import-obs").addEventListener("click", async () => {
    if (!(await confirmBox("OBS 장면 묶음 가져오기", "지금 있는 장면과 소스를 모두 지우고 OBS 의 장면 모음으로 바꿉니다. OBS 전용 플러그인으로 만든 소스는 빠질 수 있습니다.", "가져오기"))) return;
    importCollection(await invoke("obs_scenes_dir"));
  });

  // 프로필
  $("profile-select").addEventListener("change", async () => {
    try {
      applyProfile(await invoke("profile_switch", { name: $("profile-select").value }));
    } catch (e) {
      setSay(String(e), true);
    }
    loadLibrary();
  });
  $("profile-new").addEventListener("click", async () => {
    const name = await ask("새 프로필", "이름", `프로필 ${profiles.names.length + 1}`);
    if (!name) return;
    try {
      drawProfiles(await invoke("profile_new", { name }));
      state.prefs = await invoke("prefs_get");
      fill();
      setSay(`지금 설정을 복사해 '${name}' 프로필을 만들었습니다.`);
    } catch (e) {
      setSay(String(e), true);
    }
  });
  $("profile-remove").addEventListener("click", async () => {
    const others = profiles.names.filter((name) => name !== profiles.current).map((name) => ({ id: name, name }));
    if (!others.length) return;
    const picked = await choose("지울 프로필", others, "지금 쓰는 프로필은 여기서 지우지 않습니다. 지우려면 먼저 다른 프로필로 바꾸세요.");
    if (!picked) return;
    if (!(await confirmBox("프로필 삭제", `'${picked.name}' 프로필의 설정을 지웁니다. 되돌릴 수 없습니다.`, "삭제"))) return;
    try {
      drawProfiles(await invoke("profile_remove", { name: picked.name }));
      setSay(`'${picked.name}' 프로필을 지웠습니다.`);
    } catch (e) {
      setSay(String(e), true);
    }
  });

  // 새 버전 확인
  $("update-run").addEventListener("click", async () => {
    const note = $("update-msg");
    note.classList.remove("is-error");
    note.textContent = "확인하는 중…";
    try {
      const found = await invoke("update_check");
      if (found.newer) {
        note.textContent = `새 버전 ${found.latest} 이(가) 나왔습니다. 지금 버전은 ${found.current} 입니다.`;
        note.append(el("button", { class: "link", type: "button", text: "받으러 가기", onclick: () => invoke("open_url", { url: found.url }).catch(() => {}) }));
      } else {
        note.textContent = `지금 가장 새 버전(${found.current})을 쓰고 있습니다.`;
      }
    } catch (e) {
      note.classList.add("is-error");
      note.textContent = String(e);
    }
  });
}
