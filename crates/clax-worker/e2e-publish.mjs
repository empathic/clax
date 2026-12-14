// A local Clax daemon publishing to the Worker as a hosted Clax, under
// `wrangler dev --local`: the local daemon signs in by device code (the
// Worker's owner approves it in a browser session), pushes an artifact of
// three versions, sees them on the Worker with their authorship, pushes a
// new local version, and is refused when the public copy moved, then pushes
// onto a fork of it.
//
// Usage: CLAX_TEST_BIN=<absolute path to clax> node e2e-publish.mjs
// [--no-build] (the web UI built first with scripts/build-web.sh). Run
// state lives under
// target/clax-worker/e2e-publish/; the local daemon's home is a fresh temporary
// directory, stopped by its PID and removed at the end.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { HANG_MS, STATE, build, freePort, pruneRuns, start, timeout, until, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "e2e-publish");
const TOKEN = "e2e-owner-token-" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
const SECRET = "e2e setup secret " + Math.random().toString(36).slice(2);
/** How long the daemon is given to end on its own before it is ended by its PID. */
const STOP_GRACE_MS = 5_000;
// Just past the device-code grant's poll interval (DEVICE_INTERVAL_SECS,
// crates/clax-store/src/device.rs): a poll sooner is refused `slow_down`.
const POLL_INTERVAL_MS = 5_200;

function check(ok, what, detail) {
  if (!ok) throw new Error(`FAIL ${what}: ${JSON.stringify(detail)}`);
  console.log(`ok   ${what}`);
}

/** `method` `path` on `base` with `headers`; `{status, body}`. */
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
  return { status: res.status, body: v, headers: res.headers };
}

/** The `sh -c` script the local daemon runs under (`sh -c HELD sh <clax>
 * serve …`), as web/e2e/fixtures.ts runs its daemons: a background reader
 * of the shell's standard input (a pipe this process holds and never
 * writes; fd 3, since a background job's own input is /dev/null) sends the
 * daemon SIGTERM when that input ends, and the shell execs the daemon,
 * which keeps the shell's PID. The input ends when `stop` closes the pipe,
 * or when the system does as this process ends, however it ends. */
const HELD = 'exec 3<&0; (cat <&3; kill -TERM $$) >/dev/null 2>&1 & exec "$@" </dev/null 3<&-';

/** The local daemon: a fresh home, `clax serve` on a free port, ready
 * once it says it listens (`clax daemon listening`, its daemon.json
 * written then) and answers its health check. It runs under `HELD`, so
 * when this process ends, however it ends, the daemon is sent SIGTERM.
 * `stop` asks it to shut down, then ends it by its PID. */
async function localDaemon(bin) {
  const home = mkdtempSync(join(tmpdir(), "clax-e2e-publish-"));
  writeFileSync(join(home, "config.toml"), '[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n');
  const port = await freePort();
  const child = spawn("/bin/sh", ["-c", HELD, "sh", bin, "serve", "--foreground", "--bind", "127.0.0.1", "--port", String(port)], {
    env: { ...process.env, CLAX_HOME: home, CLAX_CODEX_BIN: "", CLAX_E2E_UNSET_KEY: "" },
    stdio: ["pipe", "pipe", "inherit"],
  });
  const ended = () => child.exitCode !== null || child.signalCode !== null;
  const exited = new Promise((r) => (ended() ? r() : child.once("exit", r)));
  const listening = new Promise((resolve) => {
    let out = "";
    child.stdout.on("data", (b) => {
      out = (out + b.toString()).slice(-4000);
      if (out.includes("clax daemon listening")) resolve(true);
    });
    void exited.then(() => resolve(false));
  });
  const stopPid = async () => {
    if (!ended()) child.kill();
    if ((await Promise.race([exited, timeout(STOP_GRACE_MS)])) === "timeout") child.kill("SIGKILL");
    await exited;
    child.stdin.destroy();
    rmSync(home, { recursive: true, force: true });
  };
  const ready = await Promise.race([listening, timeout(HANG_MS)]);
  if (ready !== true) {
    await stopPid();
    throw new Error(ready === "timeout" ? `the local daemon did not listen within the ${HANG_MS / 1000} s hang guard` : "the local daemon exited before it listened");
  }
  const d = JSON.parse(readFileSync(join(home, "daemon.json"), "utf8"));
  const base = `http://127.0.0.1:${port}`;
  await until("the local daemon answers its health check", () => fetch(`${base}/healthz`).then((r) => r.ok, () => false));
  const auth = { authorization: `Bearer ${d.token}` };
  return {
    base,
    api: (method, path, body) => call(base, method, path, { body, headers: auth }),
    stop: async () => {
      await fetch(`${base}/api/admin/shutdown`, { method: "POST", headers: auth }).catch(() => {});
      await Promise.race([exited, timeout(STOP_GRACE_MS)]);
      await stopPid();
    },
  };
}

const page = (n) => ({ "index.html": { content: `<title>Tide tables</title><h1>Tide tables</h1><p>Draft ${n}.</p>`, encoding: "utf8" } });

