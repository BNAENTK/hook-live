// The preview is a native child window. Dock around it and hide it only during a move.
import { $, el, invoke, onWorkspaceEvent } from "./api.js";
import { initFloating } from "./floating.js";
import { initManager } from "./workspace-manager.js";

const KEY = "studio-docks-v1";
const defaults = {
  left: [], top: [], right: ["channels", "transitions", "outputs", "overlays", "properties"],
  bottom: ["scenes", "sources", "mixer"],
};
const edges = Object.keys(defaults);
const titles = { left: "왼쪽", right: "오른쪽", top: "위쪽", bottom: "아래쪽" };
const clamp = (n, min, max) => Math.min(max, Math.max(min, n));
const across = edge => edge === "top" || edge === "bottom";

export function readDocks(raw) {
  const pending = new Set(Object.values(defaults).flat());
  const order = {}, sizes = {};
  for (const edge of edges) {
    const ids = raw?.order?.[edge];
    order[edge] = Array.isArray(ids) ? ids.filter(id => pending.delete(id)) : [];
  }
  for (const edge of edges) {
    order[edge].push(...defaults[edge].filter(id => pending.has(id)));
    for (const key of [edge, ...defaults[edge]]) {
      const n = raw?.sizes?.[key];
      if (Number.isFinite(n) && n > 0) sizes[key] = clamp(Math.round(n), 84, 2400);
    }
  }
  const ratio = Number.isFinite(raw?.ratio) ? clamp(raw.ratio, 0.18, 0.82) : null;
  const hidden = Object.values(defaults).flat().filter(id => id !== "properties" && Array.isArray(raw?.hidden) && raw.hidden.includes(id));
  return { order, sizes, ratio, swapped: raw?.swapped === true, hidden, fullHeight: raw?.fullHeight === true };
}

export function placeDock(state, id, edge, before) {
  if (!edges.includes(edge) || id === before) return;
  const current = edges.find(k => state.order[k].includes(id));
  if (!current) return;
  state.order[current] = state.order[current].filter(key => key !== id);
  const into = state.order[edge];
  const index = into.indexOf(before);
  into.splice(index < 0 ? into.length : index, 0, id);
  if (current !== edge) delete state.sizes[id];
}

