// The Clax plugin for opencode (the V2 plugin API, `@opencode/plugin`): the
// Clax MCP server and skills, a follower per opencode session that wakes it
// when a comment is sent to it (and one per queue it consumes, when a report
// is claimed), and the hooks that hand comments over when a session goes
// idle and end its Clax session when it is deleted.
//
// opencode loads this file as the server part of the plugin directory
// (`server.ts` at its root). At run time it imports nothing but Node's
// built-in modules, so the directory needs no install.
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import type { Plugin, Skill } from "@opencode/plugin";

const ROOT = dirname(fileURLToPath(import.meta.url));
const WRAPPER = join(ROOT, "scripts", "ensure-clax.sh");
const SKILLS = join(ROOT, "skills");
const AGENT = ["--agent", "opencode"];
/** Where a session that used Clax is kept, `follow/<session ID>`: true
 * while it has a follower to start with the plugin, false once its Clax
 * session has ended. */
const FOLLOWED = "follow/";

/** The skill's frontmatter `description`, and its text after the frontmatter. */
export function parseSkill(text: string): { description?: string; content: string } {
  const m = /^---\n([\s\S]*?)\n---\n/.exec(text);
  if (!m) return { content: text };
  const description = /^description:\s*(.*)$/m.exec(m[1])?.[1]?.trim();
  return { description, content: text.slice(m[0].length) };
}

/** Every skill the plugin ships, `skills/<name>/SKILL.md`: its name and
 * path, sorted by name. */
