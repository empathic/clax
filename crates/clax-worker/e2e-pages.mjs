// The `bot` capability on the Worker as a hosted Clax (HOSTED=1), end to
// end under `wrangler dev --local` in browsers: a clax's page, open in its
// maker's Clax on the clax's site host, answers its pack's page operations
// and starts the pack's agent, whose runs the instance's alarm drives
// against a scripted Messages API on 127.0.0.1. It checks that
//
// - a pack is current once its version is published (no approval); the
//   `bot` capability is approved by the page's maker;
// - `claude.use("bot")` resolves on the maker's page, `bot.serve` registers
//   its handlers, and `bot.start` starts the pack's agent, whose script
//   asks the page for the selection (a held `serve` the object answers)
//   and finishes with it; the run reads through
//   `GET /api/artifacts/<id>/agent-runs/<run>`;
// - a run whose call waits (`board.ask`, tagged `@waits`) parks while the
//   page's handler runs; the object is rebuilt on its storage
//   (POST /_worker/hibernate), and then, for a second such call, wrangler
//   is killed and started again on the same state: each time the page's
//   bridge meets `unknown_registration`, registers again, its registration
//   takes over the call, and the handler's answer reaches the run, which
//   finishes: the handler ran once a call, and the script was answered once;
// - with the page closed and nothing asked of the instance, the alarm is
//   set no later than the pages' hub's next wake (GET /_worker/alarm's
//   `pages`);
// - a second person the clax is shared with to edit gets no `bot`, and is
//   refused registering, serving the maker's registration, starting on it,
//   and reading or cancelling the maker's run (403 `owner_only`); on a clax
//   that person made, they get `bot`, and the instance's owner, who did not
//   make it, is refused the same way; a visitor of the site opened to the
//   world likewise, and no agent run is read on the public host without a
//   credential.
//
// Prints one line per check and a JSON summary; exits non-zero on the first
// failure. `node e2e-pages.mjs --no-build` skips the build.

import { mkdirSync } from "node:fs";
import { createServer } from "node:http";
import { randomBytes } from "node:crypto";
import { createRequire } from "node:module";
import { join } from "node:path";
import { HANG_MS, HERE, STATE, build, frameAt, freePort, pruneRuns, start, until, writeConfig } from "./harness.mjs";

const require = createRequire(join(HERE, "../../web/package.json"));
const { chromium } = require("@playwright/test");

const ROOT = join(STATE, "e2e-pages");
const TOKEN = "e2e-pages-token-" + randomBytes(16).toString("hex");
const SECRET = "e2e pages setup secret " + randomBytes(8).toString("hex");
const KEK = randomBytes(32).toString("hex");
const KEY = "sk-ant-api03-WORKERPAGESKEY-wxyz";

function check(ok, what, detail) {
  if (!ok) throw new Error(`FAIL ${what}: ${JSON.stringify(detail)?.slice(0, 1500)}`);
  console.log(`ok   ${what}`);
}

