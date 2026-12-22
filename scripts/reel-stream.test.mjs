// scripts/reel-stream.mjs against a fake Cloudflare Stream: the script runs
// in a child process whose `fetch` is replaced (node --import) by one that
// answers from a JSON state file and writes every change back to it. The
// real Stream API is never called. Every fake video is ready to stream and
// its download ready at once, so the script never polls.

import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const SCRIPT = join(dirname(fileURLToPath(import.meta.url)), "reel-stream.mjs");

const FAKE = `
import { readFileSync, writeFileSync } from "node:fs";
const path = process.env.FAKE_STREAM;
const load = () => JSON.parse(readFileSync(path, "utf8"));
const save = (s) => writeFileSync(path, JSON.stringify(s));
const ok = (result) => new Response(JSON.stringify({ success: true, result }), { status: 200 });
const BASE = "https://api.cloudflare.com/client/v4/accounts/acct/stream";
globalThis.fetch = async (url, init = {}) => {
  const method = init.method ?? "GET";
  if (!url.startsWith(BASE)) throw new Error("fake Stream: unexpected " + url);
  const rest = url.slice(BASE.length);
  const s = load();
  s.calls.push(method + " " + rest);
  let out;
  if (method === "GET" && rest.startsWith("?search=")) {
    const q = decodeURIComponent(rest.slice("?search=".length));
    out = s.videos.filter((v) => (v.meta?.name ?? "").includes(q));
  } else if (method === "POST" && rest === "") {
    const uid = "new" + s.videos.length;
    s.videos.push({ uid, meta: {}, created: "2026-12-21T12:00:00Z", readyToStream: true, status: { state: "ready" } });
    out = { uid };
  } else {
    const [, uid, sub] = rest.split("/");
    const v = s.videos.find((x) => x.uid === uid);
    if (!v) return new Response(JSON.stringify({ success: false, errors: [{ code: 10003, message: "not found" }] }), { status: 404 });
    if (sub === "downloads") out = { default: { status: "ready", url: "https://cdn.example/" + uid + ".mp4" } };
    else if (method === "DELETE") { s.videos = s.videos.filter((x) => x.uid !== uid); out = {}; }
    else if (method === "POST") { Object.assign(v, JSON.parse(init.body)); out = v; }
    else out = { ...v, thumbnail: "https://cdn.example/" + uid + ".jpg" };
  }
  save(s);
  return ok(out);
};
`;

const dir = mkdtempSync(join(tmpdir(), "reel-stream-test-"));
const fake = join(dir, "fake-stream.mjs");
writeFileSync(fake, FAKE);
const reel = join(dir, "reel.mp4");
writeFileSync(reel, "a reel");
const hash = createHash("sha256").update("a reel").digest("hex").slice(0, 16);

const video = (uid, name, created) => ({ uid, meta: { name }, created, readyToStream: true, status: { state: "ready" } });

/** Runs the script with `args` on a Stream holding `videos`. */
function run(args, videos) {
  const state = join(dir, `state-${Math.random().toString(36).slice(2)}.json`);
  writeFileSync(state, JSON.stringify({ videos, calls: [] }));
  const r = spawnSync(process.execPath, ["--import", pathToFileURL(fake).href, SCRIPT, ...args], {
    encoding: "utf8",
    env: { ...process.env, CLOUDFLARE_API_TOKEN: "t", CLOUDFLARE_ACCOUNT_ID: "acct", FAKE_STREAM: state },
  });
  const s = JSON.parse(readFileSync(state, "utf8"));
  return { status: r.status, stdout: r.stdout, stderr: r.stderr, names: s.videos.map((v) => v.meta.name).sort(), calls: s.calls };
}

// clax.dev's three reels and staging's three, staging's the newer.
const BOTH = [
  video("p1", "clax-reel-0000000000000001", "2026-12-01T00:00:00Z"),
  video("p2", "clax-reel-0000000000000002", "2026-12-02T00:00:00Z"),
  video("p3", "clax-reel-0000000000000003", "2026-12-03T00:00:00Z"),
  video("s1", "clax-staging-reel-000000000001", "2026-12-04T00:00:00Z"),
  video("s2", "clax-staging-reel-000000000002", "2026-12-05T00:00:00Z"),
  video("s3", "clax-staging-reel-000000000003", "2026-12-06T00:00:00Z"),
];

test("a staging upload is named as staging's and prunes only staging's reels", () => {
  const r = run(["--staging", reel], BOTH);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /^reel_url=https:\/\/cdn\.example\/new6\.mp4$/m);
  assert.match(r.stdout, /^reel_poster_url=https:\/\/cdn\.example\/new6\.jpg$/m);
  assert.deepEqual(r.names, [
    "clax-reel-0000000000000001",
    "clax-reel-0000000000000002",
    "clax-reel-0000000000000003",
    "clax-staging-reel-000000000002",
    "clax-staging-reel-000000000003",
    `clax-staging-reel-${hash}`,
  ]);
});

test("an upload for clax.dev prunes only clax.dev's reels", () => {
  const r = run([reel], BOTH);
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(r.names, [
    "clax-reel-0000000000000002",
    "clax-reel-0000000000000003",
    `clax-reel-${hash}`,
    "clax-staging-reel-000000000001",
    "clax-staging-reel-000000000002",
    "clax-staging-reel-000000000003",
  ]);
});

test("--latest names clax.dev's newest reel, never a newer one of staging's", () => {
  const r = run(["--latest"], BOTH);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /^reel_url=https:\/\/cdn\.example\/p3\.mp4$/m);
  assert.ok(!r.calls.some((c) => c.startsWith("DELETE")), r.calls.join("\n"));
});

test("a staged reel Stream has is not uploaded again", () => {
  const r = run(["--staging", reel], [video("s9", `clax-staging-reel-${hash}`, "2026-12-01T00:00:00Z")]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /^reel_url=https:\/\/cdn\.example\/s9\.mp4$/m);
  assert.ok(!r.calls.includes("POST "), r.calls.join("\n"));
});

test("a reel of clax.dev's with the same video is not staging's", () => {
  const r = run(["--staging", reel], [video("p9", `clax-reel-${hash}`, "2026-12-01T00:00:00Z")]);
  assert.equal(r.status, 0, r.stderr);
  assert.ok(r.calls.includes("POST "), r.calls.join("\n"));
  assert.deepEqual(r.names, [`clax-reel-${hash}`, `clax-staging-reel-${hash}`]);
});

test("--staging takes a file, and only one argument is taken", () => {
  for (const args of [["--staging"], ["--staging", "--latest"], [], [reel, reel]]) {
    const r = run(args, []);
    assert.equal(r.status, 2, `${args.join(" ")}: ${r.stderr}`);
    assert.match(r.stderr, /^usage: /m);
  }
});
