// OBS "고급" 출력 방식의 설정 화면, 녹화 단추 옆의 단추들, 송출 대상의 인증 칸, 자동 구성 마법사.
// 설정 값은 prefs.output 한 덩어리에 들어 있다. 설정 화면(settings.js)이 채울 때와 저장할 때 이 모듈을 부른다.
// 화면 요소는 index.html 의 빈 자리(om-…)에 여기서 만들어 넣는다. 여럿이 같이 고치는 index.html 을 덜 건드리려는 것이다.
import { $, debounce, el, invoke, listen } from "./api.js";
import { openModal } from "./dialogs.js";
import { createPropsForm } from "./forms.js";
import { app, state } from "./shared.js";
import {
  COMMON_FPS, OLD_ENCODERS, colorWarning, encodersFor, fpsValue, fpsView, isTwitch, oldFormat, parseSize, scaledSizes,
} from "./output-logic.js";

const AUTO = "자동 (이 PC 에 맞게 고름)";
const FILTERS = [
  ["bilinear", "쌍선형 (가장 빠르지만 줄이면 흐릿함)"],
  ["area", "영역 (가중 합, 4·6·9 샘플)"],
  ["bicubic", "쌍입방 (선명하게 줄임, 16 샘플)"],
  ["lanczos", "란초스 (선명하게 줄임, 36 샘플)"],
];
const FORMATS = {
  NV12: "NV12 (8비트, 4:2:0, 2평면)",
  I420: "I420 (8비트, 4:2:0, 3평면)",
  I444: "I444 (8비트, 4:4:4, 3평면)",
  P010: "P010 (10비트, 4:2:0, 2평면)",
  I010: "I010 (10비트, 4:2:0, 3평면)",
  P216: "P216 (16비트, 4:2:2, 2평면)",
  P416: "P416 (16비트, 4:4:4, 2평면)",
  BGRA: "BGRA (8비트)",
};
const SPACES = { sRGB: "sRGB", 709: "Rec. 709", 601: "Rec. 601", "2100PQ": "Rec. 2100 (PQ)", "2100HLG": "Rec. 2100 (HLG)" };
const SPEAKERS = { mono: "모노", stereo: "스테레오", 2.1: "2.1", "4.0": "4.0", 4.1: "4.1", 5.1: "5.1", 7.1: "7.1" };
const CANVASES = ["1920x1080", "1280x720", "2560x1440", "3840x2160", "1080x1920", "720x1280"];
const TRACK_KBPS = [64, 96, 128, 160, 192, 224, 256, 320];

let options = null; // output_options 가 준 목록들. 못 읽었으면 null 이고, 그때는 예전 화면 그대로 둔다.
let refresh = async () => {};
const ui = {};
const entries = {}; // "역할:인코더 id" → { settings, busy, form }. 이 화면에서 연 인코더 양식.
const shown = {}; // 역할 → 지금 보이는 양식의 열쇠

// ── 작은 도구 ────────────────────────────────────────────────────────

function say(text, isError = true) {
  const msg = $("set-msg");
  if (!msg) return;
  msg.textContent = text;
  msg.classList.toggle("is-error", isError);
}

const field = (label, control) => el("label", { class: "field" }, el("span", { text: label }), control);
const check = (label, input) => el("label", { class: "check" }, input, label);
const box = () => el("input", { type: "checkbox" });
const line = (placeholder = "") => el("input", { type: "text", spellcheck: false, placeholder });
const number = (min, max, step = 1) => el("input", { type: "number", min: String(min), max: String(max), step: String(step) });
const grid = (...kids) => el("div", { class: "grid2" }, ...kids);
const hint = (text) => el("p", { class: "hint", text });

/** 목록을 채우고 값을 고른다. 목록에 없는 값은 지우지 않고 맨 끝에 보여 준다. */
function setOptions(node, pairs, value = node.value) {
  const now = String(value ?? "");
  node.replaceChildren(...pairs.map(([v, label]) => el("option", { value: String(v), text: label })));
  if (now && !pairs.some(([v]) => String(v) === now)) node.append(el("option", { value: now, text: `${now} (지금은 고를 수 없음)` }));
  node.value = now || String(pairs[0]?.[0] ?? "");
}

function select(pairs = []) {
  const node = el("select", {});
  setOptions(node, pairs);
  return node;
}

function intOf(node, low, high, fallback) {
  const value = node.value === "" ? fallback : Math.round(Number(node.value));
  return Number.isNaN(value) ? fallback : Math.max(low, Math.min(high, value));
}

/** 인코더 목록의 값. '자동'은 빈 글자로 저장한다. */
const encoderId = (node) => (node.value === "auto" ? "" : node.value);

// ── 화면 만들기 ──────────────────────────────────────────────────────

function buildVideo() {
  const root = $("om-video");
  if (!root) return;
  ui.canvas = line("1920x1080");
  ui.canvas.setAttribute("list", "om-canvas-list");
  ui.out = line("방송 화면과 같게");
  ui.out.setAttribute("list", "om-out-list");
  ui.canvasList = el("datalist", { id: "om-canvas-list" });
  ui.outList = el("datalist", { id: "om-out-list" });
  ui.filter = select(FILTERS);
  ui.fpsMode = select([["common", "일반 FPS 값"], ["integer", "정수 FPS 값"], ["fraction", "분수 FPS 값"]]);
  ui.fpsCommon = select(COMMON_FPS.map(([label], i) => [i, label]));
  ui.fpsInt = number(1, 240);
  ui.fpsNum = number(1, 1000000);
  ui.fpsDen = number(1, 1000000);
  ui.format = select(Object.entries(FORMATS));
  ui.space = select(Object.entries(SPACES));
  ui.range = select([["partial", "제한"], ["full", "전체"]]);
  ui.sdr = number(80, 480);
  ui.hdr = number(400, 10000);
  ui.renderer = select([["d3d11", "Direct3D 11"], ["opengl", "OpenGL"]]);
  ui.fRenderer = field("렌더러", ui.renderer);
  ui.fFilter = field("축소 필터", ui.filter);
  ui.fCommon = field("FPS 값", ui.fpsCommon);
  ui.fInt = field("FPS 값 (1~240)", ui.fpsInt);
  ui.fFraction = el("div", { class: "field" }, el("span", { text: "FPS 값 (분자 / 분모)" }), el("div", { class: "row om-fraction" }, ui.fpsNum, el("span", { text: "/" }), ui.fpsDen));
  ui.colorWarn = el("p", { class: "msg is-error" });
  ui.videoNote = hint("");
  root.append(
    ui.canvasList,
    ui.outList,
    grid(
      field("방송 화면(캔버스) 크기", ui.canvas),
      field("출력(축소) 크기", ui.out),
      ui.fFilter,
      field("초당 장수(fps) 정하는 방식", ui.fpsMode),
      ui.fCommon,
      ui.fInt,
      ui.fFraction,
      field("색 형식", ui.format),
      field("색 공간", ui.space),
      field("색 범위", ui.range),
      field("SDR 흰색 수준 (nit)", ui.sdr),
      field("HDR 최대 밝기 (nit)", ui.hdr),
      ui.fRenderer,
    ),
    ui.colorWarn,
    hint("크기는 목록에서 고르거나 1600x900 처럼 가로x세로로 직접 적습니다. 출력 크기를 비우면 방송 화면 크기 그대로 내보냅니다."),
    ui.videoNote,
  );
  ui.canvas.addEventListener("input", syncVideo);
  ui.out.addEventListener("input", syncVideo);
  for (const node of [ui.fpsMode, ui.format, ui.space]) node.addEventListener("change", syncVideo);
}

