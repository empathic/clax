// What the run's steps say of a call a pack's library answered
// (docs/contract.md, the step view's `library`): a summary line, each inner
// call on a line of its own at its depth (a dependency's below the call
// that made it), the library's console lines and the compute charged. Every
// op and target is the library's or the store's text: shown as text.
import type { CallLibrary, InnerCall } from "./api";

/** One inner call, flattened: its depth (0 for the library the script called), op, what it named and how it went. */
export type InnerLine = { depth: number; op: string; ok: boolean; named: string | null; error: string | null };

export type LibraryLines = {
  /** "3 inner calls, 2 log lines". */
  summary: string;
  lines: InnerLine[];
  logs: string[];
  /** "4 ms CPU · 0.0049 CPU·GB-s charged (library.compute.board)", or null when nothing was charged or it is not shown. */
  compute: string | null;
};

const KINDS = ["set", "update", "delete", "other"] as const;
const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

/** What a batch's writes were, by kind: "2 writes: 1 set, 1 update". */
function writesText(w: NonNullable<InnerCall["writes"]>): string {
  const parts = KINDS.filter(k => (w[k] ?? 0) > 0).map(k => `${w[k]} ${k}`);
  const total = KINDS.reduce((n, k) => n + (w[k] ?? 0), 0);
  return parts.length ? `${plural(total, "write")}: ${parts.join(", ")}` : "no writes";
}

/** The lines the run's steps show for `lib`. */
export function libraryLines(lib: CallLibrary): LibraryLines {
  const lines: InnerLine[] = [];
  const walk = (calls: InnerCall[], depth: number) => {
    for (const c of calls) {
      const named = c.target ?? (c.writes ? writesText(c.writes) : null);
      lines.push({ depth, op: c.op, ok: c.ok, named, error: c.ok ? null : (c.error ?? null) });
      if (c.calls?.length) walk(c.calls, depth + 1);
    }
  };
  walk(lib.calls ?? [], 0);
  const logs = lib.logs ?? [];
  const said = [lines.length || !logs.length ? plural(lines.length, "inner call") : null, logs.length ? plural(logs.length, "log line") : null];
  const c = lib.compute;
  const gbs = c ? Number((c.mib_ms / 1_024_000).toPrecision(2)) : 0;
  return {
    summary: said.filter(Boolean).join(", "),
    lines,
    logs,
    compute: c ? `${c.cpu_ms} ms CPU · ${gbs} CPU·GB-s charged (${c.line})` : null,
  };
}
