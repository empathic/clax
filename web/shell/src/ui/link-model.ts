// How the Publish popover words a link's state (linked threads).
import type { Link, LinkState } from "./publish-api";

/** Unified sync state for `link` given local version `latest`. */
export function linkStateOf(link: Link, latest: number): LinkState {
  const va = Math.max(link.versions_ahead ?? link.behind ?? 0, Math.max(0, latest - link.pushed_n));
  const vb = link.versions_behind ?? 0;
  const ta = link.threads_ahead ?? ((link.pending ?? 0) + (link.failed ?? 0) > 0 ? 1 : 0);
  const tb = link.threads_behind ?? (link.read_error ? 1 : 0);
  if (va === 0 && vb === 0 && ta === 0 && tb === 0 && link.state) {
    return link.state;
  }
  const ahead = va > 0 || ta > 0;
  const behind = vb > 0 || tb > 0;
  if (ahead && behind) return "diverged";
  if (ahead) return "ahead";
  if (behind) return "behind";
  return "in_sync";
}

/** Human-readable label for a unified link state. */
export function linkStateLabel(state: LinkState): string {
  switch (state) {
    case "in_sync": return "In sync";
    case "ahead": return "Ahead";
    case "behind": return "Behind";
    case "diverged": return "Diverged";
  }
}

/** Top-bar button label for a linked artifact (always prefixed with "Linked"). */
export function linkButtonLabel(state: LinkState): string {
  return `Linked · ${linkStateLabel(state)}`;
}

/** Concise version and thread breakdown for a linked artifact popover. */
export function linkCountsText(link: Link, latest: number): string {
  const va = Math.max(link.versions_ahead ?? link.behind ?? 0, Math.max(0, latest - link.pushed_n));
  const vb = link.versions_behind ?? 0;
  const ta = link.threads_ahead ?? 0;
  const tb = link.threads_behind ?? 0;
  const versions = va > 0 && vb > 0
    ? `Versions: ${va} ahead, ${vb} behind`
    : va > 0
      ? `Versions: ${va} ahead`
      : vb > 0
        ? `Versions: ${vb} behind`
        : `Versions: in sync (v${link.pushed_n})`;
  const threads = ta > 0 && tb > 0
    ? `Threads: ${ta} ahead, ${tb} behind`
    : ta > 0
      ? `Threads: ${ta} ahead`
      : tb > 0
        ? `Threads: ${tb} behind`
        : "Threads: in sync";
  return `${versions} · ${threads}`;
}

/** When a remote became unreachable: the time today, else the date and time. */
export function sinceLabel(at: string, now: Date = new Date()): string {
  const d = new Date(at);
  if (Number.isNaN(d.getTime())) return at;
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === now.toDateString() ? time : `${d.toLocaleDateString([], { month: "short", day: "numeric" })}, ${time}`;
}

/** What a link row's "Not sent" line counts: its comments and questions
 * not sent, as "1 comment", "2 questions" or "1 comment and 1 question". */
export function notSentLabel(comments: number, questions: number): string {
  const n = (k: number, one: string) => `${k} ${one}${k === 1 ? "" : "s"}`;
  const parts = [comments > 0 ? n(comments, "comment") : "", questions > 0 ? n(questions, "question") : ""].filter(Boolean);
  return parts.join(" and ");
}
