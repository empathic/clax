// The shell's stream hub: `Hub` (stream-hub.ts) with each clax's own stream.
// A server whose `ready` names `clax_stream` (an address with `{id}` for an
// artifact's ID: a hosted Worker, to a browser session) carries each clax's
// topics (`claxOf`) on that clax's own stream: this hub then holds one more
// hub per clax the tabs watch (`claxHubs`), each opening that address and
// subscribing at `<address>/<stream>` exactly as this one does at
// `/api/stream`, which keeps every other topic; each tab's topics are split
// between them. The tabs hear one `status` for all of them: down while this
// hub's stream or any clax's own is down (with why, this hub's first), up
// once every one is up again; each hub retries on its own backoff, and a
// tab's `wake` reaches every one. A clax's hub asks for no notification. A
// server whose `ready` names none (the local daemon) carries every topic on
// `/api/stream`, and the clax's hubs are emptied. The extension's worker,
// whose streams no server names one for, uses `Hub` alone.
//
// Each clax's own stream carries a ticket (ticket.ts), which a hosted
// Worker needs to send it to the clax's shell object: its stream request
// and each subscription wait for one that lives a while yet, so a reopen
// after a ticket expired carries a new one; with none to be had (a local
// daemon, no session) they go without. A tab's `reconnect` (the caller
// changed) drops the ticket held.
import { Hub, type HubEnv, type HubStats, type TabMsg } from "./stream-hub";
import { type Tickets, ticketSource, ticketed, withTicket } from "./ticket";
import type { Trouble } from "./trouble";

/** A clax's own topics, which its own stream carries where the server says so. */
const CLAX_TOPIC = /^(?:artifact|presence|working|docs):([0-9a-z]{12})$/;

/** The clax whose own stream carries `topic`, or null for one `/api/stream` keeps. */
export function claxOf(topic: string): string | null {
  return CLAX_TOPIC.exec(topic)?.[1] ?? null;
}

/** The statuses of a clax's own stream that say it is gone for this
 * caller (deleted, or no longer theirs to read), with the code its topics
 * are refused with, as the instance's stream refused a topic of an
 * artifact the caller cannot read. */
const GONE: ReadonlyMap<number, string> = new Map([[401, "unauthorized"], [403, "forbidden"], [404, "not_found"], [410, "not_found"]]);

/** What a clax's own stream request fails with for a `GONE` answer. */
class Gone extends Error {
  constructor(readonly status: number) { super(`the clax's stream answered ${status}`); }
}

/** One clax's own stream (`path`, the clax's address): opened as a
 * WebSocket at once when the parent's stream is (`socket`); its status is
 * told to its parent whether or not a tab of its own is left, for the
 * parent's to speak for it. Once its stream is `GONE` its topics are
 * refused and nothing is retried until a tab asks again; a stream that was
 * up and dropped is opened again at once, once, before any outage is told
 * (its object closes it to say the clax is gone); and once it closed for
 * want of topics, its parent lets it go (`idle`). */
class ClaxHub extends Hub {
  /** The ticket the stream's requests carry, as `fresh` last got it. */
  private ticket: string | null = null;

  constructor(env: HubEnv, private readonly path: string, socket: boolean, private readonly idle: () => void, private readonly tickets: Tickets) {
    super(env);
    this.socketMode = socket;
  }

  protected override fresh(): Promise<void> {
    return this.tickets.get().then(t => { this.ticket = t; });
  }

  protected override proven(h: Record<string, string> = {}): Record<string, string> {
    return ticketed(super.proven(h), this.ticket);
  }

  protected override socketAt(url: string): string { return withTicket(url, this.ticket); }

  protected override streamPath(): string { return this.path; }

  protected override tells(): boolean { return true; }

  protected override refusal(status: number): Error | null {
    return GONE.has(status) ? new Gone(status) : null;
  }

  /** A socket refused before it opened says no status: the plain request
   * does (426 while the clax is there, `GONE` once not). */
  protected override async unopened(): Promise<Error> {
    try {
      const res = await this.fetch(this.url(this.path), { headers: this.proven(), cache: "no-store", credentials: "same-origin" });
      res.body?.cancel().catch(() => {});
      return GONE.has(res.status) ? new Gone(res.status) : new Error("the stream failed");
    } catch (e) {
      return e instanceof Error ? e : new Error("the stream failed");
    }
  }

  protected override fail(why: Trouble | null = null, e?: unknown): void {
    if (e instanceof Gone) { this.drop(); this.gone(e.status); return; }
    if (this.up && !this.toldDown && this.failures === 0 && this.wanted().size) {
      this.failures++;
      this.connect();
      return;
    }
    super.fail(why, e);
  }

  /** Every topic wanted here is refused with `status`'s code until a tab
   * asks again (`retry`) or wants another; no outage is told. */
  private gone(status: number): void {
    this.halt();
    this.streamId = null;
    this.server.clear();
    const code = GONE.get(status) ?? "not_found";
    for (const t of this.wanted()) {
      this.refused.set(t, code);
      for (const c of this.clients.values()) c.live.delete(t);
      this.env.send(this.wanting(t), { t: "refused", topic: t, code });
    }
    this.unwanted();
  }

