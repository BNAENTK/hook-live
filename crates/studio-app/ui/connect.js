// 플랫폼 연결 단추. 송출 대상 위에 플랫폼 줄을 그리고, 누르면 그 플랫폼의 연결 창을 연다.
//
// 서버 주소를 미리 채우는 곳은 주소가 고정이라고 확인된 플랫폼뿐이다(트위치는 트위치 개발자 문서,
// 나머지는 OBS 의 공식 서비스 목록). 계정마다·방송마다 주소가 다른 곳은 비워 두고 붙여 넣게 한다.
import { $, el, invoke, listen } from "./api.js";
import { openModal, closeModal, isModalOpen } from "./dialogs.js";
import { app, state } from "./shared.js";
import { outputMix, outputSize, audibleSources } from "./broadcast.js";

/**
 * server: 미리 채울 서버 주소("" 이면 플랫폼 화면에서 복사해야 한다)
 * page: 스트림 키를 보는 공식 페이지
 * login: '연동' 화면에서 계정 로그인으로 키를 받아 올 수 있는 플랫폼
 */
export const CHANNELS = [
  {
    id: "youtube", name: "유튜브", mark: "YT", color: "#E62117", login: true,
    server: "rtmps://a.rtmps.youtube.com:443/live2",
    page: "https://www.youtube.com/live_dashboard",
    where: "YouTube 스튜디오 › 만들기 › 라이브 스트리밍 시작 › '스트림' 탭의 스트림 키를 복사합니다. 처음 켜면 활성화에 최대 24시간이 걸립니다.",
    note: "권장: 키프레임 2초, 1080p60 은 6,000~17,000kbps.",
  },
  {
    id: "tiktok", name: "틱톡", mark: "TT", color: "#16181D", vertical: true,
    server: "",
    where: "외부 송출 권한이 있는 계정에서 TikTok LIVE 센터의 서버 주소와 스트림 키를 확인하세요. 방송마다 바뀔 수 있습니다.",
    note: "세로 화면(9:16)으로 보내는 것이 보통입니다.",
  },
  {
    id: "chzzk", name: "치지직", mark: "CZ", color: "#00B576", login: true,
    server: "rtmp://global-rtmp.lip2.navercorp.com:8080/relay",
    page: "https://studio.chzzk.naver.com/setting",
    where: "치지직 스튜디오 › 설정에서 스트림 키를 복사합니다. 스트림 URL 이 아래 주소와 다르면 스튜디오의 값을 넣으세요.",
    note: "권장: 1080p60, 8,000kbps 고정 비트레이트, 키프레임 1초.",
  },
  {
    id: "soop", name: "SOOP", mark: "SP", color: "#0A63F2",
    server: "rtmp://stream.soop.live/app/",
    page: "https://dashboard.sooplive.co.kr",
    where: "SOOP 대시보드 › 외부 장치 방송 설정에서 Server URL 과 Stream Name(스트림 키)을 복사합니다. Server URL 이 아래 주소와 다르면 대시보드의 값을 넣으세요.",
    note: "최대 8,000kbps, 키프레임 2초.",
  },
  {
    id: "pandatv", name: "팬더TV", mark: "PD", color: "#7A45E6",
    server: "rtmp://rtmp.pandalive.co.kr/app",
    page: "https://www.pandalive.co.kr/customer/guide/pc/external",
    where: "팬더TV 홈페이지 오른쪽 위 '방송하기' › '외부 앱에서 방송하기'에서 방송 설정을 저장하고 '적용하기'를 누르면 스트림 키가 나옵니다. 서버 URL 이 아래와 다르면 그 값을 넣으세요.",
    note: "영상 8,000kbps 이하, 소리 320kbps 이하, 키프레임 1~2초. 본인인증이 필요합니다.",
  },
  {
    id: "funnation", name: "펀네이션", mark: "FN", color: "#F26A1B",
    server: "",
    page: "https://www.funnation.co.kr/dashboard/live/self",
    where: "펀네이션 대시보드 › 실험실 › 라이브 방송 › 방송하기에서 '펀네이션으로 방송하기'를 켜면 송출 주소와 스트림 키가 나옵니다. 둘 다 복사해 넣습니다.",
    note: "고정 비트레이트, 키프레임 1초, 1080p 까지. 20분 동안 송출이 없으면 저절로 꺼집니다. '되감기' 설정을 바꾸면 키가 바뀝니다.",
  },
  {
    id: "chear", name: "치어", mark: "CH", color: "#F0437C",
    server: "",
    page: "https://www.chear.live/studio/broadcast",
    where: "치어 스튜디오 › 방송 관리 › 송출 설정에서 서버 URL 과 스트림 키를 복사해 넣습니다(키를 볼 때 비밀번호를 다시 묻습니다). 키를 재발급하거나 화질 세트를 바꾸면 서버 URL 도 바뀔 수 있습니다.",
    note: "1080p60 은 8,000~10,000kbps 고정 비트레이트, 키프레임 1~2초.",
  },
  {
    id: "twitch", name: "트위치", mark: "TW", color: "#8B44F7", login: true,
    server: "rtmp://ingest.global-contribute.live-video.net/app",
    page: "https://dashboard.twitch.tv/settings/stream",
    where: "크리에이터 대시보드 › 설정 › 방송에서 기본 스트림 키를 복사합니다.",
    note: "최대 6,000kbps, 키프레임 2초.",
  },
  {
    id: "kick", name: "킥", mark: "KK", color: "#2FA81C",
    server: "",
    page: "https://dashboard.kick.com/stream",
    where: "Kick 대시보드 › Stream URL and Key 에서 주소와 키를 복사해 넣습니다.",
    note: "최대 8,000kbps, 1080p, 키프레임 2초, 고정 비트레이트.",
  },
];

