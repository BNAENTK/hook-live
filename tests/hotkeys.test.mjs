// node --test tests/hotkeys.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import {
  canonical, comboOf, combosOf, filterRows, isPair, isToggle, migrateSaved, overlapsOf, restLabel,
} from "../crates/studio-app/ui/hotkey-logic.js";

const key = (code, mods = {}) => ({ code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });

test("누른 키를 엔진이 아는 이름으로 적는다", () => {
  assert.equal(comboOf(key("KeyA", { ctrlKey: true })), "Ctrl+A");
  assert.equal(comboOf(key("F9", { ctrlKey: true, shiftKey: true })), "Ctrl+Shift+F9");
  assert.equal(comboOf(key("Digit3", { altKey: true })), "Alt+3");
  assert.equal(comboOf(key("ArrowLeft", { ctrlKey: true, altKey: true })), "Ctrl+Alt+Left");
  assert.equal(comboOf(key("NumpadAdd")), "NumAdd");
  assert.equal(comboOf(key("Numpad5")), "Num5");
  assert.equal(comboOf(key("Backslash", { ctrlKey: true })), "Ctrl+\\");
  assert.equal(comboOf(key("F24")), "F24");
});

test("글자 키는 조합 키 없이 단축키가 되지 않는다", () => {
  assert.equal(comboOf(key("KeyA")), null);
  assert.equal(comboOf(key("Space")), null);
  assert.equal(comboOf(key("Enter")), null);
  // 눌러서 말하기는 글자 키 하나도 받는다.
  assert.equal(comboOf(key("KeyV"), true), "V");
  // 기능 키, 숫자판, Pause 는 혼자서도 된다.
  assert.equal(comboOf(key("F5")), "F5");
  assert.equal(comboOf(key("Pause")), "Pause");
  // 조합 키만 누른 상태와 모르는 키는 받지 않는다.
  assert.equal(comboOf(key("ControlLeft", { ctrlKey: true })), null);
  assert.equal(comboOf(key("F25")), null);
  assert.equal(comboOf(key("IntlRo", { ctrlKey: true })), null);
});

test("조합 키의 순서가 달라도 같은 키로 본다", () => {
  assert.equal(canonical("Shift+Ctrl+F9"), "Ctrl+Shift+F9");
  assert.equal(canonical(" Win + Alt + A "), "Alt+Win+A");
  assert.equal(canonical("Ctrl+"), "");
  assert.equal(canonical(""), "");
  assert.deepEqual(combosOf("F9"), ["F9"]);
  assert.deepEqual(combosOf(["Ctrl+Shift+A", "Shift+Ctrl+A", "", " F2 "]), ["Ctrl+Shift+A", "F2"]);
  assert.deepEqual(combosOf(undefined), []);
});

test("같은 키가 걸린 동작을 찾는다", () => {
  const binds = {
    record_start: ["Ctrl+F9", "F8"],
    record_stop: ["Ctrl+F9"],
    screenshot: ["F8"],
    replay_save: ["Shift+Ctrl+F1"],
    stats_reset: ["Ctrl+Shift+F1"],
    transition: ["F10"],
  };
  assert.deepEqual(overlapsOf(binds), {
    "Ctrl+F9": ["record_start", "record_stop"],
    F8: ["record_start", "screenshot"],
    "Ctrl+Shift+F1": ["replay_save", "stats_reset"],
  });
  assert.deepEqual(overlapsOf({}), {});
});

test("켜기·끄기 짝에 건 같은 키는 토글이고, 그 밖의 겹침은 겹침이다", () => {
  assert.ok(isPair("record_start", "record_stop"));
  assert.ok(isPair("audio_mute:abc", "audio_unmute:abc"));
  assert.ok(isPair("item_show:s1:3", "item_hide:s1:3"));
  // 대상이 다르면 짝이 아니다.
  assert.ok(!isPair("audio_mute:abc", "audio_unmute:xyz"));
  assert.ok(!isPair("record_start", "stream_stop"));
  assert.ok(!isPair("record_start", "record_start"));

  assert.ok(isToggle(["stream_start", "stream_stop"]));
  assert.ok(isToggle(["stream_start", "stream_stop", "stream_force_stop"]));
  assert.ok(!isToggle(["record_start", "record_stop", "screenshot"]));
  assert.ok(!isToggle(["record_start"]));
});

test("예전 판의 단축키를 지금 이름으로 옮긴다", () => {
  const saved = { "scene:2": "Ctrl+2", scene_1: "Ctrl+1", "scene:9": ["Ctrl+9"], "mute:mic": "F4", "vis:웹캠": "F6", record_start: ["F9", "F9"], empty: "" };
  assert.deepEqual(migrateSaved(saved, ["uuid-a", "uuid-b"]), {
    "scene:uuid-b": ["Ctrl+2"],
    "scene:uuid-a": ["Ctrl+1"],
    // 그 순번의 장면이 없으면 그대로 둔다(엔진이 순번으로 돌린다).
    "scene:9": ["Ctrl+9"],
    "audio_mute:mic": ["F4"],
    "audio_unmute:mic": ["F4"],
    "vis:웹캠": ["F6"],
    record_start: ["F9"],
  });
  // 이미 새 이름인 것은 건드리지 않는다. 장면 고유값은 순번으로 잘못 읽히지 않는다.
  const now = { "scene:5f0c9c1e-0000-4000-8000-000000000000": ["F1"], stream_stop: ["F2"] };
  assert.deepEqual(migrateSaved(now, ["x"]), now);
  assert.deepEqual(migrateSaved(null), {});
});

test("이름과 키로 줄을 거른다", () => {
  const rows = [
    { id: "record_start", label: "녹화 시작", group: "방송·녹화" },
    { id: "record_stop", label: "녹화 중지", group: "방송·녹화" },
    { id: "scene:a", label: "장면 1 · 게임", group: "장면 바로 가기" },
  ];
  const binds = { record_start: ["Ctrl+F9"], "scene:a": ["F1"] };
  const ids = (found) => found.map((row) => row.id);
  assert.deepEqual(ids(filterRows(rows, binds)), ["record_start", "record_stop", "scene:a"]);
  assert.deepEqual(ids(filterRows(rows, binds, { text: "녹화" })), ["record_start", "record_stop"]);
  assert.deepEqual(ids(filterRows(rows, binds, { text: "바로 가기" })), ["scene:a"]);
  assert.deepEqual(ids(filterRows(rows, binds, { combo: "F9" })), []);
  assert.deepEqual(ids(filterRows(rows, binds, { combo: "Ctrl+F9" })), ["record_start"]);
  assert.deepEqual(ids(filterRows(rows, binds, { onlyBound: true })), ["record_start", "scene:a"]);
  assert.deepEqual(ids(filterRows(rows, binds, { onlyClash: true }, new Set(["scene:a"]))), ["scene:a"]);
});

test("목록에 없는 저장된 단축키에도 알아볼 이름을 붙인다", () => {
  assert.match(restLabel("vis:웹캠"), /웹캠/);
  assert.match(restLabel("scene:12"), /장면 12/);
  assert.match(restLabel("audio_mute:gone"), /음소거/);
  assert.equal(restLabel("something_else"), "something_else");
});
