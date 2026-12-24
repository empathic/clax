// The Worker as a hosted Clax (HOSTED=1), end to end under `wrangler dev
// --local`, in four browsers and an agent: builds the Worker (./build.sh;
// the web UI must be built, scripts/build-web.sh), starts wrangler with
// fresh state under target/clax-worker/e2e-hosted/, `http://localhost:<port>` as the
// public origin and `localhost` as the site domain (each artifact's site at
// `http://<ID>.localhost:<port>`), and one people seat. It checks that
//
// - a request body declared over 96 MiB, over 16 MiB declared or chunked,
//   or over 256 KiB with no credential, declared or chunked, is refused
//   413;
// - the first person sets up with the secret, invites Sam, who joins in a
//   second browser in a space of their own, and Sam signs a third browser
//   in with a sign-in link;
// - Sam mints an agent token in the browser, and an agent with it reaches
//   `/mcp`, publishes, and is refused what Sam's rights do not allow;
// - the owner shares a page with Sam from its Share dialog, and it
//   reaches Sam's gallery; the owner sends a thread on it to Sam's agent;
//   the approval card reaches
//   Sam's open inbox live, over the WebSocket stream; Sam allows the
//   thread there and the agent then reads the comment; Sam narrows the
//   agent's session and it is refused what the narrowing leaves out;
// - a page's site is served at the root of its own host, where no
//   path-first route of the Worker (`/git/`, `/_diag/`, `/_dev/repos/`,
//   `/do/`, `/mcp`, the test routes) is reached;
// - a db document written through the API lives in its artifact's own
//   object and not in the instance's database (`GET /_worker/app-data`),
//   and goes when the artifact is deleted;
// - two artifacts' sites keep their localStorage apart in one browser;
// - `/site-signin` is served; a private site is refused signed out (302
//   to `/site-signin` for a page, 401 for a subresource) and served to the
//   owner's browser through the handshake; a site opened to the world with
//   `PATCH site_access` is served signed out until it is closed again; a
//   world-open clax served without Clax's Content Security Policy (`PATCH
//   content_security_policy: unrestricted`) serves its page and files with
//   their framing alone, revalidated under a tag naming the policy, and its
//   own service worker script, where at `self` it has the lockdown and
//   Clax's kill switch, and at `self` again a copy kept from while
//   `unrestricted` is answered whole with the lockdown; a clax that shares
//   to another (`frame.share`) names it in its live root's
//   `frame-ancestors`, and the other's approved `frame.sites` is its
//   content's `frame-src` until the approval is withdrawn, a `304`
//   carrying it, all as the daemon sends them; the visitor cookie set for
//   a frame is partitioned; a private clax framed by one it shares to
//   gets the framed sign-in page, whose tab's code reaches the site's
//   hand-back page and redeems in the frame beside its own state; an
//   old keyed asset URL serves no bytes, at most a redirect to its
//   artifact's site;
// - a guest with the link of a page shared for comments names themselves
//   and comments, and the owner sees it live;
// - the owner's and the guest's pointers reach each other over the live
//   socket, through the bridge in the page's frame;
// - Sam, beyond the one seat, is a spectator: their writes are refused;
// - after a simulated wake (POST /_worker/hibernate) the guest is still
//   seated and Sam still a spectator before any browser subscribes again,
//   and comments still arrive live;
// - room sockets a page opens on its site host through its site session
//   (Sam's, on a board shared with him, and the owner's), held by the
//   board's own object, stay open across the instance's wake, and removing
//   Sam's share closes his (4403 `revoked`) and leaves the owner's open;
// - a world visitor's load of a counted page (its bridge tag marked
//   `data-count`) is reported through the Worker to the instance and
//   counted once, its country the one workerd's `request.cf` names, never
//   the `CF-IPCountry` it sent; the alarm writes the batch (aged 1 ms here,
//   `CLAX_TEST_ANALYTICS_BATCH_MS`), which the read route still answers
//   after a simulated wake, and the alarm is then set no later than the
//   UTC day's rollover.
//
// Prints one line per check and a JSON summary; exits non-zero on the first
// failure. `node e2e-hosted.mjs --no-build` skips the build;
// CLAX_E2E_SHOTS=<dir> saves screenshots there. Each artifact's site is
// served by its own object (src/clax.rs).

import { mkdirSync } from "node:fs";
import { request } from "node:http";
import { createRequire } from "node:module";
import { join } from "node:path";
import { HANG_MS, HERE, STATE, build, frameAt, freePort, pruneRuns, start, until, writeConfig } from "./harness.mjs";

const require = createRequire(join(HERE, "../../web/package.json"));
const { chromium } = require("@playwright/test");

const ROOT = join(STATE, "e2e-hosted");
const TOKEN = "e2e-owner-token-" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
const SECRET = "e2e setup secret " + Math.random().toString(36).slice(2);
const SHOTS = process.env.CLAX_E2E_SHOTS ?? "";

function check(ok, what, detail) {
  if (!ok) throw new Error(`FAIL ${what}: ${JSON.stringify(detail)}`);
  console.log(`ok   ${what}`);
}

/** The owner token's API call (the CLI's credential on a hosted instance). */
async function api(base, path, init = {}) {
  const res = await fetch(`${base}${path}`, {
    ...init,
    headers: { "content-type": "application/json", authorization: `Bearer ${TOKEN}`, ...(init.headers ?? {}) },
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`${init.method ?? "GET"} ${path}: ${res.status} ${text}`);
  return text ? JSON.parse(text) : null;
}

/** Each agent token's MCP session: the `Mcp-Session-Id` its `initialize` was answered with. */
const mcpSessions = new Map();

/** One JSON-RPC call on `/mcp` with agent token `token`, in the session its `initialize` opened. */
async function mcp(base, token, method, params, id = 1) {
  const headers = { "content-type": "application/json", accept: "application/json, text/event-stream", authorization: `Bearer ${token}` };
  const session = mcpSessions.get(token);
  if (session && method !== "initialize") headers["mcp-session-id"] = session;
  const res = await fetch(`${base}/mcp`, { method: "POST", headers, body: JSON.stringify({ jsonrpc: "2.0", id, method, params }) });
  const text = await res.text();
  if (!res.ok) throw new Error(`/mcp ${method}: ${res.status} ${text}`);
  if (method === "initialize") {
    const sid = res.headers.get("mcp-session-id");
    if (!sid) throw new Error("/mcp initialize answered no Mcp-Session-Id");
    mcpSessions.set(token, sid);
  }
  return JSON.parse(text);
}

/** A tool call's result: whether it is an error, and its text parsed when it is JSON. */
async function tool(base, token, name, args) {
  const r = await mcp(base, token, "tools/call", { name, arguments: args });
  if (r.error) return { error: true, text: JSON.stringify(r.error) };
  const text = (r.result?.content ?? []).map((c) => c.text ?? "").join("");
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    // a message, not JSON
  }
  return { error: r.result?.isError === true, text, json };
}

/** The status of a POST to `path` whose body is `mib` MiB: declared so by
 * its `Content-Length`, or chunked with no length, written 1 MiB at a time
 * until the answer comes; `extra` headers beside. */
function oversized(base, path, chunked, mib = 97, extra = {}) {
  const total = mib * 1024 * 1024;
  const chunk = Buffer.alloc(1024 * 1024, 0x20);
  return new Promise((resolve, reject) => {
    const u = new URL(path, base);
    const headers = { "content-type": "application/json", origin: base, ...extra, ...(chunked ? {} : { "content-length": String(total) }) };
    const req = request({ host: u.hostname, port: u.port, path: u.pathname, method: "POST", headers }, (res) => {
      res.resume();
      req.destroy();
      resolve(res.statusCode);
    });
    req.on("error", (e) => (answered ? undefined : reject(e)));
    let answered = false;
    req.on("response", () => (answered = true));
    let sent = 0;
    const more = () => {
      while (!answered && sent < total) {
        sent += chunk.length;
        if (!req.write(chunk)) return void req.once("drain", more);
      }
      if (!answered) req.end();
    };
    more();
  });
}

