import type { Anchor } from "../../bridge/src/protocol";
import { getToken } from "./api";
import { readJson } from "./trouble";

export type Tier = "piggyback" | "stop_hook" | "prompt_hook" | "wait" | "queue" | "inject";
/** `withheld`: held until `approver` (a display name) approves an author
 * of the thread; `declined`: `approver` declined one (spec 2026-10-08
 * §10). Only the people concerned read these, with `mine` for the approver
 * themself; agents read `withheld` without a name; everyone else, the plain
 * state. */
export type FeedbackState = { thread_id: string; state: "sent" | "withheld" | "declined" | "no_access" | "delivered" | "acknowledged" | "agent_ended"; tier: Tier | null; since: string; resends: number; exhausted: boolean; approver?: string; mine?: boolean; no_access?: boolean };
/** `via_page`: the page wrote it through the `comments` capability, as the viewer. */
/** A comment's twin on a remote (linked threads): where it started, and
 * for one from the remote, its author there; `state` while its up-send waits. */
export type CommentLink = { origin: "remote" | "local"; remote: string; author_kind: string | null; author_name: string | null; state: "pending" | "failed" | null };
/** Sanitized git & Toolpath turn metadata attached to an agent comment or
 * thread resolution when external context is visible on the artifact. */
export type TurnMeta = {
  repo?: string;
  branch?: string;
  commit?: string;
  commit_url?: string;
  repo_url?: string;
  dirty?: boolean;
  has_trace?: boolean;
};
/** One bounded Toolpath step returned by `GET /api/artifacts/{aid}/threads/{tid}/toolpath`. */
export type SnippetStep = {
  id: string;
  kind: string;
  timestamp: string;
  actor: { kind: "agent" | "human" | "bot" | "system"; label: string; harness?: string };
  summary: string;
  turn?: TurnMeta;
  refs?: { rel: string; href: string; url?: string }[];
};
/** Bounded Toolpath turn snippet payload. */
export type TurnSnippet = {
  thread_id: string;
  comment_id?: string;
  steps: SnippetStep[];
  truncated: boolean;
  total: number;
};
export type Comment = { id: string; thread_id: string; author_kind: "viewer" | "agent"; author_name: string; author_public_id?: string | null; via_harness: string | null; via_page?: boolean; body: string; created_at: string;
  /** An agent's reply from a named session: the agent, and its person's public ID (null: the owner's agent) and display name as stored (spec 2026-10-08 §11). */
  agent?: CommentAgent | null; linked?: CommentLink; turn?: TurnMeta };
export type CommentAgent = { name: string; person: string | null; person_name: string };
/** A thread's twin on a remote (linked threads, spec 2026-10-15). */
export type ThreadLink = {
  remote_id: string; remote: string; remote_origin: string; url: string; origin: "remote" | "local";
  remote_version: number | null; twin: boolean; unlinked: boolean;
  state: "pending" | "held" | "failed" | null; error: string | null;
};
export type Thread = {
  id: string; artifact_id: string; version_n: number; anchor: Anchor; status: "open" | "resolved"; sent_to_agent: boolean;
  has_clip: boolean; clip_url: string | null; created_at: string; resolved_at: string | null; resolved_by: string | null;
  /** The display name of the viewer who resolved it, when they have one. */
  resolved_by_name?: string | null;
  /** Sanitized turn metadata for an agent's resolution when external context is visible. */
  resolved_turn?: TurnMeta | null;
  comments: Comment[]; feedback_state: FeedbackState | null;
  /** The agent that owns the thread (spec 2026-10-08 §12): its name, its
   * person's public ID (null for the owner's agents) and name. */
  owner?: { handle?: string; name: string | null; person: string | null; person_name?: string; live: boolean };
  /** The versions that addressed this thread, oldest first. */
  addressed_in?: number[];
  /** Each time the thread was sent with others as one batch, oldest first:
   * the batch's size (this thread included), its note, and its sender's name. */
  sends?: { batch_id: string; size: number; note: string | null; sent_by: string; sent_at: string }[];
  /** On a live page: an agent said the page shows its fix; the page's next snapshot will be listed as addressing the thread. */
  addressed_pending?: { harness: string; at: string } | null;
  /** On a live page: the path the thread was made at, and the URL to open for it (origin, that path and its route). */
  page_path?: string;
  page_url?: string;
  /** Its twin on a remote, when the artifact is linked to one. */
  linked?: ThreadLink;
};
/** The daemon's view of this viewer; `public_id` names it in `resolved_by`, the cookie never leaves the daemon. */
export type Viewer = { public_id: string; display_name: string | null; created_at: string;
  /** The owner's browser; a connected person's (`person`). */
  owner?: boolean; person?: boolean };