/** 이 플랫폼으로 이미 만들어 둔 송출 대상. '연동' 화면에서 로그인으로 만든 것(p-<이름>)도 같은 것으로 본다. */
function targetOf(channel) {
  return state.targets.find((t) => t.platform === channel.id || t.id === `p-${channel.id}`);
}

function badge(channel) {
  const mark = el("i", { text: channel.mark, "aria-hidden": "true" });
  mark.style.background = channel.color;
  return mark;
}

/** 송출 대상 위의 플랫폼 줄을 다시 그린다. */
export function renderChannels() {
  const bar = $("channel-bar");
  if (!bar) return;
  const busy = !!state.snap?.streaming || !!state.starting;
  bar.replaceChildren(
    ...CHANNELS.map((channel) => {
      const target = targetOf(channel);
      const ready = !!target?.has_key;
      return el("button", {
        class: `chan${ready ? " is-on" : ""}`, type: "button", disabled: busy,
        "aria-label": ready ? channel.name + " 연결됨" : channel.name,
        title: ready ? `${channel.name} 연결됨. 눌러서 키를 바꾸거나 연결을 끊습니다.` : `${channel.name} 연결`,
        onclick: () => channel.id === "tiktok" && state.streamlabs ? openStreamlabs({ connect: true }) : openConnect(channel),
      }, badge(channel), el("span", { text: channel.name }), ready ? el("b", { class: "tick", text: "✓", "aria-label": "연결됨" }) : null);
    }),
  );
}

// 실제 계정과 LIVE 설정은 플러그인이 관리한다. 이곳에서는 자식 창 자리만 전달한다.
let panel = null;

export function finishStreamlabs() {
  if (panel?.isConnected) closeModal();
}

// Availability and visibility come from the engine. Never infer permission from a source name.
export function routeControl(route, scene, changed, drawer = false) {
  const input = el("input", { type: "checkbox", checked: route.enabled, disabled: !!route.reason,
    onchange: async () => {
      input.disabled = true;
      try {
        const snap = await invoke("source_route", { scene, uuid: route.uuid, on: input.checked });
        app.apply(snap);
        changed?.();
      } catch (err) {
        input.checked = !input.checked;
        app.say(String(err), true);
      } finally { input.disabled = !!route.reason; }
    } });
  const note = route.reason ?? (route.visible ? (drawer ? "현재 장면에만 적용 · 변경 시 바로 반영" : "") : "편집 화면에서 숨김");
  return el("div", { class: "source-route" },
    el("label", { class: "check" }, input, drawer ? "TikTok에도 표시" : route.name),
    note ? el("small", { class: "hint", text: note }) : null);
}

