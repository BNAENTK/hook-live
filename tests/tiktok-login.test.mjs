import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { authorize, settings, redirect, verify } from "../crates/studio-app/login/login.cjs";
import { handleVerification } from "../integrations/tiktok/verify.mjs";

const testEnv = { HOOK_TIKTOK_CLIENT_KEY: "client", HOOK_TIKTOK_CLIENT_SECRET: "test-secret" };
const options = { port: 0, timeout: 3000 };
function callback(auth, values) {
  const params = new URL(auth).searchParams;
  const url = new URL(params.get("redirect_uri"));
  url.search = new URLSearchParams({ state: params.get("state"), ...values });
  return url;
}

test("등록값 누락과 암호화되지 않은 인증 서버를 구분한다", () => {
  assert.equal(settings({}), null);
  assert.throws(() => settings({ ...testEnv, HOOK_TIKTOK_EXCHANGE_URL: "http://example.invalid" }));
  assert.equal(settings({ ...testEnv, HOOK_TIKTOK_EXCHANGE_URL: "https://example.invalid" }).key, "client");
});

test("올바른 state와 PKCE가 필요하며 중복 응답은 무시한다", async () => {
  let challenge, count = 0;
  const result = await authorize("client", async auth => {
    const url = new URL(auth);
    assert.equal(url.origin, "https://www.tiktok.com");
    assert.equal(url.searchParams.get("scope"), "user.info.basic");
    assert.equal(url.searchParams.get("code_challenge_method"), "S256");
    challenge = url.searchParams.get("code_challenge");
    assert.equal((await fetch(callback(auth, { state: "wrong", code: "test" }))).status, 400);
    const valid = callback(auth, { code: "test" });
    assert.equal((await fetch(valid)).status, 200);
    assert.equal((await fetch(valid)).status, 400);
  }, async data => {
    count++;
    assert.equal(createHash("sha256").update(data.code_verifier).digest("hex"), challenge);
    return true;
  }, options);
  assert.equal(result, "verified");
  assert.equal(count, 1);
});

test("동의 거절, 시간 초과, 인증 서버 거절은 성공이 아니다", async () => {
  const unexpected = () => assert.fail("unexpected exchange");
  assert.equal(await authorize("test", auth => fetch(callback(auth, { error: "denied" })), unexpected, options), "cancelled");
  assert.equal(await authorize("test", () => {}, unexpected, { port: 0, timeout: 25 }), "timeout");
  assert.equal(await authorize("test", auth => fetch(callback(auth, { code: "test" })), () => false, options), "denied");
});

test("서버는 토큰과 계정 식별자를 돌려주지 않고 임의의 리디렉션을 차단한다", async () => {
  const make = uri => new Request("https://example.invalid/", { method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code: "demo", code_verifier: "d".repeat(96), redirect_uri: uri }) });
  const mock = async (url, { body }) => {
    assert.equal(url, "https://open.tiktokapis.com/v2/oauth/token/");
    assert.equal(body.get("client_secret"), testEnv.HOOK_TIKTOK_CLIENT_SECRET);
    return Response.json({ access_token: "fake", open_id: "fake", scope: "user.info.basic" });
  };
  assert.deepEqual(await (await handleVerification(make(redirect), testEnv, mock)).json(),
    { verified: true, scope: "user.info.basic" });
  assert.equal((await handleVerification(make("https://example.invalid"), testEnv, mock)).status, 400);
  assert.equal((await handleVerification(make(redirect), testEnv, async () => Response.json({ error: "denied" }))).status, 403);
});

test("데스크톱과 인증 서버가 같은 응답 규격을 사용하고 임의의 성공 응답을 거절한다", async () => {
  const url = "https://example.invalid/verify";
  const body = { code: "fixture", code_verifier: "d".repeat(96), redirect_uri: redirect };
  const mockServer = (endpoint, options) => handleVerification(new Request(endpoint, options), testEnv,
    async () => Response.json({ access_token: "fixture", open_id: "test", scope: "user.info.basic" }));
  assert.equal(await verify(url, body, mockServer), true);
  assert.equal(await verify(url, body, async () => Response.json({ verified: true })), false);
  assert.equal(await verify(url, body, async () => Response.json({ verified: true, scope: "user.info.basic" }, {status: 403})), false);
});
