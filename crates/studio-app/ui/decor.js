// 꾸미기 화면: 장면 템플릿, 글자 템플릿, 스티커, 배경음악, 워터마크, NVIDIA 효과.
// 알림·위젯은 만들지 않는다(유케 오버레이가 맡는다).
import { $, debounce, el, invoke } from "./api.js";
import { icon } from "./icons.js";
import { app, baseName, state } from "./shared.js";

const TABS = [
  ["templates", "장면 템플릿"],
  ["text", "글자"],
  ["sticker", "스티커"],
  ["bgm", "배경음악"],
  ["watermark", "워터마크"],
  ["nvidia", "NVIDIA 효과"],
];

let tab = "templates";
let turn = 0; // 탭을 바꾸는 사이 늦게 온 응답은 버린다

function say(text, isError = false, action = null) {
  const msg = $("decor-msg");
  msg.textContent = text;
  msg.classList.toggle("is-error", isError);
  if (action) msg.append(el("button", { class: "link", type: "button", text: action.label, onclick: action.run }));
}

const goLive = { label: "방송 화면으로 가기", run: () => app.showPage("live") };

async function run(fn) {
  try {
    await fn();
  } catch (e) {
    say(String(e), true);
  }
}

function cardGrid(list, onPick) {
  return el("div", { class: "kinds is-many" },
    list.map((c) =>
      el("button", { type: "button", onclick: () => run(() => onPick(c)) },
        el("b", { text: c.name }),
        c.hint ? el("span", { text: c.hint }) : null,
      )),
  );
}

/** 소스를 넣은 명령의 결과({uuid, snap})를 화면에 반영한다. */
async function added(result) {
  app.apply(result.snap);
  await app.reselect();
}

// ── 장면 템플릿 ──────────────────────────────────────────────────────

async function templatesView() {
  const list = await invoke("templates");
  return el("div", {},
    el("p", { class: "note", text: "고르면 새 장면이 하나 추가되고 그 장면으로 넘어갑니다. 지금 있는 장면은 그대로 남습니다." }),
    list.length
      ? cardGrid(list, async (t) => {
        app.apply(await invoke("template_apply", { id: t.id }));
        app.afterSelection();
        say(`'${t.name}' 장면을 추가했습니다.`, false, goLive);
      })
      : el("p", { class: "hint", text: "쓸 수 있는 템플릿이 없습니다." }),
  );
}

// ── 글자 템플릿 ──────────────────────────────────────────────────────

let textDraft = "글자를 입력하세요";

async function textView() {
  const list = await invoke("text_styles");
  const text = el("input", {
    type: "text", value: textDraft, spellcheck: false,
    oninput: (e) => {
      textDraft = e.target.value;
    },
  });
  return el("div", {},
    el("label", { class: "field" }, el("span", { text: "넣을 글자" }), text),
    el("p", { class: "note", text: "모양을 고르면 지금 장면에 글자 소스가 추가됩니다. 글꼴과 색은 넣은 뒤 소스 설정에서 더 고칠 수 있습니다." }),
    list.length
      ? cardGrid(list, async (style) => {
        await added(await invoke("text_style_add", { id: style.id, text: text.value || "글자" }));
        say(`'${style.name}' 글자를 지금 장면에 넣었습니다.`, false, goLive);
      })
      : el("p", { class: "hint", text: "쓸 수 있는 글자 모양이 없습니다." }),
  );
}

// ── 스티커 ───────────────────────────────────────────────────────────

const IMAGE_FILTER = "그림 (*.png *.jpg *.jpeg *.gif *.webp *.bmp);;모든 파일 (*.*)";
let stickerMode = true; // true = 배경 투명 스티커, false = GIF
let stickerQuery = "";
let changingKey = false;

async function addLocalImage() {
  const path = await invoke("pick_file", { filter: IMAGE_FILTER, save: false, name: "", dir: null });
  if (!path) return;
  await added(await invoke("source_add", { kind: "image_source", name: baseName(path), settings: { file: path } }));
  say("그림을 지금 장면에 넣었습니다.", false, goLive);
}

