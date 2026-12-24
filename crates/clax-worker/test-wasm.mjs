// Checks the Worker's wasm build end to end: builds it (./build.sh), starts
// `wrangler dev --local` on free ports with a fresh `--persist-to` under
// target/clax-worker/wasm-test/, writes notes and blobs through the routes, checks that
// a rollback, a refused journal mode and a transaction past the VFS's cap
// leave the database as it was, then restarts wrangler on the same state
// and checks that a fresh isolate sees the same rows, blob digest and page
// count, and `PRAGMA integrity_check` says ok. The spike's routes are test
// routes (`CLAX_TEST_ROUTES` = `1`); a last start with the checked-in
// `wrangler.jsonc`'s variables checks that they are absent without it, as
// are the instance's test routes. The first start also drives Bluesky
// sign-in's transport (src/atproto_fetch.rs) against a server of this
// process: a redirect answered unfollowed, the body cap with and without a
// Content-Length, and the DPoP headers. Each wrangler is stopped by
// the process group it was started in. Prints one line per check and a JSON
// summary; exits non-zero on the first failure.
//
// `node test-wasm.mjs --no-build` skips the build.

import { mkdirSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { HANG_MS, HERE, STATE, build, pruneRuns, start, timeout, until, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "wasm-test");
const KEEP_RUNS = 3;

function check(ok, what, detail) {
  if (!ok) throw new Error(`FAIL ${what}: ${JSON.stringify(detail)}`);
  console.log(`ok   ${what}`);
}

/** One route call: the status and the parsed JSON body (or text). */
async function call(base, method, path) {
  const res = await fetch(`${base}/do/wasm-test${path}`, { method });
  const text = await res.text();
  let body = text;
  try {
    body = JSON.parse(text);
  } catch {
    // an error's text
  }
  return { status: res.status, body };
}

async function ok(base, method, path) {
  const r = await call(base, method, path);
  if (r.status !== 200) throw new Error(`FAIL ${method} ${path}: ${r.status} ${JSON.stringify(r.body)}`);
  return r.body;
}

/** Bluesky sign-in's transport, through the Worker at `base`, against a
 * server here that logs each request it gets. */
async function transport(base) {
  const CAP = 1024;
  const seen = [];
  // Bodies past the cap still being sent, by path.
  const open = new Set();
  const server = createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      seen.push({ method: req.method, path: req.url, headers: req.headers, body: Buffer.concat(chunks).toString() });
      switch (req.url) {
        case "/redirect":
          res.writeHead(302, { location: "/target" }).end("moved");
          break;
        case "/token":
          res.writeHead(200, { "content-type": "application/json", "DPoP-Nonce": "nonce-2" }).end('{"sub":"x"}');
          break;
        case "/at-cap":
          res.end("x".repeat(CAP));
          break;
        case "/declared":
        case "/endless": {
          // Neither body ever ends: only a reader that stops gets an answer.
          open.add(req.url);
          res.on("close", () => open.delete(req.url));
          if (req.url === "/declared") {
            res.writeHead(200, { "content-length": String(CAP + 1) }).flushHeaders();
            break;
          }
          const more = () => {
            while (!res.destroyed && res.write("x".repeat(CAP)));
          };
          res.on("drain", more);
          more();
          break;
        }
        default:
          res.end("reached");
      }
    });
  });
  await new Promise((ok, fail) => {
    server.once("error", fail);
    server.listen(0, "127.0.0.1", () => ok());
  });
  const origin = `http://127.0.0.1:${server.address().port}`;
  const send = async (path, ask = {}) => {
    const sent = fetch(`${base}/_worker/atproto-fetch`, {
      method: "POST",
      body: JSON.stringify({ url: `${origin}${path}`, max_body: CAP, ...ask }),
    }).then(async (r) => (r.status === 200 ? r.json() : { http: r.status, text: await r.text() }));
    const r = await Promise.race([sent, timeout(HANG_MS)]);
    if (r === "timeout") throw new Error(`FAIL the transport never answered for ${path}`);
    return r;
  };
  try {
    const moved = await send("/redirect");
    check(moved.status === 302 && moved.headers.location === "/target" && moved.body === "", "the sign-in transport answers a redirect as itself", moved);
    check(!seen.some((r) => r.path === "/target"), "and sends nothing to where it points", seen);

    const form = "grant_type=authorization_code&code=c";
    const token = await send("/token", { headers: { dpop: "a.b.c", "content-type": "application/x-www-form-urlencoded" }, body: form });
    check(token.status === 200 && token.headers["dpop-nonce"] === "nonce-2" && token.body === '{"sub":"x"}', "it reads DPoP-Nonce and the body back", token);
    const got = seen.find((r) => r.path === "/token");
    check(got.method === "POST" && got.headers.dpop === "a.b.c" && got.body === form, "it sends the DPoP proof and the form", got);
    check(got.headers["content-type"] === "application/x-www-form-urlencoded" && /^Clax\//.test(got.headers["user-agent"] ?? ""), "with the content type given and Clax's user agent", got);

    const full = await send("/at-cap");
    check(full.status === 200 && full.body.length === CAP, "a body of the cap's size is read whole", { status: full.status, length: full.body?.length });
    for (const path of ["/declared", "/endless"]) {
      const big = await send(path);
      check(big.error === "TooLarge", `a body past the cap is TooLarge without its end (${path})`, big);
      await until(`the transport lets go of ${path}`, () => !open.has(path));
    }
    console.log("ok   and its stream is canceled there");
  } finally {
    server.closeAllConnections();
    server.close();
  }
}

