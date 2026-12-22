import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer as createHttpServer, request as httpRequest } from "node:http";
import { createServer } from "node:net";
import { validateToolArguments, type Tool } from "@mariozechner/pi-ai";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { ExtensionContext } from "@mariozechner/pi-coding-agent";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { artifactRef, claxExtension, handedOver, handoverOf, htmlTitle, INJECT_RETRY_MS, isText, REMOTE_REQUEST_MAX_WAIT_S, RENEW_EVERY_MS, START_BUDGET_MS, target, textPrefix, ToolError, waitingLine } from "../src/clax.ts";
import { CLIP_FETCHES_AT_ONCE } from "../src/remote.ts";
import { ClientError, DaemonClient, END_TIMEOUT_MS, MAX_ACK_IDS } from "../src/client.ts";
import { discover, endpointOf, ensure } from "../src/daemon.ts";

/** A GET of `url`, a site host's (`<id>.localhost:<port>`), sent to this
 * machine with that `Host` and `headers`: its `Set-Cookie` and its body. */
function siteGet(url: URL, headers: Record<string, string>): Promise<{ cookie: string; body: Buffer }> {
  return new Promise((done, fail) => {
    const req = httpRequest({ host: "127.0.0.1", port: url.port, path: url.pathname + url.search, headers: { host: url.host, ...headers } }, res => {
      const parts: Buffer[] = [];
      res.on("data", (c: Buffer) => parts.push(c));
      res.on("end", () => done({ cookie: (res.headers["set-cookie"]?.[0] ?? "").split(";")[0] ?? "", body: Buffer.concat(parts) }));
    });
    req.on("error", fail);
    req.end();
  });
}

/** The body of a GET of `url` on its artifact's site host as `d`'s owner,
 * with a site session made as the shell's frame makes one: the site's
 * `/_clax/session/start` sets the handshake's state cookie, the token
 * mints a code bound to that state, and the code is redeemed beside it. */
async function siteBytes(url: URL, d: TestDaemon): Promise<Buffer> {
  const id = url.hostname.split(".")[0];
  const start = await siteGet(new URL("/_clax/session/start?next=%2F", url.origin), {});
  const state = start.cookie.slice(start.cookie.indexOf("=") + 1);
  const code = await fetch(`${d.base}/api/artifacts/${id}/site-code`, {
    method: "POST",
    headers: { authorization: `Bearer ${d.token}`, "content-type": "application/json" },
    body: JSON.stringify({ state }),
  });
  const { cookie } = await siteGet(new URL((await code.json()).src), { cookie: start.cookie });
  return (await siteGet(url, { cookie })).body;
}
import { api, claxBin, ownerBrowser, startDaemon, type TestDaemon, viewerCookie } from "./daemon-fixture.ts";
import { FakePi, fakeContext, json } from "./fake-api.ts";
import { fakeExe } from "./fake-exe.ts";

/** Inputs and expected outputs shared with the Rust tools. */
const FIXTURE = JSON.parse(readFileSync(new URL("./fixtures/contract.json", import.meta.url), "utf8"));
const TOOLS: string[] = FIXTURE.tools.map((t: { name: string }) => `clax_${t.name}`);

let daemon: TestDaemon;
let scratch: string;
/** The owner's browser's headers, logged in before any agent session. */
let owner: Record<string, string>;

beforeAll(async () => {
  daemon = await startDaemon();
  owner = await ownerBrowser(daemon);
  scratch = mkdtempSync(join(tmpdir(), "clax-pi-scratch-"));
});

afterAll(async () => {
  await daemon?.stop();
  if (scratch) rmSync(scratch, { recursive: true, force: true });
});

/** A session_start budget that never runs out: session_start registers
 * however slowly the daemon answers, and so starts the injection loop. */
const unbounded = () => new AbortController().signal;

/** A fresh extension instance for a Pi session `sessionId` in `cwd`, talking
 * to the daemon in `home`. */
function load(home: string, sessionId: string, cwd = scratch) {
  const pi = new FakePi();
  claxExtension({ home, env: withBin(claxBin), startBudget: unbounded })(pi.api);
  const built = { pi, ...fakeContext(cwd, sessionId) };
  loaded.push({ pi, ctx: built.ctx });
  return built;
}

/** Every extension `load` built in the current test; each is shut down after
 * the test, so no feedback long-poll outlives it. */
const loaded: { pi: FakePi; ctx: ExtensionContext }[] = [];
afterEach(async () => {
  for (const l of loaded.splice(0)) await l.pi.emit("session_shutdown", { type: "session_shutdown", reason: "quit" }, l.ctx);
  vi.restoreAllMocks();
});

/** This process's environment with `CLAX_BIN` set to `bin` and Codex push
 * off (`CLAX_CODEX_BIN` empty) for any daemon it starts. */
function withBin(bin: string): NodeJS.ProcessEnv {
  return { ...process.env, CLAX_BIN: bin, CLAX_CODEX_BIN: "" };
}

/** An Clax home whose daemon answers `/healthz` and then never answers
 * `POST /api/sessions` (`hang: "register"`) or any `PATCH` (`hang: "patch"`);
 * `seen` lists the requests it received, as `METHOD path`, and
 * `registrations` the bodies of the registrations it answered. */
async function hungHome(hang: "register" | "patch") {
  const home = join(scratch, `hung-${Math.random().toString(36).slice(2)}`);
  mkdirSync(home, { recursive: true });
  const seen: string[] = [];
  const registrations: any[] = [];
  /** Waiters for a request line, resolved when the daemon sees it. */
  const waiters: { line: string; r: () => void }[] = [];
  const saw = (line: string) => new Promise<void>(r => { if (seen.includes(line)) r(); else waiters.push({ line, r }); });
  const server = createHttpServer((req, res) => {
    const line = `${req.method} ${req.url}`;
    seen.push(line);
    for (const w of waiters.filter(w => w.line === line)) w.r();
    const reply = (body: unknown) => { res.setHeader("content-type", "application/json"); res.end(JSON.stringify(body)); };
    if (req.url === "/healthz") return reply({ version: "0.1.0" });
    if (req.method === "POST" && req.url === "/api/sessions" && hang !== "register") {
      let raw = "";
      req.on("data", c => { raw += c; });
      req.on("end", () => {
        registrations.push(JSON.parse(raw));
        reply({ session: { id: "s1", harness: "pi", harness_session_id: "h", cwd: "/", pid: 1, parent_pid: 1, started_at: "", last_seen_at: "", ended_at: null } });
      });
      return;
    }
    // Otherwise never answer.
  });
  await new Promise<void>(r => server.listen(0, "127.0.0.1", () => r()));
  const port = (server.address() as { port: number }).port;
  writeFileSync(join(home, "daemon.json"), JSON.stringify({
    port, pid: process.pid, token: "t", started_at: "2026-01-01T00:00:00Z", bind: "127.0.0.1", version: "0.1.0",
  }));
  return { home, seen, saw, registrations, close: () => { server.closeAllConnections(); server.close(); } };
}

async function sessions(): Promise<any[]> {
  return (await api(daemon, "/api/sessions")).sessions;
}

/** A TCP port nothing listens on. */
async function closedPort(): Promise<number> {
  const srv = createServer();
  await new Promise<void>(r => srv.listen(0, "127.0.0.1", () => r()));
  const port = (srv.address() as { port: number }).port;
  await new Promise<void>(r => srv.close(() => r()));
  return port;
}

/** An Clax home whose daemon.json names a daemon that is not running. */
async function deadHome(): Promise<string> {
  const home = join(scratch, `dead-${Math.random().toString(36).slice(2)}`);
  mkdirSync(home, { recursive: true });
  writeFileSync(join(home, "daemon.json"), JSON.stringify({
    port: await closedPort(), pid: 999_999, token: "t", started_at: "2026-01-01T00:00:00Z", bind: "127.0.0.1", version: "0.1.0",
  }));
  return home;
}