function keyForm(hasKey) {
  const key = el("input", { type: "password", value: "", autocomplete: "off", spellcheck: false, placeholder: "GIPHY API 키" });
  return el("div", {},
    el("p", { class: "note", text: "GIPHY API 키가 필요합니다. developers.giphy.com 에서 무료로 앱을 만들면 키를 받을 수 있습니다. 키는 이 PC 에만 저장합니다." }),
    el("label", { class: "field" }, el("span", { text: "GIPHY API 키" }), key),
    el("div", { class: "row row-gap" },
      el("button", {
        class: "btn btn-key", type: "button", text: "키 저장",
        onclick: () => run(async () => {
          const value = key.value.trim();
          if (!value) return say("키를 넣어 주세요.", true);
          // 다른 설정을 덮어쓰지 않게 지금 값을 읽어 키만 바꾼다.
          const fresh = await invoke("prefs_get");
          const saved = await invoke("prefs_save", { prefs: { ...fresh, giphy_key: value } });
          state.prefs = saved.prefs;
          app.apply(saved.snap);
          changingKey = false;
          say("키를 저장했습니다.");
          draw();
        }),
      }),
      el("button", { class: "btn", type: "button", text: "developers.giphy.com 열기", onclick: () => run(() => invoke("open_url", { url: "https://developers.giphy.com/" })) }),
      hasKey ? el("button", { class: "btn", type: "button", text: "취소", onclick: () => { changingKey = false; draw(); } }) : null,
    ),
  );
}

function stickerSearch() {
  const results = el("div", { class: "stickers" });
  const hint = el("p", { class: "hint row-gap", text: "검색어를 넣으면 결과가 나옵니다. 누르면 지금 장면에 들어갑니다." });
  let searchTurn = 0;
  const search = async () => {
    const mine = ++searchTurn;
    const query = stickerQuery.trim();
    if (!query) {
      results.replaceChildren();
      hint.textContent = "검색어를 넣으면 결과가 나옵니다. 누르면 지금 장면에 들어갑니다.";
      return;
    }
    hint.textContent = "찾는 중…";
    try {
      const found = await invoke("giphy_search", { query, stickers: stickerMode });
      if (mine !== searchTurn) return;
      hint.textContent = found.length ? "누르면 지금 장면에 들어갑니다. GIPHY 제공." : "찾은 것이 없습니다.";
      results.replaceChildren(
        ...found.map((g) =>
          el("button", {
            type: "button", title: g.title || "스티커",
            onclick: () => run(async () => {
              await added(await invoke("sticker_add", { url: g.url, name: g.title || "스티커" }));
              say("스티커를 지금 장면에 넣었습니다.", false, goLive);
            }),
          }, el("img", { src: g.preview, alt: g.title || "스티커", loading: "lazy", draggable: false }))),
      );
    } catch (e) {
      if (mine !== searchTurn) return;
      results.replaceChildren();
      hint.textContent = "";
      say(String(e), true);
    }
  };
  const later = debounce(search, 400);
  const input = el("input", {
    type: "text", value: stickerQuery, spellcheck: false, placeholder: "예: 하트, 박수, cat",
    oninput: (e) => {
      stickerQuery = e.target.value;
      later();
    },
    onkeydown: (e) => {
      if (e.key === "Enter") search();
    },
  });
  const seg = el("div", { class: "seg" },
    [[true, "스티커 (배경 투명)"], [false, "GIF"]].map(([mode, label]) =>
      el("button", {
        type: "button", class: stickerMode === mode ? "is-on" : "", text: label,
        onclick: () => {
          stickerMode = mode;
          for (const b of seg.children) b.classList.toggle("is-on", b.textContent === label);
          search();
        },
      })),
  );
  if (stickerQuery.trim()) search();
  return el("div", {},
    el("div", { class: "row row-gap" }, seg,
      el("button", { class: "link", type: "button", text: "API 키 바꾸기", onclick: () => { changingKey = true; draw(); } })),
    el("label", { class: "field" }, el("span", { text: "찾기" }), input),
    hint,
    results,
  );
}