const ok = readJson;
/** The latest name save, settled either way. A hosted daemon's visitor has
 * no guest session until it answers and is refused a write meanwhile (401
 * `guest_name_required`). */
let naming: Promise<unknown> | null = null;
/** A write, sent once the latest name save has answered, so one that needs
 * a guest session goes with the session that save makes. With no save, at
 * once. */
const write = (url: string, init: RequestInit): Promise<Response> => naming ? naming.then(() => fetch(url, init)) : fetch(url, init);
/** A JSON `POST`; `viaPage` marks one the page made through a capability (`x-clax-via: page`). */
const post = (url: string, body?: unknown, viaPage = false) =>
  write(url, { method: "POST", headers: { "content-type": "application/json", ...viaPage && { "x-clax-via": "page" } }, body: body === undefined ? undefined : JSON.stringify(body) });

/** One thread of the artifact, with all its comments. */
export async function fetchThread(aid: string, tid: string): Promise<Thread> {
  return (await ok<{ thread: Thread }>(await fetch(`/api/artifacts/${aid}/threads/${tid}`))).thread;
}
/** Every thread of the artifact, resolved ones included, oldest first. */
export async function listThreads(aid: string): Promise<Thread[]> {
  const out: Thread[] = [];
  let cursor: string | null = null;
  do {
    const q = new URLSearchParams({ include_resolved: "true", limit: "200" });
    if (cursor) q.set("cursor", cursor);
    const page: { threads: Thread[]; next_cursor: string | null } = await ok(await fetch(`/api/artifacts/${aid}/threads?${q}`));
    out.push(...page.threads);
    cursor = page.next_cursor;
  } while (cursor);
  return out;
}

/** Starts a thread; `viaPage` marks a first comment the page wrote through the `comments` capability. */
export async function createThread(aid: string, input: { anchor: Anchor; body: string; version: number; clip: Blob | null; viaPage?: boolean }): Promise<{ thread: Thread; clip_error?: string }> {
  const form = new FormData();
  form.set("anchor", JSON.stringify(input.anchor));
  form.set("body", input.body);
  form.set("version", String(input.version));
  if (input.clip) form.set("clip", input.clip, "clip.png");
  if (input.viaPage) form.set("via_page", "true");
  const headers: Record<string, string> = input.viaPage ? { "x-clax-via": "page" } : {};
  return ok(await write(`/api/artifacts/${aid}/threads`, { method: "POST", headers, body: form }));
}
/** Adds a comment to a thread; `viaPage` marks one the page wrote through
 * the `comments` capability (`via_page`, `x-clax-via: page`). A refusal
 * throws `ApiError` with the daemon's code. */
export async function addComment(aid: string, tid: string, body: string, viaPage = false): Promise<Thread> {
  return (await ok<{ thread: Thread }>(await post(`/api/artifacts/${aid}/threads/${tid}/comments`, { body, ...viaPage && { via_page: true } }, viaPage))).thread;
}
/** Sends a thread to the agent `to` names (a participant handle), or with
 * `to` null to every live owner and watcher; the body carries no `to` then.
 * `viaPage` marks a page's send (its `sendToClaude`, `x-clax-via: page`):
 * the approval request it makes names the page and the viewer. */
export async function sendToAgent(aid: string, tid: string, to: string | null = null, viaPage = false): Promise<Thread> {
  return (await ok<{ thread: Thread }>(await post(`/api/artifacts/${aid}/threads/${tid}/send`, to === null ? undefined : { to }, viaPage))).thread;
}
/** Sends `threadIds` as one batch with an optional `note`, to the agent `to`
 * names or, with `to` null, without a target (the body has no `to` key). All
 * or nothing: a refusal throws `ApiError` with the daemon's message. */
