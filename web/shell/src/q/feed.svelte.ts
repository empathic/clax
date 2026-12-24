// The page's open questions and inbox count (spec
// 2026-10-06-agent-questions-and-inbox §9.2–§9.5, §9.7), following the
// `questions` and `inbox` topics. The question module loads only in a
// browser with an inbox (the owner's, or a connected person's), so a LAN
// viewer never subscribes them (ruling R8). A feed subscribes its topic
// as a background watcher (kept while the page is hidden) and fetches each
// time the topic goes live or resyncs, so no change falls between a fetch
// and the subscription, and a fetch that failed is made again when the
// stream is back. A refused topic stops it.
import { ApiError, type AnswerBody, type InboxFilter, type InboxItem, type InboxSummary, type QuestionView } from "../api";
import { after } from "../clock";
import type { EventStream, StreamEvent } from "../stream";
import { type Closing, type Forbidden, answerQuestion, declineQuestion, inboxSummary, listInbox, listInboxGroups, listQuestions, markInbox, markInboxMany, pullQuestion, releaseQuestion } from "./api";

/** How long a closed question's card stays, showing what closed it. */
export const LEAVE_MS = 4000;
/** How long the inbox feed waits after an item changed before fetching `latest`. */
export const SUMMARY_MS = 100;
/** How long a feed's fetch in flight holds back the next one. */
export const HOLD_MS = 5000;

type Stream = Pick<EventStream, "watch">;
type After = (ms: number, fn: () => void) => () => void;

const byCreated = (a: QuestionView, b: QuestionView) => a.created_at.localeCompare(b.created_at);
const forbidden = (): ApiError => new ApiError(403, "Only the owner or a connected person may do this", "forbidden");

/** A deeply reactive record. The feeds keep their state in one, not in
 * `$state` class fields, which compile to private fields the build lowers
 * to helper calls on every access. */
function reactive<T extends object>(v: T): T {
  const r = $state(v);
  return r;
}

/** `run` for whatever asks for it, one at a time: asked while one is in
 * flight (whose answer may have been read before what asks now), it runs
 * once more when that settles, however often it was asked meanwhile. So a
 * topic told live twice in a row, as when the hub reopens its stream just
 * after a tab joined it, costs two fetches at most. One in flight longer
 * than `HOLD_MS` holds nothing back. `cancel` drops the run waiting. */
function oneAtATime(wait: After, run: () => Promise<void>): { ask(): void; cancel(): void } {
  let turn = 0;
  let busy = false;
  let again = false;
  const go = () => {
    const mine = ++turn;
    busy = true;
    again = false;
    const settle = () => {
      if (mine !== turn || !busy) return;
      busy = false;
      if (again) go();
    };
    const hold = wait(HOLD_MS, settle);
    void run().finally(() => { hold(); settle(); });
  };
  return { ask: () => { if (busy) again = true; else go(); }, cancel: () => { again = false; } };
}

export class QuestionFeed {
  declare private s: { open: QuestionView[]; recent: QuestionView[] };
  declare private changed: Set<() => void>;
  declare private leave: Map<string, () => void>;
  declare private unwatch: (() => void) | null;
  declare private readonly after: After;
  // The latest fetch of the open list (0: none yet), and the question
  // events heard while it was in flight, which its answer may predate.
  declare private fetching: number;
  declare private heard: QuestionView[] | null;
  // The questions this page is closing (its request sent, no answer yet):
  // a list read after the daemon closed one does not take its card away
  // before the answer says what closed it.
  declare private sent: Set<string>;
  declare private readonly reads: ReturnType<typeof oneAtATime>;

  constructor(opts: { after?: After } = {}) {
    this.s = reactive({ open: [], recent: [] });
    this.sent = new Set();
    this.changed = new Set();
    this.leave = new Map();
    this.unwatch = null;
    this.after = opts.after ?? after;
    this.fetching = 0;
    this.heard = null;
    this.reads = oneAtATime(this.after, () => this.refetch());
  }

