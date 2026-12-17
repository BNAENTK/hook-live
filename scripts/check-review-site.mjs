// Use with a local Pages source/build directory, or --public after publishing.
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { createHash } from "node:crypto";
import assert from "node:assert/strict";

const root = process.argv[2];
if (!root) throw Error("node scripts/check-review-site.mjs <web directory | --public>");
const origin = "https://www.tikke.kr";
async function load(name) {
  if (root !== "--public") return readFile(resolve(root, name));
  const res = await fetch(origin + "/" + name.replace(/\.html$/, ""), {
    signal: AbortSignal.timeout(10000), redirect: "error",
  });
  assert.equal(res.status, 200);
  return Buffer.from(await res.arrayBuffer());
}
const pages = ["hooklive", "hooklive-support", "hooklive-terms", "hooklive-privacy"];
const seen = new Set();
for (const page of pages) {
  try {
    const html = (await load(page + ".html")).toString("utf8");
    assert.ok(html.includes('rel="canonical" href="' + origin + '/' + page + '"'), "canonical URL");
    assert.match(html, /<title>[^<]*HooK Live<\/title>/);
    const nav = html.match(/<header>[\s\S]*?<\/header>/)?.[0];
    for (const slug of pages) assert.ok(nav?.includes('href="/' + slug + '"'), slug + " link");
    const hash = createHash("sha256").update(html).digest("hex");
    assert.ok(!seen.has(hash), "duplicate response");
    seen.add(hash);
    console.log("OK", page);
  } catch (error) {
    console.error("FAIL", page, error.message.split("\n")[0]);
    process.exitCode = 1;
  }
}
for (const name of ["hooklive.css", "hooklive-logo.png", "hooklive-studio.webp", "hooklive-check.webp"]) {
  try {
    const file = await load(name);
    const valid = name.endsWith(".css") ? file.toString().includes(".hero") :
      name.endsWith(".png") ? file.subarray(0, 8).toString("hex") === "89504e470d0a1a0a" :
      file.subarray(8, 12).toString() === "WEBP";
    assert.ok(valid, "unexpected file format");
    console.log("OK", name);
  } catch (error) {
    console.error("FAIL", name, error.message.split("\n")[0]);
    process.exitCode = 1;
  }
}
