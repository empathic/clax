// An agent's work on a hosted Clax's artifacts, made by the `clax` binary
// straight to it: the Worker under `wrangler dev --local` (HOSTED=1,
// `http://localhost:<port>` its public origin), with the built `clax`
// (CLAX_TEST_BIN) in a scratch home whose daemon this run starts on a
// free port.
//
// 1. This machine is signed in there by device code, the Worker's first
//    person approving it, and the sign-in is kept in the home as the
//    daemon and the tools keep it (`hosted/<host>/signin.json`, 0600);
// 2. the person makes a page there with New; the MCP shim (`clax mcp
//    --agent claude`) reads it by its URL, publishes a new version by its
//    URL and reads that by its ID, a page it makes with no address stays
//    on this machine, and a second shim (a resumed session) reads the
//    hosted page by its ID alone;
// 3. the person comments on the page and sends the thread: `clax feedback
//    follow --once` prints a line for it, and the shim's comments_read,
//    comments_reply and comments_resolve answer;
// 4. a `wait_for_feedback` call left open answers when a second thread is
//    sent;
// 5. `clax hook stop` blocks the stop with a third thread's comment;
// 6. the person makes a second page with New and sends its brief to the
//    shim's agent, which hears it and publishes that page there;
// 7. once the person revokes the token, the next call says to sign in
//    again and the sign-in is marked refused (or, once the daemon notices,
//    removed); a call by the page's ID alone says so too.
//
// Prints one line per check and a JSON summary; exits non-zero on the
// first failure.
// `node test-direct.mjs --no-build` skips the Worker's build.

import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { HANG_MS, STATE, build, exited, freePort, pruneRuns, start, timeout, until, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "direct-test");
const SECRET = "direct setup secret " + Math.random().toString(36).slice(2);
const HARNESS_SESSION = "direct-test-" + Math.random().toString(36).slice(2);
const BIN = resolve(process.env.CLAX_TEST_BIN ?? join(import.meta.dirname, "../../target/debug/clax"));

const summary = { ok: false, checks: 0 };

/** Runs a command in a shell that ends it with SIGTERM when its stdin
 * closes, so the daemon ends with this process however it ends. */
const HELD = 'exec 3<&0; (cat <&3; kill -TERM $$) >/dev/null 2>&1 & exec "$@" </dev/null 3<&-';

function check(ok, what, detail) {
  summary.checks++;
  if (!ok) throw new Error(`FAIL ${what}: ${JSON.stringify(detail)}`);
  console.log(`ok   ${what}`);
}

/** One request to wrangler on `port`, with exactly `headers` (`Host`
 * included): its status, and the body's text and JSON. */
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

/** A `multipart/form-data` body of text `fields`. */
function multipart(fields) {
  const boundary = `clax-${Math.random().toString(36).slice(2)}`;
  let s = "";
  for (const [name, value] of fields) s += `--${boundary}\r\ncontent-disposition: form-data; name="${name}"\r\n\r\n${value}\r\n`;
  return { body: `${s}--${boundary}--\r\n`, contentType: `multipart/form-data; boundary=${boundary}` };
}

/** This process's environment without what names an agent, a harness or a
 * Clax home, with `extra`. */
function cleanEnv(extra) {
  const env = {};
  for (const [k, v] of Object.entries(process.env)) {
    if (!/^(CLAX_|CLAUDE|CODEX_|GROK_|ANTIGRAVITY_|PI_)/.test(k)) env[k] = v;
  }
  return { ...env, ...extra };
}

/** Every child this run starts, stopped by its PID when the run ends. */
const children = [];

/** `clax args` with `env`: its output so far, a wait for a line matching
 * `re`, and its end (`{status, stdout, stderr}`). */
function clax(args, env, cwd, stdin) {
  const child = spawn(BIN, args, { cwd, env, stdio: [stdin === undefined ? "ignore" : "pipe", "pipe", "pipe"] });
  if (stdin !== undefined) child.stdin.end(stdin);
  children.push(child);
  const out = { stdout: "", stderr: "" };
  child.stdout.on("data", (b) => (out.stdout += b));
  child.stderr.on("data", (b) => (out.stderr += b));
  const what = `clax ${args.join(" ")}`;
  return {
    line: (re) => until(`${what} to print ${re}`, () => (out.stdout + out.stderr).split("\n").find((l) => re.test(l))),
    done: async () => {
      if ((await Promise.race([exited(child), timeout(HANG_MS)])) === "timeout") throw new Error(`${what} did not end; it printed: ${out.stdout}${out.stderr}`);
      return { status: child.exitCode, ...out };
    },
  };
}

