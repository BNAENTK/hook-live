// Integration tests must never pass their synthetic client key to the user's browser.
const { shell } = require("electron");
Object.defineProperty(shell, "openExternal", {
  value: () => { throw new Error("Unexpected browser request during offline session test"); },
  writable: false,
});
require("../crates/studio-app/login/main.cjs");
