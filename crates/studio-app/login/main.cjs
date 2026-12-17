const { app, shell } = require("electron");
const { settings, authorize, verify } = require("./login.cjs");
app.disableHardwareAcceleration();
app.setName("HooK Live Login");
app.whenReady().then(async () => {
  const config = settings(process.env);
  if (!config) return 10;
  const status = await authorize(config.key, url => shell.openExternal(url),
    body => verify(config.url, body));
  // A normal close or a missing entry point must never indicate verification.
  return { verified: 20, cancelled: 11, timeout: 12, denied: 13 }[status] ?? 14;
}).then(code => app.exit(code), error => app.exit(error.code === "EADDRINUSE" ? 15 : 14));
