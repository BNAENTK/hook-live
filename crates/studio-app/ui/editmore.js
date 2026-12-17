// 고른 소스와 장면에 쓰는 나머지 편집 명령들.
// 여기 있는 것: OBS 와 같은 소스 차림표(소스 목록·미리보기의 오른쪽 단추), 이미 있는 소스 넣기,
// 장면 필터, 소스 설정 칸의 덧붙임(기본값으로, 디인터레이스, 필터 이름·복사), 변형 창의 덧붙임.
// 차림표는 운영체제의 차림표로 띄운다(menu.js). 웹 화면 안에 그리면 미리보기 창 뒤로 가려진다.
import { $, el, invoke } from "./api.js";
import { ask, choose, closeModal, confirmBox, isModalOpen, openModal } from "./dialogs.js";
import { createPropsForm } from "./forms.js";
import { app, baseName, dirName, state, transitionKinds } from "./shared.js";
import { BLENDS, COLOR_NAMES, COLOR_PRESETS, markColor } from "./editmath.js";
import { findItem, redrawScenes, removeItems, renameScene, renameSelected, selection } from "./lists.js";
import { onStudioPrefs, saveStudioPrefs, studio } from "./studio-prefs.js";
import { checkMissing } from "./missing.js";
import { popup } from "./menu.js";
import { addSceneSource, arrange, copyTransform, openTransform, reorder, screenshot } from "./editing.js";
import { editPrefs, saveEditPrefs, viewActual, viewFit, viewOutput, viewState, viewZoomIn, viewZoomOut } from "./view.js";

/** Snapshot 을 돌려주는 명령을 부르고 고른 것의 네모를 다시 읽는다. */
async function run(cmd, args = {}) {
  if (!(await app.call(cmd, args))) return false;
  await app.reselect();
  return true;
}

function pickedItems() {
  return selection().map((key) => ({ key, ...(findItem(key) ?? {}) })).filter((x) => x.item);
}

// ── 장면도 소스처럼 필터를 건다 ──────────────────────────────────────

// 장면의 uuid → 이름. 소스 설정 칸이 장면을 열었을 때 제목을 찾는 데 쓴다.
const sceneNames = new Map();

/** app.js 의 findSource 가 장면·묶음 밖에서 못 찾았을 때 묻는다. */
export function sceneSource(uuid) {
  return sceneNames.has(uuid) ? { uuid, name: sceneNames.get(uuid) } : null;
}

async function sceneUuid(idx) {
  const uuid = await invoke("scene_uuid", { idx });
  sceneNames.set(uuid, `장면: ${state.snap.scenes[idx]}`);
  return uuid;
}

/** 장면에 건 필터를 소스 설정 칸에 연다. */
export async function openSceneFilters(idx = state.snap.current) {
  try {
    app.openDrawer(await sceneUuid(idx), "filters");
  } catch (e) {
    app.fail(e);
  }
}

/** 장면을 지운다(장면 차림표의 "삭제", 장면 목록의 Del). */
export async function removeScene(idx) {
  const name = state.snap?.scenes[idx];
  if (name == null) return;
  if (await confirmBox("장면 삭제", `'${name}' 장면을 지웁니다. 이 장면에만 있던 소스도 함께 사라집니다.`, "삭제")) {
    if (await app.call("scene_remove", { idx })) app.afterSelection();
  }
}

/** OBS 처럼 이름을 물어 장면을 복제한다. 처음 넣어 둔 이름은 "<장면> 2"(쓰는 이름은 건너뛴다). */
async function duplicateScene(idx) {
  const s = state.snap;
  const base = s.scenes[idx];
  let n = 2;
  while (s.scenes.includes(`${base} ${n}`)) n++;
  let suggest = `${base} ${n}`;
  for (;;) {
    const name = await ask("장면 복제", "새 장면 이름", suggest);
    if (!name) return;
    try {
      app.apply(await invoke("scene_duplicate", { idx, name }));
      app.afterSelection();
      return;
    } catch (e) {
      // 이미 쓰는 이름이면 알리고 다시 묻는다(OBS 와 같다).
      app.fail(e);
      suggest = name;
    }
  }
}

/** 장면 목록의 격자 모드와 목록 모드를 바꾼다. */
async function toggleSceneGrid() {
  await saveStudioPrefs((p) => {
    p.scenes_grid = !p.scenes_grid;
  });
  redrawScenes();
}

/**
 * OBS 32.1 의 장면 차림표(on_scenes_customContextMenuRequested)와 같은 구성.
 * `idx` 가 null 이면 목록의 빈 곳을 누른 것이다. 오른쪽 단추는 지금 장면을 바꾸지 않는다.
 */
