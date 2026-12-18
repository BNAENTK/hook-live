// 장면 목록과 소스 목록.
// OBS 처럼 여럿을 고르고(Ctrl·Shift), 줄에서 바로 이름을 바꾸고(F2, 이름 두 번 누르기),
// 끌어서 순서를 바꾸고, 묶음을 접고 펴며 그 안의 소스도 고르고 숨기고 잠근다.
//
// 끌어다 놓기는 브라우저의 drag & drop 을 쓰지 않고 마우스 움직임으로 직접 한다.
// Tauri 창은 파일을 끌어다 놓는 것을 받으려고 웹 쪽 drag & drop 을 꺼 두기 때문이다.
import { $, el, invoke, onWorkspaceEvent } from "./api.js";
import { confirmBox } from "./dialogs.js";
import { icon } from "./icons.js";
import { app, state } from "./shared.js";
import { dropIndex, markColor, rangeBetween } from "./editmath.js";
import { refreshBox, setPick } from "./edit.js";
import { studio } from "./studio-prefs.js";

let hooks = {
  itemMenu: () => {},
  sceneMenu: () => {},
  sceneRemove: () => {},
  // 장면을 두 번 눌렀을 때 다른 일을 했으면 true 를 돌려준다(그러면 이름을 바꾸지 않는다).
  sceneDouble: () => false,
};
let anchor = 0; // Shift 로 범위를 고를 때의 시작 줄
let renaming = false;
let rowDrag = null; // { li, list, x, y, active, over, after }
let suppressClick = false;
let itemSig = "";
let sceneSig = "";

export function initLists(given) {
  hooks = { ...hooks, ...given };
}

// ── 고른 것 ──────────────────────────────────────────────────────────

/** 지금 고른 항목 전부(묶음 안의 것은 묶음 번호가 섞인 열쇠다). */
export function selection() {
  const s = state.snap;
  if (!s) return [];
  return s.edit?.selection ?? (s.selected ? [s.selected] : []);
}

/** 열쇠로 항목을 찾는다. 묶음 안의 것이면 `group` 에 그 묶음이 온다. */
export function findItem(key) {
  for (const it of state.snap?.items ?? []) {
    if (it.id === key) return { item: it, group: null };
    const child = (it.children ?? []).find((c) => c.key === key);
    if (child) return { item: child, group: it };
  }
  return null;
}

/** 엔진이 돌려준 고른 것 묶음(PickDto)을 화면 상태에 반영한다. */
export function usePick(dto) {
  setPick(dto);
  const s = state.snap;
  s.selected = dto.primary;
  s.edit = { ...(s.edit ?? {}), selection: dto.ids };
  app.render();
  app.syncDrawer();
}

export async function selectIds(ids, primary = ids[ids.length - 1] ?? 0) {
  try {
    usePick(await invoke("items_select", { ids, primary }));
    return true;
  } catch (e) {
    app.fail(e);
    return false;
  }
}

/** 장면에 바로 놓인 것을 모두 고른다(Ctrl+A). */
export function selectAll() {
  const ids = (state.snap?.items ?? []).filter((it) => !it.locked).map((it) => it.id);
  return selectIds(ids, ids.includes(state.snap.selected) ? state.snap.selected : ids[0] ?? 0);
}

/** 고른 것들을 지운다. 묻고 나서 지운다. */
export async function removeItems(ids) {
  const found = ids.map((id) => findItem(id)?.item).filter(Boolean);
  if (!found.length) return;
  const text = found.length === 1
    ? `'${found[0].name}' 을(를) 이 장면에서 지웁니다.`
    : `고른 소스 ${found.length}개를 이 장면에서 지웁니다.`;
  if (!(await confirmBox("소스 삭제", text, "삭제"))) return;
  await app.call("items_remove", { ids });
  await app.reselect();
}

// 지금 목록에 보이는 줄들의 열쇠. 위에서부터.
function visibleKeys() {
  return (state.snap?.items ?? []).flatMap((it) =>
    it.group && !it.collapsed ? [it.id, ...(it.children ?? []).map((c) => c.key)] : [it.id]);
}

function clickRow(e, key) {
  if (suppressClick) return;
  const picked = selection();
  if (e.shiftKey && anchor) {
    const range = rangeBetween(visibleKeys(), anchor, key);
    if (range.length) return selectIds(range, key);
  }
  if (e.ctrlKey || e.metaKey) {
    anchor = key;
    const next = picked.includes(key) ? picked.filter((id) => id !== key) : [...picked, key];
    return selectIds(next, picked.includes(key) ? next[next.length - 1] ?? 0 : key);
  }
  anchor = key;
  return selectIds([key], key);
}

// ── 줄에서 이름 바꾸기 ───────────────────────────────────────────────