export function openFixed() {
  if (isModalOpen() || state.starting || !state.snap) return;
  const locked = state.snap.streaming;
  const scene = state.snap.route_id;
  const options = state.snap.source_routes ?? [];
  const extra = new Set();
  const targets = state.targets.filter(t => t.enabled && !t.fixed);
  const size = state.snap.fixed_size ?? state.snap.video;
  let portrait = size.height > size.width;
  const format = el("div", { class: "seg fixed-format", role: "group", "aria-label": "TikTok 방송 방향" },
    ...["가로", "세로"].map((text, i) => el("button", { type: "button", text, disabled: locked,
      onclick: () => { portrait = i === 1; draw(); } })));
  const canvas = el("canvas", { width: 480, height: 270, "aria-label": "TikTok 화면 미리보기" });
  const result = el("p", { class: "fixed-result", role: "status" });
  const error = el("p", { class: "fixed-error", role: "alert" });
  const refresh = el("button", { class: "btn", type: "button", text: "미리보기 새로고침", onclick: draw });
  const list = (items, selection, label) => el("div", { class: "fixed-options" },
    items.map(item => el("label", {},
      el("input", { type: "checkbox", onchange: e => {
        if (e.target.checked) selection.add(item);
        else selection.delete(item);
        summary();
      } }), label(item))));
  const body = el("div", { class: "fixed-config" },
    el("div", {},
      el("h3", { text: "TikTok 방송 방향" }), format,
      el("h3", { text: state.snap.scenes[state.snap.current] + " · TikTok에도 표시" }),
      options.length ? el("div", { class: "fixed-options" }, options.map(r => routeControl(r, scene, draw))) :
        el("p", { class: "hint", text: "장면에 카메라 등 영상 소스를 추가하세요." }),
      el("p", { class: "hint", text: "체크 변경은 이 장면에 즉시 저장됩니다. 유케 순위표와 화면 캡처는 차단됩니다." }),
      !locked && state.streamlabs && el("h3", { text: "함께 송출할 채널 · 이번만" }),
      !locked && state.streamlabs && (targets.length ? list(targets, extra, t => t.name + (t.layout === "vertical" ? " · 세로" : " · 기본")) :
        el("p", { class: "hint", text: "동시송출하려면 먼저 송출 대상에서 다른 채널을 켜세요." }))),
    el("div", {}, el("h3", { text: "TikTok 미리보기 · 정지 화면" }),
      el("div", { class: "fixed-frame" }, canvas),
      result, refresh, error,
      el("p", { class: "hint", text: "장면을 전환하면 TikTok도 따라갑니다. 표시할 소스가 없으면 검은 화면이 나갑니다." }),
      el("p", { class: "hint", text: "설정 → 출력별 설정에서 TikTok 화질과 소리 트랙을 바꿀 수 있습니다. 입력 영상에 합성된 순위표는 제거할 수 없습니다." })));
  let revision = 0, rendered = false;
  function summary() {
    const prefs = state.prefs ?? {};
    const { track } = outputMix(prefs, true, false);
    const [w, h] = [size.width, size.height].sort((a, b) => portrait ? a - b : b - a);
    const sources = audibleSources(state.snap.audio ?? [], track);
    const info = outputSize({ width: w, height: h }, prefs, true) + " · 트랙 " + track +
      (sources.length ? " · 소리 " + sources.length + "개" : " · 보낼 소리 없음");
    result.textContent = locked ? "방송 중 · 표시 변경 즉시 적용" :
      info + (extra.size ? " · 함께 송출 " + [...extra].map(t => t.name).join(", ") : "");
  }
  async function draw() {
    const seq = ++revision;
    rendered = false;
    error.textContent = "";
    summary();
    const ctx = canvas.getContext("2d");
    [...format.children].forEach((button, i) => {
      button.classList.toggle("is-on", portrait === !!i);
      button.setAttribute("aria-pressed", String(portrait === !!i));
    });
    const long = Math.max(size.width, size.height), short = Math.min(size.width, size.height);
    const edge = Math.max(1, Math.floor(480 * short / long));
    canvas.width = portrait ? edge : 480;
    canvas.height = portrait ? 480 : edge;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    try {
      if (scene !== state.snap.route_id) throw Error("장면이 바뀌었습니다. 화면 설정을 다시 여세요.");
      const bytes = await invoke("fixed_preview", { portrait });
      if (seq !== revision || !canvas.isConnected) return;
      ctx.putImageData(new ImageData(new Uint8ClampedArray(bytes), canvas.width, canvas.height), 0, 0);
      rendered = true;
    } catch (err) { if (seq === revision) error.textContent = String(err); }
  }
  async function save(next) {
    try {
      if (next && !rendered) throw Error("TikTok에 보낼 소스를 켜고 미리보기를 확인하세요.");
      if (extra.size && !next) throw Error("선택한 채널과 함께 방송하려면 TikTok 송출 설정을 누르세요.");
      if (next && [...extra].some(t => t.needs_key && !t.has_key || t.layout === "vertical" && !state.snap.vertical))
        throw Error("선택한 채널의 스트림 키와 세로 화면 설정을 확인하세요.");
      app.apply(await invoke("fixed_set", { portrait }));
      if (!body.isConnected) return false;
      if (next && !state.snap.fixed_sources?.length) throw Error("현재 출력 장면에서 TikTok에 표시할 소스를 켜 주세요.");
      if (next) {
        closeModal();
        openStreamlabs({ companions: [...extra] });
      }
    } catch (err) { error.textContent = String(err); return false; }
  }
  const buttons = [{ label: "닫기" }];
  if (!locked) {
    buttons.push({ label: "방향 저장", run: () => save(false), key: !state.streamlabs });
    if (state.streamlabs) buttons.push({ label: "TikTok 송출 설정", key: true, run: () => save(true) });
  }
  openModal({ title: "TikTok 화면 분리", body, buttons, wide: true });
  draw();
}

