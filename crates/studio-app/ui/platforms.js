// 연동 화면: 유튜브·트위치·치지직·SOOP 계정을 잇고, 방송 제목·카테고리를 넣고,
// 스트림 키를 받아 송출 대상으로 등록한다. 틱톡은 방송 화면의 송출 대상 흐름을 그대로 쓴다.
// 시크릿과 스트림 키는 화면이나 콘솔에 찍지 않는다. 저장됐는지만 has_secret 으로 보여 준다.
import { $, debounce, el, invoke, listen } from "./api.js";
import { app, state } from "./shared.js";
import { youtubeArgs, youtubeFields } from "./youtube-options.js";

let list = []; // platforms {} 의 결과
const cards = new Map(); // id → 카드 요소
const drafts = new Map(); // id → 입력 중인 값 { client, title, category, layout, channel, setupOpen, result }
const waiting = new Map(); // id → { url, code } 로그인 승인을 기다리는 중
const infos = new Map(); // id → platform_info 결과
const notes = new Map(); // id → { text, error } 카드 아래 알림
const loadingInfo = new Set();

function draft(id) {
  if (!drafts.has(id)) drafts.set(id, {});
  return drafts.get(id);
}

function note(id, text, error = false) {
  notes.set(id, { text, error });
}

/** 명령이 돌려준 새 목록을 받아 그 카드만 다시 그린다(다른 카드에 입력 중인 값을 지키려고). */
function accept(next, id) {
  if (Array.isArray(next)) list = next;
  redraw(id);
}

function redraw(id) {
  const p = list.find((x) => x.id === id);
  const old = cards.get(id);
  if (!p || !old) return;
  const fresh = card(p);
  cards.set(id, fresh);
  old.replaceWith(fresh);
}

async function copyText(text, input) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    input.select();
    return document.execCommand("copy");
  }
}

// ── 개발자 앱 설정 ───────────────────────────────────────────────────

function setupBox(p) {
  const d = draft(p.id);
  const missing = !p.client_id;
  const redirect = el("input", { type: "text", readOnly: true, value: p.redirect ?? "", spellcheck: false, "aria-label": "리디렉션 주소" });
  const copied = el("small", { class: "hint" });
  const client = el("input", {
    type: "text", value: d.client ?? p.client_id ?? "", spellcheck: false, autocomplete: "off",
    oninput: (e) => {
      d.client = e.target.value;
    },
  });
  const secret = p.needs_secret
    ? el("input", {
      type: "password", value: "", autocomplete: "off", spellcheck: false,
      placeholder: p.has_secret ? "저장된 값을 그대로 씁니다. 바꿀 때만 입력" : "클라이언트 시크릿",
    })
    : null;

  const save = el("button", {
    class: `btn${missing ? " btn-key" : ""}`, type: "button", text: "앱 설정 저장",
    onclick: async () => {
      if (!client.value.trim()) {
        note(p.id, "클라이언트 ID 를 넣어 주세요.", true);
        return redraw(p.id);
      }
      save.disabled = true;
      try {
        const next = await invoke("platform_config", { id: p.id, client: client.value.trim(), secret: secret?.value || null });
        d.client = undefined;
        d.setupOpen = false;
        note(p.id, "앱 설정을 저장했습니다. 이제 로그인해 주세요.");
        accept(next, p.id);
      } catch (e) {
        note(p.id, String(e), true);
        redraw(p.id);
      }
    },
  });

  const box = el("details", { class: "fold", open: missing || !!d.setupOpen },
    el("summary", { text: "개발자 앱 설정" }),
    missing ? el("p", { class: "note", text: "개발자 앱 등록이 필요합니다. 아래 리디렉션 주소를 개발자 콘솔의 앱에 등록하고, 받은 클라이언트 ID 를 여기에 넣어 주세요." }) : null,
    el("div", { class: "field" },
      el("span", { text: "리디렉션 주소 (개발자 앱에 등록)" }),
      el("div", { class: "path-row" },
        redirect,
        el("button", {
          class: "btn", type: "button", text: "복사",
          onclick: async () => {
            copied.textContent = (await copyText(p.redirect ?? "", redirect)) ? "복사했습니다." : "복사하지 못했습니다. 직접 긁어서 복사해 주세요.";
          },
        }),
      ),
      copied,
    ),
    p.help_url
      ? el("button", { class: "btn row-gap", type: "button", text: "개발자 콘솔 열기", onclick: () => invoke("open_url", { url: p.help_url }).catch((e) => { note(p.id, String(e), true); redraw(p.id); }) })
      : null,
    el("label", { class: "field" }, el("span", { text: "클라이언트 ID" }), client),
    secret ? el("label", { class: "field" }, el("span", { text: `클라이언트 시크릿${p.has_secret ? " (저장됨)" : ""}` }), secret) : null,
    secret ? el("p", { class: "hint row-gap", text: "시크릿은 이 PC 의 Windows 계정으로만 풀 수 있게 잠가서 저장하고, 화면에 다시 보여 주지 않습니다." }) : null,
    save,
  );
  box.addEventListener("toggle", () => {
    d.setupOpen = box.open;
  });
  return box;
}

