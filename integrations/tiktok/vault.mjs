import { createHash, randomUUID } from "node:crypto";
import { spawnSync } from "node:child_process";
import { readFile, writeFile, mkdir, rename, rm } from "node:fs/promises";
import { join } from "node:path";
import { createServer } from "node:net";
import { once } from "node:events";

// Use the inbox executable even when an IDE injects a different shell into PATH.
export const windowsShell = join(process.env.SystemRoot || "C:\\Windows",
  "System32", "WindowsPowerShell", "v1.0", "powershell.exe");

function protect(mode, purpose, data) {
  const result = spawnSync(windowsShell, ["-NoProfile", "-NonInteractive", "-File",
    join(import.meta.dirname, "protect.ps1"), mode, purpose], {
    input: data.toString("base64"), windowsHide: true, timeout: 8000, maxBuffer: 128 * 1024,
  });
  if (result.status !== 0 || !result.stdout?.length) throw Error("Vault unavailable");
  return Buffer.from(result.stdout.toString("ascii"), "base64");
}

export function windowsVault(key, root = join(process.env.LOCALAPPDATA, "HooK Live", "TikTokSandbox")) {
  if (!key || process.platform !== "win32") throw Error("Windows Sandbox only");
  const id = createHash("sha256").update(key).digest("hex");
  function slot(name) {
    const purpose = id + "-" + name;
    const path = join(root, purpose + ".dpapi");
    return {
      async read() {
        let bytes;
        try { bytes = await readFile(path); }
        catch (e) { if (e.code === "ENOENT") return null; throw e; }
        return JSON.parse(protect("open", purpose, bytes).toString());
      },
      async write(value) {
        const bytes = protect("seal", purpose, Buffer.from(JSON.stringify(value)));
        await mkdir(root, { recursive: true });
        const temp = path + "." + randomUUID();
        try {
          await writeFile(temp, bytes, { flag: "wx", flush: true });
          await rename(temp, path);
        } finally { await rm(temp, { force: true }); }
      },
      async clear() { await rm(path, { force: true }); },
    };
  }
  return {
    credentials: slot("developer"), tokens: slot("session"),
    async lock() {
      // Windows releases the lock even if the process crashes.
      const lock = createServer(socket => socket.destroy());
      const name = createHash("sha256").update(root + id).digest("hex");
      lock.listen("\\\\.\\pipe\\hook-tiktok-" + name);
      await once(lock, "listening");
      lock.unref();
      return () => lock.close();
    },
  };
}
