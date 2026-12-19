// The browser's one connection to `GET /api/stream`, shared by every Clax
// tab of this origin. The hub runs where the connection lives: in the shared
// worker, in the elected leader tab when shared workers are missing, or in
// the tab itself as a last resort. Each tab tells it the whole set of topics
// it wants (`topics`); the hub subscribes the stream to their union over
// `POST /api/stream/<id>`, drops a topic once no tab wants it, and hands
// each event only to the tabs that want its topic. A tab hears `live` for a
// topic once the stream carries it for that tab: its views refetch then, and
// apply the stream's deltas after.
//
// The connection resumes after a drop (`Last-Event-ID`) with backoff; the
// tabs hear `status` so they can show the reconnect notice. It closes a
// moment after no tab wants any topic. Every request has a timeout: the
// stream must say `ready` within `CONNECT_MS` and must not go silent for
// `IDLE_MS` (the daemon sends a keep-alive every 15 s); a subscription that
// does not answer within `STUCK_MS` fails the connection, which reconnects.
// The connection's watchdog runs on the shell's clock (`./clock` `after`),
// as the retries do, so a test that holds the shell's timers holds both.
//
// A server that carries the stream over a WebSocket (a Durable Object, which
// holds hibernatable sockets, not response bodies) answers the plain
// request 426 `websocket_required`: the hub then opens `/api/stream` as a
// WebSocket, from then on, naming the stream to resume in its
// `last_event_id` parameter. Each text message is one SSE block, read as
// the body's blocks are; the hub sends `ping` every `SOCKET_PING_MS`, which
// the server answers `pong` without waking, in place of the keep-alive.
// Only on an `https:` (`wss:`) or plain-`http:` (`ws:`) origin, and never on
// the app's host (`socketUrl`): there a 426 fails the connection.
//
// On the Clax app's host (`host`: the shell runs on the app's transport,
// `transport.ts`, whose `GET /api/stream` the app fills with the core's
// events) the host owns liveness: the hub sets no timeout on the stream or
// its subscriptions, never tells the tabs the stream is down, and never
// requests `/api/token`. The host passes the core's closing `event: end`
// block through: after `stream_refused` with 400, 403 or 404 the hub opens
// nothing until a tab's topics change; after any other end, and after a
// 5xx answer to a subscription, it opens the stream again after the backoff,
// from its `Last-Event-ID`.
//
// The backoff resets once a stream carries every topic the tabs want (its
// subscriptions answered, or none needed), not at `ready`: a stream that
// opens and then fails its subscriptions waits longer each time. A stream
// the daemon no longer holds (`unknown_stream`) is opened again at once the
// first time and after the backoff while it keeps happening. A reopen asked
// while a stream request is in flight waits for that stream's `ready`, so
// the hub never aborts a stream request that has not answered (a browser
// keeps such a socket open to drain it, and the daemon counts it attached).
//
// Notifications (a hub made with `notify`): tabs say whether they have focus.
// For each new unread inbox item (an `inbox_item` event whose `seq` is above
// every item the hub has seen, so an older item marked unread again or
// changed is not announced), when no tab has focus, the hub asks the most
// recently focused tab holding `inbox` to notify (`notify`). Items that
// arrive while the stream does not carry `inbox` yet (between a tab first
// wanting it and the subscription) or again (after a new stream) send no
// event: once the subscription answers, the hub fetches the unread items
// and announces those newer than the newest item when a tab first wanted
// `inbox` (fetched then) and not announced already, oldest first, at most
// the newest `CATCH_UP_SHOWN` of them.
//
// A clax's own stream: a server whose `ready` names `clax_stream` (an
// address with `{id}` for an artifact's ID: a hosted Worker, to a browser
// session) carries each clax's topics (`artifact:`, `presence:`, `working:`
// and `docs:` of one artifact) on that clax's own stream. The shell's hub
// (`ClaxenHub`, stream-hub-claxen.ts) then holds one more hub per clax the
// tabs watch, each opening that address and subscribing at
// `<address>/<stream>` exactly as this one does at `/api/stream`, which keeps
// every other topic; each tab's topics are split between them. `Hub` alone
// (the extension's worker, whose streams no server names one for) carries
// every topic on its own stream; its hooks (`routed`, `route`, `heardReady`,
// `othersDown` and the rest) are where `ClaxenHub` joins in. The tabs hear
// one `status` for all of them: down while this hub's stream or any clax's
// own is down (with why, this hub's first, as one stream's drop said), up
// once every one is up again, so a clax's own stream that drops shows the
// same reconnect notice; each hub retries on its own backoff, and a tab's
// `wake` reaches every one. A clax's hub asks for no notification. A server
// whose `ready` names none (the local daemon) carries every topic on
// `/api/stream`, and the clax's hubs are emptied.
//
// A local daemon's owner browser session counts only beside its proof
// (`owner-proof.ts`), which a shared worker cannot read from the origin's
// storage: each tab's `hello` carries it, the hub sends the latest it heard
// on every request (and in a WebSocket's address), and a new proof (a login
// in another tab) opens the stream again.
import { after } from "./clock";
import type { Trouble } from "./trouble";
import { STUCK_MS, backoff } from "./lifecycle";
import { PROOF_HEADER, withProof } from "./owner-proof-wire";
import { parseBlock } from "./sse";
import { socketUrl } from "./socket-url";