function shippedSkills(): { name: string; path: string }[] {
  return readdirSync(SKILLS, { withFileTypes: true })
    .filter((e) => e.isDirectory() && existsSync(join(SKILLS, e.name, "SKILL.md")))
    .map((e) => ({ name: e.name, path: join(SKILLS, e.name, "SKILL.md") }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** Runs the wrapper with `args`, writing `input` to its stdin; its stdout. */
function run(args: string[], input: string): Promise<string> {
  return new Promise((resolve) => {
    const child = spawn(WRAPPER, args, { stdio: ["pipe", "pipe", "ignore"] });
    let out = "";
    child.stdout.on("data", (chunk) => (out += chunk));
    child.on("error", () => resolve(""));
    child.on("close", () => resolve(out));
    child.stdin.on("error", () => {});
    child.stdin.end(input);
  });
}

/** The file the Clax tool server writes one notice to per report claimed,
 * as a `clax_queue_consume` result names it (`wake.file`); undefined when
 * the result names none (nothing wakes the session, or the call failed). */
export function claimsFile(result: unknown): string | undefined {
  let out = (result as { output?: unknown } | undefined)?.output;
  if (typeof out === "string") {
    try {
      out = JSON.parse(out);
    } catch {
      return undefined;
    }
  }
  const file = (out as { wake?: { file?: unknown } } | undefined)?.wake?.file;
  return typeof file === "string" && file !== "" ? file : undefined;
}

/** A queue's ID, as `clax_queue_consume` takes it. */
const QUEUE_ID = /^[0-9A-HJKMNP-TV-Z]{26}$/;

/** `clax hook --agent opencode <event>` with `input` as its JSON stdin. */
function hook(event: string, input: Record<string, unknown>): Promise<string> {
  return run(["exec", "hook", ...AGENT, event], JSON.stringify(input));
}

async function setup(ctx: Plugin.Context) {
  const skills = shippedSkills().map((s) => ({ ...s, ...parseSkill(readFileSync(s.path, "utf8")) }));
  await ctx.mcp.transform((editor) => {
    editor.set("clax", {
      type: "local",
      command: [WRAPPER, "exec", "mcp", ...AGENT],
      environment: { PLUGIN_ROOT: ROOT },
      // Direct calls: a Code Mode program could drop the comments Clax
      // appends to a tool's result, which then count as delivered.
      codemode: false,
    });
  });
  await ctx.skill.transform((editor) => {
    // opencode brands these strings in its types only.
    for (const skill of skills) {
      editor.add({
        id: skill.name as Skill.ID,
        name: skill.name as Skill.Name,
        description: skill.description,
        path: skill.path as Skill.Info["path"],
        content: skill.content,
      });
    }
  });

  // The sessions that used Clax, and the follower of each.
  const known = new Set<string>();
  const followers = new Map<string, ChildProcess>();
  // A follower of each claims file, by `<session ID> <queue ID>`.
  const claims = new Map<string, ChildProcess>();
  // Sessions whose idle hook admitted Clax's comments, so the next idle
  // takes only comments never handed over.
  const continued = new Set<string>();
  let closing = false;

  const forget = (sessionID: string) => ctx.storage.remove(FOLLOWED + sessionID).catch(() => {});

  // Each line `child` prints wakes session `sessionID` as a queued message.
  const wakeWith = (child: ChildProcess, sessionID: string, description: string) => {
    createInterface({ input: child.stdout! }).on("line", (line) => {
      if (!line.trim()) return;
      void ctx.session.synthetic({ sessionID, text: line, description, delivery: "queue" }).catch(() => {});
    });
    child.on("error", () => {});
  };

  // One `clax feedback follow` per session; each line it prints is a
  // comment notice, which wakes the session. It exits 0 once the session's
  // Clax session has ended; the session's next turn end starts another.
  const follow = (sessionID: string) => {
    if (closing || followers.has(sessionID)) return;
    known.add(sessionID);
    const child = spawn(WRAPPER, ["exec", "feedback", "follow", ...AGENT, "--harness-session", sessionID], {
      stdio: ["ignore", "pipe", "ignore"],
    });
    followers.set(sessionID, child);
    void ctx.storage.set(FOLLOWED + sessionID, true).catch(() => {});
    wakeWith(child, sessionID, "Clax comment");
    child.on("exit", (code) => {
      if (followers.get(sessionID) === child) followers.delete(sessionID);
      if (code === 0 && !closing) void ctx.storage.set(FOLLOWED + sessionID, false).catch(() => {});
    });
  };

  // One `tail` per queue a session consumes with clax_queue_consume (whose
  // process the Clax tool server runs): each line is a claim's notice. The
  // tool server empties the file when it starts the process, so the lines
  // from its first are this run's.
  const followClaims = (sessionID: string, queue: string, file: string) => {
    const key = `${sessionID} ${queue}`;
    if (closing || claims.has(key)) return;
    const child = spawn("tail", ["-n", "+1", "-F", file], { stdio: ["ignore", "pipe", "ignore"] });
    claims.set(key, child);
    wakeWith(child, sessionID, "Clax queue");
    child.on("exit", () => {
      if (claims.get(key) === child) claims.delete(key);
    });
  };

  const stopClaims = (sessionID: string, queue?: string) => {
    for (const [key, child] of claims) {
      if (key === `${sessionID} ${queue}` || (queue === undefined && key.startsWith(`${sessionID} `))) {
        child.kill();
        claims.delete(key);
      }
    }
  };

  const stopFollowing = (sessionID: string) => {
    followers.get(sessionID)?.kill();
    followers.delete(sessionID);
    stopClaims(sessionID);
  };

  await ctx.tool.hook("execute.after", (event) => {
    if (!event.tool.startsWith("clax_")) return;
    follow(event.sessionID);
    const input = event.input as { queue?: unknown; stop?: unknown } | undefined;
    if (event.tool !== "clax_queue_consume" || typeof input?.queue !== "string" || !QUEUE_ID.test(input.queue)) return;
    if (input.stop === true) return stopClaims(event.sessionID, input.queue);
    const file = claimsFile((event as { result?: unknown }).result);
    if (file !== undefined) followClaims(event.sessionID, input.queue, file);
  });

  // An experimental hook: without it, comments still arrive on tool results
  // and through the follower.
  try {
    await ctx.session.hook("experimental.idle", async (event) => {
      const sessionID = event.sessionID;
      const active = continued.delete(sessionID);
      if (!known.has(sessionID)) return;
      try {
        const out = await hook("stop", {
          session_id: sessionID,
          cwd: ctx.location.directory,
          background: event.background,
          stop_hook_active: active,
        });
        // `stop` joins the session: one whose Clax session had ended has
        // one to follow again.
        follow(sessionID);
        const said = out.trim() ? JSON.parse(out) : undefined;
        if (said?.decision !== "block" || typeof said.reason !== "string") return;
        await ctx.session.synthetic({ sessionID, text: said.reason, description: "Clax comments" });
        continued.add(sessionID);
      } catch {
        // Comments not handed over stay pending for the next delivery.
      }
    });
  } catch {
    // This opencode has no idle hook.
  }

  const events = new AbortController();
  void (async () => {
    try {
      for await (const event of ctx.event.subscribe({
        types: ["session.deleted", "session.archived"],
        signal: events.signal,
      })) {
        const sessionID = event.data.sessionID;
        if (!known.delete(sessionID)) continue;
        stopFollowing(sessionID);
        continued.delete(sessionID);
        await hook("session-end", { session_id: sessionID });
        await forget(sessionID);
      }
    } catch {
      // The stream ends with the plugin.
    }
  })();

  let after: string | undefined;
  do {
    const page = await ctx.storage.scan({ prefix: FOLLOWED, after, limit: 100 }).catch(() => undefined);
    for (const { key, value } of page?.entries ?? []) {
      const sessionID = key.slice(FOLLOWED.length);
      known.add(sessionID);
      if (value !== false) follow(sessionID);
    }
    after = page?.next;
  } while (after);

  return async () => {
    closing = true;
    events.abort();
    const children = [...followers.values(), ...claims.values()];
    const exits = children.map(
      (child) => new Promise<void>((resolve) => (child.exitCode !== null || child.signalCode !== null ? resolve() : child.once("exit", () => resolve()))),
    );
    for (const child of children) child.kill();
    followers.clear();
    claims.clear();
    await Promise.all(exits);
  };
}

export default { id: "clax", setup } satisfies Plugin.Plugin;
