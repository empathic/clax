/**
 * The overlay's actions as WebMCP tools (`navigator.modelContext`), so an
 * agent in the reporter's browser does what the buttons do without
 * clicking or injecting script: file a report, list "Your reports", add a
 * note, and give the verdict on a fix ("It's fixed" / "Still broken").
 *
 * Each tool calls the same `ReporterLifecycle` command the button calls,
 * through the reporter's own signed client: same effect, same
 * authorization. The tools exist only while the overlay is mounted, that
 * is, while the reporter is signed in on this page; unmounting removes them.
 * A browser without `navigator.modelContext` gets none and nothing else
 * changes.
 */
import type { NewReport, Reopening, Verification } from "../../sdk/src/reporter";
import type { Report, ReportContext, ReportPage } from "../../sdk/src/types";

/** The tool names, one per overlay action an agent may take. The control
 * coverage test (`webmcp.test.ts`) checks every interactive control in
 * the overlay's templates names one of these, or says why it has none. */
export const TOOL_NAMES = ["clax_my_reports", "clax_report", "clax_file_report", "clax_add_note", "clax_verdict"] as const;
export type ToolName = (typeof TOOL_NAMES)[number];

/** The commands the tools call: the overlay's `ReporterLifecycle` and client. */
export interface ReporterCommands {
  file(r: NewReport): Promise<Report>;
  reply(id: string, body: string): Promise<Report>;
  verify(id: string, v?: Verification): Promise<Report>;
  reopen(id: string, r: Reopening): Promise<Report>;
  myReports(cursor?: string): Promise<ReportPage>;
  report?(id: string): Promise<Report>;
}

/** What the page gives the tools: where a new report is filed from, and the
 * browser context the buttons attach to a verdict. */
export interface PageFacts {
  page(): { url: string; title: string };
  externalId?: string;
  context(): Promise<ReportContext | undefined>;
}

interface ToolResult {
  content: { type: "text"; text: string }[];
  isError?: boolean;
}

export interface WebMcpTool {
  name: ToolName;
  description: string;
  inputSchema: Record<string, unknown>;
  annotations?: { readOnlyHint?: boolean };
  execute(input: Record<string, unknown>): Promise<ToolResult>;
}

/** The part of `navigator.modelContext` used here: `registerTool`, whose
 * answer may carry `unregister`, else `unregisterTool(name)`. */
export interface ModelContextLike {
  registerTool(tool: WebMcpTool): { unregister?(): void } | void;
  unregisterTool?(name: string): void;
}

const ok = (v: unknown): ToolResult => ({ content: [{ type: "text", text: JSON.stringify(v) }] });
const fail = (msg: string): ToolResult => ({ content: [{ type: "text", text: msg }], isError: true });

/** A report as a tool answers it: what an agent needs to act, not the wire record. */
function brief(r: Report): Record<string, unknown> {
  const fix = r.fixes?.at(-1);
  return {
    id: r.id,
    state: r.state,
    page: r.artifact.url,
    body: r.comments[0]?.body ?? "",
    ...(fix ? { fix: { summary: fix.summary, ...(fix.url ? { url: fix.url } : {}), outcome: fix.outcome } } : {}),
  };
}

function str(input: Record<string, unknown>, key: string): string | undefined {
  const v = input[key];
  return typeof v === "string" && v.trim() !== "" ? v : undefined;
}

/** Runs `f`, answering its error as the tool's error rather than throwing. */
async function guarded(f: () => Promise<ToolResult>): Promise<ToolResult> {
  try {
    return await f();
  } catch (e) {
    return fail(e instanceof Error ? e.message : String(e));
  }
}

/** The overlay's tools over `cmd`, for `facts`'s page. */
export function reporterTools(cmd: ReporterCommands, facts: PageFacts): WebMcpTool[] {
  return [
    {
      name: "clax_my_reports",
      description: "List the reports you filed from this site (\"Your reports\"), newest first, with each one's state and the latest proposed fix.",
      inputSchema: { type: "object", properties: { cursor: { type: "string", description: "The next_cursor of a previous page." } } },
      annotations: { readOnlyHint: true },
      execute: input => guarded(async () => {
        const p = await cmd.myReports(str(input, "cursor"));
        return ok({ reports: p.reports.map(brief), next_cursor: p.next });
      }),
    },
    {
      name: "clax_report",
      description: "Read one of your reports by id: its state, body and the fix waiting for your verdict.",
      inputSchema: { type: "object", properties: { report: { type: "string" } }, required: ["report"] },
      annotations: { readOnlyHint: true },
      execute: input => guarded(async () => {
        const id = str(input, "report");
        if (!id) return fail("report is required");
        if (!cmd.report) return fail("this client cannot read a single report");
        return ok(brief(await cmd.report(id)));
      }),
    },
    {
      name: "clax_file_report",
      description: "File a feedback report about this page, as the Feedback button does (without a screenshot).",
      inputSchema: { type: "object", properties: { body: { type: "string", description: "What is wrong, in the reporter's words." } }, required: ["body"] },
      execute: input => guarded(async () => {
        const body = str(input, "body");
        if (!body) return fail("body is required");
        const { url, title } = facts.page();
        const context = await facts.context();
        const r = await cmd.file({ url, title, anchor: null, body, ...(facts.externalId ? { externalId: facts.externalId } : {}), ...(context ? { context } : {}) });
        return ok(brief(r));
      }),
    },
    {
      name: "clax_add_note",
      description: "Add a note to one of your reports, as \"Add a note…\" does. A note never changes the report's state.",
      inputSchema: { type: "object", properties: { report: { type: "string" }, body: { type: "string" } }, required: ["report", "body"] },
      execute: input => guarded(async () => {
        const id = str(input, "report");
        const body = str(input, "body");
        if (!id || !body) return fail("report and body are required");
        return ok(brief(await cmd.reply(id, body)));
      }),
    },
    {
      name: "clax_verdict",
      description: "Give your verdict on the fix proposed for one of your reports: \"fixed\" (It's fixed) closes it as verified; \"broken\" (Still broken) reopens it with your note, which is then required.",
      inputSchema: {
        type: "object",
        properties: {
          report: { type: "string" },
          verdict: { type: "string", enum: ["fixed", "broken"] },
          note: { type: "string", description: "Your words; required for \"broken\"." },
        },
        required: ["report", "verdict"],
      },
      execute: input => guarded(async () => {
        const id = str(input, "report");
        const verdict = input.verdict;
        const note = str(input, "note");
        if (!id) return fail("report is required");
        const context = await facts.context();
        if (verdict === "fixed") return ok(brief(await cmd.verify(id, { ...(note ? { note } : {}), ...(context ? { context } : {}) })));
        if (verdict === "broken") {
          if (!note) return fail("a note saying what is still broken is required for \"broken\"");
          return ok(brief(await cmd.reopen(id, { body: note, ...(context ? { context } : {}) })));
        }
        return fail("verdict must be \"fixed\" or \"broken\"");
      }),
    },
  ];
}

/** Registers `tools` on `mc` (none when absent); the answer removes them. */
export function registerTools(mc: ModelContextLike | undefined, tools: WebMcpTool[]): () => void {
  if (!mc || typeof mc.registerTool !== "function") return () => {};
  const undo: (() => void)[] = [];
  for (const t of tools) {
    try {
      const h = mc.registerTool(t);
      undo.push(h && typeof h.unregister === "function" ? () => h.unregister!() : () => mc.unregisterTool?.(t.name));
    } catch {
      // A name another overlay on the page already holds: that one answers.
    }
  }
  return () => { for (const u of undo.reverse()) { try { u(); } catch { /* already gone */ } } };
}