/** What a tab sends the hub. `hello` names the tab's Web Lock (held while
 * the tab lives), when it has one, and the origin's owner browser session
 * proof, when there is one (`owner-proof.ts`); `topics` is the tab's whole set;
 * `focus` whether the tab has focus; `reconnect` opens a new stream, the
 * caller having changed to `caller` (a key: see `callerKey`), unless the
 * stream is already opened as that caller; `retry` asks again for topics
 * the daemon refused (the tab joins live after a live seat was refused or
 * released); `wake` says the tab's own request heard Clax answer, so a
 * reconnect waiting out its backoff goes at once. */
export type TabMsg =
  | { t: "hello"; lock?: string; proof?: string }
  | { t: "topics"; topics: string[] }
  | { t: "focus"; focused: boolean }
  | { t: "reconnect"; caller?: string }
  | { t: "retry"; topics: string[] }
  | { t: "wake" }
  | { t: "ping" }
  | { t: "bye" };

/** What the hub sends a tab. `event` carries one stream event of a topic
 * the tab wants; `live` names topics the stream now carries for the tab
 * (refetch them); `resync` a topic whose events were dropped (refetch it);
 * `refused` a topic the daemon would not subscribe (`code` says why);
 * `status` whether the connection is up; `notify` asks the tab to show a
 * notification for an `inbox_item` event's data; `welcome` says a shared
 * worker took the tab's port, which it may do again for a port already open
 * (a browser can end the worker and start it anew): the tab sends its
 * `hello`, topics and focus again. */
export type HubMsg =
  | { t: "event"; topic: string; name: string; data: Record<string, unknown> }
  | { t: "notify"; data: Record<string, unknown> }
  | { t: "live"; topics: string[] }
  | { t: "resync"; topic: string }
  | { t: "refused"; topic: string; code: string }
  | { t: "status"; up: boolean; why?: Trouble }
  | { t: "welcome" }
  | { t: "ping" };

/** How long the stream may take to say `ready`. */
export const CONNECT_MS = 5000;
/** How long the stream may stay silent; the daemon's keep-alive is every 15 s. */
export const IDLE_MS = 40_000;
/** How often the hub pings a WebSocket stream, whose server answers `pong`. */
export const SOCKET_PING_MS = 15_000;
/** How long the connection stays after the last topic is dropped, so a tab
 * moving between views (or reloading) does not reopen it. */
export const LINGER_MS = 3000;
/** How often the hub pings each tab, so a tab can tell a dead hub. */
export const PING_MS = 10_000;
/** A tab without a Web Lock that has not been heard from in this long is gone. */
export const CLIENT_TTL_MS = 180_000;
/** Most unread items one catch-up fetches (newest first). */
export const CATCH_UP = 20;
/** Most of those one catch-up announces: the newest, so a long outage
 * ends in a few notifications, not a burst (the count says the rest). */
export const CATCH_UP_SHOWN = 3;
/** The label of the wait before a reconnect: it runs on the shell's clock
 * (`after`, clock.ts), so a browser test advances the hub's clock past it
 * (`claxTestClock.dueIn`) rather than waiting out the backoff. */
export const RETRY_LABEL = "stream-retry";

type Timer = ReturnType<typeof setTimeout>;

/** The statuses of a stream the app's host refused that asking again cannot change. */
const FINAL: ReadonlySet<number> = new Set([400, 403, 404]);

/** Why a stream request failed, when that says Clax cannot be reached (the
 * browser offline, no answer, an answer that is not Clax's: `notClax`);
 * null when only the stream is down (it ended, went silent, or Clax
 * refused it). The worker carries no more of the classifier (trouble.ts). */
function whyDown(e: unknown): Trouble | null {
  if (e === notClax) return navigator.onLine === false ? "offline" : "not_clax";
  return e instanceof TypeError ? (navigator.onLine === false ? "offline" : "unreachable") : null;
}
/** What a stream request throws for an answer that is not Clax's (no JSON
 * `error.code`, or a page served with 200). */
const notClax = new Error("not Clax's answer");

/** The codes of a refused or released live seat (spec
 * 2026-10-11-clax-dev-hosted-design §16.1). */
const SEAT_CODES: ReadonlySet<string> = new Set(["no_live_seat", "seat_idle"]);
/** An artifact's live topics: one subscription to any of them holds its seat. */
const LIVE_TOPIC = /^(?:artifact|presence|working):(.+)$/;

/** `topics` grouped by the seat they hold: an artifact's live topics
 * together, every other topic alone, in first-seen order. */
function seatGroups(topics: readonly string[]): string[][] {
  const groups = new Map<string, string[]>();
  for (const t of topics) {
    const key = LIVE_TOPIC.exec(t)?.[1] ?? null;
    const k = key === null ? `topic ${t}` : `seat ${key}`;
    groups.set(k, [...(groups.get(k) ?? []), t]);
  }
  return [...groups.values()];
}

/** The key of the caller a stream's `ready` names (`{level, viewer}`), as
 * the tabs compute it (view/artifact-stream.ts): `admin` for the owner's
 * browser, named or not; else the viewer's public ID and whether it is
 * named (`interact`); null when `ready` names none. */