/** The owner token's call: status and body. */
async function call(base, method, path, body) {
  const headers = { authorization: `Bearer ${TOKEN}` };
  if (body !== undefined) headers["content-type"] = "application/json";
  const res = await fetch(`${base}${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await res.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = { text };
  }
  return { status: res.status, json };
}

async function ok(base, method, path, body) {
  const r = await call(base, method, path, body);
  if (r.status >= 300) throw new Error(`${method} ${path}: ${r.status} ${JSON.stringify(r.json)}`);
  return r.json;
}

/** The board pack: one operation the page answers at once, one it answers
 * when the viewer has (`@waits`), and an agent that holds both. No library. */
const SURFACE = [
  "/** A board for tests. */",
  "declare const board: {",
  "  /** The IDs of the cards the viewer has selected now. @read */",
  "  selection(): Promise<string[]>;",
  "  /** Asks the viewer in the page. @read @waits */",
  "  ask(question: string): Promise<string>;",
  "};",
  "interface Kinds {",
  "  /** Picks cards. @allow board.* */",
  "  task(request: Task): Outcome;",
  "}",
  "interface Task { ask: string }",
  "interface Outcome { summary: string; picked: string[] }",
  "",
].join("\n");

const PAGE = `<!doctype html><html><head><title>Board</title></head><body>
<ul><li class="selected" data-id="c1">Spec</li><li data-id="c2">Tests</li></ul>
<button id="pick">Pick</button> <button id="askme">Ask me</button>
<output id="out">loading</output> <output id="asked">0</output>
<script type="module">
const out = document.getElementById("out");
const asked = document.getElementById("asked");
const bot = await claude.use("bot");
if (!bot) { out.textContent = "no bot"; } else try {
  await bot.serve({
    "board.selection": () => [...document.querySelectorAll(".selected")].map(e => e.dataset.id),
    "board.ask": () => {
      asked.textContent = String(Number(asked.textContent) + 1);
      return new Promise(r => { window.answerAsk = r; });
    },
  });
  out.textContent = "ready";
  document.getElementById("pick").onclick = async () => {
    const run = await bot.start("board/picker", { ask: "Pick" });
    window.picking = run.id;
    try { out.textContent = "picked " + (await run.done).picked.join(","); }
    catch (e) { out.textContent = "ended " + e.code; }
  };
  document.getElementById("askme").onclick = async () => {
    const run = await bot.start("board/picker", { ask: "Ask me" });
    window.asking = run.id;
  };
} catch (e) { out.textContent = "failed " + e.code; }
</script></body></html>`;

const FILES = {
  "clax.json": JSON.stringify({ capabilities: { bot: {} }, bot: { packs: ["board"] } }),
  "packs/board/pack.json": JSON.stringify({ clax_pack: "1.0", page: ["selection"] }),
  "packs/board/surface.d.ts": SURFACE,
  "packs/board/agents/picker.json": JSON.stringify({ kind: "task", allow: ["board.selection", "board.ask"], model: "quick", words: "You pick the cards." }),
  "index.html": PAGE,
};

// ---------------------------------------------------------------------------
// The scripted Messages API
// ---------------------------------------------------------------------------

/** One turn that runs `code`, then one that finishes with what it
 * returned (the tool result the request carries back). */
function turn(marker, body, code) {
  const turns = body.messages.filter((m) => m.role === "assistant").length;
  if (turns === 0) {
    return { marker, blocks: [{ type: "tool_use", id: `tu_${marker}_1`, name: "run_script", input: { title: marker, code } }], stop: "tool_use" };
  }
  const text = JSON.stringify(body.messages.at(-1));
  const picked = ["c1", "c2"].filter((c) => text.includes(c));
  return { marker, blocks: [{ type: "tool_use", id: `tu_${marker}_2`, name: "finish", input: { summary: `Picked ${picked.join(", ")}.`, picked } }], stop: "tool_use" };
}

function plan(body) {
  const text = JSON.stringify(body.messages);
  if (text.includes("Ask me")) return turn("ask", body, 'return await clax.board.ask("Which card?");');
  return turn("pick", body, "return await clax.board.selection();");
}

/** `POST /v1/messages`, each answered by `plan(body)` as a whole streamed
 * turn; every request kept with its marker. */
function fakeMessages() {
  const seen = [];
  const server = createServer((req, res) => {
    if (req.method !== "POST" || req.url !== "/v1/messages") {
      res.writeHead(404).end();
      return;
    }
    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = JSON.parse(raw);
      const p = plan(body);
      seen.push({ marker: p.marker, body });
      res.writeHead(200, { "content-type": "text/event-stream" });
      const ev = (name, data) => res.write(`event: ${name}\ndata: ${JSON.stringify({ type: name, ...data })}\n\n`);
      ev("message_start", {
        message: { id: `msg_${seen.length}`, type: "message", role: "assistant", model: body.model, content: [],
          usage: { input_tokens: 500, cache_read_input_tokens: 0, cache_creation_input_tokens: 0, output_tokens: 1 } },
      });
      p.blocks.forEach((b, i) => {
        ev("content_block_start", { index: i, content_block: { type: "tool_use", id: b.id, name: b.name, input: {} } });
        ev("content_block_delta", { index: i, delta: { type: "input_json_delta", partial_json: JSON.stringify(b.input) } });
        ev("content_block_stop", { index: i });
      });
      ev("message_delta", { delta: { stop_reason: p.stop, stop_sequence: null }, usage: { output_tokens: 20 } });
      ev("message_stop", {});
      res.end();
    });
  });
  return new Promise((done, fail) => {
    server.once("error", fail);
    server.listen(0, "127.0.0.1", () => {
      const a = server.address();
      done({
        base: `http://127.0.0.1:${a.port}`,
        seen,
        close: () => new Promise((d) => { server.closeAllConnections(); server.close(() => d()); }),
      });
    });
  });
}

