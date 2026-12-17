// Server-side handler only. The desktop install never contains the client secret.
const redirect = "http://127.0.0.1:3455/callback/";

export async function handleVerification(request, env, transport = fetch) {
  const reply = (verified, status) => Response.json(
    verified ? { verified, scope: "user.info.basic" } : { verified: false },
    { status, headers: { "Cache-Control": "no-store" } },
  );
  if (request.method !== "POST") return reply(false, 405);
  if (!env.HOOK_TIKTOK_CLIENT_KEY || !env.HOOK_TIKTOK_CLIENT_SECRET) return reply(false, 503);
  if (request.headers.get("content-type")?.split(";")[0] !== "application/json") return reply(false, 415);
  const data = await request.json().catch(() => null);
  if (!data || data.redirect_uri !== redirect ||
      typeof data.code !== "string" || !data.code || data.code.length > 4096 ||
      typeof data.code_verifier !== "string" || !/^[a-f0-9]{96}$/.test(data.code_verifier)) {
    return reply(false, 400);
  }
  try {
    const response = await transport("https://open.tiktokapis.com/v2/oauth/token/", {
      method: "POST", redirect: "error", signal: AbortSignal.timeout(10000),
      body: new URLSearchParams({
        client_key: env.HOOK_TIKTOK_CLIENT_KEY, client_secret: env.HOOK_TIKTOK_CLIENT_SECRET,
        grant_type: "authorization_code", code: data.code,
        code_verifier: data.code_verifier, redirect_uri: redirect,
      }),
    });
    if (!response.ok) return reply(false, 403);
    const token = await response.json();
    // One-time check only. Never return, persist or log the token or user identifier.
    if (token.error || !token.access_token || !token.open_id ||
        !token.scope?.split(",").includes("user.info.basic")) return reply(false, 403);
    return reply(true, 200);
  } catch {
    return reply(false, 502);
  }
}