  /** Open questions, oldest first. */
  get open(): QuestionView[] { return this.s.open; }
  set open(v: QuestionView[]) { this.s.open = v; this.tell(); }
  /** Questions that closed while shown, for `LEAVE_MS`, so their cards say what closed them. */
  get recent(): QuestionView[] { return this.s.recent; }
  set recent(v: QuestionView[]) { this.s.recent = v; this.tell(); }

  /** Calls `f` after each change of `open` or `recent`, until the returned function runs. */
  listen(f: () => void): () => void {
    this.changed.add(f);
    return () => { this.changed.delete(f); };
  }

  private tell(): void {
    for (const f of [...this.changed]) f();
  }

  /** Open and recently closed questions, oldest first: the cards to show. */
  get cards(): QuestionView[] {
    return [...this.open, ...this.recent].sort(byCreated);
  }

  /** The cards about artifact `aid`. */
  byArtifact(aid: string): QuestionView[] {
    return this.cards.filter(q => q.artifact?.id === aid);
  }

  /** The question `id` as last heard, open or recently closed. */
  get(id: string): QuestionView | undefined {
    return this.open.find(q => q.id === id) ?? this.recent.find(q => q.id === id);
  }

  /** Takes the open list the page already holds (`GET
   * /api/questions?status=open`'s, from the gallery's first load), before
   * the topic goes live; the topic's first fetch replaces it. */
  seed(open: QuestionView[]): void {
    if (this.unwatch || this.open.length) return;
    this.open = [...open].sort(byCreated);
  }

  /** Follows the topic (once), fetching when it goes live. */
  start(stream: Stream): void {
    this.unwatch ??= stream.watch(["questions"], e => this.on(e), { background: true });
  }

  /** Stops following the topic. */
  stop(): void {
    this.unwatch?.();
    this.unwatch = null;
    this.reads.cancel();
    for (const c of this.leave.values()) c();
    this.leave.clear();
  }

  /** Answers question `id`; rejects when the answer was not sent. */
  answer(id: string, b: AnswerBody): Promise<void> { return this.close(id, answerQuestion(id, b)); }
  /** Skips question `id`. */
  decline(id: string): Promise<void> { return this.close(id, declineQuestion(id)); }
  /** Moves question `id` to the terminal (mirrored questions). */
  release(id: string): Promise<void> { return this.close(id, releaseQuestion(id)); }
  /** Ask me here: asks in-terminal question `id`'s agent to ask it here. */
  pull(id: string): Promise<void> { return this.close(id, pullQuestion(id)); }

  /** Takes a question view: an open one is listed (or replaced); one that
   * closed leaves the open list and stays in `recent` for `LEAVE_MS`. A
   * closed question never opens again, whatever order views arrive in. */
  upsert(q: QuestionView): void {
    const was = this.open.findIndex(x => x.id === q.id);
    if (q.status === "open") {
      if (this.recent.some(x => x.id === q.id)) return;
      if (was >= 0) this.open = this.open.map(x => (x.id === q.id ? q : x));
      else this.open = [...this.open, q].sort(byCreated);
      return;
    }
    const r = this.recent.findIndex(x => x.id === q.id);
    if (r >= 0) { this.recent = this.recent.map(x => (x.id === q.id ? q : x)); return; }
    if (was < 0) return;
    // One change for the listeners: never a moment with the card in neither list.
    this.s.recent = [...this.recent, q];
    this.open = this.open.filter(x => x.id !== q.id);
    this.leave.set(q.id, this.after(LEAVE_MS, () => {
      this.leave.delete(q.id);
      this.recent = this.recent.filter(x => x.id !== q.id);
    }));
  }

  private async close(id: string, p: Promise<Closing | Forbidden>): Promise<void> {
    this.sent.add(id);
    const r = await p.finally(() => { this.sent.delete(id); });
    if (r === "forbidden") throw forbidden();
    this.upsert("question" in r ? r.question : r.closed);
  }