// ---------------------------------------------------------------------------

/** A browser of its own. */
async function newPage(browser, name) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const p = await ctx.newPage();
  p.on("pageerror", (e) => console.log(`     [${name} error] ${e.message}`));
  return p;
}

/** A same-origin JSON call from `frame`: its status and error code. */
async function frameCall(frame, method, path, body) {
  return frame.evaluate(async ([m, url, b]) => {
    const r = await fetch(url, { method: m, headers: { "content-type": "application/json" }, body: b === undefined ? undefined : JSON.stringify(b) });
    const j = await r.json().catch(() => null);
    return { status: r.status, code: j?.error?.code ?? null };
  }, [method, path, body]);
}

/** Agent run `rid` of `aid`, as the owner token reads it. */
async function agentRun(base, aid, rid) {
  return (await ok(base, "GET", `/api/artifacts/${aid}/agent-runs/${rid}`)).run;
}

/** Waits until run `rid` of `aid` has ended; answers it. */
function ended(base, aid, rid) {
  return until(`run ${rid} ends`, async () => {
    const r = await agentRun(base, aid, rid);
    return ["finished", "failed", "gave_up", "stopped"].includes(r.status) ? r : undefined;
  });
}

/** `p`'s browser's same-origin JSON call on the public origin: status and body. */
async function browserCall(p, method, path, body) {
  return p.evaluate(async ([m, url, b]) => {
    const r = await fetch(url, { method: m, headers: { "content-type": "application/json" }, body: b === undefined ? undefined : JSON.stringify(b) });
    return { status: r.status, body: await r.json().catch(() => null) };
  }, [method, path, body]);
}

/** Approves `aid`'s pending capabilities in `p`'s browser (whoever answers for it). */
async function approveCapabilities(p, aid) {
  const got = await browserCall(p, "GET", `/api/artifacts/${aid}`);
  const pending = got.body?.artifact?.pending_capabilities;
  const r = await browserCall(p, "PUT", `/api/artifacts/${aid}/capability-approval`, { version: pending.version, declaration_sha256: pending.declaration_sha256 });
  if (r.status !== 200) throw new Error(`approving ${aid}'s capabilities: ${r.status} ${JSON.stringify(r.body)}`);
}

/** The frame of `aid`'s first version in `p`, opened in the shell. */
async function openPage(p, origin, aid) {
  await p.goto(`${origin}/a/${aid}`);
  const frame = await frameAt(p, new RegExp(`^http://${aid}\\.localhost:\\d+/(_clax/v/1/)?([?#].*)?$`));
  const out = frame.locator("#out");
  await out.filter({ hasText: /^(ready|no bot|failed .*)$/ }).waitFor({ timeout: HANG_MS });
  return { frame, out: (await out.textContent()) ?? "" };
}

/** The refusals of the clax's `bot` routes to a caller its site admits but
 * the server does not answer for, from `frame`: registering, serving the
 * registration `reg`, and reading and cancelling the run `rid`. */
