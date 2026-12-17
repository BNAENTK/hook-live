// No credentials, external login, display capture or public streaming in this check.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { mkdtempSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { setTimeout as wait } from "node:timers/promises";

const output = resolve(process.argv[2]);
const runtime = join(output, "hook-login");
const env = { ...process.env };
for (const k of Object.keys(env)) {
  if (/^(HOOK_TIKTOK_|NODE_OPTIONS$|NODE_PATH$|ELECTRON_RUN_AS_NODE$)/i.test(k)) delete env[k];
}
const opts = { env, windowsHide: true, encoding: "utf8", timeout: 30000 };
function run(file, args, expected = 0) {
  const proc = spawnSync(file, args, opts);
  if (proc.error) throw proc.error;
  assert.equal(proc.status, expected, proc.stderr?.slice(-400) || file);
  return proc.stdout;
}
for (const file of ["main.cjs", "login.cjs"]) {
  assert.deepEqual(readFileSync(join(runtime, "login", file)),
    readFileSync(join(import.meta.dirname, "../crates/studio-app/login", file)));
}
const electron = join(runtime, "electron.exe");
run(electron, [join(runtime, "login/main.cjs")], 10);
run(electron, [join(import.meta.dirname, "../tests/electron-callback.cjs")], 42);
console.log("Electron", readFileSync(join(runtime, "version"), "utf8").trim(),
  "설정 누락 차단과 모의 로그인 콜백 통과");

const socket = createServer();
socket.listen(0, "127.0.0.1");
await once(socket, "listening");
const port = socket.address().port;
await new Promise(resolve => socket.close(resolve));
const file = join(mkdtempSync(join(tmpdir(), "hook-rtmp-")), "local.flv");
const sink = spawn("ffmpeg", ["-nostdin", "-v", "error", "-listen", "1", "-i",
  `rtmp://127.0.0.1:${port}/live/test`, "-c", "copy", file],
  { ...opts, stdio: "ignore" });
const closed = once(sink, "close");
try {
  await once(sink, "spawn");
  await wait(550);
  assert.equal(sink.exitCode, null);
  run(join(output, "smoke.exe"), ["--loopback", String(port)]);
  const [exitCode] = await closed;
  assert.equal(exitCode, 0, "로컬 RTMP 수신 실패");
  const info = JSON.parse(run("ffprobe", ["-v", "error", "-count_frames", "-show_entries",
    "stream=codec_name,codec_type,width,height,nb_read_frames:format=duration", "-of", "json", file]));
  const video = info.streams.find(s => s.codec_type === "video");
  const audio = info.streams.find(s => s.codec_type === "audio");
  assert.equal(video.codec_name, "h264");
  assert.equal(video.width, 360);
  assert.equal(video.height, 640);
  assert.ok(Number(video.nb_read_frames) >= 60);
  assert.ok(Number(info.format.duration) >= 3);
  assert.equal(audio.codec_name, "aac");
  assert.ok(Number(audio.nb_read_frames) > 0);
  console.log(JSON.stringify(info), file);
} finally {
  if (sink.exitCode === null) sink.kill();
}
