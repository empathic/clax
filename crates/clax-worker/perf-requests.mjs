// What one request costs the instance's object, stage by stage, on demand
// (no check runs it, and it fails on no number): starts `wrangler dev
// --local` hosted with CLAX_TEST_ROUTES=1 on fresh state, seeds it over
// HTTP, then sends each request of REQUESTS one at a time CLAX_PERF_SAMPLES
// times and prints what `x-clax-stages` says of it (src/timing.rs, a header
// of the test mode alone), as means: each stage's milliseconds and store
// jobs, and the 4 KiB chunks read past SQLite's page cache and the commits.
//
// The object's storage is a local file here, so the times are a deployed
// object's only in their proportions; the counts are the same in both.
//
//   bazelisk test //crates/clax-worker:perf_requests --test_output=all \
//     --nocache_test_results
//   --test_env=CLAX_PERF_SCALE=0.1   a tenth of the seed (SEED below)

import { mkdirSync } from "node:fs";
import { request } from "node:http";
import { join } from "node:path";
import { STATE, build, freePort, pruneRuns, start, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "perf-requests");
const TOKEN = "perf-owner-token-" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
const SECRET = "perf setup secret " + Math.random().toString(36).slice(2);
const SAMPLES = Number(process.env.CLAX_PERF_SAMPLES || 200);
const SCALE = Number(process.env.CLAX_PERF_SCALE || 1);
const n = (count) => Math.max(1, Math.round(count * SCALE));
/** What the instance holds: agent sessions nearly all ended (an agent token
 * keeps 16 live), agent tokens nearly all revoked. The `wide` sessions are
 * ended ones with a row of most of a page each, which take `sessions` past
 * SQLite's 8 MiB page cache as tens of thousands of plain ones would. */
const SEED = { artifacts: n(300), threadsEach: 8, sessions: n(6000), wide: n(3000), grants: n(300) };

