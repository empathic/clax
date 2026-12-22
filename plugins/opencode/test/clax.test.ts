// The plugin against a fake opencode context and a fake `clax`, which the
// plugin's own wrapper runs through CLAX_BIN.
import assert from "node:assert/strict";
import { appendFileSync, copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeExe } from "../../pi/test/fake-exe.ts";

/** A hang guard: it ends a test that is stuck and decides nothing. */
const HANG_MS = 120_000;
const PLUGIN = join(dirname(fileURLToPath(import.meta.url)), "..");

let scratch: string;
/** The plugin's directory, staged: the wrapper's limit on `clax --version`
 * (PROBE_SECS, 5 s) is raised, as the Pi tests' copy does, since a loaded
 * machine can be slower than that and the limit is not under test here. */
let stage: string;
let plugin: { id: string; setup(ctx: unknown): Promise<() => Promise<void>> };
let fakeClax: string;

before(async () => {
  scratch = realpathSync(mkdtempSync(join(tmpdir(), "clax-opencode-")));
  stage = join(scratch, "plugin");
  for (const f of ["server.ts", "skills/clax/SKILL.md"]) {
    mkdirSync(dirname(join(stage, f)), { recursive: true });
    copyFileSync(join(PLUGIN, f), join(stage, f));
  }
  const wrapper = readFileSync(join(PLUGIN, "scripts/ensure-clax.sh"), "utf8").replace(/^PROBE_SECS=\d+$/m, "PROBE_SECS=110");
  assert.match(wrapper, /\nPROBE_SECS=110\n/);
  mkdirSync(join(stage, "scripts"));
  writeFileSync(join(stage, "scripts/ensure-clax.sh"), wrapper, { mode: 0o755 });
  const version = /^CLAX_VERSION="([^"]+)"$/m.exec(wrapper)![1];
  // Logs each run to $CLAX_HOME/calls.log. A follower prints one notice,
  // then runs until it is killed by its PID; for a session whose ID ends
  // in _done it exits 0 at once, as one whose Clax session ended does. The
  // stop hook blocks while stop_hook_active is false.
  fakeClax = fakeExe(
    join(scratch, "bin", "clax"),
    `#!/bin/sh
log="$CLAX_HOME/calls.log"
case "$1" in
  --version) echo "clax ${version}" ;;
  feedback)
    echo "follow $$ $*" >> "$log"
    case "$*" in *_done) exit 0 ;; esac
    echo "[clax] Comment sent to you on \\"Page\\", thread t1"
    exec sleep 600 ;;
  hook)
    input="$(cat)"
    echo "hook $4 $input" >> "$log"
    case "$input" in *'"stop_hook_active":false'*)
      echo '{"decision":"block","reason":"[clax] 1 comment sent to you: hi"}' ;;
    esac ;;
esac
`,
  );
  plugin = (await import(pathToFileURL(join(stage, "server.ts")).href)).default;
});

after(() => rmSync(scratch, { recursive: true, force: true }));

/** A fresh Clax home for one test, named to the plugin's processes. */
function home(name: string): string {
  const h = join(scratch, name);
  mkdirSync(h, { recursive: true });
  process.env.CLAX_HOME = h;
  process.env.CLAX_BIN = fakeClax;
  return h;
}

function calls(h: string): string[] {
  try {
    return readFileSync(join(h, "calls.log"), "utf8").trim().split("\n");
  } catch {
    return [];
  }
}

/** A fake of the parts of opencode's plugin context the plugin uses. Every
 * call it records rechecks the conditions `until` waits for. */