  /** Fetches the open list (none for a browser without an inbox). The
   * list replaces `open`, and then the question events heard since the
   * fetch began are taken again in order, so a question asked or closed
   * while the fetch was in flight is not undone by a list read before it.
   * A question this page is closing stays listed though the list no longer
   * has it, until its request's answer closes its card. Only the latest of
   * overlapping fetches applies. */
  private async refetch(): Promise<void> {
    const n = ++this.fetching;
    this.heard = [];
    const r = await listQuestions().catch(() => null);
    if (n !== this.fetching) return;
    const heard = this.heard ?? [];
    this.heard = null;
    if (!r) return;
    // Those that closed unheard leave at once; a card closing now keeps its time.
    const listed = r === "forbidden" ? [] : (r.questions ?? []).filter(q => !this.recent.some(x => x.id === q.id));
    const mine = this.open.filter(q => this.sent.has(q.id) && !listed.some(x => x.id === q.id));
    this.open = [...listed, ...mine].sort(byCreated);
    if (r !== "forbidden") for (const q of heard) this.upsert(q);
  }

  private on(e: StreamEvent): void {
    if (e.type === "question") {
      const q = e.question as QuestionView | undefined;
      if (q?.id) { this.heard?.push(q); this.upsert(q); }
    }
    else if (e.type === "ready" || e.type === "resync") this.reads.ask();
    else if (e.type === "refused") this.stop();
  }
}

/** What the inbox feed tells its listeners: an item as it is now (made,
 * marked, or its source changed), or that what they show must be fetched again. */
export type InboxChange = { item: InboxItem } | { refetch: true };

export class InboxFeed {
  declare private s: { unread: number; latest: InboxItem[]; owner: boolean };
  declare private counted: Set<(n: number) => void>;
  declare private unwatch: (() => void) | null;
  declare private listeners: Set<(c: InboxChange) => void>;
  declare private hearers: Set<(e: StreamEvent) => void>;
  declare private later: (() => void) | null;
  declare private readonly after: After;
  // How many events carrying the unread count have been heard.
  declare private heard: number;
  declare private readonly reads: ReturnType<typeof oneAtATime>;

  constructor(opts: { after?: After } = {}) {
    this.s = reactive({ unread: 0, latest: [], owner: false });
    this.counted = new Set();
    this.unwatch = null;
    this.listeners = new Set();
    this.hearers = new Set();
    this.later = null;
    this.waiting = false;
    this.after = opts.after ?? after;
    this.heard = 0;
    this.reads = oneAtATime(this.after, () => this.summary());
  }

  /** Unread items, as the daemon last counted them. A count the daemon
   * answers a request with is taken only when no event's count was heard
   * since the request was sent: the answer may have been read before that
   * event's change, and every change sends the topic an event with the
   * count after it, so the events' latest count is never older than one
   * read before it was heard. */
  get unread(): number { return this.s.unread; }
  set unread(n: number) {
    if (n === this.s.unread) return;
    this.s.unread = n;
    for (const f of [...this.counted]) f(n);
  }
  /** The five newest unread items other than questions. */
  get latest(): InboxItem[] { return this.s.latest; }
  set latest(v: InboxItem[]) { this.s.latest = v; }
  /** The caller has an inbox, the owner's or a connected person's (the summary answered). */
  get owner(): boolean { return this.s.owner; }

  /** Calls `f` with each new unread count, until the returned function runs. */
  onCount(f: (n: number) => void): () => void {
    this.counted.add(f);
    return () => { this.counted.delete(f); };
  }

  /** Subscribed, and the topic has not gone live yet: what a view shows
   * would be fetched again when it does (`{refetch}`). */
  declare waiting: boolean;

  /** Takes the summary the page already holds (`GET /api/inbox/summary`'s,
   * from the gallery's first load), as `summary` would, before the topic
   * goes live; the topic's first fetch replaces it. */
  seed(r: InboxSummary): void {
    if (this.unwatch) return;
    this.s.owner = true;
    this.unread = r.unread ?? 0;
    this.latest = r.latest ?? [];
  }