function buildAudio() {
  const root = $("om-audio");
  if (!root) return;
  ui.rate = select([[44100, "44.1 kHz"], [48000, "48 kHz"]]);
  ui.speakers = select(Object.entries(SPEAKERS));
  ui.ducking = box();
  ui.audioNote = hint("");
  ui.trackKbps = [];
  ui.trackNames = [];
  const rows = Array.from({ length: 6 }, (_, i) => {
    const kbps = select([[0, "기본값"], ...TRACK_KBPS.map((v) => [v, `${v} kbps`])]);
    const name = line(`트랙 ${i + 1}`);
    kbps.setAttribute("aria-label", `트랙 ${i + 1} 비트레이트`);
    name.setAttribute("aria-label", `트랙 ${i + 1} 이름`);
    ui.trackKbps.push(kbps);
    ui.trackNames.push(name);
    return el("div", { class: "om-track" }, el("span", { text: `트랙 ${i + 1}` }), kbps, name);
  });
  root.append(
    el("h2", { text: "소리 형식" }),
    grid(field("샘플레이트", ui.rate), field("채널", ui.speakers)),
    check("Windows 가 통화 소리에 맞춰 이 프로그램 소리를 줄이지 못하게 하기 (오디오 더킹 끄기)", ui.ducking),
    hint("샘플레이트와 채널은 다음에 프로그램을 켤 때부터 바뀝니다. 더킹 끄기는 저장하면 바로 먹습니다."),
    ui.audioNote,
    el("h2", { class: "om-gap", text: "소리 트랙" }),
    ...rows,
    hint("비트레이트를 '기본값'으로 두면 송출·녹화 설정의 소리 비트레이트를 씁니다. 이름은 녹화 파일의 소리 트랙 제목으로 들어갑니다."),
  );
}

function buildStream() {
  const root = $("om-stream");
  if (!root) return;
  ui.streamNote = hint("");
  ui.streamForm = el("div", { class: "om-form", hidden: true });
  ui.vertForm = el("div", { class: "om-form", hidden: true });
  ui.vertEnc = select([["", "가로 화면과 같게"]]);
  ui.streamAudio = select([["", "AAC (기본)"]]);
  ui.streamScale = line("비우면 위 '출력 크기'를 따름");
  ui.streamScale.setAttribute("list", "om-out-list");
  ui.streamFilter = select(FILTERS);
  root.append(
    ui.streamNote,
    ui.streamForm,
    grid(
      field("세로 화면 인코더", ui.vertEnc),
      field("소리 인코더", ui.streamAudio),
      field("출력 크기 직접 입력 (가로x세로)", ui.streamScale),
      field("크기를 다시 맞출 때의 필터", ui.streamFilter),
    ),
    ui.vertForm,
  );
  $("set-stream-enc").addEventListener("change", syncStream);
  ui.vertEnc.addEventListener("change", syncStream);
}

function buildNetwork() {
  const root = $("om-network");
  if (!root) return;
  ui.dynamic = box();
  ui.bindIp = select();
  ui.ipFamily = select();
  ui.reconnect = box();
  ui.retrySec = number(1, 30);
  ui.maxRetries = number(1, 10000);
  ui.preserve = box();
  ui.socketLoop = box();
  ui.lowLatency = box();
  ui.vodTrack = select([[0, "쓰지 않음"], ...Array.from({ length: 6 }, (_, i) => [i + 1, `트랙 ${i + 1}`])]);
  ui.fRetry = grid(field("다시 시도하는 간격 (초)", ui.retrySec), field("다시 시도하는 횟수", ui.maxRetries));
  root.append(
    el("h2", { text: "네트워크" }),
    check("네트워크가 밀리면 프레임을 버리는 대신 비트레이트를 낮추기 (동적 비트레이트, RTMP)", ui.dynamic),
    grid(field("내보낼 네트워크 장치 (바인드 IP)", ui.bindIp), field("IP 계열", ui.ipFamily)),
    check("연결이 끊기면 자동으로 다시 연결", ui.reconnect),
    ui.fRetry,
    check("송출 지연을 쓸 때, 다시 연결되면 끊긴 자리부터 이어서 보내기", ui.preserve),
    check("네트워크 최적화 사용", ui.socketLoop),
    check("낮은 지연 모드 (TCP 조절)", ui.lowLatency),
    hint("네트워크 최적화와 낮은 지연 모드는 RTMP 송출에만 먹습니다. 바꾼 값은 다음에 송출을 시작할 때부터 쓰입니다."),
    el("h2", { class: "om-gap", text: "트위치" }),
    field("다시보기(VOD)에 넣을 소리 트랙", ui.vodTrack),
    hint("송출에 쓰는 트랙과 다른 트랙을 고르면, 트위치 다시보기에는 그 트랙의 소리가 들어갑니다(예: 음악을 뺀 트랙). 대역폭 시험 모드는 송출 대상을 고치는 창에 있습니다. 트위치 '향상된 방송'(여러 화질 동시 송출)은 지원하지 않습니다."),
  );
  ui.reconnect.addEventListener("change", syncNetwork);
}