// ── 로그인 ───────────────────────────────────────────────────────────

function loginBox(p) {
  const wait = waiting.get(p.id);
  if (wait) {
    return el("div", { class: "pf-wait" },
      el("p", { class: "note", text: "브라우저에서 승인해 주세요. 승인하면 여기로 돌아옵니다(최대 3분)." }),
      wait.code ? el("p", { class: "pf-code", text: wait.code, title: "브라우저에 이 코드를 넣으세요" }) : null,
      el("div", { class: "row" },
        el("button", { class: "btn", type: "button", text: "기다리는 중…", disabled: true }),
        wait.url ? el("button", { class: "btn", type: "button", text: "브라우저 다시 열기", onclick: () => invoke("open_url", { url: wait.url }).catch(() => {}) }) : null,
      ),
    );
  }
  return el("button", {
    class: "btn btn-key btn-wide", type: "button", text: `${p.name} 로그인`,
    onclick: async () => {
      waiting.set(p.id, {});
      notes.delete(p.id);
      redraw(p.id);
      let next = null;
      try {
        next = await invoke("platform_login", { id: p.id });
        note(p.id, "로그인했습니다.");
      } catch (e) {
        note(p.id, String(e), true);
      }
      waiting.delete(p.id);
      infos.delete(p.id);
      if (next) accept(next, p.id);
      else redraw(p.id);
    },
  });
}

// ── 방송 정보 ────────────────────────────────────────────────────────

async function loadInfo(id, force = false) {
  if (loadingInfo.has(id) || (!force && infos.has(id))) return;
  loadingInfo.add(id);
  try {
    const info = await invoke("platform_info", { id });
    infos.set(id, info);
    // 아직 손대지 않은 칸만 플랫폼의 지금 값으로 채운다.
    const d = draft(id);
    if (d.title === undefined || force) d.title = info.title ?? "";
    if (d.category === undefined || force) d.category = info.category_id ? { id: info.category_id, name: info.category_name || info.category_id } : null;
  } catch (e) {
    infos.set(id, null);
    note(id, String(e), true);
  }
  loadingInfo.delete(id);
  redraw(id);
}

function categoryPicker(p, d) {
  const picked = el("p", { class: "hint row-gap" });
  const results = el("ul", { class: "list pf-results" });
  const showPicked = () => {
    picked.replaceChildren(
      d.category ? `고른 카테고리: ${d.category.name}` : "고른 카테고리가 없습니다.",
      d.category
        ? el("button", {
          class: "link", type: "button", text: "지우기",
          onclick: () => {
            d.category = null;
            showPicked();
          },
        })
        : null,
    );
  };
  let turn = 0;
  const search = debounce(async (query) => {
    const mine = ++turn;
    if (!query) return results.replaceChildren();
    try {
      const found = await invoke("platform_categories", { id: p.id, query });
      if (mine !== turn) return;
      results.replaceChildren(
        ...found.map((c) =>
          el("li", {
            tabIndex: 0, role: "button",
            onclick: () => {
              d.category = { id: c.id, name: c.name };
              showPicked();
              results.replaceChildren();
            },
            onkeydown: (e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                e.currentTarget.click();
              }
            },
          }, el("span", { class: "name", text: c.name }))),
      );
      if (!found.length) results.append(el("li", { class: "sub", text: "찾은 카테고리가 없습니다." }));
    } catch (e) {
      if (mine === turn) results.replaceChildren(el("li", { class: "sub", text: String(e) }));
    }
  }, 300);
  showPicked();
  return el("div", { class: "field" },
    el("span", { text: "카테고리" }),
    el("input", { type: "text", spellcheck: false, placeholder: "카테고리 이름으로 찾기", oninput: (e) => search(e.target.value.trim()) }),
    results,
    picked,
  );
}

