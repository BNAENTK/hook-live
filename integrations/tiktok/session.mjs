// One Windows developer account per Sandbox. No tokens cross the verifier boundary.
import { tokenHeaders } from "./verify.mjs";

const tokenUrl = "https://open.tiktokapis.com/v2/oauth/token/";
const revokeUrl = "https://open.tiktokapis.com/v2/oauth/revoke/";
const string = value => typeof value === "string" && value.trim().length > 0;
const lifetime = value => Number.isSafeInteger(value) && value > 0 && value <= 10 * 366 * 86400;

export function sessionManager(store, client, transport = fetch, now = Date.now) {
  let queue = Promise.resolve();
  const post = (url, values) => transport(url, {
    method: "POST", headers: tokenHeaders, redirect: "error", signal: AbortSignal.timeout(10000),
    body: new URLSearchParams({ client_key: client.clientKey, client_secret: client.clientSecret, ...values }),
  });

  async function remember(token, prior) {
    if (token?.error || !string(token?.open_id) || (prior && prior.open_id !== token.open_id) ||
        !string(token.access_token) || !string(token.refresh_token) ||
        !lifetime(token.expires_in) || !lifetime(token.refresh_expires_in) ||
        typeof token.scope !== "string" || !token.scope.split(",").includes("user.info.basic")) {
      throw Error("Invalid session response");
    }
    const time = now();
    await store.write({
      open_id: token.open_id, access: token.access_token, refresh: token.refresh_token,
      expires: time + token.expires_in * 1000,
      refreshExpires: time + token.refresh_expires_in * 1000,
    });
  }

  async function revoke(session) {
    if (!session) return "signed_out";
    try {
      const res = await post(revokeUrl, { token: session.access });
      const body = (await res.text()).trim();
      if (res.ok && (!body || /^\{\s*\}$/.test(body))) return "signed_out";
    } catch { /* Local sign-out is always available. */ }
    return "local_only";
  }

  async function check(action) {
    let saved;
    try { saved = await store.read(); }
    catch {
      if (action !== "logout") return "storage_error";
      await store.clear();
      return "local_only";
    }
    if (action === "logout") {
      await store.clear();
      return revoke(saved);
    }
    if (!saved) return "signed_out";
    if (!string(saved.access) || !string(saved.refresh) || !string(saved.open_id) ||
        !Number.isSafeInteger(saved.expires) || !Number.isSafeInteger(saved.refreshExpires)) return "storage_error";
    if (saved.expires > now() + 300000) return "connected";
    if (saved.refreshExpires <= now()) {
      if (saved.expires > now()) return "connected";
      await store.clear();
      return "expired";
    }
    try {
      const res = await post(tokenUrl, { grant_type: "refresh_token", refresh_token: saved.refresh });
      const token = await res.json();
      if (token?.error === "invalid_grant" || token?.error === "access_denied") {
        await store.clear();
        return "expired";
      }
      if (!res.ok || token?.error) return "unavailable";
      await remember(token, saved);
      return "connected";
    } catch { return "unavailable"; }
  }
  return {
    remember,
    async run(action) {
      if (action !== "status" && action !== "logout") throw Error("Invalid action");
      const result = queue.then(() => check(action));
      queue = result.catch(() => {});
      return result;
    },
  };
}
