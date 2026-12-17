import { once } from "node:events";
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdtemp, rm, readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { sessionManager } from "../integrations/tiktok/session.mjs";
import { windowsVault, windowsShell } from "../integrations/tiktok/vault.mjs";
import { localVerifier } from "../integrations/tiktok/sandbox.mjs";
import { configureDeveloperKey } from "../integrations/tiktok/setup-local.mjs";
import { settings, sessionAction, redirect, verify } from "../crates/studio-app/login/login.cjs";

const client = { clientKey: "fixture-key", clientSecret: "fixture-secret" };

test("일회성 키 설정은 동일 출처와 요청 검증값을 요구하고 기존 값을 덮어쓰지 않는다", async () => {
  const vault = { credentials: memory() };
  const ready = Promise.withResolvers();
  const finished = configureDeveloperKey(vault, ready.resolve, 5000);
  const url = await ready.promise;
  const page = await fetch(url, { headers: { "Sec-Fetch-Dest": "document" } });
  assert.equal(page.status, 200);
  assert.equal(page.headers.get("referrer-policy"), "same-origin");
  const nonce = (await page.text()).match(/name="nonce" value="([a-f0-9]+)"/)[1];
  const send = (origin, value) => fetch(url, {
    method: "POST", headers: { origin, "Sec-Fetch-Site": "same-origin",
      "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ nonce: value, secret: client.clientSecret }),
  });
  assert.equal((await send("https://example.invalid", nonce)).status, 403);
  assert.equal((await send(url, "bad")).status, 400);
  assert.equal(vault.credentials.read(), undefined);
  const response = await send(url, nonce);
  assert.equal(response.status, 200);
  assert.equal((await response.text()).includes(client.clientSecret), false);
  await finished;
  assert.equal(vault.credentials.read().clientSecret, client.clientSecret);
  await assert.rejects(configureDeveloperKey(vault, () => {}), /Already configured/);
});
const token = { access_token: "fixture-access", refresh_token: "fixture-refresh", open_id: "fixture-id",
  scope: "user.info.basic", expires_in: 600, refresh_expires_in: 5000 };
function memory() {
  return { read() { return this.data; }, write(value) { this.data = value; }, clear() { this.data = null; } };
}

test("재시작 후 복원하고 동시 갱신은 하나로 합치며 교체된 토큰만 사용한다", async () => {
  const store = memory();
  let time = 1000, calls = 0;
  const make = () => sessionManager(store, client, async (url, req) => {
    assert.equal(url, "https://open.tiktokapis.com/v2/oauth/token/");
    assert.equal(req.headers["Content-Type"], "application/x-www-form-urlencoded");
    assert.equal(req.body.get("grant_type"), "refresh_token");
    assert.equal(req.body.get("refresh_token"), calls ? "rotated-1" : token.refresh_token);
    return Response.json({ ...token, refresh_token: "rotated-" + ++calls });
  }, () => time);
  await make().remember(token);
  const manager = make();
  assert.equal(await manager.run("status"), "connected");
  assert.equal(calls, 0);
  time += 500000;
  assert.deepEqual(await Promise.all([manager.run("status"), manager.run("status")]), ["connected","connected"]);
  assert.equal(calls, 1);
  time += 500000;
  assert.equal(await make().run("status"), "connected");
  assert.equal(store.data.refresh, "rotated-2");
});

test("통신 실패와 계정 불일치 시 기존 자료를 덮어쓰지 않고 만료 시 삭제한다", async () => {
  const store = memory();
  const make = (reply, time = 700000) => sessionManager(store, client, reply, () => time);
  await make(null, 0).remember(token);
  for (const response of [() => { throw Error(); }, () => Response.json({ ...token, open_id: "other" }),
    () => Response.json({ ...token, scope: "" }), () => Response.json({error: "server_error"})]) {
    assert.equal(await make(response).run("status"), "unavailable");
    assert.equal(store.data.open_id, token.open_id);
  }
  assert.equal(await make(() => Response.json({error:"invalid_grant"})).run("status"), "expired");
  assert.equal(store.data, null);
  await make(null, 0).remember(token);
  assert.equal(await make(null, 6000000).run("status"), "expired");
  assert.equal(store.data, null);
});

test("연결 해제는 로컬 삭제와 원격 취소를 구분한다", async () => {
  for (const ok of [true, false]) {
    const store = memory();
    const m = sessionManager(store, client, async (url, req) => {
      assert.equal(url, "https://open.tiktokapis.com/v2/oauth/revoke/");
      assert.equal(req.body.get("token"), token.access_token);
      return ok ? new Response(null, { status: 204 }) : Response.json({error:"offline"});
    });
    await m.remember(token);
    assert.equal(await m.run("logout"), ok ? "signed_out" : "local_only");
    assert.equal(await m.run("status"), "signed_out");
  }
});

test("Windows DPAPI와 로컬 HTTPS 재시작, 인증되지 않은 접근 차단", { skip: process.platform !== "win32" }, async () => {
  const root = await mkdtemp(join(tmpdir(), "hook-dpapi-test-"));
  const vault = windowsVault(client.clientKey, root);
  const release = await vault.lock();
  let server;
  try {
    await assert.rejects(windowsVault(client.clientKey, root).lock());
    const cert = JSON.parse(execFileSync(windowsShell, ["-NoProfile", "-File",
      join(import.meta.dirname, "../integrations/tiktok/sandbox-input.ps1"), "-Fixture"], { windowsHide: true }));
    const start = () => localVerifier({ ...cert, ...client }, async url =>
      url.endsWith("/revoke/") ? new Response("{}") : Response.json(token), undefined, undefined,
      windowsVault(client.clientKey, root).tokens);
    server = await start();
    const cfg = settings(server.client);
    assert.equal(await sessionAction(cfg, "status"), "signed_out");
    const data = {code: "test", code_verifier: "a".repeat(96), redirect_uri: redirect};
    const bad = settings({...server.client, HOOK_TIKTOK_SESSION_AUTH: "0".repeat(64)});
    await assert.rejects(sessionAction(bad, "logout"));
    assert.equal(await verify(cfg.url, data, cfg.transport), true);
    server.close();
    const [file] = await readdir(root);
    const raw = await readFile(join(root, file));
    for (const text of Object.values(token).filter(t => typeof t === "string")) assert.equal(raw.includes(text), false);
    server = await start();
    const again = settings(server.client);
    assert.equal(await sessionAction(again, "status"), "connected");
    if (process.env.HOOK_TEST_APP_DIR) {
      const runtime = join(process.env.HOOK_TEST_APP_DIR, "hook-login");
      // Run the checked-in entry point. A stale helper used to open the browser with the fixture key.
      const entry = join(import.meta.dirname, "../crates/studio-app/login/main.cjs");
      for (const [args, expected] of [[["--hook-status"], 21], [[], 10], [["--hook-login"], 10]]) {
        const check = spawn(join(runtime, "electron.exe"), [entry, "--user-data-dir=" + join(root, "electron"), ...args],
          { env: { ...process.env, ...server.client }, windowsHide: true, timeout: 12000 });
        assert.equal((await once(check, "exit"))[0], expected);
      }
      await rm(join(root, "electron"), { recursive: true, force: true, maxRetries: 4 });
    }
    assert.equal(await sessionAction(again, "logout"), "signed_out");
    assert.deepEqual(await readdir(root), []);
  } finally { server?.close(); release(); await rm(root, {recursive:true,force:true}); }
});