async function refusedAll(frame, reg, rid) {
  const calls = [
    ["POST", "/_clax/api/bot/pages", { pack: "board", operations: ["board.selection"] }],
    ["POST", `/_clax/api/bot/pages/${reg}/serve`, { wait_ms: 0 }],
    ["POST", "/_clax/api/bot/runs", { agent: "board/picker", request: { ask: "Pick" }, registration: reg }],
    ["GET", `/_clax/api/bot/runs/${rid}`],
    ["POST", `/_clax/api/bot/runs/${rid}/cancel`, {}],
  ];
  const out = [];
  for (const [m, path, body] of calls) out.push({ path, ...(await frameCall(frame, m, path, body)) });
  return out;
}

async function main() {
  await build();
  pruneRuns(ROOT, 3);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const port = await freePort();
  const origin = `http://localhost:${port}`;
  const siteOf = (aid) => `http://${aid}.localhost:${port}`;
  const fake = await fakeMessages();
  const config = writeConfig(dir, {
    HOSTED: "1",
    PUBLIC_ORIGIN: origin,
    SITE_DOMAIN: "localhost",
    SETUP_SECRET: SECRET,
    CLAX_TOKEN: TOKEN,
    CLAX_KEK: KEK,
    CLAX_TEST_ROUTES: "1",
    CLAX_TEST_LOOPBACK_PROVIDER: "1",
  });
  const browser = await chromium.launch();
  let w;
  const cleanup = async () => {
    await browser.close().catch(() => {});
    if (w) await w.stop();
    await fake.close();
  };
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => void cleanup().then(() => process.exit(130)));
  const summary = { ok: false, dir };
  try {
    w = await start(dir, config, 1, port);
    await ok(origin, "PUT", "/api/admin/provider", { base_url: fake.base });
    await ok(origin, "PUT", "/api/admin/provider/key", { key: KEY });
    const files = Object.fromEntries(Object.entries(FILES).map(([p, t]) => [p, { content: t, encoding: "utf8" }]));
    const { artifact } = await ok(origin, "POST", "/api/artifacts", { title: "Board", files });
    const aid = artifact.id;
    const packs = await ok(origin, "GET", `/api/artifacts/${aid}/packs`);
    check(packs.packs?.[0]?.name === "board" && packs.packs[0].current === true, "the board pack is current once published", packs);

    // The owner sets up with the secret; the owner token's artifact is theirs.
    const ada = await newPage(browser, "ada");
    await ada.goto(`${origin}/setup?secret=${encodeURIComponent(SECRET)}`);
    await ada.getByLabel("Your name").fill("Ada");
    await ada.getByRole("button", { name: "Create the first person" }).click();
    await ada.waitForURL(`${origin}/`);
    await approveCapabilities(ada, aid);
    const registrations = [];
    ada.on("request", (r) => {
      if (r.method() === "POST" && new URL(r.url()).pathname === "/_clax/api/bot/pages") registrations.push(r.url());
    });
    const { frame, out: first } = await openPage(ada, origin, aid);
    check(first === "ready", "the maker's page gets bot on the Worker, and serves its handlers", first);
    const out = frame.locator("#out");

    // A page operation answered at once: the run asks, the page answers.
    await frame.locator("#pick").click();
    await out.filter({ hasText: /^(picked|ended)/ }).waitFor({ timeout: HANG_MS });
    check((await out.textContent()) === "picked c1", "bot.start's run asks the page for the selection and finishes with it", await out.textContent());
    const picking = await frame.evaluate(() => window.picking);
    const runA = await agentRun(origin, aid, picking);
    check(runA.status === "finished", "the agent run reads finished through the agent-run route", runA.status);
    const pickTurns = fake.seen.filter((s) => s.marker === "pick");
    check(pickTurns.length === 2 && JSON.stringify(pickTurns[1].body.messages.at(-1)).includes("c1"), "the run's script was answered the page's selection", pickTurns.length);
    const reg = await frame.evaluate((key) => sessionStorage.getItem(key), "clax:bot:registration:board");
    check(typeof reg === "string" && reg.length === 32, "the page keeps its registration", reg);

    // A call that waits, across a simulated wake: the run parks while the
    // page's handler runs, the object is rebuilt on its storage, the page
    // registers again and answers.
    await frame.locator("#askme").click();
    await until("the page's handler is asked", async () => ((await frame.locator("#asked").textContent()) === "1" ? true : undefined));
    const asking = await frame.evaluate(() => window.asking);
    await until("the run parks on the call that waits", async () => ((await agentRun(origin, aid, asking)).status === "parked" ? true : undefined));
    check(true, "a run whose page call waits parks while the page has not answered");
    let before = registrations.length;
    const rebuilt = await call(origin, "POST", "/_worker/hibernate");
    check(rebuilt.status === 200, "the object is rebuilt on its storage", rebuilt);
    await frame.evaluate(() => window.answerAsk("c2"));
    let r = await ended(origin, aid, asking);
    check(r.status === "finished", "after the wake the page registers again and its answer reaches the run, which finishes", r.status);
    check(registrations.length > before, "the page's bridge registered again after the wake", { before, after: registrations.length });
    check((await frame.locator("#asked").textContent()) === "1", "the page's handler ran once");
    let askTurns = fake.seen.filter((s) => s.marker === "ask");
    check(askTurns.length === 2 && JSON.stringify(askTurns[1].body.messages.at(-1)).includes("c2"), "the run's script was answered the page's answer, once", askTurns.length);

    // A real eviction: wrangler is killed while the call waits on the open
    // page and started again on the same state and port.
    await frame.locator("#askme").click();
    await until("the page's handler is asked again", async () => ((await frame.locator("#asked").textContent()) === "2" ? true : undefined));
    const asking2 = await frame.evaluate(() => window.asking);
    await until("the second run parks", async () => ((await agentRun(origin, aid, asking2)).status === "parked" ? true : undefined));
    before = registrations.length;
    await w.stop();
    w = await start(dir, config, 2, port);
    await frame.evaluate(() => window.answerAsk("c1"));
    r = await ended(origin, aid, asking2);
    check(r.status === "finished", "after wrangler is killed and started again, the page registers again and its answer reaches the run", r.status);
    check(registrations.length > before, "the page's bridge registered again after the restart", { before, after: registrations.length });
    check((await frame.locator("#asked").textContent()) === "2", "the page's handler ran once for that call");
    askTurns = fake.seen.filter((s) => s.marker === "ask");
    check(askTurns.length === 4 && JSON.stringify(askTurns[3].body.messages.at(-1)).includes("c1"), "the restarted run's script was answered the page's answer, once", askTurns.length);

    // The page closed, nothing asked: the alarm waits for the hub's next wake.
    await ada.goto(`${origin}/`);
    const alarm = await until("the alarm is set for the pages' hub", async () => {
      const a = await ok(origin, "GET", "/_worker/alarm");
      return a.pages !== null && a.alarm !== null && a.alarm <= a.pages ? a : undefined;
    });
    check(alarm.alarm <= alarm.pages, "with the page closed the alarm is set no later than the pages' hub's next wake", alarm);

    // A second person, Sam, invited, with the board shared to edit.
    await ada.goto(`${origin}/settings/people`);
    await ada.getByRole("button", { name: "Invite a person" }).click();
    await ada.getByRole("textbox", { name: "Name", exact: true }).fill("Sam");
    await ada.getByRole("button", { name: "Create invite" }).click();
    const join = (await ada.locator(".invite code").textContent()) ?? "";
    const sam = await newPage(browser, "sam");
    await sam.goto(join);
    await sam.getByRole("button", { name: "Join as Sam" }).click();
    await sam.waitForURL(`${origin}/`);
    const samMe = await browserCall(sam, "GET", "/api/hosted/me");
    const samId = samMe.body?.person?.public_id;
    const shared = await browserCall(ada, "PUT", `/api/hosted/artifacts/${aid}/shares`, { person: samId, access: "editor" });
    check(shared.status === 200, "Ada shares the board with Sam to edit", shared);
    const samOnAda = await openPage(sam, origin, aid);
    check(samOnAda.out === "no bot", "a second person's page of the maker's clax gets no bot", samOnAda.out);
    const samRefused = await refusedAll(samOnAda.frame, reg, picking);
    check(samRefused.every((x) => x.status === 403 && x.code === "owner_only"), "a second person may not register for, serve, start on, read or cancel the maker's page calls and runs", samRefused);
    const samRead = await browserCall(sam, "GET", `/api/artifacts/${aid}/agent-runs/${picking}`);
    check(samRead.status !== 200 || samRead.body?.run?.person !== samId, "the maker's agent run is not the second person's", samRead.status);

    // Sam's own clax: Sam is its maker and gets bot; Ada, the instance's
    // owner, does not, there.
    // Sam's agent publishes it, with a token Sam mints and a session it registers.
    const minted = await browserCall(sam, "POST", "/api/hosted/agent-tokens", { label: "pages" });
    check(minted.status === 201, "Sam mints an agent token", minted.status);
    const agentAuth = { authorization: `Bearer ${minted.body.token}`, "content-type": "application/json" };
    const session = await fetch(`${origin}/api/sessions`, { method: "POST", headers: agentAuth, body: JSON.stringify({ harness: "claude", cwd: "" }) }).then((x) => x.json());
    const made = await fetch(`${origin}/api/artifacts`, {
      method: "POST",
      headers: { ...agentAuth, "x-clax-session": session.session.id, "x-clax-session-secret": session.session_secret },
      body: JSON.stringify({ title: "Sam's board", files }),
    }).then(async (x) => ({ status: x.status, body: await x.json() }));
    check(made.status === 201, "Sam's agent publishes a board of Sam's own", made);
    const samAid = made.body.artifact.id;
    await approveCapabilities(sam, samAid);
    const samOwn = await openPage(sam, origin, samAid);
    check(samOwn.out === "ready", "on a hosted Worker the page's maker, a person, gets bot", samOwn.out);
    const samReg = await samOwn.frame.evaluate((key) => sessionStorage.getItem(key), "clax:bot:registration:board");
    const toAda = await browserCall(sam, "PUT", `/api/hosted/artifacts/${samAid}/shares`, { person: (await browserCall(ada, "GET", "/api/hosted/me")).body?.person?.public_id, access: "editor" });
    check(toAda.status === 200, "Sam shares his board with Ada", toAda);
    const adaOnSam = await openPage(ada, origin, samAid);
    check(adaOnSam.out === "no bot", "the instance's owner gets no bot on a clax another person made", adaOnSam.out);
    const adaRefused = await refusedAll(adaOnSam.frame, samReg, picking);
    check(adaRefused.every((x) => x.status === 403 && x.code === "owner_only"), "the instance's owner may not register for, serve or read on another person's clax", adaRefused);

    // A visitor of the site opened to the world: no bot, nothing of the maker's.
    await ok(origin, "PATCH", `/api/artifacts/${aid}`, { site_access: "world" });
    const visitor = await newPage(browser, "visitor");
    await visitor.goto(`${siteOf(aid)}/`);
    const vout = visitor.locator("#out");
    await vout.filter({ hasText: /^(ready|no bot)$/ }).waitFor({ timeout: HANG_MS });
    check((await vout.textContent()) === "no bot", "a visitor's page gets no bot", await vout.textContent());
    const vRefused = await refusedAll(visitor.mainFrame(), reg, picking);
    check(vRefused.every((x) => x.status === 403 && x.code === "owner_only"), "a visitor may not register, serve or read on the clax", vRefused);
    const direct = await fetch(`${origin}/api/artifacts/${aid}/agent-runs/${picking}`);
    check([401, 403, 404].includes(direct.status), "no agent run is read on the public host without a credential", direct.status);
    summary.ok = true;
  } finally {
    await cleanup();
    console.log(JSON.stringify(summary));
  }
}

main().catch((e) => {
  console.error(e.message ?? e);
  process.exit(1);
});
