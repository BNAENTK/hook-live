// Separate test entry point. Never used by the installed login command.
const { app } = require("electron");
const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const { authorize } = require("../crates/studio-app/login/login.cjs");
app.disableHardwareAcceleration();
app.whenReady().then(async () => {
  let challenge;
  const result = await authorize("test-client", async auth => {
    const query = new URL(auth).searchParams;
    challenge = query.get("code_challenge");
    const url = new URL(query.get("redirect_uri"));
    assert.equal(url.hostname, "127.0.0.1");
    url.search = new URLSearchParams({ state: query.get("state"), code: "local-fixture" });
    assert.equal((await fetch(url)).status, 200);
  }, async data => data.code === "local-fixture" &&
     createHash("sha256").update(data.code_verifier).digest("hex") === challenge,
  { port: 0, timeout: 4000 });
  assert.equal(result, "verified");
  app.exit(42);
}).catch(() => app.exit(1));
