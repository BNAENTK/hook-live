// 설정 파일의 `studio` 칸: 믹서 모양, 미터, 듣기 장치, 스튜디오 모드 옵션, 프로젝터·멀티뷰 옵션,
// 가상 카메라로 내보낼 것. 설정 화면의 "저장"과 따로, 고를 때마다 바로 적는다.
import { invoke } from "./api.js";
import { app } from "./shared.js";

/** 읽어 둔 값. 아직 못 읽었으면 `prefs` 가 null 이다. */
export const studio = { prefs: null };

const watchers = [];

/** 값이 바뀔 때마다 불린다(처음 읽었을 때도). */
export function onStudioPrefs(fn) {
  watchers.push(fn);
  if (studio.prefs) fn(studio.prefs);
}

function tell() {
  for (const fn of watchers) fn(studio.prefs);
}

export async function loadStudioPrefs() {
  try {
    studio.prefs = await invoke("studio_prefs_get");
    tell();
  } catch (e) {
    app.fail?.(e);
  }
  return studio.prefs;
}

/** `change(prefs)` 로 고친 값을 엔진에 먹이고 저장한다. 엔진이 거절하면 그대로 두고 false. */
export async function saveStudioPrefs(change) {
  const now = studio.prefs ?? (await loadStudioPrefs());
  if (!now) return false;
  const next = structuredClone(now);
  change(next);
  try {
    const snap = await invoke("studio_prefs_set", { prefs: next });
    studio.prefs = next;
    tell();
    app.apply(snap);
    return true;
  } catch (e) {
    app.fail(e);
    return false;
  }
}
