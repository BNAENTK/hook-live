// 설정 화면과 팝업에 들어가는 `studio` 칸의 선택들: 듣기 장치, 미터, 스튜디오 모드 옵션,
// 멀티뷰·프로젝터 옵션, 가상 카메라로 내보낼 것. 고르는 대로 바로 저장한다("설정 저장"과 상관없다).
import { $, el, invoke } from "./api.js";
import { choose, openModal } from "./dialogs.js";
import { meterFields } from "./mixer.js";
import { app, state } from "./shared.js";
import { loadStudioPrefs, saveStudioPrefs, studio } from "./studio-prefs.js";
import { studioOptionFields } from "./transitions.js";

/** 바로 저장하는 선택 칸 하나. 엔진이 거절하면 되돌린다. */
function box(checked, text, change, hint = "") {
  const input = el("input", {
    type: "checkbox", checked: !!checked,
    onchange: async (e) => {
      if (!(await saveStudioPrefs((x) => change(x, e.target.checked)))) e.target.checked = !e.target.checked;
    },
  });
  return el("label", { class: "check" }, input, el("span", {}, text, hint ? el("small", { class: "hint", text: ` ${hint}` }) : null));
}

// ── 듣기 장치 ────────────────────────────────────────────────────────

async function monitoringField() {
  const select = el("select", {
    onchange: async (e) => {
      const wanted = e.target.value;
      if (!(await saveStudioPrefs((x) => {
        x.monitoring_device = wanted;
      }))) e.target.value = studio.prefs?.monitoring_device ?? "";
    },
  }, el("option", { value: "", text: "기본 장치" }));
  try {
    const { devices } = await invoke("monitoring_devices");
    select.append(...devices.filter((d) => d.id && d.id !== "default").map((d) => el("option", { value: d.id, text: d.name })));
  } catch (e) {
    app.fail(e);
  }
  const saved = studio.prefs?.monitoring_device ?? "";
  // 적어 둔 장치가 지금 꽂혀 있지 않아도 고른 것은 보이게 한다.
  if (saved && ![...select.options].some((o) => o.value === saved)) {
    select.append(el("option", { value: saved, text: "연결되지 않은 장치" }));
  }
  select.value = saved;
  return el("label", { class: "field" },
    el("span", { text: "듣기(모니터링) 장치" }),
    select,
    el("small", { class: "hint", text: "소스의 '듣기'를 켰을 때 그 소리가 나오는 스피커·헤드폰입니다." }),
  );
}

// ── 멀티뷰 · 프로젝터 ────────────────────────────────────────────────

const LAYOUTS = [
  ["top8", "가로, 위 (장면 8개)"],
  ["bottom8", "가로, 아래 (장면 8개)"],
  ["left8", "세로, 왼쪽 (장면 8개)"],
  ["right8", "세로, 오른쪽 (장면 8개)"],
  ["top18", "가로, 위 (장면 18개)"],
  ["top24", "가로, 위 (장면 24개)"],
  ["scenes4", "장면만 (4개)"],
  ["scenes9", "장면만 (9개)"],
  ["scenes16", "장면만 (16개)"],
  ["scenes25", "장면만 (25개)"],
];

export function multiviewFields() {
  const p = studio.prefs?.projector ?? {};
  const layout = el("select", {
    onchange: (e) => saveStudioPrefs((x) => {
      x.projector.multiview_layout = e.target.value;
    }),
  }, LAYOUTS.map(([value, text]) => el("option", { value, text })));
  layout.value = p.multiview_layout ?? "top8";
  return [
    el("label", { class: "field" }, el("span", { text: "멀티뷰 배치" }), layout),
    box(p.multiview_labels, "멀티뷰에 장면 이름 보이기", (x, on) => {
      x.projector.multiview_labels = on;
    }),
    box(p.multiview_safe_areas, "멀티뷰에 안전 영역 그리기 (EBU R 95)", (x, on) => {
      x.projector.multiview_safe_areas = on;
    }),
    box(p.multiview_click, "멀티뷰에서 장면을 눌러 바꾸기", (x, on) => {
      x.projector.multiview_click = on;
    }),
  ];
}

export function projectorFields() {
  const all = studio.prefs ?? {};
  const p = all.projector ?? {};
  return [
    box(p.hide_cursor, "프로젝터 위에서 커서 숨기기", (x, on) => {
      x.projector.hide_cursor = on;
    }),
    box(p.always_on_top, "프로젝터를 항상 다른 창 위에", (x, on) => {
      x.projector.always_on_top = on;
    }, "프로젝터 창을 오른쪽 단추로 눌러 창마다 바꿀 수도 있습니다."),
    box(p.limit_one_fullscreen, "전체 화면 프로젝터는 모니터마다 하나로 제한", (x, on) => {
      x.projector.limit_one_fullscreen = on;
    }),
    box(all.save_projectors, "끝낼 때 열려 있던 프로젝터를 적어 두고 다음에 되살리기", (x, on) => {
      x.save_projectors = on;
    }),
  ];
}

