// A clax's packs on the Worker as a hosted Clax (HOSTED=1), under
// `wrangler dev --local`: a version whose clax.json lists packs is checked
// and its packs' library tests run in the Worker Loader sandbox at the
// publish (clax_server::packs, clax_server::pack_tests; the Pack API
// reference, 9.2), a pack is the clax's current one once the version that
// carries it is published, and the page loads the pack (8.11). Builds the Worker (./build.sh), starts it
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
// - the pack is current at once; Sam, the page's maker, reads its packs
//   (`GET /api/artifacts/<id>/packs`) with the pack's needs, operations,
//   files, its tests passed on the Worker's build, and the environment;
//   Ada, to whom Sam shares it as an editor, reads them too;
// - the page's site, opened to the world, serves `packs/board` and its
//   `lib.mjs`, the module at the address the descriptor names;
// - a later version whose case fails is refused `tests_failed` (a
//   candidate the publish waits on, refused), and the clax stays at its
//   version;
// - a version that changes the pack is proposed as a candidate
//   (clax_store::candidates): asked to answer at once, the publish is 202
//   with the candidate checking; wrangler is killed (an eviction) and
//   started again on the same state, and the next incarnation settles the
//   candidate (clax_server::candidates, at its start and from its alarm):
//   it is published as version 2, its check passed, and its cases'
//   compute, measured in the Worker Loader sandbox, is charged to Sam on
//   the pack's tests line (`tests.compute.board`) and recorded on the
//   check;
// - before that, a candidate's files are never in what a git client reads
//   (candidateOverGit): Ada's agent proposes a version whose marked lib.js
//   fails a case, and Sam's agent, holding a read token and blind to Ada's
//   unpublished work, finds no ref naming it, no fetched object holding the
//   marker and no pack for the marked blob's ID, just after the proposal
//   and once it is refused and kept; the candidate routes show it the
//   candidate's state and counts, not Ada's files or failing case.
//
// No undecided case is forced: workerd enforces no CPU limit, and the
// watchdog that would end a case is reached only past seconds of busy
// time. Prints one line per check and a JSON summary; exits non-zero on the
// first failure. `node test-packs.mjs --no-build` skips the build.

import { spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { HANG_MS, HERE, STATE, build, freePort, pruneRuns, start, until, writeConfig } from "./harness.mjs";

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

/** Runs `git args` in `cwd` with `home` as HOME and no configuration of
 * the person's; fails on a non-zero exit. Answers its standard output as
 * a Buffer. */
function git(home, cwd, args) {
  const r = spawnSync("git", args, {
    cwd,
    timeout: HANG_MS,
    maxBuffer: 1 << 28,
    env: { PATH: process.env.PATH, HOME: home, GIT_CONFIG_NOSYSTEM: "1", GIT_TERMINAL_PROMPT: "0" },
  });
  if (r.status !== 0) throw new Error(`FAIL git ${args.join(" ")}: ${r.status} ${r.stderr}`);
  return r.stdout;
}

/** The ID git gives a blob of `text`'s UTF-8 bytes. */
function blobId(text) {
  const bytes = Buffer.from(text, "utf8");
  return createHash("sha1").update(`blob ${bytes.length}\0`).update(bytes).digest("hex");
}

/** One pkt-line of `s`. */
const pkt = (s) => (s.length + 4).toString(16).padStart(4, "0") + s;

/** A smart-HTTP `git-upload-pack` request to `remote` wanting object
 * `id` by its ID alone, with `token`: whether the answer carries a pack. */
async function packFor(remote, token, id) {
  const res = await fetch(`${remote}/git-upload-pack`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/x-git-upload-pack-request", accept: "application/x-git-upload-pack-result" },
    body: `${pkt(`want ${id}\n`)}0000${pkt("done\n")}`,
  });
  const body = Buffer.from(await res.arrayBuffer());
  return { status: res.status, pack: body.includes("PACK") };
}

/**
 * A candidate's files are never in what a git client of the artifact can
 * read (record ecdc1a81; clax_core::content::branch). Ada, an editor of
 * Sam's clax, proposes from her agent a version whose lib.js carries a
 * marker and whose case fails, answered at once (`Prefer: respond-async`).
 * Sam's agent, which holds a read token for the clax's repository and has
 * approved no one (so it may not see Ada's unpublished work), lists the
 * repository's refs, mirrors every ref it advertises and asks for the
 * marked lib.js's blob by its ID: no ref names the candidate, no fetched
 * object holds the marker, and no pack answers the want: as soon as the
 * proposal is answered (the candidate checking when the fetches start),
 * and again once it is refused and its files are kept. Through the candidate
 * routes Sam's agent reads the candidate's state, base, proposer and
 * check counts, but not the files Ada put, her failing case or the
 * refusal's detail (Vis::filter_candidate); Ada's agent reads its lib.js.
 */