async function main() {
  const bin = process.env.CLAX_TEST_BIN;
  if (!bin || !bin.startsWith("/")) throw new Error("set CLAX_TEST_BIN to an absolute path of a clax binary");
  await build();
  pruneRuns(ROOT, 3);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const port = await freePort();
  const origin = `http://localhost:${port}`;
  const config = writeConfig(dir, { HOSTED: "1", PUBLIC_ORIGIN: origin, SETUP_SECRET: SECRET, CLAX_TOKEN: TOKEN });
  let w;
  let local;
  try {
    w = await start(dir, config, 1, port);
    local = await localDaemon(bin);
    const owner = (method, path, body) => call(origin, method, path, { body, headers: { authorization: `Bearer ${TOKEN}` } });

    // The Worker's owner signs a browser in.
    const setup = await call(origin, "POST", "/api/hosted/setup", { body: { secret: SECRET, name: "Ada" }, headers: { origin } });
    check(setup.status === 200, "the owner signs in on the Worker", setup.body);
    const cookie = setup.headers.get("set-cookie").split(";")[0];
    const browser = (method, path, body) => call(origin, method, path, { body, headers: { cookie, origin } });

    // The local daemon signs in by device code.
    const add = await local.api("POST", "/api/remotes", { url: origin, name: "tides" });
    check(add.status === 201 && add.body.verification_url === `${origin}/device?code=${add.body.user_code}`, "the Worker hands the local daemon a device code", add.body);
    const pageRes = await fetch(`${origin}/device?code=${add.body.user_code}`, { headers: { cookie } });
    check(pageRes.ok && (await pageRes.text()).includes("<div id=\"app\""), "the Worker serves the approval page", pageRes.status);
    const peek = await browser("GET", `/api/hosted/device/${add.body.user_code}`);
    check(peek.status === 200 && peek.body.client_name.startsWith("Clax on "), "the approval names the requesting machine", peek.body);
    const pending = await local.api("POST", `/api/remotes/${add.body.remote.id}/poll`, {});
    check(pending.body.status === "pending", "before approval the sign-in waits", pending.body);
    const approve = await browser("POST", `/api/hosted/device/${add.body.user_code}/approve`, {});
    check(approve.status === 200, "the owner approves it", approve.body);
    const connected = await until("the local daemon's sign-in is no longer pending", async () => {
      // oxlint-disable-next-line clax-timing/timer-delay -- the grant's poll interval is real time on the Worker (a sooner poll is refused slow_down), which no clock of this process reaches: each poll waits it out, and the answer decides
      await new Promise((r) => setTimeout(r, POLL_INTERVAL_MS));
      const r = await local.api("POST", "/api/remotes/tides/poll", {});
      return r.body.status !== "pending" && r;
    });
    check(connected.body.status === "connected" && connected.body.remote.person_name === "Ada", "the local daemon receives the owner's agent token", connected.body);
    const tokens = await browser("GET", "/api/hosted/agent-tokens");
    check(tokens.body.tokens.some((t) => t.id === connected.body.remote.grant_id), "the token is listed on People", tokens.body);
    const again = await browser("POST", `/api/hosted/device/${add.body.user_code}/approve`, {});
    check(again.status === 404, "a code is used once", again.body);

    // An artifact of three versions, pushed.
    const a = await local.api("POST", "/api/artifacts", { contract: "clax@1.0", title: "Tide tables", files: page(1) });
    const aid = a.body.artifact.id;
    await local.api("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: page(2), label: "Second", note: "Evening tides" });
    await local.api("POST", `/api/artifacts/${aid}/versions`, { if_version: 2, files: page(3), label: "Third" });
    const pushed = await local.api("POST", `/api/artifacts/${aid}/push`, {});
    check(pushed.status === 200 && pushed.body.pushed.length === 3, "a push sends all three versions", pushed.body);
    const rid = pushed.body.link.remote_artifact_id;
    check(pushed.body.url === `${origin}/a/${rid}`, "the public link is the Worker's", pushed.body.url);
    const versions = await owner("GET", `/api/artifacts/${rid}/versions`);
    const vs = versions.body.versions;
    check(vs.length === 3 && vs[1].label === "Second" && vs[1].note === "Evening tides", "the Worker has the three versions with their labels and notes", vs);
    const listed = await owner("GET", `/api/artifacts/${rid}`);
    check(listed.body.artifact.title === "Tide tables", "the public artifact keeps its title", listed.body.artifact);
    const file = await owner("GET", `/api/artifacts/${rid}/versions/3/files/index.html`);
    check(String(file.body).includes("Draft 3."), "version 3's file is there", file.body);

    // A new local version follows.
    await local.api("POST", `/api/artifacts/${aid}/versions`, { if_version: 3, files: page(4) });
    const next = await local.api("POST", `/api/artifacts/${aid}/push`, {});
    check(next.status === 200 && JSON.stringify(next.body.pushed) === JSON.stringify([{ n: 4, remote_n: 4 }]), "a new local version is pushed on its own", next.body);

    // Someone publishes on the public copy: the next push is refused.
    const theirs = await owner("POST", `/api/artifacts/${rid}/versions`, { if_version: 4, files: page("theirs") });
    check(theirs.status === 201, "someone publishes on the public copy", theirs.body);
    await local.api("POST", `/api/artifacts/${aid}/versions`, { if_version: 4, files: page(5) });
    const refused = await local.api("POST", `/api/artifacts/${aid}/push`, {});
    check(refused.status === 409 && refused.body.error.code === "remote_moved" && refused.body.error.remote_version === 5, "a push is refused when the public copy moved", refused.body);
    const still = await owner("GET", `/api/artifacts/${rid}`);
    check(still.body.artifact.current_version === 5, "nothing on the public copy was overwritten", still.body.artifact);
    const forked = await local.api("POST", `/api/artifacts/${aid}/push`, { mode: "fork" });
    check(forked.status === 200 && forked.body.link.remote_artifact_id !== rid, "it pushes onto a fork instead", forked.body);
    const fork = await owner("GET", `/api/artifacts/${forked.body.link.remote_artifact_id}`);
    check(fork.body.artifact.forked_from?.artifact_id === rid && fork.body.artifact.current_version === 2, "the fork is of the public copy, with the new version", fork.body.artifact);
    console.log("e2e-publish: ok");
  } finally {
    if (local) await local.stop();
    if (w) await w.stop();
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
