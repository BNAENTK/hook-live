// TikTok Login Kit for Desktop. No renderer, embedded login form or cookie storage.
const { randomBytes, createHash } = require("node:crypto");
const http = require("node:http");
const { once } = require("node:events");
const redirect = "http://127.0.0.1:3455/callback/";

function settings(env) {
  const key = env.HOOK_TIKTOK_CLIENT_KEY;
  if (!key || !env.HOOK_TIKTOK_EXCHANGE_URL) return null;
  const url = new URL(env.HOOK_TIKTOK_EXCHANGE_URL);
  if (url.protocol !== "https:" || url.username || url.password || url.search || url.hash) {
    throw Error("Invalid exchange URL");
  }
  return { key, url };
}

// Production callers supply Electron's external browser and the app's own HTTPS verifier.
async function authorize(key, openBrowser, exchange, { port = 3455, timeout = 120000 } = {}) {
  const state = randomBytes(32).toString("hex");
  const verifier = randomBytes(48).toString("hex");
  const server = http.createServer();
  let timer;
  try {
    server.listen(port, "127.0.0.1");
    await once(server, "listening");
    const callback = new URL(redirect);
    callback.port = String(server.address().port);
    const auth = new URL("https://www.tiktok.com/v2/auth/authorize/");
    auth.search = new URLSearchParams({
      response_type: "code", client_key: key, redirect_uri: callback.href, state,
      scope: "user.info.basic", code_challenge_method: "S256",
      code_challenge: createHash("sha256").update(verifier).digest("hex"),
    });
    const result = new Promise(resolve => {
      let used = false;
      timer = setTimeout(() => resolve(undefined), timeout);
      server.on("request", (req, res) => {
        const reply = (status, message) => {
          res.writeHead(status, { "Content-Type": "text/plain; charset=utf-8",
            "Cache-Control": "no-store", "Referrer-Policy": "no-referrer", Connection: "close" });
          res.end(message);
        };
        if (used || req.method !== "GET" || req.headers.host !== callback.host ||
            !req.url.startsWith(callback.pathname + "?")) return reply(400, "Invalid callback");
        const q = new URLSearchParams(req.url.slice(callback.pathname.length + 1));
        if (q.getAll("state").length !== 1 || q.get("state") !== state) return reply(400, "Invalid state");
        used = true;
        res.once("finish", () => resolve(q.has("error") || q.getAll("code").length !== 1
          ? null : q.get("code")));
        reply(200, "HooK Live로 돌아가 결과를 확인하세요. 이 탭은 닫아도 됩니다.");
      });
    });
    await openBrowser(auth.href);
    const code = await result;
    if (code === undefined) return "timeout";
    if (!code) return "cancelled";
    return await exchange({ code, code_verifier: verifier, redirect_uri: callback.href })
      ? "verified" : "denied";
  } finally {
    clearTimeout(timer);
    server.close();
    server.closeAllConnections();
  }
}

async function verify(url, payload, transport = fetch) {
  const response = await transport(url, {
    method: "POST", redirect: "error", signal: AbortSignal.timeout(12000),
    headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload),
  });
  if (!response.ok) return false;
  const result = await response.json();
  return result?.verified === true && result?.scope === "user.info.basic";
}
module.exports = { settings, authorize, verify, redirect };