function buildRecord() {
  const file = $("om-rec-file");
  if (file) {
    ui.recKind = select([["standard", "표준"], ["ffmpeg", "사용자 지정 출력 (FFmpeg)"]]);
    ui.split = select([["manual", "나누지 않음 (녹화 단추 옆 '나누기'로만)"], ["time", "시간으로 나누기"], ["size", "크기로 나누기"]]);
    ui.splitMb = number(20, 1048576);
    ui.splitReset = box();
    ui.nameFormat = line("비우면 '날짜 시각' (예전 방식)");
    ui.noSpaces = box();
    ui.overwrite = box();
    ui.muxer = line("예: movflags=faststart");
    ui.namePreview = hint("");
    ui.fSplit = field("파일 나누기", ui.split);
    ui.fSplitMb = field("나눌 크기 (MB)", ui.splitMb);
    ui.fSplitReset = check("파일을 나눌 때마다 시간을 0 부터 다시 세기", ui.splitReset);
    ui.fMuxer = field("muxer 설정 (키=값 키=값)", ui.muxer);
    file.append(
      grid(field("녹화 종류", ui.recKind), ui.fSplit, ui.fSplitMb, field("파일 이름 형식", ui.nameFormat)),
      ui.fSplitReset,
      check("공백 없는 파일 이름 만들기", ui.noSpaces),
      check("같은 이름의 파일이 있으면 덮어쓰기", ui.overwrite),
      ui.namePreview,
      hint("형식 지정자: %CCYY 연도 · %YY 두 자리 연도 · %MM 월 · %DD 일 · %hh 시 · %mm 분 · %ss 초 · %A %a 요일 · %B %b 달 이름 · %p 오전/오후 · %I 12시간제 시 · %z %Z 시간대 · %FPS 초당 장수 · %CRES 방송 화면 크기 · %ORES 출력 크기 · %VF 색 형식 · %% 퍼센트. 다시보기 파일에도 같은 형식을 씁니다."),
      ui.fMuxer,
    );
    const preview = debounce(showNamePreview, 250);
    ui.nameFormat.addEventListener("input", preview);
    ui.noSpaces.addEventListener("change", preview);
    ui.recKind.addEventListener("change", syncRecord);
    ui.split.addEventListener("change", syncRecord);
    $("set-rec-format").addEventListener("change", syncRecord);
  }
  const enc = $("om-rec-enc");
  if (enc) {
    ui.recForm = el("div", { class: "om-form", hidden: true });
    ui.recAudio = select([["", "AAC (기본)"]]);
    ui.recScale = line("비우면 위 '출력 크기'를 따름");
    ui.recScale.setAttribute("list", "om-out-list");
    ui.recFilter = select(FILTERS);
    ui.recNote = hint("");
    enc.append(
      ui.recNote,
      ui.recForm,
      grid(
        field("소리 인코더", ui.recAudio),
        field("출력 크기 직접 입력 (가로x세로)", ui.recScale),
        field("크기를 다시 맞출 때의 필터", ui.recFilter),
      ),
    );
    $("set-rec-enc").addEventListener("change", syncRecord);
  }
  const replay = $("om-replay");
  if (replay) {
    ui.replayPrefix = line("앞말");
    ui.replaySuffix = line("뒷말");
    ui.replayMb = number(16, 8192);
    ui.replayMb.id = "set-replay-mb";
    replay.append(grid(
      field("다시보기 파일 이름의 앞말", ui.replayPrefix),
      field("다시보기 파일 이름의 뒷말", ui.replaySuffix),
      field("다시보기 버퍼 메모리 한도 (MB)", ui.replayMb),
    ));
  }
}

function buildFfmpeg() {
  const root = $("om-ffmpeg");
  if (!root) return;
  ui.ffTo = select([["file", "파일로 저장 (녹화 폴더)"], ["url", "주소로 보내기"]]);
  ui.ffUrl = line("예: udp://239.0.0.1:1234 · rtmp://…");
  ui.ffExt = line("mp4");
  ui.ffFormat = select([FF_AUTO_FORMAT]);
  ui.ffMuxer = line("키=값 키=값");
  ui.ffVenc = select([FF_DEFAULT_ENCODER]);
  ui.ffVkbps = number(100, 300000, 100);
  ui.ffGop = number(1, 10000);
  ui.ffVset = line("예: preset=veryfast profile=high");
  ui.ffScale = line("비우면 방송 화면 크기 그대로");
  ui.ffScale.setAttribute("list", "om-out-list");
  ui.ffAenc = select([FF_DEFAULT_ENCODER]);
  ui.ffAkbps = number(32, 4096);
  ui.ffAset = line("키=값 키=값");
  ui.ffTracks = el("div", { class: "tracks" },
    Array.from({ length: 6 }, (_, i) => el("label", { class: "check" }, el("input", { type: "checkbox", "data-bit": String(i) }), String(i + 1))));
  ui.fFfUrl = field("보낼 주소", ui.ffUrl);
  ui.fFfExt = field("파일 확장자", ui.ffExt);
  root.append(
    el("h2", { text: "사용자 지정 출력 (FFmpeg)" }),
    hint("녹화 종류를 '사용자 지정 출력'으로 두면 녹화 단추가 이 출력을 돌립니다. 위의 녹화 형식과 녹화 인코더 설정은 쓰이지 않습니다."),
    grid(
      field("내보내는 곳", ui.ffTo),
      ui.fFfUrl,
      ui.fFfExt,
      field("컨테이너 형식", ui.ffFormat),
      field("muxer 설정", ui.ffMuxer),
      field("영상 인코더", ui.ffVenc),
      field("영상 비트레이트 (kbps)", ui.ffVkbps),
      field("키프레임 간격 (프레임 수)", ui.ffGop),
      field("영상 인코더 설정", ui.ffVset),
      field("크기 다시 맞추기 (가로x세로)", ui.ffScale),
      field("소리 인코더", ui.ffAenc),
      field("소리 비트레이트 (kbps)", ui.ffAkbps),
      field("소리 인코더 설정", ui.ffAset),
    ),
    el("div", { class: "field" }, el("span", { text: "담을 소리 트랙" }), ui.ffTracks),
    hint("컨테이너 형식과 인코더는 프로그램에 든 FFmpeg 이 쓸 수 있는 것 가운데서 고릅니다. 형식을 고르면 그 형식에 담을 수 있는 인코더만 남습니다. 일시 정지는 되지만 파일 나누기와 챕터는 되지 않습니다."),
  );
  ui.ffTo.addEventListener("change", syncRecord);
  ui.ffFormat.addEventListener("change", () => {
    // 형식을 바꾸면 그 형식이 흔히 쓰는 확장자로 맞추고, 인코더 목록을 그 형식에 맞게 다시 거른다.
    const ext = ffFormats.find((f) => f.name === ui.ffFormat.value)?.extension;
    if (ext) ui.ffExt.value = ext;
    loadFfEncoders(ui.ffVenc.value, ui.ffAenc.value);
    syncRecord();
  });
}

const FF_AUTO_FORMAT = ["", "자동 (확장자나 주소로 정함)"];
const FF_DEFAULT_ENCODER = ["", "형식의 기본 인코더"];
let ffFormats = [];

/** FFmpeg 이 아는 컨테이너 형식으로 목록을 채운다. 저장해 둔 값은 목록에 없어도 남겨 둔다. */
async function loadFfFormats(value) {
  setOptions(ui.ffFormat, [FF_AUTO_FORMAT], value);
  try {
    ffFormats = await invoke("ffmpeg_formats");
  } catch {
    ffFormats = [];
  }
  const kind = (f) => (f.video && !f.audio ? " (영상만)" : f.audio && !f.video ? " (소리만)" : "");
  setOptions(ui.ffFormat, [FF_AUTO_FORMAT, ...ffFormats.map((f) => [f.name, `${f.name}${kind(f)} — ${f.long_name || f.name}`])], value);
}

/** 고른 형식에 담을 수 있는 인코더로 영상·소리 인코더 목록을 채운다. */
async function loadFfEncoders(video, audio) {
  setOptions(ui.ffVenc, [FF_DEFAULT_ENCODER], video);
  setOptions(ui.ffAenc, [FF_DEFAULT_ENCODER], audio);
  let list = [];
  try {
    list = await invoke("ffmpeg_encoders", { format: ui.ffFormat.value });
  } catch {
    list = [];
  }
  const pairs = (isVideo) => [
    FF_DEFAULT_ENCODER,
    ...list.filter((c) => c.video === isVideo).map((c) => [c.name, `${c.name}${c.default ? " (기본)" : ""} — ${c.long_name || c.name}`]),
  ];
  setOptions(ui.ffVenc, pairs(true), video);
  setOptions(ui.ffAenc, pairs(false), audio);
}