function renameIn(li, current, save) {
  const span = li.querySelector(".name");
  if (!span || renaming) return;
  const input = el("input", { type: "text", class: "rename", value: current, spellcheck: false, "aria-label": "새 이름" });
  let done = false;
  const finish = async (keep) => {
    if (done) return;
    done = true;
    renaming = false;
    itemSig = "";
    sceneSig = "";
    const name = input.value.trim();
    if (keep && name && name !== current) await save(name);
    else app.render();
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
  });
  input.addEventListener("blur", () => finish(true));
  for (const type of ["click", "dblclick", "mousedown", "contextmenu"]) input.addEventListener(type, (e) => e.stopPropagation());
  renaming = true;
  span.replaceWith(input);
  input.focus();
  input.select();
}

function renameItem(key) {
  const found = findItem(key);
  const li = $("items").querySelector(`li[data-key="${key}"]`);
  if (!found || !li) return;
  renameIn(li, found.item.name, (name) => app.call("source_rename", { uuid: found.item.uuid, name }));
}

/** 장면 이름을 줄에서 바로 바꾼다. */
export function renameScene(idx) {
  const li = $("scenes").querySelector(`li[data-idx="${idx}"]`);
  if (!li) return;
  renameIn(li, state.snap.scenes[idx], (name) => app.call("scene_rename", { idx, name }));
}

/** 고른 소스(대표)의 이름을 줄에서 바로 바꾼다. */
export function renameSelected() {
  if (state.snap?.selected) renameItem(state.snap.selected);
}

// ── 끌어서 순서 바꾸기 ───────────────────────────────────────────────

function startRowDrag(e, li) {
  if (e.button !== 0 || renaming || e.target.closest("button, input")) return;
  rowDrag = { li, list: li.parentElement, x: e.clientX, y: e.clientY, active: false, over: null, after: false };
}

function clearDropMarks(list) {
  for (const node of list.querySelectorAll(".drop-before, .drop-after")) node.classList.remove("drop-before", "drop-after");
}

onWorkspaceEvent("mousemove", (e) => {
  const d = rowDrag;
  if (!d) return;
  if (!d.active) {
    if (Math.hypot(e.clientX - d.x, e.clientY - d.y) < 5) return;
    d.active = true;
    d.li.classList.add("is-dragging");
  }
  const over = d.list.ownerDocument.elementFromPoint(e.clientX, e.clientY)?.closest?.("li[data-key], li[data-idx]");
  clearDropMarks(d.list);
  d.over = null;
  if (!over || over === d.li || over.parentElement !== d.list) return;
  const rect = over.getBoundingClientRect();
  d.over = over;
  d.after = e.clientY > rect.top + rect.height / 2;
  over.classList.add(d.after ? "drop-after" : "drop-before");
});

onWorkspaceEvent("mouseup", () => {
  const d = rowDrag;
  rowDrag = null;
  if (!d?.active) return;
  d.li.classList.remove("is-dragging");
  clearDropMarks(d.list);
  // 끌기를 끝내며 생기는 click 이 줄을 고르지 않게 한다.
  suppressClick = true;
  setTimeout(() => { suppressClick = false; }, 0);
  if (!d.over) return;
  if (d.list.id === "scenes") dropScene(Number(d.li.dataset.idx), Number(d.over.dataset.idx), d.after);
  else dropItem(d.li, d.over, d.after);
});

function dropScene(from, to, after) {
  const target = dropIndex(from, to, after);
  if (target === from) return;
  app.call("scene_move_to", { from, to: target }).then(app.reselect);
}

function dropItem(fromLi, toLi, after) {
  const from = Number(fromLi.dataset.key);
  const to = Number(toLi.dataset.key);
  const fromGroup = Number(fromLi.dataset.group);
  const toGroup = Number(toLi.dataset.group);
  const s = state.snap;
  if (fromGroup === toGroup) {
    const siblings = fromGroup
      ? (s.items.find((it) => it.id === fromGroup)?.children ?? []).map((c) => c.key)
      : s.items.map((it) => it.id);
    const at = siblings.indexOf(from);
    const index = dropIndex(at, siblings.indexOf(to), after);
    if (at < 0 || index === at) return;
    app.call("item_index", { id: from, index }).then(app.reselect);
  } else if (!fromGroup && toGroup) {
    // 묶음 안의 줄 위에 놓았다: 그 묶음에 넣는다.
    if (findItem(from)?.item.group) return app.say("묶음 안에 묶음은 넣을 수 없습니다.", true);
    app.call("group_add", { group: toGroup, ids: [from] }).then(app.reselect);
  } else if (fromGroup && !toGroup) {
    // 묶음 밖의 줄 위에 놓았다: 묶음에서 꺼낸다.
    app.call("group_remove", { ids: [from] }).then(app.reselect);
  } else {
    // 다른 묶음 안의 줄 위에 놓았다: 그 묶음으로 바로 옮긴다(OBS 와 같다).
    app.call("group_add", { group: toGroup, ids: [from] }).then(app.reselect);
  }
}

