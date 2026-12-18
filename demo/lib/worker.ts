// The Worker (crates/clax-worker) as a hosted Clax under `wrangler dev
// --local`, for the demo runner (demo/local.ts) and the end-to-end test
// (web/e2e/hosted-demo-worker.spec.ts): a wrangler.json for a run
// directory with hosted vars, one `wrangler dev` started on it in a process
// group of its own, and a person's repository token from the server's
// git-token route, as the Clone dialog asks for one.
//
// The Worker must be built first (`scripts/build-web.sh`, then
// `crates/clax-worker/build.sh`, which `buildWorker` runs), and its
// packages installed (`scripts/pnpm-install-stamped.sh crates/clax-worker`).

import { spawn, type ChildProcess } from "node:child_process";
import { exited, stopGroup } from "./proc.ts";
import { existsSync, mkdirSync, openSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { PersonSession } from "./http.ts";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
/** The Worker's crate, where wrangler and its config live. */
export const WORKER_DIR = join(ROOT, "crates/clax-worker");

export function freePort(): Promise<number> {
  return new Promise((ok, fail) => {
    const s = createServer();
    s.once("error", fail);
    s.listen(0, "127.0.0.1", () => {
      const a = s.address();
      s.close(() => (typeof a === "object" && a !== null ? ok(a.port) : fail(new Error("no port"))));
    });
  });
}

/** Builds the Worker (`build.sh`, into target/clax-worker/build). The web
 * UI is built separately, first. `out` takes its stdout ("ignore" drops
 * it), or as a file descriptor both its stdout and its stderr. `fast`
 * builds the one for this machine only (`build.sh --fast`). */
export async function buildWorker(out: "inherit" | "ignore" | number = "inherit", fast = false): Promise<void> {
  const err = typeof out === "number" ? out : "inherit";
  const b = spawn(join(WORKER_DIR, "build.sh"), fast ? ["--fast"] : [], { cwd: WORKER_DIR, stdio: ["ignore", out, err] });
  await exited(b);
  if (b.exitCode !== 0) throw new Error(`crates/clax-worker/build.sh failed (${b.exitCode ?? b.signalCode})`);
}

export interface WorkerOptions {
  /** The run directory: the config, the log and `state/` (wrangler's --persist-to) go here. */
  dir: string;
  port: number;
  /** The setup secret `/api/hosted/setup` takes once. */
  secret: string;
  /** Live people seats per artifact. */
  seats: string;
  /** Extra vars, over the hosted ones. */
  vars?: Record<string, string>;
  /** Called with wrangler's process as soon as it is spawned, before it is ready. */
  onSpawn?: (child: ChildProcess) => void;
}

export interface RunningWorker {
  /** `http://localhost:<port>`, the public origin. */
  base: string;
  /** `http://127.0.0.1:<port>`, the content origin. */
  content: string;
  log: string;
  child: ChildProcess;
  /** Stops wrangler and its workerd by their process group. */
  stop(): Promise<void>;
}

/** The vars a hosted demo Worker runs with: the public origin
 * `http://localhost:<port>`, each artifact's site on `<id>.localhost:<port>`,
 * the setup secret, `seats` live people seats, and versions in the RepoDO
 * stand-in served over git smart HTTP. No dev or test routes: the demo's
 * git tokens are people's own (`gitToken`). */
export function demoVars(port: number, secret: string, seats: string): Record<string, string> {
  return {
    HOSTED: "1",
    PUBLIC_ORIGIN: `http://localhost:${port}`,
    SITE_DOMAIN: "localhost",
    SETUP_SECRET: secret,
    CLAX_LIVE_PEOPLE_SEATS: seats,
    REPO_STORE: "memory",
    GIT_SMART_HTTP: "1",
  };
}

/** The vars clax.dev's deploy gives the Worker over `demoVars`, as
 * demo/clax-dev-local.ts runs it (crates/clax-worker/deploy.mjs writes
 * them): GitHub sign-in's App, the key-encryption key CLAX_KEK (64 hex
 * digits) and the bundled Terms of Service and Privacy Policy. */
export function devLocalVars(o: { githubClientId: string; githubClientSecret: string; kek: string }): Record<string, string> {
  return { GITHUB_CLIENT_ID: o.githubClientId, GITHUB_CLIENT_SECRET: o.githubClientSecret, CLAX_KEK: o.kek, LEGAL: "bundled" };
}

/** wrangler.jsonc without its custom build (built beforehand), with
 * absolute paths and `vars` set, written to `dir/wrangler.json`. */
function writeConfig(dir: string, vars: Record<string, string>): string {
  const text = readFileSync(join(WORKER_DIR, "wrangler.jsonc"), "utf8")
    .split("\n")
    .filter((l) => !/^\s*\/\//.test(l))
    .join("\n");
  const config = JSON.parse(text) as { $schema?: string; build?: unknown; main: string; assets?: { directory: string }; vars?: Record<string, string> };
  delete config.$schema;
  delete config.build;
  config.main = join(WORKER_DIR, config.main);
  if (config.assets) config.assets.directory = resolve(WORKER_DIR, config.assets.directory);
  config.vars = { ...config.vars, ...vars };
  const path = join(dir, "wrangler.json");
  writeFileSync(path, JSON.stringify(config, null, 2));
  return path;
}

/** The Worker is up but its instance cannot open (its `/healthz` answers 500
 * "the instance could not start: …"), for example over data an earlier
 * build migrated: waiting longer changes nothing. */
export class InstanceCannotStart extends Error {}

/** Starts `wrangler dev --local` on `o.dir` with the demo's vars; resolves
 * once `/healthz` answers on the public origin, and rejects at once with
 * [`InstanceCannotStart`] when it answers that the instance cannot start. */
export async function startWorker(o: WorkerOptions, readyMs = 90_000): Promise<RunningWorker> {
  mkdirSync(o.dir, { recursive: true });
  const wrangler = join(WORKER_DIR, "node_modules/.bin/wrangler");
  if (!existsSync(wrangler)) throw new Error(`${wrangler} is missing: install the Worker's packages with scripts/pnpm-install-stamped.sh crates/clax-worker`);
  const config = writeConfig(o.dir, { ...demoVars(o.port, o.secret, o.seats), ...o.vars });
  const log = join(o.dir, "wrangler.log");
  const out = openSync(log, "a");
  // The log keeps every run's output; a failure shows this run's alone.
  const from = statSync(log).size;
  const thisRun = () => {
    const text = readFileSync(log, "utf8").slice(from).replace(/\n\s*\n/g, "\n").trim();
    return text ? `wrangler's output this run (the end; all of it in ${log}):\n${text.slice(-2000)}` : `wrangler printed nothing this run (${log}).`;
  };
  const inspector = await freePort();
  const child = spawn(
    wrangler,
    [
      "dev", "--local",
      "--config", config,
      "--ip", "127.0.0.1",
      "--port", String(o.port),
      "--inspector-port", String(inspector),
      "--persist-to", join(o.dir, "state"),
      "--show-interactive-dev-session=false",
      "--log-level", "warn",
    ],
    { cwd: o.dir, stdio: ["ignore", out, out], detached: true, env: { ...process.env, WRANGLER_SEND_METRICS: "false" } },
  );
  const pid = child.pid;
  if (pid === undefined) throw new Error("wrangler dev did not start");
  o.onSpawn?.(child);
  let gone = false;
  void exited(child).then(() => (gone = true));
  const stop = () => stopGroup(child);
  const base = `http://localhost:${o.port}`;
  const started = Date.now();
  const secs = () => ((Date.now() - started) / 1000).toFixed(1);
  // What the last `/healthz` got, for a timeout to say.
  let last = "no answer yet";
  try {
    for (;;) {
      if (gone) throw new Error(`wrangler dev exited after ${secs()} s, before /healthz answered (it last got: ${last}).\n${thisRun()}`);
      if (Date.now() - started > readyMs) throw new Error(`wrangler dev did not answer /healthz with 200 within ${readyMs / 1000} s (it last got: ${last}).\n${thisRun()}`);
      const res = await fetch(`${base}/healthz`, { signal: AbortSignal.timeout(5_000) }).catch((e: Error) => {
        const cause = e.cause as { code?: string; message?: string } | undefined;
        last = e.name === "TimeoutError" ? "no answer within 5 s" : `no connection (${cause?.code || cause?.message || e.message})`;
        return null;
      });
      if (res?.ok) break;
      if (res) {
        const body = await res.text().catch(() => "");
        last = `${res.status}${body ? `: ${body.trim().slice(0, 300)}` : ""}`;
        if (res.status === 500 && body.startsWith("the instance could not start")) throw new InstanceCannotStart(body.trim());
      }
      await new Promise((r) => setTimeout(r, 200));
    }
  } catch (e) {
    await stop();
    throw e;
  }
  return { base, content: `http://127.0.0.1:${o.port}`, log, child, stop };
}

/** A git token as `POST /api/artifacts/<id>/git-token` answers it
 * (docs/contract.md, "Git remotes"). */
export interface GitToken {
  artifact_id: string;
  scope: "read" | "write";
  remote: string;
  token: string;
  expires_at: string;
  clone_command: string;
  jj_clone_command: string;
  existing_checkout: Record<string, string>;
}

/** A token of `scope` for artifact `id`'s repository, handed to `who` by
 * the server's git-token route (`POST /api/artifacts/<id>/git-token`), as
 * the Clone dialog asks for one: their rights decide the scope, and a push
 * with a write token is a version they published. */
export function gitToken(who: PersonSession, id: string, scope: "read" | "write" = "read"): Promise<GitToken> {
  return who.call<GitToken>("POST", `/api/artifacts/${id}/git-token`, { scope });
}