  /** Follows the topic (once), fetching the summary when it goes live. */
  start(stream: Stream): void {
    if (this.unwatch) return;
    this.waiting = true;
    this.unwatch = stream.watch(["inbox"], e => this.on(e), { background: true });
  }

  /** Stops following the topic. */
  stop(): void {
    this.unwatch?.();
    this.unwatch = null;
    this.reads.cancel();
    this.later?.();
    this.later = null;
  }

  /** Hears each change until the returned function runs. */
  listen(f: (c: InboxChange) => void): () => void {
    this.listeners.add(f);
    return () => { this.listeners.delete(f); };
  }

  /** Hears every event of the topic, after the feed took it, until the
   * returned function runs: what else the owner's inbox topic carries
   * (browser confirmations, `confirm.svelte.ts`) follows it through the
   * feed's one subscription. */
  hear(f: (e: StreamEvent) => void): () => void {
    this.hearers.add(f);
    return () => { this.hearers.delete(f); };
  }

  /** Fetches the summary: the count and `latest`, and whether the caller has an inbox. */
  async summary(): Promise<void> {
    const count = this.counter();
    const r = await inboxSummary().catch(() => null);
    if (!r) return;
    this.s.owner = r !== "forbidden";
    if (r === "forbidden") return;
    count(r.unread ?? 0);
    this.latest = r.latest ?? [];
  }

  /** One page of items matching `filter`, newest first, after cursor `before`. */
  async page(filter: InboxFilter, before?: string | null, limit?: number) {
    const count = this.counter();
    const r = await listInbox(filter, before, limit);
    if (r === "forbidden") throw forbidden();
    count(r.unread);
    return r;
  }

  /** One page of the groups of items matching `filter` by artifact, newest
   * group first, `limit` of them after cursor `before`, each with its first
   * `rows` items. */
  async groups(filter: InboxFilter, before?: string | null, rows?: number, limit?: number) {
    const count = this.counter();
    const r = await listInboxGroups(filter, before, rows, limit);
    if (r === "forbidden") throw forbidden();
    count(r.unread);
    return r;
  }

  /** Marks item `id` read or unread; resolves to the item as it is now. */
  async mark(id: string, read: boolean): Promise<InboxItem> {
    const count = this.counter();
    const r = await markInbox(id, read);
    if (r === "forbidden") throw forbidden();
    count(r.unread);
    this.take(r.item);
    return r.item;
  }

  /** Marks every unread item read, or every one matching `filter`, up to
   * `upto` (the newest `seq` shown) when given, but the item IDs `except`. */
  async markAll(filter?: InboxFilter, upto?: number, except?: string[]): Promise<number> {
    const count = this.counter();
    const r = await markInboxMany({ all: true, filter, upto, except });
    if (r === "forbidden") throw forbidden();
    count(r.unread);
    return r.marked;
  }

  /** Takes an item as it is now: `latest` is fetched again (soon, so a
   * burst is one fetch) when the item may join or leave it; the listeners hear it. */
  private take(item: InboxItem): void {
    if (item.kind !== "question" && (!item.read || this.latest.some(x => x.id === item.id))) {
      this.later ??= this.after(SUMMARY_MS, () => { this.later = null; this.reads.ask(); });
    }
    this.tell({ item });
  }

  private tell(c: InboxChange): void {
    for (const f of [...this.listeners]) f(c);
  }

  /** Called as a request is sent: takes the count it is answered with,
   * unless an event's count was heard since (see `unread`). */
  private counter(): (n: number) => void {
    const at = this.heard;
    return n => { if (this.heard === at) this.unread = n; };
  }

  private on(e: StreamEvent): void {
    if (typeof e.unread === "number") { this.heard++; this.unread = e.unread; }
    if (e.type === "inbox_item") {
      const item = e.item as InboxItem | undefined;
      if (item?.id) this.take(item);
    } else if (e.type === "inbox_read" || e.type === "ready" || e.type === "resync") {
      this.waiting = false;
      this.reads.ask();
      this.tell({ refetch: true });
    } else if (e.type === "refused") this.stop();
    for (const f of [...this.hearers]) f(e);
  }
}
