// `clax_queue_consume` with a stand-in `clax` that plays `clax queue
// consume --json`: the lines the test writes into a FIFO are its stdout, and
// it runs until its standard input closes, as `--stop-on-eof` does. The
// session comes from a stand-in daemon.
import { execFileSync } from "node:child_process";
import { createWriteStream, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, type WriteStream } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { claxExtension } from "../src/clax.ts";
import { FakePi, fakeContext, json } from "./fake-api.ts";
import { fakeExe } from "./fake-exe.ts";

const QUEUE = "01K6AB3Q9X7N2M4P5R6S8T0V1Q";
const SESSION = "01K6AB3Q9X7N2M4P5R6S8T0V1S";
const A = "01K6AB3Q9X7N2M4P5R6S8T0VAA";
const B = "01K6AB3Q9X7N2M4P5R6S8T0VBB";

/** The stand-in `clax`: `--version` names it clax (the wrapper checks); any
 * other run writes its arguments, its CLAX_CHANNEL, its CLAX_CONSUMER_TOKEN
 * (`none` when unset) and its PID into
 * $CLAX_FAKE_CONSUME, copies the FIFO `out` there to its stdout, and when
 * its stdin closes writes `stdin-closed` and exits 130. */
const FAKE_CLAX = `#!/bin/sh
if [ "$1" = --version ]; then echo "clax 0.12.0"; exit 0; fi
d="$CLAX_FAKE_CONSUME"
printf '%s\\n' "$@" > "$d/args"
printf '%s\\n' "$CLAX_CHANNEL" > "$d/channel"
printf '%s\\n' "\${CLAX_CONSUMER_TOKEN:-none}" > "$d/token"
echo $$ > "$d/pid"
cat "$d/out" &
reader=$!
cat > /dev/null
echo closed > "$d/stdin-closed"
kill "$reader" 2>/dev/null
exit 130
`;

let scratch: string;
let home: string;
let bin: string;
let close: () => void;
const runs: string[] = [];

beforeAll(async () => {
  scratch = mkdtempSync(join(tmpdir(), "clax-pi-queue-consume-"));
  home = join(scratch, "home");
  bin = fakeExe(join(scratch, "bin", "clax"), FAKE_CLAX);
  const server = createServer((req, res) => {
    req.resume();
    req.on("end", () => {
      const reply = (status: number, v: unknown) => {
        res.statusCode = status;
        res.setHeader("content-type", "application/json");
        res.end(JSON.stringify(v));
      };
      const route = `${req.method} ${new URL(req.url ?? "/", "http://x").pathname}`;
      if (route === "GET /healthz") return reply(200, { version: "0.12.0" });
      if (route === "POST /api/sessions") {
        return reply(201, { session: { id: SESSION, harness: "pi", harness_session_id: "h", cwd: "/", pid: 1, parent_pid: 1, started_at: "", last_seen_at: "", ended_at: null } });
      }
      return reply(200, {});
    });
  });
  await new Promise<void>(r => server.listen(0, "127.0.0.1", () => r()));
  const port = (server.address() as { port: number }).port;
  mkdirSync(home, { recursive: true });
  writeFileSync(join(home, "daemon.json"), JSON.stringify({
    port, pid: process.pid, token: "t", started_at: "2026-01-01T00:00:00Z", bind: "127.0.0.1", version: "0.12.0",
  }));
  close = () => { server.closeAllConnections(); server.close(); };
});

afterAll(() => {
  // A stand-in a failed test left running, by the PID it wrote.
  for (const d of runs) {
    const pid = Number(existsSync(join(d, "pid")) ? readFileSync(join(d, "pid"), "utf8") : 0);
    if (pid > 0 && !existsSync(join(d, "stdin-closed"))) {
      try { process.kill(pid, "SIGKILL"); } catch { /* gone */ }
    }
  }
  close?.();
  if (scratch) rmSync(scratch, { recursive: true, force: true });
});

/** The extension with the stand-in `clax`, whose files go in a directory
 * of its own, and a writer of its stdout lines. */
function load() {
  const dir = mkdtempSync(join(scratch, "run-"));
  runs.push(dir);
  execFileSync("mkfifo", [join(dir, "out")]);
  const pi = new FakePi();
  claxExtension({ home, env: { ...process.env, CLAX_BIN: bin, CLAX_FAKE_CONSUME: dir, CLAX_CONSUMER_TOKEN: "cxk_not_this", CLAX_CODEX_BIN: "", CLAX_NO_OPEN: "1" } })(pi.api);
  let out: WriteStream | undefined;
  const say = (line: object) => {
    out ??= createWriteStream(join(dir, "out"));
    out.write(`${JSON.stringify(line)}\n`);
  };
  return { pi, dir, say, ...fakeContext(scratch, `pi-consume-${Math.random().toString(36).slice(2)}`) };
}

/** A report's directory, with its instructions. */
function reportDir(id: string): string {
  const d = mkdtempSync(join(scratch, `clax-report-${id}-`));
  writeFileSync(join(d, "report.json"), "{}");
  writeFileSync(join(d, "instructions.md"), "Work it.");
  return d;
}

