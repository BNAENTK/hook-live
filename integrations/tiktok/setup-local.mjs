// Optional Windows developer UI. The local form can initialize an empty vault once.
// No token reads, exports, external resources, scripts, query parameters or request logs.
import { createServer } from "node:http";
import { randomBytes } from "node:crypto";
import { once } from "node:events";

export async function configureDeveloperKey(vault, ready, lifetime = 300000) {
  if (await vault.credentials.read()) throw Error("Already configured");
  const nonce = randomBytes(24).toString("hex");
  let origin, busy = false;
  const done = Promise.withResolvers();
  const server = createServer({requestTimeout:10000,headersTimeout:5000}, async (req, res) => {
    const reply = (code, text) => {
      res.writeHead(code, {"Content-Type":"text/html; charset=utf-8","Cache-Control":"no-store",
        "Referrer-Policy":"same-origin","X-Content-Type-Options":"nosniff","Connection":"close",
        "Content-Security-Policy":"default-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; style-src 'unsafe-inline'"});
      res.end(text);
    };
    if (req.url !== "/" || "http://" + req.headers.host !== origin || busy) return reply(403, "Unavailable");
    if (req.method === "GET" && req.headers["sec-fetch-dest"] === "document") {
      return reply(200, `<!doctype html><html lang="ko"><meta charset="utf-8"><title>HooK Live · Windows 설정</title>
        <style>body{background:#f2f4f8;font:16px/1.6 "Malgun Gothic";color:#18233b}
        main{margin:10vh auto;padding:30px;max-width:470px;background:white;border-radius:16px}
        input,button{display:block;width:100%;box-sizing:border-box;border:1px solid #aab4c4;border-radius:8px;padding:12px;margin:8px 0 20px;font-size:16px}
        button{color:white;background:#bc2343;font-weight:bold;cursor:pointer}h1{font-size:24px}</style>
        <main><b>HooK Live · Sandbox</b><h1>개발용 키 설정</h1>
        <p>이 PC의 Windows 계정으로 암호화해 저장합니다. TikTok 계정 비밀번호를 입력하지 마세요.</p>
        <form method="post" action="/" autocomplete="off">
        <input type="hidden" name="nonce" value="${nonce}">
        <label>Sandbox Client secret<input name="secret" type="password" required minlength="12" maxlength="256" autocomplete="off"></label>
        <button type="submit">Windows에 암호화해 저장</button></form></main></html>`);
    }
    if (req.method !== "POST" || req.headers.origin !== origin ||
        req.headers["sec-fetch-site"] !== "same-origin" ||
        req.headers["content-type"] !== "application/x-www-form-urlencoded" ||
        !(Number(req.headers["content-length"]) <= 1024)) return reply(403,"Invalid request");
    busy = true;
    try {
      let bytes = "";
      for await (const chunk of req) { bytes += chunk; if (bytes.length > 1024) throw Error(); }
      const form = new URLSearchParams(bytes);
      const clientSecret = form.get("secret")?.trim();
      if (form.get("nonce") !== nonce || !/^[a-zA-Z0-9_-]{12,256}$/.test(clientSecret || "")) {
        busy = false;
        return reply(400,"입력값을 확인하세요.");
      }
      await vault.credentials.write({clientSecret});
      res.once("finish", () => done.resolve());
      reply(200,"<title>HooK Live</title><p>Windows 암호화 저장 완료. 이 탭을 닫으세요.</p>");
    } catch { reply(500,"저장 실패"); done.reject(Error("Storage failed")); }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  origin = "http://127.0.0.1:" + server.address().port;
  const timer = setTimeout(() => done.reject(Error("Setup expired")), lifetime);
  try { ready(origin); await done.promise; }
  finally { clearTimeout(timer); server.close(); server.closeAllConnections(); }
}