function buildAuto() {
  const root = $("om-auto");
  if (!root) return;
  root.append(
    el("h2", { text: "자동 구성 마법사" }),
    el("p", { class: "hint row-gap", text: "이 PC 의 인코더와 성능을 시험해 송출이나 녹화에 알맞은 설정을 권합니다. 권한 설정은 보여 준 뒤 '적용'을 눌러야 바뀝니다." }),
    el("button", { class: "btn", type: "button", text: "자동 구성 마법사 열기", onclick: openWizard }),
  );
}

// ── 맞물리는 칸 ──────────────────────────────────────────────────────

function syncVideo() {
  const canvas = parseSize(ui.canvas.value);
  if (canvas) {
    ui.outList.replaceChildren(...scaledSizes(canvas.width, canvas.height).map((value) => el("option", { value })));
  }
  const out = parseSize(ui.out.value);
  // 출력 크기가 방송 화면과 같으면 줄이는 일이 없어 필터를 쓰지 않는다(OBS 도 이때 칸을 잠근다).
  const scaled = !!out && !!canvas && (out.width !== canvas.width || out.height !== canvas.height);
  ui.filter.disabled = !scaled;
  ui.fFilter.classList.toggle("is-dim", !scaled);
  ui.fCommon.hidden = ui.fpsMode.value !== "common";
  ui.fInt.hidden = ui.fpsMode.value !== "integer";
  ui.fFraction.hidden = ui.fpsMode.value !== "fraction";
  ui.colorWarn.textContent = colorWarning(ui.format.value, ui.space.value);
}

function syncNetwork() {
  ui.fRetry.classList.toggle("is-dim", !ui.reconnect.checked);
  ui.retrySec.disabled = !ui.reconnect.checked;
  ui.maxRetries.disabled = !ui.reconnect.checked;
}

/** 인코더 양식을 그 자리에 놓는다. `id` 가 비어 있으면 치운다. */
function mount(role, id, slot, title) {
  const key = id ? `${role}:${id}` : "";
  if (shown[role] === key) return;
  shown[role] = key;
  if (!key) {
    slot.hidden = true;
    slot.replaceChildren();
    return;
  }
  let entry = entries[key];
  if (!entry) {
    entry = entries[key] = { settings: null, busy: 0, form: null };
    const read = async () => {
      entry.busy += 1;
      try {
        const dto = await invoke("encoder_form", { role, id, settings: entry.settings });
        // 처음 읽을 때만 엔진이 준 값(인코더 기본값 위에 넣어 둔 값)을 받는다. 그 뒤로는 고친 값이 여기 쌓인다.
        entry.settings ??= dto.settings;
        return dto;
      } finally {
        entry.busy -= 1;
      }
    };
    entry.form = createPropsForm({
      load: read,
      update: (patch) => {
        entry.settings = { ...(entry.settings ?? {}), ...patch };
        return read();
      },
      click: () => read(),
      onError: (text) => say(text),
    });
  }
  slot.hidden = false;
  slot.replaceChildren(el("h3", { class: "om-title", text: title }), entry.form.node);
}

/** 인코더를 직접 고르면 그 인코더의 양식이 간단한 칸(전송 방식, 비트레이트, 속도)을 대신한다. */
function simpleFields(ids) {
  return ids.map((id) => {
    const node = $(id);
    return node?.classList.contains("field") ? node : node?.closest("label");
  }).filter(Boolean);
}

function syncStream() {
  if (!options || !ui.streamForm) return;
  const id = encoderId($("set-stream-enc"));
  $("stream-tune").hidden = !!id;
  for (const node of simpleFields(["set-stream-rate", "f-stream-vb", "f-stream-max", "f-stream-cqp", "set-stream-keyint", "set-stream-speed"])) {
    node.classList.toggle("om-off", !!id);
  }
  mount("stream", id, ui.streamForm, "송출 인코더 세부 설정");
  const vertical = ui.vertEnc.value;
  $("f-vertical-vb").classList.toggle("om-off", !!vertical);
  mount("vertical", vertical, ui.vertForm, "세로 화면 인코더 세부 설정");
}

function containerOf(id) {
  return options?.containers.find((c) => c.id === id) ?? null;
}

function syncRecord() {
  if (!options || !ui.recKind) return;
  const custom = ui.recKind.value === "ffmpeg";
  $("om-ffmpeg")?.classList.toggle("om-off", !custom);
  // 사용자 지정 출력은 형식과 인코더를 스스로 정한다. 쓰이지 않는 칸은 감춘다.
  $("set-rec-enc").closest("section")?.classList.toggle("om-off", custom);
  $("set-rec-format").closest("label")?.classList.toggle("om-off", custom);
  $("f-rec-remux")?.classList.toggle("om-off", custom);
  ui.fSplit.classList.toggle("om-off", custom);
  ui.fMuxer.classList.toggle("om-off", custom);
  const split = custom ? "manual" : ui.split.value;
  $("set-rec-split").closest("label")?.classList.toggle("om-off", split !== "time");
  ui.fSplitMb.classList.toggle("om-off", split !== "size");
  ui.fSplitReset.classList.toggle("om-off", split === "manual");
  ui.fFfUrl.classList.toggle("om-off", ui.ffTo.value !== "url");
  ui.fFfExt.classList.toggle("om-off", ui.ffTo.value !== "file");

  // 고른 형식이 담을 수 있는 코덱의 인코더만 보여 준다.
  const takes = containerOf($("set-rec-format").value)?.codecs ?? [];
  const video = encodersFor(options.encoders, true, takes);
  setOptions($("set-rec-enc"), [["auto", AUTO], ...video.map((e) => [e.id, e.name])]);
  const audio = encodersFor(options.encoders, false, takes).filter((e) => e.id !== "ffmpeg_aac");
  setOptions(ui.recAudio, [["", "AAC (기본)"], ...audio.map((e) => [e.id, e.name])]);
  ui.recNote.textContent = takes.length ? `이 형식이 담을 수 있는 코덱: ${takes.join(", ").toUpperCase()}` : "";

  const id = encoderId($("set-rec-enc"));
  for (const node of simpleFields(["set-rec-rate", "f-rec-vb", "f-rec-max", "set-rec-keyint", "f-rec-cqp", "set-rec-speed"])) node.classList.toggle("om-off", !!id);
  mount("record", custom ? "" : id, ui.recForm, "녹화 인코더 세부 설정");
  showNamePreview();
}

async function showNamePreview() {
  if (!ui.namePreview) return;
  const format = ui.nameFormat.value.trim();
  if (!format) {
    ui.namePreview.textContent = "파일 이름 예: 2026-01-31 21-05-09.123 (형식을 비워 둔 예전 방식)";
    return;
  }
  const custom = ui.recKind.value === "ffmpeg";
  const extension = custom ? ui.ffExt.value.trim() || "mp4" : containerOf($("set-rec-format").value)?.ext ?? "mkv";
  try {
    const name = await invoke("file_name_preview", { format, noSpaces: ui.noSpaces.checked, extension });
    ui.namePreview.textContent = `파일 이름 예: ${name}`;
  } catch {
    ui.namePreview.textContent = "";
  }
}

// ── 채우기 ───────────────────────────────────────────────────────────

