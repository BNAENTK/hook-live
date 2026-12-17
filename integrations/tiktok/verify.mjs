// Server-side handler only. The desktop install never contains the client secret.
const redirect = "http://127.0.0.1:3455/callback/";
const maxBytes = 8192;
// TikTok rejects the charset suffix that fetch adds for URLSearchParams.
export const tokenHeaders = Object.freeze({ "Content-Type": "application/x-www-form-urlencoded" });
const nonempty = value => typeof value === "string" && value.trim().length > 0;

// Also bound chunked requests where Content-Length may be missing.
async function readBody(request) {
  if (Number(request.headers.get("content-length")) > maxBytes) return null;
  const reader = request.body?.getReader();
  if (!reader) return null;
  const bytes = new Uint8Array(maxBytes);
  let size = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value.byteLength > maxBytes - size) {
        await reader.cancel();
        return null;
      }
      bytes.set(value, size);
      size += value.byteLength;
    }
    return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, size)));
  } finally {
    reader.releaseLock();
  }
}

const oauthErrors = new Set(["invalid_client", "invalid_grant", "invalid_request",
  "invalid_scope", "unauthorized_client", "unsupported_grant_type", "access_denied",
  "server_error", "temporarily_unavailable", "rate_limit_exceeded"]);

export async function handleVerification(request, env, transport = fetch, diagnostic = () => {}, session) {
  const reply = (verified, status) => Response.json(
    verified ? { verified, scope: "user.info.basic" } : { verified: false },
    { status, headers: { "Cache-Control": "no-store" } },
  );
  if (request.method !== "POST") return reply(false, 405);
  if (!nonempty(env?.HOOK_TIKTOK_CLIENT_KEY) || !nonempty(env?.HOOK_TIKTOK_CLIENT_SECRET)) return reply(false, 503);
  if (request.headers.get("content-type")?.split(";")[0].trim().toLowerCase() !== "application/json") return reply(false, 415);
  const data = await readBody(request).catch(() => null);
  if (session && (data?.action === "status" || data?.action === "logout")) {
    const state = await session.run(data.action);
    return Response.json({ state }, { headers: { "Cache-Control": "no-store" } });
  }
  if (!data || data.redirect_uri !== redirect ||
      !nonempty(data.code) || data.code.length > 4096 ||
      typeof data.code_verifier !== "string" || !/^[a-f0-9]{96}$/.test(data.code_verifier)) {
    return reply(false, 400);
  }
  try {
    const response = await transport("https://open.tiktokapis.com/v2/oauth/token/", {
      method: "POST", redirect: "error", signal: AbortSignal.timeout(10000),
      headers: tokenHeaders,
      body: new URLSearchParams({
        client_key: env.HOOK_TIKTOK_CLIENT_KEY, client_secret: env.HOOK_TIKTOK_CLIENT_SECRET,
        grant_type: "authorization_code", code: data.code,
        code_verifier: data.code_verifier, redirect_uri: redirect,
      }),
    });
    const token = await response.json().catch(() => null);
    // Only report known categories. Never pass through arbitrary upstream strings or IDs.
    const reject = reason => {
      diagnostic(response.status, reason);
      return reply(false, 403);
    };
    if (!response.ok || token?.error) {
      return reject(oauthErrors.has(token?.error) ? token.error : "issuer_rejected");
    }
    // One-time check only. Never return, persist or log the token or user identifier.
    if (!nonempty(token?.access_token)) return reject("missing_access_token");
    if (!nonempty(token.open_id)) return reject("missing_open_id");
    if (typeof token.scope !== "string" || !token.scope.split(",").includes("user.info.basic"))
      return reject("missing_basic_scope");
    if (session) await session.remember(token);
    return reply(true, 200);
  } catch {
    return reply(false, 502);
  }
}