function connectedBox(p) {
  const d = draft(p.id);
  const f = p.features ?? {};
  const s = state.snap;
  const info = infos.get(p.id);
  if (!infos.has(p.id)) loadInfo(p.id);

  const parts = [];
  let status = "방송 정보를 불러오는 중…";
  if (infos.has(p.id)) {
    if (!info) status = "방송 정보를 불러오지 못했습니다.";
    else {
      status = info.live ? "지금 방송 중" : "지금은 방송 중이 아닙니다";
      if (f.viewers && info.live && info.viewers != null) status += ` · 시청자 ${Number(info.viewers).toLocaleString()}명`;
    }
  }
  parts.push(el("p", { class: "hint row-gap", text: status }));

  if (f.title) {
    parts.push(el("label", { class: "field" },
      el("span", { text: "방송 제목" }),
      el("input", {
        type: "text", value: d.title ?? "", spellcheck: false, maxLength: 140,
        oninput: (e) => {
          d.title = e.target.value;
        },
      })));
  }
  if (f.category) parts.push(categoryPicker(p, d));
  // 유튜브만: 공개 범위, 아동용 여부, 지연 시간, 예약해 둔 방송 고르기.
  if (p.id === "youtube" && f.key) parts.push(...youtubeFields(d, () => redraw(p.id)));

  if (s?.vertical) {
    const layout = el("select", {
      onchange: (e) => {
        d.layout = e.target.value;
      },
    },
      el("option", { value: "main", text: `가로 화면 (${s.video.width}×${s.video.height})` }),
      el("option", { value: "vertical", text: `세로 화면 (${s.vertical.width}×${s.vertical.height})` }),
    );
    layout.value = d.layout === "vertical" ? "vertical" : "main";
    parts.push(el("label", { class: "field" }, el("span", { text: "보낼 화면" }), layout));
  }

  if (!f.key) {
    parts.push(el("p", { class: "note", text: "이 플랫폼은 스트림 키를 자동으로 받아 오지 못합니다. 방송 화면의 '송출 대상'에서 서버 주소와 스트림 키를 직접 넣어 주세요." }));
  }
  if (f.title || f.category || f.key) {
    const apply = el("button", {
      class: "btn btn-key", type: "button",
      text: f.key ? "적용하고 송출 대상으로 등록" : "제목·카테고리 적용",
      disabled: !!s?.streaming,
      title: s?.streaming ? "송출 중에는 바꿀 수 없습니다" : "",
      onclick: async () => {
        apply.disabled = true;
        try {
          const done = await invoke("platform_apply", {
            id: p.id,
            title: f.title ? (d.title ?? "").trim() : "",
            category: f.category ? d.category?.id ?? null : null,
            layout: s?.vertical && d.layout === "vertical" ? "vertical" : "main",
            youtube: p.id === "youtube" ? youtubeArgs(d) : null,
          });
          state.targets = done.targets ?? state.targets;
          app.renderTargets();
          d.result = done.note || (f.key ? "송출 대상으로 등록했습니다. 방송 화면에서 '송출 시작'을 누르면 됩니다." : "적용했습니다.");
          notes.delete(p.id);
        } catch (e) {
          d.result = "";
          note(p.id, String(e), true);
        }
        redraw(p.id);
      },
    });
    parts.push(el("div", { class: "row row-gap" },
      apply,
      el("button", { class: "btn", type: "button", text: "지금 값 다시 불러오기", onclick: () => loadInfo(p.id, true) }),
    ));
  }
  if (d.result) {
    parts.push(el("p", { class: "note" },
      d.result,
      el("button", { class: "link", type: "button", text: "방송 화면으로 가기", onclick: () => app.showPage("live") }),
    ));
  }
  parts.push(el("button", {
    class: "btn btn-danger", type: "button", text: "로그아웃",
    onclick: async () => {
      try {
        const next = await invoke("platform_logout", { id: p.id });
        infos.delete(p.id);
        drafts.delete(p.id);
        note(p.id, "로그아웃했습니다.");
        accept(next, p.id);
      } catch (e) {
        note(p.id, String(e), true);
        redraw(p.id);
      }
    },
  }));
  return el("div", {}, parts);
}

// ── 채팅 창 ──────────────────────────────────────────────────────────

function chatBox(p) {
  const d = draft(p.id);
  const channel = el("input", {
    type: "text", value: d.channel ?? "", spellcheck: false,
    placeholder: p.connected ? "비워 두면 내 채널" : "채널 아이디나 주소",
    "aria-label": "채널 아이디나 주소",
    oninput: (e) => {
      d.channel = e.target.value;
    },
  });
  return el("div", { class: "field" },
    el("span", { text: "채팅 창" }),
    el("div", { class: "path-row" },
      channel,
      el("button", {
        class: "btn", type: "button", text: "채팅 창 열기",
        onclick: async () => {
          const value = channel.value.trim();
          if (!value && !p.connected) {
            note(p.id, "로그인하지 않았으면 채널 아이디나 주소를 넣어 주세요.", true);
            return redraw(p.id);
          }
          try {
            await invoke("platform_chat", { id: p.id, channel: value || null });
          } catch (e) {
            note(p.id, String(e), true);
            redraw(p.id);
          }
        },
      }),
    ),
  );
}

