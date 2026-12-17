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
  assert.equal(settings({ HOOK_TIKTOK_CLIENT_KEY: " ", HOOK_TIKTOK_EXCHANGE_URL: "https://example.invalid" }), null);
  assert.throws(() => settings({ ...testEnv, HOOK_TIKTOK_EXCHANGE_URL: "http://example.invalid" }));
  assert.equal(settings({ ...testEnv, HOOK_TIKTOK_EXCHANGE_URL: "https://example.invalid" }).key, "client");
});

test("Sandbox 전용 인증서의 신뢰 범위를 로컬 검증 경로로 제한한다", async () => {
  const local = {
    HOOK_TIKTOK_CLIENT_KEY: "demo",
    HOOK_TIKTOK_SANDBOX_CERT: Buffer.from("fixture").toString("base64"),
  };
  for (const endpoint of ["https://example.invalid/verify", "https://127.0.0.1:3345/other",
    "http://127.0.0.1:3345/verify", "https://127.0.0.1:3345/verify?target=other"]) {
    assert.throws(() => settings({ ...local, HOOK_TIKTOK_EXCHANGE_URL: endpoint }));
  }
  const config = settings({ ...local, HOOK_TIKTOK_EXCHANGE_URL: "https://127.0.0.1:3345/verify" });
  await assert.rejects(verify("https://example.invalid/", {}, config.transport), /Unexpected verifier/);
});

const payload = { code: "fixture", code_verifier: "a".repeat(96), redirect_uri: redirect };
const requestFor = (body, headers = {}) => new Request("https://example.invalid/verify", {
  method: "POST", headers: { "Content-Type": "application/json; charset=utf-8", ...headers }, body,
});

test("등록 누락, 깨진 요청, 본문 한도 초과 시에는 외부로 전송하지 않는다", async () => {
  let sent = 0;
  const body = JSON.stringify(payload);
  const checks = [
    [requestFor(body), { ...testEnv, HOOK_TIKTOK_CLIENT_SECRET: " " }, 503],
    [requestFor(body, { "Content-Type": "text/plain" }), testEnv, 415],
    [requestFor("{"), testEnv, 400],
    [requestFor(JSON.stringify({ ...payload, code: " " })), testEnv, 400],
    [requestFor(body, { "Content-Length": "8193" }), testEnv, 400],
    [requestFor(JSON.stringify({ ...payload, code: "한".repeat(3000) })), testEnv, 400],
    [requestFor(JSON.stringify({ ...payload, code_verifier: "a".repeat(95) })), testEnv, 400],
  ];
  for (const [request, env, status] of checks) {
    const response = await handleVerification(request, env, () => { sent++; });
    assert.equal(response.status, status);
    assert.equal(response.headers.get("Cache-Control"), "no-store");
    assert.deepEqual(await response.json(), { verified: false });
  }
  assert.equal(sent, 0);
});

test("잘못된 토큰 응답과 통신 실패는 식별자나 원본 오류를 반환하지 않는다", async () => {
  const valid = { access_token: "fixture", open_id: "fixture", scope: "user.info.basic" };
  for (const invalid of [null, { access_token: {} }, { open_id: " " }, { scope: ["user.info.basic"] },
    { scope: "user.info.basic.extra" }, { error: "failure" }]) {
    const res = await handleVerification(requestFor(JSON.stringify(payload)), testEnv,
      async () => Response.json(invalid && { ...valid, ...invalid }));
    assert.equal(res.status, 403);
    assert.deepEqual(await res.json(), { verified: false });
  }
  const res = await handleVerification(requestFor(JSON.stringify(payload)), testEnv,
    async () => { throw Error("private diagnostic"); });
  assert.equal(res.status, 502);
  assert.deepEqual(await res.json(), { verified: false });
});

test("Sandbox 진단에는 상태 코드와 허용된 오류 분류만 남긴다", async () => {
  for (const [status, body, reason] of [
    [400, { error: "invalid_client", error_description: "private" }, "invalid_client"],
    [401, { error: "private" }, "issuer_rejected"],
    [200, { access_token: "private" }, "missing_open_id"],
    [200, { access_token: "private", open_id: "private", scope: "" }, "missing_basic_scope"],
  ]) {
    const events = [];
    const result = await handleVerification(requestFor(JSON.stringify(payload)), testEnv,
      async () => Response.json(body, { status }), (...args) => events.push(args));
    assert.deepEqual(events, [[status, reason]]);
    assert.equal(result.status, 403);
    assert.deepEqual(await result.json(), { verified: false });
  }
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
  const mock = async (url, options) => {
    assert.equal(url, "https://open.tiktokapis.com/v2/oauth/token/");
    const wire = new Request(url, options);
    assert.equal(wire.headers.get("content-type"), "application/x-www-form-urlencoded");
    const body = new URLSearchParams(await wire.text());
    assert.equal(body.get("client_secret"), testEnv.HOOK_TIKTOK_CLIENT_SECRET);
    assert.equal(body.get("redirect_uri"), redirect);
    assert.equal(body.get("code_verifier"), "d".repeat(96));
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
