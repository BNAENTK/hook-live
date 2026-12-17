// 자동 업데이트. 켤 때와 30분마다 새 판이 있는지 보고, 있으면 묻는다.
// 저절로 받거나 다시 켜지 않는다. 방송 중일 수 있어서 사람이 누를 때만 한다.
// "나중에"를 누른 판은 이번 실행 동안 다시 묻지 않는다(더 새 판이 나오면 다시 묻는다).
import { el, invoke, listen } from "./api.js";
import { closeModal, isModalOpen, openModal } from "./dialogs.js";
import { app, state } from "./shared.js";

const AGAIN_MS = 30 * 60 * 1000;

let now = { status: "idle", version: "", percent: 0, error: "" };
/** 업데이트 팝업의 본문. 팝업이 떠 있는 동안만 있다. */
let box = null;
/** 이 팝업에서 받기를 눌렀다. 받는 중·다 받음·실패를 이어서 보여 준다. */
let started = false;
/** 설치 단추를 눌렀을 때 돌아온 오류(방송 중이라 못 한다 등). */
let installError = "";
const later = new Set();

const laterKey = (s) => (s.status === "downloaded" ? `downloaded:${s.version}` : s.version);
const onAir = () => !!(state.snap?.streaming || state.snap?.recording);

function draw() {
  if (!box) return;
  const s = now;
  const version = el("b", { text: s.version });
  const row = el("div", { class: "row upd-actions" });
  const button = (label, run, key = false) =>
    row.append(el("button", { class: `btn${key ? " btn-key" : ""}`, type: "button", text: label, onclick: run }));
  const lines = [];

  if (s.status === "available") {
    lines.push(el("p", {}, "HooK Live ", version, " 판이 나왔습니다. 지금 쓰는 판은 ", el("b", { text: s.current }), " 입니다."));
    lines.push(el("p", { class: "hint", text: "받는 동안 방송은 그대로 됩니다. 다 받은 뒤에 다시 시작할지 묻습니다." }));
    button("나중에", closeModal);
    button("지금 업데이트", download, true);
  } else if (s.status === "checking" || s.status === "downloading") {
    lines.push(el("p", { text: `가장 새 판을 받는 중… ${s.status === "downloading" ? `${s.percent}%` : ""}` }));
    lines.push(el("div", { class: "upd-bar", role: "progressbar", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(s.percent) },
      el("i", { style: `width:${s.percent}%` })));
    lines.push(el("p", { class: "hint", text: "이 창을 닫아도 계속 받습니다." }));
    button("닫기", closeModal);
  } else if (s.status === "downloaded") {
    lines.push(el("p", {}, "HooK Live ", version, " 판을 다 받았습니다. 다시 시작하면 설치됩니다."));
    lines.push(el("p", { class: "hint", text: "방송·녹화 중이면 나중에 눌러도 됩니다. 그대로 두면 프로그램을 끌 때 설치됩니다." }));
    if (installError) lines.push(el("p", { class: "msg is-error", text: installError }));
    button("나중에", closeModal);
    button("다시 시작해서 설치", install, true);
  } else if (s.status === "not-available") {
    lines.push(el("p", { text: "이미 가장 새 판을 쓰고 있습니다." }));
    button("닫기", closeModal);
  } else {
    lines.push(el("p", { class: "msg is-error", text: s.error || "업데이트하지 못했습니다." }));
    lines.push(el("p", { class: "hint", text: "설치 파일을 직접 받아 실행해도 됩니다. 설정과 장면은 그대로입니다." }));
    button("닫기", closeModal);
    button("설치 파일 직접 받기", () => invoke("open_url", { url: s.manual }).catch(app.fail), true);
  }
  box.replaceChildren(...lines, row);
  // 초점은 늘 첫 단추(나중에·닫기)에 둔다. Enter 를 잘못 눌러 프로그램이 다시 켜지는 일이 없게 한다.
  row.querySelector(".btn")?.focus();
}

async function download() {
  started = true;
  now = { ...now, status: "checking" };
  draw();
  try {
    await invoke("update_download");
  } catch (e) {
    now = { ...now, status: "error", error: String(e) };
    draw();
  }
}

async function install() {
  installError = "";
  try {
    await invoke("update_install");
  } catch (e) {
    installError = String(e);
    draw();
  }
}

/** 업데이트 팝업을 연다. 설정 화면의 "업데이트" 단추도 이것을 부른다. */
export function openUpdate() {
  installError = "";
  box = el("div", { class: "upd" });
  openModal({
    title: "업데이트",
    body: box,
    onClose: () => {
      if (now.status === "available" || now.status === "downloaded") later.add(laterKey(now));
      box = null;
      started = false;
    },
  });
  draw();
}

/** 새 판이 있다고 알린다. 다른 팝업이 떠 있거나 방송 중이면 방송 화면의 알림 줄에만 적는다. */
function offer() {
  if (isModalOpen() || onAir()) {
    later.add(laterKey(now));
    const text = now.status === "downloaded"
      ? `새 판 ${now.version} 을(를) 다 받았습니다.`
      : `새 판 ${now.version} 이(가) 나왔습니다.`;
    app.say(text, false, { label: "업데이트", run: openUpdate });
  } else {
    openUpdate();
  }
}

function take(s) {
  if (!s) return;
  now = s;
  if (box) {
    // 이 팝업에서 시작하지 않은 확인(30분마다 도는 것)으로는 내용을 바꾸지 않는다.
    if (started || s.status === "available" || s.status === "downloaded") draw();
    return;
  }
  if ((s.status === "available" || s.status === "downloaded") && !later.has(laterKey(s))) offer();
}

async function quietCheck() {
  // 실행 인자 --disable-updater 로 켰으면 저절로 확인하지 않는다(설정의 "새 버전 확인" 단추는 된다).
  if (state.launch?.disable_updater) return;
  if (!state.prefs?.auto_update || !now.installed) return;
  if (!["idle", "not-available", "error", "available"].includes(now.status)) return;
  try {
    await invoke("update_check");
  } catch {
    // 조용히 확인하는 것이라 실패는 알리지 않는다.
  }
}

/** 설정 화면의 "새 버전 확인". 결과를 돌려준다. */
export async function checkNow() {
  const found = await invoke("update_check");
  later.delete(found.version);
  return found;
}

export async function initUpdate() {
  listen("update-status", (e) => take(e.payload));
  try {
    take(await invoke("update_state"));
  } catch {
    return;
  }
  setTimeout(quietCheck, 5000);
  setInterval(quietCheck, AGAIN_MS);
}
