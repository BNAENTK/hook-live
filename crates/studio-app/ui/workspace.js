// 방송 화면 배치. 네이티브 미리보기 위로 웹 요소를 덮지 않는다.
import { $ } from "./api.js";
import { initDocks } from "./workspace-docks.js";

export function dockSize(height, preferred) {
  const max = Math.max(112, Math.min(480, height - 410));
  const min = Math.min(144, max);
  const normal = Math.round(height * 0.225);
  const value = Math.max(min, Math.min(max, preferred ?? normal));
  return { min, max, value };
}

export function initWorkspace(refit, visibility = () => {}, notify = () => {}) {
  const page = $("page-live");
  const grip = $("dock-resize");
  const side = $("panel-toggle");
  const key = "studio-layout-v1";
  let saved;
  try { saved = JSON.parse(localStorage.getItem(key)); } catch { /* 기본 배치 */ }
  let preferred = Number.isInteger(saved?.height) ? saved.height : null;
  let collapsed = saved?.collapsed === true;
  const focus = $("focus-preview");
  function focusPreview(on) {
    page.classList.toggle("focus-preview", on);
    focus.setAttribute("aria-pressed", String(on));
    focus.textContent = on ? "배치 복귀" : "화면 집중";
    focus.title = on ? "작업 패널을 다시 표시합니다" : "모든 도크를 접어 미리보기를 확대합니다";
    docks.refresh();
    requestAnimationFrame(refit);
  }
  focus.onclick = () => focusPreview(!page.classList.contains("focus-preview"));
  let drag;
  let size;
  function persist() {
    try { localStorage.setItem(key, JSON.stringify({ height: preferred, collapsed })); } catch { /* 현재 창에만 적용 */ }
  }
  function measure() {
    if (!page.clientHeight) return;
    size = dockSize(page.clientHeight, preferred);
    page.style.setProperty("--dock-height", size.value + "px");
    for (const [name, n] of [["min", size.min], ["max", size.max], ["now", size.value]]) {
      grip.setAttribute("aria-value" + name, String(n));
    }
    $("dock-less").disabled = size.value === size.min;
    $("dock-more").disabled = size.value === size.max;
  }
  function apply() {
    page.classList.toggle("side-closed", collapsed);
    side.setAttribute("aria-expanded", String(!collapsed));
    side.title = collapsed ? "오른쪽 패널 펼치기" : "오른쪽 패널 접기";
    side.setAttribute("aria-label", side.title);
    measure();
    docks.refresh();
    requestAnimationFrame(refit);
  }
  function resize(height) {
    if (page.classList.contains("layout-locked")) return;
    preferred = dockSize(page.clientHeight, height).value;
    measure();
    if (!drag) persist();
  }
  grip.onpointerdown = e => {
    if (e.button !== 0 || !e.isPrimary || page.classList.contains("layout-locked")) return;
    grip.setPointerCapture(e.pointerId);
    drag = { id: e.pointerId, y: e.clientY, height: size.value };
  };
  grip.onpointermove = e => {
    if (drag?.id === e.pointerId) resize(drag.height + drag.y - e.clientY);
  };
  grip.onlostpointercapture = () => { drag = null; persist(); };
  grip.ondblclick = () => {
    if (page.classList.contains("layout-locked")) return;
    preferred = null; measure(); persist();
  };
  grip.onkeydown = e => {
    const delta = e.shiftKey ? 40 : 12;
    const to = { ArrowUp: size.value + delta, ArrowDown: size.value - delta, Home: size.min, End: size.max };
    if (!Object.hasOwn(to, e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    resize(to[e.key]);
  };
  $("dock-less").onclick = () => resize(size.value - 32);
  $("dock-more").onclick = () => resize(size.value + 32);
  side.onclick = () => { collapsed = !collapsed; apply(); persist(); };
  const docks = initDocks({
    page, refit, visibility, notify,
    bottom: () => size.value,
    layout: () => ({ height: preferred, collapsed }),
    setLayout: value => {
      preferred = Number.isInteger(value?.height) ? value.height : null;
      collapsed = value?.collapsed === true;
      if (page.classList.contains("focus-preview")) focusPreview(false);
      apply(); persist();
    },
    resizeBottom: resize,
    expand: () => { collapsed = false; apply(); persist(); },
  });
  $("layout-reset").onclick = () => {
    if (page.classList.contains("layout-locked")) return;
    preferred = null;
    collapsed = false;
    $("arrange").scrollLeft = 0;
    docks.reset();
    apply();
    persist();
  };
  new ResizeObserver(measure).observe(page);
  apply();

  const tools = $("arrange");
  const back = $("tools-back"), next = $("tools-next");
  function overflow() {
    if (!tools.clientWidth) return;
    const available = tools.clientWidth + back.offsetWidth + next.offsetWidth;
    back.hidden = next.hidden = tools.scrollWidth <= available + 1;
    back.disabled = tools.scrollLeft < 1;
    next.disabled = tools.scrollLeft + tools.clientWidth >= tools.scrollWidth - 1;
  }
  back.onclick = () => tools.scrollBy(-240, 0);
  next.onclick = () => tools.scrollBy(240, 0);
  tools.addEventListener("scroll", overflow);
  tools.addEventListener("wheel", e => {
    if (e.ctrlKey || !e.deltaY || tools.clientWidth >= tools.scrollWidth) return;
    e.preventDefault();
    tools.scrollLeft += e.deltaY;
  }, { passive: false });
  new ResizeObserver(overflow).observe(tools);
  new MutationObserver(overflow).observe(tools, { childList: true, attributes: true, attributeFilter: ["hidden"], subtree: true });
  return docks.restore;
}