/** The status of a POST to `path` whose body declares no length and has not
 * ended: `bytes` of it written at once, then the request held open until
 * the answer comes. A refusal that takes its last byte to decide is
 * answered with none of the body still on its way. `wrangler dev`'s proxy
 * relays that answer; one sent while bytes are still arriving it sometimes
 * loses (a 500, "Network connection lost", on Linux). */
function unended(base, path, bytes) {
  return new Promise((resolve, reject) => {
    const u = new URL(path, base);
    const headers = { "content-type": "application/json", origin: base };
    let answered = false;
    const req = request({ host: u.hostname, port: u.port, path: u.pathname, method: "POST", headers }, (res) => {
      answered = true;
      clearTimeout(hung);
      res.resume();
      req.destroy();
      resolve(res.statusCode);
    });
    const hung = setTimeout(() => {
      req.destroy(new Error(`FAIL no answer to ${bytes} bytes of an unended body within the ${HANG_MS / 1000} s hang guard`));
    }, HANG_MS);
    req.on("error", (e) => {
      clearTimeout(hung);
      if (!answered) reject(e);
    });
    req.write(Buffer.alloc(bytes, 0x20));
  });
}

/** A browser of `name`'s. Its artifact sidebar opens on the thread list,
 * whose cards these checks find, rather than on the timeline. */
async function newPage(browser, name) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await ctx.addInitScript(() => {
    try { if (localStorage.getItem("clax.sidebar") === null) localStorage.setItem("clax.sidebar", '{"view":"threads"}'); } catch { /* storage refused */ }
  });
  const p = await ctx.newPage();
  p.on("pageerror", (e) => console.log(`     [${name} error] ${e.message}`));
  return p;
}

/** Records the frames every `/live` WebSocket of `page` receives. */
function watchLive(page) {
  const seen = { opened: 0, open: 0, frames: [] };
  page.on("websocket", (ws) => {
    if (!new URL(ws.url()).pathname.endsWith("/live")) return;
    seen.opened += 1;
    seen.open += 1;
    ws.on("close", () => (seen.open -= 1));
    ws.on("framereceived", (f) => seen.frames.push(String(f.payload)));
  });
  return seen;
}

async function threads(page) {
  // The top bar has no Activity button: the closed drawer's strip, else the more menu's Show activity.
  await page.locator(".topbar .more > button.icon").waitFor({ timeout: HANG_MS });
  if (!(await page.locator("aside.sidebar").isVisible())) {
    const strip = page.locator(".viewer .rail-toggle");
    if (await strip.isVisible()) await strip.click();
    else {
      await page.locator(".topbar .more > button.icon").click();
      await page.getByRole("menuitem", { name: /^Show activity/ }).click();
    }
  }
  await page.locator(".new-comment-open").waitFor({ timeout: HANG_MS });
}

/** Names `page`'s viewer in the People panel and waits for the name's
 * `PUT /api/viewers/me` to answer 200: a visitor's first name makes them a
 * guest, whose session every comment after it goes with. */
async function setName(page, name) {
  await page.getByRole("button", { name: "People and agents" }).click();
  const field = page.getByRole("dialog", { name: "People and agents" }).getByLabel("Your name");
  await field.fill(name);
  const saved = page.waitForResponse(
    (r) => r.request().method() === "PUT" && new URL(r.url()).pathname === "/api/viewers/me",
    { timeout: HANG_MS },
  );
  await field.press("Enter");
  const res = await saved;
  if (res.status() !== 200) throw new Error(`saving the name ${name}: ${res.status()} ${await res.text()}`);
  await page.keyboard.press("Escape");
}

async function comment(page, text) {
  await threads(page);
  await page.locator(".new-comment-open").click();
  const composer = page.locator(".new-comment .composer");
  await composer.locator("textarea").fill(text);
  await composer.getByRole("button", { name: "Post comment" }).click();
  await composer.waitFor({ state: "detached", timeout: HANG_MS });
}