/** 설정 화면을 열 때마다 목록을 다시 읽는다(켜 둔 송출 대상이 바뀌면 받는 코덱도 바뀐다). 실패해도 던지지 않는다. */
export async function loadOutputMore() {
  try {
    options = await invoke("output_options");
  } catch (e) {
    options = null;
    console.warn("고급 출력 설정 목록을 읽지 못했다", e);
  }
}

/** settings.js 의 fill() 끝에서 부른다. */
export function fillOutputMore(p) {
  if (!options || !p || !ui.canvas) return;
  const o = p.output ?? {};
  const v = o.video ?? {};
  const file = o.file ?? {};
  const net = o.network ?? {};
  const ff = o.ffmpeg ?? {};
  // 저장하거나 프로필을 바꾼 뒤에는 넣어 둔 값을 다시 읽게 양식을 버린다.
  for (const key of Object.keys(entries)) delete entries[key];
  for (const key of Object.keys(shown)) delete shown[key];

  // 영상. 이 모듈의 칸이 예전의 크기·fps 목록을 대신한다.
  $("set-canvas").closest(".grid2").hidden = true;
  ui.canvas.value = `${p.video.width}x${p.video.height}`;
  ui.canvasList.replaceChildren(...CANVASES.map((value) => el("option", { value })));
  ui.out.value = v.out_width && v.out_height ? `${v.out_width}x${v.out_height}` : "";
  ui.filter.value = v.filter ?? "lanczos";
  const fps = fpsView(p.video.fps, v.fps_num ?? 0, v.fps_den ?? 0);
  ui.fpsMode.value = fps.mode;
  ui.fpsCommon.value = String(fps.common);
  ui.fpsInt.value = fps.int;
  ui.fpsNum.value = fps.num;
  ui.fpsDen.value = fps.den;
  setOptions(ui.format, options.video_formats.map((f) => [f, FORMATS[f] ?? f]), v.format ?? "NV12");
  setOptions(ui.space, options.color_spaces.map((s) => [s, SPACES[s] ?? s]), v.space ?? "709");
  ui.range.value = v.range ?? "partial";
  ui.sdr.value = v.sdr_white ?? 300;
  ui.hdr.value = v.hdr_peak ?? 1000;
  ui.fRenderer.hidden = !options.opengl;
  ui.renderer.value = options.opengl ? o.renderer ?? "d3d11" : "d3d11";
  const run = options.running;
  ui.videoNote.textContent = !options.opengl
    ? ""
    : run.renderer !== ui.renderer.value
      ? `렌더러는 다음에 프로그램을 켤 때부터 바뀝니다. 지금은 ${run.renderer === "opengl" ? "OpenGL" : "Direct3D 11"} 로 돌고 있습니다.`
      : "렌더러를 바꾸면 다음에 프로그램을 켤 때부터 먹습니다.";

  // 소리
  ui.rate.value = String(o.sample_rate ?? 48000);
  setOptions(ui.speakers, options.speakers.map((s) => [s, SPEAKERS[s] ?? s]), o.speakers ?? "stereo");
  ui.ducking.checked = !!o.disable_ducking;
  const pending = run.sample_rate !== Number(ui.rate.value) || run.speakers !== ui.speakers.value;
  ui.audioNote.textContent = pending
    ? `지금은 ${run.sample_rate / 1000} kHz · ${SPEAKERS[run.speakers] ?? run.speakers} 로 돌고 있습니다. 바꾼 값은 프로그램을 다시 켜면 먹습니다.`
    : "";
  ui.trackKbps.forEach((node, i) => setOptions(node, [[0, "기본값"], ...TRACK_KBPS.map((k) => [k, `${k} kbps`])], String(o.track_kbps?.[i] ?? 0)));
  ui.trackNames.forEach((node, i) => {
    node.value = o.track_names?.[i] ?? "";
  });

  // 송출. 켜 둔 송출 대상이 모두 받는 코덱의 인코더만 보여 준다.
  const video = encodersFor(options.encoders, true, options.stream_video);
  setOptions($("set-stream-enc"), [["auto", AUTO], ...video.map((e) => [e.id, e.name])], o.stream_encoder || OLD_ENCODERS[p.stream_encoder] || "auto");
  const vertical = encodersFor(options.encoders, true, options.vertical_video);
  setOptions(ui.vertEnc, [["", "가로 화면과 같게"], ...vertical.map((e) => [e.id, e.name])], o.vertical_encoder ?? "");
  const audio = encodersFor(options.encoders, false, options.stream_audio).filter((e) => e.id !== "ffmpeg_aac");
  setOptions(ui.streamAudio, [["", "AAC (기본)"], ...audio.map((e) => [e.id, e.name])], o.stream_audio_encoder ?? "");
  ui.streamScale.value = o.stream_scale ?? "";
  ui.streamFilter.value = o.stream_scale_filter ?? "bicubic";
  ui.streamNote.textContent = options.stream_video.length
    ? `켜 둔 가로 화면 송출 대상이 받는 영상 코덱: ${options.stream_video.join(", ").toUpperCase()}. 인코더 목록에는 이 코덱의 인코더만 나옵니다.`
    : "";

  // 네트워크
  ui.dynamic.checked = !!net.dynamic_bitrate;
  setOptions(ui.bindIp, options.bind_ips.map((c) => [c.value, c.value === "default" ? "기본값" : c.label]), net.bind_ip ?? "default");
  setOptions(ui.ipFamily, options.ip_families.map((c) => [c.value, c.value === "IPv4+IPv6" ? "IPv4 와 IPv6 (기본값)" : `${c.value} 만`]), net.ip_family ?? "IPv4+IPv6");
  ui.reconnect.checked = net.reconnect !== false;
  ui.retrySec.value = net.retry_sec ?? 2;
  ui.maxRetries.value = net.max_retries ?? 10;
  ui.preserve.checked = net.delay_preserve !== false;
  ui.socketLoop.checked = !!net.new_socket_loop;
  ui.lowLatency.checked = !!net.low_latency;
  ui.vodTrack.value = String(o.vod_track ?? 0);

  // 녹화
  const container = file.container || (p.record_format === "mp4" ? "hybrid_mp4" : p.record_format);
  setOptions($("set-rec-format"), options.containers.map((c) => [c.id, c.name]), container);
  ui.recKind.value = ff.enabled ? "ffmpeg" : "standard";
  ui.split.value = !file.split || file.split === "auto" ? ((p.record_split_min ?? 0) > 0 ? "time" : "manual") : file.split;
  const splitLabel = $("set-rec-split").closest("label")?.querySelector("span");
  if (splitLabel) splitLabel.textContent = "나누는 시간 (분)";
  ui.splitMb.value = file.split_mb ?? 2048;
  ui.splitReset.checked = !!file.split_reset;
  ui.nameFormat.value = file.name_format ?? "";
  ui.nameFormat.title = `OBS 기본 형식: ${options.name_format}`;
  ui.noSpaces.checked = !!file.no_spaces;
  ui.overwrite.checked = !!file.overwrite;
  ui.muxer.value = file.muxer ?? "";
  ui.recScale.value = o.record_scale ?? "";
  ui.recFilter.value = o.record_scale_filter ?? "bicubic";
  ui.replayPrefix.value = file.replay_prefix ?? "Replay";
  ui.replaySuffix.value = file.replay_suffix ?? "";
  ui.replayMb.value = file.replay_mb ?? 256;

  // 사용자 지정 출력
  ui.ffTo.value = ff.to_file === false ? "url" : "file";
  ui.ffUrl.value = ff.url ?? "";
  ui.ffExt.value = ff.extension ?? "mp4";
  ui.ffMuxer.value = ff.muxer ?? "";
  ui.ffVkbps.value = ff.video_kbps ?? 2500;
  ui.ffGop.value = ff.gop ?? 250;
  ui.ffVset.value = ff.video_settings ?? "";
  ui.ffScale.value = ff.width && ff.height ? `${ff.width}x${ff.height}` : "";
  // 형식 목록을 먼저 채워야 그 형식에 맞는 인코더를 물을 수 있다. 채우는 동안에도 저장해 둔 값은 칸에 남는다.
  setOptions(ui.ffVenc, [FF_DEFAULT_ENCODER], ff.video_encoder ?? "");
  setOptions(ui.ffAenc, [FF_DEFAULT_ENCODER], ff.audio_encoder ?? "");
  loadFfFormats(ff.format ?? "").then(() => loadFfEncoders(ff.video_encoder ?? "", ff.audio_encoder ?? ""));
  ui.ffAkbps.value = ff.audio_kbps ?? 160;
  ui.ffAset.value = ff.audio_settings ?? "";
  for (const node of ui.ffTracks.querySelectorAll("input")) node.checked = !!((ff.tracks ?? 1) & (1 << Number(node.dataset.bit)));

  syncVideo();
  syncNetwork();
  syncStream();
  // 형식에 맞춰 인코더 목록을 거른 뒤에도 고른 값이 남게, 값을 먼저 넣고 부른다.
  const recEnc = o.record_encoder || OLD_ENCODERS[p.record_encoder] || "auto";
  const recAudio = o.record_audio_encoder ?? "";
  setOptions($("set-rec-enc"), [["auto", AUTO]], recEnc);
  setOptions(ui.recAudio, [["", "AAC (기본)"]], recAudio);
  syncRecord();
}