export function callerKey(c: unknown): string | null {
  if (!c || typeof c !== "object") return null;
  const { level, viewer } = c as { level?: unknown; viewer?: unknown };
  if (typeof level !== "string") return null;
  return level === "admin" || level === "owner" ? level : `${viewer}${level === "interact"}`;
}

/** A hub's counts ([`Hub.stats`]); `claxen` holds each clax's own hub's. */
export type HubStats = { clients: number; topics: string[]; connected: boolean; up: boolean; stream: string | null; claxen: Record<string, { topics: string[]; connected: boolean; up: boolean; stream: string | null }> };

/** `focusedAt` orders the tabs by when they last gained focus (0: never). */
export type Client = { topics: Set<string>; live: Set<string>; heard: number; locked: boolean; focused: boolean; focusedAt: number };

/** Where the hub runs: how it reaches tabs, makes requests, and watches a
 * tab's Web Lock. */
export type HubEnv = {
  /** Sends `msg` to each tab in `ids`. */
  send(ids: string[], msg: HubMsg): void;
  fetch?: typeof fetch;
  /** Calls `gone` once the lock `name` is free (its tab ended); absent
   * without Web Locks. */
  watchLock?(name: string, gone: () => void): void;
  /** The daemon's origin, for requests (default: relative URLs). */
  base?: string;
  /** Asks tabs to notify about unread inbox items (the shell's hubs only). */
  notify?: boolean;
  /** Opens a WebSocket to `url` (default: the global `WebSocket`). */
  socket?: (url: string) => WebSocket;
  /** The stream is the app's host's: no timeouts, no `status`, no token
   * request, and a reopen paced by the core's `end` block. */
  host?: boolean;
};

export class Hub {
  protected clients = new Map<string, Client>();
  /** Topics the open stream carries, as the daemon last said. */
  protected server = new Set<string>();
  /** Topics a subscription request in flight removes: not live for a tab
   * that asks for one meanwhile, since the stream is about to drop it. */
  private removing = new Set<string>();
  /** Topics the daemon refused, with its code; retried once no tab wants them. */
  protected refused = new Map<string, string>();
  protected streamId: string | null = null;
  /** The caller the open stream was opened for, as its `ready` said. */
  private caller: string | null = null;
  /** The caller a tab asked for while no stream was up: the next `ready`
   * says whether its stream is opened as it. */
  private asked: string | null = null;
  /** A tab asked for a new stream (naming no caller) while one was being
   * opened: its `ready` opens another. */
  private reopenAtReady = false;
  private seq = 0;
  protected conn: AbortController | null = null;
  /** The server answered the plain stream request 426: it carries the
   * stream over a WebSocket. */
  protected socketMode = false;
  protected up = false;
  /** This hub's own stream is down since it failed, and not yet up again. */
  protected toldDown = false;
  /** Why this hub's own stream is down, when the hub could tell. */
  protected downWhy: Trouble | null = null;
  /** The status the tabs last heard: down (with why), or up. */
  private shown: { down: boolean; why: Trouble | null } = { down: false, why: null };
  protected failures = 0;
  /** The `end` block the open stream closed with (the app's host passes the
   * core's), else null. */
  private ended: { reason?: unknown; status?: unknown } | null = null;
  /** Cancels the pending reconnect after a backoff, if any. */
  protected retry: (() => void) | undefined;
  private linger: Timer | undefined;
  private watchdog: (() => void) | undefined;
  private pinger: ReturnType<typeof setInterval> | undefined;
  private syncing = false;
  private dirty = false;
  protected readonly fetch: typeof fetch;
  /** The highest inbox item `seq` seen, or older than when a tab first wanted `inbox`. */
  private seenSeq = -1;
  /** Some tab wants `inbox` (hubs made with `notify`). */
  private inboxWanted = false;
  /** Since a tab first wanted `inbox`: the request that set `seenSeq` to the
   * newest item's `seq`, resolving to whether it did. */
  private inboxBase: Promise<boolean> | null = null;
  /** While a catch-up runs: the `seq`s announced from events meanwhile,
   * which it skips (`seenSeq` stays its baseline until it ends). */
  private windowSeen: Set<number> | null = null;
  private focusSeq = 0;
  /** The owner browser session proof the tabs last said, if any. */
  protected proof: string | null = null;

  constructor(protected readonly env: HubEnv) {
    this.fetch = env.fetch ?? ((...a) => fetch(...a));
  }

  /** Counts for tests and the page's debug hook; `claxen` holds each clax's own hub's (`ClaxenHub`). */
  stats(): HubStats {
    return { clients: this.clients.size, topics: [...this.mine()].sort(), connected: this.conn !== null, up: this.up, stream: this.streamId, claxen: {} };
  }