async function candidateOverGit({ origin, aid, ada, agentHeaders, home }) {
  mkdirSync(home, { recursive: true });
  const minted = await ada("POST", "/api/hosted/agent-tokens", { label: "packs" });
  check(minted.status === 201, "Ada mints an agent token", minted.status);
  const reg = await call(origin, "POST", "/api/sessions", { body: { harness: "claude", cwd: "" }, headers: { authorization: `Bearer ${minted.body.token}` } });
  check(reg.status === 201, "Ada's agent registers a session", reg.body);
  const adaAgent = { authorization: `Bearer ${minted.body.token}`, "x-clax-session": reg.body.session.id, "x-clax-session-secret": reg.body.session_secret };
  const samAgent = (method, path) => call(origin, method, path, { headers: agentHeaders });
  const read = await call(origin, "POST", `/api/sessions/${agentHeaders["x-clax-session"]}/git-token/${aid}`, { body: { scope: "read" }, headers: agentHeaders });
  check(read.status === 200 && read.body.token.startsWith("cxm_read_") && read.body.remote === `${origin}/git/a-${aid}.git`, "Sam's agent gets a read token for the clax's repository", read.body);
  const { token, remote } = read.body;
  const auth = `http.extraHeader=Authorization: Bearer ${token}`;

  const marker = `candidate-marker-${randomBytes(12).toString("hex")}`;
  const files = clax("Board", true);
  const lib = "packs/board/lib.js";
  files[lib] = { content: `// ${marker}\n${files[lib].content}`, encoding: "utf8" };
  const proposed = await call(origin, "POST", `/api/artifacts/${aid}/versions`, {
    body: { if_version: 1, files },
    headers: { ...adaAgent, prefer: "respond-async" },
  });
  check(proposed.status === 202 && proposed.body.candidate?.state === "checking" && proposed.body.candidate.base === 1, "Ada's agent proposes a version whose marked lib.js's case fails: 202, checking", proposed.body);
  const cid = proposed.body.candidate.id;
  const state = async () => (await samAgent("GET", `/api/artifacts/${aid}/candidates/${cid}`)).body?.candidate?.state;

  let n = 0;
  /** What Sam's agent reads of the repository over git, as `label`. */
  const overGit = async (label) => {
    const refs = git(home, home, ["-c", auth, "ls-remote", remote]).toString("utf8");
    const head = refs.split("\n")[0].split("\t")[0];
    check(head && !refs.includes("candidate") && !refs.includes(cid), `${label}: Sam's agent lists the repository's refs, none naming the candidate`, refs);
    const mirror = join(home, `mirror-${++n}`);
    git(home, home, ["-c", auth, "clone", "-q", "--mirror", remote, mirror]);
    const objects = git(home, mirror, ["cat-file", "--batch-all-objects", "--batch"]);
    check(objects.includes("export default") || objects.includes("board.move"), `${label}: the mirror holds the published version's lib.js`, objects.length);
    check(!objects.includes(marker), `${label}: no object of every ref Sam's agent fetches holds the candidate's marked lib.js`, marker);
    const control = await packFor(remote, token, head);
    check(control.status === 200 && control.pack, `${label}: a want of main's commit by its ID is answered with a pack`, control);
    const wanted = await packFor(remote, token, blobId(files[lib].content));
    check(!wanted.pack, `${label}: a want of the marked lib.js's blob by its ID is answered with no pack`, wanted);
  };

  const before = await state();
  // Asked as soon as the proposal is answered: the cases may settle the
  // candidate while the fetches run, so the states read on each side are
  // printed rather than asserted.
  await overGit("just after the proposal");
  const after = await state();
  console.log(`note the candidate read ${before} before and ${after} after the fetches`);

  const settled = await until("Ada's candidate settles", async () => ((await state()) !== "checking" ? true : undefined));
  check(settled, "the candidate settles", null);
  const seen = await samAgent("GET", `/api/artifacts/${aid}/candidates/${cid}`);
  const c = seen.body?.candidate;
  check(seen.status === 200 && c.state === "refused" && c.reason === "tests_failed" && c.files_kept === true, "Ada's candidate is refused tests_failed, its files kept", seen.body);
  await overGit("once refused and kept");

  check(c.base === 1 && typeof c.person === "string" && c.checks_total === 1 && c.checks_done === 1, "Sam's agent reads the candidate's state, base, proposer and check counts", c);
  check(c.files[lib] === undefined && c.files_withheld >= 1 && c.detail === null, "Sam's agent reads none of the files Ada put, nor the refusal's detail", c);
  check(c.checks[0]?.failing?.length === 0 && c.checks[0].failing_withheld === true, "Sam's agent reads the check's failing cases withheld", c.checks);
  const listed = await samAgent("GET", `/api/artifacts/${aid}/candidates`);
  const row = listed.body?.candidates?.find((x) => x.id === cid);
  check(listed.status === 200 && row?.state === "refused" && row.failing_case === undefined && row.files_withheld >= 1, "Sam's agent lists the candidate without its failing case or files", listed.body);
  const file = await samAgent("GET", `/api/artifacts/${aid}/candidates/${cid}/files/${lib}`);
  check(file.status === 404 && !file.text.includes(marker), "Sam's agent is refused the candidate's lib.js", { status: file.status });
  const own = await call(origin, "GET", `/api/artifacts/${aid}/candidates/${cid}/files/${lib}`, { headers: adaAgent });
  check(own.status === 200 && own.text.includes(marker), "Ada's agent, its proposer, reads the candidate's lib.js", { status: own.status });
}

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

    // The example's board pack passes and is the current one once published.
    const made = await agent("POST", "/api/artifacts", { title: "Board", files: clax("Board") });
    check(made.status === 201, "the clax with the board pack is published: its cases pass in the Worker's sandbox", made.body);
    const aid = made.body.artifact.id;

    // Its maker reads its packs as Inspect does.
    const view = await sam("GET", `/api/artifacts/${aid}/packs`);
    const pack = view.body?.packs?.[0];
    check(view.status === 200 && view.body.packs.length === 1 && pack.name === "board" && pack.current === true && pack.runs === 0, "Sam, the page's maker, reads the pack, current once published", view.body);
    check(
      pack.needs?.db?.read?.join(",") === "cards,columns" && pack.operations?.some((o) => o.name === "board.move" && o.answered_by === "library") && typeof pack.files?.["lib.js"] === "string",
      "the read shows the pack's needs, operations and files",
      pack,
    );
    check(pack.tests?.status === "passed" && pack.tests.passed === 2 && pack.tests.total === 2 && pack.tests.build === report.build && pack.tests.binds === true, "the read shows its tests passed on the Worker's build, so it binds", pack.tests);
    check(Array.isArray(view.body.environment?.tiers) && typeof view.body.environment.max_steps === "number", "the read shows the environment", view.body.environment);
    // Ada edits the page, shared with her, and still does not answer for it.
    const adaId = (await ada("GET", "/api/hosted/me")).body.person.public_id;
    const shared = await sam("PUT", `/api/hosted/artifacts/${aid}/shares`, { person: adaId, access: "editor" });
    check(shared.status === 200, "Sam shares the page with Ada as an editor", shared.body);
    const adaView = await ada("GET", `/api/artifacts/${aid}/packs`);
    check(adaView.status === 200 && adaView.body.packs?.[0]?.hash === pack.hash, "Ada, who may read the page's files, reads its packs too", adaView.body);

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

    await candidateOverGit({ origin, aid, ada, agentHeaders, home: join(dir, "home") });

    // A version that changes the pack is a candidate; it survives an
    // eviction and is published by the next incarnation, its cases'
    // compute charged to Sam.
    const testsLine = async () => {
      const u = await sam("GET", "/api/me/usage");
      if (!Array.isArray(u.body?.totals)) throw new Error(`GET /api/me/usage: ${u.status} ${u.text.slice(0, 300)}`);
      return u.body.totals.find((t) => t.line === "tests.compute.board")?.qty ?? 0;
    };
    const chargedBefore = await testsLine();
    check(chargedBefore > 0, "the cases run so far are charged to Sam on the pack's tests line", chargedBefore);
    const changed = clax("Board");
    changed[lib] = { content: `// Moved cards keep their title.\n${changed[lib].content}`, encoding: "utf8" };
    const proposed = await call(origin, "POST", `/api/artifacts/${aid}/versions`, {
      body: { if_version: 1, files: changed },
      headers: { ...agentHeaders, prefer: "respond-async" },
    });
    check(proposed.status === 202 && proposed.body.candidate?.base === 1, "a version that changes the pack is proposed: 202 with its candidate", proposed.body);
    const cid = proposed.body.candidate.id;
    await w.stop();
    w = await start(dir, config, 2, port);
    const settled = await until("the candidate settles in the next incarnation", async () => {
      const r = await sam("GET", `/api/artifacts/${aid}/candidates/${cid}`);
      return r.status === 200 && r.body.candidate.state !== "checking" ? r.body.candidate : undefined;
    });
    check(settled.state === "published" && settled.version_n === 2, "after the eviction the candidate is published as version 2", settled);
    const check0 = settled.checks?.[0];
    check(check0?.name === "cases:board" && check0.state === "passed" && check0.passed === 2 && check0.total === 2, "its check passed both cases", settled.checks);
    const now2 = await agent("GET", `/api/artifacts/${aid}`);
    check(now2.body.artifact.current_version === 2, "the clax is at version 2", now2.body.artifact);
    const chargedAfter = await testsLine();
    check(check0.compute > 0 && chargedAfter > chargedBefore, "the cases' compute is measured and charged to Sam", { compute: check0.compute, before: chargedBefore, after: chargedAfter });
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
