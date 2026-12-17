// Separate test entry point. Never used by the installed login command.
const { app } = require("electron");
const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const { authorize, settings, verify, redirect } = require("../crates/studio-app/login/login.cjs");
app.disableHardwareAcceleration();
app.whenReady().then(async () => {
  let challenge;
  const local = process.env.HOOK_TEST_LOCAL_VERIFIER === "1" ? settings(process.env) : null;
  if (local) {
    assert.equal(local.url.hostname, "127.0.0.1");
    assert.equal(local.key, "demo");
    assert.ok(local.transport);
    assert.equal(process.env.HOOK_TIKTOK_CLIENT_SECRET, undefined);
  }
  const result = await authorize(local?.key ?? "test-client", async auth => {
    const query = new URL(auth).searchParams;
    challenge = query.get("code_challenge");
    const url = new URL(query.get("redirect_uri"));
    assert.equal(url.hostname, "127.0.0.1");
    if (local) assert.equal(url.href, redirect);
    url.search = new URLSearchParams({ state: query.get("state"), code: "local-fixture" });
    assert.equal((await fetch(url)).status, 200);
  }, async data => data.code === "local-fixture" &&
     createHash("sha256").update(data.code_verifier).digest("hex") === challenge &&
     (!local || await verify(local.url, data, local.transport)),
  { port: local ? 3455 : 0, timeout: 4000 });
  assert.equal(result, "verified");
  app.exit(42);
}).catch(() => app.exit(1));
