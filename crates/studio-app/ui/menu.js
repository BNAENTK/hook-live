// 운영체제의 오른쪽 단추 차림표(context_menu.rs)를 쓰는 도우미.
// 줄마다 할 일(run)을 붙여 두고, 사용자가 고른 줄의 일을 한다.
//
// 줄의 모양:
//   { label, run, hint, disabled, checked, color }   고를 수 있는 줄. checked 가 있으면 체크 표시, color 는 색 견본
//   { label, items: [...], disabled }                 하위 차림표
//   "-"                                               나눔줄
//   null, false                                       없는 줄(조건에 따라 빼려고 쓴다)
import { invoke } from "./api.js";

/**
 * 나눔줄을 OBS(Qt 의 QMenu)처럼 정리한다: 맨 앞·맨 뒤의 나눔줄과 이어진 나눔줄은 하나만 남기거나 뺀다.
 * 빈 줄(null, false)도 여기서 빠진다.
 */
export function tidy(lines) {
  const out = [];
  for (const line of lines) {
    if (!line) continue;
    if (line === "-") {
      if (out.length && out[out.length - 1] !== "-") out.push("-");
      continue;
    }
    out.push(line.items ? { ...line, items: tidy(line.items) } : line);
  }
  while (out[out.length - 1] === "-") out.pop();
  return out;
}

/** 정리한 줄을 엔진에 넘길 모양으로 바꾸고, 번호 → 할 일 표를 채운다. */
function toWire(lines, runs) {
  return lines.map((line) => {
    if (line === "-") return { separator: true };
    const base = { label: line.label, hint: line.hint ?? "", disabled: !!line.disabled };
    if (line.items) return { ...base, items: toWire(line.items, runs) };
    const id = String(runs.length);
    runs.push(line.run ?? null);
    const out = { ...base, id };
    if (line.checked !== undefined) out.checked = !!line.checked;
    if (line.color) out.color = line.color;
    return out;
  });
}

/**
 * 마우스 자리에 차림표를 띄우고, 고른 줄의 일을 한다. 고르지 않고 닫으면 아무것도 하지 않는다.
 * 고른 줄이 있었는지를 돌려준다. 차림표를 띄우지 못하면 오류를 던진다.
 */
export async function popup(lines) {
  const runs = [];
  const items = toWire(tidy(lines), runs);
  if (!items.length) return false;
  const id = await invoke("context_menu", { items });
  if (id == null) return false;
  const run = runs[Number(id)];
  if (run) await run();
  return true;
}