const ANCHOR = JSON.stringify({ kind: "element", selector: "main", quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" });

async function main() {
  await build();
  pruneRuns(ROOT, 3);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const port = await freePort();
  const host = `localhost:${port}`;
  const origin = `http://${host}`;
  const config = writeConfig(dir, {
    HOSTED: "1",
    PUBLIC_ORIGIN: origin,
    SITE_DOMAIN: "localhost",
    SETUP_SECRET: SECRET,
    CLAX_TOKEN: TOKEN,
    CLAX_TEST_ROUTES: "1",
  });

  const send = (method, path, headers = {}, body) =>
    new Promise((ok, fail) => {
      const json = body !== undefined && !(body instanceof FormData);
      const req = request({ host: "127.0.0.1", port, method, path, headers: { host, ...(json ? { "content-type": "application/json" } : {}), ...headers }, setHost: false }, (res) => {
        const chunks = [];
        res.on("data", (c) => chunks.push(c));
        res.on("error", fail);
        res.on("end", () => ok({ status: res.statusCode, headers: res.headers, text: Buffer.concat(chunks).toString("utf8") }));
      });
      req.on("error", fail);
      req.end(json ? JSON.stringify(body) : undefined);
    });
  const need = async (method, path, headers, body) => {
    const r = await send(method, path, headers, body);
    if (r.status >= 300) throw new Error(`${method} ${path}: ${r.status} ${r.text.slice(0, 300)}`);
    return { ...r, json: r.text ? JSON.parse(r.text.replace(/^[\s\S]*?^data: /m, "")) : null };
  };
  const token = { authorization: `Bearer ${TOKEN}` };
  const browser = { origin, "sec-fetch-site": "same-origin" };

  const w = await start(dir, config, 1, port);
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => void w.stop().then(() => process.exit(130)));
  try {
    const setup = await send("POST", "/api/hosted/setup", browser, { secret: SECRET, name: "Ada" });
    const cookie = /clax_session=[^;]+/.exec(String(setup.headers["set-cookie"]))?.[0];
    if (!cookie) throw new Error(`setup: ${setup.status} ${setup.text}`);
    const owner = { ...browser, cookie };

    const agent = { authorization: `Bearer ${(await need("POST", "/api/hosted/agent-tokens", owner, { label: "agent" })).json.token}` };
    const accept = { accept: "application/json, text/event-stream" };
    const hello = { jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "perf", version: "1" } } };
    const hers = { ...agent, ...accept, "mcp-session-id": (await need("POST", "/mcp", { ...agent, ...accept }, hello)).headers["mcp-session-id"] };
    const tool = async (name, args) => {
      const r = await need("POST", "/mcp", hers, { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } });
      if (!r.json.result || r.json.result.isError) throw new Error(`${name}: ${r.text.slice(0, 300)}`);
      return r.text;
    };
    // The owner's agent makes each page, and answers one thread of each: an
    // item each in the owner's inbox.
    const ids = [];
    for (let i = 0; i < SEED.artifacts; i++) {
      const made = await tool("publish", { contract: "clax@1.0", html: `<title>Page ${i}</title><main><h2>Page ${i}</h2></main>` });
      const id = /\/a\/([0-9a-z]{12})\b/.exec(made)?.[1] ?? /\b([0-9a-z]{12})\b/.exec(made)[1];
      ids.push(id);
      for (let t = 0; t < SEED.threadsEach; t++) {
        const form = new FormData();
        form.set("anchor", ANCHOR);
        form.set("body", `Thread ${t} on page ${i}: ${"the heading could say more. ".repeat(6)}`);
        form.set("version", "1");
        const r = await fetch(`${origin}/api/artifacts/${id}/threads`, { method: "POST", headers: owner, body: form });
        if (r.status !== 201) throw new Error(`a thread: ${r.status} ${await r.text()}`);
        const tid = (await r.json()).thread.id;
        if (t === 0) await tool("comments_reply", { url_or_id: id, thread_id: tid, text: "The heading says more now." });
      }
    }
    console.log(`seeded ${ids.length} artifacts, ${ids.length * SEED.threadsEach} threads`);
    for (let i = 0; i < SEED.grants; i++) {
      const made = await need("POST", "/api/hosted/agent-tokens", owner, { label: `machine-${i}` });
      if (i % 20 !== 0) await need("DELETE", `/api/hosted/agent-tokens/${made.json.id}`, owner);
    }
    let session = "";
    for (let i = 0; i < SEED.sessions; i++) session = (await need("POST", "/mcp", { ...agent, ...accept }, hello)).headers["mcp-session-id"];
    for (let i = 0; i < SEED.wide; i++) {
      const made = await need("POST", "/api/sessions", token, { harness: "claude", cwd: `/${"w".repeat(3000)}` });
      await need("PATCH", `/api/sessions/${made.json.session?.id ?? made.json.id}`, token, { ended: true });
    }
    console.log(`seeded ${SEED.grants} grants, ${SEED.sessions + SEED.wide} agent sessions`);

    console.log(`the owner's inbox: ${(await need("GET", "/api/inbox/summary", owner)).text}`);

    const aid = ids[Math.floor(ids.length / 2)];
    let tag;
    /** Each request's name, and how it is sent. */
    const REQUESTS = [
      ["me, signed out", () => send("GET", "/api/hosted/me")],
      ["me, signed in", () => send("GET", "/api/hosted/me", owner)],
      ["inbox summary", () => send("GET", "/api/inbox/summary", owner)],
      ["open questions", () => send("GET", "/api/questions?status=open", owner)],
      ["open questions, unchanged", async () => send("GET", "/api/questions?status=open", { ...owner, "if-none-match": (tag ??= (await send("GET", "/api/questions?status=open", owner)).headers.etag) })],
      ["an artifact", () => send("GET", `/api/artifacts/${aid}`, owner)],
      ["threads (a daemon's poll)", () => send("GET", `/api/artifacts/${aid}/threads?include_resolved=true&limit=200`, token)],
      ["an agent's MCP ping", () => send("POST", "/mcp", { ...agent, ...accept, "mcp-session-id": session }, { jsonrpc: "2.0", id: 2, method: "ping" })],
      ["presence heartbeat (a write)", () => send("PUT", "/api/viewers/me/presence", owner, { artifact_id: aid, state: "here", tab: "perf" })],
    ];
    const rows = [];
    for (const [name, call] of REQUESTS) {
      let status = 0;
      for (let i = 0; i < 5; i++) status = (await call()).status;
      const sum = {};
      const add = (k, v) => (sum[k] = (sum[k] ?? 0) + Number(v));
      for (let i = 0; i < SAMPLES; i++) {
        // `total=3ms,jobs:9,reads:0,writes:0,commits:0 body=…`
        for (const part of String((await call()).headers["x-clax-stages"] ?? "").split(" ")) {
          const m = /^(\w+)=([\d.]+)ms,jobs:(\d+),reads:(\d+),writes:\d+,commits:(\d+)$/.exec(part);
          if (!m) throw new Error(`${name}: no x-clax-stages (${part})`);
          add(m[1], m[2]);
          add(`${m[1]} jobs`, m[3]);
          if (m[4] !== "0" || m[1] === "total") add(`${m[1]} reads`, m[4]);
          if (m[1] === "total") add("commits", m[5]);
        }
      }
      for (const k of Object.keys(sum)) sum[k] = Number((sum[k] / SAMPLES).toFixed(2));
      rows.push({ request: name, status, ...sum });
    }
    for (const { request, status, ...sum } of rows) {
      console.log(`${request} (${status}): ${Object.entries(sum).map(([k, v]) => `${k} ${v}`).join(", ")}`);
    }
    console.log(JSON.stringify({ seed: SEED, samples: SAMPLES, rows }));
  } finally {
    await w.stop();
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