async function stickerView() {
  state.prefs = await invoke("prefs_get");
  const hasKey = !!state.prefs.giphy_key;
  return el("div", {},
    el("div", { class: "row row-gap" },
      el("button", { class: "btn", type: "button", text: "내 PC 그림 넣기", onclick: () => run(addLocalImage) }),
      el("span", { class: "hint", text: "PNG·JPG·GIF·WebP 그림을 지금 장면에 넣습니다." }),
    ),
    el("div", { class: "sep" }),
    !hasKey || changingKey ? keyForm(hasKey) : stickerSearch(),
  );
}

// ── 배경음악 ─────────────────────────────────────────────────────────

const MUSIC_FILTER = "음악 (*.mp3 *.wav *.ogg *.flac *.m4a *.aac *.opus);;모든 파일 (*.*)";
let bgm = null; // bgm_state 의 결과
let bgmBusy = false;

function showBgm(next) {
  bgm = next;
  if (state.page === "decor" && tab === "bgm") $("decor-body").replaceChildren(bgmNode());
}

const bgmDo = (cmd, args = {}) => run(async () => showBgm(await invoke(cmd, args)));

function bgmNode() {
  const files = bgm.files ?? [];
  const volumeText = el("span", { class: "unit", text: `${Number(bgm.volume ?? 0).toFixed(0)} dB` });
  const volume = el("input", {
    type: "range", min: -60, max: 0, step: 1, value: bgm.volume ?? 0, "aria-label": "배경음악 음량",
    oninput: (e) => {
      const db = Number(e.target.value);
      bgm.volume = db;
      volumeText.textContent = `${db.toFixed(0)} dB`;
      invoke("bgm_volume", { db }).catch((err) => say(String(err), true));
    },
  });
  const playButton = (name, title, onclick, disabled = false) =>
    el("button", { class: "btn btn-icon", type: "button", title, "aria-label": title, disabled, onclick }, icon(name));

  return el("div", {},
    el("p", { class: "note", text: "방송에 깔리는 음악입니다. 목록의 곡을 차례로(또는 섞어서) 틉니다. 저작권이 풀린 음악만 쓰세요." }),
    el("div", { class: "row row-gap" },
      bgm.playing
        ? playButton("stop", "정지", () => bgmDo("bgm_stop"))
        : playButton("play", "재생", () => bgmDo("bgm_play", { index: null }), !files.length),
      playButton("next", "다음 곡", () => bgmDo("bgm_next"), files.length < 2),
      el("span", { class: "hint", text: bgm.playing && bgm.name ? `지금 나오는 곡: ${bgm.name}` : "멈춰 있습니다." }),
    ),
    el("div", { class: "field" },
      el("span", { text: "음량" }),
      el("div", { class: "balance-row" }, volume, volumeText),
    ),
    el("label", { class: "check" },
      el("input", { type: "checkbox", checked: !!bgm.shuffle, onchange: (e) => bgmDo("bgm_set", { files, shuffle: e.target.checked }) }),
      "섞어서 틀기",
    ),
    el("ul", { class: "list bgm-list" },
      files.map((path, index) =>
        el("li", {
          class: index === bgm.index && bgm.playing ? "is-on" : "",
          tabIndex: 0, role: "button", title: path,
          onclick: () => bgmDo("bgm_play", { index }),
          onkeydown: (e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              e.currentTarget.click();
            }
          },
        },
          el("span", { class: "name", text: baseName(path) }),
          el("button", {
            class: "mini", type: "button", text: "－", title: "목록에서 빼기",
            onclick: (e) => {
              e.stopPropagation();
              bgmDo("bgm_set", { files: files.filter((_, i) => i !== index), shuffle: !!bgm.shuffle });
            },
          }),
        )),
    ),
    files.length ? null : el("p", { class: "hint row-gap", text: "목록이 비어 있습니다. 음악 파일을 추가하세요." }),
    el("button", {
      class: "btn", type: "button", text: "음악 파일 추가",
      onclick: () => run(async () => {
        const path = await invoke("pick_file", { filter: MUSIC_FILTER, save: false, name: "", dir: null });
        if (!path) return;
        if (files.includes(path)) return say("이미 목록에 있는 파일입니다.", true);
        showBgm(await invoke("bgm_set", { files: [...files, path], shuffle: !!bgm.shuffle }));
      }),
    }),
  );
}