export async function openSceneMenu(idx) {
  const s = state.snap;
  if (!s) return;
  const grid = { label: studio.prefs?.scenes_grid ? "목록 모드" : "격자 모드", run: toggleSceneGrid };
  const lines = [{ label: "장면 추가…", run: () => $("scene-add").click() }];
  if (idx != null && s.scenes[idx] != null) {
    let uuid;
    let filters;
    let screens;
    let override;
    let inMultiview;
    try {
      uuid = await sceneUuid(idx);
      [filters, screens, override, inMultiview] = await Promise.all([
        invoke("filters", { uuid }).catch(() => []),
        invoke("monitors").catch(() => []),
        invoke("scene_transition_get", { idx }).catch(() => null),
        invoke("scene_multiview", { idx }).catch(() => true),
      ]);
    } catch (e) {
      return app.fail(e);
    }
    const last = s.scenes.length - 1;
    const move = (to) => () => (to === idx || to < 0 || to > last ? undefined : run("scene_move_to", { from: idx, to }));
    const transitions = s.studio?.transitions ?? [];
    const ms = override?.ms || s.transition?.ms || 300;
    const setOverride = (kind, time = ms) => () => run("scene_transition_set", { idx, kind, ms: time });
    lines.push(
      "-",
      { label: "복제…", run: () => duplicateScene(idx) },
      { label: "필터 복사", disabled: !filters?.length, run: () => copyFilters(uuid) },
      { label: "필터 붙여넣기", disabled: !s.edit?.filter_clip, run: () => pasteFilters([uuid]) },
      "-",
      { label: "이름 바꾸기…", hint: "F2", run: () => renameScene(idx) },
      { label: "삭제", hint: "Del", run: () => removeScene(idx) },
      "-",
      {
        label: "순서",
        items: [
          { label: "위로", run: move(idx - 1) },
          { label: "아래로", run: move(idx + 1) },
          "-",
          { label: "맨 위로", run: move(0) },
          { label: "맨 아래로", run: move(last) },
        ],
      },
      "-",
      {
        label: "장면 프로젝터 열기",
        items: projectorItems(screens, (monitor) => app.call("projector_open", { kind: "scene", monitor, scene: idx })),
      },
      "-",
      { label: "장면 스크린샷 저장", run: () => shotSource(uuid) },
      "-",
      { label: "필터", run: () => openSceneFilters(idx) },
      "-",
      {
        label: "전환 재정의",
        items: [
          { label: "없음", checked: !override, run: setOverride(null) },
          ...transitions.map((t) => ({ label: t.name, checked: override?.name === t.name, run: setOverride(t.name) })),
          "-",
          {
            // 이 앱은 길이를 재정의한 전환과 함께 적는다. 전환을 고르지 않았으면 적을 곳이 없어 흐리게 둔다.
            label: "길이", hint: `${ms} ms`, disabled: !override,
            run: async () => {
              const text = await ask("전환 길이", "길이 (50 ~ 20000 ms)", String(ms));
              const value = Math.round(Number(text));
              if (text && value >= 50) await setOverride(override?.name ?? null, Math.min(20000, value))();
            },
          },
        ],
      },
      { label: "멀티뷰에 표시", checked: inMultiview, run: () => app.call("scene_multiview_set", { idx, on: !inMultiview }) },
    );
  }
  lines.push("-", grid);
  try {
    await popup(lines);
  } catch (e) {
    app.fail(e);
  }
}

// ── 필터 복사·붙여넣기 ───────────────────────────────────────────────

export async function copyFilters(uuid, filter = null) {
  if (await app.call("filters_copy", { uuid, filter })) {
    app.say(filter ? "필터 하나를 복사했습니다. 다른 소스나 장면의 필터 칸에서 붙여 넣습니다." : "필터를 모두 복사했습니다. 다른 소스나 장면에 붙여 넣습니다.");
  }
}

export async function pasteFilters(uuids) {
  try {
    let count = 0;
    for (const uuid of uuids) count += await invoke("filters_paste", { uuid });
    app.apply(await invoke("snapshot"));
    app.say(count ? `필터 ${count}개를 붙여 넣었습니다.` : "이 소스에 걸 수 있는 필터가 없었습니다.", !count);
    if (state.drawer?.tab === "filters") app.openDrawer(state.drawer.uuid, "filters");
  } catch (e) {
    app.fail(e);
  }
}

// ── 이미 있는 소스 넣기 ──────────────────────────────────────────────

/** 다른 장면에서 만들어 둔 소스를 이 장면에도 놓는다(같은 소스를 함께 쓴다). */
export async function addExisting() {
  let list;
  try {
    list = await invoke("existing_sources");
  } catch (e) {
    return app.fail(e);
  }
  if (!list.length) return app.say("아직 만들어 둔 소스가 없습니다.", true);
  const picked = await choose("이미 있는 소스 넣기",
    list.map((x) => ({ id: x.uuid, name: x.name, hint: `${x.kind}${x.here ? " · 이 장면에 이미 있음" : ""}` })),
    "고른 소스를 이 장면에도 놓습니다. 설정과 필터는 모든 장면이 함께 씁니다.");
  if (picked) run("existing_add", { uuid: picked.id });
}

// ── 색 표시 ──────────────────────────────────────────────────────────

