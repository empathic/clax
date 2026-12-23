// The `clax queue consume` process `clax_queue_consume` runs for this Pi
// session, one per queue, as the stdio shim runs one per session and queue
// for the other harnesses (crates/clax-mcp/src/consume.rs, whose behaviour
// this follows): the `clax` binary with `--json`, `--stop-on-eof` and
// `--limit`, and a pipe on its standard input that only the extension
// holds. Its stdout lines (`consuming`, `claimed`, and each
// report's outcome line) are kept as a `Seen`, which the tool's status is
// made from; the last lines of its stderr say why it ended.
//
// The process cannot outlive the extension holding claims: closing its
// standard input stops it as Ctrl-C does (every claim released), and the
// pipe closes however Pi exits. `stop`, and `stopAll` at session_shutdown,
// close it and wait for the process, killing it by its PID if it does not
// end in time. The process and its pipes never keep Pi's event loop alive.
import { spawn, type ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

type Json = Record<string, any>;

/** Minutes a report is held with no outcome before the process releases it. */
export const LIMIT_MINUTES = 60;
/** How long a start waits for the `consuming` line or the process's exit. */
const START_WAIT_MS = 15_000;
/** How long a release waits for the process to post it. */
const RELEASE_WAIT_MS = 3_000;
/** How long a stop waits for the process to release what it holds and exit. */
const STOP_WAIT_MS = 10_000;
/** How long a killed process has to be reaped. */
const KILL_WAIT_MS = 2_000;
/** The outcome lines kept: `ended` in a status. */
const ENDED_KEPT = 20;
/** The stderr lines kept, the last ones. */
const STDERR_KEPT = 20;
/** The longest a `wait` waits. */
const WAIT_MS = 50_000;

/** The `wake` of a running process's status: the extension gives the
 * session each claim's notice. */
export const WAKE = { when_idle: true, via: "inject", sure: true, do: "Start nothing: each report claimed wakes this session through the Clax Pi extension, with its directory and instructions. End your turn when you are done." };

/** Title `raw` as a notice quotes it (as `clax_core::feedback::notice_title`
 * does): on one line, its whitespace collapsed, `"` as `'`, at most 80
 * characters. */
function noticeTitle(raw: string): string {
  return [...raw.split(/\s+/).filter(Boolean).join(" ").replace(/"/g, "'")].slice(0, 80).join("");
}

/** The notice a session is given of a claim (as
 * `clax_mcp::consume::claim_notice` words it): `line` is the process's
 * `claimed` line, `consumer` the name it runs as. The report's title is the
 * only text in it an app's user wrote. */
export function claimNotice(queue: string, consumer: string, line: Json): string {
  const s = (k: string) => (typeof line[k] === "string" ? line[k] : "");
  return `[clax] Consumer "${consumer}" claimed report ${s("report")} in queue ${queue}: "${noticeTitle(s("title"))}" (${s("url")}). Its files are in ${s("dir")}: give a worker ${s("instructions")}, which says how to work it and to end by writing outcome.json there. Call queue_consume with queue "${queue}" for every report held.`;
}

/** What one run of the process has said, its times in milliseconds. */
export class Seen {
  /** The `consuming` line's `consumer` (`{id, name}`) once it came. */
  consumer: Json | null = null;
  parallel: number | null = null;
  /** Each report claimed and not ended, oldest first: its `claimed` line
   * without `event`, and when it came. */
  held: { line: Json; at: number }[] = [];
  /** The last ENDED_KEPT outcome lines, oldest first, and when each came. */
  ended: { line: Json; at: number }[] = [];
  /** The last STDERR_KEPT lines of stderr. */
  stderr: string[] = [];
  /** How the process ended (`exit` in a status), once it has. */
  exit: number | string | undefined = undefined;
  /** Counts each change to what a status shows. */
  changes = 0;

  /** Takes stdout line `text`, which came at `at`; the `claimed` line
   * (without `event`) when it is one. A line that is not a JSON object of
   * the three kinds is passed over. */
  line(text: string, at: number): Json | undefined {
    let v: unknown;
    try {
      v = JSON.parse(text);
    } catch {
      return;
    }
    if (!v || typeof v !== "object" || Array.isArray(v)) return;
    const o = v as Json;
    if (o.event === "consuming") {
      this.consumer = o.consumer ?? null;
      this.parallel = typeof o.parallel === "number" ? o.parallel : null;
    } else if (o.event === "claimed") {
      const { event: _event, ...line } = o;
      this.held = this.held.filter(h => h.line.report !== line.report);
      this.held.push({ line, at });
      this.changes++;
      return line;
    } else if (o.event === undefined && "outcome" in o) {
      this.held = this.held.filter(h => h.line.report !== o.report);
      this.ended.push({ line: o, at });
      if (this.ended.length > ENDED_KEPT) this.ended.splice(0, this.ended.length - ENDED_KEPT);
    } else {
      return undefined;
    }
    this.changes++;
    return undefined;
  }

  /** The name of the consumer it runs as (its ID without one). */
  consumerName(): string {
    return (this.consumer?.name ?? this.consumer?.id ?? "its consumer") as string;
  }

  /** Keeps stderr line `text`. */
  stderrLine(text: string): void {
    this.stderr.push(text);
    if (this.stderr.length > STDERR_KEPT) this.stderr.splice(0, this.stderr.length - STDERR_KEPT);
  }

  /** The last lines of stderr, one per line. */
  stderrTail(): string {
    return this.stderr.join("\n");
  }

  holds(report: string): boolean {
    return this.held.some(h => h.line.report === report);
  }

  /** The status of queue `queue` at `now`: `held` with each report's
   * `held_s`, and `ended` with each outcome's `ended_s` (seconds since it
   * ended). Once the process has ended nothing is held. */
  status(queue: string, now: number): Json {
    const secs = (at: number) => Math.max(0, Math.floor((now - at) / 1000));
    const running = this.exit === undefined;
    return {
      queue,
      running,
      consumer: this.consumer,
      parallel: this.parallel,
      held: running ? this.held.map(h => ({ ...h.line, held_s: secs(h.at) })) : [],
      ended: this.ended.map(e => ({ ...e.line, ended_s: secs(e.at) })),
    };
  }
}

/** Writes `{"outcome":"release","note":…}` as `outcome.json` in `dir`
 * atomically (a file of its own in `dir`, then renamed); false, writing
 * nothing, when `dir` already has an `outcome.json`. */
export function writeRelease(dir: string, note?: string): boolean {
  const target = join(dir, "outcome.json");
  if (existsSync(target)) return false;
  const body: Json = { outcome: "release" };
  if (note !== undefined) body.note = note;
  const tmp = join(dir, `.outcome.json.${randomUUID()}.tmp`);
  writeFileSync(tmp, JSON.stringify(body));
  try {
    renameSync(tmp, target);
  } catch (e) {
    rmSync(tmp, { force: true });
    throw e;
  }
  return true;
}

/** What a `clax_queue_consume` call asks of the queue's process. */
export interface Ask {
  /** The Clax the queue is on (`--remote`), for a start; none: this one. */
  remote?: string;
  consumer?: string;
  parallel?: number;
  release?: { report: string; note?: string };
  stop: boolean;
  /** Returns once a report is claimed or ends (or the process ends) since
   * the session's last result, at most WAIT_MS later. */
  wait?: boolean;
}

/** An error result's `{code, message, …}`, thrown by `Consumers.call`. */
export class ConsumeError extends Error {
  constructor(readonly error: Json) {
    super(String(error.message));
  }
}

/** How the process is started: the binary, its home and environment, and
 * the port for a daemon it starts (none: the CLI's default). */
export interface Launch {
  bin: () => Promise<string>;
  home: string;
  env: NodeJS.ProcessEnv;
  port?: number;
}

/** One running (or ended, not yet reported) process. */
class Run {
  readonly seen = new Seen();
  readonly started: number;
  private readonly waiters = new Set<() => void>();
  /** Seen's `changes` as of the session's last result. */
  reported = 0;
  /** A `wait` is open. */
  waiting = false;

  /** `remote`: the one it was started with. */
  constructor(readonly child: ChildProcess, readonly remote: string | undefined, private readonly now: () => number) {
    this.started = now();
  }

  changed(): void {
    for (const w of [...this.waiters]) w();
  }

  /** The reports a status has shown the session as held. */
  readonly shown = new Set<unknown>();

  /** Its status: the session's result. */
  status(queue: string): Json {
    this.reported = this.seen.changes;
    for (const h of this.seen.held) this.shown.add(h.line.report);
    return this.seen.status(queue, this.now());
  }

  /** Waits up to `ms` until `done` holds of what the process said; whether it does. */
  until(ms: number, done: (s: Seen) => boolean): Promise<boolean> {
    if (done(this.seen)) return Promise.resolve(true);
    return new Promise(resolve => {
      const finish = (v: boolean) => { clearTimeout(t); this.waiters.delete(check); resolve(v); };
      const check = () => { if (done(this.seen)) finish(true); };
      const t = setTimeout(() => finish(false), ms);
      t.unref?.();
      this.waiters.add(check);
    });
  }

  /** Closes its standard input, waits up to `ms` for it to exit, and kills
   * it by its PID when it has not; whether it had to be killed. */
  async end(ms: number): Promise<boolean> {
    this.child.stdin?.end();
    if (await this.until(ms, s => s.exit !== undefined)) return false;
    this.child.kill("SIGKILL");
    await this.until(KILL_WAIT_MS, s => s.exit !== undefined);
    return true;
  }
}

/** A call that waits on `run` once its turn is over. */
class Waiting {
  constructor(readonly run: Run) {}
}

/** The `clax queue consume` processes of one Pi session, by queue. */
export class Consumers {
  private readonly runs = new Map<string, Run>();
  /** Each queue's calls, one at a time. */
  private readonly turns = new Map<string, Promise<unknown>>();
  /** Called when a report is claimed. Set by the extension. */
  onClaim?: () => void;

  /** The notice of each report claimed and not ended that no status has
   * shown the session, each given once: what the extension gives the
   * session when it is idle, so a claim it already saw in a result is not
   * told again. */
  unshownNotices(): string[] {
    const out: string[] = [];
    for (const [queue, run] of this.runs) {
      if (run.seen.exit !== undefined) continue;
      for (const h of run.seen.held) {
        if (run.shown.has(h.line.report)) continue;
        run.shown.add(h.line.report);
        out.push(claimNotice(queue, run.seen.consumerName(), h.line));
      }
    }
    return out;
  }

  constructor(private readonly launch: Launch, private readonly now: () => number = () => Date.now()) {}

  /** Does what `ask` asks of session `session`'s process for queue `queue`,
   * one call per queue at a time (a wait between its turns); its status
   * (without `wake`). Throws ConsumeError for an error result. */
  async call(session: string, queue: string, ask: Ask): Promise<Json> {
    const out = await this.turn(queue, () => this.callNow(session, queue, ask));
    return out instanceof Waiting ? this.waitOn(queue, out.run) : out;
  }

  /** Runs `f` once every earlier call on queue `queue` has. */
  private turn<T>(queue: string, f: () => Promise<T>): Promise<T> {
    const prev = this.turns.get(queue) ?? Promise.resolve();
    const next = prev.catch(() => undefined).then(f);
    const settled = next.catch(() => undefined);
    this.turns.set(queue, settled);
    void settled.then(() => { if (this.turns.get(queue) === settled) this.turns.delete(queue); });
    return next;
  }

  /** Waits for a change to `run` since the session's last result, outside
   * the queue's turns (a release or a stop goes on), then its status. */
  private async waitOn(queue: string, run: Run): Promise<Json> {
    const since = run.reported;
    try {
      await run.until(WAIT_MS, s => s.changes !== since);
    } finally {
      run.waiting = false;
    }
    return this.turn(queue, async () => {
      if (this.runs.get(queue) !== run) return { queue, running: false, held: [], ended: [] };
      if (run.seen.exit !== undefined) {
        this.runs.delete(queue);
        return died(run.seen, run.status(queue));
      }
      return run.status(queue);
    });
  }

  private async callNow(session: string, queue: string, ask: Ask): Promise<Json | Waiting> {
    const run = this.runs.get(queue);
    // A process that ended by itself is reported once, then forgotten: the
    // next call starts another.
    if (run && run.seen.exit !== undefined) {
      this.runs.delete(queue);
      return died(run.seen, run.status(queue));
    }
    if (ask.stop) {
      if (!run) return { queue, running: false, held: [], ended: [] };
      this.runs.delete(queue);
      const killed = await run.end(STOP_WAIT_MS);
      const out = run.status(queue);
      out.running = false;
      if (killed) out.error = `clax queue consume did not stop within ${STOP_WAIT_MS / 1000} s and was killed: the reports it held stay claimed until their claims lapse`;
      return out;
    }
    if (ask.release) {
      const { report, note } = ask.release;
      if (!run) throw new ConsumeError({ code: "not_consuming", message: `this session is not consuming queue ${queue}: nothing is held`, held: [] });
      const h = run.seen.held.find(x => x.line.report === report);
      if (!h || typeof h.line.dir !== "string") {
        const ids = run.seen.held.map(x => x.line.report);
        throw new ConsumeError({ code: "not_held", message: `report ${report} is not held; held: ${ids.length ? ids.join(", ") : "none"}`, held: ids });
      }
      let wrote: boolean;
      try {
        wrote = writeRelease(h.line.dir, note);
      } catch (e) {
        throw new ConsumeError({ code: "file_unwritable", message: `cannot write ${join(h.line.dir, "outcome.json")}: ${e instanceof Error ? e.message : String(e)}` });
      }
      if (!wrote) throw new ConsumeError({ code: "outcome_written", message: `report ${report} already has an outcome.json: Clax posts that outcome` });
      await run.until(RELEASE_WAIT_MS, s => !s.holds(report) || s.exit !== undefined);
      return run.status(queue);
    }
    if (run) {
      if (ask.wait && run.seen.changes === run.reported) {
        if (run.waiting) return { ...run.status(queue), already_waiting: true };
        run.waiting = true;
        return new Waiting(run);
      }
      const out = run.status(queue);
      const note = differs(run.seen, run.remote, ask);
      if (note) out.note = note;
      return out;
    }
    let started: Run;
    try {
      started = await this.start(queue, ask);
    } catch (e) {
      throw new ConsumeError({ code: "consume_failed", message: `cannot run clax queue consume: ${e instanceof Error ? e.message : String(e)}` });
    }
    const up = await started.until(START_WAIT_MS, s => s.consumer !== null || s.exit !== undefined);
    if (started.seen.exit !== undefined) {
      const why = started.seen.stderrTail();
      const exit = started.seen.exit;
      throw new ConsumeError({ code: "consume_failed", message: why || `clax queue consume exited (${exit}) before consuming`, exit });
    }
    const out = started.status(queue);
    if (!up) out.note = `clax queue consume has not said which consumer it runs as within ${START_WAIT_MS / 1000} s; call again for its status`;
    this.runs.set(queue, started);
    return out;
  }

  /** Starts the process for `ask` on queue `queue`, and reads its output. */
  private async start(queue: string, ask: Ask): Promise<Run> {
    const { home, env, port } = this.launch;
    const bin = await this.launch.bin();
    const args = [
      "--json",
      ...(port === undefined ? [] : ["--port", String(port)]),
      "queue", "consume", queue,
      "--parallel", String(ask.parallel ?? 1),
      "--stop-on-eof",
      "--limit", String(LIMIT_MINUTES),
      ...(ask.remote === undefined ? [] : ["--remote", ask.remote]),
      ...(ask.consumer === undefined ? [] : [`--as=${ask.consumer}`]),
    ];
    // The owner's credentials, never a consumer token or an instance named
    // in Pi's environment.
    const { CLAX_CONSUMER_TOKEN: _t, CLAX_URL: _u, CLAX_QUEUE: _q, ...rest } = env;
    const child = spawn(bin, args, { stdio: ["pipe", "pipe", "pipe"], env: { ...rest, CLAX_HOME: home, CLAX_CHANNEL: "agent" } });
    const run = new Run(child, ask.remote, this.now);
    let reading = 2;
    let exit: number | string | undefined;
    const settle = () => {
      if (reading > 0 || exit === undefined || run.seen.exit !== undefined) return;
      run.seen.exit = exit;
      run.seen.changes++;
      run.changed();
    };
    const read = (stream: NodeJS.ReadableStream | null, take: (l: string) => void) => {
      if (!stream) { reading--; return; }
      const lines = createInterface({ input: stream });
      lines.on("line", l => { take(l); run.changed(); });
      lines.on("close", () => { reading--; settle(); });
    };
    read(child.stdout, l => {
      const claimed = run.seen.line(l, this.now());
      if (claimed) this.onClaim?.();
    });
    read(child.stderr, l => run.seen.stderrLine(l));
    child.on("error", e => {
      run.seen.stderrLine(e.message);
      exit = exit ?? "not run";
      reading = 0;
      settle();
    });
    child.on("exit", (code, signal) => {
      exit = code ?? `signal ${signal}`;
      settle();
    });
    // A write to a process that has gone is no error of the call's.
    child.stdin?.on("error", () => undefined);
    for (const s of [child.stdin, child.stdout, child.stderr]) (s as unknown as { unref?: () => void } | null)?.unref?.();
    child.unref();
    return run;
  }

  /** Ends every process, each within `ms` (then killed): for the session's
   * end. A call in progress (a start waiting for its first line) finishes
   * first, so the process it starts is ended too. */
  async stopAll(ms: number = STOP_WAIT_MS): Promise<void> {
    await Promise.all([...this.turns.values()]);
    const runs = [...this.runs.values()];
    this.runs.clear();
    await Promise.all(runs.map(r => (r.seen.exit === undefined ? r.end(ms) : undefined)));
  }
}

/** The status of a process that ended by itself: `status` with `exit` and,
 * as `error`, the last lines of its stderr. */
function died(seen: Seen, status: Json): Json {
  return { ...status, exit: seen.exit ?? null, error: seen.stderrTail() || "clax queue consume ended by itself" };
}

/** What a call to a process already running (started with `remote`) asks
 * that it cannot change (another consumer, `parallel` or `remote`), said as
 * the status's `note`. */
export function differs(seen: Seen, remote: string | undefined, ask: Ask): string | undefined {
  const c = seen.consumer;
  const otherConsumer = ask.consumer !== undefined && c !== null && c.id !== ask.consumer && c.name !== ask.consumer;
  const otherParallel = ask.parallel !== undefined && seen.parallel !== null && seen.parallel !== ask.parallel;
  const otherRemote = ask.remote !== undefined && ask.remote !== remote;
  if (!otherConsumer && !otherParallel && !otherRemote) return undefined;
  const name = (c?.name ?? c?.id ?? "its consumer") as string;
  return `already consuming as ${name}, ${seen.parallel ?? 1} at once${remote === undefined ? "" : ` on ${remote}`}: consumer, parallel and remote change nothing while it runs; call with stop: true first to change them`;
}