async function bgmView() {
  bgm = await invoke("bgm_state");
  return bgmNode();
}

// ── 워터마크 ─────────────────────────────────────────────────────────

const CORNERS = [["tl", "왼쪽 위"], ["tr", "오른쪽 위"], ["bl", "왼쪽 아래"], ["br", "오른쪽 아래"]];

function slider(label, min, max, value, unit) {
  const text = el("span", { class: "unit", text: `${value}${unit}` });
  const input = el("input", {
    type: "range", min, max, step: 1, value, "aria-label": label,
    oninput: () => {
      text.textContent = `${input.value}${unit}`;
    },
  });
  return { input, node: el("div", { class: "field" }, el("span", { text: label }), el("div", { class: "balance-row" }, input, text)) };
}

async function watermarkView() {
  state.prefs = await invoke("prefs_get");
  const now = state.prefs.watermark;
  const w = { path: "", opacity: 80, size: 15, corner: "br", margin: 24, ...(now ?? {}) };
  const path = el("input", { type: "text", value: w.path, spellcheck: false, placeholder: "그림 파일(배경이 투명한 PNG 가 좋습니다)" });
  const opacity = slider("진하기 (0 = 안 보임, 100 = 또렷함)", 0, 100, w.opacity, "%");
  const size = slider("크기 (화면 너비에서 차지하는 비율)", 5, 100, w.size, "%");
  const corner = el("select", {}, CORNERS.map(([value, text]) => el("option", { value, text })));
  corner.value = w.corner;
  const margin = el("input", { type: "number", min: 0, max: 500, step: 1, value: w.margin });

  const send = (spec, done) => run(async () => {
    app.apply(await invoke("watermark_set", { spec }));
    state.prefs = { ...state.prefs, watermark: spec };
    say(done);
    draw();
  });

  return el("div", { class: "narrow" },
    el("p", { class: "note", text: now ? "워터마크가 켜져 있습니다. 모든 장면 위에 항상 보입니다." : "로고 같은 그림을 모든 장면 위 한쪽 구석에 항상 띄웁니다." }),
    el("div", { class: "field" },
      el("span", { text: "그림" }),
      el("div", { class: "path-row" },
        path,
        el("button", {
          class: "btn", type: "button", text: "찾기",
          onclick: () => run(async () => {
            const picked = await invoke("pick_file", { filter: IMAGE_FILTER, save: false, name: "", dir: null });
            if (picked) path.value = picked;
          }),
        }),
      ),
    ),
    opacity.node,
    size.node,
    el("div", { class: "grid2" },
      el("label", { class: "field" }, el("span", { text: "놓을 구석" }), corner),
      el("label", { class: "field" }, el("span", { text: "가장자리에서 띄우기(px)" }), margin),
    ),
    el("div", { class: "row" },
      el("button", {
        class: "btn btn-key", type: "button", text: now ? "바꾼 값 적용" : "워터마크 켜기",
        onclick: () => {
          if (!path.value.trim()) return say("그림 파일을 골라 주세요.", true);
          send({
            path: path.value.trim(),
            opacity: Number(opacity.input.value),
            size: Number(size.input.value),
            corner: corner.value,
            margin: Math.max(0, Math.round(Number(margin.value) || 0)),
          }, "워터마크를 적용했습니다.");
        },
      }),
      now ? el("button", { class: "btn", type: "button", text: "워터마크 끄기", onclick: () => send(null, "워터마크를 껐습니다.") }) : null,
    ),
  );
}

// ── NVIDIA 효과 ──────────────────────────────────────────────────────

let nvidiaTarget = "";

