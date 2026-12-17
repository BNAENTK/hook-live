// 통계 창. OBS 의 통계 창과 같은 항목을 보여 준다: CPU, 메모리, 디스크 여유와 녹화 가능 시간,
// 평균 프레임 렌더 시간, 렌더·인코딩 지연 프레임, 그리고 출력마다(송출 대상마다, 녹화, 다시보기)
// 상태·누락 프레임·총 전송량·비트레이트. "초기화"는 엔진이 그때 값을 기준으로 삼아 다시 센다.
import { el, invoke, listen } from "./api.js";
import { openModal } from "./dialogs.js";
import { app } from "./shared.js";

const n = (v) => Number(v) || 0;

function share(part, total) {
  const a = n(part);
  const b = n(total);
  return b > 0 ? `${a.toLocaleString()} / ${b.toLocaleString()} (${((a / b) * 100).toFixed(1)}%)` : `${a.toLocaleString()} / 0`;
}

// OBS 는 5% 를 넘으면 빨갛게, 1% 를 넘으면 노랗게 보인다. 여기서는 1% 부터 눈에 띄게 한다.
const bad = (part, total) => n(total) > 0 && n(part) / n(total) > 0.01;

function duration(minutes) {
  if (minutes == null) return "녹화 중이 아님";
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return h ? `약 ${h.toLocaleString()}시간 ${m}분` : `약 ${m}분`;
}

function size(megabytes) {
  const mb = n(megabytes);
  return mb >= 1024 ? `${(mb / 1024).toFixed(2)} GB` : `${mb.toFixed(1)} MB`;
}

const ROWS = [
  ["CPU 사용", (st) => `${n(st.cpu).toFixed(1)} %`],
  ["메모리 사용", (st) => `${Math.round(n(st.memory_mb)).toLocaleString()} MB`],
  ["디스크 여유 공간", (st) => `${n(st.disk_free_gb).toFixed(1)} GB`, (st) => n(st.disk_free_gb) > 0 && n(st.disk_free_gb) < 5],
  ["디스크가 찰 때까지 (녹화 가능 시간)", (st) => duration(st.disk_full_minutes), (st) => st.disk_full_minutes != null && st.disk_full_minutes < 10],
  ["초당 장수 (FPS)", (st) => n(st.fps).toFixed(2)],
  ["평균 프레임 렌더 시간", (st) => `${n(st.frame_ms).toFixed(1)} ms`],
  ["렌더 지연으로 놓친 프레임", (st) => share(st.lagged, st.rendered), (st) => bad(st.lagged, st.rendered)],
  ["인코딩 지연으로 건너뛴 프레임", (st) => share(st.skipped, st.encoded), (st) => bad(st.skipped, st.encoded)],
];

const KIND = { stream: "송출", record: "녹화", replay: "다시보기" };
const STATUS = { active: "보내는 중", reconnecting: "다시 연결하는 중" };

function outputRows(outputs) {
  const label = (o) => {
    const kind = KIND[o.kind] ?? o.kind;
    return o.name && o.name !== kind ? `${kind} · ${o.name}` : kind;
  };
  const rows = outputs.map((o) => el("tr", {},
    el("th", { scope: "row", text: label(o) }),
    el("td", { class: o.status === "reconnecting" ? "is-bad" : "is-ok", text: o.kind === "stream" ? STATUS[o.status] ?? o.status : o.status === "active" ? "켜짐" : o.status }),
    el("td", { class: bad(o.dropped, o.frames) ? "is-bad" : "", text: share(o.dropped, o.frames) }),
    el("td", { text: size(o.megabytes) }),
    el("td", { text: `${n(o.kbps).toLocaleString()} kb/s` }),
  ));
  // 꺼져 있는 출력도 한 줄씩 보여 준다(OBS 의 "비활성").
  for (const kind of ["stream", "record"]) {
    if (!outputs.some((o) => o.kind === kind)) {
      rows.push(el("tr", { class: "is-idle" },
        el("th", { scope: "row", text: KIND[kind] }),
        el("td", { text: "꺼짐" }), el("td", { text: "0 / 0" }), el("td", { text: "0.0 MB" }), el("td", { text: "0 kb/s" }),
      ));
    }
  }
  return rows;
}

let redraw = null;

export function openStats() {
  const grid = el("dl", { class: "stats" });
  const body = el("tbody");
  const error = el("p", { class: "msg is-error" });
  const show = (st) => {
    grid.replaceChildren(...ROWS.flatMap(([label, text, warn]) => [
      el("dt", { text: label }),
      el("dd", { class: warn?.(st) ? "is-bad" : "", text: text(st) }),
    ]));
    body.replaceChildren(...outputRows(st.outputs ?? []));
  };
  let busy = false;
  const draw = async (cmd = "stats_detail") => {
    if (busy && cmd === "stats_detail") return;
    busy = true;
    try {
      show(await invoke(cmd));
      error.textContent = "";
    } catch (e) {
      error.textContent = String(e);
    } finally {
      busy = false;
    }
  };
  redraw = draw;
  draw();
  const timer = setInterval(draw, 1000);
  openModal({
    title: "통계",
    wide: true,
    body: el("div", {},
      grid,
      el("div", { class: "adv-scroll scroll" },
        el("table", { class: "adv-table stat-table" },
          el("thead", {}, el("tr", {},
            el("th", { scope: "col", text: "출력" }),
            el("th", { scope: "col", text: "상태" }),
            el("th", { scope: "col", text: "누락 프레임 (네트워크)" }),
            el("th", { scope: "col", text: "총 전송량" }),
            el("th", { scope: "col", text: "비트레이트" }),
          )),
          body,
        ),
      ),
      el("p", { class: "hint", text: "렌더 지연은 그래픽 카드가, 인코딩 지연은 CPU·인코더가, 누락 프레임은 인터넷이 버거울 때 늘어납니다. 프레임 수는 '초기화'를 누른 뒤로 센 값입니다." }),
      error,
    ),
    buttons: [
      {
        label: "초기화",
        run: () => {
          draw("stats_reset");
          return false;
        },
      },
      { label: "닫기", key: true },
    ],
    onClose: () => {
      clearInterval(timer);
      redraw = null;
    },
  });
}

// 단축키 "통계 초기화". 창이 닫혀 있어도 기준은 다시 잡는다.
listen("stats-reset", () => {
  if (redraw) redraw("stats_reset");
  else invoke("stats_reset").catch(app.fail);
});