function fakeContext(opts: { stored?: string[]; ended?: string[]; noIdleHook?: boolean } = {}) {
  const waiting = new Set<() => void>();
  const changed = () => waiting.forEach((check) => check());
  const until = (cond: () => boolean) =>
    new Promise<void>((resolve) => {
      const check = () => {
        if (!cond()) return;
        waiting.delete(check);
        resolve();
      };
      waiting.add(check);
      check();
    });
  const registration = { dispose: async () => {} };
  const servers = new Map<string, Record<string, unknown>>();
  const skills: Record<string, unknown>[] = [];
  const synthetic: Record<string, unknown>[] = [];
  const storage = new Map<string, unknown>([
    ...(opts.stored ?? []).map((id): [string, unknown] => [`follow/${id}`, true]),
    ...(opts.ended ?? []).map((id): [string, unknown] => [`follow/${id}`, false]),
  ]);
  const removed: string[] = [];
  let toolHook: (event: { tool: string; sessionID: string; input?: unknown; result?: unknown }) => unknown = () => {};
  let idleHook: ((event: { sessionID: string; background: unknown[] }) => Promise<void>) | undefined;
  const events: { type: string; data: { sessionID: string } }[] = [];
  let wakeEvents = () => {};
  const ctx = {
    mcp: { transform: async (edit: Function) => (edit({ set: (n: string, c: Record<string, unknown>) => servers.set(n, c) }), registration) },
    skill: { transform: async (edit: Function) => (edit({ add: (s: Record<string, unknown>) => skills.push(s) }), registration) },
    tool: { hook: async (_name: string, run: typeof toolHook) => ((toolHook = run), registration) },
    session: {
      hook: async (_name: string, run: NonNullable<typeof idleHook>) => {
        if (opts.noIdleHook) throw new Error("unknown hook experimental.idle");
        idleHook = run;
        return registration;
      },
      synthetic: async (input: Record<string, unknown>) => {
        synthetic.push(input);
        changed();
        return {};
      },
    },
    event: {
      subscribe: ({ signal }: { signal: AbortSignal }) => ({
        async *[Symbol.asyncIterator]() {
          while (!signal.aborted) {
            const next = events.shift();
            if (next) yield next;
            else await new Promise<void>((resolve) => ((wakeEvents = resolve), signal.addEventListener("abort", () => resolve())));
          }
        },
      }),
    },
    storage: {
      set: async (key: string, value: unknown) => (storage.set(key, value), changed()),
      remove: async (key: string) => (storage.delete(key), removed.push(key), changed()),
      scan: async ({ prefix }: { prefix: string }) => ({
        entries: [...storage.keys()].filter((key) => key.startsWith(prefix)).map((key) => ({ key, value: storage.get(key) })),
      }),
    },
    location: { directory: "/tmp/project" },
  };
  return {
    ctx,
    until,
    servers,
    skills,
    synthetic,
    storage,
    removed,
    toolCall: (tool: string, sessionID: string, input?: unknown, result?: unknown) => toolHook({ tool, sessionID, input, result }),
    idle: (sessionID: string) => idleHook!({ sessionID, background: [] }),
    hasIdleHook: () => idleHook !== undefined,
    emit: (type: string, sessionID: string) => (events.push({ type, data: { sessionID } }), wakeEvents()),
  };
}

const alive = (pid: number) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

