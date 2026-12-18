// Run explicitly with node tests/split-loopback.mjs <path-to-smoke.exe>.
// No user collection or credentials are read. Both listeners bind to loopback.
import assert from "node:assert/strict";
import { spawn, execFile, execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { promisify } from "node:util";
import { once } from "node:events";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const exe = resolve(process.argv[2]);
const port = Number(process.argv[3] ?? 28371);
assert(Number.isInteger(port) && port >= 1024 && port < 65535);
const vertical = process.argv[4] === "vertical";
const fixture = process.argv[5] === "overlay-fixture";
const servers = [];
const pages = new Set();
const dir = mkdtempSync(join(tmpdir(), "hook-split-"));
const files = ["program", "fixed"].map(name => join(dir, name + ".flv"));
const listeners = files.map((file, i) => spawn("ffmpeg", [
  "-loglevel", "fatal", "-listen", "1", "-i", "rtmp://127.0.0.1:" + (port + i) + "/live/test",
  "-c", "copy", file,
], { windowsHide: true, stdio: "ignore" }));
try {
  // Optional offline stand-in. Refuse to run if another app already owns the local port.
  if (fixture) for (const host of ["127.0.0.1", "::1"]) {
    const server = createServer((req, res) => {
      const timer = req.url === "/overlay/countdown?page=countdown";
      const rank = req.url === "/overlay/excel-board?page=excel";
      if (!timer && !rank) { res.writeHead(404).end(); return; }
      pages.add(timer ? "timer" : "rank");
      res.writeHead(200, { "Content-Type": "text/html", "Cache-Control": "no-store" });
      res.end("<body style='background:" + (timer ? "#ff00ff" : "#00ff00") + "!important'></body>");
    });
    servers.push(server);
    server.listen(18191, host);
    await once(server, "listening");
  }
  const exits = listeners.map(child => once(child, "exit"));
  await delay(900);
  assert(listeners.every(child => child.exitCode == null), "Local receiver not ready");
  const { stdout: log } = await promisify(execFile)(exe, ["--split", String(port), vertical ? "vertical" : "main", fixture ? "overlay-fixture" : ""], {
    cwd: dirname(exe), timeout: 60000, windowsHide: true, encoding: "utf8",
    env: { ...process.env, APPDATA: join(dir, "roaming"), LOCALAPPDATA: join(dir, "local") },
  });
  assert(log.includes("Split loopback stopped"));
  if (fixture) assert.equal(pages.size, 2);
  await Promise.race([Promise.all(exits), delay(3000, null, { ref: false })]);
  for (const [i, file] of files.entries()) {
    const dims = execFileSync("ffprobe", ["-v", "error", "-select_streams", "v:0", "-show_entries",
      "stream=width,height", "-of", "csv=p=0", file], { windowsHide: true, encoding: "utf8" }).trim();
    assert.equal(dims, Boolean(i) !== vertical ? "360,640" : "640,360");
    const rgb = execFileSync("ffmpeg", ["-v", "error", "-i", file, "-pix_fmt", "rgb24", "-f", "rawvideo", "-"],
      { windowsHide: true, maxBuffer: 240 * 1024 * 1024 });
    const stride = 640 * 360 * 3;
    assert(rgb.length >= 72 * stride && rgb.length % stride === 0);
    let first = 0, second = 0, sequence = "";
    for (let offset = 0; offset < rgb.length; offset += stride) {
      const center = offset + 3 * (640 * 180 + 320);
      if (i) {
        // Scan every decoded pixel, not only the center or an average.
        for (let p = offset; p < offset + stride; p += 3) {
          if (rgb[p + 1] > 36 || rgb[p + 2] > rgb[p] + 36)
            assert.fail("Overlay or program color in fixed frame " + offset / stride);
        }
        const code = rgb[center] < 30 ? "K" : rgb[center + 2] > 180 ? "M" : "R";
        if (!sequence.endsWith(code)) sequence += code;
        if (rgb[center] > 180) first++;
        if (rgb[center] < 30) second++;
      } else {
        if (rgb[center + 1] > 180) first++;
        if (rgb[center + 2] > 180) second++;
      }
    }
    if (i) assert.match(sequence, fixture ? /^K?RMRMRMKM(RK)$/ : /^K?RMKMRK$/, sequence);
    assert(first > 12 && second > 12);
    console.log(dims, rgb.length / stride, "frames", first, second);
  }
  console.log("PASS", dir);
} finally {
  for (const s of servers) { s.closeAllConnections(); s.close(); }
  for (const child of listeners) if (child.exitCode == null) child.kill();
}
