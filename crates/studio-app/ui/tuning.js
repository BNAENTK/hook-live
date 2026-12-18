import { $, el } from "./api.js";
import { state } from "./shared.js";
import { audibleSources, outputSize } from "./broadcast.js";
import { recordingBudget } from "./output-logic.js";

const num = id => Number($(id).value) || 0;
const panels = () => $("set-body").querySelectorAll("section[data-sec]");
const auto = role => $("set-" + role + "-enc").value === "auto";

export function filterSettings(section) {
  const query = $("set-search").value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const buttons = [...$("set-nav").querySelectorAll("button[data-sec]")];
  let count = 0;
  for (const button of buttons) {
    const current = !query.length && button.dataset.sec === section;
    button.classList.toggle("is-on", current);
    if (current) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  for (const panel of panels()) {
    let show = panel.dataset.sec === section;
    if (query.length) {
      // Search labels, not user-entered values, options, URLs or log contents.
      const category = buttons.find(b => b.dataset.sec === panel.dataset.sec)?.textContent;
      const labels = [...panel.querySelectorAll("h2,h3,.field > span,.check,button,.hint")]
        .filter(n => !n.closest(".om-off")).map(n => n.textContent);
      const text = [category, panel.dataset.search, ...labels].join(" ").toLowerCase();
      show = query.every(term => text.includes(term));
    }
    panel.hidden = !show;
    if (show && !panel.classList.contains("om-off")) count++;
  }
  $("set-count").textContent = query.length ? "설정 " + count + "개" : "";
  $("set-empty").hidden = !query.length || count > 0;
}

export function fillRoutes(out = {}) {
  const choices = (id, value, pairs) => {
    const options = new Map(pairs);
    if (!options.has(value)) options.set(value, String(value));
    $(id).replaceChildren(...[...options].map(([v, text]) => el("option", { value: String(v), text })));
    $(id).value = String(value);
  };
  const mixes = [[0, "기본 송출 트랙 따르기"], ...Array.from({ length: 6 }, (_, i) => {
    const title = state.prefs?.output?.track_names?.[i];
    return [i + 1, "트랙 " + (i + 1) + (title ? " · " + title : "")];
  })];
  choices("set-tt-track", out.tiktok_track ?? 0, mixes);
  choices("set-vertical-track", out.vertical_track ?? 0, mixes);
  choices("set-tt-edge", out.tiktok_short_edge ?? 0, [
    [0, "기본 송출 설정 따르기"], [1080, "최대 1080p"], [720, "최대 720p"], [540, "최대 540p"], [360, "최대 360p"],
  ]);
  $("set-tt-kbps").value = out.tiktok_kbps || "";
}

export function readRoutes() {
  return { tiktok_kbps: num("set-tt-kbps"), tiktok_short_edge: num("set-tt-edge"),
    tiktok_track: num("set-tt-track"), vertical_track: num("set-vertical-track") };
}

function showRoutes() {
  const out = readRoutes();
  const base = num("set-stream-track") || 1;
  const video = state.snap?.fixed_size ?? state.snap?.video;
  const scale = out.tiktok_short_edge && video ? outputSize(video, { output: out }, true) : "기본 출력 크기";
  $("tt-output-description").textContent = scale + " · " + (out.tiktok_kbps ?
    out.tiktok_kbps.toLocaleString() + " kbps · CBR · 2초" : "기본 송출 비트레이트와 전송 방식");
  const rows = [["기본 방송", base], ["일반 세로", out.vertical_track || base], ["TikTok", out.tiktok_track || base]];
  $("route-mixes").replaceChildren(...rows.map(([label, track]) => {
    const sources = audibleSources(state.snap?.audio ?? [], track);
    return el("div", {}, el("strong", { text: label + " · " + track }),
      el("span", { class: sources.length ? "" : "is-error",
        text: sources.length ? sources.map(a => a.name).join(", ") : "보낼 소리가 없습니다. 믹서에서 트랙을 확인하세요." }));
  }));
}

function showBudget() {
  const custom = !auto("rec") || $("set-rec-enc").closest("section").classList.contains("om-off");
  const selected = [...$("set-rec-tracks").querySelectorAll("input:checked")].map(n => Number(n.dataset.bit));
  const rates = [...$("om-audio").querySelectorAll(".om-track select")];
  const audio = (selected.length ? selected : [0]).map(i => Number(rates[i]?.value) || Math.max(160, num("set-stream-ab")));
  const budget = recordingBudget(custom ? "custom" : $("set-rec-rate").value, num("set-rec-vb"), audio,
    num("set-replay"), Number($("set-replay-mb")?.value) || 256);
  $("record-estimate").textContent = budget ? "녹화 1시간 약 " + budget.gb.toFixed(2) + " GB · 소리 " +
    audio.length + "개 트랙 포함 · 목표 비트레이트 기준" : "화질 고정 또는 개별 인코더는 실제 녹화 용량이 달라집니다.";
  const replay = $("replay-estimate");
  replay.hidden = !budget;
  replay.classList.toggle("is-error", !!budget?.limited);
  replay.textContent = budget ? "다시보기 약 " + budget.mb + " MB 필요 · 첫 번째 녹음 트랙 기준" +
    (budget.limited ? " · 메모리 한도가 낮아 클립이 짧아질 수 있습니다." : "") : "";
}

export function refreshTuning() {
  showRoutes();
  showBudget();
}

export function invalidTuning() {
  for (const id of ["set-tt-kbps", "set-stream-max", "set-rec-max", "set-rec-keyint", "set-replay"]) {
    const field = $(id);
    if (field.closest(".om-off") || field.closest("label").hidden) continue;
    const required = id === "set-rec-keyint" || id === "set-replay";
    if (!field.validity.valid || (required && !field.value)) {
      return { field, message: field.closest("label").querySelector("span").textContent +
        "에 " + field.min + "~" + field.max + " 사이의 정수를 입력하세요." };
    }
    if (id.endsWith("-max") && field.value) {
      const target = num(id.replace("-max", "-vb"));
      if (num(id) < target) return { field, message: "VBR 최대값은 목표 비트레이트 " + target + " kbps 이상이어야 합니다." };
    }
  }
}

export function initTuning(filter, say) {
  const search = $("set-search");
  const run = () => { filter(); $("set-body").scrollTop = 0; };
  search.addEventListener("input", run);
  document.addEventListener("keydown", e => {
    if ($("page-settings").hidden || e.isComposing || document.querySelector('[role="dialog"]:not([hidden])')?.getClientRects().length) return;
    if (e.ctrlKey && e.key.toLowerCase() === "f") {
      e.preventDefault();
      search.focus();
      search.select();
    } else if (e.key === "Escape" && search.value) {
      e.preventDefault();
      search.value = "";
      run();
    }
  });
  $("set-body").addEventListener("input", e => {
    if (e.target.matches('[aria-describedby="set-msg"]')) {
      e.target.removeAttribute("aria-invalid");
      e.target.removeAttribute("aria-describedby");
      say("");
    }
    if (e.target.closest('[data-sec="stream"],[data-sec="routes"],[data-sec="record"],#om-audio')) refreshTuning();
  });
  $("set-body").addEventListener("change", () => refreshTuning());
  for (const id of ["route-reset", "route-revert"]) {
    $(id).addEventListener("click", () => {
      fillRoutes(id === "route-reset" ? {} : state.prefs.output);
      $("set-tt-kbps").dispatchEvent(new Event("input", { bubbles: true }));
      say(id === "route-reset" ? "기본 송출 설정을 따르도록 변경했습니다. 저장하면 적용됩니다." : "출력별 설정을 마지막 저장값으로 되돌렸습니다.");
    });
  }
  $("stream-tune").addEventListener("click", e => {
    const value = e.target.dataset.rate;
    if (!value || !auto("stream")) return;
    $("set-stream-vb").value = value;
    $("set-stream-speed").value = { 3000: "fast", 6000: "balanced", 9000: "quality" }[value];
    $("set-stream-keyint").value = 2;
    $("set-stream-rate").value = "cbr";
    $("set-stream-rate").dispatchEvent(new Event("change", { bubbles: true }));
    say("CBR " + value + " kbps · 키프레임 2초 · " + $("set-stream-speed").selectedOptions[0].text + " · 저장하면 적용됩니다.");
  });
}
