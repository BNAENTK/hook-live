// 설정 화면. 값은 prefs 한 덩어리로 읽고 저장한다.
// 저장할 때는 방금 읽은 prefs 를 그대로 펼친 뒤 이 화면의 값만 덮어쓴다(모르는 키와 다른 화면이 바꾼 값을 지키려고).
import { $, el, invoke } from "./api.js";
import { ask, choose, confirmBox } from "./dialogs.js";
import { app, dirName, state } from "./shared.js";
import { checkNow, openUpdate } from "./update.js";
import { initCompat, loadCompat } from "./compat.js";
import { collectHotkeys, drawHotkeys, hotkeyLabel, keyInput } from "./hotkeys.js";
import { initGeneral, loadGeneral, saveGeneral } from "./general.js";
import { drawStudioSettings } from "./studio-settings.js";
import { fillRoutes, readRoutes, initTuning, refreshTuning, invalidTuning, filterSettings } from "./tuning.js";
import { collectOutputMore, fillOutputMore, initOutputMore, loadOutputMore } from "./output-more.js";

const CANVASES = [[1920, 1080], [1280, 720], [2560, 1440], [3840, 2160], [1080, 1920]];
const HEIGHTS = [[0, "방송 화면 크기 그대로"], [1080, "1080p 로 줄이기"], [720, "720p 로 줄이기"], [480, "480p 로 줄이기"], [360, "360p 로 줄이기"]];
const RATES = [["cbr", "고정 비트레이트 (CBR)"], ["vbr", "가변 비트레이트 (VBR)"], ["cqp", "품질 고정 (CQP)"]];
const SPEEDS = [["fast", "빠름 (PC 부담 적음)"], ["balanced", "균형"], ["quality", "화질 우선 (PC 부담 큼)"]];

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

// 단축키 목록은 hotkeys.js 가 그린다(동작 목록은 엔진의 표에서 온다).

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
  $("f-stream-max").hidden = $("set-stream-rate").value !== "vbr";
  $("f-rec-max").hidden = $("set-rec-rate").value !== "vbr";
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
  $("set-stream-max").value = p.stream_max_kbps || "";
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
  $("set-rec-max").value = p.record_max_kbps || "";
  $("set-rec-keyint").value = p.record_keyint ?? 2;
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
  // 목록을 엔진에서 받아 오느라 조금 늦게 그려진다. 그 사이 저장을 눌러도 앞서 그린 값이 나간다.
  drawHotkeys(p.hotkeys);

  // 자동화
  const auto = p.auto_scene ?? { enabled: false, rules: [], fallback: "" };
  $("auto-on").checked = !!auto.enabled;
  rules = (auto.rules ?? []).map((r) => ({ title: r.title ?? "", scene: r.scene ?? "" }));
  drawRules();
  $("auto-fallback-slot").replaceChildren(sceneSelect(auto.fallback ?? "", "바꾸지 않음"));
  $("set-tray-icon").checked = p.tray_icon !== false;
  $("set-tray").checked = !!p.tray_minimize;

  // 정보
  $("set-update").checked = !!p.auto_update;
  $("about").textContent = `HooK Live · OBS 엔진(libobs) ${state.snap?.obs_version ?? ""} · GPL-3.0 자유 소프트웨어입니다. 소스 코드와 라이선스 전문은 프로그램 폴더의 COPYING 과 THIRD-PARTY 파일을 보세요.`;

  syncFields();
  // 인코더별 설정, 영상·소리 형식, 네트워크, 녹화 파일 같은 고급 출력 설정(output-more.js).
  fillOutputMore(p);
  fillRoutes(p.output);
  refreshTuning();
  filterSettings(section);
}

