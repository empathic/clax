// A stand-in for the subset of Pi's ExtensionAPI the extension uses (`on`,
// `registerTool`, `registerCommand`, `sendUserMessage`), capturing what it
// registers and sends so tests can fire events, call tools, and run commands
// the way Pi does.
import type { ExtensionAPI, ExtensionCommandContext, ExtensionContext, ToolDefinition } from "@mariozechner/pi-coding-agent";

type Handler = (event: unknown, ctx: ExtensionContext) => unknown;
type Command = { description?: string; handler: (args: string, ctx: ExtensionCommandContext) => Promise<void> };

/** A tool result as Pi's agent loop reports it to the model. */
export interface ToolOutcome {
  content: { type: string; text?: string }[];
  isError: boolean;
}

export interface FakeContext {
  ctx: ExtensionCommandContext;
  /** Messages passed to `ctx.ui.notify`. */
  notes: { message: string; type?: string }[];
  /** Whether the agent is in a turn: `ctx.isIdle()` answers its opposite. */
  busy: { is: boolean };
}

/** A context for a session with ID `sessionId` working in `cwd`, whose
 * session file is `sessionFile` (none when not given). */
export function fakeContext(cwd: string, sessionId: string, sessionFile?: string): FakeContext {
  const notes: { message: string; type?: string }[] = [];
  const busy = { is: false };
  const ctx = {
    cwd,
    hasUI: false,
    isIdle: () => !busy.is,
    sessionManager: { getSessionId: () => sessionId, getSessionFile: () => sessionFile },
    ui: { notify: (message: string, type?: string) => { notes.push({ message, type }); } },
  } as unknown as ExtensionCommandContext;
  return { ctx, notes, busy };
}

export class FakePi {
  readonly handlers = new Map<string, Handler[]>();
  readonly tools = new Map<string, ToolDefinition>();
  readonly commands = new Map<string, Command>();
  /** Messages passed to `pi.sendUserMessage`. */
  readonly sent: { content: unknown; options: unknown }[] = [];
  /** Handlers on `pi.events`, by channel. */
  readonly bus = new Map<string, ((data: unknown) => void)[]>();

  get api(): ExtensionAPI {
    const api = {
      on: (event: string, handler: Handler) => {
        this.handlers.set(event, [...(this.handlers.get(event) ?? []), handler]);
      },
      registerTool: (tool: ToolDefinition) => { this.tools.set(tool.name, tool); },
      registerCommand: (name: string, options: Command) => { this.commands.set(name, options); },
      sendUserMessage: (content: unknown, options?: unknown) => { this.sent.push({ content, options }); },
      events: {
        on: (channel: string, handler: (data: unknown) => void) => {
          this.bus.set(channel, [...(this.bus.get(channel) ?? []), handler]);
          return () => undefined;
        },
        emit: (channel: string, data: unknown) => { for (const h of this.bus.get(channel) ?? []) h(data); },
      },
    };
    return api as unknown as ExtensionAPI;
  }

  /** Runs every handler for `event`, in registration order, awaiting each. */
  async emit(event: string, payload: unknown, ctx: ExtensionContext): Promise<void> {
    for (const h of this.handlers.get(event) ?? []) await h(payload, ctx);
  }

  /** Calls tool `name` as Pi's agent loop does, with Pi's tool-call ID
   * `toolCallId` and `signal` as the call's abort signal: a thrown error
   * becomes a text result holding its message, flagged `isError`. */
  async callTool(name: string, params: unknown, ctx: ExtensionContext, toolCallId = "call-1", signal?: AbortSignal): Promise<ToolOutcome> {
    const tool = this.tools.get(name);
    if (!tool) throw new Error(`no tool ${name}`);
    try {
      const r = await tool.execute(toolCallId, params as never, signal, undefined, ctx);
      return { content: r.content as ToolOutcome["content"], isError: false };
    } catch (e) {
      return { content: [{ type: "text", text: e instanceof Error ? e.message : String(e) }], isError: true };
    }
  }

  /** Calls tool `name`, then runs the `tool_result` handlers over its result
   * in registration order, each seeing the content the previous one returned,
   * as Pi's agent loop does. */
  async callToolAsPi(name: string, params: unknown, ctx: ExtensionContext): Promise<ToolOutcome> {
    const out = await this.callTool(name, params, ctx);
    let content = out.content;
    for (const h of this.handlers.get("tool_result") ?? []) {
      const patch = (await h({ type: "tool_result", toolName: name, toolCallId: "call-1", input: params, content, isError: out.isError, details: undefined }, ctx)) as { content?: ToolOutcome["content"] } | undefined;
      if (patch?.content) content = patch.content;
    }
    return { content, isError: out.isError };
  }

  async runCommand(name: string, args: string, ctx: ExtensionCommandContext): Promise<void> {
    const cmd = this.commands.get(name);
    if (!cmd) throw new Error(`no command ${name}`);
    await cmd.handler(args, ctx);
  }
}

/** The JSON object in a tool result's single text block. */
export function json(outcome: ToolOutcome): Record<string, any> {
  const text = outcome.content[0]?.text;
  if (outcome.content.length !== 1 || typeof text !== "string") throw new Error("expected one text block");
  return JSON.parse(text);
}