async function main() {
  const t0 = Date.now();
  await build();
  const built = Date.now();
  pruneRuns(ROOT, KEEP_RUNS);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const config = writeConfig(dir, { CLAX_TEST_ROUTES: "1" });
  const running = new Set();
  const cleanup = () => Promise.all([...running].map((w) => w.stop()));
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => void cleanup().then(() => process.exit(130)));
  try {
    let w = await start(dir, config, 1);
    running.add(w);
    await ok(w.base, "POST", "/init");
    for (const body of ["one", "two", "three"]) await ok(w.base, "POST", `/notes?body=${body}`);
    const abort = await ok(w.base, "POST", "/abort?body=never");
    check(abort.count_inside === 4 && abort.count_after === 3, "a rolled-back note is gone", abort);
    const fill = await ok(w.base, "POST", "/fill?mb=2");
    check(fill.store_commits === 1, "2 MiB of blobs in one store commit", fill);
    const wal = await call(w.base, "POST", "/journal?mode=WAL");
    check(wal.status === 500 && String(wal.body).includes("not authorized"), "journal_mode=WAL is refused", wal);
    const memory = await ok(w.base, "POST", "/journal?mode=memory");
    check(memory.journal_mode === "memory", "journal_mode=MEMORY is kept", memory);
    const big = await call(w.base, "POST", "/fill?mb=17");
    check(big.status === 500 && /full/i.test(String(big.body)), "a 17 MiB transaction fails at the 16 MiB cap", big);
    await transport(w.base);
    const before = await ok(w.base, "GET", "/stats?check=1");
    check(
      before.integrity_check === "ok" && before.notes === 3 && before.blobs === 32 && before.journal_mode === "memory",
      "the database holds the notes and the 2 MiB, and is intact",
      before,
    );
    await w.stop();
    running.delete(w);

    w = await start(dir, config, 2);
    running.add(w);
    const after = await ok(w.base, "GET", "/stats?check=1");
    check(after.construction === 1, "the restart runs a fresh isolate", after);
    check(after.integrity_check === "ok", "integrity_check after the restart", after);
    const same = ["notes", "blobs", "page_count", "page_size", "blob_bytes", "blob_fnv1a", "store_chunk_rows"];
    const diff = same.filter((k) => after[k] !== before[k]);
    check(diff.length === 0, `the restart sees the same ${same.join(", ")}`, { diff, before, after });
    const note = await ok(w.base, "POST", "/notes?body=four");
    check(note.count === 4, "writes go on after the restart", note);
    await w.stop();
    running.delete(w);

    // The checked-in configuration: no test routes.
    const plainDir = join(dir, "plain");
    mkdirSync(plainDir, { recursive: true });
    w = await start(dir, writeConfig(plainDir), 3);
    running.add(w);
    for (const [method, path] of [["GET", "/stats"], ["POST", "/notes?body=five"], ["POST", "/init"]]) {
      const r = await call(w.base, method, path);
      // Clax's own router answers: a request with no credential is refused
      // before any route (401 no_credential), and one with a credential
      // finds no such route.
      const refused = r.status === 401 && r.body?.error?.code === "no_credential";
      check(refused || r.status === 404 || r.status === 405, `without test routes ${method} /do/wasm-test${path} is not the spike's`, r);
    }
    for (const [method, path] of [["GET", "/_worker/alarm"], ["POST", "/_worker/hibernate"], ["GET", "/_worker/sandbox"], ["GET", "/_worker/clax-shell/abcdefghjkmn"], ["POST", "/_worker/clax-shell/abcdefghjkmn/forget"], ["POST", "/_worker/atproto-fetch"]]) {
      const r = await fetch(`${w.base}${path}`, { method, headers: { authorization: "Bearer any" } });
      // Clax's own router answers: the made-up token is refused before any
      // route (401), as a real one finds no such route (404 or 405).
      check(r.status === 401 || r.status === 404 || r.status === 405, `without test routes ${method} ${path} is absent`, r.status);
    }
    await w.stop();
    running.delete(w);
    w = await start(dir, config, 4);
    running.add(w);
    const kept = await ok(w.base, "GET", "/stats?check=1");
    check(kept.notes === 4 && kept.integrity_check === "ok", "the plain start wrote nothing to the spike", kept);
    await w.stop();
    running.delete(w);
    const summary = {
      ok: true,
      build_s: (built - t0) / 1000,
      run_s: (Date.now() - built) / 1000,
      page_size: after.page_size,
      page_count: after.page_count,
      store_chunk_rows: after.store_chunk_rows,
      blob_fnv1a: after.blob_fnv1a,
      dir,
    };
    console.log(JSON.stringify(summary));
  } finally {
    await cleanup();
  }
}

main().catch((e) => {
  console.error(e instanceof Error ? e.message : e);
  process.exit(1);
});