export function openStreamlabs({ connect = false, companions = [] } = {}) {
  if (panel || isModalOpen() || state.starting || state.snap?.streaming || !state.streamlabs) return;
  if (!connect && !state.snap?.fixed_sources?.length) return openFixed();
  const channel = CHANNELS.find(c => c.id === "tiktok");
  const status = el("p", { class: "tt-progress", role: "status", text: "TikTok 설정을 준비하고 있습니다…" });
  const slot = el("div", { class: "tt-viewport" }, status);
  const help = el("span", { class: "tt-steps", role: "status", text: "처음이면 Log In & Get Started, 연결했다면 방송 설정을 누르세요." });
  const settings = el("button", { class: "btn btn-key", type: "button", text: "방송 설정", disabled: true,
    onclick: () => showSettings() });
  const manual = el("button", { class: "btn", type: "button", text: "키로 연결",
    onclick: () => openConnect(channel) });
  const split = el("button", { class: "btn", type: "button", text: "화면 분리",
    onclick: () => { closeModal(); openFixed(); } });
  const bar = el("div", { class: "tt-actions" }, help, split, manual, settings);
  const modal = $("modal").querySelector(".modal");
  let timer, busy = false, ready = false, last = "", attempts = 0;
  const observer = new ResizeObserver(place);
  panel = slot;
  const title = companions.length ? "TikTok 외 " + companions.length + "곳 동시송출" : "TikTok LIVE";
  openModal({ title, body: slot, onClose: () => {
    panel = null;
    observer.disconnect();
    window.removeEventListener("resize", place);
    clearTimeout(timer);
    bar.remove();
    modal.classList.remove("tt-panel");
    invoke("streamlabs_panel", { bounds: null }).catch(() => {});
  } });
  modal.classList.add("tt-panel");
  $("modal-close").before(bar);
  observer.observe(slot);
  window.addEventListener("resize", place);
  requestAnimationFrame(place);

  async function place() {
    if (panel !== slot || busy) return;
    const r = slot.getBoundingClientRect();
    if (r.width < 1 || r.height < 1) return;
    const px = n => Math.max(0, Math.round(n * (window.devicePixelRatio || 1)));
    const bounds = { x: px(r.left), y: px(r.top), width: px(r.width), height: px(r.height) };
    const sig = JSON.stringify(bounds);
    if (last === sig) return;
    busy = true;
    clearTimeout(timer);
    try {
      const mounted = await invoke("streamlabs_panel", { bounds, companions: companions.map(t => t.id) });
      if (panel !== slot) return;
      if (!mounted) {
        if (++attempts < 80) timer = setTimeout(place, 200);
        else status.textContent = "Streamlabs 화면을 불러오지 못했습니다. 앱을 다시 시작하거나 키로 연결하세요.";
        return;
      }
      last = sig;
      status.hidden = true;
      if (!ready) {
        ready = true;
        // 연결 화면에서 송출 설정을 먼저 열면 신규 사용자의 로그인 버튼이 가려진다.
        if (connect) settings.disabled = false;
        else await showSettings();
      }
      requestAnimationFrame(place);
    } catch (e) {
      status.textContent = String(e);
    } finally { busy = false; }
  }

  async function showSettings() {
    if (panel !== slot || !ready || state.snap?.streaming) return;
    if (!state.snap.fixed_sources?.length) {
      closeModal();
      return openFixed();
    }
    settings.disabled = true;
    try {
      await invoke("streamlabs_open");
      help.textContent = companions.length ? "함께 송출 · " + companions.map(t => t.name).join(", ") :
        "현재 출력 · " + state.snap.fixed_sources.map(s => s.name).join(" · ");
      help.title = help.textContent;
    } catch (e) {
      help.textContent = String(e);
    } finally {
      settings.disabled = false;
    }
  }
}

