// Windows development harness. Persistence only in explicit --remember mode.
import { randomBytes } from "node:crypto";
import { windowsVault, windowsShell } from "./vault.mjs";
import { sessionManager } from "./session.mjs";
import { createServer } from "node:https";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { access, mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { handleVerification } from "./verify.mjs";
import { settings, verify, redirect } from "../../crates/studio-app/login/login.cjs";

export async function localVerifier(input, transport = fetch, report = () => {}, diagnostic, store) {
  const session = store && sessionManager(store, input, transport);
  const capability = session && randomBytes(32).toString("hex");
  const env = { HOOK_TIKTOK_CLIENT_KEY: input.clientKey, HOOK_TIKTOK_CLIENT_SECRET: input.clientSecret };
  let requests = 0;
  let active = false;
  let address;
  const server = createServer({
    key: input.privateKey, cert: input.cert, requestTimeout: 10000,
    headersTimeout: 5000, minVersion: "TLSv1.2",
  }, async (req, res) => {
    res.setHeader("Cache-Control", "no-store");
    const fail = status => { res.writeHead(status, { Connection: "close" }); res.end(); };
    if (req.method !== "POST" || req.url !== "/verify" || req.headers.host !== address.host ||
        req.headers.origin || req.headers["sec-fetch-site"]) return fail(403);
    if (session && req.headers.authorization !== "Bearer " + capability) return fail(403);
    if (active || (!session && requests >= 6)) return fail(429);
    active = true;
    requests++;
    try {
      const request = new Request(address, {
        method: "POST", body: req, duplex: "half",
        headers: { "Content-Type": req.headers["content-type"] || "" },
      });
      const result = await handleVerification(request, env, transport, diagnostic, session);
      const status = result.status;
      res.writeHead(status, { "Content-Type": "application/json", Connection: "close" });
      const body = await result.text();
      res.end(body);
      const state = session && JSON.parse(body).state;
      report(status, state);
    } catch {
      if (!res.headersSent) fail(500);
      else res.destroy();
    } finally {
      active = false;
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  address = new URL("https://127.0.0.1:" + server.address().port + "/verify");
  async function restore() {
    if (!session || active) return;
    active = true;
    try {
      const state = await session.run("status");
      report(200, state);
    } catch { report(500, "storage_error"); }
    finally { active = false; }
  }
  await restore();
  const refresh = session && setInterval(restore, 4 * 60 * 1000);
  refresh?.unref();
  return {
    client: {
      HOOK_TIKTOK_CLIENT_KEY: input.clientKey,
      HOOK_TIKTOK_EXCHANGE_URL: address.href,
      HOOK_TIKTOK_SANDBOX_CERT: Buffer.from(input.cert).toString("base64"),
      ...(session ? { HOOK_TIKTOK_SESSION_AUTH: capability } : {}),
    },
    close() { clearInterval(refresh); server.close(); server.closeAllConnections(); },
  };
}

async function start() {
  const fixture = process.argv[2] === "--self-test";
  const remember = process.argv.includes("--remember");
  const publicKey = process.env.HOOK_SANDBOX_PUBLIC_KEY;
  if (remember && !/^[a-zA-Z0-9_-]{6,128}$/.test(publicKey || "")) throw Error("Missing app key");
  const vault = remember && windowsVault(publicKey);
  const unlock = vault ? await vault.lock() : () => {};
  if (vault && process.argv.includes("--setup-local")) {
    const { configureDeveloperKey } = await import("./setup-local.mjs");
    try { await configureDeveloperKey(vault, origin => console.log("HooK Live setup", origin)); }
    finally { unlock(); }
    return;
  }
  if (vault && process.argv.includes("--forget-developer")) {
    try { await vault.credentials.clear(); } finally { unlock(); }
    console.log("Removed the saved Sandbox developer key.");
    return;
  }
  const cached = vault && await vault.credentials.read();
  const exe = fixture ? null : resolve(process.argv[2] || "studio-app.exe");
  if (exe) {
    await access(exe);
    await access(join(exe, "..", "hook-login", "login", "main.cjs"));
  }
  const args = ["-NoProfile", "-STA", "-File", join(import.meta.dirname, "sandbox-input.ps1")];
  if (fixture) args.push("-Fixture");
  if (remember) args.push("-Persistent");
  if (cached) args.push("-Cached");
  const { stdout } = await promisify(execFile)(windowsShell, args, {
    windowsHide: false, timeout: 900000, maxBuffer: 16384,
  });
  const input = JSON.parse(stdout);
  if (cached) {
    input.clientKey = publicKey;
    input.clientSecret = cached.clientSecret;
  }
  if (vault && input.saveDeveloper) await vault.credentials.write({ clientSecret: input.clientSecret });
  const mock = async () => Response.json({ open_id: "test", access_token: "test", scope: "user.info.basic" });
  const server = await localVerifier(input, fixture ? mock : fetch, (code, state) => {
    console.log(fixture ? "FIXTURE" : "SANDBOX", state || "verification", "HTTP", code);
  }, (status, reason) => console.log("Token exchange HTTP", status, reason), vault?.tokens);
  if (fixture) {
    try {
      const config = settings(server.client);
      const verified = await verify(config.url, {
        code: "demo", code_verifier: "0".repeat(96), redirect_uri: redirect,
      }, config.transport);
      if (!verified) throw Error("Fixture failed");
      console.log("Local HTTPS + certificate + response checks OK");
      if (process.argv[3]) {
        const runtime = resolve(process.argv[3], "hook-login");
        const profile = await mkdtemp(join(tmpdir(), "hook-callback-"));
        const env = { ...process.env, ...server.client, HOOK_TEST_LOCAL_VERIFIER: "1" };
        for (const key of ["HOOK_TIKTOK_CLIENT_SECRET", "ELECTRON_RUN_AS_NODE", "NODE_OPTIONS", "NODE_PATH"]) {
          delete env[key];
        }
        const electron = spawn(join(runtime, "electron.exe"), [
          resolve(import.meta.dirname, "../../tests/electron-callback.cjs"),
          "--disable-background-networking", "--user-data-dir=" + profile,
        ], { env, cwd: runtime, stdio: "ignore", windowsHide: true, timeout: 15000 });
        const [code] = await once(electron, "exit");
        if (code !== 42) throw Error("Electron fixture failed");
        console.log("Electron + fixed callback + HTTPS verification OK (mock issuer)");
      }
    } finally { server.close(); }
    return;
  }
  const profile = await mkdtemp(join(tmpdir(), "hook-sandbox-"));
  const env = { ...process.env, ...server.client, APPDATA: profile,
    WEBVIEW2_USER_DATA_FOLDER: join(profile, "web") };
  delete env.HOOK_TIKTOK_CLIENT_SECRET;
  if (!remember) delete env.HOOK_TIKTOK_SESSION_AUTH;
  const child = spawn(exe, [], { cwd: resolve(exe, ".."), env, stdio: "ignore" });
  const shutdown = () => { server.close(); unlock(); };
  const timer = remember ? undefined : setTimeout(() => {
    console.log("Local verifier expired");
    shutdown();
  }, 15 * 60 * 1000);
  child.once("exit", () => { clearTimeout(timer); shutdown(); });
  child.once("error", () => { clearTimeout(timer); shutdown(); process.exitCode = 1; });
  await once(child, "spawn");
  console.log(remember ? "HooK Live Sandbox session ready." : "HooK Live sandbox app launched. Local verification available for up to 15 minutes.");
}
if (process.argv[1] && resolve(process.argv[1]) === import.meta.filename) {
  start().catch(() => { console.error("Sandbox setup cancelled or failed."); process.exitCode = 1; });
}