  /** Handles `msg` from tab `id`; an unknown tab is added. */
  receive(id: string, msg: TabMsg): void {
    if (msg.t === "bye") { this.detach(id); return; }
    this.heard(id, msg);
    let c = this.clients.get(id);
    if (!c) {
      c = { topics: new Set(), live: new Set(), heard: Date.now(), locked: false, focused: false, focusedAt: 0 };
      this.clients.set(id, c);
      // Tells a tab that joins during an outage.
      if (this.shown.down) this.env.send([id], this.downMsg());
    }
    c.heard = Date.now();
    switch (msg.t) {
      case "hello":
        if (msg.lock && this.env.watchLock && !c.locked) {
          c.locked = true;
          const client = c;
          this.env.watchLock(msg.lock, () => { if (this.clients.get(id) === client) this.detach(id); });
        }
        if (msg.proof && msg.proof !== this.proof) {
          const had = this.proof !== null;
          this.proof = msg.proof;
          // A new session (a login in another tab): the stream opened with
          // the old one is reopened with it.
          if (had && this.conn) this.connect();
        }
        break;
      case "topics": {
        const next = new Set(msg.topics);
        for (const t of c.live) if (!next.has(t)) c.live.delete(t);
        c.topics = next;
        // Topics the stream carries already are live for this tab at once.
        if (this.up) this.tellLive([id], [...next].filter(t => this.server.has(t) && !this.removing.has(t) && !c.live.has(t)));
        for (const t of next) {
          const code = this.refused.get(t);
          if (code) this.env.send([id], { t: "refused", topic: t, code });
        }
        this.changed();
        break;
      }
      case "focus":
        c.focused = msg.focused;
        if (msg.focused) c.focusedAt = ++this.focusSeq;
        break;
      case "reconnect":
        // Every tab asks when the caller changes (each hears the change), and
        // the hub may have reopened already (the daemon refused the old stream
        // to the new caller): the stream's own `ready` says what it is opened
        // as, so the first ask reopens it and the others find it done.
        if (msg.caller !== undefined) {
          if (!this.up) { this.asked = msg.caller; break; }
          if (msg.caller === this.caller) break;
        }
        this.streamId = null;
        // A stream request in flight is left to answer: its `ready` reopens.
        if (this.conn && !this.up) this.reopenAtReady = true;
        else if (this.conn) this.connect();
        break;
      case "retry":
        for (const t of msg.topics) this.refused.delete(t);
        this.changed();
        break;
      case "wake":
        // A tab heard Clax answer: a reconnect waiting out its backoff goes now.
        if (this.retry && !this.conn) { this.halt(); if (this.wanted().size) this.connect(); }
        break;
      case "ping": break;
    }
  }

  /** Tab `id` left: its topics go with it. */
  detach(id: string): void {
    if (!this.clients.delete(id)) return;
    this.left(id);
    this.changed();
  }

  /** Ends everything: the connection, timers, tabs. */
  close(): void {
    this.closing();
    this.clients.clear();
    clearInterval(this.pinger);
    this.pinger = undefined;
    this.closeIdle();
  }

  private ping(): void {
    const now = Date.now();
    for (const [id, c] of [...this.clients]) {
      if (!c.locked && now - c.heard > CLIENT_TTL_MS) this.detach(id);
    }
    if (this.clients.size) this.env.send([...this.clients.keys()], { t: "ping" });
  }

  // ---- hooks: where a hub of claxen's own hubs joins in (ClaxenHub) ----

  /** Tab `id` said `msg` (before this hub acts on it). */
  protected heard(_id: string, _msg: TabMsg): void {}
  /** Tab `id` left. */
  protected left(_id: string): void {}
  /** The hub closes. */
  protected closing(): void {}
  /** The clax whose own hub carries `topic`, or null for this hub's. */
  protected routed(_topic: string): string | null { return null; }
  /** The tabs' topics changed: each goes where it is carried. */
  protected route(): void {}
  /** The stream said `ready` with `data`. */
  protected heardReady(_data: Record<string, unknown>): void {}
  /** Whether a stream other than this hub's own is down, with why. */
  protected othersDown(): { down: boolean; why: Trouble | null } { return { down: false, why: null }; }

  // ---- hooks: where a clax's own hub differs (ClaxHub) ----

  /** Whether the tabs are told of the status (any is here). */
  protected tells(): boolean { return this.clients.size > 0; }
  /** No tab wants a topic, and no connection is open. */
  protected unwanted(): void {}
  /** What to throw for a stream request answered `status`, if not the usual. */
  protected refusal(_status: number): Error | null { return null; }
  /** Why a WebSocket stream closed before it opened, when it can be asked. */
  protected unopened(): Promise<Error> | null { return null; }
  /** What to wait for before a stream request or a subscription (a clax's ticket). */
  protected fresh(): Promise<void> | null { return null; }
  /** The WebSocket address `url` as this hub opens it. */
  protected socketAt(url: string): string { return url; }

  /** What this hub's stream is to carry: [`wanted`] less each clax's own topics. */
  private mine(): Set<string> {
    const out = this.wanted();
    for (const t of [...out]) if (this.routed(t) !== null) out.delete(t);
    return out;
  }

  /** Whether tab `id` holds any topic here, refused ones included. */
  holds(id: string): boolean {
    return (this.clients.get(id)?.topics.size ?? 0) > 0;
  }

  /** The union of every tab's topics, less those the daemon refused. */
  protected wanted(): Set<string> {
    const out = new Set<string>();
    for (const c of this.clients.values()) for (const t of c.topics) out.add(t);
    for (const t of [...this.refused.keys()]) if (!out.has(t)) this.refused.delete(t);
    for (const t of this.refused.keys()) out.delete(t);
    return out;
  }

