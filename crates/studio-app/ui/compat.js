// 설정 › 플러그인·스크립트: 따로 넣은 OBS 플러그인의 목록과, OBS 스크립트(Lua·Python) 관리.
import { $, el, invoke } from "./api.js";
import { confirmBox, openModal } from "./dialogs.js";
import { createPropsForm } from "./forms.js";
import { dockControls, onDocks } from "./docks.js";

const STATE_TEXT = { loaded: "불러옴", refused: "쓸 수 없음", blocked: "막아 둠", failed: "실패", skipped: "이번에는 건너뜀" };
const SCRIPT_FILTER = "OBS 스크립트 (*.lua *.py);;모든 파일 (*.*)";

let view = null;

function say(text, isError = false) {
  const msg = $("compat-msg");
  msg.textContent = text;
  msg.classList.toggle("is-error", isError);
}

async function run(command, args = {}, done = "") {
  try {
    view = await invoke(command, args);
    draw();
    say(done);
  } catch (e) {
    say(String(e), true);
  }
}

function drawPlugins() {
  $("compat-obs").checked = view.obs_plugins;
  $("compat-plugins").replaceChildren(
    ...view.plugins.map((p) =>
      el("li", { class: "compat-row" },
        el("div", { class: "compat-main" },
          el("b", { text: p.name }),
          el("span", { class: `tag is-${p.state}`, text: STATE_TEXT[p.state] ?? p.state }),
          p.origin === "obs" ? el("span", { class: "tag", text: "OBS 폴더" }) : null,
          p.origin === "builtin" ? el("span", { class: "tag", text: "기본 포함" }) : null,
          p.state === "blocked"
            ? el("button", { class: "link", type: "button", text: "다음에 켤 때 다시 불러오기", onclick: () => run("plugin_unblock", { name: p.name }, "다음에 켤 때 다시 불러옵니다.") })
            : null),
        p.note ? el("p", { class: "hint", text: p.note }) : null)),
  );
  $("compat-plugins-empty").hidden = view.plugins.length > 0;
  const tools = $("compat-tools");
  tools.hidden = view.tools.length === 0;
  tools.replaceChildren(
    el("span", { class: "hint", text: "플러그인 도구:" }),
    ...view.tools.map((name, idx) => el("button", { class: "btn", type: "button", text: name, onclick: () => invoke("tool_run", { idx }).catch((e) => say(String(e), true)) })),
  );
  drawDocks();
  $("compat-qt").hidden = view.qt;
}

// 플러그인이 OBS 의 '독'으로 붙이는 창. 본 창의 독 자리에 붙이거나 따로 띄운다.
function drawDocks() {
  $("compat-docks").hidden = view.docks.length === 0;
  $("compat-dock-list").replaceChildren(
    ...view.docks.map((dock) =>
      el("li", { class: "compat-row" },
        el("div", { class: "compat-main" },
          el("b", { text: dock.title }),
          dockControls(dock, (next) => { view = next; draw(); say(""); }, (text) => say(text, true))))),
  );
}

function openScriptProps(idx, file) {
  const error = el("p", { class: "msg is-error" });
  const form = createPropsForm({
    load: () => invoke("script_props", { idx }),
    update: (patch) => invoke("script_update", { idx, patch }),
    click: (name) => invoke("script_button", { idx, name }),
    onError: (text) => {
      error.textContent = text;
    },
  });
  openModal({
    title: `스크립트 설정 · ${file}`,
    body: el("div", {}, form.node, error),
    buttons: [{ label: "닫기", key: true }],
    onClose: () => form.flush(),
  });
}

async function openScriptLog(idx, file) {
  let lines = [];
  try {
    lines = await invoke("script_log", { idx });
  } catch (e) {
    lines = [String(e)];
  }
  openModal({
    title: `스크립트 기록 · ${file}`,
    wide: true,
    body: el("pre", { class: "compat-log", text: lines.length ? lines.join("\n") : "남긴 기록이 없습니다." }),
    buttons: [{ label: "닫기", key: true }],
  });
}

/** OBS 스크립트의 설명에는 HTML 이 섞여 있다. 글자만 남긴다. 따로 읽기만 하는 문서라 그 안의 것은 실행되지 않는다. */
function plain(html) {
  const doc = new DOMParser().parseFromString(String(html).replace(/<br\s*\/?>/gi, "\n"), "text/html");
  for (const node of doc.querySelectorAll("script, style")) node.remove();
  return doc.body.textContent.trim();
}

function drawScripts() {
  $("compat-python").value = view.python_dir;
  $("compat-python-state").textContent = view.python_ready ? "Python 사용 중" : view.python_dir ? "Python 을 불러오지 못했습니다" : "정하지 않음 (Lua 스크립트만 돕니다)";
  $("compat-scripts").replaceChildren(
    ...view.scripts.map((sc, idx) =>
      el("li", { class: "compat-row" },
        el("div", { class: "compat-main" },
          el("b", { text: sc.file, title: sc.path }),
          el("span", { class: `tag is-${sc.loaded ? "loaded" : "failed"}`, text: sc.loaded ? "도는 중" : "오류" }),
          el("span", { class: "tag", text: sc.lang === "python" ? "Python" : "Lua" }),
          el("span", { class: "compat-actions" },
            el("button", { class: "btn", type: "button", text: "설정", onclick: () => openScriptProps(idx, sc.file) }),
            el("button", { class: "btn", type: "button", text: "다시 불러오기", onclick: () => run("script_reload", { idx }, "다시 불러왔습니다.") }),
            el("button", { class: "btn", type: "button", text: "기록", onclick: () => openScriptLog(idx, sc.file) }),
            el("button", { class: "btn btn-danger", type: "button", text: "빼기", onclick: async () => {
              if (await confirmBox("스크립트 빼기", `'${sc.file}' 을(를) 목록에서 뺍니다. 파일은 지우지 않습니다.`, "빼기")) run("script_remove", { idx }, "스크립트를 뺐습니다.");
            } }))),
        sc.description ? el("p", { class: "hint compat-desc", text: plain(sc.description) }) : null)),
  );
  $("compat-scripts-empty").hidden = view.scripts.length > 0;
}

function draw() {
  if (!view) return;
  drawPlugins();
  drawScripts();
}

/** 설정 화면을 열 때 부른다. */
export async function loadCompat() {
  try {
    view = await invoke("compat_state");
    draw();
  } catch (e) {
    say(String(e), true);
  }
}

export function initCompat() {
  // 사용자가 독을 끌어서 떼거나 닫으면 여기 목록도 따라간다.
  onDocks((docks) => {
    if (!view) return;
    view.docks = docks;
    drawDocks();
  });
  $("compat-open").addEventListener("click", () => invoke("plugins_open").catch((e) => say(String(e), true)));
  $("compat-obs").addEventListener("change", (e) => run("plugins_obs", { on: e.target.checked }, "다음에 켤 때부터 적용됩니다."));
  $("compat-script-add").addEventListener("click", async () => {
    const path = await invoke("pick_file", { filter: SCRIPT_FILTER, save: false, name: "", dir: null }).catch(() => null);
    if (path) run("script_add", { path }, "스크립트를 넣었습니다.");
  });
  $("compat-python-pick").addEventListener("click", async () => {
    const dir = await invoke("pick_folder", { title: "Python 설치 폴더 (python3xx.dll 이 있는 곳)" }).catch(() => null);
    if (dir) run("python_set", { dir }, "Python 을 불러왔습니다.");
  });
}