const claimed = (report: string, dir: string) => ({ event: "claimed", report, url: `http://x/${report}`, title: "Total", dir, instructions: join(dir, "instructions.md") });
const consuming = { event: "consuming", queue: QUEUE, consumer: { id: "01K6AB3Q9X7N2M4P5R6S8T0VKK", name: "ci" }, parallel: 1 };

describe("clax_queue_consume", () => {
  it("starts the consumer for the session, shows what it holds and ended, releases one, and stops it", async () => {
    const { pi, ctx, dir, say } = load();
    const call = async (args: object) => pi.callTool("clax_queue_consume", { queue: QUEUE, ...args }, ctx);
    const status = async () => json(await call({}));

    const starting = call({});
    say(consuming);
    const started = json(await starting);
    expect(started).toMatchObject({ queue: QUEUE, running: true, consumer: consuming.consumer, parallel: 1, held: [], ended: [] });
    expect(started.wake).toMatchObject({ when_idle: expect.any(Boolean) });
    expect(readFileSync(join(dir, "args"), "utf8").trim().split("\n")).toEqual([
      "--json", "queue", "consume", QUEUE, "--parallel", "1", "--stop-on-eof", "--limit", "60",
    ]);
    expect(readFileSync(join(dir, "channel"), "utf8").trim()).toBe("agent");
    expect(readFileSync(join(dir, "token"), "utf8").trim()).toBe("none");

    const da = reportDir(A);
    say(claimed(A, da));
    await expect.poll(async () => (await status()).held.map((h: { report: string }) => h.report)).toEqual([A]);
    const held = (await status()).held[0];
    expect(held).toMatchObject({ report: A, title: "Total", url: `http://x/${A}`, dir: da, instructions: join(da, "instructions.md"), held_s: expect.any(Number) });

    say({ report: A, url: `http://x/${A}`, outcome: "fix" });
    await expect.poll(async () => (await status()).ended.map((e: { report: string }) => e.report)).toEqual([A]);
    const afterFix = await status();
    expect(afterFix.held).toEqual([]);
    expect(afterFix.ended[0]).toMatchObject({ report: A, outcome: "fix", ended_s: expect.any(Number) });

    // Another consumer or parallel changes nothing while it runs.
    expect((await status()).note).toBeUndefined();
    expect(json(await call({ consumer: "triage" })).note).toMatch(/^already consuming as ci, 1 at once/);

    const db = reportDir(B);
    say(claimed(B, db));
    await expect.poll(async () => (await status()).held.length).toBe(1);
    const releasing = call({ release: B, note: "Needs the customer's data" });
    await expect.poll(() => existsSync(join(db, "outcome.json"))).toBe(true);
    expect(JSON.parse(readFileSync(join(db, "outcome.json"), "utf8"))).toEqual({ outcome: "release", note: "Needs the customer's data" });
    say({ report: B, url: `http://x/${B}`, outcome: "release" });
    const released = json(await releasing);
    expect(released.held).toEqual([]);
    expect(released.ended.map((e: { report: string; outcome: string }) => [e.report, e.outcome])).toEqual([[A, "fix"], [B, "release"]]);

    const notHeld = await call({ release: B });
    expect(notHeld.isError).toBe(true);
    expect(JSON.parse(notHeld.content[0]!.text!).error).toMatchObject({ code: "not_held", held: [] });

    const stopped = json(await call({ stop: true }));
    expect(stopped).toMatchObject({ queue: QUEUE, running: false, held: [] });
    expect(stopped.error).toBeUndefined();
    expect(stopped.ended).toHaveLength(2);
    expect(existsSync(join(dir, "stdin-closed"))).toBe(true);
    expect(json(await call({ stop: true }))).toEqual({ queue: QUEUE, running: false, held: [], ended: [], feedback: [] });
  });

  it("starts the consumer on the Clax named by remote, and notes another remote while it runs", async () => {
    const { pi, ctx, dir, say } = load();
    const call = async (args: object) => pi.callTool("clax_queue_consume", { queue: QUEUE, ...args }, ctx);
    const starting = call({ remote: "acme", consumer: "ci" });
    say(consuming);
    expect(json(await starting).running).toBe(true);
    expect(readFileSync(join(dir, "args"), "utf8").trim().split("\n")).toEqual([
      "--json", "queue", "consume", QUEUE, "--parallel", "1", "--stop-on-eof", "--limit", "60", "--remote", "acme", "--as=ci",
    ]);
    expect(json(await call({ remote: "acme" })).note).toBeUndefined();
    expect(json(await call({ remote: "https://other.example" })).note).toMatch(/^already consuming as ci, 1 at once on acme: /);
    const blank = await call({ remote: " " });
    expect(blank.isError).toBe(true);
    expect(JSON.parse(blank.content[0]!.text!).error.code).toBe("invalid_args");
    await call({ stop: true });
  });

  it("waits for a claim, one wait at a time, and a stop ends a wait", async () => {
    const { pi, ctx, say } = load();
    const call = async (args: object) => pi.callTool("clax_queue_consume", { queue: QUEUE, ...args }, ctx);
    const starting = call({});
    say(consuming);
    expect(json(await starting).running).toBe(true);
    // Of two waits, the second is answered at once; the other stays open.
    const a = call({ wait: true });
    const b = call({ wait: true });
    const first = await Promise.race([a.then(r => ({ r, other: b })), b.then(r => ({ r, other: a }))]);
    expect(json(first.r)).toMatchObject({ already_waiting: true, held: [] });
    say(claimed(A, reportDir(A)));
    const woken = json(await first.other);
    expect(woken.held.map((h: { report: string }) => h.report)).toEqual([A]);
    expect(woken.already_waiting).toBeUndefined();
    // A wait holds no turn: a stop goes on, and ends the one open.
    const c = call({ wait: true });
    const d = call({ wait: true });
    const answered = await Promise.race([c.then(r => ({ r, other: d })), d.then(r => ({ r, other: c }))]);
    expect(json(answered.r).already_waiting).toBe(true);
    expect(json(await call({ stop: true })).running).toBe(false);
    expect(json(await answered.other)).toMatchObject({ running: false, held: [] });
  });

  it("gives the session each claim's notice as a follow-up message", async () => {
    const { pi, ctx, say } = load();
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    const starting = pi.callTool("clax_queue_consume", { queue: QUEUE }, ctx);
    say(consuming);
    const started = json(await starting);
    expect(started.wake).toEqual({ when_idle: true, via: "inject", sure: true, do: expect.stringContaining("through the Clax Pi extension") });
    const da = reportDir(A);
    say({ ...claimed(A, da), title: 'Invoice "4821"\n  total' });
    await expect.poll(() => pi.sent.length).toBe(1);
    expect(pi.sent[0]).toEqual({
      content: `[clax] Consumer "ci" claimed report ${A} in queue ${QUEUE}: "Invoice '4821' total" (http://x/${A}). Its files are in ${da}: give a worker ${join(da, "instructions.md")}, which says how to work it and to end by writing outcome.json there. Call queue_consume with queue "${QUEUE}" for every report held.`,
      options: { deliverAs: "followUp" },
    });
    await pi.emit("session_shutdown", { type: "session_shutdown" }, ctx);
  });

  it("tells a busy session of a claim at its turn's end, and never of one a result already showed it", async () => {
    const { pi, ctx, busy, say } = load();
    const call = (args: object) => pi.callTool("clax_queue_consume", { queue: QUEUE, ...args }, ctx);
    await pi.emit("session_start", { type: "session_start", reason: "startup" }, ctx);
    busy.is = true;
    const starting = call({});
    say(consuming);
    await starting;
    // Claimed in the turn, and seen in a result: no notice follows.
    say(claimed(A, reportDir(A)));
    await expect.poll(async () => json(await call({})).held.length).toBe(1);
    await pi.emit("agent_end", { type: "agent_end" }, ctx);
    expect(pi.sent).toEqual([]);
    // Claimed in the next turn and not seen: told when that turn ends.
    say({ report: A, url: `http://x/${A}`, outcome: "fix" });
    say(claimed(B, reportDir(B)));
    await expect.poll(async () => { await pi.emit("agent_end", { type: "agent_end" }, ctx); return pi.sent.length; }).toBe(1);
    expect((pi.sent[0].content as string).startsWith(`[clax] Consumer "ci" claimed report ${B} in queue ${QUEUE}`)).toBe(true);
    await pi.emit("session_shutdown", { type: "session_shutdown" }, ctx);
  });

  it("ends the consumer when the session shuts down", async () => {
    const { pi, ctx, dir, say } = load();
    const starting = pi.callTool("clax_queue_consume", { queue: QUEUE }, ctx);
    say(consuming);
    expect(json(await starting).running).toBe(true);
    await pi.emit("session_shutdown", { type: "session_shutdown" }, ctx);
    expect(existsSync(join(dir, "stdin-closed"))).toBe(true);
  });

  it("reports a consumer that cannot start with the last lines it wrote", async () => {
    // The stand-in fails as `clax queue consume` does with several consumers.
    const failing = fakeExe(join(scratch, "failing", "clax"), `#!/bin/sh
if [ "$1" = --version ]; then echo "clax 0.12.0"; exit 0; fi
echo "error: the queue has 2 consumers: ci, triage; pass --as" >&2
exit 1
`);
    const pi = new FakePi();
    claxExtension({ home, env: { ...process.env, CLAX_BIN: failing, CLAX_CODEX_BIN: "", CLAX_NO_OPEN: "1" } })(pi.api);
    const { ctx } = fakeContext(scratch, "pi-consume-failing");
    const out = await pi.callTool("clax_queue_consume", { queue: QUEUE }, ctx);
    expect(out.isError).toBe(true);
    expect(JSON.parse(out.content[0]!.text!).error).toEqual({ code: "consume_failed", message: "error: the queue has 2 consumers: ci, triage; pass --as", exit: 1 });
  });
});
