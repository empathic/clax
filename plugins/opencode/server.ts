// The Clax plugin for opencode (the V2 plugin API, `@opencode/plugin`): the
// Clax MCP server and skill, a follower per opencode session that wakes it
// when a comment is sent to it, and the hooks that hand comments over when
// a session goes idle and end its Clax session when it is deleted.
//
// opencode loads this file as the server part of the plugin directory
// (`server.ts` at its root). It imports nothing but Node's built-in modules,
// so the directory needs no install.
import { spawn, type ChildProcess } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const ROOT = dirname(fileURLToPath(import.meta.url));
const WRAPPER = join(ROOT, "scripts", "ensure-clax.sh");
const SKILL = join(ROOT, "skills", "clax", "SKILL.md");
const AGENT = ["--agent", "opencode"];
/** Where a followed session's ID is kept: `follow/<session ID>`. */
const FOLLOWED = "follow/";

// The parts of opencode's plugin context this plugin uses.
type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type Registration = { dispose(): Promise<void> };
interface McpEditor {
  set(name: string, config: Record<string, unknown>): void;
}
interface SkillEditor {
  add(skill: { id: string; name: string; description?: string; path: string; content: string }): void;
}
interface ToolExecuteAfter {
  readonly tool: string;
  readonly sessionID: string;
}
interface SessionIdle {
  readonly sessionID: string;
  readonly background: readonly unknown[];
}
interface SessionEvent {
  readonly type: string;
  readonly data: { readonly sessionID: string };
}
export interface Context {
  readonly mcp: { transform(edit: (editor: McpEditor) => void): Promise<Registration> };
  readonly skill: { transform(edit: (editor: SkillEditor) => void): Promise<Registration> };
  readonly tool: { hook(name: "execute.after", run: (event: ToolExecuteAfter) => Promise<void> | void): Promise<Registration> };
  readonly session: {
    hook(name: "experimental.idle", run: (event: SessionIdle) => Promise<void> | void): Promise<Registration>;
    synthetic(input: { sessionID: string; text: string; description?: string; delivery?: "steer" | "queue" }): Promise<unknown>;
  };
  readonly event: { subscribe(options: { types: string[]; signal: AbortSignal }): AsyncIterable<SessionEvent> };
  readonly storage: {
    set(key: string, value: Json): Promise<void>;
    remove(key: string): Promise<void>;
    scan(options: { prefix: string; after?: string; limit?: number }): Promise<{ entries: readonly { key: string }[]; next?: string }>;
  };
  readonly location: { readonly directory: string };
}

/** The skill's frontmatter `description`, and its text after the frontmatter. */
export function parseSkill(text: string): { description?: string; content: string } {
  const m = /^---\n([\s\S]*?)\n---\n/.exec(text);
  if (!m) return { content: text };
  const description = /^description:\s*(.*)$/m.exec(m[1])?.[1]?.trim();
  return { description, content: text.slice(m[0].length) };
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

/** `clax hook --agent opencode <event>` with `input` as its JSON stdin. */
function hook(event: string, input: Record<string, unknown>): Promise<string> {
  return run(["exec", "hook", ...AGENT, event], JSON.stringify(input));
}

async function setup(ctx: Context) {
  const skill = parseSkill(readFileSync(SKILL, "utf8"));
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
    editor.add({ id: "clax", name: "clax", description: skill.description, path: SKILL, content: skill.content });
  });

  // The sessions that used Clax, and the follower of each.
  const known = new Set<string>();
  const followers = new Map<string, ChildProcess>();
  // Sessions whose idle hook admitted Clax's comments, so the next idle
  // takes only comments never handed over.
  const continued = new Set<string>();
  let closing = false;

  const forget = (sessionID: string) => ctx.storage.remove(FOLLOWED + sessionID).catch(() => {});

  // One `clax feedback follow` per session; each line it prints is a
  // comment notice, which wakes the session. It exits 0 once the session's
  // Clax session has ended; the session is then forgotten.
  const follow = (sessionID: string) => {
    if (closing || followers.has(sessionID)) return;
    known.add(sessionID);
    const child = spawn(WRAPPER, ["exec", "feedback", "follow", ...AGENT, "--harness-session", sessionID], {
      stdio: ["ignore", "pipe", "ignore"],
    });
    followers.set(sessionID, child);
    void ctx.storage.set(FOLLOWED + sessionID, true).catch(() => {});
    createInterface({ input: child.stdout! }).on("line", (line) => {
      if (!line.trim()) return;
      void ctx.session
        .synthetic({ sessionID, text: line, description: "Clax comment", delivery: "queue" })
        .catch(() => {});
    });
    child.on("error", () => {});
    child.on("exit", (code) => {
      if (followers.get(sessionID) === child) followers.delete(sessionID);
      if (code === 0 && !closing) void forget(sessionID);
    });
  };

  const stopFollowing = (sessionID: string) => {
    followers.get(sessionID)?.kill();
    followers.delete(sessionID);
  };

  await ctx.tool.hook("execute.after", (event) => {
    if (event.tool.startsWith("clax_")) follow(event.sessionID);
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
    for (const { key } of page?.entries ?? []) follow(key.slice(FOLLOWED.length));
    after = page?.next;
  } while (after);

  return async () => {
    closing = true;
    events.abort();
    const exits = [...followers.values()].map(
      (child) => new Promise<void>((resolve) => (child.exitCode !== null || child.signalCode !== null ? resolve() : child.once("exit", () => resolve()))),
    );
    for (const child of followers.values()) child.kill();
    followers.clear();
    await Promise.all(exits);
  };
}

export default { id: "clax", setup };