// ── 소스 목록 ────────────────────────────────────────────────────────

export function renderItems() {
  if (renaming || rowDrag?.active) return;
  const s = state.snap;
  const picked = selection();
  const sig = JSON.stringify([s.current, s.layout, s.selected, picked, s.items]);
  if (sig === itemSig) return;
  itemSig = sig;
  const list = $("items");
  const focused = list.contains(list.ownerDocument.activeElement) ? list.ownerDocument.activeElement.dataset?.key : null;
  list.replaceChildren(...s.items.flatMap((it) => itemRows(it, picked, s.selected)));
  if (!s.items.length) list.append(el("li", { class: "sub", text: "소스가 없습니다. ＋ 를 눌러 추가하세요." }));
  if (focused) list.querySelector(`li[data-key="${focused}"]`)?.focus({ preventScroll: true });
}

// 눈·자물쇠를 누르면, 그 줄이 여럿 고른 것 가운데 하나일 때는 고른 것 전부에 적용한다.
function targetsOf(key, picked) {
  return picked.length > 1 && picked.includes(key) ? picked : [key];
}

function rowOf(x, key, group, picked, primary) {
  const on = picked.includes(key);
  const mark = markColor(x.color_preset, x.color);
  const li = el("li", {
    class: [group ? "child" : "", on ? "is-on" : "", key === primary ? "is-primary" : "", mark ? "has-mark" : ""].filter(Boolean).join(" "),
    tabIndex: 0,
    "data-key": String(key),
    "data-group": String(group?.id ?? 0),
    "aria-selected": String(on),
    onclick: (e) => clickRow(e, key),
    ondblclick: () => app.openDrawer(x.uuid),
    onmousedown: (e) => startRowDrag(e, li),
    // 줄에 마우스를 올리면 미리보기에서 그 소스의 테두리를 보여 준다(OBS 와 같다).
    onmouseenter: () => invoke("preview_hover_item", { id: key }).catch(() => {}),
    onmouseleave: () => invoke("preview_hover_item", { id: 0 }).catch(() => {}),
    // OBS 처럼 누른 줄을 고른 뒤(이미 여럿 가운데 하나면 그대로 두고 그 줄을 기준으로) 소스 차림표를 띄운다.
    oncontextmenu: async (e) => {
      e.preventDefault();
      e.stopPropagation();
      const now = selection();
      if (state.snap.selected !== key || !now.includes(key)) await selectIds(now.includes(key) ? now : [key], key);
      hooks.itemMenu(key);
    },
  },
    !group && x.group
      ? el("button", {
        class: "mini", type: "button", title: x.collapsed ? "묶음 펼치기" : "묶음 접기", "aria-expanded": String(!x.collapsed),
        onclick: (e) => { e.stopPropagation(); app.call("group_collapsed", { id: key, on: !x.collapsed }); },
      }, icon(x.collapsed ? "chevRight" : "chevDown"))
      : null,
    el("button", {
      class: `mini${x.visible ? "" : " is-off"}`, type: "button", title: x.visible ? "숨기기" : "보이기", "aria-label": x.visible ? "숨기기" : "보이기",
      onclick: (e) => { e.stopPropagation(); app.call("items_visible", { ids: targetsOf(key, picked), on: !x.visible }); },
    }, icon(x.visible ? "eye" : "hidden")),
    el("button", {
      class: `mini${x.locked ? "" : " is-off"}`, type: "button", title: x.locked ? "잠금 풀기" : "잠그기(미리보기에서 안 잡힘)", "aria-label": x.locked ? "잠금 풀기" : "잠그기",
      onclick: (e) => { e.stopPropagation(); app.call("items_locked", { ids: targetsOf(key, picked), on: !x.locked }).then(refreshBox); },
    }, icon(x.locked ? "locked" : "unlocked")),
    el("span", {
      class: "name", text: x.name, title: `${x.name} · 두 번 누르면 이름을 바꿉니다(F2)`,
      ondblclick: (e) => { e.stopPropagation(); renameItem(key); },
    }),
    !group && x.group ? el("span", { class: "sub", text: `묶음 ${x.children?.length ?? 0}` }) : null,
  );
  if (mark) li.style.setProperty("--mark", mark);
  return li;
}

// 항목 한 줄. 묶음이면 접고 펴는 단추가 붙고, 펼쳐 두었으면 안에 든 소스가 아래에 이어진다.
function itemRows(it, picked, primary) {
  const row = rowOf(it, it.id, null, picked, primary);
  if (!it.group || it.collapsed) return [row];
  const kids = (it.children ?? []).map((child) => rowOf(child, child.key, it, picked, primary));
  if (!kids.length) kids.push(el("li", { class: "child sub", text: "묶음이 비어 있습니다." }));
  return [row, ...kids];
}