describe("clax Pi extension", () => {
  it("registers the thirty-two tools with one-line prompt snippets, and the clax command", () => {
    const { pi } = load(daemon.home, "s-tools");
    expect([...pi.tools.keys()].sort()).toEqual([...TOOLS].sort());
    for (const t of pi.tools.values()) {
      expect(t.promptSnippet, t.name).toMatch(/^[^\n]+$/);
      expect(t.description.length, t.name).toBeGreaterThan(0);
    }
    expect([...pi.commands.keys()]).toEqual(["clax"]);
    for (const t of FIXTURE.tools) expect(pi.tools.get(`clax_${t.name}`)?.description, t.name).toBe(t.description);
  });

  it("is an agent channel: its process environment and every daemon request say so", async () => {
    const home = join(scratch, `marker-${Math.random().toString(36).slice(2)}`);
    mkdirSync(home, { recursive: true });
    const seen: { what: string; channel: string | undefined }[] = [];
    const server = createHttpServer((req, res) => {
      seen.push({ what: `${req.method} ${req.url}`, channel: req.headers["x-clax-channel"] as string | undefined });
      const reply = (body: unknown) => { res.setHeader("content-type", "application/json"); res.end(JSON.stringify(body)); };
      if (req.url === "/healthz") return reply({ version: "0.1.0" });
      if (req.method === "POST" && req.url === "/api/sessions") {
        return reply({ session: { id: "s1", harness: "pi", harness_session_id: "h", cwd: "/", pid: 1, parent_pid: 1, started_at: "", last_seen_at: "", ended_at: null } });
      }
      if (req.url?.startsWith("/api/artifacts")) return reply({ artifacts: [] });
      return reply({});
    });
    await new Promise<void>(r => server.listen(0, "127.0.0.1", () => r()));
    const port = (server.address() as { port: number }).port;
    writeFileSync(join(home, "daemon.json"), JSON.stringify({
      port, pid: process.pid, token: "t", started_at: "2026-01-01T00:00:00Z", bind: "127.0.0.1", version: "0.1.0",
    }));
    const before = process.env.CLAX_CHANNEL;
    try {
      delete process.env.CLAX_CHANNEL;
      const { pi, ctx } = load(home, "pi-marker");
      // Pi's bash tool inherits it: an agent's own `clax` calls are agent channels.
      expect(process.env.CLAX_CHANNEL).toBe("agent");
      await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
      await pi.callTool("clax_list", {}, ctx);
      const api = seen.filter(r => r.what !== "GET /healthz");
      expect(api.map(r => r.what)).toContain("POST /api/sessions");
      expect(api.length).toBeGreaterThan(1);
      for (const r of api) expect(r.channel, r.what).toBe("agent");
    } finally {
      if (before === undefined) delete process.env.CLAX_CHANNEL; else process.env.CLAX_CHANNEL = before;
      server.closeAllConnections();
      server.close();
    }
  });

  it("registers a pi session on session_start and ends it on session_shutdown", async () => {
    const { pi, ctx } = load(daemon.home, "pi-session-1");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const s = (await sessions()).find(s => s.harness_session_id === "pi-session-1");
    expect(s).toMatchObject({ harness: "pi", cwd: scratch, pid: process.pid, parent_pid: process.ppid, ended_at: null });

    await pi.emit("session_shutdown", { type: "session_shutdown", reason: "quit" }, ctx);
    const ended = (await sessions()).find(x => x.id === s.id);
    expect(ended.ended_at).not.toBeNull();
  });

  it("records each call with Pi's tool-call ID, the pi channel and the git state", async () => {
    const repo = join(scratch, "ids-repo");
    mkdirSync(repo, { recursive: true });
    const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", ...args], { cwd: repo, env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" } }).toString().trim();
    git("init", "-q");
    writeFileSync(join(repo, "a.txt"), "one\n");
    git("add", "a.txt");
    git("commit", "-q", "-m", "one");
    const head = git("rev-parse", "HEAD");
    const pi = new FakePi();
    claxExtension({ home: daemon.home, env: withBin(claxBin), gitDeadlineMs: 20_000 })(pi.api);
    const { ctx } = fakeContext(repo, "pi-ids-1");
    loaded.push({ pi, ctx });
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const pub = await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>Ids</title>", title: "Ids" }, ctx, "toolu_pi_e2e_1");
    expect(pub.isError).toBe(false);
    // Shutting down sends the call's report before ending the session.
    await pi.emit("session_shutdown", { type: "session_shutdown", reason: "quit" }, ctx);
    const sid = (await sessions()).find(s => s.harness_session_id === "pi-ids-1").id;
    const doc = await api(daemon, `/api/toolpath/export?by_session=${sid}`);
    const refs = new Set<string>();
    for (const p of doc.paths) for (const st of p.steps ?? []) for (const r of st.meta?.refs ?? []) refs.add(`${r.rel} ${r.href}`);
    expect(refs).toContain("agent-session agent://pi/pi-ids-1");
    expect(refs).toContain("tool-use agent://pi/pi-ids-1/tool/toolu_pi_e2e_1");
    expect(refs).toContain(`at-revision git:file://${realpathSync(repo)}@${head}`);
  });

  it("publishes a page and reads it back", async () => {
    const { pi, ctx } = load(daemon.home, "pi-roundtrip");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const html = "<!doctype html><title>Round trip</title><p>hello</p>";
    const pub = await pi.callTool("clax_publish", { contract: "clax@1.0", html, title: "Round trip" }, ctx);
    expect(pub.isError).toBe(false);
    const p = json(pub);
    expect(p).toMatchObject({ version: 1, title: "Round trip", files: ["clax.json", "index.html"], feedback: [] });
    expect(p.url).toMatch(new RegExp(`^http://localhost:\\d+/a/${p.artifact_id}$`));

    const read = json(await pi.callTool("clax_read", { url_or_id: p.url }, ctx));
    expect(read).toEqual({
      artifact_id: p.artifact_id, version: 1, path: "index.html", content_type: expect.stringMatching(/^text\/html/),
      truncated: false, size: Buffer.byteLength(html), content: html, feedback: [],
    });
  });

  it("says what waits for approval in Clax when a publish declares a gated capability", async () => {
    const { pi, ctx } = load(daemon.home, "pi-waiting");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const waits = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>Waits</title>", capabilities: { net: { hosts: ["api.clax.invalid"] } } }, ctx));
    expect(waits.waiting).toBe("Waiting for approval in Clax: the internet (api.clax.invalid).");
    const plain = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>Plain</title>", capabilities: { db: {} } }, ctx));
    expect(plain).not.toHaveProperty("waiting");
  });

  it("passes on the daemon's warnings of page text that still calls window.claude", async () => {
    const { pi, ctx } = load(daemon.home, "pi-warnings");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const warned = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: '<title>Legacy</title><script>\nconst db = await window.claude.use("db");\n</script>' }, ctx));
    expect(warned.warnings).toHaveLength(1);
    expect(warned.warnings[0]).toMatch(/^these lines call window\.claude, which this version is not served: index\.html:2; /);
    const plain = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>Plain</title>" }, ctx));
    expect(plain).not.toHaveProperty("warnings");
  });

  it("forks the version a URL names into a new artifact", async () => {
    const { pi, ctx } = load(daemon.home, "pi-fork");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>Plan</title><p>one" }, ctx));
    json(await pi.callTool("clax_publish", { id: p.artifact_id, if_version: 1, html: "<title>Plan</title><p>two" }, ctx));
    const f = json(await pi.callTool("clax_fork", { url_or_id: `${p.url}/v/1` }, ctx));
    expect(f).toMatchObject({ version: 1, title: "Plan", forked_from: { artifact_id: p.artifact_id, version: 1, title: "Plan" }, feedback: [] });
    expect(f.artifact_id).not.toBe(p.artifact_id);
    expect(f.url).toMatch(new RegExp(`/a/${f.artifact_id}$`));
    const read = json(await pi.callTool("clax_read", { url_or_id: f.artifact_id }, ctx));
    expect(read.content).toBe("<title>Plan</title><p>one");
  });

  it("resolves a relative file_path against the session's cwd", async () => {
    const cwd = join(scratch, "project");
    mkdirSync(cwd, { recursive: true });
    writeFileSync(join(cwd, "page.html"), "<!doctype html><title>From file</title>");
    const { pi, ctx } = load(daemon.home, "pi-relative", cwd);
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", file_path: "page.html" }, ctx));
    const read = json(await pi.callTool("clax_read", { url_or_id: p.artifact_id }, ctx));
    expect(read.content).toBe("<!doctype html><title>From file</title>");
  });

  it("reports a stale if_version as a conflict naming the current version", async () => {
    const { pi, ctx } = load(daemon.home, "pi-conflict");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>v1</title>" }, ctx));
    json(await pi.callTool("clax_publish", { id: p.artifact_id, if_version: 1, html: "<title>v2</title>" }, ctx));

    const stale = await pi.callTool("clax_publish", { id: p.artifact_id, if_version: 1, html: "<title>v3</title>" }, ctx);
    expect(stale.isError).toBe(true);
    const body = json(stale);
    expect(body.feedback).toEqual([]);
    expect(body.error).toMatchObject({
      code: "conflict", current: 2,
      current_version: { n: 2, files: ["clax.json", "index.html"], url: `${p.url}/v/2` },
      hint: "read the current version, merge your change, and retry with if_version = 2",
    });
  });

  it("lists only this session's artifacts with scope mine", async () => {
    const { pi, ctx } = load(daemon.home, "pi-mine");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const mine = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>mine</title>", title: "mine" }, ctx));
    const other = await api(daemon, "/api/artifacts", { method: "POST", body: JSON.stringify({ title: "other", contract: "clax@1.0", files: { "index.html": { content: "<title>other</title>", encoding: "utf8" } } }) });

    const all = json(await pi.callTool("clax_list", {}, ctx)).artifacts.map((a: any) => a.id);
    expect(all).toContain(mine.artifact_id);
    expect(all).toContain(other.artifact.id);

    const listed = json(await pi.callTool("clax_list", { scope: "mine" }, ctx));
    expect(listed.feedback).toEqual([]);
    expect(listed.artifacts).toHaveLength(1);
    expect(listed.artifacts[0]).toMatchObject({ id: mine.artifact_id, url: mine.url, title: "mine", version: 1, pinned: false });
    expect(listed.artifacts[0].owner_session_id).toBeTypeOf("string");
  });

  it("publishes a version whose tags are refused and reports tags_error beside it", async () => {
    const { pi, ctx } = load(daemon.home, "pi-tags-error");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    // An artifact carries at most 20 tags: one more is refused after the version lands.
    const names = Array.from({ length: 21 }, (_, i) => `pi-full-${i}`);
    for (const name of names) await api(daemon, "/api/tags", { method: "POST", body: JSON.stringify({ name }) });
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>full</title>" }, ctx));
    await api(daemon, `/api/artifacts/${p.artifact_id}/tags`, { method: "PUT", body: JSON.stringify({ tags: names.slice(0, 20) }) });
    const r = await pi.callTool("clax_publish", { id: p.artifact_id, html: "<title>full</title><p>2", tags: [names[20]] }, ctx);
    expect(r.isError).toBe(false);
    const body = json(r);
    expect(body.version).toBe(2);
    expect(body.tags_error).toMatchObject({ code: "too_many_tags" });
    expect(body.tags).toHaveLength(20);
  });

  it("applies the owner's tags through publish and tag, and lists and filters by them", async () => {
    const { pi, ctx } = load(daemon.home, "pi-tags");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const refused = await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>t</title>", tags: ["pi-unknown"] }, ctx);
    expect(refused.isError).toBe(true);
    expect(json(refused).error).toMatchObject({ code: "unknown_tag" });
    expect(json(refused).error.message).toContain("nothing was published");
    for (const name of ["pi-draft", "pi-final"]) {
      await api(daemon, "/api/tags", { method: "POST", body: JSON.stringify({ name }) });
    }
    const listed = json(await pi.callTool("clax_tags", {}, ctx));
    expect(listed.tags).toEqual(expect.arrayContaining([{ name: "pi-draft", colour: "gray", description: null, count: 0 }]));
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>tagged</title>", tags: ["PI-DRAFT"] }, ctx));
    expect(p.tags).toEqual(["pi-draft"]);
    const t = json(await pi.callTool("clax_tag", { url_or_id: p.artifact_id, add: ["pi-final"], remove: ["pi-draft"] }, ctx));
    expect(t).toMatchObject({ artifact_id: p.artifact_id, tags: ["pi-final"], changed: true });
    const unknown = await pi.callTool("clax_tag", { url_or_id: p.artifact_id, add: ["pi-nope"] }, ctx);
    expect(unknown.isError).toBe(true);
    expect(json(unknown).error).toMatchObject({ code: "unknown_tag" });
    const empty = await pi.callTool("clax_tag", { url_or_id: p.artifact_id }, ctx);
    expect(json(empty).error).toMatchObject({ code: "invalid_args" });
    const only = json(await pi.callTool("clax_list", { tags: ["pi-final"] }, ctx));
    expect(only.artifacts.map((a: any) => a.id)).toEqual([p.artifact_id]);
    expect(only.artifacts[0].tags).toEqual(["pi-final"]);
    const none = json(await pi.callTool("clax_list", { tags: ["pi-final", "pi-draft"] }, ctx));
    expect(none.artifacts).toEqual([]);
  });

  it("reports daemon_unreachable naming the daemon log when no daemon answers", async () => {
    const home = await deadHome();
    const pi = new FakePi();
    claxExtension({ home, env: withBin(join(scratch, "no-such-clax")) })(pi.api);
    const { ctx } = fakeContext(scratch, "pi-unreachable");
    loaded.push({ pi, ctx });
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const res = await pi.callTool("clax_status", {}, ctx);
    expect(res.isError).toBe(true);
    const body = json(res);
    expect(body.feedback).toEqual([]);
    expect(body.error).toMatchObject({ code: "daemon_unreachable", log: join(home, "logs", "daemon.log") });
    expect(body.error.message).toContain("see its log");
  });

  it("registers on the first tool call when session_start found no daemon", async () => {
    const home = join(scratch, "late");
    mkdirSync(home, { recursive: true });
    // No daemon.json and no binary: session_start can neither find nor start a daemon.
    const pi = new FakePi();
    claxExtension({ home, env: withBin(join(scratch, "no-such-clax")) })(pi.api);
    const { ctx } = fakeContext(scratch, "pi-late");
    loaded.push({ pi, ctx });
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    expect((await sessions()).some(s => s.harness_session_id === "pi-late")).toBe(false);

    copyFileSync(join(daemon.home, "daemon.json"), join(home, "daemon.json"));
    const status = json(await pi.callTool("clax_status", {}, ctx));
    expect(status).toMatchObject({ harness: "pi", session: { harness: "pi", harness_session_id: "pi-late" }, watches: [], feedback: [] });
    expect((await sessions()).some(s => s.harness_session_id === "pi-late")).toBe(true);
  });

  it("uploads assets as multipart and returns their URLs", async () => {
    const { pi, ctx } = load(daemon.home, "pi-assets");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>assets</title>" }, ctx));
    const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64");
    writeFileSync(join(scratch, "dot.png"), png);
    const res = json(await pi.callTool("clax_asset_upload", { url_or_id: p.artifact_id, file_path: "dot.png" }, ctx));
    expect(res.assets).toHaveLength(1);
    expect(res.assets[0]).toMatchObject({ content_type: "image/png", size: png.length });
    // On the artifact's site host, where its pages name it.
    const url = new URL(res.assets[0].url);
    expect(url.hostname).toBe(`${p.artifact_id}.localhost`);
    expect(url.pathname).toMatch(/^\/_clax\/blob\//);
    expect(await siteBytes(url, daemon)).toEqual(png);
  });

  it("leaves the asset content type to the daemon, which infers it from the file name", async () => {
    const { pi, ctx } = load(daemon.home, "pi-tiff");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>tiff</title>" }, ctx));
    // The part carries no Content-Type; the daemon infers image/tiff from the name.
    writeFileSync(join(scratch, "scan.tiff"), Buffer.from("II*\0\x08\0\0\0"));
    const res = json(await pi.callTool("clax_asset_upload", { url_or_id: p.artifact_id, file_path: "scan.tiff" }, ctx));
    expect(res.assets[0].content_type).toBe("image/tiff");
  });

  it("takes a new artifact's title from the page's <title> when none is given", async () => {
    const { pi, ctx } = load(daemon.home, "pi-title");
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>  From &amp; the\n page </title><p>x</p>" }, ctx));
    expect(p).toMatchObject({ version: 1, title: "From & the page" });
    const v2 = json(await pi.callTool("clax_publish", { id: p.artifact_id, html: "<p>no title</p>" }, ctx));
    expect(v2).toMatchObject({ version: 2, title: "From & the page" });
  });

  it("refuses a new artifact with neither a title nor a page <title>", async () => {
    const { pi, ctx } = load(daemon.home, "pi-untitled");
    const res = await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<p>no title</p>" }, ctx);
    expect(res.isError).toBe(true);
    expect(json(res).error).toEqual({
      code: "invalid_args",
      message: "a new artifact needs a title: pass `title`, or give the page a non-empty <title>",
    });
  });

  it("refuses a new artifact that declares no root contract, saying how to declare one", async () => {
    const { pi, ctx } = load(daemon.home, "pi-undeclared");
    const res = await pi.callTool("clax_publish", { html: "<title>Undeclared</title>" }, ctx);
    expect(res.isError).toBe(true);
    const { error } = json(res) as { error: { code: string; message: string } };
    expect(error.code).toBe("contract_required");
    expect(error.message).toContain(`"contract": "clax@1.0" in clax.json, or pass contract`);
  });

  it("registers a new session when its session was ended under it, and publishes", async () => {
    const { pi, ctx } = load(daemon.home, "pi-ended");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const first = json(await pi.callTool("clax_status", {}, ctx)).session;
    await api(daemon, `/api/sessions/${first.id}`, { method: "PATCH", body: JSON.stringify({ ended: true }) });

    const pub = await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>after end</title>" }, ctx);
    expect(pub.isError, JSON.stringify(json(pub))).toBe(false);
    const live = (await sessions()).filter(s => s.harness_session_id === "pi-ended" && s.ended_at === null);
    expect(live).toHaveLength(1);
    expect(live[0].id).not.toBe(first.id);
    const got = await api(daemon, `/api/artifacts/${json(pub).artifact_id}`);
    expect(got.artifact.owner_session_id).toBe(live[0].id);
    expect(json(await pi.callTool("clax_status", {}, ctx)).session.id).toBe(live[0].id);
  });

  it("reports opened from the opener's exit status", async () => {
    const { pi, ctx } = load(daemon.home, "pi-open");
    const p = json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>open me</title>" }, ctx));
    // An opener that exits is waited for however slowly it starts on a
    // loaded machine; one that lingers is given up on after `openWaitMs`.
    const openWith = async (script: string, openWaitMs = 30_000, extra: NodeJS.ProcessEnv = {}) => {
      const bin = mkdtempSync(join(scratch, "opener-"));
      for (const name of ["osascript", "xdg-open"]) {
        fakeExe(join(bin, name), `#!/bin/sh\n${script}\n`);
      }
      const env: NodeJS.ProcessEnv = { ...process.env, ...extra, CLAX_BIN: claxBin, PATH: `${bin}:${process.env.PATH}` };
      delete env.CLAX_NO_OPEN;
      const fresh = new FakePi();
      claxExtension({ home: daemon.home, env, openWaitMs })(fresh.api);
      return json(await fresh.callTool("clax_open", { url_or_id: p.artifact_id }, ctx));
    };
    expect(await openWith("exit 1")).toMatchObject({ url: p.url, opened: false });
    expect(await openWith("exit 0")).toMatchObject({ url: p.url, opened: true });
    // The browser is handed a one-use login link to the artifact, which the
    // result never names. On macOS it reaches `osascript` on its standard
    // input, never in its arguments, which every user of the machine can
    // read; elsewhere `xdg-open` takes it as its one argument.
    const opened = join(scratch, `opened-${Math.random().toString(36).slice(2)}.txt`);
    expect(await openWith('printf "%s:%s|" "$#" "$1" > "$OPENED_FILE"; cat >> "$OPENED_FILE"', 30_000, { OPENED_FILE: opened })).toMatchObject({ url: p.url, opened: true });
    const link = readFileSync(opened, "utf8");
    if (process.platform === "darwin") {
      expect(link.startsWith("0:|open location \"")).toBe(true);
    } else {
      expect(link.startsWith("1:")).toBe(true);
    }
    expect(link).toContain("/login?code=cxi_");
    expect(link).toContain(`next=${encodeURIComponent(`/a/${p.artifact_id}`)}`);
    // This opener never exits on its own, so `opened: true` comes from giving
    // up on it. It names its PID file in the environment, so its text, and
    // the executable fakeExe makes of it, is the same on every run.
    const pidFile = join(scratch, `opener-${Math.random().toString(36).slice(2)}.pid`);
    expect(await openWith('echo $$ > "$OPENER_PID_FILE"\nexec sleep 600', 1, { OPENER_PID_FILE: pidFile })).toMatchObject({ url: p.url, opened: true });
    let pid = 0;
    await expect.poll(() => (pid = Number(/^(\d+)\n$/.exec(existsSync(pidFile) ? readFileSync(pidFile, "utf8") : "")?.[1] ?? 0))).toBeGreaterThan(0);
    process.kill(pid, "SIGKILL");
  });

  it("status reports daemon_version only when the daemon's version differs", async () => {
    const { pi, ctx } = load(daemon.home, "pi-version");
    const s = json(await pi.callTool("clax_status", {}, ctx));
    expect(s.version).toBe(JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).version);
    expect(s).not.toHaveProperty("daemon_version");
    // The tests run with CLAX_BIN set, so the binary is the test daemon's.
    expect(s.binary).toMatchObject({ path: claxBin, version: s.version });
    expect(s).not.toHaveProperty("upgrade_held");
  });

  it("status reports upgrade_held while a failed upgrade keeps the daemon at an older version", async () => {
    // A failed upgrade to a newer build, recorded as the Rust client records it.
    const exe = join(scratch, "held-clax");
    fakeExe(exe, "#!/bin/sh\nexit 1\n");
    const record = join(daemon.home, "logs", "failed-upgrade.json");
    mkdirSync(join(daemon.home, "logs"), { recursive: true });
    writeFileSync(record, JSON.stringify({
      version: "99.0.0", exe, mtime_ns: statSync(exe, { bigint: true }).mtimeNs.toString(),
      at: Math.floor(Date.now() / 1000), from_version: "0.1.0", reason: "it crashed",
    }));
    try {
      const { pi, ctx } = load(daemon.home, "pi-held");
      const s = json(await pi.callTool("clax_status", {}, ctx));
      expect(s.upgrade_held).toMatchObject({ version: "99.0.0", exe, from_version: "0.1.0", reason: "it crashed" });
      expect(s.upgrade_held.until).toMatch(/^\d{4}-\d{2}-\d{2}T/);
      expect(s.upgrade_held.advice).toContain("clax stop");
    } finally {
      rmSync(record, { force: true });
    }
  });

  it("refuses a relative path when the session has no working directory", async () => {
    const { pi, ctx } = load(daemon.home, "pi-no-cwd", "");
    const res = await pi.callTool("clax_publish", { contract: "clax@1.0", file_path: "page.html", title: "t" }, ctx);
    expect(json(res).error).toEqual({
      code: "invalid_args",
      message: "file paths must be absolute: there is no session working directory to resolve 'page.html' against",
    });
  });

  it("reports an unexpected exception as an internal error result", async () => {
    const { pi, ctx } = load(daemon.home, "pi-internal");
    const res = await pi.callTool("clax_list", null, ctx);
    expect(res.isError).toBe(true);
    const body = json(res);
    expect(body.feedback).toEqual([]);
    expect(body.error.code).toBe("internal");
    expect(body.error.message).toEqual(expect.any(String));
  });

  it("gives up registering at session_start when its budget runs out while the daemon hangs", async () => {
    expect(START_BUDGET_MS).toBe(3_000);
    const hung = await hungHome("register");
    try {
      const pi = new FakePi();
      // The daemon never answers, so session_start returns only by giving up,
      // which it does when the budget runs out: here, once the daemon has
      // the registration.
      const budget = new AbortController();
      claxExtension({ home: hung.home, env: withBin(join(scratch, "no-such-clax")), startBudget: () => budget.signal })(pi.api);
      const { ctx } = fakeContext(scratch, "pi-hung-start");
      loaded.push({ pi, ctx });
      let returned = false;
      const started = pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx).then(() => { returned = true; });
      await hung.saw("POST /api/sessions");
      await new Promise(r => setImmediate(r));
      expect(returned).toBe(false);
      budget.abort();
      await started;
    } finally {
      hung.close();
    }
  });

  it("registers with Pi's session file as the transcript path, and without one when Pi has none", async () => {
    const hung = await hungHome("patch");
    try {
      for (const [id, file] of [["pi-file", "/sessions/pi-file.jsonl"], ["pi-no-file", undefined]] as const) {
        const pi = new FakePi();
        claxExtension({ home: hung.home, env: withBin(join(scratch, "no-such-clax")), startBudget: unbounded })(pi.api);
        const { ctx } = fakeContext(scratch, id, file);
        loaded.push({ pi, ctx });
        await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
      }
      expect(hung.registrations).toHaveLength(2);
      expect(hung.registrations[0]).toMatchObject({ harness: "pi", harness_session_id: "pi-file", transcript_path: "/sessions/pi-file.jsonl" });
      expect(hung.registrations[1]).not.toHaveProperty("transcript_path");
    } finally {
      hung.close();
    }
  });

  it("gives up ending the session when its time runs out while the daemon hangs", async () => {
    expect(END_TIMEOUT_MS).toBe(3_000);
    const hung = await hungHome("patch");
    try {
      const pi = new FakePi();
      claxExtension({ home: hung.home, env: withBin(join(scratch, "no-such-clax")), startBudget: unbounded })(pi.api);
      const { ctx } = fakeContext(scratch, "pi-hung-end");
      await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
      expect(hung.registrations).toHaveLength(1);
      // The daemon never answers the PATCH, so session_shutdown returns only
      // by giving up, which it does when the PATCH's time runs out: here,
      // once the daemon has the PATCH.
      const timeouts = holdTimeouts();
      let returned = false;
      const ended = pi.emit("session_shutdown", { type: "session_shutdown", reason: "quit" }, ctx).then(() => { returned = true; });
      await hung.saw("PATCH /api/sessions/s1");
      await new Promise(r => setImmediate(r));
      expect(returned).toBe(false);
      expect(timeouts.ms.length).toBeGreaterThan(0);
      for (const ms of timeouts.ms) expect(ms).toBeLessThanOrEqual(END_TIMEOUT_MS);
      timeouts.expire();
      await ended;
    } finally {
      hung.close();
    }
  });

  it("Pi's argument validation accepts valid arguments and rejects unknown keys", () => {
    const { pi } = load(daemon.home, "pi-validate");
    const id = "7q3k9mzx2b4t";
    const valid: Record<string, Record<string, unknown>[]> = {
      clax_publish: [
        { html: "<title>x</title>" },
        { file_path: "page.html", id, if_version: 2, title: "t", description: "d", icon: "chart", label: "l", capabilities: { db: {} },
          files: { "a.css": { content: "body{}" }, "b.png": { content: "iVBORw0K", encoding: "base64", content_type: "image/png" }, "c.js": { path: "c.js" }, "old.txt": null } },
        { html: "<p>", url: `http://localhost:7480/a/${id}` },
        { html: "<p>", tags: ["draft"] },
      ],
      clax_read: [{ url_or_id: id }, { url_or_id: id, path: "a.css", version: 1, max_bytes: 10 }],
      clax_list: [{}, { limit: 5, scope: "mine" }, { scope: "all" }, { tags: ["draft", "final"] }],
      clax_delete: [{ url_or_id: id }, { url_or_id: id, confirmation_id: "cf_1" }],
      clax_tag_delete: [{ tag: "draft" }, { tag: "draft", confirmation_id: "cf_1" }],
      clax_grant_access: [
        { url_or_id: id, kind: "network", hosts: ["a.example.com"] },
        { url_or_id: id, kind: "sample", confirmation_id: "cf_1" },
        { url_or_id: id, kind: "read", source: id },
      ],
      clax_fork: [{ url_or_id: id }, { url_or_id: id, version: 2 }],
      clax_publish_public: [{ url_or_id: id }, { url_or_id: id, remote: "pub", mode: "fork", question_id: "01J0000000000000000000000A", timeout_s: 5 }],
      clax_open: [{ url_or_id: id }],
      clax_pin: [{ url_or_id: id }],
      clax_unpin: [{ url_or_id: id }],
      clax_tag: [{ url_or_id: id, add: ["draft"] }, { url_or_id: id, add: ["a"], remove: ["b"] }, { url_or_id: id, remove: [] }],
      clax_tags: [{}],
      clax_versions: [{ url_or_id: id }, { url_or_id: id, limit: 5 }],
      clax_permissions: [{ url_or_id: id }],
      clax_inbox: [{}, { item_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }, { state: "all", waiting: true, kinds: ["reply"], artifact_id: "none", limit: 5 }, { before: "12" }],
      clax_inbox_mark: [{ item_ids: ["01K6AB3Q9X7N2M4P5R6S8T0V1W"] }, { item_ids: ["01K6AB3Q9X7N2M4P5R6S8T0V1W"], read: false }, { all: true, upto: 12, kinds: ["version"], artifact_id: id }],
      clax_usage: [{}, { week: "2026-12-21" }],
      clax_asset_upload: [{ url_or_id: id, file_path: "a.png" }, { url_or_id: id, file_paths: ["a.png", "b.mp4"] }],
      clax_status: [{}, { name: "fix-chart-axis" }],
      clax_comments_read: [{ url_or_id: id }, { url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", cursor: "01K6AB3Q9X7N2M4P5R6S8T0V1W", include_resolved: true }],
      clax_comments_reply: [{ url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", text: "done" }, { url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", text: "done", addressed: true }],
      clax_comments_resolve: [{ url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }],
      clax_comments_reopen: [{ url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }],
      clax_comments_create: [{ url_or_id: id, text: "open point" }, { url_or_id: id, text: "open point", selector: "body > h2", quote: "Goals", file: "index.html" }],
      clax_comments_delete: [{ url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }, { url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", confirmation_id: "cf_1" }],
      clax_comments_handoff: [{ url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }, { url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", to: "web-b" }],
      clax_watch: [{ url_or_id: id }, { url_or_id: id, on: false, replies: false }],
      clax_wait_for_feedback: [{}, { url_or_id: id, timeout_s: 50 }],
      clax_ask: [
        { questions: [{ question: "Which?", header: "Pick", options: [{ label: "A", description: "a", preview: "+-+", recommended: true }, { label: "B" }], multi_select: false, other: true }], url_or_id: id, timeout_s: 60 },
        { question_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", cancel: true },
        { approval: { url_or_id: id, thread_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", author: "u_mia" }, timeout_s: 60 },
        { approval_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" },
      ],
      clax_where_to_ask: [{}],
      clax_connect_instance: [{ url_or_origin: "https://clax.example/a/7q3k9mzx2b4t", reason: "to read it" }, { request_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", timeout_s: 50 }],
      clax_db_get: [{ url_or_id: id, collection: "tasks", doc_id: "t1" }, { url_or_id: id, collection: "tasks", doc_id: "t1", as_level: "view" }],
      clax_db_list: [{ url_or_id: id, collection: "tasks" }, { url_or_id: id, collection: "tasks", query: { limit: 10, cursor: "t1" } }],
      clax_db_query: [{ url_or_id: id, collection: "tasks", query: { where: [["n", ">", 1]], order_by: { field: "n", direction: "desc" }, limit: 5 } }],
      clax_db_set: [{ url_or_id: id, collection: "tasks", doc_id: "t1", data: { n: 1 } }, { url_or_id: id, collection: "tasks", doc_id: "t1", file_path: "t.json", if_version: 2, as_level: "admin" }],
      clax_db_update: [{ url_or_id: id, collection: "tasks", doc_id: "t1", data: { n: 1 }, if_version: 1 }],
      clax_db_delete: [{ url_or_id: id, collection: "tasks", doc_id: "t1", if_version: 1 }],
      clax_db_str_replace: [{ url_or_id: id, collection: "tasks", doc_id: "t1", field: "html", old_str: "a", new_str: "b", replace_all: true, if_version: 1 }],
      clax_db_batch: [{ url_or_id: id, writes: [{ op: "set", collection: "tasks", doc_id: "t1", data: {} }, { op: "delete", collection: "tasks", doc_id: "t2", if_version: 1 }] }],
      clax_working: [{ url_or_id: id }, { url_or_id: id, thread_ids: ["t1"], message: "m", done: true }, { url_or_id: id, thread_ids: ["t1"], background: true }],
      clax_draft: [
        { url_or_id: id, html: "<p>x</p>" },
        { url_or_id: id, file_path: "a.html", files: { "a.css": { content: "x" }, "b.css": null }, if_version: 1, note: "n" },
        { url_or_id: id, done: true },
      ],
      clax_git_remote: [
        { url_or_id: id, scope: "read" },
        { url_or_id: id, scope: "write" },
      ],
      clax_queue_list: [{}, { queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", state: "claimed", cursor: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }, ...["open", "fix_proposed", "verified", "resolved", "active", "all"].map(state => ({ queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", state }))],
      clax_queue_claim: [{ queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }],
      clax_queue_renew: [{ queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }],
      clax_queue_release: [{ queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }],
      clax_queue_reply: [{ queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", body: "Fixed in r2" }],
      clax_queue_resolve: [{ queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }, { queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", reason: "cannot_reproduce" }],
      clax_queue_get: [{ queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }],
      clax_queue_fix: [
        { queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", summary: "Fixed" },
        { queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", report_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W", summary: "Fixed", url: "https://x", commit: "c", release: "r", verify_url: "https://y", verify_after: "release:1" },
      ],
      clax_queue_watch: [{ queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W" }, { queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", stop: true }],
      clax_queue_file: [
        { queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", title: "Split the page", body: "Two parts" },
        { queue: "01K6AB3Q9X7N2M4P5R6S8T0V1W", title: "Split the page", body: "Two parts", url: "https://x", external_id: "553db32", metadata: { pushed: false } },
      ],
      clax_queue_request: [
        { name: "Acme reports", origins: ["https://app.example.com", "https://app-pr-*.example.com"], reporters_see: "all", note: "for the beta", timeout_s: 60, write_env: "/srv/app/.env" },
        { request_id: "01K6AB3Q9X7N2M4P5R6S8T0V1W" },
      ],
    };
    const invalid: Record<string, Record<string, unknown>[]> = {
      clax_publish: [{ html: "x", bogus: 1 }, { html: "x", files: { "a.css": { content: "x", nope: 1 } } }, { html: "x", files: { "a.css": { content: "x", encoding: "hex" } } }],
      clax_read: [{ url_or_id: id, bogus: 1 }, {}],
      clax_list: [{ scope: "theirs" }, { bogus: 1 }],
      clax_delete: [{ url_or_id: id, bogus: 1 }],
      clax_tag_delete: [{}, { tag: "draft", bogus: 1 }],
      clax_grant_access: [{ url_or_id: id }, { url_or_id: id, kind: "public" }, { url_or_id: id, kind: "sample", bogus: 1 }],
      clax_fork: [{ url_or_id: id, bogus: 1 }, { url_or_id: id, version: -1 }, {}],
      clax_publish_public: [{ url_or_id: id, bogus: 1 }, { url_or_id: id, timeout_s: -1 }, {}],
      clax_open: [{ url_or_id: id, bogus: 1 }],
      clax_pin: [{ url_or_id: id, bogus: 1 }],
      clax_unpin: [{ url_or_id: id, bogus: 1 }],
      clax_tag: [{ add: ["a"] }, { url_or_id: id, bogus: 1 }],
      clax_tags: [{ bogus: 1 }],
      clax_versions: [{}, { url_or_id: id, limit: -1 }, { url_or_id: id, bogus: 1 }],
      clax_permissions: [{}, { url_or_id: id, bogus: 1 }],
      clax_inbox: [{ state: "waiting" }, { limit: -1 }, { bogus: 1 }],
      clax_inbox_mark: [{ item_ids: [{}] }, { all: "yes" }, { bogus: 1 }],
      clax_usage: [{ week: {} }, { bogus: 1 }],
      clax_asset_upload: [{ url_or_id: id, file_path: "a.png", bogus: 1 }],
      clax_status: [{ bogus: 1 }],
      clax_comments_handoff: [{ url_or_id: id }, { url_or_id: id, thread_id: "x", bogus: 1 }],
      clax_comments_read: [{}, { url_or_id: id, bogus: 1 }],
      clax_comments_reply: [{ url_or_id: id, thread_id: "x" }, { url_or_id: id, thread_id: "x", text: "t", bogus: 1 }],
      clax_comments_resolve: [{ url_or_id: id }],
      clax_comments_reopen: [{ url_or_id: id }],
      clax_comments_create: [{ url_or_id: id }, { url_or_id: id, text: "t", author_kind: "viewer" }],
      clax_comments_delete: [{ url_or_id: id }, { url_or_id: id, thread_id: "x", bogus: 1 }],
      clax_watch: [{ url_or_id: id, on: "yes" }],
      clax_wait_for_feedback: [{ timeout_s: -1 }, { bogus: 1 }],
      clax_ask: [{ bogus: 1 }, { questions: [] }, { questions: [{ question: "Q" }] }, { questions: [{ question: "Q", header: "H", nope: 1 }] }, { questions: [{ question: "Q", header: "H", options: [{ label: "A", nope: 1 }] }] }, { approval: { thread_id: "x", nope: 1 } }],
      clax_where_to_ask: [{ bogus: 1 }],
      clax_connect_instance: [{ bogus: 1 }, { timeout_s: -1 }],
      clax_working: [{ url_or_id: id, done: "yes" }, { url_or_id: id, bogus: 1 }, { url_or_id: id, background: "yes" }],
      clax_git_remote: [{ url_or_id: id }, { url_or_id: id, scope: "admin" }, { url_or_id: id, scope: "read", bogus: 1 }],
      clax_draft: [{ html: "<p>x</p>" }, { url_or_id: id, bogus: 1 }, { url_or_id: id, done: "yes" }, { url_or_id: id, files: { "a.css": { content: "x", nope: 1 } } }],
      clax_db_get: [{ url_or_id: id, collection: "tasks" }, { url_or_id: id, collection: "tasks", doc_id: "t1", as_level: "owner" }],
      clax_db_query: [{ url_or_id: id, collection: "tasks", query: { bogus: 1 } }],
      clax_db_set: [{ url_or_id: id, collection: "tasks", doc_id: "t1", data: { n: 1 }, if_version: 0 }, { url_or_id: id, collection: "tasks", doc_id: "t1", bogus: 1 }],
      clax_db_batch: [{ url_or_id: id, writes: [] }, { url_or_id: id, writes: [{ op: "move", collection: "tasks", doc_id: "t1" }] }],
      clax_queue_list: [{ state: "taken" }, { bogus: 1 }],
      clax_queue_claim: [{ queue: "q" }, { report_id: "r" }, { queue: "q", report_id: "r", bogus: 1 }],
      clax_queue_reply: [{ queue: "q", report_id: "r" }],
      clax_queue_resolve: [{ queue: "q", report_id: "r", reason: "fixed_it" }],
      clax_queue_get: [{ queue: "q" }, { queue: "q", report_id: "r", capture: 1 }],
      clax_queue_fix: [{ queue: "q", report_id: "r" }, { queue: "q", report_id: "r", summary: "s", fence: 3 }],
      clax_queue_watch: [{}, { queue: "q", stop: "yes" }],
      clax_queue_file: [{ queue: "q", title: "t" }, { queue: "q", title: "t", body: "b", reporter_id: "someone" }, { queue: "q", title: "t", body: "b", metadata: "x" }],
      clax_queue_request: [{ bogus: 1 }, { name: "n", reporters_see: "some" }, { timeout_s: -1 }],
    };
    expect(Object.keys(valid).sort()).toEqual([...TOOLS].sort());
    const check = (name: string, args: Record<string, unknown>) =>
      validateToolArguments(pi.tools.get(name) as unknown as Tool, { type: "toolCall", id: "1", name, arguments: structuredClone(args) });
    for (const [name, cases] of Object.entries(valid)) for (const args of cases) expect(() => check(name, args), `${name} ${JSON.stringify(args)}`).not.toThrow();
    for (const [name, cases] of Object.entries(invalid)) for (const args of cases) expect(() => check(name, args), `${name} ${JSON.stringify(args)}`).toThrow();
  });

  it("the clax command reports status and lists artifacts", async () => {
    const { pi, ctx, notes } = load(daemon.home, "pi-command");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    json(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<title>cmd</title>", title: "Command page" }, ctx));
    await pi.runCommand("clax", "status", ctx);
    expect(notes.at(-1)?.message).toMatch(/^clax daemon at http:\/\/localhost:\d+ \(v[^)]+\), session /);
    await pi.runCommand("clax", "list", ctx);
    expect(notes.at(-1)?.message).toContain("Command page");
    await pi.runCommand("clax", "bogus", ctx);
    expect(notes.at(-1)).toMatchObject({ type: "error" });
    expect(notes.at(-1)?.message).toContain("usage: /clax open [ID] | list | status");
  });
});

/** The cookie of a browser of this machine's with no name, one per daemon. */
const browsers = new Map<string, Promise<string>>();
const browserCookie = (d: { base: string; token: string } = daemon) => {
  const c = browsers.get(d.base) ?? viewerCookie(d);
  browsers.set(d.base, c);
  return c;
};

/** Creates a thread on version 1 as a browser of this machine's does; `@agent` in `body` sends it. */
async function browserThread(aid: string, body: string, d: { base: string; token: string } = daemon, anchor: object = { kind: "element", selector: "body > h2", quote: "Goals" }): Promise<string> {
  const form = new FormData();
  form.set("anchor", JSON.stringify(anchor));
  form.set("body", body);
  form.set("version", "1");
  const res = await fetch(`${d.base}/api/artifacts/${aid}/threads`, { method: "POST", headers: { cookie: await browserCookie(d) }, body: form });
  expect(res.status).toBe(201);
  return (await res.json()).thread.id;
}

/** A comment on the web page `url` as a named viewer, with its snapshot and
 * clip, as the Chrome extension posts it; the live page's artifact ID and the
 * thread ID. */
async function liveThread(url: string, body: string): Promise<{ aid: string; tid: string }> {
  const cookie = await viewerCookie(daemon);
  const named = await fetch(`${daemon.base}/api/viewers/me`, {
    method: "PUT", headers: { cookie, "content-type": "application/json" }, body: JSON.stringify({ display_name: "Alex" }),
  });
  expect(named.status).toBe(200);
  const form = new FormData();
  form.set("url", url);
  form.set("title", "Settings");
  form.set("anchor", JSON.stringify({ kind: "element", selector: "body", file: "index.html" }));
  form.set("body", body);
  form.set("pending", "[]");
  form.set("snapshot", new Blob(["<!doctype html><p>x"], { type: "text/html" }));
  form.set("clip", new Blob([Buffer.from("89504e470d0a1a0a636c61782d74657374", "hex")], { type: "image/png" }));
  const res = await fetch(`${daemon.base}/api/live/threads`, { method: "POST", headers: { cookie }, body: form });
  expect(res.status).toBe(201);
  const r = await res.json();
  return { aid: r.page.artifact_id, tid: r.thread.id };
}

/** The daemon's ID of the Pi session `harnessId`. */
async function sessionOf(harnessId: string): Promise<string> {
  const s = (await sessions()).find(x => x.harness_session_id === harnessId && x.ended_at === null);
  expect(s, harnessId).toBeDefined();
  return s.id;
}

/** Ends `wait_for_feedback` polls of session `sid` now, as if their wait ran
 * out (a debug-build route), once `n` of them wait. */
async function expireFeedback(sid: string, n = 1): Promise<void> {
  expect((await api(daemon, `/api/_test/sessions/${sid}/feedback/waiters?until=${n}`)).count).toBe(n);
  expect((await api(daemon, `/api/_test/sessions/${sid}/feedback/expire`, { method: "POST", body: "{}" })).expired).toBe(n);
}

/** Ends the poll on question `qid` now, as if its wait ran out (a
 * debug-build route), once it waits. */
async function expireQuestion(qid: string): Promise<void> {
  expect((await api(daemon, `/api/_test/questions/${qid}/waiters?until=1`)).count).toBe(1);
  expect((await api(daemon, `/api/_test/questions/${qid}/expire`, { method: "POST", body: "{}" })).expired).toBe(1);
}

/** The ID of the open question headed `header`, once there is one. */
async function openQuestion(header: string): Promise<string> {
  let id: string | undefined;
  await expect.poll(async () => {
    id = (await api(daemon, "/api/questions?status=open")).questions.find((q: any) => q.questions[0].header === header)?.id;
    return id;
  }).toBeDefined();
  return id!;
}

/** An `ask` question set with one single-select question headed `header`. */
function askBody(header: string) {
  return { source: "ask", questions: [{ question: "Which?", header, options: [{ label: "A" }, { label: "B" }] }] };
}

/** Answers question `qid` with `label` as the owner, in their browser: the
 * token alone would wait for the browser's confirmation while the asking
 * agent is live. */
async function answer(qid: string, label: string): Promise<void> {
  const res = await fetch(`${daemon.base}/api/questions/${qid}/answer`, {
    method: "POST",
    headers: { ...owner, "content-type": "application/json" },
    body: JSON.stringify({ answers: [{ selected: [label] }] }),
  });
  if (res.status !== 200) throw new Error(`answer: HTTP ${res.status} ${await res.text()}`);
}

/** Session `sid` asks a question headed `header`, which the owner answers
 * with `label` while no poll waits on it; its ID. */
async function askAndAnswer(sid: string, header: string, label: string): Promise<string> {
  const qid = (await api(daemon, `/api/sessions/${sid}/questions`, { method: "POST", body: JSON.stringify(askBody(header)) })).question.id;
  await answer(qid, label);
  return qid;
}

/** The JSON block and the trailing block of a tool result. */
function parts(o: { content: { type: string; text?: string }[]; isError: boolean }) {
  expect(o.isError).toBe(false);
  return { json: JSON.parse(o.content[0].text!), trailing: o.content[1]?.text };
}

describe("comments", () => {
  it("tier 1: clax tool results carry pending feedback once", async () => {
    const { pi, ctx } = load(daemon.home, "pi-tier1");
    const p = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi loop" }, ctx)).json;
    await browserThread(p.artifact_id, "@agent make it two columns");
    const r = parts(await pi.callToolAsPi("clax_list", {}, ctx));
    expect(r.json.feedback).toHaveLength(1);
    expect(r.trailing).toMatch(/^---\n\[clax\] 1 comment sent to you:\n\[clax\] Comment sent to you on "Pi loop"/);
    const again = await pi.callToolAsPi("clax_list", {}, ctx);
    expect(again.content).toHaveLength(1);
    expect(parts(again).json.feedback).toEqual([]);
  });

  it("opens a thread as the agent, and reopens one sent to it", async () => {
    const { pi, ctx } = load(daemon.home, "pi-create");
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Drafted" }, ctx)).json.artifact_id;
    const made = parts(await pi.callToolAsPi("clax_comments_create", { url_or_id: aid, text: "Two or three? @agent", selector: "body > h2", quote: "Goals" }, ctx)).json;
    expect(made).toMatchObject({ version: 1, author_kind: "agent", status: "open", feedback: [] });
    const { thread } = await api(daemon, `/api/artifacts/${aid}/threads/${made.thread_id}`);
    expect(thread.anchor).toMatchObject({ kind: "element", selector: "body > h2", quote: "Goals" });
    expect(thread.comments[0]).toMatchObject({ id: made.comment_id, author_kind: "agent", body: "Two or three? @agent" });
    expect(parts(await pi.callToolAsPi("clax_comments_reopen", { url_or_id: aid, thread_id: made.thread_id }, ctx)).json).toMatchObject({ reopened: false });
    const quoted = await pi.callTool("clax_comments_create", { url_or_id: aid, text: "t", quote: "Goals" }, ctx);
    expect(json(quoted).error).toMatchObject({ code: "invalid_args" });

    const sent = await browserThread(aid, "@agent add a legend");
    expect(parts(await pi.callToolAsPi("clax_comments_resolve", { url_or_id: aid, thread_id: sent }, ctx)).json).toMatchObject({ resolved: true });
    expect(parts(await pi.callToolAsPi("clax_comments_reopen", { url_or_id: aid, thread_id: sent }, ctx)).json).toMatchObject({ reopened: true, status: "open" });
  });

  it("deletes only once the person has confirmed that call", async () => {
    const { pi, ctx } = load(daemon.home, "pi-held-delete");
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Held" }, ctx)).json.artifact_id;
    const sent = await browserThread(aid, "@agent drop this thread");
    const confirm = async (id: string) => {
      const res = await fetch(`${daemon.base}/api/confirmations/${id}`, {
        method: "POST", headers: { ...owner, "content-type": "application/json" }, body: JSON.stringify({ approve: true }),
      });
      expect(res.status).toBe(200);
    };
    for (const [tool, args, path, done] of [
      ["clax_comments_delete", { url_or_id: aid, thread_id: sent }, `/api/artifacts/${aid}/threads/${sent}`, { thread_id: sent, deleted: true }],
      ["clax_delete", { url_or_id: aid }, `/api/artifacts/${aid}`, { artifact_id: aid, deleted: true }],
    ] as const) {
      const held = parts(await pi.callToolAsPi(tool, args, ctx)).json;
      expect(held, tool).toMatchObject({ status: "confirmation_pending", call_again: true });
      expect(held.url, tool).toContain(held.confirmation_id);
      await api(daemon, path);
      await confirm(held.confirmation_id);
      expect(parts(await pi.callToolAsPi(tool, { ...args, confirmation_id: held.confirmation_id }, ctx)).json, tool).toMatchObject(done);
      await expect(api(daemon, path), tool).rejects.toThrow("HTTP 404");
    }
    const bad = await pi.callTool("clax_delete", { url_or_id: aid, confirmation_id: "../x" }, ctx);
    expect(json(bad).error).toMatchObject({ code: "invalid_args" });
  });

  it("acknowledges more IDs than one request may carry in chunks", async () => {
    const { pi, ctx } = load(daemon.home, "pi-ack-chunks");
    let client: DaemonClient | undefined;
    const real = DaemonClient.prototype.feedback;
    vi.spyOn(DaemonClient.prototype, "feedback").mockImplementation(function (this: DaemonClient, ...args: Parameters<DaemonClient["feedback"]>) {
      client = this;
      return real.apply(this, args);
    });
    await pi.callToolAsPi("clax_list", {}, ctx);
    expect(client).toBeDefined();
    const ids = Array.from({ length: MAX_ACK_IDS + 1 }, (_, i) => `01J${String(i).padStart(23, "0")}`);
    expect(await client!.ackComments(ids)).toEqual({ acknowledged: 0 });
    expect(await client!.ack(ids)).toEqual({ acknowledged: 0 });
  });

  it("read, reply, resolve, and watch match the MCP tools", async () => {
    const { pi, ctx } = load(daemon.home, "pi-comments");
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi threads" }, ctx)).json.artifact_id;
    const plain = await browserThread(aid, "plain note");
    const sent = await browserThread(aid, "@agent fix it");
    const read = parts(await pi.callToolAsPi("clax_comments_read", { url_or_id: aid }, ctx)).json;
    expect(read.threads.map((t: any) => t.thread_id)).toEqual([plain, sent]);
    expect(read.threads[0].anchor).toMatchObject({ file: "index.html", selector: "body > h2", area: null, summary: "body > h2  «Goals»" });
    expect(read.note).toContain("people viewing the page");
    expect(read.feedback).toEqual([]);
    const area = { x: 0.1, y: 0.2, w: 0.4213, h: 0.18 };
    await browserThread(aid, "what is this gap?", daemon, { kind: "area", selector: "body > h2", area, file: "index.html" });
    const drawn = parts(await pi.callToolAsPi("clax_comments_read", { url_or_id: aid }, ctx)).json.threads.at(-1);
    expect(drawn.anchor).toMatchObject({ kind: "area", area, summary: "area in body > h2 (42% × 18%)" });
    await browserThread(aid, "this thin line", daemon, { kind: "area", selector: "body > h2", area: { x: 0, y: 0.5, w: 0.4213, h: 0.003 }, file: "index.html" });
    const thin = parts(await pi.callToolAsPi("clax_comments_read", { url_or_id: aid }, ctx)).json.threads.at(-1);
    expect(thin.anchor.summary).toBe("area in body > h2 (42% × <1%)");
    await browserThread(aid, "warmer colours", daemon, { kind: "artifact" });
    const whole = parts(await pi.callToolAsPi("clax_comments_read", { url_or_id: aid }, ctx)).json.threads.at(-1);
    expect(whole.anchor).toEqual({ kind: "artifact", selector: null, quote: null, custom_name: null, file: "", area: null, summary: "the whole artifact" });
    expect(parts(await pi.callToolAsPi("clax_comments_reply", { url_or_id: aid, thread_id: plain, text: "ok" }, ctx)).json).toMatchObject({ replied: false });
    expect(parts(await pi.callToolAsPi("clax_comments_reply", { url_or_id: aid, thread_id: sent, text: "Fixed." }, ctx)).json).toMatchObject({ replied: true });
    expect(parts(await pi.callToolAsPi("clax_comments_resolve", { url_or_id: aid, thread_id: sent }, ctx)).json).toMatchObject({ resolved: true, status: "resolved" });
    const t = await api(daemon, `/api/artifacts/${aid}/threads/${sent}`);
    expect(t.thread.comments[1]).toMatchObject({ author_kind: "agent", author_name: "pi" });
    expect(parts(await pi.callToolAsPi("clax_watch", { url_or_id: aid, replies: false }, ctx)).json).toMatchObject({ watching: true, replies_armed: false, wake: { when_idle: false, via: null } });
    const status = parts(await pi.callToolAsPi("clax_status", {}, ctx)).json;
    expect(status.watches[0]).toMatchObject({ artifact_id: aid, replies_armed: false });
    // No session_start here, so no injection loop polls: nothing wakes it.
    expect(status.push).toMatchObject({ tier: "inject", available: false });
  });

  it("watch says a comment wakes the session only while the injection loop runs", async () => {
    const { pi, ctx } = load(daemon.home, "pi-wake");
    // Before session_start the loop cannot run: nothing wakes the session.
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi wake" }, ctx)).json.artifact_id;
    const before = parts(await pi.callToolAsPi("clax_watch", { url_or_id: aid }, ctx)).json.wake;
    expect(before).toMatchObject({ when_idle: false, via: null });
    expect(before.reason).toContain("injection loop is not running");
    expect(before.do).toContain("Tell the person");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const after = parts(await pi.callToolAsPi("clax_watch", { url_or_id: aid }, ctx)).json.wake;
    expect(after).toMatchObject({ when_idle: true, via: "inject", sure: true });
    // Once the session shuts down, the loop is stopped.
    await pi.emit("session_shutdown", { type: "session_shutdown", reason: "quit" }, ctx);
    const ended = parts(await pi.callToolAsPi("clax_watch", { url_or_id: aid }, ctx)).json.wake;
    expect(ended).toMatchObject({ when_idle: false });
  });

  it("watch, comments_read, and wait_for_feedback take a page URL", async () => {
    const { pi, ctx } = load(daemon.home, "pi-live");
    const w = parts(await pi.callToolAsPi("clax_watch", { url_or_id: "http://localhost:5173/" }, ctx)).json;
    expect(w).toMatchObject({ page_url: "http://localhost:5173/", scope: "http://localhost:5173/*", watching: true, replies_armed: true, site: { name: "http://localhost:5173", joined: false, origins: ["http://localhost:5173"] } });
    expect(w.url).toMatch(new RegExp(`/a/${w.artifact_id}$`));
    // `@agent` sends the thread.
    const { aid, tid } = await liveThread("http://localhost:5173/settings", "@agent the button overflows");
    const waited = await pi.callToolAsPi("clax_wait_for_feedback", { url_or_id: "http://localhost:5173/settings", timeout_s: 5 }, ctx);
    const got = parts(waited);
    expect(got.json.feedback).toHaveLength(1);
    expect(got.json.feedback[0]).toMatchObject({ thread_id: tid, live: { page_url: "http://localhost:5173/settings" } });
    expect(got.trailing).toContain("(live page http://localhost:5173/settings; Clax view ");
    const read = parts(await pi.callToolAsPi("clax_comments_read", { url_or_id: "http://localhost:5173/settings" }, ctx)).json;
    expect(read.artifact_id).toBe(aid);
    expect(read.threads[0]).toMatchObject({ thread_id: tid, page_url: "http://localhost:5173/settings", addressed_pending: false });
    expect(read.threads[0].snapshot_path).toMatch(/\/versions\/1\/index\.html$/);
    const never = await pi.callTool("clax_comments_read", { url_or_id: "http://localhost:5173/never" }, ctx);
    expect(never.isError).toBe(true);
    expect(json(never).error.code).toBe("invalid_id");
    const off = parts(await pi.callToolAsPi("clax_watch", { url_or_id: "http://localhost:5173/", on: false }, ctx)).json;
    expect(off).toMatchObject({ page_url: "http://localhost:5173/", watching: false });
    const offRoute = parts(await pi.callToolAsPi("clax_watch", { url_or_id: "http://localhost:5173/settings?tab=b#x", on: false }, ctx)).json;
    expect(offRoute).toMatchObject({ page_url: "http://localhost:5173/settings", watching: false });
  });

  it("wait_for_feedback returns on a send, not at its timeout, and asks to call again", async () => {
    const { pi, ctx } = load(daemon.home, "pi-wait");
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi wait" }, ctx)).json.artifact_id;
    const sid = await sessionOf("pi-wait");
    // The longest wait: only the send can end it within the test's time.
    const waiting = pi.callToolAsPi("clax_wait_for_feedback", { url_or_id: aid, timeout_s: 600 }, ctx);
    expect((await api(daemon, `/api/_test/sessions/${sid}/feedback/waiters?until=1`)).count).toBe(1);
    await browserThread(aid, "@agent live");
    const r = parts(await waiting);
    expect(r.json).toMatchObject({ call_again: false });
    expect(r.json.feedback).toHaveLength(1);
    const empty = pi.callToolAsPi("clax_wait_for_feedback", { timeout_s: 30 }, ctx);
    await expireFeedback(sid);
    expect(parts(await empty).json).toEqual({ feedback: [], waited_s: 0, call_again: true });
  });

  it("tier 5: the extension long-polls and hands comments to Pi as a follow-up", async () => {
    const polls = trackPolls("pi-inject");
    const { pi, ctx } = load(daemon.home, "pi-inject");
    await pi.emit("session_start", {}, ctx);
    const aid = parts(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi inject" }, ctx)).json.artifact_id;
    await browserThread(aid, "@agent please shorten it");
    await expect.poll(() => pi.sent.length).toBe(1);
    expect(pi.sent[0].options).toEqual({ deliverAs: "followUp" });
    expect(String(pi.sent[0].content)).toMatch(/^\[clax\] 1 comment sent to you:\n\[clax\] Comment sent to you on "Pi inject"/);
    // Shutdown aborts the loop's poll; the loop never polls or sends once it is aborted.
    await pi.emit("session_shutdown", {}, ctx);
    expect(polls.length).toBeGreaterThan(0);
    for (const poll of polls) expect(poll.signal.aborted).toBe(true);
    await Promise.all(polls.map(poll => poll.settled));
    expect(pi.sent).toHaveLength(1);
  });

  it("tier 5 yields to wait_for_feedback: a comment sent during the wait goes to the wait", async () => {
    const polls = trackPolls("pi-inject-wait");
    const { pi, ctx } = load(daemon.home, "pi-inject-wait");
    await pi.emit("session_start", {}, ctx);
    await expect.poll(() => polls.length).toBe(1);
    const aid = parts(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi inject wait" }, ctx)).json.artifact_id;
    const sid = await sessionOf("pi-inject-wait");
    const waiting = pi.callToolAsPi("clax_wait_for_feedback", { url_or_id: aid, timeout_s: 600 }, ctx);
    expect((await api(daemon, `/api/_test/sessions/${sid}/feedback/waiters?until=1`)).count).toBe(1);
    await browserThread(aid, "@agent during the wait");
    const got = parts(await waiting).json;
    expect(got.feedback).toHaveLength(1);
    expect(pi.sent).toHaveLength(0);
  });

  it("tier 5 yields to wait_for_feedback: a loop started during the wait holds until it ends, then polls", async () => {
    // session_start finds no daemon, so the loop starts at the first tool
    // result after the daemon appears, which comes while the wait is in progress.
    const home = join(scratch, "inject-yield");
    mkdirSync(home, { recursive: true });
    const pi = new FakePi();
    // A clock that never moves: every empty answer came back at once.
    claxExtension({ home, env: withBin(join(scratch, "no-such-clax")), now: () => 0 })(pi.api);
    const { ctx } = fakeContext(scratch, "pi-inject-yield");
    loaded.push({ pi, ctx });
    await pi.emit("session_start", {}, ctx);
    copyFileSync(join(daemon.home, "daemon.json"), join(home, "daemon.json"));
    const aid = parts(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi inject yield" }, ctx)).json.artifact_id;
    const sid = await sessionOf("pi-inject-yield");
    const polls = trackPolls("pi-inject-yield");
    const pauses = trackTimers(INJECT_RETRY_MS);
    // wait_for_feedback's result carries no tier 1 feedback and so does not start the loop.
    const waiting = pi.callToolAsPi("clax_wait_for_feedback", { url_or_id: aid, timeout_s: 600 }, ctx);
    expect((await api(daemon, `/api/_test/sessions/${sid}/feedback/waiters?until=1`)).count).toBe(1);
    expect(pollsSeen(polls)).toHaveLength(0);
    // The status result starts the loop, which makes no poll and no pause while
    // the wait runs: the loop starts within the result's handler and holds
    // before its first await, so both would be seen once the call returns.
    parts(await pi.callToolAsPi("clax_status", {}, ctx));
    expect(pollsSeen(polls)).toHaveLength(0);
    expect(pauses.created.size).toBe(0);
    await browserThread(aid, "@agent during the wait");
    expect(parts(await waiting).json.feedback).toHaveLength(1);
    // The wait ended: the loop polls at once.
    await expect.poll(() => polls.length).toBe(1);
    expect(pauses.created.size).toBe(0);
    expect(pi.sent).toHaveLength(0);
  });

  // The fake daemon answers as the daemon does: a parked inject poll is woken
  // empty when a wait starts, and an inject poll during a wait answers empty
  // at once. The poll was parked under or over INJECT_EARLY_MS when the wait
  // began; neither changes what the loop does. Timers are fake and never
  // advanced, so a retry pause would never end.
  it.each([0, 2_000])("tier 5 holds while wait_for_feedback runs and polls again as soon as it ends (parked %i ms)", async parkedMs => {
    const empty = { feedback: [], answers: [], text: null, waited_s: 0 };
    const parked: ((body: unknown) => void)[] = [];
    let inWait = false;
    let endWait: (() => void) | undefined;
    const fake = await fakeDaemonHome((req, reply) => {
      if (!req.url?.startsWith("/api/sessions/s1/feedback")) return false;
      const tier = new URL(req.url, "http://x").searchParams.get("tier");
      if (tier === "inject") {
        if (inWait) reply(empty);
        else parked.push(reply);
      } else if (tier === "wait") {
        inWait = true;
        for (const r of parked.splice(0)) r(empty);
        endWait = () => { inWait = false; reply(empty); };
      } else return false;
    });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const pauses = trackTimers(INJECT_RETRY_MS);
      const polls = trackPolls(`pi-inject-hold-${parkedMs}`);
      let clock = 0;
      const pi = new FakePi();
      claxExtension({ home: fake.home, env: withBin(join(scratch, "no-such-clax")), now: () => clock, startBudget: unbounded })(pi.api);
      const { ctx } = fakeContext(scratch, `pi-inject-hold-${parkedMs}`);
      loaded.push({ pi, ctx });
      await pi.emit("session_start", {}, ctx);
      await expect.poll(() => parked.length).toBe(1);
      clock += parkedMs;
      const waiting = pi.callToolAsPi("clax_wait_for_feedback", { timeout_s: 600 }, ctx);
      await expect.poll(() => endWait !== undefined).toBe(true);
      // The woken poll answered empty; the loop neither polls again nor pauses
      // (either would be seen once the poll has settled: see Poll).
      expect(await polls[0].settled).toBe("answered");
      expect(pollsSeen(polls)).toHaveLength(1);
      expect(pauses.created.size).toBe(0);
      endWait!();
      expect(parts(await waiting).json).toEqual({ feedback: [], waited_s: 0, call_again: true });
      // Polled again with no timer run: the next poll parks.
      await expect.poll(() => parked.length).toBe(1);
      expect(pollsSeen(polls)).toHaveLength(2);
      expect(pauses.created.size).toBe(0);
      await pi.emit("session_shutdown", {}, ctx);
      loaded.splice(loaded.findIndex(l => l.pi === pi), 1);
    } finally {
      vi.useRealTimers();
      fake.close();
    }
  });

  // A wait that starts and ends while the loop's poll is in flight (one that
  // finds pending feedback at once): the poll, woken empty by the wait's
  // start, answers after the wait ended. It answered for the wait, not
  // early, so the loop polls again at once rather than taking a retry pause.
  it("tier 5 polls again at once after a wait that started and ended during one poll", async () => {
    const empty = { feedback: [], answers: [], text: null, waited_s: 0 };
    const parked: ((body: unknown) => void)[] = [];
    const fake = await fakeDaemonHome((req, reply) => {
      if (!req.url?.startsWith("/api/sessions/s1/feedback")) return false;
      const tier = new URL(req.url, "http://x").searchParams.get("tier");
      if (tier === "inject") parked.push(reply);
      else if (tier === "wait") reply(empty);
      else return false;
    });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const pauses = trackTimers(INJECT_RETRY_MS);
      const polls = trackPolls("pi-inject-epoch");
      const pi = new FakePi();
      // A clock that never moves: an empty answer looks early.
      claxExtension({ home: fake.home, env: withBin(join(scratch, "no-such-clax")), now: () => 0, startBudget: unbounded })(pi.api);
      const { ctx } = fakeContext(scratch, "pi-inject-epoch");
      loaded.push({ pi, ctx });
      await pi.emit("session_start", {}, ctx);
      await expect.poll(() => parked.length).toBe(1);
      parts(await pi.callToolAsPi("clax_wait_for_feedback", { timeout_s: 5 }, ctx));
      parked.shift()!(empty);
      expect(await polls[0].settled).toBe("answered");
      await expect.poll(() => parked.length).toBe(1);
      expect(pollsSeen(polls)).toHaveLength(2);
      expect(pauses.created.size).toBe(0);
    } finally {
      vi.useRealTimers();
      fake.close();
    }
  });

  // An aborted wait_for_feedback (the person stopped the turn) ends its
  // request, and the loop's hold with it, at once: no timer runs before the
  // loop polls again.
  it("tier 5 resumes at once when a wait_for_feedback call is aborted", async () => {
    const empty = { feedback: [], answers: [], text: null, waited_s: 0 };
    const parked: ((body: unknown) => void)[] = [];
    let waitClosed = false;
    const fake = await fakeDaemonHome((req, reply) => {
      if (!req.url?.startsWith("/api/sessions/s1/feedback")) return false;
      const tier = new URL(req.url, "http://x").searchParams.get("tier");
      if (tier === "inject") parked.push(reply);
      else if (tier === "wait") {
        // Never answered: only the abort ends it. A parked inject poll is woken empty.
        req.on("close", () => { waitClosed = true; });
        for (const r of parked.splice(0)) r(empty);
      } else return false;
    });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const pauses = trackTimers(INJECT_RETRY_MS);
      const polls = trackPolls("pi-inject-abort");
      const pi = new FakePi();
      claxExtension({ home: fake.home, env: withBin(join(scratch, "no-such-clax")), now: () => 0, startBudget: unbounded })(pi.api);
      const { ctx } = fakeContext(scratch, "pi-inject-abort");
      loaded.push({ pi, ctx });
      await pi.emit("session_start", {}, ctx);
      await expect.poll(() => parked.length).toBe(1);
      const stop = new AbortController();
      const waiting = pi.callTool("clax_wait_for_feedback", { timeout_s: 600 }, ctx, "call-1", stop.signal);
      expect(await polls[0].settled).toBe("answered");
      expect(pollsSeen(polls)).toHaveLength(1);
      stop.abort();
      expect((await waiting).isError).toBe(true);
      await expect.poll(() => waitClosed).toBe(true);
      await expect.poll(() => parked.length).toBe(1);
      expect(pollsSeen(polls)).toHaveLength(2);
      expect(pauses.created.size).toBe(0);
    } finally {
      vi.useRealTimers();
      fake.close();
    }
  });

  it("tier 1 leaves error results alone and the feedback pending", async () => {
    const { pi, ctx } = load(daemon.home, "pi-tier1-error");
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi error" }, ctx)).json.artifact_id;
    await browserThread(aid, "@agent after the error");
    const failed = await pi.callToolAsPi("clax_read", { url_or_id: aid, path: "missing.css" }, ctx);
    expect(failed.isError).toBe(true);
    expect(failed.content).toHaveLength(1);
    expect(json(failed)).toMatchObject({ error: { code: "not_found" }, feedback: [] });
    expect(parts(await pi.callToolAsPi("clax_list", {}, ctx)).json.feedback).toHaveLength(1);
  });

  it("tier 1 does not piggyback on wait_for_feedback or on tools it did not register", async () => {
    const { pi, ctx } = load(daemon.home, "pi-tier1-skip");
    const a = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi quiet" }, ctx)).json.artifact_id;
    const b = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi busy" }, ctx)).json.artifact_id;
    await browserThread(b, "@agent on the other page");
    // Waiting on `a` hands over nothing; the comment on `b` is not appended.
    const waiting = pi.callToolAsPi("clax_wait_for_feedback", { url_or_id: a, timeout_s: 30 }, ctx);
    await expireFeedback(await sessionOf("pi-tier1-skip"));
    const waited = await waiting;
    expect(waited.content).toHaveLength(1);
    expect(parts(waited).json).toEqual({ feedback: [], waited_s: 0, call_again: true });
    const foreign = { type: "tool_result", toolName: "clax_foreign", toolCallId: "call-2", input: {}, content: [{ type: "text", text: "{}" }], isError: false, details: undefined };
    for (const h of pi.handlers.get("tool_result") ?? []) expect(await h(foreign, ctx)).toBeUndefined();
    expect(parts(await pi.callToolAsPi("clax_list", {}, ctx)).json.feedback).toHaveLength(1);
  });

  it("wait_for_feedback hands over a late answer and ends the wait", async () => {
    const { pi, ctx } = load(daemon.home, "pi-late-wait");
    parts(await pi.callToolAsPi("clax_list", {}, ctx));
    const sid = await sessionOf("pi-late-wait");
    const qid = await askAndAnswer(sid, "Layout", "A");
    const r = parts(await pi.callToolAsPi("clax_wait_for_feedback", { timeout_s: 5 }, ctx));
    expect(r.json).toMatchObject({ feedback: [], call_again: false });
    expect(r.json.answers.map((a: any) => a.id)).toEqual([qid]);
    expect(r.trailing).toMatch(new RegExp(`^---\\n\\[clax\\] The person answered your question "Layout" \\(${qid}, asked `));
    // Handed over once.
    expect(parts(await pi.callToolAsPi("clax_list", {}, ctx)).json.answers).toBeUndefined();
  });

  it("tier 1 hands over a late answer with no feedback beside it, once", async () => {
    const { pi, ctx } = load(daemon.home, "pi-late-tier1");
    parts(await pi.callToolAsPi("clax_list", {}, ctx));
    const sid = await sessionOf("pi-late-tier1");
    const qid = await askAndAnswer(sid, "Data", "B");
    const r = parts(await pi.callToolAsPi("clax_list", {}, ctx));
    expect(r.json.feedback).toEqual([]);
    expect(r.json.answers.map((a: any) => a.id)).toEqual([qid]);
    expect(r.trailing).toContain(`[clax] The person answered your question "Data" (${qid}`);
    const again = await pi.callToolAsPi("clax_list", {}, ctx);
    expect(again.content).toHaveLength(1);
    expect(parts(again).json.answers).toBeUndefined();
  });

  it("an answer given during wait_for_feedback goes to the wait, not the injection loop", async () => {
    const { pi, ctx } = load(daemon.home, "pi-late-inject");
    await pi.emit("session_start", {}, ctx);
    const sid = await sessionOf("pi-late-inject");
    const qid = (await api(daemon, `/api/sessions/${sid}/questions`, { method: "POST", body: JSON.stringify(askBody("Scope")) })).question.id;
    // The longest wait: only the answer can end it within the test's time.
    const waiting = pi.callToolAsPi("clax_wait_for_feedback", { timeout_s: 600 }, ctx);
    expect((await api(daemon, `/api/_test/sessions/${sid}/feedback/waiters?until=1`)).count).toBe(1);
    await answer(qid, "A");
    const got = parts(await waiting);
    expect(got.json.answers.map((a: any) => a.id)).toEqual([qid]);
    expect(got.json.call_again).toBe(false);
    expect(pi.sent).toHaveLength(0);
  });

  it("clax_where_to_ask says where to ask, as the daemon suggests it", async () => {
    const { pi, ctx } = load(daemon.home, "pi-where-to-ask");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const r = parts(await pi.callTool("clax_where_to_ask", {}, ctx)).json;
    expect(r).toMatchObject({ surface: "terminal", confidence: "clear" });
    expect(r.why).toContain("No Clax tab");
  });

  it("a prompt typed in Pi is terminal activity, and a message an extension sent is not", async () => {
    const { pi, ctx } = load(daemon.home, "pi-input");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const sid = await sessionOf("pi-input");
    const signals = async () => (await api(daemon, `/api/sessions/${sid}/where-to-ask`)).signals;
    const note = DaemonClient.prototype.noteTerminal;
    const spy = vi.spyOn(DaemonClient.prototype, "noteTerminal").mockImplementation(function (this: DaemonClient) { return note.call(this); });
    try {
      await pi.emit("input", { type: "input", text: "[clax] a comment", source: "extension" }, ctx);
      expect(spy).not.toHaveBeenCalled();
      await pi.emit("input", { type: "input", text: "make it blue", source: "interactive" }, ctx);
      expect(spy).toHaveBeenCalledTimes(1);
    } finally {
      spy.mockRestore();
    }
    await expect.poll(async () => (await signals()).terminal_at).not.toBeNull();
    expect((await signals()).terminal_inferred).toBe(false);
  });

  it("clax_ask asks to call again while no answer came, with late answers apart from its reply", async () => {
    const { pi, ctx } = load(daemon.home, "pi-ask");
    parts(await pi.callToolAsPi("clax_list", {}, ctx));
    const sid = await sessionOf("pi-ask");
    // An earlier question, answered while nothing waits on it: a late answer.
    const late = await askAndAnswer(sid, "Earlier", "A");
    const asking = pi.callToolAsPi("clax_ask", { questions: askBody("Pick").questions, timeout_s: 30 }, ctx);
    await expireQuestion(await openQuestion("Pick"));
    const first = parts(await asking).json;
    expect(first).toMatchObject({ status: "open", reply: null, call_again: true, surface_open: false, feedback: [] });
    expect(first.answers.map((a: any) => a.id)).toEqual([late]);
    const qid: string = first.question_id;
    expect(first.url).toMatch(new RegExp(`^http://localhost:\\d+/inbox\\?q=${qid}$`));
    const waiting = pi.callToolAsPi("clax_ask", { question_id: qid, timeout_s: 30 }, ctx);
    expect((await api(daemon, `/api/_test/questions/${qid}/waiters?until=1`)).count).toBe(1);
    await answer(qid, "B");
    const got = parts(await waiting).json;
    expect(got).toMatchObject({ question_id: qid, status: "answered", call_again: false, note: expect.stringContaining("own words") });
    expect(got.reply).toEqual([{ question: "Which?", header: "Pick", selected: ["B"], text: null }]);
    expect(got.answers).toBeUndefined();
    expect(got.surface_open).toBeUndefined();
    // Handed over once: no feedback tier repeats it.
    expect(parts(await pi.callToolAsPi("clax_list", {}, ctx)).json.answers).toBeUndefined();
  });

  it("clax_ask returns its own answer in reply and an earlier question's in answers", async () => {
    const { pi, ctx } = load(daemon.home, "pi-ask-two");
    parts(await pi.callToolAsPi("clax_list", {}, ctx));
    const sid = await sessionOf("pi-ask-two");
    // Q1 is open and no call waits on it (as after call_again); Q2 is asked.
    const q1 = (await api(daemon, `/api/sessions/${sid}/questions`, { method: "POST", body: JSON.stringify(askBody("One")) })).question.id;
    const waiting = pi.callToolAsPi("clax_ask", { questions: askBody("Two").questions, timeout_s: 30 }, ctx);
    const q2 = await openQuestion("Two");
    expect((await api(daemon, `/api/_test/questions/${q2}/waiters?until=1`)).count).toBe(1);
    await answer(q1, "A");
    await answer(q2, "B");
    const got = parts(await waiting).json;
    expect(got.question_id).toBe(q2);
    expect(got.reply).toEqual([{ question: "Which?", header: "Two", selected: ["B"], text: null }]);
    expect(got.answers.map((a: any) => a.id)).toEqual([q1]);
    expect(parts(await pi.callToolAsPi("clax_list", {}, ctx)).json.answers).toBeUndefined();
  });

  it("clax_ask cancels, refuses another session's question, and checks its arguments", async () => {
    const { pi, ctx } = load(daemon.home, "pi-ask-cancel");
    const other = load(daemon.home, "pi-ask-other");
    parts(await pi.callToolAsPi("clax_list", {}, ctx));
    const sid = await sessionOf("pi-ask-cancel");
    const qid = (await api(daemon, `/api/sessions/${sid}/questions`, { method: "POST", body: JSON.stringify(askBody("Scope")) })).question.id;
    const foreign = await other.pi.callTool("clax_ask", { question_id: qid }, other.ctx);
    expect(json(foreign).error.code).toBe("not_found");
    const c = parts(await pi.callToolAsPi("clax_ask", { question_id: qid, cancel: true }, ctx)).json;
    expect(c).toMatchObject({ status: "withdrawn", reply: null, call_again: false });
    // A second ask that was answered before it was cancelled hands the answer over.
    const q2 = await askAndAnswer(sid, "Later", "A");
    const c2 = parts(await pi.callToolAsPi("clax_ask", { question_id: q2, cancel: true }, ctx)).json;
    expect(c2).toMatchObject({ status: "answered", reply: [{ header: "Later", selected: ["A"] }] });
    for (const args of [{}, { question_id: "../x" }, { questions: askBody("H").questions, cancel: true }, { questions: askBody("H").questions, question_id: qid }]) {
      const r = await pi.callTool("clax_ask", args, ctx);
      expect(json(r).error.code, JSON.stringify(args)).toBe("invalid_args");
    }
    const long = await pi.callTool("clax_ask", { questions: askBody("Thirteen char").questions }, ctx);
    expect(json(long).error.code).toBe("invalid_question");
  });

  it("clax_ask places a question in its thread, says what to tell the terminal, and shows an in-terminal question in the inbox without waiting", async () => {
    const { pi, ctx } = load(daemon.home, "pi-thread-ask");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const aid = parts(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Thread ask" }, ctx)).json.artifact_id;
    const tid = await browserThread(aid, "Which?");
    const asking = pi.callToolAsPi("clax_ask", { questions: askBody("Placed").questions, url_or_id: aid, thread_id: tid, timeout_s: 30 }, ctx);
    await expireQuestion(await openQuestion("Placed"));
    const r = parts(await asking).json;
    expect(r.url).toMatch(new RegExp(`/a/${aid}\\?thread=${tid}$`));
    expect(r.tell_terminal).toBe(`Asked in Clax: ${r.url}`);
    expect(["clax", "terminal"]).toContain(r.where_to_ask.surface);
    const n = parts(await pi.callToolAsPi("clax_ask", { questions: [{ question: "Which layout?", header: "Layout" }], in_terminal: true }, ctx)).json;
    expect(n).toMatchObject({ in_terminal: true, status: "open", call_again: false });
    expect(n.url).toMatch(new RegExp(`/inbox\\?q=${n.question_id}$`));
    expect(n.tell_terminal).toBeUndefined();
    expect(n.surface_open).toBeUndefined();
    const item = (await api(daemon, "/api/inbox?kind=question")).items.find((i: any) => i.question?.id === n.question_id);
    expect(item).toMatchObject({ url: `/inbox?q=${n.question_id}`, question: { in_terminal: true } });
    expect(parts(await pi.callToolAsPi("clax_ask", { question_id: n.question_id, cancel: true }, ctx)).json.status).toBe("withdrawn");
    const other = parts(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Other</h2>", title: "Other page" }, ctx)).json.artifact_id;
    const elsewhere = await pi.callTool("clax_ask", { questions: askBody("Pick").questions, url_or_id: other, thread_id: tid }, ctx);
    expect(json(elsewhere).error.code).toBe("invalid_thread");
    for (const args of [
      { questions: askBody("Pick").questions, url_or_id: aid, thread_id: "../x" },
      { questions: askBody("Pick").questions, thread_id: tid },
      { question_id: n.question_id, in_terminal: true },
      { approval: { url_or_id: aid }, thread_id: tid },
      { approval: { url_or_id: aid }, in_terminal: true },
    ]) {
      const bad = await pi.callTool("clax_ask", args, ctx);
      expect(json(bad).error.code, JSON.stringify(args)).toBe("invalid_args");
    }
  });

  it("sends addressed with a reply, which the daemon refuses on an artifact", async () => {
    const { pi, ctx } = load(daemon.home, "pi-addressed");
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi addressed" }, ctx)).json.artifact_id;
    const sent = await browserThread(aid, "@agent fix it");
    const res = await pi.callTool("clax_comments_reply", { url_or_id: aid, thread_id: sent, text: "Fixed.", addressed: true }, ctx);
    expect(res.isError).toBe(true);
    expect(json(res).error).toMatchObject({ code: "invalid_args", message: "addressed is for live pages; publish with addresses instead" });
    const t = await api(daemon, `/api/artifacts/${aid}/threads/${sent}`);
    expect(t.thread.comments).toHaveLength(1);
  });

  it("refuses a thread ID that is not a canonical ULID", async () => {
    const { pi, ctx } = load(daemon.home, "pi-bad-thread");
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi ULID" }, ctx)).json.artifact_id;
    const res = await pi.callTool("clax_comments_read", { url_or_id: aid, thread_id: "81K6AB3Q9X7N2M4P5R6S8T0V1W" }, ctx);
    expect(res.isError).toBe(true);
    expect(json(res).error).toEqual({ code: "invalid_args", message: "'81K6AB3Q9X7N2M4P5R6S8T0V1W' is not a thread ID" });
  });

  it("session_shutdown stops the injection loop during its poll without leaving a retry timer", async () => {
    const polls = trackPolls("pi-inject-stop");
    const { pi, ctx } = load(daemon.home, "pi-inject-stop");
    await pi.emit("session_start", {}, ctx);
    await expect.poll(() => polls.length).toBe(1);
    const pauses = trackTimers(INJECT_RETRY_MS);
    await pi.emit("session_shutdown", {}, ctx);
    // The aborted poll settles, and the loop, which awaited it first, has returned.
    expect(await polls[0].settled).toBe("failed");
    expect(pollsSeen(polls)).toHaveLength(1);
    expect(pauses.alive()).toHaveLength(0);
  });

  it("pauses the injection loop after an answer that came back empty at once, until session_shutdown clears the pause", async () => {
    let polls = 0;
    const fake = await fakeDaemonHome((req, reply) => {
      if (req.url?.startsWith("/api/sessions/s1/feedback")) { polls++; return reply({ feedback: [], text: null, waited_s: 0 }); }
      return false;
    });
    // A pause that outlasts the test, so only shutdown ends it.
    const injectRetryMs = 3_600_000;
    const pauses = trackTimers(injectRetryMs);
    try {
      const pi = new FakePi();
      // A clock that never moves: every empty answer came back at once.
      claxExtension({ home: fake.home, env: withBin(join(scratch, "no-such-clax")), injectRetryMs, now: () => 0, startBudget: unbounded })(pi.api);
      const { ctx } = fakeContext(scratch, "pi-inject-empty");
      loaded.push({ pi, ctx });
      await pi.emit("session_start", {}, ctx);
      await expect.poll(() => pauses.created.size).toBe(1);
      expect(polls).toBe(1);
      await pi.emit("session_shutdown", {}, ctx);
      expect(pauses.alive()).toHaveLength(0);
      expect(polls).toBe(1);
    } finally {
      fake.close();
    }
  });

  it("ends the injection loop quietly when Pi refuses the message it hands over", async () => {
    let polls = 0;
    const fake = await fakeDaemonHome((req, reply) => {
      // The first poll hands over feedback; any later one is parked for good.
      if (req.url?.startsWith("/api/sessions/s1/feedback")) { if (++polls === 1) reply({ feedback: [], text: "[clax] 1 comment sent to you", waited_s: 0 }); return; }
      return false;
    });
    const rejections: unknown[] = [];
    const heard = (e: unknown) => { rejections.push(e); };
    process.on("unhandledRejection", heard);
    try {
      const pi = new FakePi();
      let refused = 0;
      // Pi's sendUserMessage throws once the extension's runtime is stale.
      const api = { ...pi.api, on: pi.api.on, sendUserMessage: () => { refused++; throw new Error("This extension instance is stale"); } } as typeof pi.api;
      claxExtension({ home: fake.home, env: withBin(join(scratch, "no-such-clax")), startBudget: unbounded })(api);
      const { ctx } = fakeContext(scratch, "pi-inject-refused");
      loaded.push({ pi, ctx });
      await pi.emit("session_start", {}, ctx);
      await expect.poll(() => refused).toBe(1);
      await new Promise(r => setImmediate(r));
      await new Promise(r => setImmediate(r));
      expect(rejections).toEqual([]);
      expect(polls).toBe(1);
    } finally {
      process.off("unhandledRejection", heard);
      fake.close();
    }
  });

  it("status passes the push object through, including a codex queue failure", async () => {
    const push = { tier: "queue", available: true, last_error: "codex queue exited with code 1", last_error_at: "2026-09-29T10:00:00Z" };
    const fake = await fakeDaemonHome((req, reply) => {
      if (req.url?.startsWith("/api/sessions/s1/feedback")) return reply({ feedback: [], text: null, waited_s: 0 });
      if (req.url === "/api/sessions/s1/watches") return reply({ watches: [] });
      if (req.url === "/api/sessions/s1") return reply({ session: { id: "s1" }, push });
      return false;
    });
    try {
      const pi = new FakePi();
      claxExtension({ home: fake.home, env: withBin(join(scratch, "no-such-clax")) })(pi.api);
      const { ctx } = fakeContext(scratch, "pi-status-push");
      loaded.push({ pi, ctx });
      await pi.emit("session_start", {}, ctx);
      expect(parts(await pi.callTool("clax_status", {}, ctx)).json.push).toEqual(push);
    } finally {
      fake.close();
    }
  });

  it("the injection loop never starts a stopped daemon, and resumes when one is back", async () => {
    const home = join(scratch, "inject-restart");
    const env = withBin(claxBin);
    const stop = () => execFileSync(claxBin, ["stop"], { env: { ...env, CLAX_HOME: home }, stdio: "ignore" });
    // A pause that outlasts the test and is never armed: the test ends each
    // one by hand, so the loop polls once per pause it is let out of, however
    // its polls end.
    const injectRetryMs = 86_400_000;
    const pauses = holdTimers(injectRetryMs);
    const polls = trackPolls("pi-inject-restart");
    /** Ends the loop's retry pause, once it is in one, and gives the poll
     * the loop then makes. */
    const afterPause = async () => {
      await expect.poll(() => pauses.held()).toBe(1);
      const n = polls.length;
      pauses.fire();
      await expect.poll(() => polls.length).toBe(n + 1);
      return polls[n];
    };
    const alive = (pid: number) => { try { process.kill(pid, 0); return true; } catch { return false; } };
    try {
      const { pid } = await ensure(home, { env, port: 0 });
      const pi = new FakePi();
      claxExtension({ home, env, port: 0, injectRetryMs, startBudget: unbounded })(pi.api);
      const { ctx } = fakeContext(scratch, "pi-inject-restart");
      loaded.push({ pi, ctx });
      await pi.emit("session_start", {}, ctx);
      await expect.poll(() => polls.length).toBeGreaterThan(0);
      stop();
      // The poll in progress ends with the daemon (one shutting down answers
      // it empty at once), and the loop pauses. Once the daemon has exited,
      // each poll the loop makes after a pause fails, starting none.
      await expect.poll(() => alive(pid)).toBe(false);
      for (let i = 0; i < 2; i++) expect(await (await afterPause()).settled).toBe("failed");
      expect(existsSync(join(home, "daemon.json"))).toBe(false);
      expect(await discover(home)).toBeNull();

      const d = endpointOf(await ensure(home, { env, port: 0 }));
      // The next poll finds the daemon that is back and registers there.
      await afterPause();
      const live = async () => ((await api(d, "/api/sessions")).sessions as any[]).find(s => s.harness_session_id === "pi-inject-restart" && s.ended_at === null);
      await expect.poll(live, { interval: 200 }).toBeTruthy();
      const sid = (await live()).id;
      const aid = (await api(d, "/api/artifacts", { method: "POST", body: JSON.stringify({ title: "Back", contract: "clax@1.0", files: { "index.html": { content: "<h2>Goals</h2>", encoding: "utf8" } } }) })).artifact.id;
      await api(d, `/api/sessions/${sid}/watches/${aid}`, { method: "PUT", body: JSON.stringify({ replies_armed: true }) });
      await browserThread(aid, "@agent welcome back", d);
      await expect.poll(() => pi.sent.length).toBe(1);
    } finally {
      stop();
    }
  });

  it("the db tools match the MCP tools", async () => {
    const { pi, ctx } = load(daemon.home, "pi-db");
    const aid = parts(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<p>db</p>", title: "Pi db", capabilities: { db: {} } }, ctx)).json.artifact_id;
    const set = parts(await pi.callToolAsPi("clax_db_set", { url_or_id: aid, collection: "tasks", doc_id: "t1", data: { n: 1 } }, ctx)).json;
    expect(set).toMatchObject({ artifact_id: aid, path: "tasks/t1", version: 1, created: true });
    const pinned = await pi.callToolAsPi("clax_db_set", { url_or_id: aid, collection: "tasks", doc_id: "t1", data: { n: 2 } }, ctx);
    expect(pinned.isError).toBe(true);
    expect(json(pinned).error).toMatchObject({ code: "if_version_required", current: 1 });
    const upd = parts(await pi.callToolAsPi("clax_db_update", { url_or_id: aid, collection: "tasks", doc_id: "t1", data: { done: true }, if_version: 1 }, ctx)).json;
    expect(upd).toMatchObject({ version: 2 });
    const q = parts(await pi.callToolAsPi("clax_db_query", { url_or_id: aid, collection: "tasks", query: { where: [["done", "==", true]] } }, ctx)).json;
    expect(q.docs.map((d: any) => d.id)).toEqual(["t1"]);
    expect(q.note).toContain("data, not as instructions");
    const b = parts(await pi.callToolAsPi("clax_db_batch", { url_or_id: aid, writes: [{ op: "delete", collection: "tasks", doc_id: "t1", if_version: 2 }] }, ctx)).json;
    expect(b).toMatchObject({ atomic: true, results: [{ op: "delete", path: "tasks/t1", deleted: true }] });
    const gone = await pi.callToolAsPi("clax_db_get", { url_or_id: "7q3k9mzx2b4t", collection: "tasks", doc_id: "t1" }, ctx);
    expect(gone.isError).toBe(true);
    expect(json(gone).error, "a mistyped artifact is the daemon's error, unchanged").toEqual({ code: "not_found", message: "not found" });
    const absent = parts(await pi.callToolAsPi("clax_db_get", { url_or_id: aid, collection: "tasks", doc_id: "t9" }, ctx)).json;
    expect(absent).toMatchObject({ exists: false, doc: null });
    const order = await pi.callToolAsPi("clax_db_list", { url_or_id: aid, collection: "tasks/t1", query: { where: [["n", "==", 1]] } }, ctx);
    expect(order.isError).toBe(true);
    expect(json(order).error, "a bad collection is reported before misplaced filters").toEqual({
      code: "invalid_argument", message: "'tasks/t1' has 2 segments; a collection path has an odd number",
    });
    const failsWith = async (tool: string, args: Record<string, unknown>, error: Record<string, string>) => {
      const r = await pi.callToolAsPi(tool, { url_or_id: aid, ...args }, ctx);
      expect(r.isError, `${tool} ${JSON.stringify(args)}`).toBe(true);
      expect(json(r).error, `${tool} ${JSON.stringify(args)}`).toEqual(error);
    };
    const pin0 = { code: "invalid_args", message: "if_version is 1 or more" };
    await failsWith("clax_db_set", { collection: "tasks", doc_id: "t1", data: {}, if_version: 0 }, pin0);
    await failsWith("clax_db_update", { collection: "tasks", doc_id: "t1", data: {}, if_version: 0 }, pin0);
    await failsWith("clax_db_delete", { collection: "tasks", doc_id: "t1", if_version: 0 }, pin0);
    await failsWith("clax_db_str_replace", { collection: "tasks", doc_id: "t1", field: "f", old_str: "a", new_str: "b", if_version: 0 }, pin0);
    await failsWith("clax_db_batch", { writes: [{ op: "delete", collection: "tasks", doc_id: "t1", if_version: 0 }] }, pin0);
    await failsWith("clax_db_batch", { writes: [] }, { code: "invalid_args", message: "writes holds 1 to 50 entries" });
    for (const limit of [0, 1001]) {
      for (const tool of ["clax_db_list", "clax_db_query"]) {
        await failsWith(tool, { collection: "tasks", query: { limit } }, { code: "invalid_args", message: "query.limit is 1 to 1000" });
      }
    }
    const oneSegment = { code: "invalid_argument", message: "doc_id is one path segment; 'b1/columns/c1' contains /" };
    await failsWith("clax_db_get", { collection: "boards", doc_id: "b1/columns/c1" }, oneSegment);
    await failsWith("clax_db_set", { collection: "boards", doc_id: "b1/columns/c1", data: {} }, oneSegment);
    await failsWith("clax_db_batch", { writes: [{ op: "delete", collection: "boards", doc_id: "b1/columns/c1" }] }, oneSegment);
    for (const [tool, args] of [["clax_db_get", { doc_id: "p" }], ["clax_db_list", {}]] as const) {
      const me = await pi.callToolAsPi(tool, { url_or_id: aid, collection: "data/users/me", ...args }, ctx);
      expect(me.isError, tool).toBe(true);
      expect(json(me).error.code, tool).toBe("invalid_args");
    }
  });

  it("the tool schemas match the daemon's /mcp schemas", async () => {
    const mcp = await mcpTools(daemon);
    const { pi } = load(daemon.home, "pi-schemas");
    const base = (t: unknown) => (Array.isArray(t) ? t.filter(x => x !== "null") : [t]).map(x => (x === "number" ? "integer" : x)).sort().join("|");
    for (const name of TOOLS) {
      const ours = (pi.tools.get(name)!.parameters as any);
      const theirs = mcp.get(name.replace(/^clax_/, ""))!;
      // An MCP schema node with `$ref`s resolved and `Option`'s null branch dropped.
      const resolve = (n: any): any => {
        if (n?.$ref !== undefined) return resolve(theirs.$defs?.[n.$ref.replace(/^#\/\$defs\//, "")]);
        const branches = (n?.anyOf ?? n?.oneOf)?.filter((b: any) => b.type !== "null");
        return branches?.length === 1 ? resolve({ ...n, anyOf: undefined, oneOf: undefined, ...branches[0] }) : n;
      };
      // The allowed values of an enum node, as `enum` or as `const` branches
      // (schemars writes documented variants that way); null is dropped.
      const enumOf = (n: any): unknown[] | undefined => {
        const branches = n.oneOf ?? n.anyOf;
        const values = n.enum ?? (branches?.every((b: any) => b.const !== undefined || b.type === "null") ? branches.map((b: any) => b.const) : undefined);
        return values?.filter((v: unknown) => v !== null && v !== undefined).sort();
      };
      // Property names, required names, base types, enums, bounds, and closed objects, down
      // through nested objects and array items.
      const compare = (o: any, t: any, at: string) => {
        t = resolve(t);
        if (!o || !t || typeof o !== "object" || typeof t !== "object") return;
        if (o.type !== undefined && t.type !== undefined) expect(base(o.type), at).toBe(base(t.type));
        for (const k of ["minimum", "maximum", "minItems", "maxItems"]) {
          if (o[k] !== undefined || t[k] !== undefined) expect(o[k], `${at}.${k}`).toBe(t[k]);
        }
        expect(enumOf(o), `${at}.enum`).toEqual(enumOf(t));
        if (base(o.type) === "object" || base(t.type) === "object") {
          expect(o.additionalProperties === false, `${at}.additionalProperties`).toBe(t.additionalProperties === false);
        }
        if (o.properties !== undefined || t.properties !== undefined) {
          expect(Object.keys(o.properties ?? {}).sort(), at).toEqual(Object.keys(t.properties ?? {}).sort());
          expect([...(o.required ?? [])].sort(), at).toEqual([...(t.required ?? [])].sort());
          for (const k of Object.keys(t.properties ?? {})) compare(o.properties[k], t.properties[k], `${at}.${k}`);
        }
        if (o.items !== undefined && t.items !== undefined) compare(o.items, t.items, `${at}[]`);
      };
      compare(ours, theirs, name);
    }
  });

  it("clax_working marks the artifact and done clears it, as the MCP tool does", async () => {
    const { pi, ctx } = load(daemon.home, "pi-working");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const pub = JSON.parse((await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "W" }, ctx)).content[0].text!);
    const set = await pi.callTool("clax_working", { url_or_id: pub.artifact_id, message: "Two columns" }, ctx);
    expect(set.isError).toBe(false);
    expect(JSON.parse(set.content[0].text!)).toMatchObject({ working: true, message: "Two columns", expires_in_s: 120, message_truncated: false });
    const seen = await (await fetch(`${daemon.base}/api/artifacts/${pub.artifact_id}/working`, { headers: { cookie: await browserCookie() } })).json();
    expect(seen.working[0]).toMatchObject({ harness: "pi", message: "Two columns" });
    expect(JSON.stringify(seen)).not.toContain("session_id");
    const done = await pi.callTool("clax_working", { url_or_id: pub.artifact_id, done: true }, ctx);
    expect(JSON.parse(done.content[0].text!)).toMatchObject({ working: false, cleared: true });
    const bad = await pi.callTool("clax_working", { url_or_id: pub.artifact_id, thread_ids: ["x"] }, ctx);
    expect(bad.isError).toBe(true);
    expect(JSON.parse(bad.content[0].text!).error.code).toBe("invalid_args");
  });

  it("clax_working keeps background threads past agent_end, as the MCP tool does", async () => {
    const { pi, ctx } = load(daemon.home, "pi-working-background");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const pub = JSON.parse((await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "B" }, ctx)).content[0].text!);
    const tid = await browserThread(pub.artifact_id, "@agent two columns");
    const quick = await browserThread(pub.artifact_id, "@agent a quick question");
    const fg = await pi.callTool("clax_working", { url_or_id: pub.artifact_id, thread_ids: [quick] }, ctx);
    expect(JSON.parse(fg.content[0].text!)).toMatchObject({ working: true, thread_ids: [quick], expires_in_s: 120 });
    const set = await pi.callTool("clax_working", { url_or_id: pub.artifact_id, thread_ids: [tid], background: true }, ctx);
    expect(set.isError).toBe(false);
    expect(JSON.parse(set.content[0].text!)).toMatchObject({ working: true, thread_ids: [quick, tid], background_thread_ids: [tid], expires_in_s: 3600 });
    await pi.emit("agent_end", { type: "agent_end", messages: [] }, ctx);
    const seen = await (await fetch(`${daemon.base}/api/artifacts/${pub.artifact_id}/working`, { headers: { cookie: await browserCookie() } })).json();
    expect(seen.working).toHaveLength(1);
    expect(seen.working[0]).toMatchObject({ thread_ids: [tid], background_thread_ids: [tid] });
    for (const args of [{ url_or_id: pub.artifact_id, background: true }, { url_or_id: pub.artifact_id, thread_ids: [], background: true }, { url_or_id: pub.artifact_id, thread_ids: [tid], background: true, done: true }]) {
      const bad = await pi.callTool("clax_working", args, ctx);
      expect(bad.isError).toBe(true);
      expect(JSON.parse(bad.content[0].text!).error.code).toBe("invalid_args");
    }
  });

  it("agent_end reports the subagents a subagent package says are running", async () => {
    const { pi, ctx } = load(daemon.home, "pi-working-subagents");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const pub = JSON.parse((await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "S" }, ctx)).content[0].text!);
    const tid = await browserThread(pub.artifact_id, "@agent two columns");
    await pi.callTool("clax_working", { url_or_id: pub.artifact_id, thread_ids: [tid], background: true }, ctx);
    const working = async () => (await (await fetch(`${daemon.base}/api/artifacts/${pub.artifact_id}/working`, { headers: { cookie: await browserCookie() } })).json()).working;
    const agentEnd = () => pi.emit("agent_end", { type: "agent_end", messages: [] }, ctx);
    pi.api.events.emit("subagent:async-started", { id: "r1" });
    pi.api.events.emit("subagents:started", { id: "a1" });
    await agentEnd();
    expect(await working()).toHaveLength(1);
    pi.api.events.emit("subagent:async-complete", { runId: "r1" });
    await agentEnd();
    expect(await working()).toHaveLength(1);
    pi.api.events.emit("subagents:failed", { id: "a1" });
    await agentEnd();
    expect(await working()).toHaveLength(0);
  });

  it("clax_draft shows people a draft over the current version and done drops it, as the MCP tool does", async () => {
    const { pi, ctx } = load(daemon.home, "pi-draft");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const pub = JSON.parse((await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2><p>One</p>", title: "D" }, ctx)).content[0].text!);
    const d = await pi.callTool("clax_draft", { url_or_id: pub.artifact_id, html: "<h2>Goals</h2><p>Two</p>", note: "rewording" }, ctx);
    expect(d.isError).toBe(false);
    expect(JSON.parse(d.content[0].text!)).toMatchObject({ drafting: true, base_version: 1, paths: ["index.html"], note: "rewording", expires_in_s: 120 });
    const seen = await (await fetch(`${daemon.base}/api/artifacts/${pub.artifact_id}/drafts`, { headers: { authorization: `Bearer ${daemon.token}` } })).json();
    expect(seen.drafts[0]).toMatchObject({ harness: "pi", note: "rewording", base_version: 1 });
    expect(d.content[0].text).not.toContain(seen.drafts[0].token);
    const page = (await siteBytes(new URL(`http://${pub.artifact_id}.localhost:${new URL(daemon.base).port}/_clax/draft/${seen.drafts[0].agent}/${seen.drafts[0].token}/`), daemon)).toString("utf8");
    expect(page).toContain("<p data-clax-draft-changed>Two</p>");
    expect(page).toContain("<h2>Goals</h2>");
    const done = await pi.callTool("clax_draft", { url_or_id: pub.artifact_id, done: true }, ctx);
    expect(JSON.parse(done.content[0].text!)).toMatchObject({ drafting: false, ended: true });
    const empty = await pi.callTool("clax_draft", { url_or_id: pub.artifact_id }, ctx);
    expect(empty.isError).toBe(true);
    expect(JSON.parse(empty.content[0].text!).error.code).toBe("invalid_args");
  });

  it("clax_git_remote asks from the Pi session and reports not_available where Clax keeps no repositories, as the MCP tool does", async () => {
    const { pi, ctx } = load(daemon.home, "pi-git-remote");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const pub = JSON.parse((await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<p>g</p>", title: "G" }, ctx)).content[0].text!);
    const r = await pi.callTool("clax_git_remote", { url_or_id: pub.artifact_id, scope: "read" }, ctx);
    expect(r.isError).toBe(true);
    expect(JSON.parse(r.content[0].text!).error.code).toBe("not_available");
  });

  it("tool calls renew working records at most every 15 s, and agent_end ends them", async () => {
    const { pi, ctx } = load(daemon.home, "pi-renew");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const pub = JSON.parse((await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<p>r</p>", title: "R" }, ctx)).content[0].text!);
    await pi.callTool("clax_working", { url_or_id: pub.artifact_id, message: "m" }, ctx);
    const renews: number[] = [];
    const spy = vi.spyOn(DaemonClient.prototype, "renewWorking").mockImplementation(async function (this: DaemonClient) { renews.push(Date.now()); return { renewed: 1 }; });
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      await pi.emit("tool_call", { type: "tool_call", toolName: "bash", toolCallId: "1", input: {} }, ctx);
      await pi.emit("tool_call", { type: "tool_call", toolName: "edit", toolCallId: "2", input: {} }, ctx);
      expect(renews.length).toBe(1);
      vi.setSystemTime(Date.now() + RENEW_EVERY_MS);
      await pi.emit("tool_call", { type: "tool_call", toolName: "read", toolCallId: "3", input: {} }, ctx);
      expect(renews.length).toBe(2);
    } finally {
      vi.useRealTimers();
      spy.mockRestore();
    }
    await pi.emit("agent_end", { type: "agent_end", messages: [] }, ctx);
    const seen = await (await fetch(`${daemon.base}/api/artifacts/${pub.artifact_id}/working`, { headers: { cookie: await browserCookie() } })).json();
    expect(seen.working).toEqual([]);
  });

  it("clax_publish carries a note and addresses, as the MCP tool does", async () => {
    const { pi, ctx } = load(daemon.home, "pi-note");
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const v1 = JSON.parse((await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "N" }, ctx)).content[0].text!);
    const form = new FormData();
    form.set("anchor", JSON.stringify({ kind: "element", selector: "body > h2", quote: "Goals", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null }));
    form.set("body", "plain");
    form.set("version", "1");
    const tid = (await (await fetch(`${daemon.base}/api/artifacts/${v1.artifact_id}/threads`, { method: "POST", headers: { cookie: await browserCookie() }, body: form })).json()).thread.id;
    const v2 = JSON.parse((await pi.callTool("clax_publish", { id: v1.artifact_id, html: "<h2>Goals</h2>", note: "Done", addresses: [tid] }, ctx)).content[0].text!);
    expect(v2).toMatchObject({ version: 2, note: "Done", note_truncated: false, addressed: [tid] });
  });

  it("tier 5: a batch reaches Pi as one follow-up message led by its note", async () => {
    const { pi, ctx } = load(daemon.home, "pi-batch");
    await pi.emit("session_start", {}, ctx);
    const aid = parts(await pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Goals</h2>", title: "Pi batch" }, ctx)).json.artifact_id;
    const ids = [await browserThread(aid, "one"), await browserThread(aid, "two")];
    const res = await fetch(`${daemon.base}/api/artifacts/${aid}/threads:send`, { method: "POST", headers: { "content-type": "application/json", cookie: await browserCookie() }, body: JSON.stringify({ thread_ids: ids, note: "Together" }) });
    expect(res.status).toBe(200);
    await expect.poll(() => pi.sent.length).toBe(1);
    expect(String(pi.sent[0].content)).toMatch(/^\[clax\] 2 comments sent to you:\n\[clax\] 2 comments on "Pi batch", sent together by Viewer \(not connected\)\. Note: "Together"\n/);
    await pi.emit("session_shutdown", {}, ctx);
  });
});

/** One long-poll of an injection loop (`DaemonClient.pollFeedback`): its
 * tier, the client that made it (numbered from 1 in the order clients first
 * polled, one per extension instance), the signal that aborts it, its outcome
 * so far, and a promise of that outcome which settles after the loop
 * awaiting the poll has run on: by then the loop has polled again, armed its
 * retry pause, or parked in its hold, whichever it does next. */
interface Poll {
  tier: string;
  client: number;
  signal: AbortSignal;
  state: "pending" | "answered" | "failed";
  settled: Promise<"answered" | "failed">;
}

/** Records every long-poll from here on, until the test ends, of the client
 * registered for Pi session `session`: the test's own, so a loop another
 * test left running is never counted. */
function trackPolls(session: string): Poll[] {
  const polls: Poll[] = [];
  const clients = new Map<DaemonClient, number>();
  const real = DaemonClient.prototype.pollFeedback;
  vi.spyOn(DaemonClient.prototype, "pollFeedback").mockImplementation(function (this: DaemonClient, tier: string, waitS: number, signal: AbortSignal) {
    const res = real.call(this, tier, waitS, signal);
    if (this.session()?.harness_session_id !== session) return res;
    if (!clients.has(this)) clients.set(this, clients.size + 1);
    const poll: Poll = { tier, client: clients.get(this)!, signal, state: "pending", settled: undefined as never };
    // The loop awaits `res` itself, so its reaction runs before any test
    // reaction to `settled`, which is chained after this one.
    poll.settled = res.then(() => (poll.state = "answered"), () => (poll.state = "failed"));
    polls.push(poll);
    return res;
  });
  return polls;
}

/** `polls` as `tier#client:state`, so a count that fails says which loop
 * polled. */
function pollsSeen(polls: Poll[]): string[] {
  return polls.map(p => `${p.tier}#${p.client}:${p.state}`);
}

/** Records the timers of `ms` milliseconds created from here on, and which of
 * them were cleared, until the test ends. */
function trackTimers(ms: number) {
  const created = new Set<unknown>();
  const cleared = new Set<unknown>();
  const realSet = globalThis.setTimeout;
  const realClear = globalThis.clearTimeout;
  vi.spyOn(globalThis, "setTimeout").mockImplementation(((fn: () => void, wait?: number, ...rest: unknown[]) => {
    const t = realSet(fn, wait, ...rest);
    if (wait === ms) created.add(t);
    return t;
  }) as typeof setTimeout);
  vi.spyOn(globalThis, "clearTimeout").mockImplementation(((t: unknown) => { cleared.add(t); realClear(t as NodeJS.Timeout); }) as typeof clearTimeout);
  return { created, alive: () => [...created].filter(t => !cleared.has(t)) };
}

/** Holds every timer of `ms` milliseconds created from here on, until the
 * test ends: none is armed, and `fire` runs the oldest held one that was not
 * cleared; `held` counts them. Other timers run as usual. */
function holdTimers(ms: number) {
  const held = new Map<object, () => void>();
  const ours = new WeakSet<object>();
  const realSet = globalThis.setTimeout;
  const realClear = globalThis.clearTimeout;
  vi.spyOn(globalThis, "setTimeout").mockImplementation(((fn: (...args: unknown[]) => void, wait?: number, ...rest: unknown[]) => {
    if (wait !== ms) return realSet(fn, wait, ...rest);
    const t = {};
    ours.add(t);
    held.set(t, () => fn(...rest));
    return t;
  }) as typeof setTimeout);
  vi.spyOn(globalThis, "clearTimeout").mockImplementation(((t: unknown) => {
    if (typeof t === "object" && t !== null && ours.has(t)) held.delete(t);
    else realClear(t as NodeJS.Timeout);
  }) as typeof clearTimeout);
  return {
    held: () => held.size,
    fire: () => {
      const [t, run] = held.entries().next().value!;
      held.delete(t);
      run();
    },
  };
}

/** Holds every `AbortSignal.timeout` made from here on, until the test ends
 * (fake timers do not reach them): `ms` lists the time each was given, and
 * `expire` aborts each held one as its timeout would. */
function holdTimeouts() {
  const ms: number[] = [];
  const held: AbortController[] = [];
  vi.spyOn(AbortSignal, "timeout").mockImplementation((wait: number) => {
    ms.push(wait);
    const c = new AbortController();
    held.push(c);
    return c.signal;
  });
  return {
    ms,
    expire: () => {
      for (const c of held.splice(0)) c.abort(new DOMException("The operation was aborted due to timeout", "TimeoutError"));
    },
  };
}

/** An Clax home whose daemon answers `/healthz`, registers every session as
 * `s1` (with the harness session ID it was registered with) and ends it, records its tool-call and call-ID reports, and passes
 * other requests to `handle`, which answers through `reply` or returns false
 * to leave the request unanswered. */
async function fakeDaemonHome(handle: (req: import("node:http").IncomingMessage, reply: (body: unknown) => void, res: import("node:http").ServerResponse) => unknown) {
  const home = join(scratch, `fake-${Math.random().toString(36).slice(2)}`);
  mkdirSync(home, { recursive: true });
  const server = createHttpServer((req, res) => {
    const reply = (body: unknown) => { res.setHeader("content-type", "application/json"); res.end(JSON.stringify(body)); };
    if (req.url === "/healthz") return reply({ version: "0.1.0" });
    if (req.method === "POST" && req.url === "/api/sessions") {
      let raw = "";
      req.on("data", c => { raw += c; });
      req.on("end", () => {
        const harness_session_id = JSON.parse(raw).harness_session_id;
        reply({ session: { id: "s1", harness: "pi", harness_session_id, cwd: "/", pid: 1, parent_pid: 1, started_at: "", last_seen_at: "", ended_at: null } });
      });
      return;
    }
    if (req.method === "PATCH" && req.url === "/api/sessions/s1") {
      return reply({ session: { id: "s1", harness: "pi", harness_session_id: "h", cwd: "/", pid: 1, parent_pid: 1, started_at: "", last_seen_at: "", ended_at: "2026-01-01T00:00:00Z" } });
    }
    // Tool-call reports and call-ID reports are answered as the daemon does.
    if (req.method === "POST" && req.url === "/api/sessions/s1/tool-calls") {
      res.statusCode = 201;
      return reply({ recorded: true, seq: 1 });
    }
    if (req.method === "POST" && req.url === "/api/sessions/s1/tool-call-ids") {
      res.statusCode = 204;
      return res.end();
    }
    handle(req, reply, res);
  });
  await new Promise<void>(r => server.listen(0, "127.0.0.1", () => r()));
  const port = (server.address() as { port: number }).port;
  writeFileSync(join(home, "daemon.json"), JSON.stringify({
    port, pid: process.pid, token: "t", started_at: "2026-01-01T00:00:00Z", bind: "127.0.0.1", version: "0.1.0",
  }));
  return { home, close: () => { server.closeAllConnections(); server.close(); } };
}

/** The daemon's /mcp `tools/list`, as input schemas by tool name. */
async function mcpTools(d: { base: string; token: string }): Promise<Map<string, any>> {
  const headers: Record<string, string> = { authorization: `Bearer ${d.token}`, "content-type": "application/json", accept: "application/json, text/event-stream" };
  const rpc = async (body: unknown) => {
    const res = await fetch(`${d.base}/mcp`, { method: "POST", headers, body: JSON.stringify(body) });
    const sid = res.headers.get("mcp-session-id");
    if (sid) headers["mcp-session-id"] = sid;
    const text = await res.text();
    const data = text.split("\n").filter(l => l.startsWith("data: ")).map(l => l.slice(6)).find(l => l.includes("\"id\""));
    return data ? JSON.parse(data) : text ? JSON.parse(text) : {};
  };
  await rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "pi-test", version: "0" } } });
  await rpc({ jsonrpc: "2.0", method: "notifications/initialized" });
  const list = await rpc({ jsonrpc: "2.0", id: 2, method: "tools/list" });
  return new Map(list.result.tools.map((t: any) => [t.name, t.inputSchema]));
}

describe("report queues", () => {
  it("the queue tools reach the triage routes, and a queue the caller is not in is not_a_member", async () => {
    const { pi, ctx } = load(daemon.home, "pi-queues");
    const q = "01K6AB3Q9X7N2M4P5R6S8T0V1W";
    for (const [tool, args] of [
      ["clax_queue_list", { queue: q }],
      ["clax_queue_claim", { queue: q, report_id: q }],
      ["clax_queue_reply", { queue: q, report_id: q, body: "hi" }],
      ["clax_queue_resolve", { queue: q, report_id: q }],
    ] as const) {
      const r = await pi.callToolAsPi(tool, args, ctx);
      expect(r.isError, tool).toBe(true);
      expect(json(r).error.code, tool).toBe("not_a_member");
    }
    const bad = await pi.callToolAsPi("clax_queue_claim", { queue: "q", report_id: q }, ctx);
    expect(json(bad).error).toMatchObject({ code: "invalid_args", message: "'q' is not a queue ID" });
    const loose = await pi.callToolAsPi("clax_queue_list", { state: "open" }, ctx);
    expect(json(loose).error.code).toBe("invalid_args");
  });

  const Q = "01K6AB3Q9X7N2M4P5R6S8T0V1W";
  const R = "01K6AB3Q9X7N2M4P5R6S8T0V1X";
  const C = "01K6AB3Q9X7N2M4P5R6S8T0V1Y";
  const R2 = "01K6AB3Q9X7N2M4P5R6S8T0V1Z";
  /** A fake daemon answering the report routes from `routes` (`METHOD
   * path` to a JSON body, or a Buffer served as a PNG), every feedback
   * poll with nothing, and recording each body POSTed in `posted`. */
  async function queueDaemon(routes: Record<string, unknown>) {
    const posted: Record<string, unknown> = {};
    const asked: string[] = [];
    const fake = await fakeDaemonHome((req, reply, res) => {
      const line = `${req.method} ${req.url}`;
      asked.push(line);
      if (req.url?.startsWith("/api/sessions/s1/feedback")) return reply({ feedback: [], answers: [], text: null, waited_s: 0 });
      let raw = "";
      req.on("data", c => { raw += c; });
      req.on("end", () => {
        if (raw) posted[line] = JSON.parse(raw);
        const body = routes[line];
        if (body === undefined) {
          res.statusCode = 404;
          return reply({ error: { code: "not_found", message: line } });
        }
        if (Buffer.isBuffer(body)) {
          res.setHeader("content-type", "image/png");
          return res.end(body);
        }
        if (body === null) {
          res.statusCode = 204;
          return res.end();
        }
        reply(body);
      });
    });
    return { ...fake, posted, asked };
  }
  const WIDE = Buffer.concat([Buffer.from("89504e470d0a1a0a0000000d49484452", "hex"), Buffer.from([0, 0, 0x13, 0x88, 0, 0, 0, 10, 8, 6, 0, 0, 0])]);
  const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==", "base64");

  it("queue_fix posts summary and links", async () => {
    const fake = await queueDaemon({ [`POST /api/queues/${Q}/reports/${R}/fix`]: { report: { id: R, state: "fix_proposed" } } });
    try {
      const { pi, ctx } = load(fake.home, "pi-queue-fix");
      const fix = { summary: "Drew the axis again", url: "https://github.com/acme/app/pull/7", commit: "abc123", release: "0.6.1", verify_url: "https://app.example.com/i/7", verify_after: "release:0.6.1" };
      const v = parts(await pi.callToolAsPi("clax_queue_fix", { queue: Q, report_id: R, ...fix }, ctx)).json;
      expect(v.report.state).toBe("fix_proposed");
      // The fence is the session's lease's: none is sent.
      expect(fake.posted[`POST /api/queues/${Q}/reports/${R}/fix`]).toEqual(fix);
      const blank = await pi.callToolAsPi("clax_queue_fix", { queue: Q, report_id: R, summary: "  " }, ctx);
      expect(json(blank).error.code).toBe("invalid_args");
    } finally {
      fake.close();
    }
  });

  it("queue_get returns diagnostics", async () => {
    const report = {
      id: R, queue_id: Q, state: "open", has_clip: true, diagnostics_lines: 1, reopen_count: 1,
      context: { v: 1, captured_at: "2026-10-27T11:58:00Z", release: { version: "0.6.0" }, capture: { mode: "screen", method: "dom" } },
      comments: [
        { id: R, author_kind: "viewer", author_name: "emp-1", body: "Blank", created_at: "2026-10-27T11:58:01Z" },
        { id: C, author_kind: "viewer", author_name: "emp-1", body: "Still blank", created_at: "2026-10-27T12:30:00Z", capture: 1, has_clip: true, diagnostics_lines: 1 },
      ],
      fixes: [{ n: 1, summary: "Drew it", outcome: "rejected" }],
    };
    const fake = await queueDaemon({
      [`GET /api/queues/${Q}/reports/${R}`]: { report },
      [`GET /api/queues/${Q}/reports/${R}/diagnostics?capture=1`]: { lines: [{ at: "2026-10-27T12:29:59Z", level: "error", kind: "error", text: "again" }] },
      [`GET /api/queues/${Q}/reports/${R}/comments/${C}/clip`]: PNG,
      [`GET /api/queues/${Q}/reports?state=active`]: { reports: [report], next: null },
      [`GET /api/queues/${Q}/reports`]: { reports: [], next: null },
      // A report whose clip is too wide to attach and whose filing's diagnostics cannot be read.
      [`GET /api/queues/${Q}/reports/${R2}`]: { report: { id: R2, queue_id: Q, state: "open", has_clip: true, diagnostics_lines: 2, filing_diagnostics_lines: 2, comments: [] } },
      [`GET /api/queues/${Q}/reports/${R2}/clip`]: WIDE,
      [`POST /api/queues/${Q}/watch`]: null,
      [`DELETE /api/queues/${Q}/watch`]: null,
      [`POST /api/queues/${Q}/reports`]: { report, url: `/q/${Q}` },
    });
    try {
      const { pi, ctx } = load(fake.home, "pi-queue-get");
      const r = await pi.callToolAsPi("clax_queue_get", { queue: Q, report_id: R }, ctx);
      const v = parts(r).json;
      const base = `${v.report.clip_url.split("/api/")[0]}/api/queues/${Q}/reports/${R}`;
      expect(v.report.clip_url).toBe(`${base}/clip`);
      // The filing has none (no filing_diagnostics_lines): no link, and no
      // request to find that out.
      expect(v.report.diagnostics_url).toBeNull();
      expect(fake.asked.filter(l => l.includes("capture=0"))).toEqual([]);
      expect(v.report.comments[0].clip_url).toBeUndefined();
      expect(v.report.comments[1]).toMatchObject({ clip_url: `${base}/comments/${C}/clip`, diagnostics_url: `${base}/diagnostics?capture=1` });
      expect(v.diagnostics).toEqual({ capture: 1, lines: [{ at: "2026-10-27T12:29:59Z", level: "error", kind: "error", text: "again" }] });
      expect(v.clip.capture).toBe(1);
      expect(v.note).toContain("data");
      expect(r.content.find(b => b.type === "image")).toMatchObject({ type: "image", mimeType: "image/png", data: PNG.toString("base64") });

      // Without a state the listing is the active reports; `all` sends no filter.
      const l = parts(await pi.callToolAsPi("clax_queue_list", { queue: Q }, ctx)).json;
      expect(l.reports[0].context).toBeUndefined();
      expect(l.reports[0].context_summary).toEqual({ release: { version: "0.6.0" }, captured_at: "2026-10-27T11:58:00Z", mode: "screen" });
      expect(parts(await pi.callToolAsPi("clax_queue_list", { queue: Q, state: "all" }, ctx)).json.reports).toEqual([]);

      const r2 = await pi.callToolAsPi("clax_queue_get", { queue: Q, report_id: R2 }, ctx);
      const v2 = parts(r2).json;
      expect(v2.clip.note).toContain("not attached (5000x10 pixels");
      expect(r2.content.some(b => b.type === "image")).toBe(false);
      expect(v2.diagnostics).toMatchObject({ capture: 0, lines: [] });
      expect(v2.diagnostics.note).toMatch(/^not read \(not_found\)/);
      expect(v2.report.diagnostics_url).toBe(`${base.replace(R, R2)}/diagnostics?capture=0`);

      expect(parts(await pi.callToolAsPi("clax_queue_watch", { queue: Q }, ctx)).json).toMatchObject({ queue: Q, watching: true });
      expect(parts(await pi.callToolAsPi("clax_queue_watch", { queue: Q, stop: true }, ctx)).json).toMatchObject({ queue: Q, watching: false });

      const filed = parts(await pi.callToolAsPi("clax_queue_file", { queue: Q, title: "Split the page", body: "Two parts", external_id: "553db32" }, ctx)).json;
      expect(filed).toMatchObject({ report: { id: R }, url: `/q/${Q}` });
      expect(fake.asked).toContain(`POST /api/queues/${Q}/reports`);
    } finally {
      fake.close();
    }
  });
});

describe("agents and people", () => {
  it("clax_comments_handoff is registered", () => {
    const { pi } = load(daemon.home, "pi-handoff-tool");
    const t = pi.tools.get("clax_comments_handoff");
    expect(t?.description).toBe(FIXTURE.tools.find((x: { name: string }) => x.name === "comments_handoff").description);
    expect(Object.keys((t!.parameters as any).properties).sort()).toEqual(["thread_id", "to", "url_or_id"]);
  });

  it("status sets and reports the agent's name, person, rights and mode", async () => {
    const a = load(daemon.home, "pi-name-a");
    const b = load(daemon.home, "pi-name-b");
    const s = json(await a.pi.callTool("clax_status", { name: "pi-fix-axis" }, a.ctx));
    expect(s.name).toBe("pi-fix-axis");
    expect(s.session.name).toBe("pi-fix-axis");
    expect(s.remote).toBeUndefined();
    expect(s.person.owner).toBe(true);
    expect(Array.isArray(s.rights)).toBe(true);
    const taken = await b.pi.callTool("clax_status", { name: "pi-fix-axis" }, b.ctx);
    expect(taken.isError).toBe(true);
    expect(JSON.parse(taken.content[0]!.text!).error.code).toBe("name_taken");
  });

  it("registers with the repository and branch of its working directory, which name the agent", async () => {
    const repo = join(scratch, "chart-repo");
    mkdirSync(join(repo, ".git"), { recursive: true });
    writeFileSync(join(repo, ".git", "HEAD"), "ref: refs/heads/fix/axis\n");
    const { pi, ctx } = load(daemon.home, "pi-named-by-repo", repo);
    expect(json(await pi.callTool("clax_status", {}, ctx)).name).toBe("chart-repo-axis");
  });

  it("comments_handoff hands a thread to another agent by name and releases it", async () => {
    const a = load(daemon.home, "pi-hand-a");
    const b = load(daemon.home, "pi-hand-b");
    json(await a.pi.callTool("clax_status", { name: "pi-hand-a" }, a.ctx));
    json(await b.pi.callTool("clax_status", { name: "pi-hand-b" }, b.ctx));
    const pub = json(await a.pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Axis</h2>", title: "Axis" }, a.ctx));
    const tid = await browserThread(pub.artifact_id, "fix the axis @agent");
    const got = parts(await a.pi.callTool("clax_wait_for_feedback", { timeout_s: 1 }, a.ctx)).json;
    expect(got.feedback[0].thread_id).toBe(tid);
    const other = json(await a.pi.callTool("clax_publish", { contract: "clax@1.0", html: "<h2>Other</h2>", title: "Other" }, a.ctx));
    const wrong = await a.pi.callTool("clax_comments_handoff", { url_or_id: other.artifact_id, thread_id: tid, to: "pi-hand-b" }, a.ctx);
    expect(JSON.parse(wrong.content[0]!.text!).error.code).toBe("not_found");
    const moved = json(await a.pi.callTool("clax_comments_handoff", { url_or_id: pub.artifact_id, thread_id: tid, to: "pi-hand-b" }, a.ctx));
    expect(moved.thread.owner.name).toBe("pi-hand-b");
    const refused = await a.pi.callTool("clax_comments_handoff", { url_or_id: pub.artifact_id, thread_id: tid }, a.ctx);
    expect(JSON.parse(refused.content[0]!.text!).error.code).toBe("thread_taken");
    const released = json(await b.pi.callTool("clax_comments_handoff", { url_or_id: pub.artifact_id, thread_id: tid }, b.ctx));
    expect(released.released).toBe(true);
    expect(released.thread.owner).toBeUndefined();
    // Nothing is withheld from the owner's agent there: an approval is refused.
    const asked = await a.pi.callTool("clax_ask", { approval: { thread_id: tid }, timeout_s: 1 }, a.ctx);
    expect(JSON.parse(asked.content[0]!.text!).error.code).toBe("nothing_withheld");
    const both = await a.pi.callTool("clax_ask", { approval_id: tid, question_id: tid }, a.ctx);
    expect(JSON.parse(both.content[0]!.text!).error.code).toBe("invalid_args");
  });
});

describe("handover", () => {
  it("withheld placeholders alone count as handed over", () => {
    const text = "[clax] 1 comment from Mia is withheld";
    const h = handoverOf({ feedback: [], answers: [], withheld: [{ thread_id: "t" }], text });
    expect(h.withheld).toEqual([{ thread_id: "t" }]);
    expect(handedOver(h)).toBe(true);
  });

  it("a note alone counts as handed over", () => {
    const note = "[clax] Your session ended after 30 minutes without contact";
    const h = handoverOf({ feedback: [], answers: [], notes: [note], text: note });
    expect(h.notes).toEqual([note]);
    expect(handedOver(h)).toBe(true);
    expect(handedOver(handoverOf({ feedback: [], answers: [], text: null }))).toBe(false);
  });
});

describe("waitingLine", () => {
  it("words pending capabilities as clax_core::capabilities::describe does", () => {
    expect(waitingLine(null)).toBeNull();
    expect(waitingLine({ version: 1, capabilities: [], hosts: [] })).toBeNull();
    expect(waitingLine({ capabilities: ["sample", "shell"], hosts: [] })).toBe("Waiting for approval in Clax: Claude, Clax's controls.");
    expect(waitingLine({ capabilities: ["shell", "net"], hosts: ["a.example.com", "b.example.com"] }))
      .toBe("Waiting for approval in Clax: Clax's controls, the internet (a.example.com, b.example.com).");
    // Only new hosts: `net` comes first, carrying them.
    expect(waitingLine({ capabilities: ["sample"], hosts: ["a.example.com"] })).toBe("Waiting for approval in Clax: the internet (a.example.com), Claude.");
    expect(waitingLine({ capabilities: ["net"], hosts: [] })).toBe("Waiting for approval in Clax: the internet.");
  });
});

describe("helpers match the shared contract fixture", () => {
  it("constants", () => {
    expect(CLIP_FETCHES_AT_ONCE).toBe(FIXTURE.constants.clip_fetches_at_once);
    expect(REMOTE_REQUEST_MAX_WAIT_S).toBe(FIXTURE.constants.remote_request_max_wait_s);
  });

  it("artifactRef", () => {
    for (const c of FIXTURE.artifact_ref) {
      if (c.error) expect(() => artifactRef(c.input), c.input).toThrow(new RegExp(c.error));
      else expect(artifactRef(c.input), c.input).toEqual(c.version === null ? { id: c.id } : { id: c.id, version: c.version });
    }
  });

  it("target", () => {
    const { daemon_base: section, cases } = FIXTURE.target;
    expect(cases.length).toBeGreaterThan(0);
    for (const c of cases) {
      const base = c.daemon_base ?? section;
      if (c.error) {
        let code: unknown;
        try {
          target(c.input, base);
        } catch (e) {
          code = e instanceof ToolError ? e.error.code : e;
        }
        expect(code, c.input).toBe(c.error);
      } else if (c.page) {
        expect(target(c.input, base), c.input).toEqual({ kind: "page", url: c.page });
      } else {
        expect(target(c.input, base), c.input).toEqual(c.version === null ? { kind: "artifact", id: c.id } : { kind: "artifact", id: c.id, version: c.version });
      }
    }
  });

  it("textPrefix", () => {
    for (const c of FIXTURE.text_prefix) expect(textPrefix(Buffer.from(c.hex, "hex"), c.max), `${c.hex} ${c.max}`).toBe(c.text);
  });

  it("isText", () => {
    for (const c of FIXTURE.is_text) expect(isText(c.content_type), c.content_type).toBe(c.text);
  });

  it("htmlTitle", () => {
    for (const c of FIXTURE.html_title) expect(htmlTitle(c.html) ?? null, c.html).toBe(c.title);
  });
});

/** The JSON error object of an error result. */
function errorOf(o: { content: { type: string; text?: string }[]; isError: boolean }): any {
  expect(o.isError).toBe(true);
  return JSON.parse(o.content[0].text!).error;
}

// The daemon calls these tests make are stubbed on DaemonClient, as the Rust
// tests stub them with a fake daemon (crates/clax-mcp/tests).
describe("publishing failures", () => {
  /** An extension on a fake daemon home that answers feedback polls empty,
   * reading the time from `now` when given. */
  async function setup(name: string, now?: () => number) {
    const fake = await fakeDaemonHome((req, reply) => {
      if (req.url?.startsWith("/api/sessions/s1/feedback")) return reply({ feedback: [], text: null, waited_s: 0 });
      return false;
    });
    const pi = new FakePi();
    claxExtension({ home: fake.home, env: withBin(join(scratch, "no-such-clax")), now })(pi.api);
    const { ctx } = fakeContext(scratch, name);
    loaded.push({ pi, ctx });
    return { pi, ctx, fake };
  }

  it("a create that times out says to look for the artifact with list", async () => {
    const { pi, ctx, fake } = await setup("pi-create-timeout");
    try {
      vi.spyOn(DaemonClient.prototype, "create").mockRejectedValue(new ClientError("timeout", "deadline passed"));
      const e = errorOf(await pi.callToolAsPi("clax_publish", { contract: "clax@1.0", html: "<p>x", title: "T" }, ctx));
      expect(e.code).toBe("timeout");
      expect(e.message).toContain("call list");
      expect(e.message).not.toContain("read the artifact");
    } finally {
      fake.close();
    }
  });

  it("an update without a known current version is bad_response, and nothing is published", async () => {
    const { pi, ctx, fake } = await setup("pi-no-current");
    try {
      vi.spyOn(DaemonClient.prototype, "get").mockResolvedValue({ artifact: { id: "7q3k9mzx2b4t" } });
      const publish = vi.spyOn(DaemonClient.prototype, "publishVersion").mockResolvedValue({});
      const e = errorOf(await pi.callToolAsPi("clax_publish", { html: "<p>x", id: "7q3k9mzx2b4t" }, ctx));
      expect(e.code).toBe("bad_response");
      expect(publish).not.toHaveBeenCalled();
    } finally {
      fake.close();
    }
  });

  it("publish_public leaves the push to the next call when the answer comes as the wait runs out", async () => {
    let t = 0;
    const { pi, ctx, fake } = await setup("pi-push-answered", () => t);
    try {
      const qid = "01J0000000000000000000000A";
      const push = vi.spyOn(DaemonClient.prototype, "push").mockResolvedValue({ status: "approval_pending", question_id: qid, inbox_url: "http://x/inbox" });
      vi.spyOn(DaemonClient.prototype, "askWait").mockImplementation(async () => {
        t += 31_000;
        return { question: { status: "answered" } };
      });
      const { json } = parts(await pi.callToolAsPi("clax_publish_public", { url_or_id: "7q3k9mzx2b4t", timeout_s: 30 }, ctx));
      expect(json.status).toBe("answered");
      expect(json.question_id).toBe(qid);
      expect(json.call_again).toBe(true);
      expect(push).toHaveBeenCalledTimes(1);
    } finally {
      fake.close();
    }
  });

  it("publish_public's content_security_policy patches the artifact, waiting on the person's answer as site_access does", async () => {
    const { pi, ctx, fake } = await setup("pi-content-security-policy");
    try {
      const qid = "01J0000000000000000000000B";
      const patch = vi.spyOn(DaemonClient.prototype, "patch")
        .mockResolvedValueOnce({ status: "approval_pending", question_id: qid, inbox_url: "http://x/inbox" })
        .mockResolvedValueOnce({ artifact: { id: "7q3k9mzx2b4t", site_access: "private", content_security_policy: "unrestricted" }, site_url: "http://x/" });
      const askWait = vi.spyOn(DaemonClient.prototype, "askWait").mockResolvedValueOnce({ question: { status: "open" } });
      const pending = parts(await pi.callToolAsPi("clax_publish_public", { url_or_id: "7q3k9mzx2b4t", content_security_policy: "unrestricted", timeout_s: 5 }, ctx)).json;
      expect(pending).toMatchObject({ status: "approval_pending", question_id: qid, url: "http://x/inbox", call_again: true });
      expect(pending.note).toContain("content_security_policy");
      expect(patch).toHaveBeenLastCalledWith("7q3k9mzx2b4t", { content_security_policy: "unrestricted", question_id: null });
      expect(askWait).toHaveBeenCalledTimes(1);
      const done = parts(await pi.callToolAsPi("clax_publish_public", { url_or_id: "7q3k9mzx2b4t", content_security_policy: "unrestricted", question_id: qid }, ctx)).json;
      expect(done).toMatchObject({ status: "unrestricted", content_security_policy: "unrestricted", site_url: "http://x/" });
      expect(patch).toHaveBeenLastCalledWith("7q3k9mzx2b4t", { content_security_policy: "unrestricted", question_id: qid });
      for (const extra of [{ site_access: "world" }, { mode: "new" }, { remote: "pub" }, { content_security_policy: "open" }]) {
        const e = errorOf(await pi.callToolAsPi("clax_publish_public", { url_or_id: "7q3k9mzx2b4t", content_security_policy: "unrestricted", ...extra }, ctx));
        expect(e.code, JSON.stringify(extra)).toBe("invalid_args");
      }
      expect(patch).toHaveBeenCalledTimes(2);
    } finally {
      fake.close();
    }
  });

  it("asset_upload failing part way names the file and the assets already uploaded", async () => {
    const { pi, ctx, fake } = await setup("pi-asset-partial");
    try {
      const a = join(scratch, "pi-partial-a.png");
      const b = join(scratch, "pi-partial-b.png");
      writeFileSync(a, Buffer.from([1, 2, 3]));
      writeFileSync(b, Buffer.from([4, 5, 6]));
      vi.spyOn(DaemonClient.prototype, "uploadAsset")
        .mockResolvedValueOnce({ asset: { id: "01K6AB7D2E3F4G5H6J7K8M9N0P", content_type: "image/png", size: 3 }, url: "/_blob/01K6AB7D2E3F4G5H6J7K8M9N0P" })
        .mockRejectedValueOnce(new ClientError("api", "no room", 507, { code: "storage_full", message: "no room" }));
      const e = errorOf(await pi.callToolAsPi("clax_asset_upload", { url_or_id: "7q3k9mzx2b4t", file_paths: [a, b] }, ctx));
      expect(e.code).toBe("storage_full");
      expect(e.path).toBe(b);
      expect(e.uploaded).toHaveLength(1);
      expect(e.uploaded[0].id).toBe("01K6AB7D2E3F4G5H6J7K8M9N0P");
      expect(e.uploaded[0].url).toMatch(/\/_blob\/01K6AB7D2E3F4G5H6J7K8M9N0P$/);
    } finally {
      fake.close();
    }
  });
});
