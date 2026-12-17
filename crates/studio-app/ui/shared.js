// 여러 화면 모듈이 함께 쓰는 상태와 도우미.
// `app` 의 함수들은 app.js 가 시작할 때 채운다(모듈끼리 서로 불러오다 꼬이지 않게).
import { invoke } from "./api.js";

export const state = {
  snap: null,
  targets: [],
  prefs: null,
  page: "live",
  drawer: null, // { uuid, tab, form, filter }
  starting: false,
  recordingBusy: false,
  outputBusy: false,
  dual: localStorage.getItem("dual") !== "off",
  yukke: false,
};

/**
 * app.js 가 채우는 도우미.
 * call(cmd, args)  Snapshot 을 돌려주는 명령을 부르고 화면을 다시 그린다. 성공하면 true.
 * apply(snap)      받은 Snapshot 으로 화면을 다시 그린다.
 * say / fail       방송 화면의 알림 줄.
 * reselect()       고른 항목의 네모를 엔진에서 다시 읽는다.
 * afterSelection() 장면이 바뀐 뒤 고른 것을 푼다.
 * resetSelection() 고른 것을 풀고 소스 설정 칸을 닫는다.
 * showPage(name)   왼쪽 메뉴의 화면으로 간다.
 * openDrawer(uuid, tab) / addSource(kind, name, settings) / renderTargets() / render()
 * toggleRecord(force) / prefsChanged()
 */
export const app = {};

let kinds = null;
/** 장면 전환 효과 목록. 한 번만 읽는다. */
export async function transitionKinds() {
  kinds ??= await invoke("transition_kinds");
  return kinds;
}

/** 경로에서 파일 이름만. */
export function baseName(path) {
  return String(path).replace(/^.*[\\/]/, "");
}

/** 경로에서 폴더만. */
export function dirName(path) {
  return String(path).replace(/[\\/][^\\/]*$/, "");
}

/** ms 를 "1:23" 꼴로. */
export function mmss(ms) {
  const total = Math.max(0, Math.floor((Number(ms) || 0) / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor(total / 60) % 60;
  const s = String(total % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}