listen("streamlabs-show", () => openStreamlabs());
listen("streamlabs-error", e => {
  const help = $("modal").querySelector(".tt-panel .tt-steps");
  if (help) help.textContent = e.payload;
  else app.say(e.payload, true);
});

// 로그인 상태와 송출 대상은 별개다. 계정 변경으로 저장한 스트림 키를 바꾸지 않는다.
function tiktokVerification() {
  const status = el("p", { role: "status", "aria-live": "polite" });
  const button = el("button", { class: "btn", type: "button", onclick: () => update(button.dataset.action) });
  const off = el("button", { class: "btn", type: "button", text: "계정 연결 해제", hidden: true,
    onclick: () => update("logout") });
  const section = el("section", { class: "tt-account", hidden: true, "aria-label": "TikTok 계정" },
    el("strong", { text: "HooK 계정 확인용 로그인 · 송출과 별도" }), status,
    el("div", { class: "row" }, button, off));
  const labels = {
    signed_out: "로그인하면 이 Windows 계정에 암호화해 저장합니다.",
    expired: "인증이 만료됐습니다. 다시 로그인하세요.",
    temporary: "이번 로그인 결과만 확인합니다.",
    verified: "로그인 확인 완료. 이번 로그인은 저장되지 않습니다.",
    connected: "로그인 유지 중 · 키 없는 LIVE 송출 권한은 별도 승인 대상입니다.",
    local_only: "이 PC에서 삭제했습니다. TikTok 앱의 연결된 앱에서도 권한을 확인하세요.",
    unavailable: "로그인 상태를 확인할 수 없습니다. 인터넷 연결을 확인하세요.",
    storage_error: "저장된 계정을 읽을 수 없습니다. 연결을 해제한 뒤 다시 로그인하세요.",
  };
  let current;
  async function update(action) {
    button.disabled = off.disabled = true;
    status.textContent = action === "login" ? "브라우저에서 승인해 주세요." :
      action === "logout" ? "계정 연결을 해제하고 있습니다." : "저장된 계정을 확인하고 있습니다.";
    try {
      if (action === "login") {
        await invoke("tiktok_login");
      }
      current = await invoke("tiktok_session", { logout: action === "logout" });
      if (action === "login" && current === "temporary") current = "verified";
      status.textContent = action === "logout" && current === "signed_out" ?
        "계정 연결을 해제했습니다. 수동 송출 설정은 유지됩니다." : labels[current];
    } catch (error) {
      current = "unavailable";
      status.textContent = String(error);
    } finally {
      const check = ["connected", "unavailable", "storage_error"].includes(current);
      button.dataset.action = check ? "status" : "login";
      button.textContent = check ? "상태 확인" :
        ["temporary", "verified"].includes(current) ? "TikTok 로그인 확인" : "TikTok 로그인";
      off.hidden = !check;
      button.disabled = off.disabled = false;
    }
  }
  invoke("tiktok_login_available").then(async ready => {
    if (ready && section.isConnected) {
      section.hidden = false;
      await update("status");
    }
  }).catch(() => {}); // 선택 구성 요소가 없어도 직접 연결은 가능하다.
  return section;
}

function streamlabsSetup() {
  const status = el("span", { class: "hint", role: "status",
    text: "Streamlabs 공식 서버에서 약 12MB를 받습니다. 계정별 LIVE 권한이 필요합니다." });
  const button = el("button", { type: "button", class: "btn btn-key", text: "키 없이 연결 · Streamlabs 설치",
    onclick: async () => {
      button.disabled = true;
      status.textContent = "플러그인을 내려받아 파일을 확인하고 있습니다…";
      try {
        await invoke("streamlabs_install");
        status.textContent = "설치 확인 완료. HooK Live를 완전히 종료한 뒤 다시 열고 틱톡을 선택하세요.";
      } catch (error) {
        status.textContent = String(error);
        button.disabled = false;
      }
    } });
  return el("section", { class: "tt-account" }, button, status);
}