function colorDialog(ids, first) {
  const now = markColor(first?.color_preset ?? 0, first?.color ?? "");
  const custom = el("input", { type: "color", value: /^#[0-9a-f]{6}$/i.test(now) ? now : "#55aaff", title: "직접 고른 색", "aria-label": "직접 고른 색" });
  const set = (preset, color = null) => run("items_color", { ids, preset, color });
  const swatches = COLOR_PRESETS.map((hex, i) =>
    el("button", {
      class: "swatch", type: "button", title: `색 ${i + 1}`, "aria-label": `색 ${i + 1}`,
      "aria-pressed": String(first?.color_preset === i + 2),
      onclick: () => { set(i + 2); closeModal(); },
    }));
  swatches.forEach((node, i) => node.style.setProperty("--mark", COLOR_PRESETS[i]));
  openModal({
    title: "색 표시",
    body: el("div", {},
      el("p", { class: "note", text: "소스 목록에서 줄을 알아보기 쉽게 색을 붙입니다. 방송 화면에는 나오지 않습니다." }),
      el("div", { class: "swatches" }, swatches),
      el("label", { class: "field" }, el("span", { text: "직접 고르기" }), custom),
    ),
    buttons: [
      { label: "색 지우기", run: () => void set(0) },
      // OBS 는 직접 고른 색을 #aarrggbb 로 적는다.
      { label: "이 색으로", key: true, run: () => void set(1, `#ff${custom.value.slice(1)}`) },
    ],
  });
}

// ── 소스 하나만 스크린샷 ─────────────────────────────────────────────

export async function shotSource(uuid) {
  try {
    const path = await invoke("source_screenshot", { uuid });
    app.say(`소스 스크린샷 저장 · ${baseName(path)}`, false, {
      label: "폴더 열기",
      run: () => invoke("open_folder", { path: dirName(path) }).catch(app.fail),
    });
  } catch (e) {
    app.fail(e);
  }
}

// ── 소스 차림표 (OBS 32.1 의 CreateSourcePopupMenu 와 같은 순서) ─────

/** 보이기·숨기기 효과의 복사본: { kind, ms, settings }. 나타날 때·사라질 때 어느 쪽에나 붙여 넣는다. */
let transitionClip = null;

/** 설정 항목에서 값만 모은다(묶음 안의 항목까지). 효과를 복사할 때 쓴다. */
function propValues(props, out = {}) {
  for (const p of props ?? []) {
    if (p.children?.length) propValues(p.children, out);
    if (p.name && !["button", "info", "group"].includes(p.kind)) out[p.name] = p.value;
  }
  return out;
}

async function refresh() {
  app.apply(await invoke("snapshot"));
  await app.reselect();
}

/** 모니터마다 한 줄, 나눔줄, "새 창". 고르면 `open(모니터 번호, 창이면 null)`. */
function projectorItems(screens, open) {
  return [
    ...screens.map((m) => ({
      // 엔진이 주는 이름에 이미 크기와 주 모니터 표시가 들어 있다.
      label: m.name || `모니터 ${m.index + 1}: ${m.width}×${m.height}`,
      run: () => open(m.index),
    })),
    "-",
    { label: "새 창", run: () => open(null) },
  ];
}

/** 묶음을 만들고 OBS 처럼 바로 이름을 고치게 한다. `ids` 가 비어 있으면 빈 묶음. */
async function newGroup(ids) {
  if (!(await app.call("item_group", { ids, name: "묶음" }))) return;
  await app.reselect();
  renameSelected();
}

/**
 * OBS 의 소스 차림표를 마우스 자리에 띄운다.
 * `preview` 면 미리보기에서 연 것이다. OBS 처럼 누른 자리의 소스를 새로 고르지 않고, 고른 것을 기준으로 한다.
 * 아니면 소스 목록에서 연 것이고 `row` 는 누른 줄(빈 곳이면 null)이다. 그 줄은 이미 골라 두었다(lists.js).
 */
export async function openSourceMenu({ preview = false, row = null } = {}) {
  const s = state.snap;
  if (!s) return;
  const key = preview ? (selection().length ? s.selected : null) : row;
  const it = key ? (findItem(key)?.item ?? null) : null;
  const picked = pickedItems();
  const ids = picked.map((x) => x.key);
  const one = picked.length === 1;
  let kinds;
  let screens;
  let view;
  let t = null;
  let caps = null;
  let deint = null;
  let effects = [];
  let trProps = [null, null];
  try {
    [kinds, screens, view, t, caps, deint, effects] = await Promise.all([
      invoke("source_kinds"),
      invoke("monitors").catch(() => []),
      preview ? invoke("view_info").catch(() => null) : null,
      it ? invoke("item_transform", { id: key }) : null,
      it ? invoke("source_caps", { uuid: it.uuid }) : null,
      it ? invoke("source_deinterlace", { uuid: it.uuid }).catch(() => ({ available: false })) : null,
      it ? transitionKinds() : [],
    ]);
    if (t) {
      trProps = await Promise.all([true, false].map((show) =>
        (show ? t.show_kind : t.hide_kind) ? invoke("item_transition_props", { id: key, show }).catch(() => null) : null));
    }
  } catch (e) {
    return app.fail(e);
  }
  const video = !!it?.video;
  const audio = !!it?.audio;
  const edit = s.edit ?? {};
  const setT = (patch) => async () => {
    await invoke("item_transform_set", { id: key, patch });
    await refresh();
  };

  // 소스 추가: 종류를 이름 차례로(장면도 그 사이에), 나눔줄, 묶음.
  const addMenu = {
    label: "소스 추가",
    items: [
      ...[
        ...kinds.map((k) => ({ label: k.name, run: async () => {
          const uuid = await app.addSource(k.id);
          if (uuid) app.openDrawer(uuid);
        } })),
        { label: "장면", run: addSceneSource },
      ].sort((a, b) => a.label.localeCompare(b.label, "ko")),
      "-",
      { label: "묶음", run: () => newGroup([]) },
      "-",
      { label: "이미 있는 소스…", run: addExisting },
    ],
  };

  // 미리보기 크기 조절.
  const v = viewState();
  const base = view?.base ?? [s.video.width, s.video.height];
  const out = view?.output ?? base;
  const near = (a, b) => Math.abs(a - b) < 1e-3;
  const scaling = {
    label: "미리보기 크기 조절",
    items: [
      { label: "창에 맞추기", checked: !v.fixed, run: viewFit },
      { label: `캔버스 (${base[0]}×${base[1]})`, checked: v.fixed && near(v.zoom, 1), run: viewActual },
      out[0] !== base[0] || out[1] !== base[1]
        ? { label: `출력 (${out[0]}×${out[1]})`, checked: v.fixed && near(v.zoom, out[0] / Math.max(1, base[0])), run: viewOutput }
        : null,
      "-",
      { label: "확대", run: viewZoomIn },
      { label: "축소", run: viewZoomOut },
      { label: "확대 초기화", disabled: !v.fixed || (near(v.zoom, 1) && !v.sx && !v.sy), run: viewActual },
    ],
  };

  // 나타날 때·사라질 때 효과.
  const transitionMenu = (show) => {
    const kind = show ? t.show_kind : t.hide_kind;
    const ms = (show ? t.show_ms : t.hide_ms) || s.transition?.ms || 300;
    const field = show ? "show" : "hide";
    const props = trProps[show ? 0 : 1];
    return {
      label: show ? "나타날 때 효과" : "사라질 때 효과",
      items: [
        { label: "없음", checked: !kind, run: setT({ [`${field}_kind`]: "" }) },
        ...effects.filter((k) => k.id !== "cut_transition")
          .map((k) => ({ label: k.name, checked: kind === k.id, run: setT({ [`${field}_kind`]: k.id, [`${field}_ms`]: ms }) })),
        "-",
        { label: "길이", hint: `${ms} ms`, run: async () => {
          const text = await ask(show ? "나타날 때 효과 길이" : "사라질 때 효과 길이", "길이 (50 ~ 20000 ms)", String(ms));
          const value = Math.round(Number(text) / 50) * 50;
          if (text && value >= 50) await setT({ [`${field}_ms`]: Math.min(20000, value) })();
        } },
        kind && props?.props?.length ? "-" : null,
        kind && props?.props?.length ? { label: "속성", run: () => openTransitionProps(key, show) } : null,
        "-",
        { label: "복사", disabled: !kind, run: () => {
          transitionClip = { kind, ms, settings: propValues(props?.props) };
          app.say("효과를 복사했습니다.");
        } },
        { label: "붙여넣기", disabled: !transitionClip, run: async () => {
          const clip = transitionClip;
          for (const id of ids) {
            await invoke("item_transform_set", { id, patch: { [`${field}_kind`]: clip.kind, [`${field}_ms`]: clip.ms } });
            if (Object.keys(clip.settings).length) await invoke("item_transition_update", { id, show, patch: clip.settings });
          }
          await refresh();
        } },
      ],
    };
  };

  const busy = s.streaming || s.recording || s.camera_active || s.replay_seconds != null;
  const groupable = picked.length > 0 && picked.every((x) => !x.group && !x.item.group);
  const groupsOnly = picked.length > 0 && picked.every((x) => !x.group && x.item.group);
  const deintSet = (mode, order) => async () => {
    await invoke("source_deinterlace_set", { uuid: it.uuid, mode, order });
  };

  const lines = [
    addMenu,
    "-",
    ...(preview ? [
      { label: "미리보기 켜기", checked: !state.previewOff, disabled: s.program != null, run: () => invoke("preview_set", { on: !!state.previewOff }) },
      { label: "미리보기 잠금", checked: !!editPrefs().preview_locked, run: () => saveEditPrefs({ preview_locked: !editPrefs().preview_locked }) },
      scaling,
      "-",
      { label: "미리보기 프로젝터 열기", items: projectorItems(screens, (monitor) => app.call("projector_open", { kind: "preview", monitor, scene: null })) },
    ] : []),
    video ? { label: "소스 프로젝터 열기", items: projectorItems(screens, (monitor) => app.call("source_view", { uuid: it.uuid, monitor, interact: false })) } : null,
    "-",
    preview ? { label: "미리보기 스크린샷 저장", run: screenshot } : null,
    video ? { label: "소스 스크린샷 저장", run: () => shotSource(it.uuid) } : null,
    "-",
  ];

  if (it) {
    const preset = it.color_preset ?? 0;
    const hidden = !!s.audio?.find((a) => a.uuid === it.uuid)?.hidden;
    const colorSet = (value) => () => run("items_color", { ids, preset: value, color: null });
    lines.push(
      !preview ? {
        label: "색 지정",
        items: [
          { label: "지우기", checked: preset === 0, run: colorSet(0) },
          { label: "직접 고른 색…", checked: preset === 1, run: () => colorDialog(ids, it) },
          "-",
          ...COLOR_PRESETS.map((color, i) => ({ label: COLOR_NAMES[i], color, hint: preset === i + 2 ? "사용 중" : "", run: colorSet(i + 2) })),
        ],
      } : null,
      !preview && audio ? { label: "믹서에서 숨기기", checked: hidden, run: () => app.call("mixer_hide", { uuid: it.uuid, hidden: !hidden }) } : null,
      !preview ? "-" : null,
      ...(video ? [
        { label: "크기 조절 필터", items: SCALE_FILTERS.map(([value, label]) => ({ label, checked: t.scale_filter === value, run: setT({ scale_filter: value }) })) },
        { label: "혼합 모드", items: BLENDS.map(([value, label]) => ({ label, checked: t.blend === value, run: setT({ blend: value }) })) },
        { label: "혼합 방식", items: METHODS.map(([value, label]) => ({ label, checked: t.blend_method === value, run: setT({ blend_method: value }) })) },
        deint?.available ? {
          label: "디인터레이스",
          items: [
            ...DEINTERLACE.map(([mode, label]) => ({ label, checked: deint.mode === mode, run: deintSet(mode, deint.order) })),
            "-",
            { label: "위 필드 먼저", checked: deint.order === "top", run: deintSet(deint.mode, "top") },
            { label: "아래 필드 먼저", checked: deint.order === "bottom", run: deintSet(deint.mode, "bottom") },
          ],
        } : null,
        transitionMenu(true),
        transitionMenu(false),
        "-",
        {
          label: "출력 크기를 소스 크기로",
          disabled: busy || t.source_width < 32 || t.source_height < 32,
          run: async () => {
            const ok = await confirmBox("출력 크기를 소스 크기로",
              `기본 해상도와 출력 해상도를 이 소스의 크기(${t.source_width}×${t.source_height})로 바꿉니다. 계속할까요?`, "바꾸기");
            if (ok && (await app.call("resize_to_source", { id: key }))) await app.reselect();
          },
        },
      ] : []),
      "-",
      {
        label: "순서",
        items: [
          { label: "위로", hint: "Ctrl+↑", run: () => reorder("up") },
          { label: "아래로", hint: "Ctrl+↓", run: () => reorder("down") },
          "-",
          { label: "맨 위로", hint: "Ctrl+Home", run: () => reorder("top") },
          { label: "맨 아래로", hint: "Ctrl+End", run: () => reorder("bottom") },
        ],
      },
      video ? {
        label: "변형",
        items: [
          { label: "변형 편집…", hint: "Ctrl+E", disabled: !one || it.locked, run: openTransform },
          { label: "변형 복사", hint: "Ctrl+Shift+C", disabled: !one, run: copyTransform },
          { label: "변형 붙여넣기", disabled: !edit.transform_clip, run: () => run("transform_paste", { ids }) },
          { label: "변형 초기화", hint: "Ctrl+R", run: () => arrange("reset") },
          "-",
          { label: "시계 방향으로 90도 회전", run: () => arrange("rot_cw") },
          { label: "반시계 방향으로 90도 회전", run: () => arrange("rot_ccw") },
          { label: "180도 회전", run: () => arrange("rot_180") },
          "-",
          { label: "좌우 뒤집기", run: () => arrange("flip_h") },
          { label: "상하 뒤집기", run: () => arrange("flip_v") },
          "-",
          { label: "화면에 맞추기", hint: "Ctrl+F", run: () => arrange("fit") },
          { label: "화면에 늘리기", hint: "Ctrl+S", run: () => arrange("stretch") },
          { label: "화면 가운데로", run: () => arrange("center") },
          { label: "세로 가운데로", run: () => arrange("center_v") },
          { label: "가로 가운데로", run: () => arrange("center_h") },
        ],
      } : null,
      "-",
      groupable ? { label: "선택한 항목 묶기", run: () => newGroup(ids) } : null,
      !groupable && groupsOnly ? { label: "묶음 풀기", run: async () => {
        for (const id of ids) await invoke("item_ungroup", { id });
        await refresh();
      } } : null,
      "-",
      { label: "복사", hint: "Ctrl+C", run: () => app.call("items_copy", { ids }) },
      { label: "붙여넣기 (참조)", hint: "Ctrl+V", disabled: !edit.clips, run: () => run("item_paste", { duplicate: false }) },
      { label: "붙여넣기 (복제)", hint: "Ctrl+Shift+V", disabled: !edit.clips, run: () => run("item_paste", { duplicate: true }) },
      "-",
      video || audio ? { label: "필터 복사", disabled: !one, run: () => copyFilters(it.uuid) } : null,
      video || audio ? { label: "필터 붙여넣기", disabled: !edit.filter_clip, run: () => pasteFilters([...new Set(picked.map((x) => x.item.uuid))]) } : null,
      "-",
      { label: "삭제", hint: "Del", run: () => removeItems(ids) },
      { label: "이름 바꾸기…", hint: "F2", run: renameSelected },
      "-",
      caps?.interactive ? { label: "상호작용", run: () => app.call("source_view", { uuid: it.uuid, monitor: null, interact: true }) } : null,
      { label: "필터", run: () => app.openDrawer(it.uuid, "filters") },
      { label: "속성", disabled: !caps?.configurable, run: () => app.openDrawer(it.uuid) },
    );
  } else {
    lines.push(
      { label: "붙여넣기 (참조)", hint: "Ctrl+V", disabled: !edit.clips, run: () => run("item_paste", { duplicate: false }) },
      { label: "붙여넣기 (복제)", hint: "Ctrl+Shift+V", disabled: !edit.clips, run: () => run("item_paste", { duplicate: true }) },
    );
  }

  try {
    await popup(lines);
  } catch (e) {
    app.fail(e);
  }
}

// ── 소스 설정 칸의 덧붙임 ────────────────────────────────────────────

const DEINTERLACE = [
  ["disable", "끄기"], ["discard", "버리기(Discard)"], ["retro", "레트로(Retro)"], ["blend", "섞기(Blend)"],
  ["blend_2x", "섞기 2배(Blend 2x)"], ["linear", "선형(Linear)"], ["linear_2x", "선형 2배(Linear 2x)"],
  ["yadif", "Yadif"], ["yadif_2x", "Yadif 2배"],
];

/** 소스 설정 칸(설정 탭) 맨 아래에 놓는 것: 기본값으로, 디인터레이스, 이 소스만 스크린샷. */
export function propsExtras(d) {
  const box = el("div", { class: "props-extra" }, el("div", { class: "sep" }));
  const reset = el("button", {
    class: "btn", type: "button", text: "기본값으로", title: "이 소스의 설정을 처음 값으로 되돌립니다",
    onclick: async () => {
      if (!(await confirmBox("기본값으로", "이 소스의 설정을 모두 처음 값으로 되돌립니다. Ctrl+Z 로 되돌릴 수 있습니다.", "되돌리기"))) return;
      try {
        d.form?.flush();
        const dto = await invoke("source_defaults", { uuid: d.uuid });
        if (state.drawer === d) d.form?.show(dto);
        app.apply(await invoke("snapshot"));
      } catch (e) {
        app.fail(e);
      }
    },
  });
  const shot = el("button", { class: "btn", type: "button", text: "이 소스만 스크린샷", hidden: true, onclick: () => shotSource(d.uuid) });
  box.append(el("div", { class: "row row-gap" }, reset, shot));

  // 디인터레이스는 카메라·캡처 카드·영상 파일처럼 프레임을 직접 내놓는 소스에만 있다.
  const mode = el("select", {}, DEINTERLACE.map(([value, text]) => el("option", { value, text })));
  const order = el("select", {}, el("option", { value: "top", text: "위 필드 먼저" }), el("option", { value: "bottom", text: "아래 필드 먼저" }));
  const block = el("fieldset", { class: "group", hidden: true },
    el("legend", { text: "디인터레이스" }),
    el("label", { class: "field" }, el("span", { text: "방식" }), mode),
    el("label", { class: "field" }, el("span", { text: "필드 순서" }), order),
    el("p", { class: "hint row-gap", text: "가로줄이 어긋나 보이는 영상(인터레이스)을 펴 줍니다. 평소에는 끄기로 둡니다." }),
  );
  const show = (dto) => {
    block.hidden = !dto.available;
    mode.value = dto.mode;
    order.value = dto.order;
    order.disabled = dto.mode === "disable";
  };
  const save = async () => {
    try {
      // 명령이 저장까지 한다.
      show(await invoke("source_deinterlace_set", { uuid: d.uuid, mode: mode.value, order: order.value }));
    } catch (e) {
      app.fail(e);
    }
  };
  mode.onchange = save;
  order.onchange = save;
  box.append(block);
  invoke("source_deinterlace", { uuid: d.uuid }).then(show).catch(() => {});
  invoke("source_caps", { uuid: d.uuid }).then((caps) => { shot.hidden = !caps?.video; }).catch(() => {});
  return box;
}

/**
 * 필터 탭의 도구 줄: 고른 필터의 이름 바꾸기·기본값으로·복사, 그리고 모두 복사·붙여넣기.
 * `redraw` 는 목록을 다시 그리는 함수다.
 */
export function filterTools(d, filters, redraw) {
  const current = filters.find((f) => f.uuid === d.filter) ?? null;
  const button = (text, title, onclick, disabled = false) => el("button", { class: "btn btn-small", type: "button", text, title, disabled, onclick });
  return el("div", { class: "row row-gap filter-tools" },
    button("이름", "고른 필터의 이름 바꾸기", async () => {
      // 소스 설정 칸은 팝업이 아니라서 여기서는 팝업으로 물어도 된다.
      const name = await ask("필터 이름 바꾸기", "이름", current.name);
      if (name && name !== current.name && (await app.call("filter_rename", { uuid: d.uuid, filter: current.uuid, name }))) redraw();
    }, !current),
    button("기본값으로", "고른 필터의 설정을 처음 값으로", async () => {
      try {
        d.form?.flush();
        const dto = await invoke("filter_defaults", { uuid: d.uuid, filter: current.uuid });
        if (state.drawer === d) d.form?.show(dto);
        app.apply(await invoke("snapshot"));
      } catch (e) {
        app.fail(e);
      }
    }, !current),
    button("복사", "고른 필터 하나를 복사", () => copyFilters(d.uuid, current.uuid), !current),
    button("모두 복사", "이 소스의 필터를 모두 복사", () => copyFilters(d.uuid), !filters.length),
    button("붙여넣기", "복사해 둔 필터를 여기에 걸기", () => pasteFilters([d.uuid]), !state.snap.edit?.filter_clip),
  );
}

// ── 변형 창의 덧붙임 ─────────────────────────────────────────────────

// OBS 의 기준점 값: 왼쪽 1, 오른쪽 2, 위 4, 아래 8. 가운데는 0.
const ALIGN_CELLS = [
  [5, "왼쪽 위"], [4, "위 가운데"], [6, "오른쪽 위"],
  [1, "왼쪽 가운데"], [0, "한가운데"], [2, "오른쪽 가운데"],
  [9, "왼쪽 아래"], [8, "아래 가운데"], [10, "오른쪽 아래"],
];
const BOUNDS = [
  ["none", "쓰지 않음"], ["stretch", "상자에 맞춰 늘리기"], ["scale_inner", "비율 지키며 상자 안에 맞추기"],
  ["scale_outer", "비율 지키며 상자를 채우기"], ["scale_to_width", "상자 너비에 맞추기"],
  ["scale_to_height", "상자 높이에 맞추기"], ["max_only", "상자보다 클 때만 줄이기"],
];
const SCALE_FILTERS = [
  ["disable", "끄기"], ["point", "점(Point)"], ["bilinear", "쌍선형(Bilinear)"],
  ["bicubic", "쌍삼차(Bicubic)"], ["lanczos", "란초스(Lanczos)"], ["area", "영역(Area)"],
];
const METHODS = [["default", "기본"], ["srgb_off", "sRGB 끄기"]];

function alignGrid(value, label) {
  let now = value;
  const cells = ALIGN_CELLS.map(([v, name]) =>
    el("button", {
      type: "button", title: name, "aria-label": `${label}: ${name}`, "aria-pressed": String(v === now),
      onclick: () => {
        now = v;
        cells.forEach((node, i) => node.setAttribute("aria-pressed", String(ALIGN_CELLS[i][0] === now)));
      },
    }));
  return { node: el("div", { class: "align-grid", role: "group", "aria-label": label }, cells), get: () => now };
}

/**
 * 변형 창에 덧붙이는 칸들: 기준점, 뒤집기, 경계 상자, 크기 조절 필터, 혼합 방식, 효과 세부 설정, 변형 복사.
 * `nodes` 를 창에 넣고, 적용할 때 `patch()` 로 바뀐 값을 받는다. 숫자가 잘못되었으면 `patch()` 가 null 을 준다.
 */
export function transformExtras(id, t) {
  const select = (options, value) => {
    const node = el("select", {}, options.map(([v, text]) => el("option", { value: v, text })));
    node.value = value;
    return node;
  };
  const field = (label, control) => el("label", { class: "field" }, el("span", { text: label }), control);
  const tidy = (v) => Math.round((Number(v) || 0) * 100) / 100;

  const align = alignGrid(t.align, "위치의 기준점");
  const flipH = el("input", { type: "checkbox", checked: t.flip_h });
  const flipV = el("input", { type: "checkbox", checked: t.flip_v });

  const boundsType = select(BOUNDS, t.bounds_type);
  const boundsAlign = alignGrid(t.bounds_align, "상자 안에서의 자리");
  const bw = el("input", { type: "number", min: 1, step: "any", value: tidy(t.bounds_width) });
  const bh = el("input", { type: "number", min: 1, step: "any", value: tidy(t.bounds_height) });
  const cropTo = el("input", { type: "checkbox", checked: t.crop_to_bounds });
  const boundsRest = el("div", {},
    el("div", { class: "grid4" }, field("상자 너비", bw), field("상자 높이", bh)),
    el("div", { class: "row row-gap" },
      el("div", {}, el("span", { class: "hint", text: "상자 안에서의 자리" }), boundsAlign.node),
      el("label", { class: "check check-inline" }, cropTo, "상자 밖으로 나간 부분 자르기"),
    ),
  );
  const syncBounds = () => {
    const on = boundsType.value !== "none";
    boundsRest.hidden = !on;
    // 상자를 처음 켜면 지금 보이는 크기를 상자 크기로 넣어 준다(OBS 와 같다).
    if (on && !(Number(bw.value) > 0 && Number(bh.value) > 0)) {
      bw.value = tidy(t.width);
      bh.value = tidy(t.height);
    }
  };
  boundsType.onchange = syncBounds;
  syncBounds();

  const scaleFilter = select(SCALE_FILTERS, t.scale_filter);
  const method = select(METHODS, t.blend_method);

  const detail = (show) => el("button", {
    class: "btn", type: "button", text: show ? "나타날 때 효과 설정…" : "사라질 때 효과 설정…",
    disabled: !(show ? t.show_kind : t.hide_kind),
    title: "효과를 바꿨으면 먼저 '적용'을 누른 뒤 여세요",
    onclick: () => openTransitionProps(id, show),
  });

  const nodes = [
    el("fieldset", { class: "group" },
      el("legend", { text: "기준점과 뒤집기" }),
      el("div", { class: "row row-gap" },
        el("div", {}, el("span", { class: "hint", text: "위치가 가리키는 곳" }), align.node),
        el("div", {},
          el("label", { class: "check" }, flipH, "좌우 뒤집기"),
          el("label", { class: "check" }, flipV, "상하 뒤집기"),
        ),
      ),
    ),
    el("fieldset", { class: "group" },
      el("legend", { text: "경계 상자" }),
      field("상자 쓰는 방식", boundsType),
      boundsRest,
      el("p", { class: "hint row-gap", text: "상자를 쓰면 소스의 원본 크기가 바뀌어도 화면에서 차지하는 자리가 그대로입니다. 손잡이로 크기를 바꾸면 상자 크기가 바뀝니다." }),
    ),
    el("fieldset", { class: "group" },
      el("legend", { text: "그리는 방식" }),
      el("div", { class: "grid2" }, field("크기 조절 필터", scaleFilter), field("혼합 방식", method)),
    ),
    el("fieldset", { class: "group" },
      el("legend", { text: "효과 세부 설정과 변형 복사" }),
      el("div", { class: "row row-gap" },
        detail(true), detail(false),
        el("button", {
          class: "btn", type: "button", text: "변형 복사",
          onclick: async () => {
            if (!(await app.call("transform_copy", { id }))) return;
            closeModal();
            app.say("변형을 복사했습니다. 다른 소스를 고르고 더 보기(⋯)의 '변형 붙여넣기'를 누르세요.");
          },
        }),
        el("button", {
          class: "btn", type: "button", text: "변형 붙여넣기", disabled: !state.snap.edit?.transform_clip,
          onclick: async () => {
            closeModal();
            await run("transform_paste", { ids: [id] });
          },
        }),
      ),
    ),
  ];

  return {
    nodes,
    patch() {
      const patch = {};
      if (align.get() !== t.align) patch.align = align.get();
      if (flipH.checked !== t.flip_h) patch.flip_h = flipH.checked;
      if (flipV.checked !== t.flip_v) patch.flip_v = flipV.checked;
      if (boundsType.value !== t.bounds_type) patch.bounds_type = boundsType.value;
      if (boundsType.value !== "none") {
        const w = Number(bw.value);
        const h = Number(bh.value);
        if (!(w > 0) || !(h > 0)) return null;
        if (w !== tidy(t.bounds_width) || boundsType.value !== t.bounds_type) patch.bounds_width = w;
        if (h !== tidy(t.bounds_height) || boundsType.value !== t.bounds_type) patch.bounds_height = h;
        if (boundsAlign.get() !== t.bounds_align) patch.bounds_align = boundsAlign.get();
        if (cropTo.checked !== t.crop_to_bounds) patch.crop_to_bounds = cropTo.checked;
      }
      if (scaleFilter.value !== t.scale_filter) patch.scale_filter = scaleFilter.value;
      if (method.value !== t.blend_method) patch.blend_method = method.value;
      return patch;
    },
  };
}

/** 항목이 나타나거나 사라질 때 쓰는 효과 자체의 설정(방향, 색, 영상 파일 등). */
function openTransitionProps(id, show) {
  const error = el("p", { class: "msg is-error" });
  const form = createPropsForm({
    load: () => invoke("item_transition_props", { id, show }),
    update: (patch) => invoke("item_transition_update", { id, show, patch }),
    // 효과의 설정에는 누르는 단추가 없다. 있더라도 목록만 다시 읽는다.
    click: () => invoke("item_transition_props", { id, show }),
    onError: (e) => { error.textContent = e; },
  });
  openModal({
    title: show ? "나타날 때 효과 설정" : "사라질 때 효과 설정",
    body: el("div", {}, form.node, error),
    buttons: [{ label: "닫기", key: true }],
    // 모아 둔 값을 보낸다. 효과의 설정은 바꿀 때마다 장면 묶음에 같이 저장된다.
    onClose: () => form.flush(),
  });
}

// ── 그리기, 연결 ─────────────────────────────────────────────────────

let seenLoads = null;

/** Snapshot 이 올 때마다 부른다. 단추의 켜짐·꺼짐을 고치고, 장면 묶음을 새로 불러왔으면 빠진 파일을 살핀다. */
export function renderEditMore(s) {
  const picked = selection();
  const any = picked.length > 0;
  for (const id of ["item-more", "tb-more"]) {
    const node = $(id);
    if (node) node.disabled = !any;
  }
  const loads = s.edit?.loads ?? 0;
  if (loads !== seenLoads && !isModalOpen() && state.page === "live") {
    seenLoads = loads;
    checkMissing(false);
  }
}

/** 단추를 만들어 끼워 넣는다. index.html 을 여러 모듈이 함께 고치고 있어서 여기서 만든다. */
export function initEditMore() {
  const mini = (id, text, title) => el("button", { class: "mini", type: "button", id, text, title, "aria-label": title });

  // ⋯ 단추는 소스 목록의 오른쪽 단추와 같은 차림표를 연다.
  const openPicked = () => openSourceMenu({ row: selection().length ? state.snap.selected : null });
  const more = mini("item-more", "⋯", "소스 차림표 (소스를 오른쪽 단추로 눌러도 엽니다)");
  more.addEventListener("click", openPicked);
  $("item-remove").before(more);

  const tbMore = mini("tb-more", "더 보기", "소스 차림표 (미리보기나 소스 목록에서 오른쪽 단추로도 엽니다)");
  tbMore.addEventListener("click", openPicked);
  $("tb-transform").after(tbMore);

  const sceneFilters = mini("scene-filters", "◐", "장면 필터 (장면 전체에 거는 효과)");
  sceneFilters.addEventListener("click", () => openSceneFilters());
  $("scene-remove").before(sceneFilters);

  // 설정을 읽어 오거나 바꾸면 장면 목록의 격자·목록 모드를 다시 맞춘다.
  onStudioPrefs(redrawScenes);

  // 미리보기에서 오른쪽 단추를 누르면 OBS 처럼 언제나 소스 차림표를 띄운다. 고른 것은 바꾸지 않는다.
  $("preview").addEventListener("contextmenu", (e) => {
    e.preventDefault();
    openSourceMenu({ preview: true });
  });
}