test("it registers the Clax MCP server and skill", { timeout: HANG_MS }, async () => {
  home("register");
  const f = fakeContext();
  const cleanup = await plugin.setup(f.ctx);
  try {
    assert.equal(plugin.id, "clax");
    assert.deepEqual(f.servers.get("clax"), {
      type: "local",
      command: [join(stage, "scripts/ensure-clax.sh"), "exec", "mcp", "--agent", "opencode"],
      environment: { PLUGIN_ROOT: stage },
      codemode: false,
    });
    assert.equal(f.skills.length, 1);
    const skill = f.skills[0] as { id: string; name: string; description: string; path: string; content: string };
    assert.equal(skill.id, "clax");
    assert.equal(skill.name, "clax");
    assert.match(skill.description, /^Use when the user wants a web page/);
    assert.equal(skill.path, join(stage, "skills/clax/SKILL.md"));
    assert.ok(!skill.content.startsWith("---"));
    assert.match(skill.content, /## Live feedback in opencode/);
  } finally {
    await cleanup();
  }
});

test("it registers every skill the plugin ships, each under its directory's name", { timeout: HANG_MS }, async () => {
  home("skills");
  // The staged plugin with a second skill, and a directory without a SKILL.md.
  const two = join(scratch, "plugin-two");
  cpSync(stage, two, { recursive: true });
  mkdirSync(join(two, "skills/other"));
  writeFileSync(join(two, "skills/other/SKILL.md"), "---\nname: other\ndescription: Another skill\n---\n\n# Other\n");
  mkdirSync(join(two, "skills/notes"));
  writeFileSync(join(two, "skills/notes/README.md"), "Not a skill.\n");
  const withTwo: typeof plugin = (await import(pathToFileURL(join(two, "server.ts")).href)).default;
  const f = fakeContext();
  const cleanup = await withTwo.setup(f.ctx);
  try {
    const clax = readFileSync(join(stage, "skills/clax/SKILL.md"), "utf8");
    const body = clax.slice(clax.indexOf("\n---\n", 3) + "\n---\n".length);
    assert.deepEqual(f.skills, [
      {
        id: "clax",
        name: "clax",
        description: /^description: (.*)$/m.exec(clax)![1],
        path: join(two, "skills/clax/SKILL.md"),
        content: body,
      },
      {
        id: "other",
        name: "other",
        description: "Another skill",
        path: join(two, "skills/other/SKILL.md"),
        content: "\n# Other\n",
      },
    ]);
  } finally {
    await cleanup();
  }
});

test("a Clax tool call starts one follower per session, whose lines wake it", { timeout: HANG_MS }, async () => {
  const h = home("follow");
  const f = fakeContext();
  const cleanup = await plugin.setup(f.ctx);
  try {
    f.toolCall("bash", "ses_a");
    assert.equal(f.storage.size, 0, "only a Clax tool starts a follower");
    f.toolCall("clax_publish", "ses_a");
    f.toolCall("clax_status", "ses_a");
    await f.until(() => f.synthetic.length === 1);
    assert.deepEqual(f.synthetic[0], {
      sessionID: "ses_a",
      text: '[clax] Comment sent to you on "Page", thread t1',
      description: "Clax comment",
      delivery: "queue",
    });
    assert.equal(f.storage.get("follow/ses_a"), true);
    const follows = calls(h).filter((l) => l.startsWith("follow "));
    assert.equal(follows.length, 1);
    assert.match(follows[0], / feedback follow --agent opencode --harness-session ses_a$/);
  } finally {
    await cleanup();
  }
});

test("cleanup stops every follower and keeps them for the next load, which starts them again", { timeout: HANG_MS }, async () => {
  const h = home("reload");
  const f = fakeContext();
  const cleanup = await plugin.setup(f.ctx);
  f.toolCall("clax_publish", "ses_a");
  f.toolCall("clax_publish", "ses_b");
  await f.until(() => f.synthetic.length === 2);
  const pids = calls(h).map((l) => Number(l.split(" ")[1]));
  assert.equal(pids.length, 2);
  await cleanup();
  assert.deepEqual(pids.filter(alive), [], "each follower is stopped by its PID");
  assert.deepEqual([...f.storage.keys()].sort(), ["follow/ses_a", "follow/ses_b"]);

  const g = fakeContext({ stored: ["ses_a", "ses_b"] });
  const again = await plugin.setup(g.ctx);
  try {
    await g.until(() => g.synthetic.length === 2);
    assert.deepEqual(g.synthetic.map((s) => s.sessionID).sort(), ["ses_a", "ses_b"]);
  } finally {
    await again();
  }
});

test("a session whose Clax session ended is followed again when its next turn ends", { timeout: HANG_MS }, async () => {
  const h = home("ended");
  const f = fakeContext({ ended: ["ses_old_done"] });
  const cleanup = await plugin.setup(f.ctx);
  try {
    f.toolCall("clax_publish", "ses_done");
    await f.until(() => f.storage.get("follow/ses_done") === false);
    assert.deepEqual(f.removed, [], "it stays known");
    assert.equal(calls(h).filter((l) => l.startsWith("follow ")).length, 1, "the plugin's load starts no follower for an ended session");

    for (const id of ["ses_done", "ses_old_done"]) {
      const before = calls(h).length;
      await f.idle(id);
      await f.until(() => calls(h).length === before + 2);
      const [stop, follow] = calls(h).slice(before);
      assert.match(stop, new RegExp(`^hook stop \\{"session_id":"${id}","cwd":"/tmp/project",`));
      assert.match(follow, new RegExp(`^follow \\d+ feedback follow --agent opencode --harness-session ${id}$`));
    }
  } finally {
    await cleanup();
  }
});

test("an idle session gets its waiting comments once", { timeout: HANG_MS }, async () => {
  const h = home("idle");
  const f = fakeContext();
  const cleanup = await plugin.setup(f.ctx);
  try {
    await f.idle("ses_other");
    assert.deepEqual(calls(h), [], "a session that never used Clax runs no hook");
    f.toolCall("clax_publish", "ses_a");
    await f.until(() => f.synthetic.length === 1);
    await f.idle("ses_a");
    assert.deepEqual(f.synthetic[1], { sessionID: "ses_a", text: "[clax] 1 comment sent to you: hi", description: "Clax comments" });
    await f.idle("ses_a");
    assert.equal(f.synthetic.length, 2, "the idle after a hand-off takes only comments never handed over");
    const stops = calls(h).filter((l) => l.startsWith("hook stop "));
    assert.deepEqual(
      stops.map((l) => JSON.parse(l.slice("hook stop ".length))),
      [false, true].map((active) => ({ session_id: "ses_a", cwd: "/tmp/project", background: [], stop_hook_active: active })),
    );
  } finally {
    await cleanup();
  }
});

test("without the idle hook the rest still works", { timeout: HANG_MS }, async () => {
  home("noidle");
  const f = fakeContext({ noIdleHook: true });
  const cleanup = await plugin.setup(f.ctx);
  try {
    assert.equal(f.hasIdleHook(), false);
    assert.ok(f.servers.has("clax"));
    f.toolCall("clax_publish", "ses_a");
    await f.until(() => f.synthetic.length === 1);
  } finally {
    await cleanup();
  }
});

test("a deleted or archived session's follower stops and its Clax session ends", { timeout: HANG_MS }, async () => {
  const h = home("deleted");
  const f = fakeContext();
  const cleanup = await plugin.setup(f.ctx);
  try {
    f.toolCall("clax_publish", "ses_a");
    f.toolCall("clax_publish", "ses_b");
    await f.until(() => f.synthetic.length === 2);
    f.emit("session.deleted", "ses_other");
    f.emit("session.deleted", "ses_a");
    f.emit("session.archived", "ses_b");
    await f.until(() => f.removed.includes("follow/ses_a") && f.removed.includes("follow/ses_b"));
    const ends = calls(h).filter((l) => l.startsWith("hook session-end "));
    assert.deepEqual(
      ends.map((l) => JSON.parse(l.slice("hook session-end ".length))),
      [{ session_id: "ses_a" }, { session_id: "ses_b" }],
    );
  } finally {
    await cleanup();
  }
});

test("a session consuming a queue is woken by each claim's notice in its claims file", { timeout: HANG_MS }, async () => {
  home("consume");
  const queue = "01K6AB3Q9X7N2M4P5R6S8T0V1Q";
  const { claimsFile } = await import(pathToFileURL(join(stage, "server.ts")).href);
  // The Clax tool server makes the file when it starts the process, and
  // names it in the result's wake.
  const file = join(scratch, "claims.txt");
  writeFileSync(file, "");
  const result = { output: { running: true, wake: { via: "plugin", file } } };
  assert.equal(claimsFile(result), file);
  assert.equal(claimsFile({ output: JSON.stringify(result.output) }), file);
  assert.equal(claimsFile({ output: { wake: { via: null } } }), undefined);
  assert.equal(claimsFile(undefined), undefined);
  const f = fakeContext();
  const cleanup = await plugin.setup(f.ctx);
  const claimed = () => f.synthetic.filter((s) => s.description === "Clax queue");
  try {
    f.toolCall("clax_queue_consume", "ses_c", { queue: "not a queue" }, result);
    f.toolCall("clax_queue_consume", "ses_c", { queue }, result);
    const notice = `[clax] Consumer "ci" claimed report 01K6AB3Q9X7N2M4P5R6S8T0VAA in queue ${queue}: "Total" (http://x/a). Its files are in /tmp/r: give a worker /tmp/r/instructions.md, which says how to work it and to end by writing outcome.json there. Call queue_consume with queue "${queue}" for every report held.`;
    appendFileSync(file, `${notice}\n`);
    await f.until(() => claimed().length === 1);
    assert.deepEqual(claimed()[0], { sessionID: "ses_c", text: notice, description: "Clax queue", delivery: "queue" });
    f.toolCall("clax_queue_consume", "ses_c", { queue, stop: true });
  } finally {
    await cleanup();
    rmSync(file, { force: true });
  }
});