export function initDocks({ page, refit, visibility, notify, bottom, resizeBottom, expand, layout, setLayout }) {
  let stored;
  try { stored = JSON.parse(localStorage.getItem(KEY)); } catch { /* use defaults */ }
  let model = readDocks(stored);
  const work = page.querySelector(".work"), stage = work.querySelector(".stage-stack");
  const banks = { left: el("aside"), right: $("live-side"), top: el("aside"), bottom: $("studio-dock") };
  const boxes = {};
  const names = {};
  const drawer = $("drawer");
  const ghost = el("div", { class: "drop-zone", hidden: true });
  page.append(ghost);
  work.append(banks.left, banks.top);
  for (const [edge, node] of Object.entries(banks)) {
    node.classList.add("dock-bank", "bank-" + edge);
    node.dataset.edge = edge;
    node.setAttribute("aria-label", titles[edge] + " 도크");
  }
  page.classList.add("adjustable");
  function save() {
    try { localStorage.setItem(KEY, JSON.stringify(model)); } catch { /* keep this session */ }
  }
  let frame;
  function fit() {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(refit);
  }
  function refresh() {
    page.classList.toggle("full-sides", model.fullHeight);
    const focused = page.classList.contains("focus-preview");
    const collapsed = page.classList.contains("side-closed");
    for (const edge of edges) {
      const list = model.order[edge], bank = banks[edge];
      const hasDrawer = !drawer.hidden && !floating.active("properties") && list.includes("properties");
      let count = 0;
      for (const id of list) {
        const box = boxes[id];
        box.hidden = focused || model.hidden.includes(id) || floating.active(id) || (id === "properties" ? drawer.hidden : edge === "right" && collapsed);
        if (!box.hidden) count++;
        const n = model.sizes[id];
        box.style.setProperty("--card-size", n ? n + "px" : "auto");
        box.classList.toggle("sized", !!n);
      }
      bank.hidden = !count;
      bank.classList.toggle("has-properties", hasDrawer);
    }
    page.classList.toggle("empty-bottom", banks.bottom.hidden);
    measure();
    fit();
  }
  function measure() {
    if (!work.clientWidth) return;
    const width = work.clientWidth;
    const side = edge => {
      const bank = banks[edge];
      if (bank.hidden) return 0;
      const normal = bank.classList.contains("has-properties") ? 360 : clamp(width * .24, 276, 332);
      return clamp(model.sizes[edge] ?? normal, 205, width * .56);
    };
    const l = side("left"), r = side("right");
    const scale = Math.min(1, Math.max(0, width - Math.min(390, width * .49)) / (l + r || 1));
    page.style.setProperty("--left-size", Math.round(l * scale) + "px");
    page.style.setProperty("--right-size", Math.round(r * scale) + "px");
    const top = banks.top.hidden ? 0 : clamp(model.sizes.top ?? 155, 86, Math.max(86, work.clientHeight - 220));
    work.style.setProperty("--top-size", top + "px");
  }
  function arrange() {
    for (const edge of edges) for (const id of model.order[edge]) banks[edge].append(boxes[id]);
    refresh();
    split();
  }
  function move(id, edge, before) {
    placeDock(model, id, edge, before);
    if (edge === "right" && page.classList.contains("side-closed")) expand();
    arrange();
    save();
    boxes[id].scrollIntoView({ block: "nearest", inline: "nearest" });
    fit();
  }

  function destination(x, y, id) {
    const r = stage.getBoundingClientRect();
    const within = b => x >= b.left && x <= b.right && y >= b.top && y <= b.bottom;
    const edge = edges.find(k => !banks[k].hidden && within(banks[k].getBoundingClientRect()));
    if (edge) {
      const bank = banks[edge], rect = bank.getBoundingClientRect();
      const row = across(edge);
      const before = model.order[edge].find(k => {
        if (k === id || boxes[k].hidden) return false;
        const b = boxes[k].getBoundingClientRect();
        return row ? x < b.x + b.width / 2 : y < b.y + b.height / 2;
      });
      const b = before ? boxes[before].getBoundingClientRect() : null;
      return { edge, before, rect: row ?
        [clamp(b?.x ?? rect.right, rect.x, rect.right - 60), rect.y, 60, rect.height] :
        [rect.x, clamp(b?.y ?? rect.bottom, rect.y, rect.bottom - 40), rect.width, 40] };
    }
    if (!within(r)) return null;
    const u = (x - r.left) / r.width, v = (y - r.top) / r.height;
    const side = Math.min(u, 1 - u) < Math.min(v, 1 - v);
    const key = side ? (u < .5 ? "left" : "right") : (v < .5 ? "top" : "bottom");
    return { edge: key, rect: side ?
      [r.x + (u < .5 ? 0 : .68 * r.width), r.y, r.width * .32, r.height] :
      [r.x, r.y + (v < .5 ? 0 : .68 * r.height), r.width, r.height * .32] };
  }
  function drag(node, start, travel, finish) {
    let active = null;
    node.addEventListener("pointerdown", e => {
      if (manager.locked() || !e.isPrimary || e.button !== 0 || e.target.closest("button:not(.dock-handle),input,select,a")) return;
      const data = start(e);
      if (!data) return;
      const capture = e.target.closest(".dock-handle") ?? node;
      capture.setPointerCapture(e.pointerId);
      active = { capture, id:e.pointerId, x:e.clientX, y:e.clientY, data };
      e.preventDefault();
    });
    node.addEventListener("pointermove", e => {
      if (active?.id !== e.pointerId || manager.locked()) return;
      travel(active.data, e.clientX - active.x, e.clientY - active.y, e);
    });
    function end(e) {
      if (active?.id !== e.pointerId) return;
      const { data } = active;
      active = null;
      finish(data, e.type !== "pointerup" || data.cancel || manager.locked(), e);
    }
    for (const event of ["pointerup", "pointercancel", "lostpointercapture"]) node.addEventListener(event, end);
    onWorkspaceEvent("keydown", e => {
      if (active && e.key === "Escape") {
        active.data.cancel = true;
        if (active.capture.hasPointerCapture(active.id)) active.capture.releasePointerCapture(active.id);
      }
    });
  }
  function enableMove(id, head, name) {
    const grip = el("button", { type:"button", class:"dock-handle", "aria-label": name + " 도크 이동",
      title: "제목을 끌어 이동 · 클릭하면 위치 선택", text: "⠿" });
    let suppress = false;
    // Turn the grip itself into the pointer target without swallowing header tools.
    const handle = el("div", { class:"dock-title", title:"끌어 이동 · 제목을 두 번 클릭해 창 분리" });
    const heading = head.querySelector("h2");
    head.prepend(handle);
    handle.append(grip, heading);
    // Pointer capture retargets a title double click to its drag handle.
    handle.ondblclick = e => {
      if (manager.locked() || suppress || e.target.closest(".dock-handle")) return;
      if (floating.active(id)) floating.attach(id);
      else floating.detach(id);
    };
    drag(handle, () => ({ moved:false, outside:floating.active(id) }), (d, dx, dy, e) => {
      if (!d.moved && Math.hypot(dx,dy) < 5) return;
      if (!d.moved) {
        d.moved = true;
        page.classList.add("placing-dock");
        boxes[id].classList.add("moving");
        visibility();
      }
      const x0 = d.outside ? e.screenX - window.screenX - (window.outerWidth-innerWidth)/2 : e.clientX;
      const y0 = d.outside ? e.screenY - window.screenY - (window.outerHeight-innerHeight) : e.clientY;
      d.drop = destination(x0, y0, id);
      ghost.hidden = !d.drop;
      if (!d.drop) return;
      const [x,y,w,h] = d.drop.rect, base = page.getBoundingClientRect();
      Object.assign(ghost.style, {left:x-base.x+"px", top:y-base.y+"px", width:w+"px", height:h+"px"});
      ghost.textContent = titles[d.drop.edge];
    }, async (d, cancel, e) => {
      if (!d.moved) return;
      suppress = true;
      setTimeout(() => { suppress = false; }, 0);
      ghost.hidden = true;
      boxes[id].classList.remove("moving");
      page.classList.remove("placing-dock");
      visibility();
      if (cancel) return;
      if (d.outside && e.view && e.clientX >= 0 && e.clientX < e.view.innerWidth &&
          e.clientY >= 0 && e.clientY < e.view.innerHeight) return;
      if (!d.outside && e.clientX >= 0 && e.clientX < innerWidth && e.clientY >= 0 && e.clientY < innerHeight) {
        const target = destination(e.clientX,e.clientY,id);
        if (target) move(id, target.edge, target.before);
        return;
      }
      const pos = await invoke("dock_cursor").catch(() => null);
      if (manager.locked() || page.hidden) return;
      if (d.outside) {
        const target = Array.isArray(pos) ? destination(pos[0],pos[1],id) : d.drop;
        if (target && floating.active(id) && !page.hidden) {
          floating.attach(id);
          move(id,target.edge,target.before);
        }
      } else {
        const point = Array.isArray(pos) ? pos.slice(2).map(Math.round) : undefined;
        floating.detach(id,{point});
      }
    });
    grip.onclick = async () => {
      if (suppress || manager.locked()) return;
      if (floating.active(id)) return floating.attach(id);
      const { openModal, closeModal } = await import("./dialogs.js");
      const edge = boxes[id].parentElement.dataset.edge;
      const action = (text, run) => el("button", { type:"button", class:"btn", text, onclick: () => { closeModal(); if (!manager.locked()) run(); } });
      const list = model.order[edge].filter(k => !boxes[k].hidden);
      const index = list.indexOf(id);
      openModal({ title: name + " 도크 배치", body: el("div", {class:"dock-choices"},
        action("별도 창으로 분리", () => floating.detach(id)),
        ...edges.map(k => action(titles[k] + "에 붙이기", () => move(id,k))),
        index > 0 && action("한 칸 앞으로", () => move(id,edge,list[index-1])),
        index < list.length-1 && action("한 칸 뒤로", () => move(id,edge,list[index+2])),
        action("크기 초기화", () => clearSize(id)),
        id !== "properties" && action("이 도크 숨기기", () => manager.toggle(id,false)),
        action("전체 배치 초기화", () => $("layout-reset").click())) });
    };
  }
  function clearSize(id) {
    if (manager.locked()) return;
    delete model.sizes[id];
    const edge = boxes[id].parentElement.dataset.edge;
    delete model.sizes[edge];
    if (edge === "bottom") $("dock-resize").ondblclick();
    refresh(); save();
  }
  function dimensions(box) {
    const bank = box.parentElement, edge = bank.dataset.edge;
    return { edge, w: box.offsetWidth, h: box.offsetHeight, side: bank.offsetWidth, top: bank.offsetHeight, bottom: bottom() };
  }
  function resize(id, d, dx, dy) {
    const { edge } = d;
    if (across(edge)) {
      if (dx) model.sizes[id] = clamp(d.w + dx, 196, Math.max(196, work.clientWidth - 20));
      if (dy && edge === "bottom") resizeBottom(d.bottom - dy);
      if (dy && edge === "top") model.sizes.top = clamp(d.top + dy, 86, Math.max(86,work.clientHeight - 220));
    } else {
      if (dx) model.sizes[edge] = clamp(d.side + (edge === "left" ? dx : -dx), 205, work.clientWidth * .56);
      if (dy) model.sizes[id] = clamp(d.h + dy, 90, Math.max(90,work.clientHeight));
    }
    refresh();
  }
  for (const panel of page.querySelectorAll("[data-dock]")) {
    const id = panel.dataset.dock, head = panel.querySelector(".panel-head");
    const name = id === "properties" ? "소스 설정" : head.querySelector("h2").textContent;
    names[id] = name;
    const box = boxes[id] = el("div", {class:"dock-cell"}, panel);
    box.dataset.cell = id;
    enableMove(id, head, name);
    for (const axis of ["x","y","xy"]) {
      const grip = el("div", { class:"cell-grip resize-" + axis, title:"끌어 크기 조절 · 두 번 클릭하면 초기화",
        tabIndex:axis === "xy" ? 0 : -1, role:"separator", "aria-label":name + " 크기 조절 · 방향키" });
      box.append(grip);
      drag(grip, () => dimensions(box), (d,dx,dy) => resize(id,d,axis.includes("x") ? dx : 0,axis.includes("y") ? dy : 0), save);
      grip.ondblclick = () => clearSize(id);
      grip.onkeydown = e => {
        const delta = {ArrowRight:[1,0],ArrowLeft:[-1,0],ArrowUp:[0,-1],ArrowDown:[0,1]}[e.key];
        if (!delta || manager.locked()) return;
        e.stopPropagation(); e.preventDefault();
        resize(id,dimensions(box),delta[0]*14,delta[1]*14); save();
      };
    }
  }
  const floating = initFloating(boxes, refresh, notify);
  const screens = $("screens"), splitGrip = $("screen-grip");
  const swap = el("button", {type:"button", class:"mode swap-views", title:"두 미리보기 위치 맞바꾸기", text:"⇄", "aria-label":"미리보기 위치 맞바꾸기"});
  $("dual").after(swap);
  function split() {
    const stacked = screens.classList.contains("stacked");
    swap.hidden = splitGrip.hidden = $("monitor-screen").hidden;
    const normal = screens.classList.contains("studio") ? .5 : screens.classList.contains("vertical") ? .294 : .706;
    const ratio = model.ratio ?? (model.swapped ? 1-normal : normal);
    screens.style.setProperty("--first", ratio + "fr");
    screens.style.setProperty("--second", (1-ratio) + "fr");
    screens.dataset.swapped = String(model.swapped);
    splitGrip.setAttribute("aria-orientation", stacked ? "horizontal" : "vertical");
    splitGrip.setAttribute("aria-valuenow", String(Math.round(ratio*100)));
  }
  function splitTo(n) { model.ratio = clamp(n, .18, .82); split(); fit(); }
  drag(splitGrip, () => ({ ratio:Number(splitGrip.getAttribute("aria-valuenow"))/100 }),
    (d,dx,dy) => splitTo(d.ratio + (screens.classList.contains("stacked") ? dy/screens.clientHeight : dx/screens.clientWidth)), save);
  splitGrip.ondblclick = () => { if (!manager.locked()) { model.ratio = null; split(); fit(); save(); } };
  splitGrip.onkeydown = e => {
    if (manager.locked() || !e.key.startsWith("Arrow")) return;
    e.preventDefault(); e.stopPropagation();
    splitTo(Number(splitGrip.getAttribute("aria-valuenow"))/100 + (["ArrowRight","ArrowDown"].includes(e.key) ? .04 : -.04)); save();
  };
  swap.onclick = () => {
    model.swapped = !model.swapped;
    if (model.ratio != null) model.ratio = 1-model.ratio;
    split(); fit(); save();
  };
  new MutationObserver(split).observe(screens, { attributes:true, attributeFilter:["class"] });
  let previousScroll;
  new MutationObserver(() => {
    const box = boxes.properties, bank = box.parentElement;
    floating.drawerChanged(drawer.hidden);
    if (!drawer.hidden && box.hidden) previousScroll = { bank, x: bank.scrollLeft, y: bank.scrollTop };
    refresh();
    if (!drawer.hidden) box.scrollIntoView({ block: "nearest", inline: "nearest" });
    else if (previousScroll) {
      previousScroll.bank.scrollTo(previousScroll.x, previousScroll.y);
      previousScroll = null;
    }
  }).observe(drawer, {attributes:true, attributeFilter:["hidden"]});
  new ResizeObserver(measure).observe(work);
  const manager = initManager({
    page, names, model:() => model, layout, notify, floating,
    refresh() { refresh(); save(); },
    load(profile) {
      model = readDocks(profile.docks);
      floating.apply(profile.floating, profile.positions);
      setLayout(profile.layout);
      arrange();
      save();
    },
  });
  arrange();
  return { refresh, restore: floating.restore, reset() { floating.reset(); model = readDocks(); arrange(); save(); } };
}