async function nvidiaView() {
  const list = await invoke("nvidia_filters");
  if (!list.length) {
    return el("p", { class: "note", text: "NVIDIA RTX 그래픽 카드와 NVIDIA Broadcast SDK 가 있어야 합니다. 얼굴 보정은 지원하지 않습니다." });
  }
  const s = state.snap;
  // 지금 장면의 소스와 믹서의 소리 소스 가운데 걸 곳을 고른다.
  const sources = new Map();
  for (const it of s?.items ?? []) {
    sources.set(it.uuid, it.name);
    for (const child of it.children ?? []) sources.set(child.uuid, `${it.name} › ${child.name}`);
  }
  for (const a of s?.audio ?? []) if (!sources.has(a.uuid)) sources.set(a.uuid, `${a.name} (소리)`);
  if (!sources.size) return el("p", { class: "note", text: "효과를 걸 소스가 없습니다. 방송 화면에서 카메라나 마이크를 먼저 추가해 주세요." });

  const picked = s.items.find((it) => it.id === s.selected)?.uuid;
  if (!sources.has(nvidiaTarget)) nvidiaTarget = picked ?? sources.keys().next().value;
  const target = el("select", {
    onchange: (e) => {
      nvidiaTarget = e.target.value;
    },
  }, [...sources].map(([uuid, name]) => el("option", { value: uuid, text: name })));
  target.value = nvidiaTarget;

  return el("div", {},
    el("p", { class: "note", text: "NVIDIA 그래픽 카드로 배경을 지우거나 소음을 없앱니다. 영상 효과는 카메라 같은 영상 소스에, 소리 효과는 마이크 같은 소리 소스에 거세요. 얼굴 보정은 지원하지 않습니다." }),
    el("label", { class: "field narrow" }, el("span", { text: "효과를 걸 소스" }), target),
    el("div", { class: "kinds is-many" },
      list.map((f) =>
        el("button", {
          type: "button", title: "고른 소스에 걸기",
          onclick: () => run(async () => {
            const uuid = target.value;
            await invoke("filter_add", { uuid, kind: f.id });
            say(`'${f.name}' 을(를) '${sources.get(uuid)}' 에 걸었습니다.`, false, {
              label: "필터 설정 열기",
              run: () => {
                app.showPage("live");
                app.openDrawer(uuid, "filters");
              },
            });
          }),
        },
          el("b", { text: f.name }),
          f.hint ? el("span", { text: f.hint }) : null,
          el("span", { class: "pick-go", text: "고른 소스에 걸기" }),
        )),
    ),
  );
}

// ── 그리기, 연결 ─────────────────────────────────────────────────────

const VIEWS = { templates: templatesView, text: textView, sticker: stickerView, bgm: bgmView, watermark: watermarkView, nvidia: nvidiaView };

async function draw() {
  const mine = ++turn;
  for (const b of $("decor-tabs").querySelectorAll("button")) b.classList.toggle("is-on", b.dataset.tab === tab);
  const body = $("decor-body");
  try {
    const node = await VIEWS[tab]();
    if (mine === turn) body.replaceChildren(node);
  } catch (e) {
    if (mine !== turn) return;
    body.replaceChildren();
    say(String(e), true);
  }
}

/** 꾸미기 화면을 열 때 부른다. */
export function openDecor() {
  say("");
  draw();
}

/** Snapshot 이 올 때마다: 곡이 넘어가면 배경음악 목록의 표시를 맞춘다. */
let bgmSeen = "";
export function renderDecor(s) {
  if (state.page !== "decor" || tab !== "bgm" || !bgm || !s.bgm || bgmBusy) return;
  // Snapshot 쪽 값이 바뀌었을 때만 다시 읽는다(매초 되풀이해 읽지 않게).
  const seen = `${s.bgm.index}|${s.bgm.playing}|${s.bgm.count}`;
  if (seen === bgmSeen) return;
  bgmSeen = seen;
  if (s.bgm.index === bgm.index && s.bgm.playing === bgm.playing) return;
  bgmBusy = true;
  invoke("bgm_state").then(showBgm).catch(() => {}).finally(() => {
    bgmBusy = false;
  });
}

export function initDecor() {
  $("decor-tabs").replaceChildren(
    ...TABS.map(([id, label]) =>
      el("button", {
        type: "button", "data-tab": id, text: label,
        onclick: () => {
          if (tab === id) return;
          tab = id;
          say("");
          $("decor-body").replaceChildren();
          draw();
        },
      })),
  );
}