/** An MCP client of `clax mcp --agent claude` over stdio. */
class Shim {
  constructor(env, cwd) {
    this.child = spawn(BIN, ["mcp", "--agent", "claude"], { cwd, env, stdio: ["pipe", "pipe", "pipe"] });
    children.push(this.child);
    this.next = 1;
    this.waiting = new Map();
    this.stderr = "";
    this.child.stderr.on("data", (b) => (this.stderr = (this.stderr + b).slice(-4000)));
    createInterface({ input: this.child.stdout }).on("line", (line) => {
      let m;
      try {
        m = JSON.parse(line);
      } catch {
        return;
      }
      this.waiting.get(m.id)?.(m);
      this.waiting.delete(m.id);
    });
  }

  request(method, params) {
    const id = this.next++;
    const answer = new Promise((ok) => this.waiting.set(id, ok));
    this.child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    return Promise.race([answer, timeout(HANG_MS)]).then((m) => {
      if (m === "timeout") throw new Error(`${method} ${params.name ?? ""}: no answer; clax mcp's stderr: ${this.stderr}`);
      return m;
    });
  }

  async connect() {
    await this.request("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "direct-test", version: "1.0.0" } });
    this.child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
  }

  /** A tool's result: its text, that text as JSON (`{}` when it is not), and whether it is an error. */
  async call(name, args) {
    const m = await this.request("tools/call", { name, arguments: args });
    if (m.error !== undefined) throw new Error(`${name}: ${JSON.stringify(m.error)}`);
    const text = (m.result.content ?? []).map((c) => c.text ?? "").join("\n");
    let data = m.result.structuredContent;
    try {
      data ??= JSON.parse(text);
    } catch {
      data = {};
    }
    return { text, data, isError: m.result.isError === true };
  }

  async stop() {
    this.child.stdin.end();
    await Promise.race([exited(this.child), timeout(HANG_MS)]);
  }
}

async function main() {
  await build();
  check(existsSync(BIN), "the clax binary is built", BIN);
  pruneRuns(ROOT, 3);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  const home = join(dir, "home");
  const project = join(dir, "project");
  for (const d of [dir, home, project]) mkdirSync(d, { recursive: true, mode: 0o700 });
  const port = await freePort();
  const host = `localhost:${port}`;
  const origin = `http://${host}`;
  const vars = { HOSTED: "1", PUBLIC_ORIGIN: origin, SITE_DOMAIN: "localhost", SETUP_SECRET: SECRET };
  const env = cleanEnv({ CLAX_HOME: home, HOME: dir, CLAX_CODEX_BIN: "", CLAX_NO_OPEN: "1", NO_COLOR: "1" });
  const agentEnv = { ...env, CLAUDE_CODE_SESSION_ID: HARNESS_SESSION, CLAUDE_PROJECT_DIR: project };
  let w;
  let shim;
  const cleanup = async () => {
    await shim?.stop().catch(() => undefined);
    for (const c of children) if (c.exitCode === null && c.signalCode === null) c.kill();
    if (w) await w.stop();
  };
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => void cleanup().then(() => process.exit(130)));
  try {
    w = await start(dir, writeConfig(dir, vars), 1, port);
    const setup = await send(port, "POST", "/api/hosted/setup", { host, origin, "content-type": "application/json", "sec-fetch-site": "same-origin" }, JSON.stringify({ secret: SECRET, name: "Ada" }));
    const cookie = (setup.headers["set-cookie"] ?? []).map((c) => c.split(";")[0]).join("; ");
    check(setup.status < 300 && cookie.length > 0, "the first person sets up and holds a session", { status: setup.status, text: setup.text.slice(0, 300) });
    const browser = (method, path, body, contentType = "application/json") =>
      send(port, method, path, { host, cookie, origin, "sec-fetch-site": "same-origin", "content-type": contentType }, body === undefined ? undefined : typeof body === "string" ? body : JSON.stringify(body));
    const browserGet = (path) => send(port, "GET", path, { host, cookie, "sec-fetch-site": "same-origin" });
    /** A thread on `aid` saying `text`, sent to the page's agent. */
    const comment = async (aid, text) => {
      const form = multipart([["anchor", JSON.stringify({ kind: "artifact" })], ["body", text], ["version", "1"]]);
      const made = await browser("POST", `/api/artifacts/${aid}/threads`, form.body, form.contentType);
      check(made.status === 201, `the person comments "${text}"`, made.text.slice(0, 300));
      const sent = await browser("POST", `/api/artifacts/${aid}/threads/${made.json.thread.id}/send`, {});
      check(sent.status === 200, "and sends the thread to the agent", sent.text.slice(0, 300));
      return made.json.thread.id;
    };
    /** A page the person starts with New, titled `title`, from `brief`. */
    const newPage = (title, brief) =>
      send(port, "POST", "/api/artifacts:new", { host, cookie, origin, "sec-fetch-site": "same-origin", "content-type": "application/json", "idempotency-key": `direct-${title}` }, JSON.stringify({ title, brief }));

    // This machine's daemon, on a free port of its own.
    const daemonPort = await freePort();
    writeFileSync(join(home, "config.toml"), `[serve]\nport = ${daemonPort}\n\n[sample]\napi_key_env = "CLAX_DIRECT_UNSET_KEY"\n`);
    const daemon = spawn("/bin/sh", ["-c", HELD, "sh", BIN, "serve", "--foreground", "--bind", "127.0.0.1", "--port", String(daemonPort)], { env, stdio: ["pipe", "pipe", "pipe"] });
    children.push(daemon);
    let daemonOut = "";
    daemon.stdout.on("data", (b) => (daemonOut = (daemonOut + b).slice(-4000)));
    await until("this machine's daemon to listen", () => daemonOut.includes("clax daemon listening"));
    check(existsSync(join(home, "daemon.json")), "this machine's daemon listens", daemonPort);

    // 1. The sign-in, kept in the home.
    const machine = (path, body) => send(port, "POST", path, { host, "content-type": "application/json" }, JSON.stringify(body));
    const started = await machine("/api/hosted/device/code", { client_name: "test-machine" });
    check(started.status === 200 && typeof started.json?.user_code === "string", "the hosted Clax starts a device sign-in", started.text.slice(0, 300));
    const approved = await browser("POST", `/api/hosted/device/${started.json.user_code}/approve`, {});
    check(approved.status === 200, "the person approves it", approved.text.slice(0, 300));
    const issued = await machine("/api/hosted/device/token", { device_code: started.json.device_code });
    check(issued.status === 200 && String(issued.json?.token).startsWith("cxa_"), "and the machine receives an agent token", issued.status);
    const signInDir = join(home, "hosted", `localhost_${port}`);
    mkdirSync(signInDir, { recursive: true, mode: 0o700 });
    const signIn = join(signInDir, "signin.json");
    writeFileSync(signIn, JSON.stringify({ version: 1, origin, token: issued.json.token, grant_id: issued.json.grant_id, person_id: issued.json.person?.public_id, person_name: issued.json.person?.display_name, signed_in_at: new Date().toISOString() }) + "\n", { mode: 0o600 });

    shim = new Shim(agentEnv, project);
    await shim.connect();

    // 2. The person's page there, worked on by the shim.
    const made = await newPage("Direct", "A page about the direct path.");
    const aid = made.json?.artifact?.id;
    const url = `${origin}/a/${aid}`;
    check(made.status === 201 && typeof aid === "string", "the person makes a page with New", made.text.slice(0, 300));
    const read = await shim.call("read", { url_or_id: url });
    check(!read.isError && read.data.artifact_id === aid && read.data.version === 1, "the shim reads it by its URL", read.text.slice(0, 300));
    const updated = await shim.call("publish", { url, if_version: 1, html: "<!doctype html><title>Direct</title><main><h1>Direct, again</h1></main>" });
    check(!updated.isError && updated.data.version === 2 && updated.data.url === url, "publishes a new version there by its URL", updated.text.slice(0, 300));
    const again = await shim.call("read", { url_or_id: aid });
    check(!again.isError && again.text.includes("Direct, again"), "and reads that by its ID", again.text.slice(0, 300));
    const local = await shim.call("publish", { contract: "clax@1.0", title: "Mine", html: "<!doctype html><title>Mine</title><main><h1>Mine</h1></main>" });
    check(!local.isError && !String(local.data.url).startsWith(origin), "a page made with no address stays on this machine", local.text.slice(0, 300));
    const resumed = new Shim(agentEnv, project);
    await resumed.connect();
    const byId = await resumed.call("read", { url_or_id: aid });
    check(!byId.isError && byId.text.includes("Direct, again"), "a resumed session's shim reads it by its ID alone", byId.text.slice(0, 300));
    await resumed.stop();
    const gallery = await browserGet("/api/artifacts");
    check(gallery.json?.artifacts?.some((a) => a.id === aid), "the page is in the person's gallery", gallery.text.slice(0, 300));
    const sharing = await browserGet(`/api/hosted/artifacts/${aid}/sharing`);
    check(sharing.status === 200 && (sharing.json?.people ?? []).length === 0, "and is shared with no one", sharing.text.slice(0, 300));

    // 3. A comment wakes the follower and reaches the comment tools.
    const watched = await shim.call("watch", { url_or_id: url });
    check(!watched.isError, "the shim watches the page", watched.text.slice(0, 300));
    const follow = clax(["feedback", "follow", "--once", "--agent", "claude", "--harness-session", HARNESS_SESSION], agentEnv, project);
    const first = await comment(aid, "Add a subtitle.");
    const followed = await follow.done();
    check(followed.status === 0 && followed.stdout.includes(`(${url}), thread ${first}`), "clax feedback follow --once prints its line and exits 0", followed);
    const threads = await shim.call("comments_read", { url_or_id: url });
    check(!threads.isError && threads.text.includes("Add a subtitle."), "comments_read shows the comment", threads.text.slice(0, 400));
    const replied = await shim.call("comments_reply", { url_or_id: url, thread_id: first, text: "Added." });
    check(!replied.isError, "comments_reply answers", replied.text.slice(0, 300));
    const resolved = await shim.call("comments_resolve", { url_or_id: url, thread_id: first });
    check(!resolved.isError, "comments_resolve answers", resolved.text.slice(0, 300));

    // 4. An open wait_for_feedback answers when a thread is sent.
    const waiting = shim.call("wait_for_feedback", { timeout_s: 100 });
    await comment(aid, "Make the title blue.");
    const woke = await waiting;
    check(!woke.isError && woke.text.includes("Make the title blue."), "an open wait_for_feedback answers with the comment", woke.text.slice(0, 400));

    // 5. The Stop hook hands a comment over, with no daemon here.
    await comment(aid, "And the footer.");
    const stop = await clax(["hook", "--agent", "claude", "stop"], agentEnv, project, JSON.stringify({ session_id: HARNESS_SESSION, cwd: project, hook_event_name: "Stop", stop_hook_active: false })).done();
    let decision = {};
    try {
      decision = JSON.parse(stop.stdout);
    } catch {
      // printed nothing
    }
    check(stop.status === 0 && decision.decision === "block" && String(decision.reason).includes("And the footer."), "clax hook stop blocks the stop with the comment", stop);

    // 6. A page made with New, built by the attached agent.
    const second = await newPage("Second", "Make a page that says hello.");
    const bid = second.json?.artifact?.id;
    const agents = await browserGet(`/api/agents?artifact=${bid}`);
    const mine = (agents.json?.agents ?? []).find((a) => a.live && !a.builtin);
    check(second.status === 201 && mine !== undefined, "the attached agent is offered for a page made with New", agents.text.slice(0, 400));
    const briefed = await browser("POST", `/api/artifacts/${bid}/threads/${second.json.thread.id}/send`, { to: mine.handle ?? mine.name });
    check(briefed.status === 200, "the person sends it the brief", briefed.text.slice(0, 300));
    const heard = await shim.call("wait_for_feedback", { timeout_s: 100 });
    check(!heard.isError && heard.text.includes("Make a page that says hello.") && heard.text.includes(`${origin}/a/${bid}`), "the agent hears the brief", heard.text.slice(0, 400));
    const built = await shim.call("publish", { url: `${origin}/a/${bid}`, if_version: 1, html: "<!doctype html><title>Second</title><main><h1>Hello</h1></main>" });
    check(!built.isError && built.data.version === 2, "and builds the page there", built.text.slice(0, 300));

    // 7. A revoked token is said, and sent no more.
    const revoked = await browser("DELETE", `/api/hosted/agent-tokens/${issued.json.grant_id}`, {});
    check(revoked.status === 200, "the person revokes the machine's token", revoked.text.slice(0, 300));
    const refused = await shim.call("read", { url_or_id: url });
    check(refused.isError && refused.text.includes("invalid_token") && refused.text.includes(`clax remote add ${origin}`) && !refused.text.includes(issued.json.token), "the next call says to sign in again", refused.text.slice(0, 400));
    check(!existsSync(signIn) || (JSON.parse(readFileSync(signIn, "utf8")).refused === true && (statSync(signIn).mode & 0o777) === 0o600), "and the sign-in is marked refused");
    const byIdRefused = await shim.call("read", { url_or_id: aid });
    check(byIdRefused.isError && byIdRefused.data.error?.code === "remote_sign_in_required" && byIdRefused.data.error?.origin === origin, "a call by its ID alone says to sign in again too", byIdRefused.text.slice(0, 400));
    await shim.stop();

    summary.ok = true;
    console.log(JSON.stringify(summary));
  } finally {
    await cleanup();
  }
}

main().catch((e) => {
  console.error(e instanceof Error ? e.message : e);
  console.log(JSON.stringify(summary));
  process.exit(1);
});
