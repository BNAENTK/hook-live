// 엔진 명령 호출과 화면 요소를 만드는 작은 도구.
export const { invoke } = window.__TAURI__.core;
export const { listen } = window.__TAURI__.event;

// Controls move with their original listeners. Commands always use the main Tauri bridge.
export const floatingPanels = new Map();
export function $(id) {
  const local = document.getElementById(id);
  if (local) return local;
  for (const panel of floatingPanels.values()) {
    const child = panel.ownerDocument.getElementById(id);
    if (child) return child;
  }
  return null;
}

const handlers = [];
export function onWorkspaceEvent(type, callback, capture = false) {
  handlers.push([type, callback, capture]);
  document.addEventListener(type, callback, capture);
}

export function bindDockEvents(doc) {
  for (const args of handlers) doc.addEventListener(...args);
  return () => { for (const args of handlers) doc.removeEventListener(...args); };
}

/** 요소를 만든다. `on...` 은 이벤트, `class`/`text` 는 줄임말, 나머지는 속성이다. */
export function el(tag, props = {}, ...kids) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    // 값은 min·max 같은 범위가 정해진 뒤에 넣어야 잘리지 않는다.
    if (key === "value") continue;
    if (key === "class") node.className = value;
    else if (key === "text") node.textContent = value;
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (key in node && key !== "list") node[key] = value;
    else node.setAttribute(key, value === true ? "" : value);
  }
  for (const kid of kids.flat()) {
    if (kid !== null && kid !== undefined && kid !== false) node.append(kid);
  }
  if (props.value !== undefined && props.value !== null) node.value = props.value;
  return node;
}

/** 마지막 호출만 `ms` 뒤에 실행한다. */
export function debounce(fn, ms) {
  let timer = 0;
  return (...args) => {
    clearTimeout(timer);
    timer = setTimeout(() => fn(...args), ms);
  };
}