  protected changed(): void {
    this.route();
    const want = this.wanted();
    if (this.env.notify && want.has("inbox") !== this.inboxWanted) {
      this.inboxWanted = !this.inboxWanted;
      this.inboxBase = this.inboxWanted ? this.baseline() : null;
    }
    // Tabs are pinged (and tabs without a lock expire) only while some tab
    // holds topics, refused ones included: such a tab still watches the hub.
    if ([...this.clients.values()].some(c => c.topics.size)) this.pinger ??= setInterval(() => this.ping(), PING_MS);
    else { clearInterval(this.pinger); this.pinger = undefined; }
    if (!want.size) {
      if (this.conn && this.linger === undefined) this.linger = setTimeout(() => { this.linger = undefined; if (!this.wanted().size) this.closeIdle(); }, LINGER_MS);
      if (!this.conn) {
        this.halt();
        this.unwanted();
      } else if (this.up) void this.flush();
      return;
    }
    clearTimeout(this.linger);
    this.linger = undefined;
    if (!this.conn && this.retry === undefined) this.connect();
    else if (this.up) void this.flush();
  }

  private tellLive(ids: string[], topics: string[]): void {
    if (!topics.length) return;
    for (const id of ids) {
      const c = this.clients.get(id);
      if (!c) continue;
      const fresh = topics.filter(t => c.topics.has(t) && !c.live.has(t));
      if (!fresh.length) continue;
      for (const t of fresh) c.live.add(t);
      this.env.send([id], { t: "live", topics: fresh });
    }
  }

  protected wanting(topic: string): string[] {
    const out: string[] = [];
    for (const [id, c] of this.clients) if (c.topics.has(topic)) out.push(id);
    return out;
  }

  // ---- the connection ----

  protected url(path: string): string { return (this.env.base ?? "") + path; }

  /** The stream's address: `/api/stream`, or a clax's own. */
  protected streamPath(): string { return "/api/stream"; }

  /** `h` with the owner browser session proof, when the hub has one. */
  protected proven(h: Record<string, string> = {}): Record<string, string> {
    return this.proof ? { ...h, [PROOF_HEADER]: this.proof } : h;
  }

  protected connect(): void {
    this.drop();
    this.halt();
    this.ended = null;
    // A new stream request answers any reopen a tab asked for.
    this.reopenAtReady = false;
    const ac = new AbortController();
    this.conn = ac;
    this.arm(ac, CONNECT_MS);
    void this.run(ac).catch(e => { if (this.conn === ac) this.fail(whyDown(e), e); });
  }

  /** What the tabs hear while a stream is down, with why when a hub could tell. */
  private downMsg(): HubMsg {
    return { t: "status", up: false, ...this.shown.why && { why: this.shown.why } };
  }

  /** Tells the tabs the status of every stream together when it changed:
   * down while this hub's or another's (`othersDown`) is down, why this
   * hub's when its own is down, else the other's. */
  protected tellStatus(): void {
    const others = this.othersDown();
    const down = this.toldDown || others.down;
    const why = !down ? null : this.toldDown ? this.downWhy : others.why;
    if (down === this.shown.down && why === this.shown.why) return;
    this.shown = { down, why };
    if (this.tells()) this.env.send([...this.clients.keys()], down ? this.downMsg() : { t: "status", up: true });
  }

