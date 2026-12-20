// The upgrade rehearsal: an older Worker's hosted state, served by this
// checkout's Worker, as a deploy over an existing instance does. Nobody
// should notice: people stay signed in, every clax's site and data answer
// as before, and nothing errors while the new Worker carries data over.
//
// 1. The old Worker (CLAX_UPGRADE_OLD, a directory upgrade-base.sh made:
//    worker/, web-dist/, its own wrangler.jsonc) runs under `wrangler dev
//    --local` on fresh state, hosted (HOSTED=1, `http://localhost:<port>`
//    its public origin, `localhost` its site domain), and state is made
//    through its public HTTP API (seed): the owner set up, Sam and Lee
//    invited and signed in, a guest (Mia) named on a page shared by link,
//    an agent token of Sam's on /mcp, artifacts of the owner's, Sam's and
//    Lee's with two versions each, an asset, shares, a link, a site open to
//    the world, db documents written from a site, a room, threads with
//    comments from people and from the agent (one resolved, one sent to
//    the agent and waiting in Sam's inbox), a tag and a deleted artifact.
//    A fixed list of requests (replay), each with its actor's own
//    credentials, is recorded: status, the headers that matter, the body.
// 2. The old Worker stops. As a control, it starts again on a copy of its
//    state and the list is replayed: what main itself answers differently
//    after any restart (an ETag, a once-per-session notice). Then this
//    checkout's Worker (CLAX_WORKER_BUNDLE, else target/clax-worker/build),
//    which serves each artifact's site from its own object (src/clax.rs),
//    starts on a copy of the state with the same port, the same cookies
//    and tokens and no new sign-in, replays the list at once (before the
//    instance's alarm has had a chance to finish a pass), then waits until
//    its pass over every artifact reports complete (`GET /_worker/requests`,
//    `site_copies.complete_at`) and replays it again. Then it checks that writes
//    still work: a comment, a version, a document written from a site,
//    documents written before the upgrade read and written after it (a
//    write pinned to a pre-upgrade version taken once), every clax's
//    documents in its own object once the pass over them completes (a
//    Logbook's, which nothing read after the upgrade, among them), and a
//    sign-out that refuses the browser's next request; every clax's threads
//    are held by its own shell object once its passes ran. Last, this
//    checkout's Worker starts once more on a copy of the old state, and a
//    comment is sent at once with the move of its clax's threads: it is
//    kept once, and the threads are the shell object's. A site cookie from
//    before passes holds no pass: each site write is made with the cookie
//    the holder's browser gets by loading the site with its old one (sent
//    to sign in, and back with a pass).
// 3. Every answer is compared with the old Worker's after normalisation
//    (times, tokens, codes; normalise below), and every difference is
//    listed: the request, the actor, the old answer and the new one. A
//    5xx, or a 401, 403 or 404 where the old Worker answered otherwise, is
//    marked as such. A difference whose new answer is the control's is
//    main's own behaviour across a restart: it is kept in the report,
//    marked `restart`, and not counted. A difference the branch intends
//    goes in ALLOWED, each entry naming where it is documented; nothing
//    else is waived.
//
// Prints the differences and a JSON summary, and writes the whole report
// (upgrade-report.json) to the test's undeclared outputs, else the run
// directory. Exits non-zero when a difference is not ALLOWED or a write
// fails. Run (docs: crates/clax-worker/README.md, "Upgrade rehearsal"):
//
//   old="$(crates/clax-worker/upgrade-base.sh)"   # main's merge base
//   bazelisk test //crates/clax-worker:e2e_upgrade --test_env=CLAX_UPGRADE_OLD="$old"
//
// or natively `CLAX_UPGRADE_OLD="$old" node e2e-upgrade.mjs --no-build`.

import { cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { join, resolve } from "node:path";
import { BUILD, HERE, STATE, baseConfig, build, freePort, pruneRuns, start, until } from "./harness.mjs";

const ROOT = join(STATE, "e2e-upgrade");
const TOKEN = "upgrade-owner-token-" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
const SECRET = "upgrade setup secret " + Math.random().toString(36).slice(2);
const OLD = process.env.CLAX_UPGRADE_OLD ? resolve(process.env.CLAX_UPGRADE_OLD) : "";
/** The one way this checkout's Worker serves the old state. */
const MODES = ["per_clax"];

/** Differences the branch intends, each documented where `where` says.
 * An entry matches a difference by its mode (or "*"), its request key (a
 * RegExp over `<actor> <method> <path>`), its part when it names one (of
 * a request with several answers: a string, or a RegExp) and its field
 * ("status", "header:<name>" or "body"; or a list of them). Two optional
 * conditions narrow it further, each given the two whole normalised
 * answers: `as(r)`, a view of an answer, allows the difference only when
 * the old and new answers' views are equal (and marks it `restart` when
 * they are not and the control's view equals the new one's); `when(old,
 * new)` allows it only when it holds. */
const ALLOWED = [
  // { mode: "*", key: /^anonymous GET example\b/, field: "header:x-example", why: "…", where: "docs/contract.md:123" },
  {
    mode: "*",
    key: /frame handshake$/,
    part: "code",
    field: "body",
    when: (x, y) => typeof x?.body?.src === "string" && same(y?.body, { code: "<code>" }),
    why: "the shell's code is asked at POST /api/artifacts/<ID>/pass, which answers {code}, where /site-code answered {src}",
    where: "docs/contract.md, the frame's handshake (`POST /api/artifacts/<id>/pass`)",
  },
  {
    mode: "*",
    key: /^\S+ GET \/(a\/[0-9a-z]{12})?$|site\(.*\) (\/|\/_clax\/v\/2\/)$|frame handshake$/,
    part: /^(|v\/2 with its cookie)$/,
    field: ["body", "header:etag"],
    as: buildFiles,
    why: "the shell's and the page runtime's own files are this build's: the shell asks for a pass and runs the background hand-off, and the bridge's room socket connects again after a 4401 `reproof`; the pages name those files (`/_clax/shell/<name>-<hash>.js`, `/_clax/bridge.js?v=<hash>`), and are otherwise the same",
    where: "the access design of 2026-12-17, \"Handing a browser its pass\" and rules 10 and 11; docs/contract.md, a site's access (\"While the page stays, the shell makes the frame's pass again\")",
  },
  {
    mode: "*",
    key: /site\(/,
    field: "body",
    as: (r) => (r?.status === 401 ? JSON.stringify(r.body).replace("needs a site session: open it from Clax", "needs a pass: open it from Clax") : r),
    why: "a site's 401 `site_session_required` names what the site needs, which is now a pass; its code is the same",
    where: "the access design of 2026-12-17, \"Credentials\" (Pass) and rule 2; docs/contract.md, a site's access (\"the site cookie … holding a pass\")",
  },
  {
    mode: "*",
    key: /site\(.*\) \/ \[old site cookie\]$/,
    field: "status",
    when: (x, y) => x?.status === 200 && y?.status === 302 && /^http:\/\/localhost:\d+\/site-signin\?host=[0-9a-z]{12}\.localhost%3A\d+&next=%2F&state=/.test(y.headers?.location ?? ""),
    why: "a site cookie from before passes holds no pass, so a page load with it is sent to sign in by way of the instance's origin, which hands the browser a pass (the sign-in redirect is checked to land in writes)",
    where: "the access design of 2026-12-17, rules 2 and 11; docs/contract.md, a site's access (\"Without one, a navigation … is sent (302) to the main origin's /site-signin\")",
  },
  {
    mode: "*",
    key: /\[old site cookie\]$|site\(Ledger\) a draft's file$/,
    part: /^(|list|list after|upload|owner's site cookie|sam's site cookie|the owner's site cookie and token)$/,
    field: ["status", "body"],
    when: (x, y) => y?.status === 401 && y.body?.error?.code === "site_session_required",
    why: "a site cookie from before passes holds no pass, and a site not open to the world serves no request without one: anything but a page load is refused 401 `site_session_required` (a token beside it was not read on a site before either)",
    where: "the access design of 2026-12-17, rule 2 and \"Callers and routes outside the rules\" (Tokens); docs/contract.md, a site's access (\"anything else answers 401 site_session_required\")",
  },
  {
    mode: "*",
    key: /asset upload, list and delete \[old site cookie\]$/,
    part: "delete",
    field: "body",
    when: (x, y) => y === null || y === undefined,
    why: "no asset is deleted where none was uploaded: the upload with a site cookie from before passes is refused (above)",
    where: "the access design of 2026-12-17, rule 2; docs/contract.md, a site's access",
  },
  {
    mode: "*",
    key: /site\(Tide board\) \/_clax\/api\/room \[old site cookie\]$/,
    part: "probe",
    field: "body",
    when: (x, y) => y?.welcomed === false && y?.acked === false,
    why: "a site cookie from before passes holds no pass, and a socket whose pass is refused is not served; the page's room script connects again with the pass its shell's hand-off gives it",
    where: "the access design of 2026-12-17, rules 2 and 10; docs/contract.md, a site's access (\"its room socket's next connection carry a pass\")",
  },
];

/** An answer with the build's own files named without their content hash
 * (`<name>-<hash>.js` of the shell, the bridge's `?v=<hash>`) and no
 * entity tag, which hashes the body. */
function buildFiles(r) {
  if (!r || r.status === undefined) return r;
  const body = JSON.stringify(r.body)
    .replace(/(\/_clax\/shell\/|\\?")([A-Za-z0-9_.]+(?:-[A-Za-z0-9_.]+)*?)-[A-Za-z0-9_-]{8}\.(js|css|json)\b/g, "$1$2.$3")
    .replace(/\/_clax\/bridge\.js\?v=[0-9a-f]+/g, "/_clax/bridge.js");
  const { etag: _etag, ...headers } = r.headers ?? {};
  return { status: r.status, headers, body };
}

/** The response headers compared. Left out: `date`, `content-length` (the
 * body is compared), `x-clax-served-by` and `x-clax-object` (the test
 * mode's own, which only the new Worker sends, src/instance.rs
 * Host::fetch), `mcp-session-id` (a new session's, compared as present or
 * not), and transport headers wrangler adds. */
const HEADERS = [
  "content-type",
  "cache-control",
  "location",
  "set-cookie",
  "content-security-policy",
  "referrer-policy",
  "x-frame-options",
  "x-content-type-options",
  "vary",
  "etag",
  "retry-after",
  "www-authenticate",
  "access-control-allow-origin",
  "cross-origin-resource-policy",
  "strict-transport-security",
];

/** One request to wrangler on `port`, with exactly `headers` (`Host`
 * included): its status, headers, and the body's text and JSON. */
function send(port, method, path, headers, body) {
  return new Promise((ok, fail) => {
    const req = request({ host: "127.0.0.1", port, method, path, headers, setHost: false }, (res) => {
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8");
        let json = null;
        try {
          json = text ? JSON.parse(text) : null;
        } catch {
          // not JSON
        }
        ok({ status: res.statusCode, headers: res.headers, text, json });
      });
      res.on("error", fail);
    });
    req.on("error", fail);
    if (body !== undefined) req.write(body);
    req.end();
  });
}

/** The value of cookie `name` a response sets, or "". */
function setCookie(res, name) {
  for (const c of res.headers["set-cookie"] ?? []) {
    const [pair] = c.split(";");
    const at = pair.indexOf("=");
    if (pair.slice(0, at) === name) return pair.slice(at + 1);
  }
  return "";
}

/** A multipart body of `fields` ({name: string} or {name: {filename, type, content}}). */
function multipart(fields) {
  const boundary = "upgrade-" + Math.random().toString(36).slice(2);
  const parts = [];
  for (const [name, v] of Object.entries(fields)) {
    if (typeof v === "string") {
      parts.push(`--${boundary}\r\nContent-Disposition: form-data; name="${name}"\r\n\r\n${v}\r\n`);
    } else {
      parts.push(`--${boundary}\r\nContent-Disposition: form-data; name="${name}"; filename="${v.filename}"\r\nContent-Type: ${v.type}\r\n\r\n${v.content}\r\n`);
    }
  }
  parts.push(`--${boundary}--\r\n`);
  return { type: `multipart/form-data; boundary=${boundary}`, body: Buffer.from(parts.join("")) };
}

const ANCHOR = JSON.stringify({ kind: "element", selector: "main", quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" });

/** A wrangler.json for a Worker at `worker` (its bundle directory) with
 * `base` (a wrangler.jsonc) as its config, `web` its web UI, and `vars`. */
function configFor(dir, name, { base, worker, web }, vars) {
  const text = readFileSync(base, "utf8")
    .split("\n")
    .filter((l) => !/^\s*\/\//.test(l))
    .join("\n");
  const config = JSON.parse(text);
  delete config.$schema;
  delete config.build;
  config.main = join(worker, "index.js");
  if (config.assets) config.assets.directory = web;
  config.vars = { ...config.vars, ...vars };
  const path = join(dir, name);
  writeFileSync(path, JSON.stringify(config, null, 2));
  return path;
}

/** The world as the seed made it: who each actor is and what they hold. */
class World {
  constructor(port) {
    this.port = port;
    this.host = `localhost:${port}`;
    this.origin = `http://${this.host}`;
    /** Each actor's credentials: `cookie` (clax_session), `bearer`. */
    this.actors = {};
    /** Each artifact's ID by its name in the seed. */
    this.ids = {};
    /** Site cookies (clax_site) the old Worker gave: `${actor} ${artifact}`. */
    this.siteCookies = {};
    this.threads = {};
    this.mcpSession = "";
    this.agentHandle = "";
    this.assetId = "";
  }
  siteHost(aid) {
    return `${aid}.localhost:${this.port}`;
  }
  siteOrigin(aid) {
    return `http://${this.siteHost(aid)}`;
  }
  /** Headers of `actor`'s request on the app host: their cookie, as the
   * shell sends it (same origin), or their bearer token. */
  appHeaders(actor, extra = {}) {
    const a = this.actors[actor] ?? {};
    const h = { host: this.host, ...extra };
    if (a.cookie) Object.assign(h, { cookie: `clax_session=${a.cookie}`, origin: this.origin, "sec-fetch-site": "same-origin" });
    if (a.bearer) h.authorization = `Bearer ${a.bearer}`;
    return h;
  }
  app(actor, method, path, body, extra = {}) {
    const json = body !== undefined && !(body instanceof Buffer);
    const headers = this.appHeaders(actor, json ? { "content-type": "application/json", ...extra } : extra);
    return send(this.port, method, path, headers, json ? JSON.stringify(body) : body);
  }
  site(aid, method, path, cookie, body, extra = {}) {
    const headers = { host: this.siteHost(aid), ...extra };
    if (cookie) headers.cookie = `clax_site=${cookie}`;
    if (method !== "GET" && method !== "HEAD") headers.origin = this.siteOrigin(aid);
    return send(this.port, method, path, headers, body);
  }
  /** The frame handshake for `actor` on `aid`'s site: the three requests'
   * answers, and the site cookie it ends with ("" when it did not). The
   * shell asks its code at `POST /api/artifacts/<ID>/pass` (`{code}`); a
   * Worker before passes is asked at its `/site-code` (`{src}`), as its
   * own shell did. Which Worker it is shows in its start page: one with
   * passes hands out the hash of the secret its state cookie holds, one
   * before hands out the secret itself. (Not by `/pass` answering 404: a
   * Worker before answers a guest's request on a route it lacks 401.) */
  async handshake(actor, aid) {
    const started = await send(this.port, "GET", "/_clax/session/start?next=%2F", { host: this.siteHost(aid) });
    const secret = setCookie(started, "clax_site_state");
    const state = /"state":"([A-Za-z0-9_-]+)"/.exec(started.text ?? "")?.[1] ?? secret;
    const passes = state !== secret;
    let minted;
    let path = null;
    if (passes) {
      minted = await this.app(actor, "POST", `/api/artifacts/${aid}/pass`, { state });
      if (typeof minted.json?.code === "string") path = `/_clax/session?${new URLSearchParams({ code: minted.json.code, state, next: "/" })}`;
    } else {
      minted = await this.app(actor, "POST", `/api/artifacts/${aid}/site-code`, { next: "/", partitioned: true, state });
      const src = minted.json?.src;
      if (typeof src === "string" && src.includes("/_clax/session")) path = src.slice(src.indexOf("/_clax/session"));
    }
    let redeemed = null;
    let cookie = "";
    if (path) {
      redeemed = await send(this.port, "GET", path, { host: this.siteHost(aid), "sec-fetch-dest": "iframe", cookie: `clax_site_state=${secret}` });
      cookie = setCookie(redeemed, "clax_site");
    }
    return { started, minted, redeemed, cookie };
  }
  /** A tab's page load of `aid`'s site with site cookie `cookie`, as a
   * browser makes it: when the site sends it to sign in (302 to the public
   * origin's `/site-signin`), the browser follows there with `actor`'s
   * session and back to the site's `/_clax/session` with the state
   * cookie the site set. The site cookie the browser ends with: the one
   * it had when the page was served, a new one when the redirects set
   * it, else "". */
  async pageLoad(actor, aid, cookie) {
    const nav = { accept: "text/html", "sec-fetch-mode": "navigate", "sec-fetch-dest": "document" };
    const page = await this.site(aid, "GET", "/", cookie, undefined, nav);
    const to = page.headers.location ?? "";
    if (page.status === 200) return cookie;
    if (page.status !== 302 || !to.startsWith(`${this.origin}/site-signin?`)) return "";
    const state = setCookie(page, "clax_site_state");
    const a = this.actors[actor] ?? {};
    const signin = await send(this.port, "GET", to.slice(this.origin.length), { host: this.host, ...nav, "sec-fetch-site": "same-site", ...(a.cookie ? { cookie: `clax_session=${a.cookie}` } : {}) });
    const back = signin.headers.location ?? "";
    if (signin.status !== 302 || !back.startsWith(`${this.siteOrigin(aid)}/_clax/session?`)) return "";
    const redeemed = await send(this.port, "GET", back.slice(this.siteOrigin(aid).length), { host: this.siteHost(aid), ...nav, "sec-fetch-site": "cross-site", cookie: `clax_site_state=${state}` });
    return setCookie(redeemed, "clax_site");
  }
  async mcp(token, method, params, session) {
    const headers = { host: this.host, "content-type": "application/json", accept: "application/json, text/event-stream", authorization: `Bearer ${token}` };
    if (session) headers["mcp-session-id"] = session;
    return send(this.port, "POST", "/mcp", headers, JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }));
  }
}

/** Fails the seed, naming the step and the answer. */
function need(ok, what, res) {
  if (!ok) throw new Error(`seed: ${what}: ${res ? `${res.status} ${String(res.text).slice(0, 400)}` : ""}`);
  console.log(`seed ${what}`);
}

/** The text of an MCP tool call's answer (a JSON-RPC body, or an event stream's data line). */
function mcpBody(res) {
  if (res.json) return res.json;
  const data = /^data: (.*)$/m.exec(res.text)?.[1];
  try {
    return data ? JSON.parse(data) : null;
  } catch {
    return null;
  }
}

async function tool(w, token, name, args, session) {
  const res = await w.mcp(token, "tools/call", { name, arguments: args }, session);
  const body = mcpBody(res);
  const text = (body?.result?.content ?? []).map((c) => c.text ?? "").join("");
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    // a message
  }
  return { res, body, text, json, error: Boolean(body?.error || body?.result?.isError) };
}

const PAGE = (title, n) => `<title>${title}</title><main><h2>${title}</h2><p>Version ${n}.</p></main>`;

/** Makes the state on the old Worker. */
async function seed(w) {
  w.actors.token = { bearer: TOKEN };
  w.actors.anonymous = {};
  const setup = await send(w.port, "POST", "/api/hosted/setup", { host: w.host, origin: w.origin, "sec-fetch-site": "same-origin", "content-type": "application/json" }, JSON.stringify({ secret: SECRET, name: "Ada" }));
  w.actors.owner = { cookie: setCookie(setup, "clax_session") };
  need(setup.status < 300 && w.actors.owner.cookie, "the owner sets up", setup);

  for (const name of ["Sam", "Lee"]) {
    const invite = await w.app("owner", "POST", "/api/people/invites", { name });
    const code = String(invite.json?.invite?.command ?? "").split("/").pop();
    need(invite.status === 201 && code, `the owner invites ${name}`, invite);
    const joined = await send(w.port, "POST", `/api/hosted/invites/${code}/accept`, { host: w.host, origin: w.origin, "sec-fetch-site": "same-origin", "content-type": "application/json" }, "{}");
    const cookie = setCookie(joined, "clax_session");
    need(joined.status === 200 && cookie, `${name} joins`, joined);
    const key = name.toLowerCase();
    w.actors[key] = { cookie };
    const me = await w.app(key, "GET", "/api/hosted/me");
    w.actors[key].pid = me.json?.person?.public_id;
    need(w.actors[key].pid, `${name} is signed in`, me);
  }

  // Sam's and Lee's agent tokens, and their MCP sessions: a person
  // publishes through an agent (POST /api/artifacts takes a bearer token).
  for (const [person, actor, label] of [["sam", "agent", "rehearsal"], ["lee", "lee-agent", "lee-rehearsal"]]) {
    const minted = await w.app(person, "POST", "/api/hosted/agent-tokens", { label: `${person}-laptop` });
    const token = minted.json?.token;
    need(minted.status === 201 && token, `${person} mints an agent token`, minted);
    const init = await w.mcp(token, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: label, version: "1" } });
    const session = init.headers["mcp-session-id"] ?? "";
    need(init.status === 200 && session, `${person}'s agent initializes /mcp`, init);
    w.actors[actor] = { bearer: token, mcp: session };
  }
  const agentToken = w.actors.agent.bearer;
  w.mcpSession = w.actors.agent.mcp;
  const agentPublish = async (actor, name, n) => {
    const a = w.actors[actor];
    const args = n === 1 ? { contract: "clax@1.0", html: PAGE(name, 1) } : { id: w.ids[name], if_version: n - 1, html: PAGE(name, n) };
    const pub = await tool(w, a.bearer, "publish", args, a.mcp);
    const aid = pub.json?.id ?? pub.json?.artifact?.id ?? /\b([0-9a-z]{12})\b/.exec(pub.text)?.[1];
    need(!pub.error && aid, `${actor} publishes ${name}'s version ${n}`, { status: pub.res.status, text: pub.text || pub.res.text });
    if (n === 1) w.ids[name] = aid;
  };

  const publish = async (actor, name, extra = {}) => {
    const r = await w.app(actor, "POST", "/api/artifacts", { contract: "clax@1.0", title: name, files: { "index.html": { content: PAGE(name, 1), encoding: "utf8" } }, ...extra });
    need(r.status === 201 && r.json?.artifact?.id, `${actor} publishes ${name}`, r);
    w.ids[name] = r.json.artifact.id;
    return r.json.artifact.id;
  };
  const version = async (actor, name) => {
    const r = await w.app(actor, "POST", `/api/artifacts/${w.ids[name]}/versions`, { if_version: 1, files: { "index.html": { content: PAGE(name, 2), encoding: "utf8" } } });
    need(r.status < 300, `${actor} publishes ${name}'s version 2`, r);
  };

  // The owner's artifacts, each with two versions.
  await publish("token", "Tide tables");
  await publish("token", "Harbour log");
  await publish("token", "Open log");
  await publish("token", "Ledger", { capabilities: { db: {}, assets: {} } });
  await publish("token", "Tide board", { capabilities: { room: {} } });
  await publish("token", "Scratch");
  for (const n of ["Tide tables", "Harbour log", "Open log", "Ledger", "Tide board"]) await version("token", n);
  // Lee's and Sam's, by their agents on /mcp.
  await agentPublish("lee-agent", "Lee's sketch", 1);
  await agentPublish("lee-agent", "Lee's sketch", 2);
  await agentPublish("agent", "Sam's notes", 1);
  await agentPublish("agent", "Sam's notes", 2);

  // Shares, a link, a site open to the world.
  const share = async (name, person, access) => {
    const r = await w.app("owner", "PUT", `/api/hosted/artifacts/${w.ids[name]}/shares`, { person: w.actors[person].pid, access });
    need(r.status === 200 && r.json?.share?.id, `the owner shares ${name} with ${person} (${access})`, r);
  };
  await share("Tide tables", "sam", "viewer");
  await share("Harbour log", "sam", "editor");
  await share("Ledger", "sam", "editor");
  await share("Tide board", "sam", "viewer");
  const leeShare = await w.app("lee", "PUT", `/api/hosted/artifacts/${w.ids["Lee's sketch"]}/shares`, { person: w.actors.sam.pid, access: "commenter" });
  need(leeShare.status === 200, "Lee shares Lee's sketch with Sam, for comments", leeShare);
  const link = await w.app("owner", "PUT", `/api/hosted/artifacts/${w.ids["Tide tables"]}/link`, { access: "commenter" });
  need(link.status === 200, "the owner shares Tide tables by link, for comments", link);
  const world = await w.app("token", "PATCH", `/api/artifacts/${w.ids["Open log"]}`, { site_access: "world" });
  need(world.status === 200, "the owner opens Open log's site to the world", world);
  // A visitor of it, their cookie minted by the Worker the seed runs on.
  const visited = await w.site(w.ids["Open log"], "GET", "/_clax/api/whoami", null);
  w.visitor = { cookie: setCookie(visited, "clax_visitor"), id: visited.json?.id ?? "" };
  need(w.visitor.cookie && w.visitor.id, "a visitor of Open log holds a cookie", visited);

  // An asset, a tag, a deleted artifact.
  const file = multipart({ file: { filename: "tide.txt", type: "text/plain", content: "tide data" } });
  const up = await w.app("token", "POST", `/api/artifacts/${w.ids.Ledger}/assets`, file.body, { "content-type": file.type });
  w.assetId = up.json?.asset?.id ?? "";
  need(up.status === 201 && w.assetId, "the owner uploads an asset to the Ledger", up);
  const tag = await w.app("token", "POST", "/api/tags", { name: "draft", colour: "blue", description: "" });
  need(tag.status === 201, "the owner makes a tag", tag);
  const tagged = await w.app("token", "PATCH", `/api/artifacts/${w.ids["Tide tables"]}/tags`, { add: ["draft"], remove: [] });
  need(tagged.status === 200, "the owner tags Tide tables", tagged);
  const gone = await w.app("token", "DELETE", `/api/artifacts/${w.ids.Scratch}`);
  need(gone.status < 300, "the owner deletes Scratch", gone);

  // The guest: a name on the page shared by link, and a comment.
  const named = await send(w.port, "PUT", "/api/viewers/me", { host: w.host, origin: w.origin, "sec-fetch-site": "same-origin", "content-type": "application/json" }, JSON.stringify({ display_name: "Mia" }));
  w.actors.mia = { cookie: setCookie(named, "clax_session") };
  need(named.status === 200 && w.actors.mia.cookie, "Mia names herself, a guest", named);

  // Threads: people's comments, an agent's, one resolved, one sent to the agent.
  const thread = async (actor, name, text) => {
    const form = multipart({ anchor: ANCHOR, body: text, version: "2" });
    const r = await w.app(actor, "POST", `/api/artifacts/${w.ids[name]}/threads`, form.body, { "content-type": form.type });
    need(r.status === 201 && r.json?.thread?.id, `${actor} comments on ${name}`, r);
    return r.json.thread.id;
  };
  w.threads.tideOwner = await thread("owner", "Tide tables", "Add the moon phase.");
  w.threads.tideMia = await thread("mia", "Tide tables", "And the sunrise, please.");
  const reply = await w.app("sam", "POST", `/api/artifacts/${w.ids["Tide tables"]}/threads/${w.threads.tideOwner}/comments`, { body: "Seconded." });
  need(reply.status < 300, "Sam replies on Tide tables", reply);
  w.threads.harbourSam = await thread("sam", "Harbour log", "Log the neap tide too.");
  w.threads.harbourResolved = await thread("owner", "Harbour log", "Fix the heading.");
  const resolved = await w.app("owner", "POST", `/api/artifacts/${w.ids["Harbour log"]}/threads/${w.threads.harbourResolved}/resolve`);
  need(resolved.status < 300, "the owner resolves a thread", resolved);
  w.threads.harbourSent = await thread("owner", "Harbour log", "Log the spring tide.");
  w.threads.leeSam = await thread("sam", "Lee's sketch", "Nice lines.");

  const drafting = await w.app("token", "POST", "/api/sessions", { harness: "claude", cwd: "/rehearsal" });
  w.draftSession = drafting.json?.id ?? drafting.json?.session?.id ?? "";
  need(drafting.status < 300 && w.draftSession, "an agent session for drafts is registered", drafting);

  const watched = await tool(w, agentToken, "watch", { url_or_id: w.ids["Harbour log"] }, w.mcpSession);
  need(!watched.error, "Sam's agent watches the Harbour log", watched.res);
  const agentReply = await tool(w, agentToken, "comments_reply", { url_or_id: w.ids["Harbour log"], thread_id: w.threads.harbourSam, text: "Added the neap tide." }, w.mcpSession);
  need(!agentReply.error, "Sam's agent replies on Sam's thread", agentReply.res);
  const art = await w.app("token", "GET", `/api/artifacts/${w.ids["Harbour log"]}`);
  w.agentHandle = (art.json?.artifact?.participants?.agents ?? []).find((a) => a.name === "rehearsal")?.handle ?? "";
  need(w.agentHandle, "the Harbour log names Sam's agent", art);
  const sent = await w.app("owner", "POST", `/api/artifacts/${w.ids["Harbour log"]}/threads/${w.threads.harbourSent}/send`, { to: w.agentHandle });
  need(sent.status === 200, "the owner sends a thread to Sam's agent (Sam approves first)", sent);

  // Site sessions, through each holder's frame handshake, kept for the replay.
  for (const [actor, name] of [
    ["owner", "Ledger"],
    ["owner", "Tide tables"],
    ["owner", "Tide board"],
    ["sam", "Ledger"],
    ["sam", "Harbour log"],
    ["sam", "Tide board"],
    ["sam", "Lee's sketch"],
    ["lee", "Lee's sketch"],
    ["mia", "Tide tables"],
  ]) {
    const hs = await w.handshake(actor, w.ids[name]);
    need(hs.cookie, `${actor}'s frame handshake on ${name}`, hs.redeemed ?? hs.minted);
    w.siteCookies[`${actor} ${name}`] = hs.cookie;
  }

  // db documents, written from the Ledger's site by the owner and by Sam.
  for (const [actor, path, data] of [
    ["owner", "notes/n1", { t: "Ship" }],
    ["owner", "notes/n2", { t: "Moor" }],
    ["sam", "notes/n3", { t: "Sail" }],
  ]) {
    const r = await w.site(w.ids.Ledger, "PUT", `/_clax/api/docs/${path}`, w.siteCookies[`${actor} Ledger`], JSON.stringify({ data }), { "content-type": "application/json" });
    need(r.status === 200, `${actor}'s page writes ${path} on the Ledger's site`, r);
  }
  // A Logbook whose documents nothing reads after the upgrade until the
  // new Worker's pass has moved them.
  const logbook = await publish("token", "Logbook", { capabilities: { db: {} } });
  for (const [path, t] of [
    ["log/l1", "Dawn watch"],
    ["log/l2", "Dusk watch"],
  ]) {
    const r = await w.app("token", "PUT", `/api/artifacts/${logbook}/docs/${path}`, { data: { t } });
    need(r.status === 200, `the owner writes ${path} in the Logbook through the API`, r);
  }

  // The room: Sam's page joins one on the board's site.
  const room = await roomProbe(w, w.ids["Tide board"], w.siteCookies["sam Tide board"]);
  need(room.welcomed && room.acked, "Sam's page joins a room on the Tide board's site", { status: 0, text: JSON.stringify(room) });
}

/** Opens a room socket on `aid`'s site with site cookie `cookie`, joins a
 * room and closes: `{welcomed, acked, closed}`, or `{error}`. */
async function roomProbe(w, aid, cookie) {
  const out = { welcomed: false, acked: false, closed: null, error: null };
  let ws;
  try {
    ws = new WebSocket(`ws://${w.siteHost(aid)}/_clax/api/room?peer=0000000000000sam`, { headers: { cookie: `clax_site=${cookie}`, origin: w.siteOrigin(aid) } });
  } catch (e) {
    return { ...out, error: String(e.message ?? e) };
  }
  ws.onmessage = (e) => {
    let t = null;
    try {
      t = JSON.parse(String(e.data)).t;
    } catch {
      // not JSON
    }
    if (t === "welcome") {
      out.welcomed = true;
      ws.send(JSON.stringify({ t: "join", id: 1, room: "probe" }));
    }
    if (t === "ack") out.acked = true;
  };
  ws.onclose = (e) => (out.closed = { code: e.code, reason: e.reason });
  ws.onerror = (e) => (out.error = String(e.message ?? e.type));
  try {
    await until("a room socket's welcome and ack, or its close", () => out.acked || out.closed || out.error);
  } catch (e) {
    out.error = String(e.message ?? e);
  }
  ws.close();
  return { welcomed: out.welcomed, acked: out.acked, closed: out.closed && !out.acked ? out.closed : null, error: out.error };
}

/** The fixed list of requests, each `{key, actor, run: (w) => answer}`.
 * Every request carries only credentials the seed made on the old
 * Worker (a frame handshake mints a site session with them, as a browser
 * reopening the page would). */
function requests(w) {
  const list = [];
  const add = (actor, method, path, run) => list.push({ key: `${actor} ${method} ${path}`, actor, run });
  const people = ["owner", "sam", "lee", "mia"];
  // First in every replay, so each request after it sees the same agent
  // working on the Ledger: a draft (in the instance's memory alone, gone
  // at a restart), discarded at the end of its round below.
  add("token", "PUT", `/api/sessions/<drafting>/drafts/${w.ids.Ledger}`, async () => {
    const drafted = await w.app("token", "PUT", `/api/sessions/${w.draftSession}/drafts/${w.ids.Ledger}`, { files: { "index.html": { content: "<h1>Ledger, drafted</h1>", encoding: "utf8" } } });
    const token = drafted.json?.draft?.token ?? "";
    return { multi: swapped({ draft: drafted }, [[token, "<draft-token>"]]) };
  });
  const readers = ["token", "owner", "sam", "lee", "mia", "agent", "lee-agent", "anonymous"];
  const names = Object.keys(w.ids);

  for (const actor of [...people, "anonymous"]) {
    add(actor, "GET", "/", () => w.app(actor, "GET", "/", undefined, { accept: "text/html" }));
    add(actor, "GET", `/a/${w.ids["Tide tables"]}`, () => w.app(actor, "GET", `/a/${w.ids["Tide tables"]}`, undefined, { accept: "text/html" }));
    add(actor, "GET", "/api/hosted/me", () => w.app(actor, "GET", "/api/hosted/me"));
    add(actor, "GET", "/api/viewers/me", () => w.app(actor, "GET", "/api/viewers/me"));
  }
  add("owner", "GET", "/api/token", () => w.app("owner", "GET", "/api/token"));
  for (const actor of readers) {
    add(actor, "GET", "/api/artifacts", () => w.app(actor, "GET", "/api/artifacts"));
    add(actor, "GET", "/api/inbox", () => w.app(actor, "GET", "/api/inbox"));
    for (const name of names) {
      const aid = w.ids[name];
      add(actor, "GET", `/api/artifacts/${aid}`, () => w.app(actor, "GET", `/api/artifacts/${aid}`));
      add(actor, "GET", `/api/artifacts/${aid}/threads`, () => w.app(actor, "GET", `/api/artifacts/${aid}/threads?include_resolved=true`));
      add(actor, "GET", `/api/artifacts/${aid}/presence`, () => w.app(actor, "GET", `/api/artifacts/${aid}/presence`));
    }
  }
  add("token", "GET", "/api/tags", () => w.app("token", "GET", "/api/tags"));
  add("token", "GET", `/api/artifacts/${w.ids.Ledger}/assets`, () => w.app("token", "GET", `/api/artifacts/${w.ids.Ledger}/assets`));
  add("token", "GET", `/api/artifacts/${w.ids.Ledger}/docs?collection=notes`, () => w.app("token", "GET", `/api/artifacts/${w.ids.Ledger}/docs?collection=notes`));

  // Each site: the old site cookies, as they are.
  for (const [k, cookie] of Object.entries(w.siteCookies)) {
    const [actor, ...rest] = k.split(" ");
    const name = rest.join(" ");
    const aid = w.ids[name];
    for (const path of ["/", "/_clax/v/1/", "/_clax/v/2/", "/_clax/api/artifact", "/_clax/api/whoami"]) {
      add(actor, "GET", `site(${name}) ${path} [old site cookie]`, () => w.site(aid, "GET", path, cookie, undefined, path === "/" ? { accept: "text/html" } : {}));
    }
    if (name === "Ledger") {
      add(actor, "GET", `site(${name}) /_clax/api/docs?collection=notes [old site cookie]`, () => w.site(aid, "GET", "/_clax/api/docs?collection=notes", cookie));
      add(actor, "GET", `site(${name}) /_clax/api/docs/notes/n1 [old site cookie]`, () => w.site(aid, "GET", "/_clax/api/docs/notes/n1", cookie));
      add(actor, "GET", `site(${name}) /_clax/api/assets [old site cookie]`, () => w.site(aid, "GET", "/_clax/api/assets", cookie));
      add(actor, "GET", `site(${name}) /_clax/blob/<asset> [old site cookie]`, () => w.site(aid, "GET", `/_clax/blob/${w.assetId}`, cookie));
    }
    // The frame handshake again, from the same shell session: its three
    // answers, and the page with the site cookie it ends with.
    add(actor, "GET", `site(${name}) frame handshake`, async () => {
      const hs = await w.handshake(actor, aid);
      const page = hs.cookie ? await w.site(aid, "GET", "/_clax/v/2/", hs.cookie) : null;
      const whoami = hs.cookie ? await w.site(aid, "GET", "/_clax/api/whoami", hs.cookie) : null;
      return { multi: { start: hs.started, code: hs.minted, redeem: hs.redeemed, "v/2 with its cookie": page, "whoami with its cookie": whoami } };
    });
  }
  // The site open to the world, and every site signed out.
  for (const name of names) {
    const aid = w.ids[name];
    add("anonymous", "GET", `site(${name}) /`, () => w.site(aid, "GET", "/", null, undefined, { accept: "text/html" }));
    add("anonymous", "GET", `site(${name}) /_clax/v/2/`, () => w.site(aid, "GET", "/_clax/v/2/", null));
  }
  add("anonymous", "GET", `site(Open log) /_clax/api/artifact`, () => w.site(w.ids["Open log"], "GET", "/_clax/api/artifact", null));
  add("anonymous", "GET", `site(Open log) /_clax/api/whoami`, () => w.site(w.ids["Open log"], "GET", "/_clax/api/whoami", null));
  // The seed's visitor, by the cookie the older Worker minted: the same
  // visitor, their cookie kept.
  add("anonymous", "GET", `site(Open log) /_clax/api/whoami [old visitor cookie]`, async () => {
    const r = await w.site(w.ids["Open log"], "GET", "/_clax/api/whoami", null, undefined, { cookie: `clax_visitor=${w.visitor.cookie}` });
    return { status: r.status, kind: r.json?.kind ?? null, "the seed's visitor": r.json?.id === w.visitor.id, "a cookie set": Boolean(setCookie(r, "clax_visitor")) };
  });

  // The site requests a clax's object hands the instance, for each kind
  // of actor that may make them: an asset uploaded, listed and deleted by
  // a page (each round leaves the state as it found it), and a draft's
  // file, by site cookie alone and beside the owner's token.
  const ledger = w.ids.Ledger;
  for (const actor of ["owner", "sam"]) {
    const cookie = w.siteCookies[`${actor} Ledger`];
    add(actor, "POST", "site(Ledger) asset upload, list and delete [old site cookie]", async () => {
      const file = multipart({ file: { filename: "round.txt", type: "text/plain", content: "round trip" } });
      const up = await w.site(ledger, "POST", "/_clax/api/assets", cookie, file.body, { "content-type": file.type });
      const id = up.json?.asset?.id ?? "";
      const listed = await w.site(ledger, "GET", "/_clax/api/assets", cookie);
      const del = id ? await w.site(ledger, "DELETE", `/_clax/api/assets/${id}`, cookie) : null;
      const after = await w.site(ledger, "GET", "/_clax/api/assets", cookie);
      return { multi: swapped({ upload: up, list: listed, delete: del, "list after": after }, [[id, "<asset>"]]) };
    });
  }
  add("owner", "GET", "site(Ledger) a draft's file", async () => {
    const drafts = await w.app("owner", "GET", `/api/artifacts/${ledger}/drafts`);
    const d = drafts.json?.drafts?.[0] ?? {};
    const path = `/_clax/draft/${d.agent}/${d.token}/`;
    const out = { drafts };
    for (const actor of ["owner", "sam"]) {
      out[`${actor}'s site cookie`] = await w.site(ledger, "GET", path, w.siteCookies[`${actor} Ledger`]);
    }
    out["the owner's site cookie and token"] = await w.site(ledger, "GET", path, w.siteCookies["owner Ledger"], undefined, { authorization: `Bearer ${w.actors.token.bearer}` });
    out.anonymous = await w.site(ledger, "GET", path, null);
    // The draft goes: the next replay's first request makes it anew.
    out.discard = await w.app("token", "DELETE", `/api/sessions/${w.draftSession}/drafts/${ledger}`);
    return { multi: swapped(out, [[d.token ?? "", "<draft-token>"], [d.agent ?? "", "<draft-agent>"]]) };
  });

  // The room, by Sam's old site cookie.
  add("sam", "GET", "site(Tide board) /_clax/api/room [old site cookie]", async () => ({ probe: await roomProbe(w, w.ids["Tide board"], w.siteCookies["sam Tide board"]) }));

  // The agent's read of its thread, through /api and through /mcp.
  const harbour = w.ids["Harbour log"];
  add("agent", "GET", `/api/artifacts/${harbour}/threads/${w.threads.harbourSam}`, () => w.app("agent", "GET", `/api/artifacts/${harbour}/threads/${w.threads.harbourSam}`));
  add("agent", "POST", "/mcp tools/call comments_read [old MCP session]", () => w.mcp(w.actors.agent.bearer, "tools/call", { name: "comments_read", arguments: { url_or_id: harbour, include_resolved: true } }, w.mcpSession));
  add("agent", "POST", "/mcp tools/call comments_read [a new MCP session]", async () => {
    const init = await w.mcp(w.actors.agent.bearer, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "rehearsal", version: "1" } });
    const sid = init.headers["mcp-session-id"];
    const read = await w.mcp(w.actors.agent.bearer, "tools/call", { name: "comments_read", arguments: { url_or_id: harbour, include_resolved: true } }, sid);
    return { multi: { initialize: init, comments_read: read } };
  });
  add("agent", "POST", "/mcp tools/call list [old MCP session]", () => w.mcp(w.actors.agent.bearer, "tools/call", { name: "list", arguments: {} }, w.mcpSession));
  return list;
}