  protected override closeIdle(): void {
    super.closeIdle();
    this.idle();
  }

  /** No tab wanting it is no outage: the parent's status no longer waits on it. */
  protected override unwanted(): void {
    if (!this.toldDown) return;
    this.toldDown = false;
    this.downWhy = null;
    this.tellStatus();
  }
}

export class ClaxenHub extends Hub {
  /** The address of each clax's own stream, as the stream's `ready` named
   * it (`{id}` the artifact's ID), or null: `/api/stream` carries every topic. */
  private claxAt: string | null = null;
  /** The hub of each clax's own stream, by artifact ID. */
  private readonly claxHubs = new Map<string, ClaxHub>();
  /** Each clax's own hub whose stream is down, with why when it could tell. */
  private readonly claxDown = new Map<string, Trouble | null>();
  /** The tickets every clax's own hub's requests carry. */
  private readonly tickets = ticketSource(this.fetch, this.env.base);

  override stats(): HubStats {
    const st = super.stats();
    for (const [aid, h] of this.claxHubs) {
      const c = h.stats();
      if (c.topics.length || c.connected) st.claxen[aid] = { topics: c.topics, connected: c.connected, up: c.up, stream: c.stream };
    }
    return st;
  }

  /** What each clax's own hub must hear of the tab too. */
  protected override heard(id: string, msg: TabMsg): void {
    if (msg.t === "reconnect") this.tickets.forget();
    if (msg.t === "reconnect" || msg.t === "wake" || msg.t === "retry" || (msg.t === "hello" && msg.proof)) {
      const tell: TabMsg = msg.t === "hello" ? { t: "hello", proof: msg.proof } : msg;
      for (const h of this.claxHubs.values()) h.receive(id, tell);
    }
  }

  protected override left(id: string): void {
    for (const h of this.claxHubs.values()) h.detach(id);
  }

  protected override closing(): void {
    const hubs = [...this.claxHubs.values()];
    this.claxHubs.clear();
    for (const h of hubs) h.close();
    this.claxDown.clear();
  }

  protected override routed(topic: string): string | null {
    return this.claxAt === null ? null : claxOf(topic);
  }

  /** Where each clax's own topics are carried, as this server says. */
  protected override heardReady(data: Record<string, unknown>): void {
    const at = typeof data.clax_stream === "string" && data.clax_stream.includes("{id}") ? data.clax_stream : null;
    if (at !== this.claxAt) { this.claxAt = at; this.route(); }
  }

  protected override othersDown(): { down: boolean; why: Trouble | null } {
    return { down: this.claxDown.size > 0, why: [...this.claxDown.values()].find(w => w !== null) ?? null };
  }

  /** Hands each tab's clax topics to that clax's own hub (none while the
   * server names no clax stream), making one for a clax first watched. */
  protected override route(): void {
    const by = new Map<string, Map<string, string[]>>();
    for (const [id, c] of this.clients) {
      for (const t of c.topics) {
        const aid = this.routed(t);
        if (aid === null) continue;
        const tabs = by.get(aid) ?? new Map<string, string[]>();
        tabs.set(id, [...(tabs.get(id) ?? []), t]);
        by.set(aid, tabs);
      }
    }
    for (const aid of by.keys()) {
      if (this.claxHubs.has(aid) || this.claxAt === null) continue;
      const h: ClaxHub = new ClaxHub({
        ...this.env,
        notify: false,
        watchLock: undefined,
        // Its `status` joins this hub's: the tabs hear one for all.
        send: (ids, msg) => {
          if (msg.t !== "status") { this.env.send(ids, msg); return; }
          if (msg.up) this.claxDown.delete(aid); else this.claxDown.set(aid, msg.why ?? null);
          this.tellStatus();
        },
      }, this.claxAt.replace("{id}", aid), this.socketMode, () => this.letGo(aid, h), this.tickets);
      if (this.proof) for (const id of this.clients.keys()) h.receive(id, { t: "hello", proof: this.proof });
      this.claxHubs.set(aid, h);
    }
    for (const [aid, h] of this.claxHubs) {
      const tabs = by.get(aid);
      for (const id of this.clients.keys()) {
        const topics = tabs?.get(id) ?? [];
        if (topics.length || h.holds(id)) h.receive(id, { t: "topics", topics });
      }
      // No tab holds a topic there, and no connection is open: let go.
      if (!h.stats().connected && ![...this.clients.keys()].some(id => h.holds(id))) this.letGo(aid, h);
    }
  }

  /** Lets clax `aid`'s own hub `h` go, with any outage it told. */
  private letGo(aid: string, h: ClaxHub): void {
    if (this.claxHubs.get(aid) !== h) return;
    this.claxHubs.delete(aid);
    h.close();
    if (this.claxDown.delete(aid)) this.tellStatus();
  }
}
