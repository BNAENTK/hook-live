// 고급 출력 설정 화면이 쓰는 셈. 화면 요소를 건드리지 않아 따로 시험할 수 있다.

// Recording uses every selected track. The replay encoder only takes the first.
export function recordingBudget(rate, video, audio, seconds, limitMb) {
  if (!["cbr", "vbr"].includes(rate) || !video || !audio.length) return null;
  const gb = (video + audio.reduce((total, k) => total + k, 0)) * 3600 / 8_000_000;
  const mb = Math.ceil((video + audio[0]) * seconds * 1000 / (8 * 1024 * 1024));
  return { gb, mb, limited: mb > limitMb };
}

/** OBS 의 "일반 FPS 값" 목록: [보여 줄 글자, 분자, 분모]. */
export const COMMON_FPS = [
  ["10", 10, 1],
  ["20", 20, 1],
  ["24 NTSC", 24000, 1001],
  ["25 PAL", 25, 1],
  ["29.97", 30000, 1001],
  ["30", 30, 1],
  ["48", 48, 1],
  ["50 PAL", 50, 1],
  ["59.94", 60000, 1001],
  ["60", 60, 1],
  ["120", 120, 1],
];

/** 옛 설정의 인코더 이름이 가리키는 인코더 id. */
export const OLD_ENCODERS = { x264: "obs_x264", nvenc: "obs_nvenc_h264_tex", amf: "h264_texture_amf", qsv: "obs_qsv11_v2" };

/** `가로x세로` 를 읽는다. 읽지 못하면 null. 인코더가 받게 짝수로 맞춘다. */
export function parseSize(text) {
  const found = /^\s*(\d{2,5})\s*[x×*]\s*(\d{2,5})\s*$/i.exec(String(text ?? ""));
  if (!found) return null;
  const width = Number(found[1]) & ~1;
  const height = Number(found[2]) & ~1;
  if (width < 32 || height < 32 || width > 7680 || height > 4320) return null;
  return { width, height };
}

/** 캔버스를 줄인 출력 크기 후보(OBS 와 같은 배율). 캔버스 자신이 맨 앞이다. */
export function scaledSizes(width, height) {
  const out = [];
  for (const div of [1, 1.25, 1.5, 1.75, 2, 2.25, 2.5, 2.75, 3]) {
    const w = Math.round(width / div) & ~1;
    const h = Math.round(height / div) & ~1;
    if (w < 32 || h < 32) continue;
    const text = `${w}x${h}`;
    if (!out.includes(text)) out.push(text);
  }
  return out;
}

/**
 * 저장된 fps 를 화면의 세 방식 가운데 하나로 푼다.
 * `fps` 는 정수 값, `num`/`den` 은 분수 값(없으면 0)이다.
 */
export function fpsView(fps, num, den) {
  const fraction = num > 0 && den > 0;
  const n = fraction ? num : fps;
  const d = fraction ? den : 1;
  const common = COMMON_FPS.findIndex(([, cn, cd]) => cn * d === n * cd);
  if (common >= 0) return { mode: "common", common, int: fps, num: COMMON_FPS[common][1], den: COMMON_FPS[common][2] };
  if (d === 1) return { mode: "integer", common: 5, int: n, num: n, den: 1 };
  return { mode: "fraction", common: 5, int: fps, num: n, den: d };
}

/**
 * 화면에서 고른 fps 를 저장 형식으로. 정수면 분수 칸은 0 으로 둔다.
 * 범위를 벗어나면 null.
 */
export function fpsValue(num, den) {
  if (!Number.isInteger(num) || !Number.isInteger(den) || num < 1 || den < 1) return null;
  const real = num / den;
  if (real < 1 || real > 240) return null;
  if (num % den === 0) return { fps: num / den, fps_num: 0, fps_den: 0 };
  return { fps: Math.max(1, Math.round(real)), fps_num: num, fps_den: den };
}

/**
 * 색 형식과 색 공간이 어울리지 않을 때의 경고. OBS 설정 화면과 같은 조건이다.
 * 어울리면 빈 글자.
 */
export function colorWarning(format, space) {
  const precise = ["P010", "P216", "P416"];
  if (space === "2100PQ" || space === "2100HLG") {
    if (precise.includes(format)) return "";
    if (format === "I010") return "경고: NV12·P010 이 아닌 색 형식은 주로 녹화용이며 송출에는 권하지 않습니다. 색 형식을 바꾸느라 송출 때 CPU 를 더 쓸 수 있습니다.";
    return "경고: Rec. 2100 은 더 정밀한 색 형식(P010 등)과 함께 써야 합니다.";
  }
  if (format === "NV12") return "";
  if (format === "I010" || precise.includes(format)) return "경고: 정밀도가 높은 색 형식은 보통 HDR 색 공간(Rec. 2100)과 함께 씁니다.";
  return "경고: NV12·P010 이 아닌 색 형식은 주로 녹화용이며 송출에는 권하지 않습니다. 색 형식을 바꾸느라 송출 때 CPU 를 더 쓸 수 있습니다.";
}

/** 받는 코덱 목록(`takes`)으로 인코더를 거른다. 목록이 비어 있으면 가리지 않는다. */
export function encodersFor(encoders, video, takes) {
  return encoders.filter((e) => e.video === video && (!takes?.length || takes.includes(e.codec)));
}

/** 저장할 때 녹화 형식 id 에 맞는 옛 칸(`record_format`)의 값. 옛 칸은 네 가지만 받는다. */
export function oldFormat(ext) {
  return ["mp4", "mkv", "mov", "flv"].includes(ext) ? ext : "mkv";
}

/** 트위치로 보내는 주소인지. 엔진의 판단과 같다. */
export function isTwitch(server) {
  const lower = String(server ?? "").toLowerCase();
  return lower.includes(".twitch.tv") || lower.includes(".live-video.net");
}