// Normalisation: what a later request may answer differently with nothing
// changed: times, tokens, codes, nonces.
const ISO = /\b\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:?\d{2})?\b/g;
const TOKENS = /\b(cx[a-z]{1,2}_)[A-Za-z0-9_-]{8,}/g;
const TIME_KEY = /(^|_)(at|time|now|ts|expires|until|since|seen|age|alarm)$/i;
function normText(s) {
  return s
    .replace(ISO, "<time>")
    .replace(TOKENS, "$1<token>")
    .replace(/([?&](code|state|token|t)=)[^&"'\s<>]+/g, "$1<v>")
    .replace(/nonce-[A-Za-z0-9+/=_-]+/g, "nonce-<n>")
    .replace(/nonce="[^"]*"/g, 'nonce="<n>"')
    // The handshake's state, in the start page's message.
    .replace(/"state":"[A-Za-z0-9_-]{16,}"/g, '"state":"<v>"')
    // A visitor's ID, minted for a request that carries none.
    .replace(/\bv_[0-9a-f]{16,}\b/g, "v_<id>")
    // A working record's key, minted as the draft each replay makes starts it.
    .replace(/"key":"[0-9A-HJKMNP-TV-Z]{26}"/g, '"key":"<key>"');
}
function normJson(v, key = "") {
  if (Array.isArray(v)) return v.map((x) => normJson(x));
  if (v && typeof v === "object") {
    const out = {};
    for (const k of Object.keys(v).sort()) out[k] = normJson(v[k], k);
    return out;
  }
  if (TIME_KEY.test(key) && (typeof v === "number" || typeof v === "string")) return "<time>";
  if (key === "key" && typeof v === "string" && /^[0-9A-HJKMNP-TV-Z]{26}$/.test(v)) return "<key>";
  // A hand-off's single-use code (`POST /api/artifacts/<ID>/pass`), minted
  // anew by each request; an error's `code` is a short name.
  if (key === "code" && typeof v === "string" && /^[A-Za-z0-9_-]{32,}$/.test(v)) return "<code>";
  if (typeof v === "string") return normText(v);
  return v;
}
function normCookie(c) {
  const [pair, ...attrs] = c.split(";").map((s) => s.trim());
  const name = pair.slice(0, pair.indexOf("="));
  const value = pair.slice(pair.indexOf("=") + 1);
  return [`${name}=${value ? "<v>" : ""}`, ...attrs.map((a) => (/^expires=/i.test(a) ? "Expires=<time>" : a))].join("; ");
}
/** One response, normalised: `{status, headers, body}`. */
function normRes(r) {
  if (!r) return null;
  const headers = {};
  for (const h of HEADERS) {
    const v = r.headers[h];
    if (v === undefined) continue;
    if (h === "set-cookie") headers[h] = (Array.isArray(v) ? v : [v]).map(normCookie).sort();
    else headers[h] = normText(String(v));
  }
  if (r.headers["mcp-session-id"] !== undefined) headers["mcp-session-id"] = "<present>";
  // An entity tag over a body that holds a working record's minted key
  // (normalised below) is compared as present or not.
  if (headers.etag !== undefined && /"key":"[0-9A-HJKMNP-TV-Z]{26}"/.test(r.text)) headers.etag = "<present>";
  let body;
  const mcp = !r.json && /^data: /m.test(r.text) ? mcpBody(r) : null;
  if (r.json !== null && r.json !== undefined) body = normJson(r.json);
  else if (mcp) body = normJson(mcp);
  else body = normText(r.text);
  // A tool's answer is JSON inside a text: compare it parsed.
  if (body && typeof body === "object" && Array.isArray(body.result?.content)) {
    body.result.content = body.result.content.map((c) => {
      try {
        return { ...c, text: normJson(JSON.parse(c.text)) };
      } catch {
        return c;
      }
    });
  }
  return { status: r.status, headers, body };
}
/** `answers` with each of `pairs`' first strings (an ID a round made)
 * replaced by its second, in their bodies; the entity tag of a body that
 * held one is compared as present or not, since it hashes that ID. */
function swapped(answers, pairs) {
  const out = {};
  for (const [k, r] of Object.entries(answers)) {
    if (!r) {
      out[k] = r;
      continue;
    }
    let text = r.text;
    for (const [from, to] of pairs) if (from) text = text.split(from).join(to);
    const headers = text !== r.text && r.headers.etag !== undefined ? { ...r.headers, etag: "<present>" } : r.headers;
    let json = null;
    try {
      json = text ? JSON.parse(text) : null;
    } catch {
      // not JSON
    }
    out[k] = { ...r, headers, text, json };
  }
  return out;
}
/** An answer of `run`: one response, several (`multi`), or a probe's object. */
function normAnswer(a) {
  if (a?.multi) return Object.fromEntries(Object.entries(a.multi).map(([k, r]) => [k, normRes(r)]));
  if (a?.probe) return { probe: a.probe };
  return { "": normRes(a) };
}

async function replay(w, list) {
  const out = {};
  for (const r of list) {
    try {
      out[r.key] = normAnswer(await r.run(w));
    } catch (e) {
      out[r.key] = { error: String(e.message ?? e) };
    }
  }
  return out;
}

function same(a, b) {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** Every difference of `now` from `was` over the list's keys. A
 * difference is one per changed status (with both bodies), else one per
 * changed header and one for the body. `control` is the old Worker's own
 * answers after a restart on the same state: a difference whose new answer
 * is the control's is main's behaviour across any restart, not the
 * upgrade's, and is marked so (`restart`) rather than counted. */
function differences(mode, pass, list, was, now, control) {
  const found = [];
  for (const { key, actor } of list) {
    const a = was[key];
    const b = now[key];
    if (same(a, b)) continue;
    const parts = new Set([...Object.keys(a ?? {}), ...Object.keys(b ?? {})]);
    for (const part of parts) {
      const x = a?.[part];
      const y = b?.[part];
      if (same(x, y)) continue;
      const c = control?.[key]?.[part];
      const where = part ? `${key} :: ${part}` : key;
      const fields = [];
      if (x?.status === undefined || y?.status === undefined) fields.push("body");
      else if (x.status !== y.status) fields.push("status");
      else {
        for (const h of new Set([...Object.keys(x.headers ?? {}), ...Object.keys(y.headers ?? {})])) {
          if (!same(x.headers?.[h], y.headers?.[h])) fields.push(`header:${h}`);
        }
        if (!same(x.body, y.body)) fields.push("body");
      }
      for (const field of fields) {
        const marks = [];
        if (y?.status >= 500) marks.push("5xx");
        if ([401, 403, 404].includes(y?.status) && x?.status !== y?.status) marks.push(`new ${y.status}`);
        const pick = (r) => (r?.status === undefined ? r : field === "status" ? { status: r.status, body: r.body } : field === "body" ? r.body : r.headers?.[field.slice(7)]);
        const entries = ALLOWED.filter(
          (e) =>
            (e.mode === "*" || e.mode === mode) &&
            e.key.test(key) &&
            (e.part === undefined || (e.part instanceof RegExp ? e.part.test(part) : e.part === part)) &&
            [].concat(e.field).includes(field),
        );
        // Seen through an entry's view, a difference the view keeps that
        // the control's answer has too is main's across a restart.
        const restart = c !== undefined && (same(pick(c), pick(y)) || entries.some((e) => e.as && !same(e.as(x), e.as(y)) && same(e.as(c), e.as(y))));
        const allowed = entries.find((e) => (!e.as || same(e.as(x), e.as(y))) && (!e.when || e.when(x, y)));
        found.push({ mode, pass, request: where, actor, field, marks, old: pick(x), new: pick(y), restart, allowed: allowed ? `${allowed.why} (${allowed.where})` : null });
      }
    }
  }
  return found;
}

/** The new Worker's pass over every artifact: where it stands. */
async function siteCopies(w) {
  const r = await w.app("token", "GET", "/_worker/requests");
  return r.json?.site_copies ?? { status: r.status, text: r.text.slice(0, 200) };
}

/** The writes after the replays: each `{what, ok, detail}`. */
async function writes(w) {
  const out = [];
  const note = (what, ok, r) => out.push({ what, ok, detail: r ? { status: r.status, text: String(r.text).slice(0, 300) } : null });
  const tide = w.ids["Tide tables"];
  const c = await w.app("sam", "POST", `/api/artifacts/${tide}/threads/${w.threads.tideOwner}/comments`, { body: "Still here after the upgrade." });
  note("Sam comments on Tide tables from his browser", c.status < 300, c);
  const g = multipart({ anchor: ANCHOR, body: "A guest's comment after the upgrade.", version: "2" });
  const gc = await w.app("mia", "POST", `/api/artifacts/${tide}/threads`, g.body, { "content-type": g.type });
  note("Mia (a guest) comments on Tide tables", gc.status === 201, gc);
  const ac = await tool(w, w.actors.agent.bearer, "comments_reply", { url_or_id: w.ids["Harbour log"], thread_id: w.threads.harbourSam, text: "After the upgrade." }, w.mcpSession);
  note("Sam's agent replies through /mcp in its old session", !ac.error && ac.res.status === 200, ac.res);
  const v = await w.app("token", "POST", `/api/artifacts/${tide}/versions`, { if_version: 2, files: { "index.html": { content: PAGE("Tide tables", 3), encoding: "utf8" } } });
  note("the owner publishes Tide tables' version 3", v.status < 300, v);
  // Each holder's browser opens the site as it had it: a site cookie
  // from before passes is sent to sign in, and comes back with a pass
  // (`pageLoad`), as the shell's frame gets one by its handshake.
  const holder = async (actor, name) => {
    const cookie = await w.pageLoad(actor, w.ids[name], w.siteCookies[`${actor} ${name}`]);
    note(`${actor}'s browser loads ${name}'s site with its old site cookie and holds a site cookie after`, Boolean(cookie), null);
    return cookie;
  };
  const ownerTide = await holder("owner", "Tide tables");
  const v3 = await w.site(tide, "GET", "/_clax/v/3/", ownerTide);
  note("the owner's site cookie reads version 3 on the site", v3.status === 200 && v3.text.includes("Version 3."), v3);
  const ownerLedger = await holder("owner", "Ledger");
  const doc = await w.site(w.ids.Ledger, "PUT", "/_clax/api/docs/notes/n4", ownerLedger, JSON.stringify({ data: { t: "Dock" } }), { "content-type": "application/json" });
  note("the owner's page writes a document on the Ledger's site", doc.status === 200, doc);
  const back = await w.app("token", "GET", `/api/artifacts/${w.ids.Ledger}/docs/notes/n4`);
  note("the instance's API reads that document back", back.status === 200 && back.json?.doc?.data?.t === "Dock", back);
  const samLedger = await holder("sam", "Ledger");
  const samDoc = await w.site(w.ids.Ledger, "PUT", "/_clax/api/docs/notes/n5", samLedger, JSON.stringify({ data: { t: "Row" } }), { "content-type": "application/json" });
  note("Sam's page writes a document on the Ledger's site", samDoc.status === 200, samDoc);
  // Documents the old Worker kept, read and written after the upgrade:
  // their versions carried over, a write pinned to the old version taken
  // once and refused the second time, and nothing left where they were.
  const ledger = w.ids.Ledger;
  const n2 = await w.app("token", "GET", `/api/artifacts/${ledger}/docs/notes/n2`);
  note("the instance's API reads a document the old Worker kept", n2.status === 200 && n2.json?.doc?.data?.t === "Moor", n2);
  const was2 = n2.json?.doc?.version;
  const pinned = await w.app("token", "PUT", `/api/artifacts/${ledger}/docs/notes/n2`, { data: { t: "Moored" }, if_version: was2 });
  note("a write pinned to its pre-upgrade version lands", pinned.status === 200 && pinned.json?.doc?.version > was2, pinned);
  const stale = await w.app("token", "PUT", `/api/artifacts/${ledger}/docs/notes/n2`, { data: { t: "Adrift" }, if_version: was2 });
  note("a second write pinned to that version is refused", stale.status === 409, stale);
  const n3 = await w.site(ledger, "GET", "/_clax/api/docs/notes/n3", samLedger);
  note("Sam's page reads his pre-upgrade document on the Ledger's site", n3.status === 200 && n3.json?.doc?.data?.t === "Sail", n3);
  const where = async (aid, path) => (await w.app("token", "GET", `/_worker/app-data?artifact=${aid}&path=${path}`)).json;
  const kept = await where(ledger, "notes/n2");
  note(
    "the Ledger's documents are in its own object alone, its old documents object sealed and empty",
    kept?.moved === "moved" && kept?.object_doc?.data?.t === "Moored" && kept?.instance_docs === 0 && kept?.old_sealed === true && kept?.old_store === false,
    { status: 200, text: JSON.stringify(kept) },
  );
  const passed = await until("the new Worker's pass over every clax's documents completes", async () => {
    const p = await where(w.ids.Logbook, "log/l1");
    return p?.pass_done && p;
  });
  note(
    "the pass moved the Logbook's documents, which nothing had read since the upgrade",
    passed.moved === "moved" && passed.object_doc?.data?.t === "Dawn watch" && passed.old_store === false,
    { status: 200, text: JSON.stringify(passed) },
  );
  const l2 = await w.app("token", "GET", `/api/artifacts/${w.ids.Logbook}/docs/log/l2`);
  note("the instance's API reads the Logbook's moved document", l2.status === 200 && l2.json?.doc?.data?.t === "Dusk watch", l2);
  const miaTide = await holder("mia", "Tide tables");
  const miaWho = await w.site(tide, "GET", "/_clax/api/whoami", miaTide);
  note("Mia's (a guest's, by the link) site cookie reads Tide tables' site", miaWho.status === 200, miaWho);
  const samBoard = await holder("sam", "Tide board");
  const room = await roomProbe(w, w.ids["Tide board"], samBoard);
  note("Sam's page joins a room on the Tide board's site", room.welcomed && room.acked, { status: 0, text: JSON.stringify(room) });
  const samHarbour = await holder("sam", "Harbour log");
  const siteBefore = await w.site(w.ids["Harbour log"], "GET", "/_clax/api/whoami", samHarbour);
  note("Sam's site cookie reads the Harbour log's site before he signs out", siteBefore.status === 200, siteBefore);
  // Every clax's threads, from before the upgrade and after, held by its
  // shell object once the passes ran: the replays above read them back
  // as the old Worker answered.
  for (const name of ["Tide tables", "Harbour log", "Lee's sketch"]) {
    const moved = await until(`${name}'s threads move to its shell object`, async () => {
      const t = await w.app("token", "GET", `/_worker/threads?artifact=${w.ids[name]}`);
      return t.json?.state === "moved" && t.json?.held === true && t;
    });
    note(`${name}'s threads are held by its shell object alone`, true, moved);
  }
  const out1 = await w.app("sam", "POST", "/api/hosted/signout", {});
  note("Sam signs out", out1.status < 300, out1);
  const after = await w.app("sam", "GET", "/api/inbox");
  note("Sam's browser is refused its next request after signing out", after.status === 401 || after.status === 403, after);
  const siteAfter = await w.site(w.ids["Harbour log"], "GET", "/", samHarbour);
  note("Sam's site cookie is refused its next site request after signing out", siteAfter.status === 401 || siteAfter.status === 302, siteAfter);
  return out;
}

/** A comment made while a clax's threads move, on a new Worker started
 * on the old state: the comment and the move sent at once, the comment
 * kept once and the threads held by the clax's shell object after. */
async function racedComment(w) {
  const out = [];
  const tide = w.ids["Tide tables"];
  const thread = `/api/artifacts/${tide}/threads/${w.threads.tideOwner}`;
  const [c, moved] = await Promise.all([
    w.app("sam", "POST", `${thread}/comments`, { body: "Written during the move." }),
    w.app("token", "POST", `/_worker/threads?artifact=${tide}`),
  ]);
  out.push({ what: "Sam comments on Tide tables while its threads move", ok: c.status === 201, detail: { status: c.status, text: String(c.text).slice(0, 300) } });
  out.push({ what: "Tide tables' threads move", ok: moved.status === 200, detail: { status: moved.status, text: String(moved.text).slice(0, 300) } });
  const read = await w.app("owner", "GET", thread);
  const kept = (read.json?.thread?.comments ?? []).filter((x) => x.body === "Written during the move.").length;
  out.push({ what: "the comment written during the move is kept once", ok: read.status === 200 && kept === 1, detail: { status: read.status, text: String(read.text).slice(0, 600) } });
  const held = await w.app("token", "GET", `/_worker/threads?artifact=${tide}`);
  out.push({ what: "and Tide tables' threads are held by its shell object", ok: held.json?.state === "moved" && held.json?.held === true, detail: { status: held.status, text: String(held.text).slice(0, 300) } });
  return out;
}

async function main() {
  if (!OLD || !existsSync(join(OLD, "worker", "index.js"))) {
    throw new Error("CLAX_UPGRADE_OLD must name a directory upgrade-base.sh made (worker/index.js, web-dist/, wrangler.jsonc): `crates/clax-worker/upgrade-base.sh` prints it");
  }
  await build();
  pruneRuns(ROOT, 3);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const report = { ok: false, dir, old: readFileSync(join(OLD, "commit"), "utf8").trim(), new: BUILD, modes: MODES, writes: {}, site_copies: {}, differences: [], replayed: 0 };
  const port = await freePort();
  const w = new World(port);
  const vars = {
    HOSTED: "1",
    PUBLIC_ORIGIN: w.origin,
    SITE_DOMAIN: "localhost",
    SETUP_SECRET: SECRET,
    CLAX_TOKEN: TOKEN,
    CLAX_TEST_ROUTES: "1",
  };
  let running = null;
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => void (running?.stop() ?? Promise.resolve()).then(() => process.exit(130)));
  const outputs = process.env.TEST_UNDECLARED_OUTPUTS_DIR || dir;
  try {
    // 1. The old Worker.
    const oldDir = join(dir, "old");
    mkdirSync(oldDir, { recursive: true });
    const oldConfig = configFor(oldDir, "wrangler.json", { base: join(OLD, "wrangler.jsonc"), worker: join(OLD, "worker"), web: join(OLD, "web-dist") }, vars);
    running = await start(oldDir, oldConfig, "old", port);
    await seed(w);
    const list = requests(w);
    report.replayed = list.length;
    const was = await replay(w, list);
    await running.stop();
    running = null;
    writeFileSync(join(outputs, "upgrade-old-answers.json"), JSON.stringify(was, null, 1));
    const pristine = join(dir, "state-old");
    cpSync(join(oldDir, "state"), pristine, { recursive: true });

    // The control: the old Worker again, restarted on that state.
    const controlDir = join(dir, "control");
    mkdirSync(controlDir, { recursive: true });
    cpSync(pristine, join(controlDir, "state"), { recursive: true });
    running = await start(controlDir, configFor(controlDir, "wrangler.json", { base: join(OLD, "wrangler.jsonc"), worker: join(OLD, "worker"), web: join(OLD, "web-dist") }, vars), "control", port);
    const control = await replay(w, list);
    await running.stop();
    running = null;
    writeFileSync(join(outputs, "upgrade-control-answers.json"), JSON.stringify(control, null, 1));

    // 2. The new Worker, on a copy of that state.
    const newBase = { base: join(HERE, "wrangler.jsonc"), worker: BUILD, web: resolve(HERE, baseConfig().assets.directory) };
    for (const mode of MODES) {
      const modeDir = join(dir, mode);
      mkdirSync(modeDir, { recursive: true });
      cpSync(pristine, join(modeDir, "state"), { recursive: true });
      const config = configFor(modeDir, "wrangler.json", newBase, vars);
      running = await start(modeDir, config, mode, port);
      const before = await siteCopies(w);
      const first = await replay(w, list);
      const between = await siteCopies(w);
      report.differences.push(...differences(mode, "at once", list, was, first, control));
      await until("the new Worker's pass over every artifact completes", async () => {
        const c = await siteCopies(w);
        return c?.complete_at && !c.passing && c;
      });
      const after = await siteCopies(w);
      const second = await replay(w, list);
      report.differences.push(...differences(mode, "after the passes", list, was, second, control));
      report.site_copies[mode] = { before_first_replay: before, after_first_replay: between, before_second_replay: after };
      report.writes[mode] = await writes(w);
      writeFileSync(join(outputs, `upgrade-${mode}-answers.json`), JSON.stringify({ first, second }, null, 1));
      await running.stop();
      running = null;
    }
    // A comment racing the move of its clax's threads, on the old state.
    const raceDir = join(dir, "race");
    mkdirSync(raceDir, { recursive: true });
    cpSync(pristine, join(raceDir, "state"), { recursive: true });
    running = await start(raceDir, configFor(raceDir, "wrangler.json", newBase, vars), "race", port);
    report.writes.race = await racedComment(w);
    await running.stop();
    running = null;
  } finally {
    if (running) await running.stop();
  }

  const open = report.differences.filter((d) => !d.allowed && !d.restart);
  const failedWrites = Object.entries(report.writes).flatMap(([mode, ws]) => ws.filter((x) => !x.ok).map((x) => ({ mode, ...x })));
  for (const d of report.differences) {
    if (d.restart) continue;
    console.log(`${d.allowed ? "allowed" : "DIFF"} [${d.mode}, ${d.pass}] ${d.request} (${d.field})${d.marks.length ? ` {${d.marks.join(", ")}}` : ""}`);
    console.log(`     old: ${JSON.stringify(d.old)?.slice(0, 600)}`);
    console.log(`     new: ${JSON.stringify(d.new)?.slice(0, 600)}`);
    if (d.allowed) console.log(`     allowed: ${d.allowed}`);
  }
  for (const [mode, ws] of Object.entries(report.writes)) {
    for (const x of ws) console.log(`${x.ok ? "ok  " : "FAIL"} [${mode}] write: ${x.what}${x.ok ? "" : ` ${JSON.stringify(x.detail)}`}`);
  }
  report.ok = open.length === 0 && failedWrites.length === 0;
  const path = join(outputs, "upgrade-report.json");
  writeFileSync(path, JSON.stringify(report, null, 1));
  console.log(JSON.stringify({ ok: report.ok, old: report.old, modes: MODES, requests: report.replayed, differences: report.differences.length, as_main_after_a_restart: report.differences.filter((d) => d.restart).length, not_allowed: open.length, failed_writes: failedWrites.length, site_copies: report.site_copies, report: path }));
  if (!report.ok) process.exitCode = 1;
}

main().catch((e) => {
  console.error(e instanceof Error ? e.stack ?? e.message : e);
  process.exit(1);
});
