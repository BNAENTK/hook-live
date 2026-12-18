import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

// api.js binds Tauri at import time. The size calculation itself needs no browser.
globalThis.window = { __TAURI__: { core: {}, event: {} } };
const { dockSize } = await import("../crates/studio-app/ui/workspace.js");
const { readDocks, placeDock } = await import("../crates/studio-app/ui/workspace-docks.js");
const { readFloating } = await import("../crates/studio-app/ui/floating.js");
const { readWorkspaces } = await import("../crates/studio-app/ui/workspace-manager.js");
delete globalThis.window;

test("기존 배치는 잠금이나 숨김을 강제하지 않고 잘못된 도크는 숨김에서 제외한다", () => {
  assert.deepEqual(readWorkspaces(null), {manual:false, auto:false, profiles:[]});
  assert.deepEqual(readDocks().hidden, []);
  assert.equal(readDocks().fullHeight, false);
  const model = readDocks({ hidden:["channels", "channels", "invalid", "properties"], fullHeight:true });
  assert.deepEqual(model.hidden, ["channels"]);
  assert.deepEqual(readDocks(JSON.parse(JSON.stringify(model))), model);
});

test("저장 배치는 중복 이름과 잘못된 창 크기를 무시하고 왼쪽 모니터 위치를 복원한다", () => {
  const bounds = { x:-1720, y:90, w:550, h:340 };
  const p = { name:"게임", docks:readDocks(), positions:{ mixer:bounds, scenes:{...bounds,w:-10} } };
  const result = readWorkspaces({profiles:[null, p, p, {...p,name:" "}, {name:"누락"}], manual:"false", auto:true});
  assert.equal(result.profiles.length, 1);
  assert.deepEqual(result.profiles[0].positions, {mixer:bounds});
  assert.equal(result.manual, false);
  assert.equal(result.auto, true);
});

test("분리 창은 방송 화면의 도크만 한 번씩 복원하며 본창 배치 순서를 보존한다", async () => {
  const html = await readFile(new URL("../crates/studio-app/ui/index.html", import.meta.url), "utf8");
  const ids = [...html.matchAll(/data-dock="([^"]+)"/g)].map(m => m[1]);
  assert.deepEqual(ids.sort(), Object.values(readDocks().order).flat().sort());
  assert.deepEqual([...readFloating([...ids, "sources", "main", "bad", null], ids)], ids);
  assert.equal(readFloating({ id: "properties" }, ids).size, 0);
  const child = await readFile(new URL("../crates/studio-app/ui/dock.html", import.meta.url), "utf8");
  assert.ok(child.includes('id="reattach"') && child.includes('id="dock-host"'));
  assert.ok(!child.includes('src="app.js"'));
});

test("이동한 도크는 한 번만 복원하고 빠진 도크를 기본 위치에 보충한다", () => {
  const state = readDocks({
    order: { left: ["properties", "properties", "other"], top: false, bottom: ["properties", "sources"] },
    sizes: { right: 9999, sources: 1, properties: NaN, unknown: 100 }, ratio: 0, swapped: "true",
  });
  assert.deepEqual(state.order.left, ["properties"]);
  assert.deepEqual(state.order.bottom, ["sources", "scenes", "mixer"]);
  assert.deepEqual(Object.values(state.order).flat().sort(), Object.values(readDocks().order).flat().sort());
  assert.deepEqual(state.sizes, { right: 2400, sources: 84 });
  assert.equal(state.ratio, 0.18);
  assert.equal(state.swapped, false);
  assert.equal(readDocks({ratio: 2}).ratio, 0.82);
});

test("도크 순서를 바꾸면 크기를 유지하고 다른 쪽에 붙이면 새 공간에 맞춘다", () => {
  const state = readDocks({ sizes: { sources: 302, right: 354 }, ratio: .6, swapped: true });
  placeDock(state, "sources", "bottom", "scenes");
  assert.deepEqual(state.order.bottom, ["sources", "scenes", "mixer"]);
  assert.equal(state.sizes.sources, 302);
  placeDock(state, "sources", "left");
  placeDock(state, "scenes", "left", "sources");
  assert.deepEqual(state.order.left, ["scenes", "sources"]);
  assert.deepEqual(state.order.bottom, ["mixer"]);
  assert.deepEqual(state.sizes, { right: 354 });
  const saved = JSON.stringify(state);
  placeDock(state, "missing", "top");
  placeDock(state, "sources", "unknown");
  placeDock(state, "scenes", "left", "scenes");
  assert.deepEqual(readDocks(JSON.parse(saved)), state);
});

test("하단 패널 높이는 작은 창에서 편집 영역을 남기고 큰 창에서도 상한을 지킨다", () => {
  assert.equal(dockSize(800).value, 180);
  assert.equal(dockSize(620, 420).value, 210);
  assert.equal(dockSize(1080, 420).value, 420);
  assert.equal(dockSize(2160, 1200).value, 480);
  for (const h of [380, 520, 620, 720, 800, 1080, 1440]) {
    const { min, max } = dockSize(h);
    assert.ok(min > 0 && min <= max);
    assert.equal(dockSize(h, -100).value, min);
    assert.equal(dockSize(h, 5000).value, max);
  }
});

test("출력 제어는 화면 집중으로 접히는 영역 밖에 하나씩 있다", async () => {
  const html = await readFile(new URL("../crates/studio-app/ui/index.html", import.meta.url), "utf8");
  const top = html.slice(html.indexOf('id="page-live"'), html.indexOf('<div class="work">'));
  for (const id of ["channel-bar", "inspect", "btn-rec", "rec-layout", "btn-live"]) {
    assert.ok(top.includes('id="' + id + '"'), id);
    assert.equal(html.split('id="' + id + '"').length, 2, id);
  }
  assert.ok(html.includes('aria-controls="studio-dock"'));
  assert.ok(html.includes('id="studio-dock"'));
});
