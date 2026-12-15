// A clax's packs on the Worker as a hosted Clax (HOSTED=1), under
// `wrangler dev --local`: a version whose clax.json lists packs is
// checked before it is recorded (clax_server::packs), its modules parsed
// in the checker module's own instance (crates/clax-checker), and the
// page loads a pack through its site (the Pack API reference,
// docs/superpowers/specs/2026-12-14-packs-v0/pack-api.md, section 7.3).
// Builds the Worker (./build.sh), starts it with fresh state under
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
// - a version one of whose modules imports a file outside its pack is
//   refused `invalid_pack`, `import_outside` at that module and line;
// - the Pack API reference's example clax (crates/clax-pack/fixtures/board,
//   three modules) is published;
// - with its site open to the world, the site describes the board pack
//   (`/_clax/api/packs/board?version=<n>`): its operations, its modules
//   and where each is in its module, and the module's address; the
//   module is served as JavaScript at that address, holding every module
//   of the pack, and at no other; a name that is no pack is 404.
//
// Prints one line per check and a JSON summary; exits non-zero on the
// first failure. `node test-packs.mjs --no-build` skips the build.

import { mkdirSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { HERE, STATE, build, freePort, pruneRuns, start, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "packs-test");
const TOKEN = "packs-test-token-" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
const SECRET = "packs setup secret " + Math.random().toString(36).slice(2);
const FIXTURE = join(HERE, "../clax-pack/fixtures/board");
const LIB = "packs/board/lib.js";
const DOCS = "packs/board/docs.js";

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
      else out[relative(dir, p).split("\\").join("/")] = { content: readFileSync(p, "utf8"), encoding: "utf8" };
    }
  };
  walk(dir);
  return out;
}

/** The fixture clax with an index.html titled `title`. */
function clax(title) {
  const files = filesOf(FIXTURE);
  files["index.html"] = { content: `<title>${title}</title><h1>${title}</h1>`, encoding: "utf8" };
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
    const made = await agent("POST", "/api/artifacts", { contract: "clax@1.1", title: "Board", files: page });
    check(made.status === 201, "Sam's agent makes a page", made.body);
    const aid = made.body.artifact.id;
    const current = async () => (await agent("GET", `/api/artifacts/${aid}`)).body.artifact.current_version;

    // A lib.js nested deeper than the checker module's stack is refused,
    // its parse run apart from the instance (clax-checker), and the
    // instance answers the next publish.
    const deepFiles = clax("Deep board");
    deepFiles[LIB] = { content: deepFiles[LIB].content + `\nconst deep = ${"(".repeat(5000)}1${")".repeat(5000)};\n`, encoding: "utf8" };
    const deep = await agent("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: deepFiles });
    const tooDeep = deep.body?.error?.refusals?.[0];
    check(
      deep.status === 400 && deep.body.error.code === "invalid_pack" && tooDeep?.code === "too_large" && tooDeep.file === LIB,
      "a version whose lib.js nests too deep to parse is refused too_large at lib.js",
      deep.body,
    );
    check((await current()) === 1, "nothing was published", deep.body);

    // A module that imports a file outside its pack is refused at that
    // module and line.
    const outside = clax("Outside board");
    outside[DOCS] = { content: outside[DOCS].content.replace("// The board's documents as its operations read them.\n", "// The board's documents as its operations read them.\nimport { other } from \"../notes/other.js\";\n"), encoding: "utf8" };
    const left = await agent("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: outside });
    const leaves = left.body?.error?.refusals?.[0];
    check(
      left.status === 400 && left.body.error.code === "invalid_pack" && leaves?.code === "import_outside" && leaves.file === DOCS && leaves.place === "line 2",
      "a version whose module imports from outside its pack is refused import_outside at that module's line",
      left.body,
    );

    // The example clax is published.
    const published = await agent("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: clax("Board") });
    check(published.status === 201 && (await current()) === 2, "the example clax, a pack of three modules, is published as version 2", published.body);

    // Its site, open to the world, describes the pack and serves its
    // module.
    // Sam's browser opens it: the page is his, so the instance's token
    // does not see it.
    const opened = await sam("PATCH", `/api/artifacts/${aid}`, { site_access: "world" });
    check(opened.status === 200, "the page's site is opened to the world", opened.body);
    const site = `http://${aid}.localhost:${port}`;
    const described = await call(site, "GET", "/_clax/api/packs/board?version=2");
    const d = described.body;
    check(
      described.status === 200 && d?.name === "board" && JSON.stringify([...(d.library ?? [])].sort()) === JSON.stringify(["cards", "columns.list", "move"]),
      "the site describes the board pack and its operations",
      described.body,
    );
    const paths = (d.modules ?? []).map((m) => m.path);
    check(
      JSON.stringify(paths) === JSON.stringify(["lib.js", "docs.js", "rules/wip.js"]) && d.modules[0].line === 1 && d.modules.every((m) => m.line >= 1 && m.lines >= 1),
      "it says where each of the pack's modules is in its module, lib.js first",
      d.modules,
    );
    check(typeof d.module === "string" && /^packs\/board\/lib\.mjs\?version=2&sha256=[0-9a-f]{64}$/.test(d.module), "it names the module's address by its text's hash", d.module);
    const module = await call(site, "GET", `/_clax/api/${d.module}`);
    check(
      module.status === 200 && (module.headers.get("content-type") ?? "").startsWith("text/javascript") && module.text.startsWith("export default async function (clax) { ") && module.text.includes("async function __claxModule2()"),
      "the module is served as JavaScript, holding every module of the pack",
      { status: module.status, head: module.text.slice(0, 200) },
    );
    const wrong = await call(site, "GET", `/_clax/api/${d.module.replace(/sha256=[0-9a-f]/, (m) => (m.endsWith("0") ? m.slice(0, -1) + "1" : m.slice(0, -1) + "0"))}`);
    check(wrong.status === 404, "no module is served at an address naming another text", wrong.status);
    const none = await call(site, "GET", "/_clax/api/packs/notes?version=2");
    check(none.status === 404, "a name that is no pack is 404", none.status);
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