// ── 저장 ─────────────────────────────────────────────────────────────

/** 양식에서 아직 보내지 않은 값을 보내고, 엔진이 답할 때까지 기다린다. */
async function settle() {
  const all = Object.values(entries);
  for (const entry of all) entry.form.flush();
  for (let i = 0; i < 150; i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 20));
    if (!all.some((entry) => entry.busy > 0)) return;
  }
}

/** 크기 칸 하나를 읽는다. 비어 있으면 "", 잘못 적었으면 null. */
function sizeText(node) {
  const text = node.value.trim();
  if (!text) return "";
  const size = parseSize(text);
  return size ? `${size.width}x${size.height}` : null;
}

/**
 * settings.js 의 save() 가 prefs 를 만든 뒤에 부른다. 이 화면의 값을 prefs 에 덮어쓴다.
 * 잘못 적은 값이 있으면 알릴 말을 돌려주고 prefs 는 건드리지 않는다. 문제없으면 null.
 */
export async function collectOutputMore(prefs) {
  if (!options || !ui.canvas) return null;
  await settle();
  const old = prefs.output ?? {};
  const canvas = parseSize(ui.canvas.value);
  if (!canvas) return "방송 화면 크기는 1920x1080 처럼 가로x세로로 적어 주세요 (가로 32~7680, 세로 32~4320).";
  let out = { width: 0, height: 0 };
  if (ui.out.value.trim()) {
    const size = parseSize(ui.out.value);
    if (!size) return "출력 크기는 1280x720 처럼 가로x세로로 적거나 비워 주세요.";
    if (size.width !== canvas.width || size.height !== canvas.height) out = size;
  }
  let fps = null;
  if (ui.fpsMode.value === "common") {
    const [, num, den] = COMMON_FPS[Number(ui.fpsCommon.value)] ?? COMMON_FPS[5];
    fps = fpsValue(num, den);
  } else if (ui.fpsMode.value === "integer") {
    fps = fpsValue(Math.round(Number(ui.fpsInt.value)), 1);
  } else {
    fps = fpsValue(Math.round(Number(ui.fpsNum.value)), Math.round(Number(ui.fpsDen.value)));
  }
  if (!fps) return "fps 값은 1 에서 240 사이여야 합니다.";
  const scales = [sizeText(ui.streamScale), sizeText(ui.recScale), sizeText(ui.ffScale)];
  if (scales.includes(null)) return "출력 크기 직접 입력 칸은 1280x720 처럼 가로x세로로 적거나 비워 주세요.";
  const ffSize = parseSize(ui.ffScale.value) ?? { width: 0, height: 0 };
  const custom = ui.recKind.value === "ffmpeg";
  if (custom && ui.ffTo.value === "url" && !ui.ffUrl.value.trim()) return "사용자 지정 출력의 보낼 주소를 적어 주세요.";

  const streamId = encoderId($("set-stream-enc"));
  const recordId = encoderId($("set-rec-enc"));
  const settings = { ...(old.encoder_settings ?? {}) };
  for (const [key, entry] of Object.entries(entries)) {
    if (entry.settings) settings[key] = entry.settings;
  }
  // 점검 화면과 세로 화면의 기본값이 쓰는 간단한 칸을 인코더 양식의 값에 맞춘다.
  const rates = { CBR: "cbr", VBR: "vbr", CQP: "cqp" };
  const stream = streamId ? settings[`stream:${streamId}`] : null;
  if (Number.isFinite(stream?.bitrate)) prefs.stream_video_kbps = Math.max(500, Math.min(51000, Math.round(stream.bitrate)));
  if (rates[stream?.rate_control]) prefs.stream_rate = rates[stream.rate_control];
  if (Number.isFinite(stream?.keyint_sec) && stream.keyint_sec >= 1 && stream.keyint_sec <= 10) prefs.stream_keyint = Math.round(stream.keyint_sec);
  const record = recordId ? settings[`record:${recordId}`] : null;
  if (Number.isFinite(record?.bitrate)) prefs.record_video_kbps = Math.max(500, Math.min(100000, Math.round(record.bitrate)));
  if (rates[record?.rate_control]) prefs.record_rate = rates[record.rate_control];
  if (Number.isFinite(record?.keyint_sec) && record.keyint_sec >= 1 && record.keyint_sec <= 10) prefs.record_keyint = Math.round(record.keyint_sec);

  let tracks = 0;
  for (const node of ui.ffTracks.querySelectorAll("input")) {
    if (node.checked) tracks |= 1 << Number(node.dataset.bit);
  }
  const container = containerOf($("set-rec-format").value);

  prefs.video = { width: canvas.width, height: canvas.height, fps: fps.fps };
  // 인코더 고르기는 새 칸에 적는다. 옛 칸은 '자동'으로 두어 새 칸이 비어 있을 때만 읽히게 한다.
  prefs.stream_encoder = "auto";
  prefs.record_encoder = "auto";
  prefs.record_format = oldFormat(container?.ext ?? prefs.record_format);
  prefs.output = {
    ...old,
    stream_encoder: streamId,
    vertical_encoder: ui.vertEnc.value,
    record_encoder: recordId,
    encoder_settings: settings,
    stream_scale: scales[0],
    stream_scale_filter: ui.streamFilter.value,
    record_scale: scales[1],
    record_scale_filter: ui.recFilter.value,
    stream_audio_encoder: ui.streamAudio.value,
    record_audio_encoder: ui.recAudio.value,
    track_kbps: ui.trackKbps.map((node) => Number(node.value) || 0),
    track_names: ui.trackNames.map((node) => node.value.trim()),
    video: {
      ...(old.video ?? {}),
      out_width: out.width,
      out_height: out.height,
      filter: ui.filter.value,
      fps_num: fps.fps_num,
      fps_den: fps.fps_den,
      format: ui.format.value,
      space: ui.space.value,
      range: ui.range.value,
      sdr_white: intOf(ui.sdr, 80, 480, 300),
      hdr_peak: intOf(ui.hdr, 400, 10000, 1000),
    },
    renderer: options.opengl ? ui.renderer.value : old.renderer ?? "d3d11",
    sample_rate: Number(ui.rate.value) || 48000,
    speakers: ui.speakers.value,
    disable_ducking: ui.ducking.checked,
    network: {
      ...(old.network ?? {}),
      dynamic_bitrate: ui.dynamic.checked,
      bind_ip: ui.bindIp.value || "default",
      ip_family: ui.ipFamily.value || "IPv4+IPv6",
      reconnect: ui.reconnect.checked,
      retry_sec: intOf(ui.retrySec, 1, 30, 2),
      max_retries: intOf(ui.maxRetries, 1, 10000, 10),
      delay_preserve: ui.preserve.checked,
      new_socket_loop: ui.socketLoop.checked,
      low_latency: ui.lowLatency.checked,
    },
    vod_track: Number(ui.vodTrack.value) || 0,
    file: {
      ...(old.file ?? {}),
      container: container?.id ?? old.file?.container ?? "",
      muxer: ui.muxer.value.trim(),
      split: ui.split.value,
      split_mb: intOf(ui.splitMb, 20, 1048576, 2048),
      split_reset: ui.splitReset.checked,
      name_format: ui.nameFormat.value.trim(),
      no_spaces: ui.noSpaces.checked,
      overwrite: ui.overwrite.checked,
      replay_prefix: ui.replayPrefix.value.trim(),
      replay_suffix: ui.replaySuffix.value.trim(),
      replay_mb: intOf(ui.replayMb, 16, 8192, 256),
    },
    ffmpeg: {
      ...(old.ffmpeg ?? {}),
      enabled: custom,
      to_file: ui.ffTo.value !== "url",
      url: ui.ffUrl.value.trim(),
      extension: ui.ffExt.value.trim() || "mp4",
      format: ui.ffFormat.value.trim(),
      muxer: ui.ffMuxer.value.trim(),
      video_encoder: ui.ffVenc.value.trim(),
      video_kbps: intOf(ui.ffVkbps, 100, 300000, 2500),
      gop: intOf(ui.ffGop, 1, 10000, 250),
      video_settings: ui.ffVset.value.trim(),
      width: ffSize.width,
      height: ffSize.height,
      audio_encoder: ui.ffAenc.value.trim(),
      audio_kbps: intOf(ui.ffAkbps, 32, 4096, 160),
      audio_settings: ui.ffAset.value.trim(),
      tracks: tracks || 1,
    },
  };
  return null;
}