async function save() {
  const issue = invalidTuning();
  if (issue) {
    showSection(issue.field.closest("[data-sec]").dataset.sec);
    issue.field.setAttribute("aria-invalid", "true");
    issue.field.setAttribute("aria-describedby", "set-msg");
    setSay(issue.message, true);
    issue.field.focus();
    issue.field.scrollIntoView({ block: "center" });
    return;
  }
  if ($("set-save").disabled) return;
  const [width, height] = $("set-canvas").value.split("x").map(Number);
  const hotkeys = collectHotkeys();
  let tracks = 0;
  for (const box of $("set-rec-tracks").querySelectorAll("input")) {
    if (box.checked) tracks |= 1 << Number(box.dataset.bit);
  }
  try {
    // 꾸미기 화면 등에서 그사이 바뀐 값(워터마크, 배경음악)을 덮어쓰지 않게 지금 값을 다시 읽는다.
    $("set-save").disabled = true;
    const fresh = await invoke("prefs_get");
    const prefs = {
      ...fresh,
      video: { width, height, fps: Number($("set-fps").value) },
      vertical: $("set-vertical").checked,

      stream_encoder: $("set-stream-enc").value,
      stream_rate: $("set-stream-rate").value,
      stream_video_kbps: clamp("set-stream-vb", 500, 51000, 6000),
      stream_max_kbps: clamp("set-stream-max", 0, 150000, 0),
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
      record_max_kbps: clamp("set-rec-max", 0, 150000, 0),
      record_keyint: clamp("set-rec-keyint", 1, 10, 2),
      record_cqp: clamp("set-rec-cqp", 1, 51, 20),
      record_speed: $("set-rec-speed").value,
      record_height: Number($("set-rec-height").value) || 0,
      record_tracks: tracks || 1,
      record_split_min: clamp("set-rec-split", 0, 1440, 0),
      record_remux: $("set-rec-remux").checked,
      replay_seconds: clamp("set-replay", 5, 600, 30),

      ptt_key: $("ptt-slot").querySelector("input")?.value ?? "",
      hotkeys,

      auto_scene: {
        enabled: $("auto-on").checked,
        rules: rules.filter((r) => r.title.trim() && r.scene).map((r) => ({ title: r.title.trim(), scene: r.scene })),
        fallback: $("auto-fallback-slot").querySelector("select")?.value ?? "",
      },
      tray_icon: $("set-tray-icon").checked,
      tray_minimize: $("set-tray").checked,
      auto_update: $("set-update").checked,
    };
    // 고급 출력 설정을 덮어쓴다. 잘못 적은 칸이 있으면 저장하지 않고 알린다.
    const problem = await collectOutputMore(prefs);
    if (problem) {
      setSay(problem, true);
      $("set-msg").focus();
      return;
    }
    Object.assign(prefs.output ??= {}, readRoutes());
    // 일반·접근성 설정은 프로필과 상관없이 따로 저장된다.
    await saveGeneral();
    const saved = await invoke("prefs_save", { prefs });
    state.prefs = saved.prefs;
    app.apply(saved.snap);
    fill();
    app.prefsChanged();
    if (saved.failed_hotkeys?.length) {
      setSay(`저장했습니다. 다만 이 단축키는 다른 프로그램이 쓰고 있어 잡지 못했습니다: ${saved.failed_hotkeys.map(hotkeyLabel).join(", ")}`, true);
    } else {
      setSay(saved.snap.streaming || saved.snap.recording || saved.snap.replay_seconds ?
        "저장했습니다. 출력 설정은 다음 시작부터 적용됩니다." : "저장했습니다.");
    }
  } catch (e) {
    setSay(String(e), true);
  } finally {
    $("set-save").disabled = false;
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
  $("set-search").value = "";
  filterSettings(section);
  if (state.prefs) refreshTuning();
  $("set-body").scrollTop = 0;
}

/** 설정 화면을 열 때 부른다. 값을 다시 읽어 채운다. */
export async function openSettings() {
  setSay("");
  showSection(section);
  try {
    const [prefs] = await Promise.all([invoke("prefs_get"), loadEncoders(), loadOutputMore()]);
    state.prefs = prefs;
    fill();
  } catch (e) {
    setSay(String(e), true);
  }
  // 듣기 장치·미터·스튜디오 모드·프로젝터·가상 카메라 칸(고르는 대로 바로 저장된다).
  drawStudioSettings();
  loadLibrary();
  loadCompat();
  loadGeneral();
}

export function initSettings() {
  initCompat();
  initGeneral();
  initOutputMore(openSettings);
  initTuning(() => filterSettings(section), setSay);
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
      setSay(`지금 설정을 복제해 '${name}' 프로필을 만들었습니다.`);
    } catch (e) {
      setSay(String(e), true);
    }
  });
  $("profile-create").addEventListener("click", async () => {
    const name = await ask("새 프로필 (기본값으로)", "이름", `프로필 ${profiles.names.length + 1}`);
    if (!name) return;
    try {
      applyProfile(await invoke("profile_create", { name }));
      setSay(`기본값으로 '${name}' 프로필을 만들었습니다.`);
    } catch (e) {
      setSay(String(e), true);
    }
    loadLibrary();
  });
  $("profile-rename").addEventListener("click", async () => {
    const name = await ask("프로필 이름 바꾸기", "이름", profiles.current);
    if (!name || name === profiles.current) return;
    try {
      drawProfiles(await invoke("profile_rename", { name }));
      setSay("프로필 이름을 바꿨습니다.");
    } catch (e) {
      setSay(String(e), true);
    }
  });
  $("profile-remove").addEventListener("click", async () => {
    if (profiles.names.length <= 1) return;
    const all = profiles.names.map((name) => ({ id: name, name: name === profiles.current ? `${name} (지금 쓰는 프로필)` : name }));
    const picked = await choose("지울 프로필", all, "지금 쓰는 프로필을 지우면 다른 프로필로 먼저 바꾼 뒤 지웁니다.");
    if (!picked) return;
    if (!(await confirmBox("프로필 삭제", `'${picked.id}' 프로필의 설정을 지웁니다. 되돌릴 수 없습니다.`, "삭제"))) return;
    try {
      const done = await invoke("profile_delete", { name: picked.id });
      if (done.switched) applyProfile(done.switched);
      drawProfiles(done.library);
      setSay(done.switched ? `'${picked.id}' 프로필을 지우고 '${done.library.current}' 프로필로 바꿨습니다.` : `'${picked.id}' 프로필을 지웠습니다.`);
    } catch (e) {
      setSay(String(e), true);
      loadLibrary();
    }
  });
  $("profile-export").addEventListener("click", async () => {
    const dir = await invoke("pick_folder", { title: "프로필을 내보낼 폴더 (이 안에 프로필 이름의 폴더가 생깁니다)" });
    if (!dir) return;
    try {
      const made = await invoke("profile_export", { dir });
      setSay(`내보냈습니다: ${made}`, false, { label: "폴더 열기", run: () => invoke("open_folder", { path: made }).catch(() => {}) });
    } catch (e) {
      setSay(String(e), true);
    }
  });
  $("profile-import").addEventListener("click", async () => {
    const dir = await invoke("pick_folder", { title: "가져올 프로필 폴더 (내보낼 때 생긴, 프로필 이름의 폴더)" });
    if (!dir) return;
    try {
      const before = profiles.names;
      const next = await invoke("profile_import", { dir });
      drawProfiles(next);
      const added = next.names.find((name) => !before.includes(name));
      setSay(`'${added ?? "프로필"}' 을(를) 가져왔습니다. 위 목록에서 고르면 그 프로필로 바뀝니다.`);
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
      const found = await checkNow();
      if (found.status === "error") {
        note.classList.add("is-error");
        note.textContent = found.error;
      } else if (found.status === "not-available") {
        note.textContent = `지금 가장 새 버전(${found.current})을 쓰고 있습니다.`;
      } else if (!found.installed) {
        note.textContent = `새 버전 ${found.version} 이(가) 나왔습니다. 설치하지 않고 돌리는 프로그램이라 직접 받아 설치해야 합니다.`;
        note.append(el("button", { class: "link", type: "button", text: "설치 파일 받기", onclick: () => invoke("open_url", { url: found.manual }).catch(() => {}) }));
      } else {
        // 받는 중이거나 다 받은 상태도 여기로 온다. 팝업이 지금 단계에 맞는 단추를 보여 준다.
        note.textContent = `새 버전 ${found.version} 이(가) 있습니다. 지금 버전은 ${found.current} 입니다.`;
        note.append(el("button", { class: "link", type: "button", text: "업데이트", onclick: openUpdate }));
      }
    } catch (e) {
      note.classList.add("is-error");
      note.textContent = String(e);
    }
  });
}