// ── 카드 ─────────────────────────────────────────────────────────────

const FEATURE_NAMES = { title: "방송 제목", category: "카테고리", key: "스트림 키 받기", viewers: "시청자 수", chat: "채팅 창" };

function card(p) {
  const f = p.features ?? {};
  const missing = Object.entries(FEATURE_NAMES).filter(([key]) => f[key] === false).map(([, name]) => name);
  const said = notes.get(p.id);
  return el("section", { class: "panel platform", "data-id": p.id },
    el("div", { class: "panel-head" },
      el("h2", { text: p.name }),
      el("span", { class: `pf-state${p.connected ? " is-on" : ""}`, text: p.connected ? `연결됨${p.account ? ` · ${p.account}` : ""}` : "연결 안 됨" }),
    ),
    p.note ? el("p", { class: "note", text: p.note }) : null,
    missing.length ? el("p", { class: "hint row-gap", text: `지원 안 함: ${missing.join(", ")}` }) : null,
    // 개발자 앱을 아직 등록하지 않았으면 그 입력칸을 먼저 보여 준다.
    p.client_id ? (p.connected ? connectedBox(p) : loginBox(p)) : setupBox(p),
    f.chat ? el("div", { class: "sep" }) : null,
    f.chat ? chatBox(p) : null,
    p.client_id ? el("div", { class: "sep" }) : null,
    p.client_id ? setupBox(p) : null,
    said ? el("p", { class: `msg${said.error ? " is-error" : ""}`, role: "status", text: said.text }) : null,
  );
}

function drawAll() {
  cards.clear();
  for (const p of list) cards.set(p.id, card(p));
  $("platform-list").replaceChildren(...cards.values());
  if (!list.length) $("platform-list").append(el("p", { class: "hint", text: "연동할 수 있는 플랫폼이 없습니다." }));
}

/** 연동 화면을 열 때 부른다. */
export async function openPlatforms() {
  const msg = $("platform-msg");
  msg.textContent = "";
  msg.classList.remove("is-error");
  try {
    list = await invoke("platforms");
    // 화면을 다시 열면 방송 정보는 새로 읽는다. 입력 중이던 값(drafts)은 그대로 둔다.
    for (const id of [...infos.keys()]) if (!loadingInfo.has(id)) infos.delete(id);
    drawAll();
  } catch (e) {
    msg.classList.add("is-error");
    msg.textContent = String(e);
  }
}

// ── 시청자 수 ────────────────────────────────────────────────────────

let viewers = null; // { [id]: number }
let lastViewers = 0;

function drawViewers() {
  const chip = $("chip-viewers");
  const line = $("viewers");
  const entries = Object.entries(viewers ?? {}).filter(([, count]) => typeof count === "number");
  const on = !!state.snap?.streaming && entries.length > 0;
  chip.hidden = !on;
  line.hidden = !on;
  if (!on) return;
  const total = entries.reduce((sum, [, count]) => sum + count, 0);
  const each = entries.map(([id, count]) => `${list.find((p) => p.id === id)?.name ?? id} ${count.toLocaleString()}`).join(" · ");
  chip.textContent = `시청자 ${total.toLocaleString()}`;
  chip.title = each;
  line.textContent = `시청자 ${each}`;
}

async function pollViewers() {
  const s = state.snap;
  if (!s?.streaming) {
    if (viewers) {
      viewers = null;
      drawViewers();
    }
    lastViewers = 0;
    return;
  }
  // 로그인한 플랫폼이 하나도 없으면 물어볼 것이 없다.
  if (!list.some((p) => p.connected)) return;
  const now = Date.now();
  if (now - lastViewers < 30000) return;
  lastViewers = now;
  try {
    viewers = await invoke("platform_viewers");
  } catch {
    // 한 번 못 읽어도 직전 값을 그대로 둔다.
  }
  drawViewers();
}

/** Snapshot 이 올 때마다: 송출이 멈추면 시청자 수를 바로 감춘다. */
export function renderViewers(s) {
  if (!s.streaming && viewers) {
    viewers = null;
    drawViewers();
  }
}

export function initPlatforms() {
  listen("platform-login", (e) => {
    const { id, url, code } = e.payload ?? {};
    if (!id || !waiting.has(id)) return;
    waiting.set(id, { url, code });
    redraw(id);
  });
  // 이름과 연결 상태를 미리 읽어 둔다(시청자 수 표시에 쓴다). 실패해도 조용히 넘어간다.
  invoke("platforms").then((next) => {
    if (!list.length) list = next;
  }).catch(() => {});
  setInterval(pollViewers, 5000);
}