// ── 녹화 단추 옆 단추들 ──────────────────────────────────────────────

let recState = null;
let recAsked = 0;
let recBusy = false;

function drawRecord() {
  const r = recState;
  ui.recPause.disabled = recBusy || !r?.can_pause;
  ui.recPause.textContent = r?.paused ? "다시 시작" : "일시 정지";
  ui.recPause.classList.toggle("is-on", !!r?.paused);
  ui.recPause.setAttribute("aria-pressed", String(!!r?.paused));
  ui.recSplit.disabled = recBusy || !r?.can_split || !!r?.paused;
  ui.recChapter.hidden = !r?.can_chapter;
  ui.recChapter.disabled = recBusy || !!r?.paused;
}

async function recordDo(cmd, args, done) {
  if (recBusy || !recState) return;
  recBusy = true;
  drawRecord();
  try {
    recState = await invoke(cmd, args);
    app.say?.(done(recState));
  } catch (e) {
    app.fail?.(e);
  } finally {
    recBusy = false;
    recAsked = performance.now();
    drawRecord();
  }
}

function buildRecordButtons() {
  const row = $("rec-more");
  if (!row) return;
  ui.recPause = el("button", {
    class: "btn", type: "button", text: "일시 정지", "aria-pressed": "false", title: "녹화를 잠깐 멈춥니다. 멈춘 동안은 파일에 적히지 않습니다.",
    onclick: () => recordDo("record_pause", { paused: !recState?.paused }, (r) => (r.paused ? "녹화를 잠깐 멈췄습니다." : "녹화를 다시 이어 갑니다.")),
  });
  ui.recSplit = el("button", {
    class: "btn", type: "button", text: "나누기", title: "지금부터 새 파일에 이어서 녹화합니다.",
    onclick: () => recordDo("record_split", {}, () => "녹화 파일을 나눴습니다. 다음 키프레임부터 새 파일에 적힙니다."),
  });
  ui.recChapter = el("button", {
    class: "btn", type: "button", text: "챕터", hidden: true, title: "지금 자리에 챕터 표시를 넣습니다 (하이브리드 MP4·MOV).",
    onclick: () => recordDo("record_chapter", { name: null }, () => "챕터 표시를 넣었습니다."),
  });
  row.append(ui.recPause, ui.recSplit, ui.recChapter);
}

/** app.js 의 render() 가 부른다. 녹화 중일 때만 단추를 보이고, 상태는 1초에 한 번 엔진에 묻는다. */
export function renderRecordMore(s) {
  const row = $("rec-more");
  if (!row || !ui.recPause) return;
  if (!s?.recording) {
    row.hidden = true;
    recState = null;
    recAsked = 0;
    return;
  }
  row.hidden = false;
  const now = performance.now();
  if (recBusy || now - recAsked < 1000) return;
  recAsked = now;
  invoke("record_state")
    .then((r) => {
      if (recBusy) return;
      recState = r;
      drawRecord();
    })
    .catch(() => {});
  if (!recState) drawRecord();
}

// ── 송출 대상의 인증과 트위치 시험 모드 ──────────────────────────────

/**
 * 송출 대상을 고치는 창에 넣을 칸. `nodes` 를 창에 넣고, 대상을 저장한 뒤 `save(targets)` 를 부른다.
 * 암호는 화면으로 돌아오지 않는다. 비워 두면 넣어 둔 암호를 그대로 쓴다.
 */
