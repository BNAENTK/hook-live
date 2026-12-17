const { app, shell } = require("electron");
const { settings, authorize, verify, sessionAction } = require("./login.cjs");
app.disableHardwareAcceleration();
app.setName("HooK Live Login");
app.whenReady().then(async () => {
  const config = settings(process.env);
  if (!config) return 10;
  const action = process.argv.includes("--hook-logout") ? "logout" :
    process.argv.includes("--hook-status") ? "status" : null;
  if (action) {
    const state = await sessionAction(config, action);
    return { connected: 21, signed_out: 22, expired: 23, local_only: 24, unavailable: 25,
      storage_error: 26 }[state] ?? 14;
  }
  // Only an explicit interactive request can leave the local verifier.
  if (!process.argv.includes("--hook-login") || !/^[A-Za-z0-9_-]{6,128}$/.test(config.key) ||
      ["demo", "fixture-key", "test-client"].includes(config.key)) return 10;
  const status = await authorize(config.key, url => shell.openExternal(url),
    body => verify(config.url, body, config.transport));
  // A normal close or a missing entry point must never indicate verification.
  return { verified: 20, cancelled: 11, timeout: 12, denied: 13 }[status] ?? 14;
}).then(code => app.exit(code), error => app.exit(error.code === "EADDRINUSE" ? 15 : 14));