/** 프로젝터를 띄울 곳을 고른다. 창이면 `{ monitor: null }`, 취소하면 null. */
export async function pickProjectorPlace(title) {
  let screens = [];
  try {
    screens = await invoke("monitors");
  } catch (e) {
    app.fail(e);
    return null;
  }
  const picked = await choose(title, [
    { id: "window", name: "창으로 띄우기" },
    ...screens.map((m) => ({
      id: `m${m.index}`, index: m.index,
      name: `전체 화면 · ${m.name || `모니터 ${m.index + 1}`}`,
      hint: `${m.width}×${m.height}${m.primary ? " · 주 모니터" : ""}`,
    })),
  ], "전체 화면 프로젝터는 Esc 를 누르거나 오른쪽 단추 차림표에서 닫습니다.");
  if (!picked) return null;
  return { monitor: picked.id === "window" ? null : picked.index };
}

// ── 가상 카메라 ──────────────────────────────────────────────────────

const CAMERA_KINDS = [
  ["program", "출력 화면 (시청자가 보는 화면)"],
  ["preview", "미리보기 (지금 편집하는 장면)"],
  ["scene", "장면 하나"],
  ["source", "소스 하나"],
];

export function cameraLabel() {
  const c = studio.prefs?.camera ?? {};
  if (c.kind === "preview") return "미리보기";
  if (c.kind === "scene") return `장면 '${c.name}'`;
  if (c.kind === "source") return `소스 '${c.name}'`;
  return "출력 화면";
}

export async function cameraFields() {
  const now = studio.prefs?.camera ?? {};
  let sources = [];
  try {
    sources = await invoke("existing_sources");
  } catch {
    // 목록을 못 읽어도 나머지는 고를 수 있다.
  }
  const error = el("p", { class: "msg is-error" });
  const kind = el("select", {}, CAMERA_KINDS.map(([value, text]) => el("option", { value, text })));
  kind.value = CAMERA_KINDS.some(([value]) => value === now.kind) ? now.kind : "program";
  const scene = el("select", { "aria-label": "장면" }, (state.snap?.scenes ?? []).map((name) => el("option", { value: name, text: name })));
  const source = el("select", { "aria-label": "소스" }, sources.map((x) => el("option", { value: x.name, text: x.name })));
  if (now.kind === "scene" && now.name) scene.value = now.name;
  if (now.kind === "source" && now.name) source.value = now.name;
  const sceneField = el("label", { class: "field" }, el("span", { text: "내보낼 장면" }), scene);
  const sourceField = el("label", { class: "field" }, el("span", { text: "내보낼 소스" }), source);
  const send = async () => {
    sceneField.hidden = kind.value !== "scene";
    sourceField.hidden = kind.value !== "source";
    const name = kind.value === "scene" ? scene.value : kind.value === "source" ? source.value : "";
    if ((kind.value === "scene" || kind.value === "source") && !name) {
      error.textContent = kind.value === "scene" ? "장면이 없습니다." : "고를 소스가 없습니다.";
      return;
    }
    error.textContent = "";
    await saveStudioPrefs((x) => {
      x.camera = { kind: kind.value, name };
    });
  };
  for (const node of [kind, scene, source]) node.addEventListener("change", send);
  sceneField.hidden = kind.value !== "scene";
  sourceField.hidden = kind.value !== "source";
  return [
    el("label", { class: "field" }, el("span", { text: "가상 카메라로 내보낼 것" }), kind),
    sceneField,
    sourceField,
    el("p", { class: "hint", text: "가상 카메라가 켜져 있는 중에 바꿔도 바로 바뀝니다. 소리는 나가지 않습니다." }),
    error,
  ];
}

export async function openCameraOutput() {
  if (!studio.prefs) await loadStudioPrefs();
  openModal({
    title: "가상 카메라 출력",
    body: el("div", {}, ...(await cameraFields())),
    buttons: [{ label: "닫기", key: true }],
  });
}

// ── 설정 화면 ────────────────────────────────────────────────────────

let drawing = 0;

/** 설정 화면을 열 때 부른다. index.html 의 빈 칸(`studio-*-slot`)을 채운다. */
export async function drawStudioSettings() {
  const turn = ++drawing;
  await loadStudioPrefs();
  if (!studio.prefs) return;
  const [monitoring, camera] = await Promise.all([monitoringField(), cameraFields()]);
  // 그리는 사이에 화면을 다시 열었으면 나중 것이 채운다.
  if (turn !== drawing) return;
  $("studio-audio-slot")?.replaceChildren(monitoring, ...meterFields());
  $("studio-mode-slot")?.replaceChildren(...studioOptionFields());
  $("studio-projector-slot")?.replaceChildren(...projectorFields(), el("div", { class: "sep" }), ...multiviewFields());
  $("studio-camera-slot")?.replaceChildren(...camera);
}
