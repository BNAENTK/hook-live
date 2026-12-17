// 장면 묶음을 불러온 뒤 "없는 파일" 창.
// 그림·영상·슬라이드 쇼처럼 파일을 쓰는 소스가 그 파일을 찾지 못하면, 새 자리를 받아 바꿔 준다.
// 하나를 찾아 주면 같은 폴더에서 나머지도 찾아본다(폴더째 옮긴 경우가 가장 흔하다).
import { el, invoke } from "./api.js";
import { openModal } from "./dialogs.js";
import { app, baseName, dirName } from "./shared.js";

/**
 * 없는 파일이 있으면 창을 띄운다. `always` 가 참이면 없을 때도 알려 준다(설정에서 직접 눌렀을 때).
 */
export async function checkMissing(always = false) {
  let list;
  try {
    list = await invoke("missing_files");
  } catch (e) {
    if (always) app.fail(e);
    return;
  }
  if (!list.length) {
    if (always) app.say("없는 파일이 없습니다.");
    return;
  }

  const rows = list.map((m) => ({ ...m, new_path: "" }));
  const body = el("tbody");
  const summary = el("p", { class: "hint", role: "status", "aria-live": "polite" });
  const error = el("p", { class: "msg is-error" });

  function draw() {
    body.replaceChildren(...rows.map((row) =>
      el("tr", {},
        el("td", { text: row.source, title: row.source }),
        el("td", { class: "path", text: row.path, title: row.path }),
        el("td", { class: "path", text: row.new_path || "찾지 못함", title: row.new_path || "" }),
        el("td", {},
          el("button", { class: "btn btn-small", type: "button", text: "찾기", onclick: () => browse(row) }),
          row.new_path ? el("button", { class: "btn btn-small", type: "button", text: "지우기", onclick: () => { row.new_path = ""; draw(); } }) : null),
      )));
    const found = rows.filter((r) => r.new_path).length;
    summary.textContent = `없는 파일 ${rows.length}개 가운데 ${found}개의 새 자리를 찾았습니다.`;
  }

  // `folder` 에서 아직 못 찾은 파일들을 이름으로 찾아 채운다. 찾은 개수를 돌려준다.
  async function searchIn(folder) {
    const paths = rows.filter((r) => !r.new_path).map((r) => r.path);
    if (!paths.length) return 0;
    const found = await invoke("missing_search", { folder, paths });
    for (const hit of found) {
      for (const row of rows) {
        if (!row.new_path && row.path === hit.path) row.new_path = hit.new_path;
      }
    }
    return found.length;
  }

  async function browse(row) {
    try {
      const picked = await invoke("pick_file", { filter: "", save: false, name: baseName(row.path), dir: null });
      if (!picked) return;
      // 같은 파일을 여러 소스가 쓰면 한꺼번에 바꾼다.
      for (const other of rows) {
        if (other.path === row.path) other.new_path = picked;
      }
      await searchIn(dirName(picked));
      error.textContent = "";
    } catch (e) {
      error.textContent = String(e);
    }
    draw();
  }

  async function browseFolder() {
    try {
      const folder = await invoke("pick_folder", { title: "없는 파일이 들어 있는 폴더" });
      if (!folder) return;
      const found = await searchIn(folder);
      error.textContent = found ? "" : "그 폴더와 바로 아래 폴더에서 이름이 같은 파일을 찾지 못했습니다.";
    } catch (e) {
      error.textContent = String(e);
    }
    draw();
  }

  draw();
  openModal({
    title: "없는 파일",
    wide: true,
    body: el("div", {},
      el("p", { class: "note", text: "장면 묶음에서 쓰는 파일 가운데 찾을 수 없는 것이 있습니다. 새 자리를 알려 주면 소스의 설정을 바꿔 줍니다. 그대로 두어도 방송은 되지만 그 소스는 비어 보입니다." }),
      el("div", { class: "missing-wrap" },
        el("table", { class: "missing" },
          el("thead", {}, el("tr", {}, el("th", { text: "소스" }), el("th", { text: "없는 파일" }), el("th", { text: "새 자리" }), el("th", { text: "" }))),
          body)),
      el("div", { class: "row row-gap" },
        el("button", { class: "btn", type: "button", text: "폴더에서 한꺼번에 찾기", onclick: browseFolder }),
        summary),
      error,
    ),
    buttons: [
      { label: "나중에" },
      {
        label: "바꾸기", key: true,
        run: async () => {
          const fixes = rows.filter((r) => r.new_path).map(({ source, path, new_path }) => ({ source, path, new_path }));
          if (!fixes.length) {
            error.textContent = "새 자리를 찾은 파일이 없습니다. '찾기'나 '폴더에서 한꺼번에 찾기'를 눌러 주세요.";
            return false;
          }
          if (!(await app.call("missing_replace", { fixes }))) return false;
          app.say(`파일 ${fixes.length}개의 자리를 바꿨습니다.`);
        },
      },
    ],
  });
}