function openConnect(channel) {
  const s = state.snap;
  const target = targetOf(channel);
  const error = el("p", { class: "msg is-error" });
  const server = el("input", {
    type: "text", spellcheck: false, value: target?.server ?? channel.server,
    placeholder: channel.server ? "rtmp://…" : "플랫폼 화면의 서버 URL 을 붙여 넣으세요",
  });
  const key = el("input", {
    type: "password", autocomplete: "off", value: "",
    placeholder: target?.has_key ? "저장된 키를 그대로 씁니다. 바꿀 때만 입력" : "스트림 키를 붙여 넣으세요",
  });
  const layout = el("select", {},
    el("option", { value: "main", text: `가로 화면 (${s.video.width}×${s.video.height})` }),
    s.vertical ? el("option", { value: "vertical", text: `세로 화면 (${s.vertical.width}×${s.vertical.height})` }) : null,
  );
  layout.value = (target ? target.layout === "vertical" : s.layout === "vertical") && s.vertical ? "vertical" : "main";

  const open = channel.id === "tiktok"
    ? el("button", { class: "btn", type: "button", text: "TikTok LIVE 센터 열기 ↗", onclick: () => invoke("tiktok_center").catch((e) => { error.textContent = String(e); }) })
    : el("button", { class: "btn", type: "button", text: `${channel.name} 스트림 키 페이지 열기 ↗`, onclick: () => invoke("open_url", { url: channel.page }).catch((e) => { error.textContent = String(e); }) });

  const body = el("div", { class: "connect" },
    channel.id === "tiktok" && !state.streamlabs ? streamlabsSetup() : null,
    el("p", { class: "note", text: channel.where }),
    el("div", { class: "row row-gap" }, open),
    channel.id === "tiktok" ? tiktokVerification() : null,
    el("label", { class: "field" }, el("span", { text: channel.server ? "서버 주소" : "서버 주소 (플랫폼 화면에서 복사)" }), server),
    el("label", { class: "field" }, el("span", { text: "스트림 키" }), key),
    channel.id === "tiktok" ? el("p", { class: "note", text: "방송 방향과 소스는 TikTok 화면 분리에서 선택하세요." }) :
      el("label", { class: "field" }, el("span", { text: "보낼 화면" }), layout),
    el("p", { class: "hint", text: channel.note }),
    channel.login ? el("p", { class: "hint", text: "키를 붙여 넣는 대신, 왼쪽 '연동' 화면에서 계정으로 로그인하면 방송 제목을 바꾸고 키를 저절로 받아 올 수 있습니다(플랫폼에 개발자 앱 등록이 한 번 필요합니다)." }) : null,
    el("p", { class: "hint", text: "스트림 키는 이 PC 의 Windows 계정으로만 풀 수 있게 잠가서 저장합니다." }),
    error,
  );

  const buttons = [];
  if (target) {
    buttons.push({
      label: "연결 끊기", danger: true,
      run: async () => {
        state.targets = await invoke("target_remove", { id: target.id });
        app.renderTargets();
      },
    });
  }
  if (channel.login) buttons.push({ label: "로그인으로 연결", run: () => app.showPage("platforms") });
  buttons.push({ label: "취소" });
  buttons.push({
    label: target ? "저장" : channel.id === "tiktok" ? "송출 키 연결" : "연결", key: true,
    run: async () => {
      if (!target && !key.value.trim()) {
        error.textContent = "스트림 키를 붙여 넣어 주세요.";
        return false;
      }
      try {
        state.targets = await invoke("target_save", {
          id: target?.id ?? null,
          name: target?.name ?? channel.name,
          server: server.value,
          key: key.value || null,
          layout: layout.value,
          enabled: target?.enabled ?? true,
          platform: channel.id,
        });
        app.renderTargets();
        app.say(`송출 대상에 넣었습니다: ${channel.name}`);
      } catch (e) {
        error.textContent = String(e);
        return false;
      }
    },
  });
  openModal({ title: `${channel.name} 연결`, body, buttons });
}