export async function sendBatch(aid: string, threadIds: string[], note: string | null, to: string | null): Promise<{ threads: Thread[]; sent: string[]; unchanged: string[] }> {
  return ok(await post(`/api/artifacts/${aid}/threads:send`, { thread_ids: threadIds, note, ...(to === null ? {} : { to }) }));
}
export async function resolveThread(aid: string, tid: string): Promise<Thread> {
  return (await ok<{ thread: Thread }>(await post(`/api/artifacts/${aid}/threads/${tid}/resolve`))).thread;
}
const withToken = (token: string | null): Record<string, string> => (token ? { authorization: `Bearer ${token}` } : {});
/** Reopens a thread. The daemon lets a named viewer or the owner shell (its
 * `token`) do it; anyone else gets 403 `forbidden`. */
export async function reopenThread(aid: string, tid: string, token: string | null = null): Promise<Thread> {
  return (await ok<{ thread: Thread }>(await write(`/api/artifacts/${aid}/threads/${tid}/reopen`, { method: "POST", headers: withToken(token) }))).thread;
}
/** Deletes a thread with its comments and clip; the same caller rule as `reopenThread`. */
export async function deleteThread(aid: string, tid: string, token: string | null = null): Promise<void> {
  await ok<unknown>(await fetch(`/api/artifacts/${aid}/threads/${tid}`, { method: "DELETE", headers: withToken(token) }));
}
let viewerMemo: Promise<Viewer> | null = null;
const viewerListeners = new Set<(v: Viewer) => void>();

/** Calls `fn` after every successful viewer lookup or rename; returns the unsubscriber. */
export function onViewer(fn: (v: Viewer) => void): () => void {
  viewerListeners.add(fn);
  return () => { viewerListeners.delete(fn); };
}

const announceViewer = (v: Viewer) => { for (const fn of [...viewerListeners]) fn(v); };

async function fetchViewer(): Promise<Viewer> {
  // The token request comes first: on this machine it makes the browser the
  // owner (the owner cookie), so no viewer cookie of its own is minted.
  await getToken();
  // A hosted daemon's visitor with no session is a viewer of no public ID
  // and no name, until naming themselves makes them a guest.
  return (await ok<{ viewer: Viewer }>(await fetch("/api/viewers/me"))).viewer;
}

/** The viewer this browser speaks as (the owner's one identity on this
 * machine, else the viewer behind the cookie), fetched once per page: the
 * first request sets any cookie, so every caller shares it. A failed lookup
 * is retried next call. */
export function getViewer(): Promise<Viewer> {
  if (!viewerMemo) {
    const p = fetchViewer();
    viewerMemo = p;
    p.then(announceViewer, () => { if (viewerMemo === p) viewerMemo = null; });
  }
  return viewerMemo;
}

/** The viewer the daemon found for the page's cookie (its bootstrap): the
 * lookup is answered without a request. No-op for null or once looked up. */
export function seedViewer(v: Viewer | null): void {
  if (!v || viewerMemo) return;
  viewerMemo = Promise.resolve(v);
  announceViewer(v);
}

/** Saves this viewer's name; on a hosted daemon a visitor's first save
 * makes them a guest. A write that needs a guest session waits for it
 * (`write`) and is sent whether it succeeds or fails. */
export async function setViewerName(name: string): Promise<Viewer> {
  const res = fetch("/api/viewers/me", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ display_name: name }) });
  // Its answer carries the guest session's cookie.
  naming = res.catch(() => {});
  const v = (await ok<{ viewer: Viewer }>(await res)).viewer;
  viewerMemo = Promise.resolve(v);
  announceViewer(v);
  return v;
}

/** Takes `v` as the looked-up viewer, renamed in another view of it. */
export function renamedViewer(v: Viewer): void {
  viewerMemo = Promise.resolve(v);
  announceViewer(v);
}