$("items").addEventListener("keydown", (e) => {
  if (e.target instanceof HTMLInputElement || renaming) return;
  const row = e.target.closest?.("li[data-key]");
  const key = row ? Number(row.dataset.key) : state.snap?.selected ?? 0;
  if (e.key === "F2") {
    e.preventDefault();
    if (key) renameItem(key);
  } else if (e.key === "Delete") {
    e.preventDefault();
    const picked = selection();
    removeItems(picked.length ? picked : key ? [key] : []);
  } else if ((e.ctrlKey || e.metaKey) && e.code === "KeyA") {
    e.preventDefault();
    selectAll();
  } else if (e.key === "Enter" && row) {
    e.preventDefault();
    const found = findItem(key);
    if (found) app.openDrawer(found.item.uuid);
  } else if (e.key === " " && row) {
    e.preventDefault();
    clickRow(e, key);
  } else if ((e.key === "ArrowUp" || e.key === "ArrowDown") && row && !e.ctrlKey) {
    // Ctrl+화살표는 고르기가 아니라 순서 바꾸기다(editing.js).
    e.preventDefault();
    const order = visibleKeys();
    const next = order[order.indexOf(key) + (e.key === "ArrowUp" ? -1 : 1)];
    if (next === undefined) return;
    const pick = e.shiftKey && anchor ? selectIds(rangeBetween(order, anchor, next), next) : (anchor = next, selectIds([next], next));
    pick.then(() => $("items").querySelector(`li[data-key="${next}"]`)?.focus());
  }
});

// 목록의 빈 곳을 오른쪽 단추로 누르면 OBS 처럼 "소스 추가"와 붙여넣기만 있는 차림표를 띄운다.
$("items").addEventListener("contextmenu", (e) => {
  if (e.target.closest?.("li[data-key]") || renaming) return;
  e.preventDefault();
  hooks.itemMenu(null);
});

// ── 장면 목록 ────────────────────────────────────────────────────────

export function renderScenes() {
  if (renaming || rowDrag?.active) return;
  const s = state.snap;
  const sig = JSON.stringify([s.scenes, s.current, s.program]);
  if (sig === sceneSig) return;
  sceneSig = sig;
  const list = $("scenes");
  list.classList.toggle("is-grid", !!studio.prefs?.scenes_grid);
  const focused = list.contains(list.ownerDocument.activeElement) ? list.ownerDocument.activeElement.dataset?.idx : null;
  list.replaceChildren(
    ...s.scenes.map((name, idx) => {
      const li = el("li", {
        class: idx === s.current ? "is-on" : "",
        tabIndex: 0, role: "button", "aria-pressed": String(idx === s.current), "data-idx": String(idx),
        title: "두 번 누르면 이름을 바꿉니다(F2). 끌어서 순서를 바꿉니다.",
        onkeydown: (e) => {
          if (e.target !== li) return;
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            li.click();
          } else if (e.key === "F2") {
            e.preventDefault();
            renameScene(idx);
          } else if (e.key === "Delete") {
            e.preventDefault();
            hooks.sceneRemove(idx);
          }
        },
        onclick: () => {
          if (suppressClick) return;
          if (idx !== state.snap.current) app.call("scene_select", { idx }).then(app.afterSelection);
        },
        // 두 번 누르기를 다른 일(스튜디오 모드의 전환)에 쓰기로 했으면 이름은 F2 로 바꾼다.
        ondblclick: () => {
          if (!hooks.sceneDouble(idx)) renameScene(idx);
        },
        onmousedown: (e) => startRowDrag(e, li),
        // OBS 처럼 오른쪽 단추는 장면을 바꾸지 않고, 누른 장면의 차림표를 띄운다.
        oncontextmenu: (e) => {
          e.preventDefault();
          e.stopPropagation();
          hooks.sceneMenu(idx);
        },
      }, el("span", { class: "name", text: name }),
      idx === s.program ? el("b", { class: "program-tag", text: "출력" }) : null);
      return li;
    }),
  );
  if (focused !== null && focused !== undefined) list.querySelector(`li[data-idx="${focused}"]`)?.focus({ preventScroll: true });
}

// 장면 목록의 빈 곳: OBS 처럼 "장면 추가"와 격자·목록 모드만 있는 차림표.
$("scenes").addEventListener("contextmenu", (e) => {
  if (e.target.closest?.("li[data-idx]") || renaming) return;
  e.preventDefault();
  hooks.sceneMenu(null);
});

/** 격자·목록 모드를 바꾼 뒤 다시 그리게 한다. */
export function redrawScenes() {
  sceneSig = "";
  if (state.snap) renderScenes();
}
