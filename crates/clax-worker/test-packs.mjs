// A clax's packs on the Worker as a hosted Clax (HOSTED=1), under
// `wrangler dev --local`: a proposed version whose clax.json lists packs
// is checked, and waits on its packs' library tests, run in the Worker
// Loader sandbox (clax_server::packs, clax_server::pack_tests as a check
// of proposed versions; the Pack API reference, 9.2). Builds the Worker
// (./build.sh), starts it with fresh state under
// target/clax-worker/packs-test/, `http://localhost:<port>` as the public
// origin and `localhost` as the site domain, and checks that
//
// - the first person (Ada) sets up with the secret and invites Sam, who
//   joins, mints an agent token, and its agent registers a session; Sam's
//   agent makes a page;
// - a version whose lib.js nests 5,000 parentheses deep is refused
//   `invalid_pack`, `too_large` at lib.js, its parse having overflowed in
//   the checker module's own instance (clax_stack::apart), and the next
//   publish is answered;
// - a version bringing the board pack of the Pack API reference's example
//   (crates/clax-pack/fixtures/board) with a case that fails is refused
//   `check_failed` naming `packs:board`; its candidate is refused, its
//   check failed naming the case, the results kept under the Worker's
//   build (engine `workers-v8`), and the page stays at its version;
// - the example as it is is published as version 2: its two cases pass,
//   each on a scratch store (an in-memory SQLite database in the Worker),
//   and the check's cost, its cases' compute measured in the Worker Loader
//   sandbox, is charged to Sam on the pack's tests line
//   (`tests.compute.board`);
// - a version that changes the pack, asked to answer at once, is 202 with
//   its candidate checking; wrangler is killed (an eviction) and started
//   again on the same state, and the candidate is settled (by a task of
//   the first incarnation, or by the next at its start and from its
//   alarm): it is published as version 3, its check passed, and its
//   compute charged to Sam.
//
// No undecided case is forced: workerd enforces no CPU limit, and the
// watchdog that would end a case is reached only past seconds of busy
// time. Prints one line per check and a JSON summary; exits non-zero on the
// first failure. `node test-packs.mjs --no-build` skips the build.

import { mkdirSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { HERE, STATE, build, freePort, pruneRuns, start, until, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "packs-test");
const TOKEN = "packs-test-token-" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
const SECRET = "packs setup secret " + Math.random().toString(36).slice(2);
const FIXTURE = join(HERE, "../clax-pack/fixtures/board");
/** The engine the Worker's packs' test results are kept under
 * (clax_server::bot::WORKER_ENGINE). */
const ENGINE = "workers-v8";
const LIB = "packs/board/lib.js";

const summary = { ok: false, checks: 0 };

function check(ok, what, detail) {
  summary.checks++;
  if (!ok) throw new Error(`FAIL ${what}: ${JSON.stringify(detail)}`);
  console.log(`ok   ${what}`);
}

/** `method` `path` on `base` with `headers`: `{status, body, headers, text}`. */
async function call(base, method, path, { body, headers = {} } = {}) {
  const res = await fetch(`${base}${path}`, {
    method,
    headers: { "content-type": "application/json", ...headers },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let v = text;
  try {
    v = JSON.parse(text);
  } catch {
    // not JSON
  }
  return { status: res.status, body: v, headers: res.headers, text };
}

/** Every file under `dir`, by path from it, as a publish's `files`. */
function filesOf(dir) {
  const out = {};
  const walk = (d) => {
    for (const name of readdirSync(d)) {
      const p = join(d, name);
      if (statSync(p).isDirectory()) walk(p);
      else out[relative(dir, p)] = { content: readFileSync(p, "utf8"), encoding: "utf8" };
    }
  };
  walk(dir);
  return out;
}

/** The fixture clax with an index.html titled `title`, its clax.json
 * declaring the root contract every new version declares; `failing` makes
 * its move-to-doing case expect the card in another column. */
function clax(title, failing = false) {
  const files = filesOf(FIXTURE);
  files["clax.json"] = { content: `{"contract": "clax@1.0", "capabilities": {"db": {}}, "packs": ["board"]}`, encoding: "utf8" };
  files["index.html"] = { content: `<title>${title}</title><h1>${title}</h1>`, encoding: "utf8" };
  if (failing) {
    const path = "packs/board/cases/move-to-doing.json";
    const c = JSON.parse(files[path].content);
    c.expect.result.column = "Done";
    files[path] = { content: JSON.stringify(c, null, 2) + "\n", encoding: "utf8" };
  }
  return files;
}

/** The cookie a sign-in answer set. */
const cookieOf = (r) => (r.headers.get("set-cookie") ?? "").split(";")[0];

async function main() {
  await build();
  pruneRuns(ROOT, 3);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const port = await freePort();
  const origin = `http://localhost:${port}`;
  const config = writeConfig(dir, {
    HOSTED: "1",
    PUBLIC_ORIGIN: origin,
    SITE_DOMAIN: "localhost",
    SETUP_SECRET: SECRET,
    CLAX_TOKEN: TOKEN,
  });
  let w;
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => void (w ? w.stop() : Promise.resolve()).then(() => process.exit(130)));
  try {
    w = await start(dir, config, 1, port);

    // Ada sets up; Sam joins and mints an agent token.
    const setup = await call(origin, "POST", "/api/hosted/setup", { body: { secret: SECRET, name: "Ada" }, headers: { origin } });
    check(setup.status === 200, "Ada sets up with the secret", setup.body);
    const ada = (method, path, body) => call(origin, method, path, { body, headers: { cookie: cookieOf(setup), origin } });
    const invite = await ada("POST", "/api/people/invites", { name: "Sam" });
    check(invite.status === 201, "Ada invites Sam", invite.body);
    const code = invite.body.invite.url.split("/").pop();
    const joined = await call(origin, "POST", `/api/hosted/invites/${code}/accept`, { body: {}, headers: { origin } });
    check(joined.status === 200, "Sam joins", joined.body);
    const sam = (method, path, body) => call(origin, method, path, { body, headers: { cookie: cookieOf(joined), origin } });
    const minted = await sam("POST", "/api/hosted/agent-tokens", { label: "packs" });
    check(minted.status === 201 && minted.body.token.startsWith("cxa_"), "Sam mints an agent token", minted.status);
    // An agent of another machine writes from a session it registers.
    const registered = await call(origin, "POST", "/api/sessions", { body: { harness: "claude", cwd: "" }, headers: { authorization: `Bearer ${minted.body.token}` } });
    check(registered.status === 201, "Sam's agent registers a session", registered.body);
    const agentHeaders = { authorization: `Bearer ${minted.body.token}`, "x-clax-session": registered.body.session.id, "x-clax-session-secret": registered.body.session_secret };
    const agent = (method, path, body) => call(origin, method, path, { body, headers: agentHeaders });

    // Sam's agent makes a page; the packs come as versions of it.
    const page = { "index.html": { content: "<title>Board</title><h1>Board</h1>", encoding: "utf8" } };
    const made = await agent("POST", "/api/artifacts", { contract: "clax@1.0", title: "Board", files: page });
    check(made.status === 201, "Sam's agent makes a page", made.body);
    const aid = made.body.artifact.id;
    const current = async () => (await agent("GET", `/api/artifacts/${aid}`)).body.artifact.current_version;
    const candidates = async () => {
      const r = await sam("GET", `/api/artifacts/${aid}/candidates`);
      if (!Array.isArray(r.body?.candidates)) throw new Error(`GET candidates: ${r.status} ${r.text.slice(0, 300)}`);
      return r.body.candidates;
    };
    const candidate = async (cid) => (await sam("GET", `/api/artifacts/${aid}/candidates/${cid}`)).body?.candidate;
    // Sam's charges on the pack's tests line.
    const testsLine = async () => {
      const u = await sam("GET", "/api/me/usage");
      if (!Array.isArray(u.body?.totals)) throw new Error(`GET /api/me/usage: ${u.status} ${u.text.slice(0, 300)}`);
      return u.body.totals.find((t) => t.line === "tests.compute.board")?.qty ?? 0;
    };

    // A lib.js nested deeper than the checker module's stack is refused,
    // its parse run apart from the instance (clax-checker), and the
    // instance answers the next publish.
    const deepFiles = clax("Deep board");
    deepFiles[LIB] = { content: deepFiles[LIB].content + `\nconst deep = ${"(".repeat(5000)}1${")".repeat(5000)};\n`, encoding: "utf8" };
    const deep = await agent("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: deepFiles });
    const refusal = deep.body?.error?.refusals?.[0];
    check(
      deep.status === 400 && deep.body.error.code === "invalid_pack" && refusal?.code === "too_large" && refusal.file === LIB,
      "a version whose lib.js nests too deep to parse is refused too_large at lib.js",
      deep.body,
    );
    check((await current()) === 1, "nothing was published", deep.body);

    // A version whose pack fails a case is refused, naming the check.
    const failed = await agent("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: clax("Board", true) });
    check(
      failed.status === 400 && failed.body.error?.code === "check_failed" && (failed.body.error.message ?? "").includes("packs:board"),
      "a version whose pack fails a case is refused check_failed, naming packs:board",
      failed.body,
    );
    check((await current()) === 1, "the page stays at its version", failed.body);
    const refused = (await candidates())[0];
    const refusedFull = await candidate(refused.id);
    const failedCheck = refusedFull?.checks?.[0];
    check(refusedFull?.state === "refused" && failedCheck?.name === "packs:board" && failedCheck.state === "failed", "its candidate is refused, its packs:board check failed", refusedFull);
    check(JSON.stringify(failedCheck.detail?.failed) === JSON.stringify(["move-to-doing"]) && failedCheck.detail.passed === 1 && failedCheck.detail.total === 2, "the check names the failing case", failedCheck.detail);
    check(typeof failedCheck.detail.build === "string" && failedCheck.detail.build.endsWith(`+${ENGINE}`), `the results are kept under the Worker's build (${ENGINE})`, failedCheck.detail.build);

    // The example's board pack passes and is published.
    const chargedBefore = await testsLine();
    const passed = await agent("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: clax("Board") });
    check(passed.status === 201 && passed.body.candidate?.state === "published" && (await current()) === 2, "a version bringing the board pack is published as version 2 once its cases pass in the Worker's sandbox", passed.body);
    const passedFull = await candidate(passed.body.candidate.id);
    const passedCheck = passedFull?.checks?.[0];
    check(passedCheck?.name === "packs:board" && passedCheck.state === "passed" && passedCheck.detail?.passed === 2 && passedCheck.detail.total === 2, "its packs:board check passed both cases", passedFull?.checks);
    const qty = (passedCheck.cost?.lines ?? []).find((l) => l.line === "tests.compute.board")?.qty ?? 0;
    const chargedAfter = await testsLine();
    check(qty > 0 && chargedAfter >= chargedBefore + qty, "the cases' compute, measured in the Worker Loader sandbox, is the check's cost, charged to Sam on the pack's tests line", { cost: passedCheck.cost, before: chargedBefore, after: chargedAfter });

    // A version that changes the pack is a candidate; it survives an
    // eviction and is published, its cases' compute charged to Sam.
    const changed = clax("Board");
    changed[LIB] = { content: `// Moved cards keep their title.\n${changed[LIB].content}`, encoding: "utf8" };
    const proposed = await call(origin, "POST", `/api/artifacts/${aid}/versions`, {
      body: { if_version: 2, files: changed },
      headers: { ...agentHeaders, prefer: "respond-async" },
    });
    check(proposed.status === 202 && proposed.body.candidate?.state === "checking" && proposed.body.candidate.base === 2, "a version that changes the pack, asked to answer at once, is 202 with its candidate checking", proposed.body);
    const cid = proposed.body.candidate.id;
    await w.stop();
    w = await start(dir, config, 2, port);
    const settled = await until("the candidate settles", async () => {
      const c = await candidate(cid);
      return c && c.state !== "checking" ? c : undefined;
    });
    check(settled.state === "published" && settled.version_n === 3, "the candidate is published as version 3 across the restart", settled);
    const check3 = settled.checks?.[0];
    check(check3?.name === "packs:board" && check3.state === "passed", "its check passed", settled.checks);
    check((await current()) === 3, "the page is at version 3", null);
    const qty3 = (check3.cost?.lines ?? []).find((l) => l.line === "tests.compute.board")?.qty ?? 0;
    const chargedLast = await testsLine();
    check(qty3 > 0 && chargedLast >= chargedAfter + qty3, "its cases' compute is charged to Sam", { cost: check3.cost, before: chargedAfter, after: chargedLast });
    summary.ok = true;
  } finally {
    if (w) await w.stop();
  }
  console.log(JSON.stringify({ ...summary, dir }));
}

main().catch((e) => {
  console.error(e instanceof Error ? e.message : e);
  process.exit(1);
});
