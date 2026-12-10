// A clax's packs on the Worker as a hosted Clax (HOSTED=1), under
// `wrangler dev --local`: a version whose clax.json lists packs is checked
// and its packs' library tests run in the Worker Loader sandbox at the
// publish (clax_server::packs, clax_server::pack_tests; the Pack API
// reference, 9.2), and is in force once the version that carries it is
// published, with no approval, and the page loads the pack (8.11). Builds the Worker (./build.sh), starts it
// with fresh state under target/clax-worker/packs-test/,
// `http://localhost:<port>` as the public origin and `localhost` as the
// site domain, and checks that
//
// - the first person (Ada) sets up with the secret and invites Sam, who
//   joins, mints an agent token, and its agent registers a session;
// - Sam's agent publishing a new clax whose board pack has a failing case
//   is refused 400 `tests_failed`, the report naming the case and the
//   Worker's build (its engine `workers-v8`), and nothing is published;
// - one whose lib.js nests 5,000 parentheses deep is refused `too_large`
//   at lib.js, its parse having overflowed in the checker module's own
//   instance (clax_stack::apart), and the next publish is answered;
// - the board pack of the Pack API reference's example
//   (crates/clax-pack/fixtures/board) with an index.html is published: its
//   two cases pass, each on a scratch store (an in-memory SQLite database
//   in the Worker), and the version records the pack;
// - the pack is in force at once; Sam, the page's maker, reads its view
//   with the pack's needs, operations, texts, its tests passed on the
//   Worker's build, and the environment; Ada, to whom Sam shares it as an
//   editor, and the owner token are refused `admin_only` the view and any
//   change (an approval);
// - "publish anyway" for the passed hash is 409 `not_inconclusive`;
// - the page's site, opened to the world, serves `packs/board` and its
//   `lib.mjs`, the module at the address the descriptor names;
// - a later version whose case fails is refused `tests_failed`, and the
//   clax stays at its version.
//
// No undecided case is forced: workerd enforces no CPU limit, and the
// watchdog that would end a case is reached only past seconds of busy
// time. Prints one line per check and a JSON summary; exits non-zero on the
// first failure. `node test-packs.mjs --no-build` skips the build.

import { mkdirSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { HERE, STATE, build, freePort, pruneRuns, start, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "packs-test");
const TOKEN = "packs-test-token-" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
const SECRET = "packs setup secret " + Math.random().toString(36).slice(2);
const FIXTURE = join(HERE, "../clax-pack/fixtures/board");
/** The engine the Worker's packs' test results are kept under
 * (clax_server::bot::WORKER_ENGINE). */
const ENGINE = "workers-v8";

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

/** The fixture clax with an index.html; `failing` makes its
 * move-to-doing case expect the card in another column. */
function clax(title, failing = false) {
  const files = filesOf(FIXTURE);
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
    const owner = (method, path, body) => call(origin, method, path, { body, headers: { authorization: `Bearer ${TOKEN}` } });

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

    // Sam's artifacts, as his browser lists them.
    const listed = async () => {
      const r = await sam("GET", "/api/artifacts");
      if (!Array.isArray(r.body?.artifacts)) throw new Error(`GET /api/artifacts: ${r.status} ${r.text.slice(0, 300)}`);
      return r.body.artifacts;
    };

    // A new clax whose pack fails a case is refused, and nothing is made.
    const before = (await listed()).length;
    const failed = await agent("POST", "/api/artifacts", { title: "Failing board", files: clax("Failing board", true) });
    const report = failed.body?.error?.packs?.[0];
    check(
      failed.status === 400 && failed.body.error.code === "tests_failed" && report?.pack === "board" && report.passed === 1 && report.total === 2,
      "a new clax whose pack fails a case is refused tests_failed",
      failed.body,
    );
    check(report.cases.length === 1 && report.cases[0].name === "move-to-doing" && report.cases[0].status === "failed", "the refusal names the failing case", report.cases);
    check(typeof report.build === "string" && report.build.endsWith(`+${ENGINE}`), `the results are kept under the Worker's build (${ENGINE})`, report.build);
    const after = (await listed()).length;
    check(after === before, "nothing was published", { before, after });

    // A lib.js nested deeper than the checker module's stack is refused at
    // the publish, its parse run apart from the instance (clax-checker),
    // and the instance answers the next publish.
    const deepFiles = clax("Deep board");
    const lib = "packs/board/lib.js";
    deepFiles[lib] = { content: deepFiles[lib].content + `\nconst deep = ${"(".repeat(5000)}1${")".repeat(5000)};\n`, encoding: "utf8" };
    const deep = await agent("POST", "/api/artifacts", { title: "Deep board", files: deepFiles });
    const refusal = deep.body?.error?.refusals?.[0];
    check(
      deep.status === 400 && deep.body.error.code === "invalid_pack" && refusal?.code === "too_large" && refusal.file === "packs/board/lib.js" && refusal.message.includes("cannot be read"),
      "a clax whose lib.js nests too deep to parse is refused too_large at lib.js",
      deep.body,
    );
    check((await listed()).length === before, "nothing was published", deep.body);

    // The example's board pack passes and is in force once published.
    const made = await agent("POST", "/api/artifacts", { title: "Board", files: clax("Board") });
    check(made.status === 201, "the clax with the board pack is published: its cases pass in the Worker's sandbox", made.body);
    const aid = made.body.artifact.id;

    // Its maker reads the approval view; no one else does.
    const view = await sam("GET", `/api/artifacts/${aid}/pack-approvals`);
    const pack = view.body?.packs?.[0];
    check(view.status === 200 && view.body.packs.length === 1 && pack.name === "board" && pack.state === "in_force" && pack.in_force === pack.hash, "Sam, the page's maker, reads the pack, in force once published", view.body);
    check(
      pack.needs?.db?.read?.join(",") === "cards,columns" && pack.operations?.some((o) => o.name === "board.move" && o.answered_by === "library") && typeof pack.texts?.["lib.js"] === "string" && pack.changes?.since === null,
      "the view shows the pack's needs, operations, texts and changes",
      pack,
    );
    check(pack.tests?.status === "passed" && pack.tests.passed === 2 && pack.tests.total === 2 && pack.tests.build === report.build, "the view shows its tests passed on the Worker's build", pack.tests);
    check(Array.isArray(view.body.environment?.tiers) && typeof view.body.environment.max_steps === "number", "the view shows the environment", view.body.environment);
    // Ada edits the page, shared with her, and still does not answer for it.
    const adaId = (await ada("GET", "/api/hosted/me")).body.person.public_id;
    const shared = await sam("PUT", `/api/hosted/artifacts/${aid}/shares`, { person: adaId, access: "editor" });
    check(shared.status === 200, "Sam shares the page with Ada as an editor", shared.body);
    const adaView = await ada("GET", `/api/artifacts/${aid}/pack-approvals`);
    check(adaView.status === 403 && adaView.body.error.code === "admin_only", "Ada, an editor who did not make the page, is refused the view", adaView.body);
    const ownerView = await owner("GET", `/api/artifacts/${aid}/pack-approvals`);
    check(ownerView.status === 403 && ownerView.body.error.code === "admin_only", "the owner token is refused the view", ownerView.body);
    const approval = { version: view.body.version, hash: pack.hash };
    const adaApproves = await ada("PUT", `/api/artifacts/${aid}/pack-approvals/board`, approval);
    check(adaApproves.status === 403 && adaApproves.body.error.code === "admin_only", "Ada cannot approve it", adaApproves.body);
    const ownerApproves = await owner("PUT", `/api/artifacts/${aid}/pack-approvals/board`, approval);
    check(ownerApproves.status === 403 && ownerApproves.body.error.code === "admin_only", "the owner token cannot approve it", ownerApproves.body);
    const anyway = await sam("PUT", `/api/artifacts/${aid}/pack-tests/${pack.hash}`);
    check(anyway.status === 409 && anyway.body.error.code === "not_inconclusive", "publish anyway for a passed hash is not_inconclusive", anyway.body);

    // The page loads the pack from its site.
    const opened = await sam("PATCH", `/api/artifacts/${aid}`, { site_access: "world" });
    check(opened.status === 200, "Sam opens the page's site to the world", opened.body);
    const site = `http://${aid}.localhost:${port}`;
    const desc = await call(site, "GET", `/_clax/api/packs/board?version=${view.body.version}`);
    check(desc.status === 200 && desc.body.hash === pack.hash && desc.body.library.includes("move") && desc.body.pack_data_changed === null, "the page reads packs/board", desc.body);
    const mod = await call(site, "GET", `/_clax/api/${desc.body.module}`);
    check(
      mod.status === 200 && (mod.headers.get("content-type") ?? "").startsWith("text/javascript") && mod.text.startsWith("export default async function (clax) {"),
      "the page loads its lib.mjs",
      { status: mod.status, head: mod.text.slice(0, 80) },
    );

    // A later version whose case fails is refused; the clax stays.
    const next = await agent("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: clax("Board", true) });
    check(next.status === 400 && next.body.error.code === "tests_failed", "a later version whose case fails is refused tests_failed", next.body);
    const still = await agent("GET", `/api/artifacts/${aid}`);
    check(still.body.artifact.current_version === 1, "the clax stays at its version", still.body.artifact);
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
