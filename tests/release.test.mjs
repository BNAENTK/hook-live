import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { windowsShell } from "../integrations/tiktok/vault.mjs";

const root = resolve(import.meta.dirname, "..");

test("설치 파일, 업데이트 검사와 잠금 파일이 같은 판을 사용한다", async () => {
  const file = name => readFile(join(root, name), "utf8");
  const { version } = JSON.parse(await file("crates/studio-app/tauri.conf.json"));
  const cargo = await file("Cargo.toml");
  const lock = await file("Cargo.lock");
  assert.equal(cargo.match(/^version = "(.+)"/m)?.[1], version);
  for (const name of ["studio-app", "studio-engine"]) {
    assert.match(await file("crates/" + name + "/Cargo.toml"), /^version.workspace = true/m);
    assert.ok(lock.replaceAll("\r\n", "\n").includes('name = "' + name + '"\nversion = "' + version + '"'));
  }
});

test("Streamlabs는 검증에 실패하면 설치를 취소하고 다른 버전을 보존한다",
  { skip: process.platform !== "win32" }, async () => {
    const home = await mkdtemp(join(tmpdir(), "HooK 설치 시험 "));
    try {
      const bin = join(home, "invalid");
      const plugin = join(home, "plugins", "sl-browser-plugin");
      const install = () => {
        const result = spawnSync(windowsShell, ["-NoProfile", "-NonInteractive", "-File",
          join(root, "scripts", "install-streamlabs.ps1"), "-Bin", bin, "-HookHome", home],
          { windowsHide: true, timeout: 15000 });
        assert.ifError(result.error);
        assert.equal(result.status, 1);
      };
      await mkdir(bin);
      await writeFile(join(bin, "sl-browser.exe"), "invalid");
      install();
      assert.deepEqual(await readdir(home), ["invalid", "plugins"]);
      assert.deepEqual(await readdir(join(home, "plugins")), []);
      const previous = join(plugin, "bin", "64bit");
      await mkdir(previous, { recursive: true });
      const marker = join(previous, "previous.txt");
      await writeFile(marker, "keep");
      install();
      assert.equal(await readFile(marker, "utf8"), "keep");
    } finally {
      await rm(home, { recursive: true, force: true });
    }
  });