  private async run(ac: AbortController): Promise<void> {
    // The events cookie is the browser's owner browser session, which
    // outlives a daemon restart and a new token: nothing renews it.
    const waits = this.fresh();
    if (waits) { await waits; if (this.conn !== ac) return; }
    if (this.socketMode) return this.runSocket(ac);
    const headers: Record<string, string> = this.proven();
    if (this.streamId) headers["Last-Event-ID"] = `${this.streamId}:${this.seq}`;
    const res = await this.fetch(this.url(this.streamPath()), { headers, signal: ac.signal, cache: "no-store", credentials: "same-origin" });
    if (res.status === 426) {
      res.body?.cancel().catch(() => {});
      this.socketMode = true;
      return this.runSocket(ac);
    }
    // A refusal with a body that is not Clax's JSON, or a page served with
    // 200 (a proxy's), is not Clax's; an empty refusal is Clax's.
    const refused = res.ok ? null : this.refusal(res.status);
    if (refused) { res.body?.cancel().catch(() => {}); throw refused; }
    if (!res.ok) {
      const body = (await res.text().catch(() => "")).trim();
      let clax = !body;
      try { clax ||= typeof JSON.parse(body)?.error?.code === "string"; } catch { /* not JSON */ }
      throw clax ? new Error("stream refused") : notClax;
    }
    if (!res.body) throw new Error("the stream had no body");
    if (/html/.test(res.headers.get("content-type") ?? "")) throw notClax;
    const reader = res.body.getReader();
    const dec = new TextDecoder();
    let buf = "";
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (this.conn !== ac) return;
        if (done) throw new Error("the stream ended");
        if (this.up) this.arm(ac, IDLE_MS);
        buf = (buf + dec.decode(value, { stream: true })).replace(/\r\n/g, "\n");
        let i: number;
        while ((i = buf.indexOf("\n\n")) >= 0) {
          const m = parseBlock(buf.slice(0, i));
          buf = buf.slice(i + 2);
          if (m && this.conn === ac) this.frame(ac, m.event, m.data, m.id);
        }
      }
    } finally {
      reader.cancel().catch(() => {});
    }
  }

  /** The stream over a WebSocket, on connection `ac`: settles (rejecting)
   * once the socket closes or fails, or `ac` is aborted. */
  private runSocket(ac: AbortController): Promise<void> {
    return new Promise<void>((_, reject) => {
      const q = this.streamId ? `?last_event_id=${encodeURIComponent(`${this.streamId}:${this.seq}`)}` : "";
      const origin = this.env.base ?? (globalThis as { location?: { origin: string } }).location?.origin ?? "";
      const raw = socketUrl(origin, `${this.streamPath()}${q}`, !!this.env.host);
      const url = raw === null ? null : this.socketAt(withProof(raw, this.proof));
      if (url === null) return reject(new Error("no WebSocket here"));
      const ws = (this.env.socket ?? (u => new WebSocket(u)))(url);
      const ping = setInterval(() => { try { ws.send("ping"); } catch { /* closing */ } }, SOCKET_PING_MS);
      let done = false;
      let opened = false;
      const end = (why: string) => {
        if (done) return;
        done = true;
        clearInterval(ping);
        ws.onmessage = ws.onclose = ws.onerror = ws.onopen = null;
        try { ws.close(); } catch { /* closed */ }
        const asked = opened || why === "aborted" ? null : this.unopened();
        if (asked) void asked.then(reject, reject);
        else reject(new Error(why));
      };
      ws.onopen = () => { opened = true; };
      ac.signal.addEventListener("abort", () => end("aborted"));
      ws.onmessage = (m: MessageEvent) => {
        if (this.conn !== ac || typeof m.data !== "string") return;
        if (this.up) this.arm(ac, IDLE_MS);
        if (m.data === "pong") return;
        const b = parseBlock(m.data.replace(/\r\n/g, "\n").replace(/\n+$/, ""));
        if (b) this.frame(ac, b.event, b.data, b.id);
      };
      ws.onclose = () => end("the stream ended");
      ws.onerror = () => end("the stream failed");
    });
  }

  /** Fails connection `ac` unless it is heard from within `ms`; never on the host. */
  private arm(ac: AbortController, ms: number): void {
    if (this.env.host) return;
    this.watchdog?.();
    this.watchdog = after(ms, () => { if (this.conn === ac) this.fail(); });
  }

  private frame(ac: AbortController, name: string, raw: string, id: string | undefined): void {
    let data: Record<string, unknown>;
    try { data = JSON.parse(raw); } catch { return; }
    if (!data || typeof data !== "object") return;
    if (name === "end") { this.ended = data; return; }
    if (name === "ready") {
      this.arm(ac, IDLE_MS);
      this.caller = callerKey(data.caller);
      const asked = this.asked;
      this.asked = null;
      const reopen = this.reopenAtReady;
      this.reopenAtReady = false;
      if (reopen || (asked !== null && asked !== this.caller)) {
        // A tab asked for a new stream, or another caller, while this one
        // was being opened.
        this.streamId = null;
        this.connect();
        return;
      }
      const resumed = data.resumed === true && data.stream === this.streamId;
      this.streamId = String(data.stream);
      this.heardReady(data);
      if (resumed) {
        this.server = new Set(Array.isArray(data.topics) ? data.topics.map(String) : []);
        for (const c of this.clients.values()) for (const t of [...c.live]) if (!this.server.has(t)) c.live.delete(t);
      } else {
        this.seq = Number(data.seq) || 0;
        this.server = new Set();
        for (const c of this.clients.values()) c.live.clear();
      }
      this.up = true;
      if (this.toldDown) {
        this.toldDown = false;
        this.downWhy = null;
        this.tellStatus();
      }
      // Topics the stream resumed with are live again for the tabs that still want them.
      if (resumed) for (const [cid, c] of this.clients) this.tellLive([cid], [...c.topics].filter(t => this.server.has(t) && !c.live.has(t)));
      void this.flush();
      return;
    }
    if (id) {
      const n = Number(id.slice(id.lastIndexOf(":") + 1));
      if (Number.isFinite(n) && n > this.seq) this.seq = n;
    }
    const topic = typeof data.topic === "string" ? data.topic : null;
    if (!topic) return;
    const to = this.wanting(topic);
    if (!to.length) return;
    if (name === "resync") this.env.send(to, { t: "resync", topic });
    else if (name === "unseated") {
      // The daemon took the topic off the stream: its live seat was
      // released (no input) or not taken again on a resume. Refused until
      // a tab asks again (`retry`).
      const code = typeof data.code === "string" ? data.code : "unseated";
      this.server.delete(topic);
      for (const c of this.clients.values()) c.live.delete(topic);
      this.refused.set(topic, code);
      this.env.send(to, { t: "refused", topic, code });
    } else this.env.send(to, { t: "event", topic, name, data });
    if (this.env.notify && topic === "inbox" && name === "inbox_item") this.announce(data, to);
  }

  /** Announces an `inbox_item` event's item, once per item: one above
   * every item seen (and, during a catch-up, not announced in it). */
  private announce(data: Record<string, unknown>, to: string[]): void {
    const item = data.item as { seq?: unknown; read?: unknown } | null;
    if (!item || typeof item !== "object" || typeof item.seq !== "number" || item.seq <= this.seenSeq) return;
    if (this.windowSeen) {
      if (this.windowSeen.has(item.seq)) return;
      this.windowSeen.add(item.seq);
    } else this.seenSeq = item.seq;
    this.pick(data, item, to);
  }

  /** Asks one tab of `to` to notify about `item`, when it is unread and no
   * tab has focus: the one that gained focus last (ties: the first). */
  private pick(data: Record<string, unknown>, item: { read?: unknown }, to: string[]): void {
    if (item.read !== false) return;
    if ([...this.clients.values()].some(c => c.focused)) return;
    let best: string | null = null;
    let at = -1;
    for (const id of to) {
      const c = this.clients.get(id);
      if (c && c.focusedAt > at) { best = id; at = c.focusedAt; }
    }
    if (best) this.env.send([best], { t: "notify", data });
  }

  /** A GET of the daemon's JSON, bounded by `STUCK_MS` (not on the host,
   * which answers every call): "forbidden" on a 403, null when it failed
   * otherwise. */
  private async getJson(path: string): Promise<Record<string, unknown> | "forbidden" | null> {
    const req = new AbortController();
    const stuck = this.env.host ? undefined : setTimeout(() => req.abort(), STUCK_MS);
    try {
      const res = await this.fetch(this.url(path), { headers: this.proven(), signal: req.signal, cache: "no-store", credentials: "same-origin" });
      if (res.status === 403) return "forbidden";
      if (!res.ok) return null;
      const body: unknown = await res.json();
      return body && typeof body === "object" ? body as Record<string, unknown> : null;
    } catch {
      return null;
    } finally {
      clearTimeout(stuck);
    }
  }

  /** A tab first wants `inbox`: items up to the newest now are not new to
   * it. Whether `seenSeq` was set: not for a caller other than the owner
   * (403, kept while `inbox` is wanted); any other failure is forgotten, so
   * the next subscription asks again. */
  private async baseline(): Promise<boolean> {
    const body = await this.getJson("/api/inbox?limit=1");
    if (body === "forbidden") return false;
    if (!body || !Array.isArray(body.items)) {
      this.inboxBase = null;
      return false;
    }
    const seq = (body.items[0] as { seq?: unknown } | undefined)?.seq;
    this.seenSeq = Math.max(this.seenSeq, typeof seq === "number" ? seq : 0);
    return true;
  }

  /** The stream carries `inbox` again: announces the unread items that came
   * while it did not, oldest first, and ends the window `update` opened. */
  private async catchUp(): Promise<void> {
    const body = await this.getJson(`/api/inbox?read=unread&limit=${CATCH_UP}`);
    const seen = this.windowSeen ?? new Set<number>();
    this.windowSeen = null;
    const items = (body && body !== "forbidden" && Array.isArray(body.items) ? body.items : []) as { seq?: unknown; read?: unknown }[];
    const fresh = items
      .filter((i): i is { seq: number; read?: unknown } => !!i && typeof i.seq === "number" && i.seq > this.seenSeq && !seen.has(i.seq))
      .sort((a, b) => a.seq - b.seq);
    this.seenSeq = Math.max(this.seenSeq, ...seen, ...fresh.map(i => i.seq));
    for (const item of fresh.slice(-CATCH_UP_SHOWN)) this.pick({ topic: "inbox", item }, item, this.wanting("inbox"));
  }

  /** Ends a catch-up window whose subscription did not go through. */
  private endWindow(): void {
    if (!this.windowSeen) return;
    this.seenSeq = Math.max(this.seenSeq, ...this.windowSeen);
    this.windowSeen = null;
  }

  /** Ends the open connection without telling the tabs. */
  protected drop(): void {
    this.watchdog?.();
    this.conn?.abort();
    this.conn = null;
    this.up = false;
  }

  /** The connection failed or is stuck: retried after a backoff; the tabs
   * hear it is down, and again whenever why (`whyDown`) changes. On the
   * host the tabs are told nothing, and a stream the core refused for good
   * (400, 403, 404) is not retried: a tab's next topics open it again. */
  protected fail(why: Trouble | null = null, _e?: unknown): void {
    this.drop();
    const final = this.env.host && this.ended?.reason === "stream_refused" && FINAL.has(this.ended.status as number);
    this.ended = null;
    if (final) return this.halt();
    if ((!this.toldDown || why !== this.downWhy) && !this.env.host) {
      this.toldDown = true;
      this.downWhy = why;
      this.tellStatus();
    }
    if (!this.wanted().size) return;
    this.retry?.();
    this.retry = after(backoff(this.failures++), () => { this.retry = undefined; if (this.wanted().size) this.connect(); }, RETRY_LABEL);
  }

  /** Cancels a reconnect waiting out its backoff. */
  protected halt(): void {
    this.retry?.();
    this.retry = undefined;
  }

  /** No tab wants anything: the connection closes, and the next starts afresh. */
  protected closeIdle(): void {
    clearTimeout(this.linger);
    this.linger = undefined;
    this.halt();
    this.drop();
    this.streamId = null;
    this.server.clear();
    this.failures = 0;
    for (const c of this.clients.values()) c.live.clear();
    if (this.toldDown) {
      this.toldDown = false;
      this.downWhy = null;
      this.tellStatus();
    }
  }

  // ---- subscriptions ----

  /** Brings the stream's topics to the tabs' union, one request at a time. */
  private async flush(): Promise<void> {
    if (this.syncing) { this.dirty = true; return; }
    this.syncing = true;
    try {
      // Bounded, so a daemon that answers without the topics asked for
      // cannot keep the hub asking.
      for (let round = 0; round < 8; round++) {
        this.dirty = false;
        if (!this.up || !this.streamId) return;
        const want = this.mine();
        const add = [...want].filter(t => !this.server.has(t));
        const remove = [...this.server].filter(t => !want.has(t));
        if (!add.length && !remove.length) {
          // The stream carries what the tabs want: the backoff starts over.
          this.failures = 0;
          return;
        }
        if (!(await this.update(add, remove))) return;
      }
    } finally {
      this.syncing = false;
      if (this.dirty) void this.flush();
    }
  }

  /** One subscription request; false when the connection was failed or
   * replaced meanwhile. A request the daemon refuses for one topic is
   * split, so the other topics still go through; an artifact's live topics
   * stay in one request ([`seatGroups`]), seated or refused together. */
  private async update(add: string[], remove: string[]): Promise<boolean> {
    // Subscribing `inbox`: once its baseline is known, events are kept aside
    // from the request on, so the catch-up after it neither repeats nor skips one.
    // Only the call that opens the window catches up: a request split
    // because the daemon refused another topic subscribes `inbox` again inside it.
    if (this.env.notify && add.includes("inbox") && this.inboxWanted) this.inboxBase ??= this.baseline();
    const catching = this.env.notify && add.includes("inbox") && this.inboxBase !== null && await this.inboxBase;
    const ac = this.conn;
    const id = this.streamId;
    if (!ac || !id) return false;
    const opened = catching && !this.windowSeen;
    if (opened) this.windowSeen = new Set();
    const caught = await this.subscribe(ac, id, add, remove);
    if (opened) {
      if (caught && this.server.has("inbox")) await this.catchUp();
      else this.endWindow();
    }
    return caught;
  }

  /** [`update`]'s request on connection `ac`, stream `id`. */
  private async subscribe(ac: AbortController, id: string, add: string[], remove: string[]): Promise<boolean> {
    const req = new AbortController();
    const stuck = this.env.host ? undefined : setTimeout(() => req.abort(), STUCK_MS);
    const waits = this.fresh();
    if (waits) { await waits; if (this.conn !== ac || this.streamId !== id) { clearTimeout(stuck); return false; } }
    const abort = () => req.abort();
    ac.signal.addEventListener("abort", abort);
    for (const t of remove) this.removing.add(t);
    let res: Response;
    try {
      res = await this.fetch(this.url(`${this.streamPath()}/${id}`), {
        method: "POST", signal: req.signal, credentials: "same-origin",
        headers: this.proven({ "content-type": "application/json" }),
        body: JSON.stringify({ subscribe: add, unsubscribe: remove }),
      });
    } catch {
      if (this.conn === ac) this.fail();
      return false;
    } finally {
      clearTimeout(stuck);
      ac.signal.removeEventListener("abort", abort);
      for (const t of remove) this.removing.delete(t);
    }
    if (this.conn !== ac || this.streamId !== id) return false;
    let body: { topics?: unknown; error?: { code?: unknown } } = {};
    try { body = await res.json(); } catch { /* no body */ }
    if (res.ok) {
      this.server = new Set(Array.isArray(body.topics) ? body.topics.map(String) : []);
      // A topic the stream no longer carries is no longer live for any tab:
      // its next subscription tells them again, and they refetch then.
      for (const c of this.clients.values()) for (const t of [...c.live]) if (!this.server.has(t)) c.live.delete(t);
      const live = add.filter(t => this.server.has(t));
      this.tellLive([...this.clients.keys()], live);
      return true;
    }
    const code = typeof body.error?.code === "string" ? body.error.code : `http_${res.status}`;
    if (code === "unknown_stream") {
      // The daemon no longer holds this stream for this caller (the viewer
      // changed, or it restarted): a new one, and every tab refetches.
      this.reopen();
      return false;
    }
    if (res.status >= 500) { this.fail(); return false; }
    // An artifact's live topics hold one seat, so a split keeps them in one
    // request, and a seat refused refuses them together: asked one by one,
    // a seat freed between two requests would seat the later topics of a
    // view already told it has none.
    const groups = seatGroups(add);
    if (groups.length > 1 || (add.length > 1 && !SEAT_CODES.has(code))) {
      for (const g of groups.length > 1 ? groups : add.map(t => [t])) {
        if (!(await this.update(g, []))) return false;
      }
      if (remove.length) return this.update([], remove);
      return true;
    }
    if (add.length) {
      for (const t of add) {
        this.refused.set(t, code);
        this.env.send(this.wanting(t), { t: "refused", topic: t, code });
      }
      return true;
    }
    // Only removals, refused: start over on a new stream.
    this.reopen();
    return false;
  }

  /** Opens a new stream (no `Last-Event-ID`) in place of one the daemon
   * refused to change: at once the first time since the stream last
   * carried every wanted topic, after the backoff while it keeps
   * happening. The tabs are not told the stream is down. */
  private reopen(): void {
    this.streamId = null;
    if (this.failures === 0) { this.failures++; this.connect(); return; }
    this.drop();
    this.retry?.();
    this.retry = after(backoff(this.failures++), () => { this.retry = undefined; if (this.wanted().size) this.connect(); }, RETRY_LABEL);
  }
}