export function targetMoreFields(target, server) {
  const user = el("input", { type: "text", spellcheck: false, autocomplete: "off", placeholder: "인증이 필요한 서버만" });
  const pass = el("input", { type: "password", autocomplete: "new-password", placeholder: "암호" });
  const test = box();
  const testRow = check("트위치 대역폭 시험 모드 (서버가 받기만 하고 방송을 내보내지 않음)", test);
  const fold = el("details", { class: "fold" },
    el("summary", { text: "서버 인증 · 트위치 시험 모드" }),
    grid(field("사용자 이름", user), field("암호", pass)),
    hint("사용자 이름과 암호를 요구하는 RTMP 서버에만 넣습니다. 암호는 스트림 키처럼 이 PC 의 Windows 계정으로만 풀 수 있게 잠가서 저장합니다."),
    testRow,
  );
  const sync = () => {
    testRow.hidden = !isTwitch(server.value);
  };
  server.addEventListener("input", sync);
  sync();
  const before = new Set((state.targets ?? []).map((t) => t.id));
  let loaded = !target;
  if (target) {
    invoke("target_more_get", { id: target.id })
      .then((more) => {
        user.value = more.username;
        test.checked = more.bwtest;
        if (more.has_password) pass.placeholder = "저장된 암호를 그대로 씁니다. 바꿀 때만 입력";
        fold.open = !!more.username || more.bwtest;
        loaded = true;
      })
      .catch(() => {});
  }
  return {
    nodes: [fold],
    async save(targets) {
      const id = target?.id ?? targets.find((t) => !before.has(t.id))?.id;
      // 넣어 둔 값을 아직 읽지 못했으면 덮어쓰지 않는다.
      if (!id || !loaded) return;
      const bwtest = test.checked && isTwitch(server.value);
      if (!target && !user.value.trim() && !bwtest) return;
      await invoke("target_more_save", { id, username: user.value, password: pass.value || null, bwtest });
    },
  };
}

// ── 자동 구성 마법사 ─────────────────────────────────────────────────

function openWizard() {
  const p = state.prefs;
  if (!p) return;
  const mode = select([["stream", "송출 우선 (녹화는 그다음)"], ["record", "녹화 우선 (송출은 하지 않음)"]]);
  const bandwidth = box();
  const target = (state.targets ?? []).find((t) => t.enabled && t.has_key && /^rtmps?:\/\//i.test(t.server ?? ""));
  bandwidth.disabled = !target;
  const bandwidthRow = check("대역폭 시험도 하기 (10초 동안 실제로 보내 봅니다)", bandwidth);
  const bandwidthNote = el("p", { class: "note" });
  const sync = () => {
    const stream = mode.value === "stream";
    bandwidthRow.hidden = !stream;
    bandwidthNote.hidden = !stream;
    bandwidthNote.textContent = !target
      ? "스트림 키가 든 RTMP 송출 대상이 켜져 있지 않아 대역폭 시험은 건너뜁니다. 비트레이트는 해상도와 fps 로 어림해 권합니다."
      : isTwitch(target.server)
        ? `'${target.name}' 서버로 보냅니다. 트위치는 시험 모드로 보내므로 방송이 나가지 않습니다.`
        : `'${target.name}' 서버로 보냅니다. 이 플랫폼에는 시험 모드가 없어서, 시험하는 10초 동안 방송이 실제로 시작될 수 있습니다. 괜찮을 때만 켜세요.`;
  };
  mode.addEventListener("change", sync);
  sync();
  const body = el("div", {},
    el("p", { class: "note", text: `지금 방송 화면 크기(${p.video.width}×${p.video.height})와 ${p.video.fps}fps 를 기준으로 봅니다. 그래픽 카드 인코더가 있는지 확인하고, x264 로 3초씩 인코딩해 건너뛴 프레임을 잽니다. 버거우면 낮은 해상도와 절반 fps 후보를 차례로 시험합니다.` }),
    field("무엇을 먼저 맞출까요", mode),
    bandwidthRow,
    bandwidthNote,
    hint("송출·녹화·다시보기·가상 카메라를 모두 멈춘 상태에서 시험할 수 있습니다."),
  );
  openModal({
    title: "자동 구성 마법사",
    body,
    buttons: [
      { label: "취소" },
      {
        label: "시험 시작", key: true,
        run: () => {
          runWizard(mode.value, mode.value === "stream" && bandwidth.checked);
          return false;
        },
      },
    ],
  });
}

async function runWizard(mode, bandwidth) {
  const lines = el("div", { class: "om-steps", role: "log", "aria-live": "polite" });
  const stop = await listen("autoconfig-step", (e) => {
    lines.append(el("p", { text: String(e.payload) }));
    lines.scrollTop = lines.scrollHeight;
  });
  openModal({
    title: "자동 구성 · 시험 중",
    body: el("div", {}, el("p", { class: "note", text: "시험하는 동안 송출이나 녹화를 시작하지 마세요. 길어도 30초쯤 걸립니다." }), lines),
  });
  try {
    const report = await invoke("autoconfig_run", { mode, bandwidth });
    showPlan(report);
  } catch (e) {
    openModal({ title: "자동 구성", body: el("p", { class: "msg is-error", text: String(e) }), buttons: [{ label: "닫기" }] });
  } finally {
    stop();
  }
}

function showPlan(report) {
  const plan = report.plan;
  const record = plan.mode === "record";
  const error = el("p", { class: "msg is-error" });
  const rows = [
    [record ? "녹화 인코더" : "송출 인코더", plan.encoder_name],
    record ? ["녹화 품질", `품질 고정 (CQP·CRF ${plan.quality})`] : ["영상 비트레이트", `${plan.video_kbps.toLocaleString()} kbps (고정 비트레이트)`],
  ];
  if (!record) {
    rows.push(["출력 크기", `${plan.width}×${plan.height}`], ["초당 장수", `${plan.fps}fps`]);
    rows.push(["올리기 속도", report.bandwidth_kbps ? `약 ${report.bandwidth_kbps.toLocaleString()} kbps` : "시험하지 않음"]);
  }
  const body = el("div", {},
    el("p", { class: "note", text: "권장 설정입니다. '적용'을 누르면 지금 프로필에 넣습니다. 방송 화면(캔버스) 크기와 다른 설정은 바꾸지 않습니다." }),
    el("div", { class: "om-plan" }, rows.map(([name, value]) => el("div", {}, el("span", { text: name }), el("b", { text: value })))),
    el("details", { class: "fold" }, el("summary", { text: "시험한 내용" }), el("div", { class: "om-steps" }, report.steps.map((text) => el("p", { text })))),
    error,
  );
  openModal({
    title: "자동 구성 · 권장 설정",
    body,
    buttons: [
      { label: "닫기" },
      {
        label: "적용", key: true,
        run: async () => {
          try {
            const saved = await invoke("autoconfig_apply", { plan });
            state.prefs = saved.prefs;
            app.apply?.(saved.snap);
            app.prefsChanged?.();
            await refresh();
            say("자동 구성의 권장 설정을 적용했습니다.", false);
          } catch (e) {
            error.textContent = String(e);
            return false;
          }
        },
      },
    ],
  });
}

// ── 연결 ─────────────────────────────────────────────────────────────

/** `refill` 은 설정 화면을 다시 읽어 채우는 함수(settings.js 의 openSettings)다. */
export function initOutputMore(refill) {
  if (refill) refresh = refill;
  buildVideo();
  buildAudio();
  buildStream();
  buildNetwork();
  buildFfmpeg();
  buildRecord();
  buildAuto();
}

/** 방송 화면의 녹화 단추 옆 단추들. app.js 가 시작할 때 한 번 부른다. */
export function initRecordMore() {
  buildRecordButtons();
}