/** A thread `p`'s browser posts on `aid` as the shell does: its status and error code. */
async function postThread(p, aid, body) {
  return p.evaluate(async ([id, text]) => {
    const form = new FormData();
    form.set("anchor", JSON.stringify({ kind: "element", selector: "main", quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" }));
    form.set("body", text);
    form.set("version", "1");
    const r = await fetch(`/api/artifacts/${id}/threads`, { method: "POST", body: form });
    const j = await r.json().catch(() => ({}));
    return { status: r.status, code: j?.error?.code ?? null };
  }, [aid, body]);
}

/** `p`'s browser's same-origin JSON call: its status and body. */
async function call(p, method, path, body) {
  return p.evaluate(async ([m, url, b]) => {
    const r = await fetch(url, { method: m, headers: { "content-type": "application/json" }, body: b === undefined ? undefined : JSON.stringify(b) });
    return { status: r.status, body: await r.json().catch(() => null) };
  }, [method, path, body]);
}

/** The frame of `id`'s version `n` in the artifact page, on the artifact's
 * site host. */
function contentFrame(page, id, n) {
  return frameAt(page, new RegExp(`^http://${id}\\.localhost:\\d+/(_clax/v/${n}/)?([?#].*)?$`));
}

/** `GET <url>` without following a redirect: its status, `Location`, the
 * headers and the body's text. */
async function raw(url, headers = {}) {
  const r = await fetch(url, { redirect: "manual", headers });
  return { status: r.status, location: r.headers.get("location"), headers: r.headers, text: await r.text() };
}

/** Whether `r` (from `raw`) is the site's refusal, never a route's answer:
 * 404, or the access check's 401 `site_session_required`. */
function siteRefused(r) {
  if (r.status === 404) return true;
  if (r.status !== 401) return false;
  try {
    const code = JSON.parse(r.text)?.error?.code;
    return code === "site_session_required";
  } catch {
    return false;
  }
}

async function shot(page, name) {
  if (!SHOTS) return;
  mkdirSync(SHOTS, { recursive: true });
  await page.screenshot({ path: join(SHOTS, `${name}.png`) });
}

const PAGE = `<title>Tide tables</title><main style="font: 18px/1.6 system-ui; max-width: 640px; margin: 40px auto; padding: 0 16px">
<h2 id=h>Tide tables</h2><p id=p>High water at 06:12, low water at 12:30, and high again at 18:41.</p>
<section style="height: 240px">Chart</section></main>`;

async function main() {
  await build();
  pruneRuns(ROOT, 3);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const port = await freePort();
  const origin = `http://localhost:${port}`;
  // Each artifact's site host; browsers and Node send `*.localhost` to this machine.
  const siteOf = (aid) => `http://${aid}.localhost:${port}`;
  const config = writeConfig(dir, {
    HOSTED: "1",
    PUBLIC_ORIGIN: origin,
    SITE_DOMAIN: "localhost",
    SETUP_SECRET: SECRET,
    CLAX_TOKEN: TOKEN,
    CLAX_TEST_ROUTES: "1",
    // The Worker's own path-first routes, on, so the site host's refusal
    // of them is checked against routes that answer on the public host.
    CLAX_DIAG_ROUTES: "1",
    REPO_DEV_ROUTES: "1",
    CLAX_LIVE_PEOPLE_SEATS: "1",
    CLAX_LIVE_GUEST_SEATS: "1",
    // A batch of page views is written once 1 ms old, by the alarm that
    // follows (MIN_ALARM_MS ahead), rather than a minute on.
    CLAX_TEST_ANALYTICS_BATCH_MS: "1",
  });
  const browser = await chromium.launch();
  let w;
  const cleanup = async () => {
    await browser.close().catch(() => {});
    if (w) await w.stop();
  };
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => void cleanup().then(() => process.exit(130)));
  const summary = { ok: false, dir };
  const pages = [];
  try {
    w = await start(dir, config, 1, port);
    const { artifact } = await api(origin, "/api/artifacts", {
      method: "POST",
      body: JSON.stringify({ contract: "clax@1.0", title: "Tide tables", files: { "index.html": { content: PAGE, encoding: "utf8" } } }),
    });
    const id = artifact.id;
    check(artifact.current_version === 1, "the owner token publishes on a hosted instance", artifact);
    const me = await fetch(`${origin}/api/hosted/me`).then((r) => r.json());
    check(me.setup_open === true && me.origin === origin, "the instance is hosted at its public origin, setup open", me);

    // A body over the largest any route takes, or than the isolate could
    // hold beside what it is made into (past 16 MiB with a credential, past
    // 256 KiB without one), is refused before it is read whole, and the
    // instance keeps answering. The Worker refuses a declared length; the
    // object, a chunked body once it is past the limit. Under `wrangler
    // dev` the request after an answer to a body still being sent can fail
    // (its proxy loses the connection), so one that may fail follows each.
    // The same proxy can lose the answer itself while bytes are arriving,
    // so the body with no credential stops one byte past its limit and
    // stays open: the 413 answers that byte, before the body's end.
    const settle = () => fetch(`${origin}/healthz`).catch(() => undefined);
    const bearer = { authorization: `Bearer ${TOKEN}` };
    const anonymous = await oversized(origin, "/api/hosted/setup", false, 1);
    check(anonymous === 413, "a body declared over 256 KiB with no credential is refused 413", anonymous);
    check((await oversized(origin, "/api/artifacts", false, 17, bearer)) === 413, "a body declared over 16 MiB is refused 413");
    check((await oversized(origin, "/api/hosted/setup", false)) === 413, "a body declared over 96 MiB is refused 413");
    const chunked16 = await oversized(origin, "/api/artifacts", true, 17, bearer);
    check(chunked16 === 413, "a chunked body past 16 MiB is refused 413", chunked16);
    await settle();
    const chunkedAnonymous = await unended(origin, "/api/hosted/setup", 256 * 1024 + 1);
    check(chunkedAnonymous === 413, "a chunked body with no credential is refused 413 one byte past 256 KiB, before its end", chunkedAnonymous);
    await settle();
    check((await fetch(`${origin}/healthz`)).ok, "the instance answers after the oversized bodies");

    // Setup, with the secret.
    const ada = await newPage(browser, "ada");
    pages.push(ada);
    const wrong = await fetch(`${origin}/api/hosted/setup`, {
      method: "POST",
      headers: { "content-type": "application/json", origin },
      body: JSON.stringify({ secret: "a guess", name: "Eve" }),
    });
    check(wrong.status === 404, "setup with a wrong secret is refused", wrong.status);
    await ada.goto(`${origin}/setup?secret=${encodeURIComponent(SECRET)}`);
    await ada.getByLabel("Your name").fill("Ada");
    await ada.getByRole("button", { name: "Create the first person" }).click();
    await ada.waitForURL(`${origin}/`);
    await ada.locator("a.card", { hasText: "Tide tables" }).waitFor({ timeout: HANG_MS });
    check(true, "the first person sets up with the secret and sees the gallery");
    check((await fetch(`${origin}/setup`)).status === 404, "setup is closed once done");

    // An invite, joined in a second browser.
    await ada.locator("a.settings-link").click();
    await ada.waitForURL(`${origin}/settings`);
    await ada.getByRole("link", { name: /^People/ }).click();
    await ada.waitForURL(`${origin}/settings/people`);
    await ada.getByRole("button", { name: "Invite a person" }).click();
    await ada.getByRole("textbox", { name: "Name", exact: true }).fill("Sam");
    await ada.getByRole("button", { name: "Create invite" }).click();
    const join = (await ada.locator(".invite code").textContent()) ?? "";
    check(join.startsWith(`${origin}/join/`), "an invite is a link on the public origin", join);
    const sam = await newPage(browser, "sam");
    pages.push(sam);
    await sam.goto(join);
    await sam.getByRole("button", { name: "Join as Sam" }).click();
    await sam.waitForURL(`${origin}/`);
    await sam.locator("main").waitFor({ timeout: HANG_MS });
    check((await sam.locator("a.card", { hasText: "Tide tables" }).count()) === 0, "Sam joins with the invite in a second browser, in a space of their own");


    // A sign-in link for a third browser.
    await sam.goto(`${origin}/settings/account`);
    await sam.getByRole("button", { name: "Sign in another device" }).click();
    const link = (await sam.locator(".hosted-me code").textContent()) ?? "";
    check(link.startsWith(`${origin}/signin/`), "a sign-in link is made", link);
    const laptop = await newPage(browser, "laptop");
    pages.push(laptop);
    await laptop.goto(link);
    await laptop.getByRole("button", { name: "Sign in as Sam" }).click();
    await laptop.waitForURL(`${origin}/`);
    await laptop.goto(`${origin}/settings/account`);
    await laptop.locator(".hosted-me", { hasText: "Signed in as Sam" }).waitFor({ timeout: HANG_MS });
    check(true, "the sign-in link signs a third browser in as Sam");

    // An agent token, minted in the browser, used by an agent on /mcp.
    await laptop.goto(`${origin}/settings/agents`);
    await laptop.getByLabel("Machine").fill("sam-laptop");
    await laptop.getByRole("button", { name: "Create token" }).click();
    const cmd = (await laptop.locator(".minted code").first().textContent()) ?? "";
    const token = /Bearer (cxa_[A-Za-z0-9_-]+)/.exec(cmd)?.[1];
    check(token && cmd.includes(`${origin}/mcp`), "Sam mints an agent token whose command names the public /mcp", cmd);
    const init = await mcp(origin, token, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e", version: "1" } });
    check(init.result?.serverInfo, "the agent token initializes /mcp", init);
    const listed = await mcp(origin, token, "tools/list", {}, 2);
    check((listed.result?.tools ?? []).some((t) => t.name === "publish"), "the agent lists the tools", listed.result?.tools?.length);
    const pub = await tool(origin, token, "publish", { contract: "clax@1.0", html: "<title>Sam's notes</title><h1>Sam's notes</h1>" });
    const agentAid = pub.json?.id ?? pub.json?.artifact?.id ?? /\b([0-9a-z]{12})\b/.exec(pub.text)?.[1];
    check(!pub.error && agentAid, "the agent publishes with Sam's token", pub.text.slice(0, 300));
    await laptop.goto(`${origin}/`);
    await laptop.locator("a.card", { hasText: "Sam's notes" }).waitFor({ timeout: HANG_MS });
    check(true, "Sam sees the agent's page in the gallery");
    const local = await tool(origin, token, "publish", { contract: "clax@1.0", file_path: "/etc/hosts", title: "Hosts" });
    check(local.error && local.text.includes("invalid_args"), "the agent's tools read no file of the Worker's machine", local.text.slice(0, 300));
    const del = await tool(origin, token, "delete", { id });
    check(del.error, "the agent may not delete the owner's page (Sam's rights do not allow it)", del.text.slice(0, 300));
    const stillThere = await api(origin, `/api/artifacts/${id}`);
    check(stillThere.artifact.id === id, "the owner's page is still there");
    const forged = await fetch(`${origin}/mcp`, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json", authorization: "Bearer cxa_not-a-token" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
    });
    check(forged.status === 401, "an unknown agent token is refused", forged.status);

    // An approval, from the member's inbox, for their agent.
    const { artifact: harbour } = await api(origin, "/api/artifacts", {
      method: "POST",
      body: JSON.stringify({ contract: "clax@1.0", title: "Harbour log", files: { "index.html": { content: "<title>Harbour log</title><main><h2>Harbour log</h2></main>", encoding: "utf8" } } }),
    });
    // Ada shares it with Sam from the artifact's Share dialog, Can edit;
    // it reaches Sam's gallery.
    await ada.goto(`${origin}/a/${harbour.id}`);
    await ada.getByRole("button", { name: "Share", exact: true }).click();
    const sd = ada.getByRole("dialog", { name: "Share Harbour log" });
    // No one signs in with GitHub here, so the field takes a name only.
    await sd.getByRole("textbox", { name: "Name", exact: true }).fill("Sa");
    await sd.locator(".hints button", { hasText: "Sam" }).click();
    await sd.getByRole("combobox", { name: "Access for the person added" }).selectOption("editor");
    await sd.getByRole("button", { name: "Add", exact: true }).click();
    await sd.getByRole("combobox", { name: "Access for Sam" }).waitFor({ timeout: HANG_MS });
    await shot(ada, "share-dialog");
    await sd.getByRole("button", { name: "Done" }).click();
    await laptop.goto(`${origin}/`);
    await laptop.locator("a.card", { hasText: "Harbour log" }).waitFor({ timeout: HANG_MS });
    check(true, "Ada shares the Harbour log with Sam from Share, and it reaches Sam's gallery");
    const watched = await tool(origin, token, "watch", { url_or_id: harbour.id });
    check(!watched.error, "Sam's agent watches the owner's page", watched.text.slice(0, 300));
    const agents = (await api(origin, `/api/artifacts/${harbour.id}`)).artifact.participants?.agents ?? [];
    const samAgent = agents.find((a) => a.name === "e2e");
    check(samAgent?.handle && samAgent.person?.name === "Sam", "the page's participants name the token's agent, as Sam's", agents);
    await laptop.goto(`${origin}/inbox`);
    await laptop.locator("main").waitFor({ timeout: HANG_MS });
    await ada.goto(`${origin}/a/${harbour.id}`);
    const posted = await ada.evaluate(async (hid) => {
      const form = new FormData();
      form.set("anchor", JSON.stringify({ kind: "element", selector: "main", quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" }));
      form.set("body", "Log the spring tide.");
      form.set("version", "1");
      const r = await fetch(`/api/artifacts/${hid}/threads`, { method: "POST", body: form });
      return { status: r.status, body: await r.json().catch(() => null) };
    }, harbour.id);
    const tid = posted.body?.thread?.id;
    check(posted.status === 201 && tid, "the owner comments on the page", posted);
    const firsts = await call(ada, "GET", `/api/artifacts/${harbour.id}/approves-first?threads=${tid}`);
    check(firsts.status === 200 && firsts.body?.approves_first?.length === 1 && firsts.body.approves_first[0] !== null, "the Send menu is told Sam approves first", firsts);
    const sent = await call(ada, "POST", `/api/artifacts/${harbour.id}/threads/${tid}/send`, { to: samAgent.handle });
    check(sent.status === 200, "the owner sends the thread to Sam's agent", sent);
    const withheld = await tool(origin, token, "comments_read", { url_or_id: harbour.id, thread_id: tid });
    check(!withheld.text.includes("Log the spring tide."), "the agent reads the owner's comment withheld before Sam decides", withheld.text.slice(0, 300));
    const card = laptop.locator("article.acard", { hasText: "Log the spring tide." });
    await card.waitFor({ timeout: HANG_MS });
    check((await card.locator(".agent").textContent()) === "e2e", "the approval card reaches Sam's open inbox live, naming the agent");
    await shot(laptop, "member-inbox-approval");
    await card.getByRole("button", { name: "Allow this thread, including later replies" }).click();
    await card.locator(".outcome").filter({ hasText: /./ }).waitFor({ timeout: HANG_MS });
    const got = await until("the agent reads the comment once Sam allows the thread", async () => {
      const r = await tool(origin, token, "comments_read", { url_or_id: harbour.id, thread_id: tid });
      return r.text.includes("Log the spring tide.") && r;
    });
    check(!got.error, "the agent receives the comment Sam allowed from the inbox");
    const narrowed = await call(laptop, "PUT", `/api/agents/${samAgent.handle}/narrow`, {
      access: [{ type: "clax-comments", actions: ["read"], locations: [harbour.id] }],
    });
    check(narrowed.status === 200, "Sam narrows the agent's session to reading comments on one page", narrowed);
    const refusedRead = await tool(origin, token, "read", { url_or_id: harbour.id });
    check(refusedRead.error && refusedRead.text.includes("not_permitted"), "the narrowed agent session is refused reading the page", refusedRead.text.slice(0, 300));
    const stillComments = await tool(origin, token, "comments_read", { url_or_id: harbour.id, thread_id: tid });
    check(stillComments.text.includes("Log the spring tide."), "the narrowed session still reads the comments its narrowing keeps", stillComments.text.slice(0, 300));

    // The page in its artifact page's frame.
    await ada.goto(`${origin}/a/${id}`);
    const af = await contentFrame(ada, id, 1);
    check((await af.locator("#h").textContent({ timeout: HANG_MS })) === "Tide tables", "the page renders in the frame");

    // Each artifact's site, on its own host. A private site needs a site
    // session, which `/site-signin` on the public host hands out.
    const site = siteOf(harbour.id);
    const siteHost = new URL(site).host;
    // Asked by the signed-in owner's browser, whom a signed-out caller's
    // redirect to /signin would not tell from a missing route.
    const signinProbe = await ada.request.get(`${origin}/site-signin?host=${encodeURIComponent(siteHost)}&next=%2F`, { maxRedirects: 0 });
    const signedOut = await raw(`${site}/`, { accept: "text/html" });
    check(signedOut.headers.get("referrer-policy") === "no-referrer", "a site response sends no referrer", Object.fromEntries(signedOut.headers));
    check(signinProbe.status() !== 404, "/site-signin is served on the public origin", signinProbe.status());
    const to = signedOut.location ? new URL(signedOut.location, site) : null;
    check(
      signedOut.status === 302 && to?.origin === origin && to.pathname === "/site-signin" && to.searchParams.get("host") === siteHost,
      "a private site signed out is sent to /site-signin on the public origin",
      signedOut,
    );
    const sub = await raw(`${site}/`);
    check(siteRefused(sub) && sub.status === 401, "a private site's subresource signed out is 401", sub.status);
    const tab = await ada.context().newPage();
    pages.push(tab);
    await tab.goto(`${site}/`);
    await tab.locator("h2", { hasText: "Harbour log" }).waitFor({ timeout: HANG_MS });
    check(new URL(tab.url()).origin === site, "the owner's browser opens the private site through the handshake", tab.url());

    // No path-first route of the Worker is reached on a site host: each is
    // the site's own path there, which it does not have.
    // Each answers on the public host (with the diagnostics, the dev
    // routes and the test routes on), so its 404 on the site host is the
    // site's, not a route turned off.
    const pathFirst = [
      `/git/a-${harbour.id}.git/info/refs?service=git-upload-pack`,
      "/_diag/env",
      "/_dev/repos/publish",
      "/do/spike/notes",
      "/mcp",
      "/api/artifacts",
      "/_worker/alarm",
    ];
    for (const p of pathFirst) {
      const pub = await raw(`${origin}${p}`, bearer);
      check(pub.status !== 404, `${p} answers on the public host`, { status: pub.status, text: pub.text.slice(0, 200) });
      const r = await raw(`${site}${p}`, bearer);
      check(siteRefused(r), `${p} on a site host is the site's path, not the route`, { status: r.status, text: r.text.slice(0, 200) });
    }
    check(siteRefused(await raw(`${site}/_internal/pushed`, bearer)), "/_internal/ is refused on a site host");

    // Two artifacts' sites keep their storage apart in one browser.
    await tab.evaluate(() => localStorage.setItem("x", "harbour"));
    await tab.goto(`${siteOf(id)}/`);
    await tab.locator("#h").waitFor({ timeout: HANG_MS });
    check((await tab.evaluate(() => localStorage.getItem("x"))) === null, "one site does not see another's localStorage");
    await tab.evaluate(() => localStorage.setItem("x", "tide"));
    await tab.goto(`${site}/`);
    await tab.locator("h2", { hasText: "Harbour log" }).waitFor({ timeout: HANG_MS });
    check((await tab.evaluate(() => localStorage.getItem("x"))) === "harbour", "each site keeps its own localStorage");

    // A db document lives in its artifact's own object, not the instance.
    const { artifact: notes } = await api(origin, "/api/artifacts", {
      method: "POST",
      body: JSON.stringify({ contract: "clax@1.0", title: "Tide notes", capabilities: { db: {}, assets: {} }, files: { "index.html": { content: "<title>Tide notes</title><main><h2>Tide notes</h2></main>", encoding: "utf8" } } }),
    });
    const put = await api(origin, `/api/artifacts/${notes.id}/docs/tasks/t1`, { method: "PUT", body: JSON.stringify({ data: { title: "Ship" } }) });
    check(put.doc?.data?.title === "Ship", "a db document is written through the API", put);
    const probe = (aid) => api(origin, `/_worker/app-data?artifact=${aid}&path=tasks/t1`);
    const where = await probe(notes.id);
    check(
      where.instance_docs === 0 && where.object_store === true && where.object_doc?.data?.title === "Ship",
      "the document lives in the artifact's object and not in the instance's database",
      where,
    );
    const back = await api(origin, `/api/artifacts/${notes.id}/docs/tasks/t1`);
    check(back.doc?.data?.title === "Ship", "the API reads the document back from the artifact's object", back);
    const other = await probe(harbour.id);
    check(other.object_doc === null, "another artifact's object holds no such document", other);

    // An old keyed asset URL (on the public origin) serves no bytes: at
    // most a redirect to its artifact's site, where the access check is.
    const form = new FormData();
    form.set("file", new Blob(["tide data"], { type: "text/plain" }), "tide.txt");
    const up = await fetch(`${origin}/api/artifacts/${notes.id}/assets`, { method: "POST", headers: { authorization: `Bearer ${TOKEN}` }, body: form });
    const asset = (await up.json()).asset;
    check(up.status === 201 && asset?.id, "an asset is uploaded", asset);
    const old = await raw(`${origin}/_blob/${asset.id}?k=${"0".repeat(32)}`);
    check(old.status !== 200 && old.text === "", "an old keyed asset URL serves no bytes", { status: old.status, text: old.text.slice(0, 100) });
    if (old.status >= 300 && old.status < 400) {
      const target = new URL(old.location, origin);
      check(target.origin === siteOf(notes.id) && target.pathname.endsWith(`/${asset.id}`), "an old keyed asset URL redirects to its artifact's site", old.location);
      check(siteRefused(await raw(target.href)), "the redirect's target refuses a caller without a site session");
    }

    // Opening a site to the world: served signed out until closed.
    const open = await fetch(`${origin}/api/artifacts/${harbour.id}`, { method: "PATCH", headers: { "content-type": "application/json", authorization: `Bearer ${TOKEN}` }, body: JSON.stringify({ site_access: "world" }) });
    const opened = await open.json().catch(() => null);
    check(open.status === 200 && opened?.artifact?.site_access === "world", "PATCH site_access opens a site to the world", { status: open.status, body: opened });
    const world = await raw(`${site}/`, { accept: "text/html" });
    check(world.status === 200 && world.text.includes("Harbour log"), "a site opened to the world is served signed out", world.status);
    await api(origin, `/api/artifacts/${harbour.id}`, { method: "PATCH", body: JSON.stringify({ site_access: "private" }) });
    check(!(await raw(`${site}/`, { accept: "text/html" })).text.includes("Harbour log"), "closed again, it refuses the next anonymous request");

    // A clax served unrestricted, on a site open to the world: its page and files keep only their framing
    // and revalidate, tagged by the policy; its service worker's script is its own; at `self` again, a copy
    // kept from then is answered whole with the lockdown and the worker gets Clax's script.
    const PAGE_SW = "self.addEventListener('fetch', () => {});";
    const openSite = (await api(origin, "/api/artifacts", {
      method: "POST",
      body: JSON.stringify({
        contract: "clax@1.0",
        title: "Unrestricted site",
        files: {
          "index.html": { content: "<title>Unrestricted site</title><h1>Unrestricted site</h1>", encoding: "utf8" },
          "app.js": { content: "export const unrestricted = 1;", encoding: "utf8" },
          "sw.js": { content: PAGE_SW, encoding: "utf8" },
        },
      }),
    })).artifact;
    const openHost = siteOf(openSite.id);
    const policyOf = (r) => r.headers.get("content-security-policy") ?? "";
    const lockdown = (p) => p.startsWith("frame-ancestors 'self' ") && p.includes("connect-src 'self';") && p.includes("form-action 'none'");
    const framingAlone = (p) => p.startsWith("frame-ancestors 'self' ") && !p.includes(";");
    const KILL = "self.addEventListener(\"install\",()=>self.skipWaiting());self.addEventListener(\"activate\",e=>e.waitUntil(self.registration.unregister()));";
    await api(origin, `/api/artifacts/${openSite.id}`, { method: "PATCH", body: JSON.stringify({ site_access: "world" }) });
    const ownPaths = ["/", "/app.js", "/_clax/v/1/", "/_clax/v/1/app.js"];
    const atSelf = {};
    for (const path of ownPaths) {
      const r = await raw(`${openHost}${path}`);
      check(r.status === 200 && lockdown(policyOf(r)), `self, ${path} of a world-open site carries the lockdown`, { status: r.status, csp: policyOf(r) });
      atSelf[path] = { cc: r.headers.get("cache-control"), etag: r.headers.get("etag") };
    }
    const selfSw = await raw(`${openHost}/sw.js`, { "service-worker": "script" });
    check(selfSw.status === 200 && selfSw.text === KILL, "self, a service worker's script request is answered Clax's kill switch", { status: selfSw.status, text: selfSw.text.slice(0, 120) });
    const toUnrestricted = await api(origin, `/api/artifacts/${openSite.id}`, { method: "PATCH", body: JSON.stringify({ content_security_policy: "unrestricted" }) });
    check(toUnrestricted.artifact?.content_security_policy === "unrestricted", "PATCH content_security_policy serves the clax unrestricted", toUnrestricted.artifact);
    const unrestrictedTags = {};
    for (const path of ownPaths) {
      const r = await raw(`${openHost}${path}`);
      const cc = r.headers.get("cache-control") ?? "";
      const etag = r.headers.get("etag");
      check(r.status === 200 && framingAlone(policyOf(r)), `unrestricted, ${path} carries its framing alone`, { status: r.status, csp: policyOf(r) });
      check(cc.includes("no-cache") && !cc.includes("immutable") && !cc.includes("max-age") && etag && etag !== atSelf[path].etag, `unrestricted, ${path} revalidates under a tag of its own`, { cc, etag, was: atSelf[path] });
      const again = await raw(`${openHost}${path}`, { "if-none-match": etag });
      check(again.status === 304, `unrestricted, ${path} with its tag is not modified`, again.status);
      unrestrictedTags[path] = etag;
    }
    const unrestrictedSw = await raw(`${openHost}/sw.js`, { "service-worker": "script" });
    check(unrestrictedSw.status === 200 && unrestrictedSw.text === PAGE_SW && framingAlone(policyOf(unrestrictedSw)), "unrestricted, a service worker's script request is answered the clax's own script", { status: unrestrictedSw.status, text: unrestrictedSw.text.slice(0, 120), csp: policyOf(unrestrictedSw) });
    const unrestrictedMissing = await raw(`${openHost}/nope.js`, { "service-worker": "script" });
    check(unrestrictedMissing.status === 404 && lockdown(policyOf(unrestrictedMissing)), "unrestricted, a worker script it has none of is Clax's 404 with the lockdown", { status: unrestrictedMissing.status, csp: policyOf(unrestrictedMissing) });
    await api(origin, `/api/artifacts/${openSite.id}`, { method: "PATCH", body: JSON.stringify({ content_security_policy: "self" }) });
    for (const path of ownPaths) {
      const r = await raw(`${openHost}${path}`, { "if-none-match": unrestrictedTags[path] });
      check(r.status === 200 && lockdown(policyOf(r)), `self again, ${path} kept from while unrestricted is answered whole with the lockdown`, { status: r.status, csp: policyOf(r) });
      check(r.headers.get("cache-control") === atSelf[path].cc && r.headers.get("etag") === atSelf[path].etag, `self again, ${path} caches as before`, { cc: r.headers.get("cache-control"), etag: r.headers.get("etag"), was: atSelf[path] });
    }
    const reselfSw = await raw(`${openHost}/sw.js`, { "service-worker": "script" });
    check(reselfSw.status === 200 && reselfSw.text === KILL, "self again, the worker's update check is answered the kill switch", { status: reselfSw.status, text: reselfSw.text.slice(0, 120) });

    // One clax framing another (docs/contract.md, "Framing other claxen"),
    // with the headers the daemon sends, byte for byte: the framed clax's
    // live root names the claxen it shares to after the shell, everything
    // else of it the shell alone; what the framing clax approved is its
    // content's frame-src, until withdrawn, from the next revalidation on;
    // the visitor cookie set for a frame is partitioned.
    const TAIL = "; default-src 'self' data: blob:; script-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:; style-src 'self' 'unsafe-inline' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'";
    const SHELL = `frame-ancestors 'self' ${origin}`;
    const made = async (title, capabilities) => (await api(origin, "/api/artifacts", {
      method: "POST",
      body: JSON.stringify({ contract: "clax@1.0", title, capabilities, files: {
        "index.html": { content: `<title>${title}</title><h1>${title}</h1>`, encoding: "utf8" },
        "app.js": { content: "export {}", encoding: "utf8" },
      } }),
    })).artifact;
    const toWorld = (aid) => api(origin, `/api/artifacts/${aid}`, { method: "PATCH", body: JSON.stringify({ site_access: "world" }) });
    const embedder = await made("Tide embedder", {});
    const framed = await made("Tide framed", { frame: { share: [embedder.id] } });
    await toWorld(framed.id);
    await toWorld(embedder.id);
    const sharedPolicy = `${SHELL} ${siteOf(framed.id).replace(framed.id, embedder.id)}${TAIL}`;
    for (const [path, status, want] of [
      ["/", 200, sharedPolicy],
      ["/app.js", 200, sharedPolicy],
      ["/missing.html", 404, sharedPolicy],
      ["/_clax/v/1/", 200, `${SHELL}${TAIL}`],
      ["/_clax/v/1/app.js", 200, `${SHELL}${TAIL}`],
    ]) {
      const r = await raw(`${siteOf(framed.id)}${path}`);
      check(r.status === status && policyOf(r) === want, `a framed clax's ${path} names ${path.startsWith("/_clax/") ? "the shell alone" : "who it shares to"}`, { status: r.status, csp: policyOf(r), want });
    }
    const next = await fetch(`${origin}/api/artifacts/${embedder.id}/versions`, {
      method: "POST", headers: { "content-type": "application/json", authorization: `Bearer ${TOKEN}` },
      body: JSON.stringify({ if_version: 1, capabilities: { frame: { sites: [framed.id] } }, files: { "index.html": { content: "<title>Tide embedder</title><h1>Tide embedder</h1>", encoding: "utf8" } } }),
    });
    check(next.status === 201, "the embedder's next version declares the clax it frames", next.status);
    const waiting = await raw(`${siteOf(embedder.id)}/`);
    check(policyOf(waiting) === `${SHELL}${TAIL}`, "a site waiting for approval frames nothing more", policyOf(waiting));
    const pending = (await api(origin, `/api/artifacts/${embedder.id}`)).artifact.pending_capabilities;
    check(JSON.stringify(pending?.frames) === JSON.stringify([framed.id]), "the site waits for approval", pending);
    await api(origin, `/api/artifacts/${embedder.id}/capability-approval`, { method: "PUT", body: JSON.stringify({ version: pending.version, declaration_sha256: pending.declaration_sha256, frames: pending.frames }) });
    const approvedPolicy = `${SHELL}${TAIL}; frame-src 'self' data: blob: ${siteOf(framed.id)}`;
    const approved = await raw(`${siteOf(embedder.id)}/`);
    const approvedTag = approved.headers.get("etag");
    check(approved.status === 200 && policyOf(approved) === approvedPolicy, "an approved site is the frame-src of the embedder's content", policyOf(approved));
    const notModified = await raw(`${siteOf(embedder.id)}/`, { "if-none-match": approvedTag });
    check(notModified.status === 304 && policyOf(notModified) === approvedPolicy, "its 304 carries the policy", { status: notModified.status, csp: policyOf(notModified) });
    await api(origin, `/api/artifacts/${embedder.id}/capability-approval/frame`, { method: "DELETE" });
    const withdrawn = await raw(`${siteOf(embedder.id)}/`, { "if-none-match": approvedTag });
    check(withdrawn.status === 200 && policyOf(withdrawn) === `${SHELL}${TAIL}`, "withdrawn, a copy kept from before is answered whole without the frame-src", { status: withdrawn.status, csp: policyOf(withdrawn) });
    const visitorCookie = (dest) => new Promise((resolve, reject) => {
      const u = new URL(`${siteOf(framed.id)}/`);
      const req = request({ host: u.hostname, port: u.port, path: "/", headers: { host: u.host, "sec-fetch-mode": "navigate", "sec-fetch-dest": dest } }, (res) => {
        res.resume();
        res.on("end", () => resolve([res.headers["set-cookie"] ?? []].flat().find((c) => c.startsWith("clax_visitor=")) ?? ""));
      });
      req.on("error", reject);
      req.end();
    });
    const framedCookie = await visitorCookie("iframe");
    check(framedCookie.endsWith("; HttpOnly; Secure; SameSite=None; Partitioned"), "the visitor cookie set for a frame is partitioned", framedCookie);
    const topCookie = await visitorCookie("document");
    check(topCookie.endsWith("; HttpOnly; SameSite=Lax"), "the visitor cookie set top-level is SameSite=Lax", topCookie);

    // A private clax framed by a clax it shares to: its frame gets the
    // sign-in page (the live root's framing, its state in a partitioned
    // cookie); the owner's top-level tab gets a code handed to the site's
    // hand-back page; the frame redeems it beside its own state, and a code
    // that does not redeem lands back on the sign-in page when the
    // redemption names it (signin=frame), and is sent to sign in otherwise.
    const hidden = await made("Tide private", { frame: { share: [embedder.id] } });
    const nav = (url, headers = {}) => new Promise((resolve, reject) => {
      const u = new URL(url);
      const req = request({ host: u.hostname, port: u.port, path: u.pathname + u.search, headers: { host: u.host, "sec-fetch-mode": "navigate", "sec-fetch-dest": "iframe", ...headers } }, (res) => {
        let text = "";
        res.setEncoding("utf8");
        res.on("data", (c) => { text += c; });
        res.on("end", () => resolve({ status: res.statusCode, headers: res.headers, cookies: [res.headers["set-cookie"] ?? []].flat(), text }));
      });
      req.on("error", reject);
      req.end();
    });
    const NONCE_PAGE = /^default-src 'none'; script-src 'nonce-([^']+)'; style-src 'nonce-\1'; base-uri 'none'; form-action 'none'; /;
    const signinPage = await nav(`${siteOf(hidden.id)}/`);
    const signinCsp = signinPage.headers["content-security-policy"] ?? "";
    check(
      signinPage.status === 200 && NONCE_PAGE.test(signinCsp) && signinCsp.endsWith(`; ${SHELL} ${siteOf(hidden.id).replace(hidden.id, embedder.id)}`),
      "a private clax's framed root without a session is the sign-in page, framed as its live root",
      { status: signinPage.status, csp: signinCsp },
    );
    const stateCookie = signinPage.cookies.find((c) => c.startsWith("clax_site_state=")) ?? "";
    check(stateCookie.endsWith("; Secure; SameSite=None; Partitioned"), "the sign-in page's state cookie is partitioned", signinPage.cookies);
    const frameState = stateCookie.slice("clax_site_state=".length).split(";")[0];
    const button = /const U="([^"]+)"/.exec(signinPage.text)?.[1] ?? "";
    check(
      signinPage.text.includes(">Sign in to view</button>") && signinPage.text.includes("rel=\"noopener\">Open in a tab</a>") && !signinPage.text.includes("Tide private")
        && button.startsWith(`${origin}/site-signin?`) && button.endsWith(`&state=${frameState}&frame=1`),
      "the sign-in page offers the tab and the link, and says nothing of the clax",
      { button, frameState },
    );
    const tabbed = await ada.request.get(button, { maxRedirects: 0 });
    const handBack = tabbed.headers().location ?? "";
    check(tabbed.status() === 302 && handBack.startsWith(`${siteOf(hidden.id)}/_clax/session/hand-back?code=`), "the owner's tab gets a code for the site's hand-back page", { status: tabbed.status(), handBack });
    const frameCode = new URL(handBack).searchParams.get("code");
    const handed = await nav(handBack, { "sec-fetch-dest": "document" });
    check(
      handed.status === 200 && (handed.headers["content-security-policy"] ?? "").endsWith("; frame-ancestors 'none'") && handed.headers["cache-control"] === "no-store"
        && handed.headers["referrer-policy"] === "no-referrer" && handed.text.includes(`opener.postMessage({"code":"${frameCode}","next":"/","type":"clax:site-code"},location.origin)`)
        && handed.text.includes(`e.source===opener&&e.origin===location.origin&&e.data&&e.data.type==="clax:site-code-taken")close()`) && handed.text.split("close()").length === 2,
      "the hand-back page posts the code to its opener at its own origin alone, and closes only on its acknowledgement",
      { status: handed.status, headers: handed.headers },
    );
    check(
      signinPage.text.includes(`e.source.postMessage({type:"clax:site-code-taken"},location.origin);location.replace(`) && signinPage.text.includes(`signin:"frame"}))`),
      "the sign-in page acknowledges the code to the tab, then redeems it naming itself",
    );
    const redeemed = await nav(`${siteOf(hidden.id)}/_clax/session?code=${frameCode}&next=%2F&signin=frame`, { cookie: `clax_site_state=${frameState}` });
    const frameSession = redeemed.cookies.find((c) => c.startsWith("clax_site=")) ?? "";
    check(redeemed.status === 302 && frameSession.includes("; Partitioned"), "the frame redeems the code beside its own state", { status: redeemed.status, cookies: redeemed.cookies });
    const signedIn = await nav(`${siteOf(hidden.id)}/`, { cookie: frameSession.split(";")[0] });
    check(signedIn.status === 200 && signedIn.text.includes("<h1>Tide private</h1>"), "the framed clax renders signed in", signedIn.status);
    const reused = await nav(`${siteOf(hidden.id)}/_clax/session?code=${frameCode}&next=%2F&signin=frame`, { cookie: `clax_site_state=${frameState}` });
    check(reused.status === 200 && reused.text.includes(">Sign in to view</button>") && !reused.cookies.some((c) => c.startsWith("clax_site=")), "a code that does not redeem lands back on the sign-in page", reused.status);
    const unmarked = await nav(`${siteOf(hidden.id)}/_clax/session?code=${frameCode}&next=%2F`, { cookie: `clax_site_state=${frameState}` });
    check(
      unmarked.status === 302 && (unmarked.headers.location ?? "").startsWith(`${origin}/site-signin?`) && !unmarked.cookies.some((c) => c.startsWith("clax_site=")),
      "a failed redemption that does not name the sign-in page (the shell's own) is sent to sign in as before",
      { status: unmarked.status, location: unmarked.headers.location },
    );

    // Deleting the artifact erases its object.
    await api(origin, `/api/artifacts/${notes.id}`, { method: "DELETE" });
    await until("the deleted artifact's object is erased", async () => (await probe(notes.id)).object_store === false);
    check(true, "deleting an artifact erases its object's store");

    // The owner shares the page by link, for comments; a guest names themselves and comments.
    await ada.goto(`${origin}/settings/sharing`);
    await ada.getByRole("combobox", { name: "Page to share" }).selectOption({ label: "Tide tables" });
    await ada.getByRole("combobox", { name: "What its link allows" }).selectOption("commenter");
    await ada.getByRole("button", { name: "Share by link" }).click();
    await ada.locator(".hosted-links .line", { hasText: "Tide tables" }).waitFor({ timeout: HANG_MS });
    const mia = await newPage(browser, "mia");
    pages.push(mia);
    const miaLive = watchLive(mia);
    await mia.goto(`${origin}/a/${id}`);
    const mf = await contentFrame(mia, id, 1);
    check(
      (await postThread(mia, id, "before a name")).code === "guest_name_required",
      "a visitor with the link must give a name to comment",
    );
    await setName(mia, "Mia");
    await comment(mia, "Add the moon phase.");
    check(true, "the guest comments");

    const adaLive = watchLive(ada);
    await ada.goto(`${origin}/a/${id}`);
    const af2 = await contentFrame(ada, id, 1);
    await threads(ada);
    await ada.locator(".thread-card", { hasText: "Add the moon phase." }).waitFor({ timeout: HANG_MS });
    check(true, "the owner sees the guest's comment");
    await shot(ada, "owner-view");

    // Live pointers, both ways, over the live sockets.
    // Who each is, as their live socket's welcome names them.
    const welcomed = (seen) =>
      until("a live socket's welcome", () =>
        seen.frames.map((f) => { try { return JSON.parse(f); } catch { return null; } }).filter((j) => j?.t === "welcome").pop()?.person_id,
      );
    const adaId = await welcomed(adaLive);
    const miaId = await welcomed(miaLive);
    const pointerFrom = (seen, person) =>
      seen.frames.some((f) => {
        try {
          const j = JSON.parse(f);
          return j.t === "live" && j.senders.some((s) => s.person_id === person && s.cursor);
        } catch {
          return false;
        }
      });
    const wave = async (page, frame) => {
      const box = await page.locator("iframe.frame").boundingBox();
      const r = await frame.evaluate(() => {
        const b = document.querySelector("#p").getBoundingClientRect();
        return { x: b.x, y: b.y, h: b.height };
      });
      await page.mouse.move(box.x + r.x + 30, box.y + r.y + r.h / 2);
      await page.mouse.move(box.x + r.x + 34, box.y + r.y + r.h / 2);
    };
    const sockets = () => ({ ada: { opened: adaLive.opened, open: adaLive.open, last: adaLive.frames.slice(-2) }, mia: { opened: miaLive.opened, open: miaLive.open, last: miaLive.frames.slice(-2) }, miaId });
    await until("the guest's pointer reaches the owner's live socket", async () => {
      await wave(mia, mf);
      if (pointerFrom(adaLive, miaId)) return true;
      throw new Error(JSON.stringify(sockets()));
    });
    check(true, "the guest's pointer reaches the owner over the live socket");
    await until("the owner's pointer reaches the guest's live socket", async () => {
      await wave(ada, af2);
      return pointerFrom(miaLive, adaId);
    });
    check(true, "the owner's pointer reaches the guest over the live socket");
    await until("the owner's page draws the guest's arrow", () =>
      af2.evaluate(() => (document.querySelector("clax-live")?.shadowRoot?.querySelectorAll(".c").length ?? 0) > 0),
    );
    check(true, "the owner's page draws the guest's pointer, through the bridge in its frame");
    await shot(ada, "live-pointer");

    // Sam, beyond the one seat (the guest holds it, the owner's is reserved).
    const samLive = watchLive(sam);
    await sam.goto(`${origin}/a/${id}`);
    await sam.locator(".banner.spectate").waitFor({ timeout: HANG_MS });
    check(true, "Sam is a spectator: the one seat is the guest's");
    await shot(sam, "spectator");
    await until("a spectator's live socket closes", () => samLive.open === 0);
    check(!samLive.frames.some((f) => f.includes("\"welcome\"")), "a spectator holds no live socket: it is closed unwelcomed", samLive);
    const refused = await postThread(sam, id, "a spectator's comment");
    check(refused.status === 403 && refused.code === "spectator", "a spectator's comment is refused", refused);
    const snap = await api(origin, `/api/artifacts/${id}/snapshot`);
    check(snap.seats_free === 0, "the snapshot counts no free seat", snap.seats_free);

    // Room sockets on a site host, opened by the page itself through its
    // site session: Sam's (shared the board) and the owner's. They survive
    // the wake below, and Sam's closes once the share is removed.
    const { artifact: board } = await api(origin, "/api/artifacts", {
      method: "POST",
      body: JSON.stringify({ contract: "clax@1.0", title: "Tide board", capabilities: { room: {} }, files: { "index.html": { content: "<title>Tide board</title><main><h2>Tide board</h2></main>", encoding: "utf8" } } }),
    });
    const samMe = await call(laptop, "GET", "/api/hosted/me");
    const shared = await call(ada, "PUT", `/api/hosted/artifacts/${board.id}/shares`, { person: samMe.body?.person?.public_id, access: "viewer" });
    check(shared.status === 200 && shared.body?.share?.id, "the owner shares a room board with Sam", shared);
    const openRoom = async (ctx, peer) => {
      const p = await ctx.newPage();
      pages.push(p);
      await p.goto(`${siteOf(board.id)}/`);
      await p.locator("h2", { hasText: "Tide board" }).waitFor({ timeout: HANG_MS });
      await p.evaluate((label) => {
        const room = { frames: [], closed: null, acks: 0 };
        const ws = new WebSocket(`${location.origin.replace(/^http/, "ws")}/_clax/api/room?peer=${label}`);
        ws.onmessage = (e) => {
          room.frames.push(String(e.data));
          if (JSON.parse(e.data).t === "ack") room.acks += 1;
        };
        ws.onclose = (e) => (room.closed = { code: e.code, reason: e.reason });
        window.__room = room;
        window.__ws = ws;
      }, peer);
      return p;
    };
    const welcomes = (p) => p.evaluate(() => window.__room.frames.filter((f) => JSON.parse(f).t === "welcome").length);
    const roomState = (p) => p.evaluate(() => ({ closed: window.__room.closed, frames: window.__room.frames.slice(-3) }));
    const samRoom = await openRoom(laptop.context(), "0000000000000sam");
    const adaRoom = await openRoom(ada.context(), "0000000000000ada");
    for (const [who, p] of [["Sam's", samRoom], ["the owner's", adaRoom]]) {
      await until(`${who} site room socket's welcome`, async () => (await welcomes(p)) === 1);
    }
    check(true, "Sam's and the owner's pages open room sockets on the board's site");
    // A join the socket sends is acked: it is open.
    const joined = async (p, what) => {
      const before = await p.evaluate(() => window.__room.acks);
      await p.evaluate((n) => window.__ws.send(JSON.stringify({ t: "join", id: n, room: "probe" })), before + 1);
      await until(what, async () => {
        const s = await roomState(p);
        if (s.closed) throw new Error(`closed: ${JSON.stringify(s)}`);
        return (await p.evaluate(() => window.__room.acks)) > before;
      });
    };
    const siteRooms = { board, share: shared.body.share.id, samRoom, adaRoom, welcomes, roomState, joined };

    // A simulated wake: the server built anew on the same storage.
    const hib = await fetch(`${origin}/_worker/hibernate`, { method: "POST", headers: { authorization: `Bearer ${TOKEN}` } });
    check(hib.status === 200, "the server is rebuilt on the same storage", hib.status);
    const afterWake = await postThread(sam, id, "straight after the wake");
    check(
      afterWake.status === 403 && afterWake.code === "spectator",
      "after the wake the guest's seat is still held: Sam is still a spectator",
      afterWake,
    );
    const snap2 = await api(origin, `/api/artifacts/${id}/snapshot`);
    check(snap2.seats_free === 0, "after the wake the snapshot still counts no free seat", snap2.seats_free);
    const miaAfter = await postThread(mia, id, "Still here after the wake.");
    check(miaAfter.status === 201, "after the wake the seated guest still comments", miaAfter);
    await ada.locator(".thread-card", { hasText: "Still here after the wake." }).waitFor({ timeout: HANG_MS });
    check(true, "after the wake the guest's comment reaches the owner live");
    const presence = await api(origin, `/api/artifacts/${id}/presence`);
    const people = (presence.people ?? presence.presence ?? []).map((p) => p.public_id);
    check(people.includes(miaId) && people.includes(adaId), "after the wake presence still lists the owner and the guest", presence);
    // The live sockets are the artifact's shell object's, which the
    // instance's wake leaves alone: it loses what they carried here, as its
    // own wake from hibernation would. Any pointer of the guest's the owner
    // hears from here on came through sockets it decided and welcomed again.
    const woken = adaLive.frames.length;
    const forgot = await fetch(`${origin}/_worker/clax-shell/${id}/forget`, { method: "POST" });
    check(forgot.status === 204, "the artifact's shell object forgets what its live sockets carried", forgot.status);
    await until("the woken live sockets carry pointers again", async () => {
      await wave(mia, mf);
      const since = adaLive.frames.slice(woken);
      return since.some((f) => f.includes('"welcome"')) && since.some((f) => f.includes(miaId) && f.includes("cursor"));
    });
    check(true, "after the shell object's wake the owner's live socket is welcomed again and the guest's pointer still reaches the owner");

    {
      const { board, share, samRoom, adaRoom, welcomes, roomState, joined } = siteRooms;
      // They are the board's own object's, which the instance's wake
      // leaves as they were: open, welcomed once.
      const welcomed = 1;
      for (const [who, p] of [["Sam's", samRoom], ["the owner's", adaRoom]]) {
        await until(`${who} site room socket stays open after the wake`, async () => {
          const s = await roomState(p);
          if (s.closed) throw new Error(`closed: ${JSON.stringify(s)}`);
          return (await welcomes(p)) === welcomed;
        });
        await joined(p, `${who} site room socket answers after the wake`);
      }
      check(true, "after the instance's wake the site room sockets, the board's own object's, stay open and answer");
      const removed = await call(ada, "DELETE", `/api/hosted/artifacts/${board.id}/shares/${share}`);
      check(removed.status === 200, "the owner removes Sam's share of the board", removed);
      const gone = await until("Sam's site room socket closes", async () => (await roomState(samRoom)).closed);
      check(gone.code === 4403 && gone.reason === "revoked", "removing the share closes Sam's site room socket, revoked", gone);
      await joined(adaRoom, "the owner's site room socket answers after the share is removed");
      check(true, "the owner's site room socket stays open");
    }

    // Site analytics, on the world-open site (no browser has loaded its
    // page yet): a visit counted with Cloudflare's country, never the
    // visitor's own header, written by the alarm and read after a wake.
    const marked = await raw(`${openHost}/`);
    check(marked.status === 200 && /<script[^>]*data-count="1"[^>]*><\/script>/.test(marked.text), "a world-open site's page is served marked for counting", marked.text.slice(0, 400));
    const visitor = await browser.newContext({
      // Headless Chromium names itself, and a headless browser is not counted.
      userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
      extraHTTPHeaders: { "cf-ipcountry": "ZZ" },
    });
    const seen = await visitor.newPage();
    pages.push(seen);
    const reported = seen.waitForResponse((r) => new URL(r.url()).pathname === "/_clax/api/analytics" && r.request().method() === "POST", { timeout: HANG_MS });
    await seen.goto(`${openHost}/`);
    check((await reported).status() === 204, "the page's bridge reports the view to its own site through the Worker", (await reported).status());
    const stats = () => api(origin, `/api/artifacts/${openSite.id}/analytics`);
    const counted = await until("the view is counted", async () => {
      const r = await stats();
      return r.totals?.views === 1 && r;
    });
    const country = counted.countries?.[0]?.value;
    check(
      counted.totals.visitors === 1 && counted.countries.length === 1 && /^[A-Z][A-Z0-9]$/.test(country) && country !== "ZZ",
      `the view counts once, its country workerd's request.cf names (${country}), not the one the visitor sent`,
      counted,
    );
    check(counted.devices?.[0]?.value === "desktop" && counted.pages?.[0]?.value === "index.html", "the view's device and page are counted", counted);
    // No request writes a batch here but a view's (none follows) and a
    // server's first event (long past): the alarm does.
    const alarmNow = () => api(origin, `/_worker/alarm?artifact=${openSite.id}`);
    const after = await until("the alarm writes the batch", async () => {
      const a = await alarmNow();
      return a.views_pending === 0 && a;
    });
    const midnight = Math.floor(after.now / 86_400_000 + 1) * 86_400_000;
    check(after.alarm !== null && after.alarm <= Math.max(midnight, after.now + 5_000) + 1_000, "the alarm is then set no later than the UTC day's rollover", { after, midnight });
    const rebuilt = await fetch(`${origin}/_worker/hibernate`, { method: "POST", headers: bearer });
    check(rebuilt.status === 200, "the server is rebuilt again, the views in memory dropped", rebuilt.status);
    const kept = await stats();
    check(kept.totals?.views === 1 && kept.totals?.visitors === 1 && kept.countries?.[0]?.value === country, "the read route answers the view from the store after the wake: the batch was written", kept);

    const health = await fetch(`${origin}/healthz`).then((r) => r.json());
    summary.ok = true;
    summary.version = health.version;
    console.log(JSON.stringify(summary));
  } catch (e) {
    for (const [i, p] of pages.entries()) await p.screenshot({ path: join(dir, `failure-${i}.png`) }).catch(() => {});
    throw e;
  } finally {
    await cleanup();
  }
}

main().catch((e) => {
  console.error(e instanceof Error ? e.message : e);
  process.exit(1);
});
