// 유튜브 방송을 만들 때 고르는 것: 공개 범위, 아동용 여부, 지연 시간, 예약해 둔 방송 고르기.
// 값의 이름은 YouTube Live Streaming API 가 쓰는 그대로다(src/platforms.rs 의 YoutubeOptions).
import { el, invoke } from "./api.js";

const KEY = "youtube-options";
const PRIVACY = [["public", "공개"], ["unlisted", "일부 공개 (주소를 아는 사람만)"], ["private", "비공개 (나만)"]];
const LATENCY = [["normal", "보통 (화질이 가장 좋음)"], ["low", "낮음"], ["ultraLow", "매우 낮음 (시청자와 바로 이야기할 때)"]];

/** 지난번에 고른 값. 방송 고르기는 그때그때 다르므로 기억하지 않는다. */
function remembered() {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    return {
      privacy: PRIVACY.some(([v]) => v === saved.privacy) ? saved.privacy : "public",
      made_for_kids: saved.made_for_kids === true,
      latency: LATENCY.some(([v]) => v === saved.latency) ? saved.latency : "normal",
    };
  } catch {
    return { privacy: "public", made_for_kids: false, latency: "normal" };
  }
}

function options(d) {
  d.youtube ??= { ...remembered(), broadcast: "", list: null, loading: false, error: "" };
  return d.youtube;
}

/** `platform_apply` 에 넘길 값. */
export function youtubeArgs(d) {
  const o = options(d);
  localStorage.setItem(KEY, JSON.stringify({ privacy: o.privacy, made_for_kids: o.made_for_kids, latency: o.latency }));
  return { privacy: o.privacy, made_for_kids: o.made_for_kids, latency: o.latency, broadcast: o.broadcast || null };
}

function when(text) {
  const date = new Date(text);
  return text && !Number.isNaN(date.getTime()) ? date.toLocaleString("ko-KR", { dateStyle: "short", timeStyle: "short" }) : "시각 미정";
}

const PRIVACY_TEXT = Object.fromEntries(PRIVACY.map(([v, text]) => [v, text.split(" ")[0]]));

function pick(list, value, onchange) {
  const node = el("select", { onchange: (e) => onchange(e.target.value) }, list.map(([v, text]) => el("option", { value: v, text })));
  node.value = value;
  return node;
}

/** 방송 정보 칸에 넣을 요소들. 값이 바뀌어 다시 그려야 하면 `redraw` 를 부른다. */
export function youtubeFields(d, redraw) {
  const o = options(d);
  const load = async () => {
    o.loading = true;
    o.error = "";
    redraw();
    try {
      o.list = await invoke("youtube_broadcasts");
      if (o.broadcast && !o.list.some((b) => b.id === o.broadcast)) o.broadcast = "";
    } catch (e) {
      o.error = String(e);
    }
    o.loading = false;
    redraw();
  };

  const broadcasts = [["", "새 방송 만들기"], ...(o.list ?? []).map((b) => [b.id, `${b.title || "(제목 없음)"} · ${when(b.scheduled)} · ${PRIVACY_TEXT[b.privacy] ?? b.privacy}`])];
  const existing = !!o.broadcast;
  const chosen = (o.list ?? []).find((b) => b.id === o.broadcast);

  const privacy = pick(PRIVACY, o.privacy, (v) => {
    o.privacy = v;
  });
  const latency = pick(LATENCY, o.latency, (v) => {
    o.latency = v;
  });
  const kids = el("input", {
    type: "checkbox", checked: o.made_for_kids,
    onchange: (e) => {
      o.made_for_kids = e.target.checked;
    },
  });
  // 예약해 둔 방송은 예약할 때 정한 값을 그대로 쓴다.
  for (const node of [privacy, latency, kids]) node.disabled = existing;

  const nodes = [
    el("label", { class: "field" }, el("span", { text: "방송" }),
      pick(broadcasts, o.broadcast, (v) => {
        o.broadcast = v;
        redraw();
      })),
    el("div", { class: "row row-gap" },
      el("button", { class: "btn", type: "button", text: o.loading ? "불러오는 중…" : "예약해 둔 방송 불러오기", disabled: o.loading, onclick: load }),
      el("span", { class: "hint", text: o.error || (o.list ? (o.list.length ? `예약 방송 ${o.list.length}개` : "예약해 둔 방송이 없습니다.") : "유튜브 스튜디오에서 예약한 방송에 이어 송출할 수 있습니다.") }),
    ),
  ];
  if (existing) {
    nodes.push(el("p", { class: "hint row-gap", text:
      `공개 범위·아동용 여부·지연 시간은 예약할 때 정한 값을 그대로 씁니다. 제목을 비워 두면 예약한 제목을 그대로 둡니다.${chosen && !chosen.auto_start ? " 이 방송은 '자동 시작'이 꺼져 있어, 송출을 시작한 뒤 유튜브 스튜디오에서 방송 시작을 눌러야 합니다." : ""}` }));
  }
  nodes.push(
    el("label", { class: "field" }, el("span", { text: "공개 범위" }), privacy),
    el("label", { class: "field" }, el("span", { text: "지연 시간" }), latency),
    el("label", { class: "check" }, kids, " 아동용 방송입니다 (아동용이면 채팅·알림 등이 꺼집니다)"),
  );
  return nodes;
}
