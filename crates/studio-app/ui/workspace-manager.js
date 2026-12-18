import { $, el, invoke } from "./api.js";

const KEY = "studio-workspaces-v1";
const edges = { left: "왼쪽", top: "위쪽", right: "오른쪽", bottom: "아래쪽" };

export function readWorkspaces(data) {
  const profiles = [];
  if (Array.isArray(data?.profiles)) for (const p of data.profiles) {
    if (typeof p?.name !== "string" || !p.name.trim() || p.name.length > 32 ||
        !p.docks?.order || profiles.some(v => v.name === p.name)) continue;
    const positions = {};
    for (const [id, b] of Object.entries(p.positions ?? {})) {
      if (b && [b.x,b.y,b.w,b.h].every(n => Number.isInteger(n) && Math.abs(n) < 2147483648) &&
          b.w > 0 && b.h > 0 && id !== "__proto__") positions[id] = {x:b.x, y:b.y, w:b.w, h:b.h};
    }
    profiles.push({name:p.name, docks:p.docks, layout:p.layout, floating:p.floating, positions});
  }
  return { profiles, manual: data?.manual === true, auto: data?.auto === true };
}

export function initManager({ page, names, model, refresh, floating, layout, load, notify }) {
  let data;
  try { data = JSON.parse(localStorage.getItem(KEY)); } catch {}
  const prefs = readWorkspaces(data);
  const button = $("manage-docks");
  const locked = () => prefs.manual || (prefs.auto && page.classList.contains("output-active"));
  function persist() {
    try { localStorage.setItem(KEY, JSON.stringify(prefs)); return true; }
    catch { notify("저장 공간을 확인하세요. 변경 사항은 이번 실행에서만 유지됩니다."); return false; }
  }
  function updateLock() {
    const on = locked();
    page.classList.toggle("layout-locked", on);
    button.textContent = on ? "도크 잠김" : "도크";
    $("layout-reset").disabled = on;
    $("panel-toggle").disabled = on;
    $("dock-resize").tabIndex = $("screen-grip").tabIndex = on ? -1 : 0;
    for (const node of page.querySelectorAll(".dock-handle, .swap-views")) node.disabled = on;
  }
  new MutationObserver(() => {
    if (page.classList.contains("layout-locked") !== locked()) updateLock();
  }).observe(page, {attributes:true, attributeFilter:["class"]});
  updateLock();

  function toggle(id, show) {
    if (locked() || id === "properties") return;
    const m = model();
    m.hidden = m.hidden.filter(k => k !== id);
    if (!show) m.hidden.push(id);
    else {
      if (page.classList.contains("focus-preview")) $("focus-preview").click();
      if (m.order.right.includes(id) && page.classList.contains("side-closed")) $("panel-toggle").click();
    }
    refresh();
  }

  button.onclick = async () => {
    const { openModal, closeModal } = await import("./dialogs.js");
    const body = el("div", {class:"workspace-manager"});
    const status = el("p", {class:"hint",role:"status"});
    const action = (text, run, disabled = false, label = text) =>
      el("button", { type:"button", class:"btn", text, disabled, "aria-label":label, onclick:run });
    const check = (label, checked, run, disabled = false) => el("label", {class:"check"},
      el("input", { type:"checkbox", checked, disabled, onchange:e => run(e.target.checked) }), label);
    const input = el("input", {type:"text", maxLength:32, placeholder:"예) 게임 방송 · 듀얼 모니터", "aria-label":"배치 이름"});
    const select = el("select", {"aria-label":"저장한 배치"});
    let deleting = "";
    async function storeProfile() {
      const name = input.value.trim();
      if (!name) { status.textContent = "배치 이름을 입력하세요."; input.focus(); return; }
      if (prefs.profiles.some(p => p.name === name)) { status.textContent = "같은 이름이 있습니다. 다른 이름을 입력하세요."; return; }
      const positions = await invoke("dock_positions").catch(() => null);
      if (!positions) { status.textContent = "창 위치를 확인할 수 없어 저장하지 않았습니다."; return; }
      if (prefs.profiles.some(p => p.name === name)) return;
      prefs.profiles.push({name, docks:structuredClone(model()), layout:layout(), floating:floating.ids(), positions});
      input.value = "";
      status.textContent = persist() ? "현재 배치를 저장했습니다." : "이번 실행에서만 저장했습니다.";
      draw(name);
    }
    input.onkeydown = e => { if (e.key === "Enter" && !e.isComposing) storeProfile(); };
    function draw(selected = select.value) {
      const on = locked(), m = model();
      const update = () => { persist(); updateLock(); draw(); };
      const rows = Object.entries(names).map(([id,name]) => {
        const edge = Object.keys(edges).find(k => m.order[k].includes(id));
        const out = floating.active(id), closed = id === "properties" && $("drawer").hidden;
        const hidden = m.hidden.includes(id);
        const run = cb => () => { closeModal(); cb(); };
        const label = out ? "별도 창" : closed ? "소스 선택 시" : hidden ? "숨김" :
          edge === "right" && page.classList.contains("side-closed") ? "접힘" : edges[edge];
        return el("div", {class:"workspace-row"},
          check(name, !hidden && !closed, v => { toggle(id,v); draw(); }, on || out || id === "properties"),
          el("span", {class:"hint",text:label}),
          out && action("창 찾기", run(() => floating.locate(id)), false, name+" 창 찾기"),
          action(out ? "붙이기" : "창 분리", run(() => { if (!locked()) out ? floating.attach(id) : floating.detach(id); }),
            on || closed || hidden, name + (out ? " 붙이기" : " 창 분리")));
      });
      select.replaceChildren(...prefs.profiles.map(p => el("option", {value:p.name, text:p.name})));
      if (prefs.profiles.some(p => p.name === selected)) select.value = selected;
      const current = prefs.profiles.find(p => p.name === select.value);
      select.onchange = () => { deleting = ""; draw(); };
      select.disabled = !current;
      if (!current) select.append(el("option", {text:"저장한 배치 없음",value:""}));
      body.replaceChildren(
        el("div", {class:"workspace-flags"},
          check("본창 배치 잠금", prefs.manual, v => { prefs.manual=v; update(); }),
          check("송출·녹화 중 자동 잠금", prefs.auto, v => { prefs.auto=v; update(); }),
          check("양옆 도크 전체 높이", m.fullHeight, v => { if (!locked()) { m.fullHeight=v; refresh(); } }, on)),
        el("p", {class:"hint",text:on ? "배치가 잠겼습니다. 방송 조작과 별도 창의 이동·닫기는 계속 사용할 수 있습니다." :
          "체크를 해제하면 도크만 숨겨집니다. 소스와 방송 출력은 그대로 유지됩니다."}),
        el("div", {class:"workspace-list"}, rows),
        el("h3",{text:"내 배치"}),
        el("div",{class:"workspace-row"}, input, action("현재 배치 저장",storeProfile)),
        el("div",{class:"workspace-row"}, select,
          action("불러오기", () => { if (current && !locked()) { closeModal(); load(current); } }, !current || on),
          action(current && deleting===current.name ? "삭제 확인" : "삭제", () => {
            if (!current) return;
            if (deleting !== current.name) { deleting = current.name; draw(); return; }
            prefs.profiles.splice(prefs.profiles.indexOf(current),1);
            deleting = ""; persist(); status.textContent="저장한 배치를 삭제했습니다."; draw();
          }, !current)), status);
    }
    draw();
    const watcher = new MutationObserver(() => draw());
    watcher.observe(page,{attributes:true,attributeFilter:["class"]});
    openModal({title:"도크 및 배치",body,wide:true,onClose:()=>watcher.disconnect(),
      buttons:[{label:"닫기",key:true}]});
  };
  return { locked, toggle };
}
