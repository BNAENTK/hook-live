import { $, bindDockEvents, floatingPanels, invoke, listen } from "./api.js";

const KEY = "studio-floating-v1";
export function readFloating(raw, ids) {
  return new Set(Array.isArray(raw) ? raw.filter(id => ids.includes(id)) : []);
}

// The hidden native window and the opener share the same WebView2 environment.
// Keep the real panel in its original cell until the new document is ready.
export function initFloating(boxes, refresh, notify) {
  const windows = new Map();
  let wanted = new Set();
  try { wanted = readFloating(JSON.parse(localStorage.getItem(KEY)), Object.keys(boxes)); } catch {}
  const save = () => {
    try { localStorage.setItem(KEY, JSON.stringify([...wanted])); } catch {}
  };
  const native = (id, action, options = {}) => invoke("dock_window", { id, action, ...options });
  const active = id => floatingPanels.has(id);
  const theme = doc => {
    doc.documentElement.classList.toggle("dark", document.documentElement.classList.contains("dark"));
    doc.documentElement.style.cssText = document.documentElement.style.cssText;
  };
  new MutationObserver(() => {
    for (const panel of floatingPanels.values()) theme(panel.ownerDocument);
  }).observe(document.documentElement, { attributes: true, attributeFilter: ["class", "style"] });

  function attach(id, keep = false) {
    const entry = windows.get(id);
    if (!keep) { wanted.delete(id); save(); }
    if (!entry) return;
    windows.delete(id);
    clearInterval(entry.timer);
    entry.unbind?.();
    const panel = floatingPanels.get(id);
    if (panel) {
      floatingPanels.delete(id);
      boxes[id].prepend(panel);
      panel.querySelector(".dock-title").title = "끌어 이동 · 제목을 두 번 클릭해 창 분리";
      if (!keep && $("page-live").classList.contains("focus-preview")) $("focus-preview").click();
      if (!keep && boxes[id].parentElement.dataset.edge === "right" && $("page-live").classList.contains("side-closed")) {
        $("panel-toggle").click();
      }
      refresh();
      if (!keep && !boxes[id].hidden) boxes[id].scrollIntoView({ block: "nearest", inline: "nearest" });
    }
    native(id, "attach").catch(() => { if (!entry.child.closed) entry.child.close(); });
  }

  function failed(id, entry) {
    if (windows.get(id) !== entry) return;
    attach(id);
    notify("별도 창을 열 수 없어 본창에 도크를 유지했습니다.");
  }

  function detach(id, options = {}) {
    const box = boxes[id];
    if (!box || windows.has(id)) return;
    const panel = box.querySelector("[data-dock]");
    if (!panel || panel.hidden) return;
    const url = new URL("dock.html?id=" + id, location.href);
    const child = window.open(url.href, "_blank", "popup");
    if (!child) {
      wanted.delete(id); save();
      notify("별도 창을 열지 못했습니다. 도크 메뉴에서 다시 시도하세요.");
      return;
    }
    const entry = { child, timer: 0, options };
    windows.set(id, entry);
    const until = performance.now() + 12000;
    entry.timer = setInterval(() => {
      if (child.closed || performance.now() > until) return failed(id, entry);
      try {
        const doc = child.document;
        if (doc.URL !== url.href || doc.readyState !== "complete") return;
        const host = doc.getElementById("dock-host");
        if (!host) return failed(id, entry);
        clearInterval(entry.timer);
        theme(doc);
        doc.body.inert = !$("modal").hidden;
        host.dataset.cell = id;
        doc.getElementById("reattach").onclick = () => attach(id);
        entry.unbind = bindDockEvents(doc);
        floatingPanels.set(id, panel);
        host.append(panel);
        panel.querySelector(".dock-title").title = "본창으로 끌어서 배치 · 두 번 클릭해 다시 붙이기";
        wanted.add(id);
        save();
        refresh();
        native(id, "show", entry.options).catch(() => failed(id, entry));
        // Also recover if a popup is reloaded or destroyed outside the usual close handler.
        entry.timer = setInterval(() => {
          if (child.closed || child.document !== doc) attach(id);
        }, 750);
      } catch { failed(id, entry); }
    }, 50);
  }

  const ready = listen("dock-attach", event => attach(event.payload));
  function restore() {
    Promise.resolve(ready).then(() => {
      for (const id of wanted) detach(id);
    });
  }
  function drawerChanged(hidden) {
    if (hidden) attach("properties", true);
    else if (wanted.has("properties")) detach("properties");
  }
  function reset() {
    wanted.clear(); save();
    for (const id of [...windows.keys()]) attach(id);
  }
  function apply(ids, positions) {
    wanted = readFloating(ids, Object.keys(boxes));
    for (const id of [...windows.keys()]) if (!wanted.has(id)) attach(id);
    for (const id of wanted) {
      const bounds = positions?.[id];
      if (active(id)) {
        if (bounds) native(id, "layout", { bounds }).catch(() => notify("별도 창 위치를 복원하지 못했습니다."));
      } else if (windows.has(id)) windows.get(id).options = { bounds };
      else detach(id, { bounds });
    }
    save();
  }
  const locate = id => native(id, "locate").catch(() => notify("도크 창을 찾지 못했습니다."));
  return { detach, attach, active, drawerChanged, restore, reset, apply, locate, ids: () => [...wanted] };
}