/** The viewer as capabilities see it: public ID and current name. */
export async function currentViewer(): Promise<{ publicId: string; name: string | null }> {
  const v = await getViewer();
  return { publicId: v.public_id, name: v.display_name };
}

/** Forgets the fetched viewer (tests). */
export function forgetViewer(): void {
  viewerMemo = null;
}

/** `threads` with `t` replacing the thread of the same ID, or appended. */
export function upsert(threads: Thread[], t: Thread): Thread[] {
  const i = threads.findIndex(x => x.id === t.id);
  if (i < 0) return [...threads, t];
  const copy = threads.slice();
  copy[i] = t;
  return copy;
}

/** Who resolved a thread, from its `resolved_by` (`viewer:<public_id>`,
 * `viewer:anonymous`, or `agent:<harness>`): the agent's harness; this
 * viewer's own name when `me` is the resolver and has one; else the
 * resolver's display name the daemon sent (`resolved_by_name`); else "Viewer". */
export function resolvedByLabel(by: string, me?: Viewer | null, name?: string | null): string {
  if (by.startsWith("agent:")) return by.slice("agent:".length) || "agent";
  if (me?.display_name && by === `viewer:${me.public_id}`) return me.display_name;
  return name || "Viewer";
}

/** `text`, when it reads as `quote` with only its whitespace (and control
 * characters) changed (it may stop short of a long quote's end): an anchor's
 * `label` or a picked element's spaced text, shown in place of its
 * run-together quote; else null. */
export function respaced(quote: string | null | undefined, text: unknown): string | null {
  if (!quote || typeof text !== "string") return null;
  const squash = (s: string) => s.replace(/[\s\p{Cc}]+/gu, "");
  const t = squash(text);
  return t && squash(quote).startsWith(t) ? text : null;
}

/** A short label for an anchor: the quote (its `label` when it has one) in
 * «», else `Area in <selector> (<w>% × <h>%)` for a drawn area, else the
 * element's name as read at pick time (`name`), else the selector. */
export function anchorLabel(a: Anchor): string {
  const q = (respaced(a.quote, a.label) ?? a.quote)?.replace(/\s+/g, " ").trim();
  if (q) return `«${q.length > 80 ? `${q.slice(0, 80)}…` : q}»`;
  if (a.kind === "area") return areaLabel(a);
  if (a.kind === "custom") return `custom: ${a.custom_name ?? ""}`;
  return a.name?.trim() || (a.selector ?? "");
}

/** What an anchor label means, for its title: what the comment is anchored
 * to, by kind, that a press shows it (`press`), and that it stays with that part of
 * the page across versions; for a whole-artifact comment, that it is on no
 * part of the page. */
export function anchorTitle(a: Anchor, press = true): string {
  if (a.kind === "artifact") return "On the whole artifact, not one part of the page.";
  const named = a.name?.trim();
  const q = (respaced(a.quote, a.label) ?? a.quote)?.replace(/\s+/g, " ").trim();
  const short = (x: string) => (x.length > 80 ? `${x.slice(0, 80)}…` : x);
  const what = a.kind === "range" && q ? `the text «${short(q)}»`
    : a.kind === "area" ? `an area drawn in ${named ? `“${short(named)}”` : `the element ${a.selector ?? ""}`}`
    : a.kind === "custom" ? `the part the page names “${a.custom_name ?? ""}”`
    : named ? `“${short(named)}”` : q ? `«${short(q)}»` : `the element ${a.selector ?? ""}`;
  return `Anchored to ${what} on the page.${press ? " Press to show it." : ""}\nThe comment stays with this part of the page across versions.`;
}

/** `Area in <selector> (<w>% × <h>%)`: the share of its element's width and
 * height a drawn area covers, in whole percent (as the daemon's summary). */
export function areaLabel(a: Anchor): string {
  const pct = (f: number) => { const p = Math.round(Math.min(1, Math.max(0, f)) * 100); return p === 0 && f > 0 ? "<1%" : `${p}%`; };
  return `Area in ${a.selector ?? ""}${a.area ? ` (${pct(a.area.w)} × ${pct(a.area.h)})` : ""}`;
}
