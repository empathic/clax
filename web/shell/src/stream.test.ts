import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NOT_CLAX, OFFLINE, STREAM_DOWN, connNoticeText } from "./conn-notice";
import { DEAD_MS, EventStream, HIDDEN_MS, type Link, type LinkMaker, NOTICE_MS, type StreamEvent, TOKEN_WAIT_MS, leaderLink, workerLink } from "./stream";
import { ownerBrowser } from "./owner";
import { heard as reached } from "./reach";
import { type HubMsg, PING_MS, type TabMsg } from "./stream-hub";
import { Net } from "./test/fake-net";

const A = "7q3k9mzx2b4t";
const B = "8r4m0nzy3c5v";

/** A link the test drives: what the page sent, and hub messages handed back. */
class FakeLink implements Link {
  msgs: TabMsg[] = [];
  closed = false;
  constructor(public on: (m: HubMsg) => void, public lost: () => void, public pinged = true) {}
  send(m: TabMsg) { this.msgs.push(m); }
  close() { this.closed = true; }
  get topics(): string[] { const t = this.msgs.filter(m => m.t === "topics").at(-1); return t && t.t === "topics" ? t.topics : []; }
}

let links: FakeLink[];
const maker: LinkMaker = async (on, lost) => { const l = new FakeLink(on, lost); links.push(l); return l; };
const page = (type: string, persisted: boolean) => { const e = new Event(type); Object.defineProperty(e, "persisted", { value: persisted }); dispatchEvent(e); };
let visibility: DocumentVisibilityState = "visible";
const setVisibility = (v: DocumentVisibilityState) => { visibility = v; document.dispatchEvent(new Event("visibilitychange")); };
const flush = () => vi.advanceTimersByTimeAsync(0);

let s: EventStream;
beforeEach(() => {
  vi.useFakeTimers();
  links = [];
  visibility = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 403 })));
  s = new EventStream(window, maker);
});
afterEach(() => {
  s.close();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("EventStream", () => {
  it("holds one link for every watcher, sends the union of their topics once, and routes by topic", async () => {
    const gallery: StreamEvent[] = [];
    const artifact: StreamEvent[] = [];
    s.watch(["gallery"], e => gallery.push(e));
    s.watch([`artifact:${A}`, `presence:${A}`], e => artifact.push(e));
    await flush();
    expect(links).toHaveLength(1);
    expect(links[0].msgs.filter(m => m.t === "topics")).toEqual([{ t: "topics", topics: [`artifact:${A}`, "gallery", `presence:${A}`] }]);
    links[0].on({ t: "live", topics: [`artifact:${A}`, `presence:${A}`] });
    links[0].on({ t: "event", topic: `artifact:${A}`, name: "version", data: { topic: `artifact:${A}`, artifact_id: A, n: 2 } });
    links[0].on({ t: "event", topic: "gallery", name: "version", data: { topic: "gallery", artifact_id: B, n: 3 } });
    links[0].on({ t: "resync", topic: "gallery" });
    expect(artifact).toEqual([{ type: "ready" }, { type: "version", topic: `artifact:${A}`, artifact_id: A, n: 2 }]);
    expect(gallery).toEqual([{ type: "version", topic: "gallery", artifact_id: B, n: 3 }, { type: "resync", topic: "gallery" }]);
  });

  it("changes topics on the same link as views mount and unmount", async () => {
    const offA = s.watch([`artifact:${A}`], () => {});
    await flush();
    const offG = s.watch(["gallery"], () => {});
    offA();
    await flush();
    expect(links).toHaveLength(1);
    expect(links[0].topics).toEqual(["gallery"]);
    offG();
    await flush();
    expect(links[0].topics).toEqual([]);
    expect(links).toHaveLength(1);
  });

  it("leaves the hub after the page has been hidden a while, and joins again (with ready) when it shows", async () => {
    const seen: StreamEvent[] = [];
    s.watch(["gallery"], e => seen.push(e));
    await flush();
    setVisibility("hidden");
    await vi.advanceTimersByTimeAsync(HIDDEN_MS - 100);
    expect(links[0].closed).toBe(false);
    // Leaving, not only dropping its topics: a leader tab hands the
    // connection to a tab that is shown, as a hidden tab may be frozen.
    await vi.advanceTimersByTimeAsync(200);
    expect(links[0].closed).toBe(true);
    setVisibility("visible");
    await flush();
    expect(links).toHaveLength(2);
    expect(links[1].topics).toEqual(["gallery"]);
    links[1].on({ t: "live", topics: ["gallery"] });
    expect(seen).toEqual([{ type: "ready" }]);
  });

  it("keeps background topics while the page is hidden", async () => {
    const seen: StreamEvent[] = [];
    s.watch(["gallery"], e => seen.push(e));
    s.watch(["questions", "inbox"], () => {}, { background: true });
    await flush();
    expect(links[0].topics).toEqual(["gallery", "inbox", "questions"]);
    setVisibility("hidden");
    await vi.advanceTimersByTimeAsync(HIDDEN_MS);
    // It stays with the hub, holding only the background topics.
    expect(links[0].closed).toBe(false);
    expect(links[0].topics).toEqual(["inbox", "questions"]);
    setVisibility("visible");
    await flush();
    expect(links).toHaveLength(1);
    expect(links[0].topics).toEqual(["gallery", "inbox", "questions"]);
    links[0].on({ t: "live", topics: ["gallery"] });
    expect(seen).toEqual([{ type: "ready" }]);
    // Hidden for good, it leaves all the same.
    page("pagehide", false);
    expect(links[0].closed).toBe(true);
  });

  it("hands a leader link on when hidden, rejoining with its background topics", async () => {
    const made: FakeLink[] = [];
    const leaders: LinkMaker = async (on, lost) => { const l = Object.assign(new FakeLink(on, lost), { leader: true }); made.push(l); return l; };
    const t = new EventStream(window, leaders);
    t.watch(["gallery"], () => {});
    t.watch(["questions", "inbox"], () => {}, { background: true });
    await flush();
    setVisibility("hidden");
    await vi.advanceTimersByTimeAsync(HIDDEN_MS);
    // It left the leader's hub, so a shown tab takes the connection over,
    // and joined again holding only the background topics.
    expect(made[0].closed).toBe(true);
    expect(made).toHaveLength(2);
    expect(made[1].topics).toEqual(["inbox", "questions"]);
    t.close();
  });

  it("reports focus to the hub when it joins and as it changes", async () => {
    let focused = true;
    vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
    s.watch(["inbox"], () => {}, { background: true });
    await flush();
    const focusMsgs = () => links[0].msgs.filter(m => m.t === "focus");
    expect(focusMsgs()).toEqual([{ t: "focus", focused: true }]);
    focused = false;
    dispatchEvent(new Event("blur"));
    focused = true;
    dispatchEvent(new Event("focus"));
    // Hidden counts as not focused, whatever the document says.
    setVisibility("hidden");
    // No change, nothing sent.
    dispatchEvent(new Event("blur"));
    expect(focusMsgs()).toEqual([{ t: "focus", focused: true }, { t: "focus", focused: false }, { t: "focus", focused: true }, { t: "focus", focused: false }]);
  });

  it("hands the hub's notify requests to its handlers", async () => {
    const got: Record<string, unknown>[] = [];
    const off = s.onNotify(d => got.push(d));
    s.watch(["inbox"], () => {}, { background: true });
    await flush();
    links[0].on({ t: "notify", data: { topic: "inbox", item: { id: "I1" }, unread: 1 } });
    off();
    links[0].on({ t: "notify", data: { topic: "inbox", item: { id: "I2" }, unread: 2 } });
    expect(got).toEqual([{ topic: "inbox", item: { id: "I1" }, unread: 1 }]);
  });

  it("knows a browser of the owner's by the token being served: a refusal is no, a failure is asked again", async () => {
    let answers: (number | "down")[] = ["down", 500, 200];
    vi.stubGlobal("fetch", vi.fn(async () => { const a = answers.shift(); if (a === "down") throw new TypeError("network"); return new Response(JSON.stringify({ token: "t" }), { status: a }); }));
    const yes = ownerBrowser();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(await yes).toBe(true);
    answers = [403, 403];
    vi.resetModules();
    const fresh = await import("./owner");
    const no = fresh.ownerBrowser();
    await vi.advanceTimersByTimeAsync(0);
    expect(await no).toBe(false);
  });

  it("knows a browser with an inbox: a connected person's by its viewer, with no other request; else the owner's by the token", async () => {
    const asked: string[] = [];
    let token = 403;
    vi.stubGlobal("fetch", vi.fn(async (url: string) => { asked.push(url); return new Response(JSON.stringify({ token: "t" }), { status: token }); }));
    vi.resetModules();
    const { inboxBrowser } = await import("./owner");
    // A connected person's: no request at all.
    expect(await inboxBrowser(Promise.resolve({ person: true }))).toBe(true);
    expect(asked).toEqual([]);
    // A revoked person's, and a LAN viewer's: the token refused; never a look at the inbox.
    const revoked = inboxBrowser(Promise.resolve({ person: true, person_revoked_at: "2026-10-01T00:00:00Z" }));
    await vi.advanceTimersByTimeAsync(0);
    expect(await revoked).toBe(false);
    vi.resetModules();
    const viewer = (await import("./owner")).inboxBrowser(Promise.resolve({}));
    await vi.advanceTimersByTimeAsync(0);
    expect(await viewer).toBe(false);
    expect(asked.every(u => u === "/api/token")).toBe(true);
    // The owner's: the token; a viewer lookup that failed changes nothing.
    token = 200;
    vi.resetModules();
    const owner = (await import("./owner")).inboxBrowser(Promise.reject(new Error("down")));
    await vi.advanceTimersByTimeAsync(0);
    expect(await owner).toBe(true);
  });

  it("keeps its topics through a short hide", async () => {
    s.watch(["gallery"], () => {});
    await flush();
    setVisibility("hidden");
    await vi.advanceTimersByTimeAsync(HIDDEN_MS / 2);
    setVisibility("visible");
    await vi.advanceTimersByTimeAsync(HIDDEN_MS);
    expect(links[0].msgs.filter(m => m.t === "topics")).toHaveLength(1);
  });

  it("shows the notice while the hub says the stream is down, and says when it is back", async () => {
    const seen: StreamEvent[] = [];
    s.watch(["gallery"], e => seen.push(e));
    await flush();
    links[0].on({ t: "status", up: false });
    expect(seen).toEqual([{ type: "stream_down" }]);
    expect(connNoticeText()).toBeNull();
    await vi.advanceTimersByTimeAsync(NOTICE_MS);
    expect(connNoticeText()).toBe(STREAM_DOWN);
    links[0].on({ t: "status", up: true });
    expect(seen).toEqual([{ type: "stream_down" }, { type: "stream_up" }]);
    expect(connNoticeText()).toBeNull();
  });

  it("once a request hears Clax again, words the stream as the stream alone and asks the hub to reconnect now", async () => {
    s.watch(["gallery"], () => {});
    await flush();
    links[0].on({ t: "status", up: false, why: "unreachable" });
    await vi.advanceTimersByTimeAsync(NOTICE_MS);
    expect(connNoticeText()).not.toBe(STREAM_DOWN);
    reached(null);
    expect(connNoticeText()).toBe(STREAM_DOWN);
    expect(links[0].msgs.filter(m => m.t === "wake")).toHaveLength(1);
    // Asked once: a later answer asks nothing more.
    reached(null);
    expect(links[0].msgs.filter(m => m.t === "wake")).toHaveLength(1);
    links[0].on({ t: "status", up: true });
    expect(connNoticeText()).toBeNull();
  });

  it("leaves a shared worker that cannot reach Clax while the page can, and joins another hub at once", async () => {
    const made: FakeLink[] = [];
    const shared: LinkMaker = async (on, lost) => { const l = Object.assign(new FakeLink(on, lost), { shared: true }); made.push(l); return l; };
    const asked: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      asked.push(url);
      return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
    }));
    const t = new EventStream(window, shared);
    t.watch(["gallery"], () => {});
    await flush();
    expect(made).toHaveLength(1);
    // Every fetch of the worker's fails, so its hub says Clax cannot be
    // reached; the page asks Clax itself, which answers.
    made[0].on({ t: "status", up: false, why: "unreachable" });
    await flush();
    expect(asked).toContain("/healthz");
    expect(made[0].closed).toBe(true);
    await flush();
    expect(made).toHaveLength(2);
    expect(made[1].topics).toEqual(["gallery"]);
    made[1].on({ t: "live", topics: ["gallery"] });
    await vi.advanceTimersByTimeAsync(NOTICE_MS);
    expect(connNoticeText()).toBeNull();
    t.close();
  });

  it("keeps a shared worker whose hub was up, or that Clax does not answer the page either", async () => {
    const made: FakeLink[] = [];
    const shared: LinkMaker = async (on, lost) => { const l = Object.assign(new FakeLink(on, lost), { shared: true }); made.push(l); return l; };
    let up = true;
    vi.stubGlobal("fetch", vi.fn(async () => {
      if (!up) throw new TypeError("network");
      return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
    }));
    const t = new EventStream(window, shared);
    t.watch(["gallery"], () => {});
    await flush();
    // Up once: a later outage is the stream's, which the hub rides out.
    made[0].on({ t: "live", topics: ["gallery"] });
    made[0].on({ t: "status", up: false, why: "unreachable" });
    await flush();
    expect(made[0].closed).toBe(false);
    t.close();
    // Never up, and the page cannot reach Clax either: Clax is down.
    up = false;
    const u = new EventStream(window, shared);
    u.watch(["gallery"], () => {});
    await flush();
    made[1].on({ t: "status", up: false, why: "unreachable" });
    await flush();
    expect(made[1].closed).toBe(false);
    expect(made).toHaveLength(2);
    u.close();
  });

  it("says why the stream is down in the words a failed request would, when the hub can tell", async () => {
    s.watch(["gallery"], () => {});
    await flush();
    links[0].on({ t: "status", up: false, why: "not_clax" });
    await vi.advanceTimersByTimeAsync(NOTICE_MS);
    expect(connNoticeText()).toBe(NOT_CLAX);
    links[0].on({ t: "status", up: false, why: "offline" });
    expect(connNoticeText()).toBe(OFFLINE);
    links[0].on({ t: "status", up: false });
    expect(connNoticeText()).toBe(STREAM_DOWN);
    links[0].on({ t: "status", up: true });
    expect(connNoticeText()).toBeNull();
  });

  it("leaves the hub as the page is hidden for good, and joins again from the back/forward cache", async () => {
    s.watch(["gallery"], () => {});
    await flush();
    page("pagehide", true);
    expect(links[0].closed).toBe(true);
    page("pageshow", true);
    await flush();
    expect(links).toHaveLength(2);
    expect(links[1].topics).toEqual(["gallery"]);
  });

  it("counts a silent hub dead, shows the notice, and joins a new one", async () => {
    const seen: StreamEvent[] = [];
    s.watch(["gallery"], e => seen.push(e));
    await flush();
    await vi.advanceTimersByTimeAsync(DEAD_MS + DEAD_MS / 3);
    expect(links[0].closed).toBe(true);
    expect(links).toHaveLength(2);
    expect(links[1].topics).toEqual(["gallery"]);
    expect(seen).toEqual([{ type: "stream_down" }]);
    await vi.advanceTimersByTimeAsync(NOTICE_MS);
    expect(connNoticeText()).toBe(STREAM_DOWN);
    links[1].on({ t: "live", topics: ["gallery"] });
    expect(connNoticeText()).toBeNull();
    expect(seen.at(-1)).toEqual({ type: "ready" });
  });

  it("keeps no timer and shows no notice once nothing watches it, even when its hub is lost", async () => {
    const off = s.watch(["gallery"], () => {});
    await flush();
    // Lost while watched: a notice and a new hub are on their way...
    links[0].lost();
    off();
    await flush();
    // ...and stop with the last watcher, whose view is gone.
    expect(s.open).toBe(false);
    await vi.advanceTimersByTimeAsync(NOTICE_MS * 2);
    expect(connNoticeText()).toBeNull();
    // Lost with no watcher: nothing is scheduled for no one.
    const off2 = s.watch(["gallery"], () => {});
    await flush();
    off2();
    await flush();
    links.at(-1)!.lost();
    expect(s.open).toBe(false);
    await vi.advanceTimersByTimeAsync(NOTICE_MS * 2);
    expect(connNoticeText()).toBeNull();
  });

  it("joins a new hub at once when the link says the hub is gone", async () => {
    s.watch(["gallery"], () => {});
    await flush();
    links[0].lost();
    await flush();
    expect(links).toHaveLength(2);
    expect(links[1].topics).toEqual(["gallery"]);
  });
  it("asks for a new stream once it has a link, when the viewer changed before it had one", async () => {
    s.watch(["gallery"], () => {});
    // The viewer changes while the link is still being made: the hub it
    // joins may hold a stream opened for the old viewer.
    s.reconnect();
    await flush();
    expect(links[0].msgs.filter(m => m.t === "reconnect")).toHaveLength(1);
    s.reconnect();
    expect(links[0].msgs.filter(m => m.t === "reconnect")).toHaveLength(2);
  });

  it("carries the caller on a reconnect asked before the link", async () => {
    s.reconnect("u_1true");
    s.watch(["gallery"], () => {});
    await flush();
    expect(links[0].msgs.filter(m => m.t === "reconnect")).toEqual([{ t: "reconnect", caller: "u_1true" }]);
  });

  it("answers the hub's pings, so a hub without Web Locks keeps it", async () => {
    s.watch(["gallery"], () => {});
    await flush();
    links[0].on({ t: "ping" });
    expect(links[0].msgs.filter(m => m.t === "ping")).toHaveLength(1);
  });

  it("backs off while hubs keep failing before saying anything", async () => {
    const failing: LinkMaker = async (on, lost) => {
      const l = new FakeLink(on, lost);
      links.push(l);
      setTimeout(() => l.lost(), 0);
      return l;
    };
    const f = new EventStream(window, failing);
    f.watch(["gallery"], () => {});
    await vi.advanceTimersByTimeAsync(2000);
    expect(links.length).toBeGreaterThan(1);
    expect(links.length).toBeLessThanOrEqual(5);
    f.close();
  });

  it("makes no link for a page that left while it waited for its token, so none is open in the back/forward cache", async () => {
    s.watch(["gallery"], () => {});
    // The watch's sync runs first and starts the link, which waits on the
    // token request (answered: one more turn); the page leaves before that.
    await Promise.resolve();
    page("pagehide", true);
    await vi.advanceTimersByTimeAsync(TOKEN_WAIT_MS + 1000);
    expect(links).toHaveLength(0);
    page("pageshow", true);
    await vi.advanceTimersByTimeAsync(TOKEN_WAIT_MS + 1000);
    expect(links).toHaveLength(1);
    expect(links[0].topics).toEqual(["gallery"]);
  });

  it("opens the shared worker's port only once it holds its tab's lock, in the task that hands the link over", async () => {
    let made = 0;
    class Worker {
      port = { onmessage: null, postMessage() {}, start() {}, close() {}, addEventListener() {} };
      constructor() { made++; }
      addEventListener() {}
    }
    vi.stubGlobal("SharedWorker", Worker);
    let grant!: () => void;
    const locks = { request: (_name: string, cb: () => Promise<void>) => new Promise<void>(r => { grant = () => { void cb(); r(); }; }) };
    const had = Object.getOwnPropertyDescriptor(navigator, "locks");
    Object.defineProperty(navigator, "locks", { configurable: true, value: locks });
    try {
      let linked = false;
      void workerLink(() => {}, () => {}).then(l => { linked = true; l.close(); });
      await flush();
      expect(made).toBe(0);
      grant();
      await flush();
      expect([made, linked]).toEqual([1, true]);
    } finally {
      if (had) Object.defineProperty(navigator, "locks", had);
      else delete (navigator as { locks?: unknown }).locks;
    }
  });

  it("stops asking for the shared worker once it failed before answering", async () => {
    let made = 0;
    class BrokenWorker {
      port = { onmessage: null, postMessage() {}, start() {}, close() {}, addEventListener() {} };
      private onError: (() => void) | null = null;
      constructor() { made++; setTimeout(() => this.onError?.(), 0); }
      addEventListener(type: string, cb: () => void) { if (type === "error") this.onError = cb; }
    }
    vi.stubGlobal("SharedWorker", BrokenWorker);
    // A fresh module: an earlier test cuts a shared worker off, which the module keeps for the page's life.
    vi.resetModules();
    const { EventStream: Fresh } = await import("./stream");
    const w = new Fresh(window);
    w.watch(["gallery"], () => {});
    await vi.advanceTimersByTimeAsync(TOKEN_WAIT_MS + 5000);
    expect(made).toBe(1);
    w.close();
  });
});

describe("in the Clax app", () => {
  afterEach(() => { delete (window as { claxTransport?: unknown }).claxTransport; });

  it("runs the hub in the page on the app's transport: no shared worker, and no notice through a long silence", async () => {
    let workers = 0;
    vi.stubGlobal("SharedWorker", vi.fn(() => { workers++; throw new Error("no worker in the app"); }));
    const net = new Net();
    vi.stubGlobal("fetch", net.fetch);
    // What `installTransport` leaves on a shell document in the app.
    Object.defineProperty(window, "claxTransport", { configurable: true, value: Object.freeze({ embed: { transport: "host", shell: "https://app.clax.invalid", content: "https://{id}.c.clax.invalid" } }) });
    const w = new EventStream(window);
    const heard: StreamEvent[] = [];
    w.watch([`artifact:${A}`], e => heard.push(e));
    await flush();
    expect(net.conns).toHaveLength(1);
    net.ready(net.conns[0], "0123456789abcdef0123456789abcdef");
    await flush();
    net.event(net.conns[0], "0123456789abcdef0123456789abcdef", 3, `artifact:${A}`, "version", { n: 2 });
    await flush();
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(workers).toBe(0);
    expect(net.conns).toHaveLength(1);
    expect(heard.map(e => e.type)).toEqual(["ready", "version"]);
    expect(connNoticeText()).toBeNull();
    w.close();
  });

  it("keeps the page's topics through a suspension longer than a tab's expiry", async () => {
    const net = new Net();
    vi.stubGlobal("fetch", net.fetch);
    Object.defineProperty(window, "claxTransport", { configurable: true, value: Object.freeze({ embed: { transport: "host", shell: "https://app.clax.invalid", content: "https://{id}.c.clax.invalid" } }) });
    const w = new EventStream(window);
    w.watch(["gallery"], () => {});
    await flush();
    net.ready(net.conns[0], "0123456789abcdef0123456789abcdef");
    await flush();
    await vi.advanceTimersByTimeAsync(30_000);
    // The WebView was suspended: no timer ran while the clock moved on.
    vi.setSystemTime(Date.now() + 10 * 60_000);
    await vi.advanceTimersByTimeAsync(PING_MS + 5000);
    expect(net.conns).toHaveLength(1);
    expect(net.conns[0].aborted).toBe(false);
    w.close();
  });
});

/** Web Locks in one realm: a request waits until the name is free. */
class Locks {
  held = new Set<string>();
  queue = new Map<string, (() => void)[]>();
  request(name: string, cb: () => unknown): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const run = () => {
        this.held.add(name);
        Promise.resolve().then(cb).then(resolve, reject).finally(() => {
          this.held.delete(name);
          this.queue.get(name)?.shift()?.();
        });
      };
      if (this.held.has(name)) this.queue.set(name, [...(this.queue.get(name) ?? []), run]);
      else run();
    });
  }
}

/** BroadcastChannel in one realm: delivered to every other channel of the name. */
class Channel {
  static all = new Set<Channel>();
  onmessage: ((e: { data: unknown }) => void) | null = null;
  constructor(public name: string) { Channel.all.add(this); }
  postMessage(m: unknown) {
    const data = structuredClone(m);
    for (const c of Channel.all) if (c !== this && c.name === this.name) queueMicrotask(() => c.onmessage?.({ data }));
  }
  close() { Channel.all.delete(this); }
}

describe("the leader fallback", () => {
  let net: Net;
  beforeEach(() => {
    net = new Net();
    Channel.all.clear();
    vi.stubGlobal("BroadcastChannel", Channel);
    vi.stubGlobal("fetch", net.fetch);
    Object.defineProperty(navigator, "locks", { configurable: true, value: new Locks() });
  });
  afterEach(() => { Object.defineProperty(navigator, "locks", { configurable: true, value: undefined }); });

  it("elects one tab to hold the connection for all, routes to the others, and hands over when it leaves", async () => {
    const heard: HubMsg[][] = [[], [], []];
    const tabs = await Promise.all(heard.map(h => leaderLink(m => h.push(m), () => {})));
    tabs[0].send({ t: "topics", topics: ["gallery"] });
    tabs[1].send({ t: "topics", topics: [`artifact:${A}`] });
    tabs[2].send({ t: "topics", topics: [`artifact:${A}`, "gallery"] });
    await flush();
    expect(net.conns).toHaveLength(1);
    net.ready(net.conns[0], "0123456789abcdef0123456789abcdef");
    await flush();
    net.event(net.conns[0], "0123456789abcdef0123456789abcdef", 1, `artifact:${A}`, "version", { artifact_id: A, n: 2 });
    await flush();
    const events = heard.map(h => h.filter(m => m.t === "event").length);
    expect(events).toEqual([0, 1, 1]);
    expect(heard.map(h => h.some(m => m.t === "live"))).toEqual([true, true, true]);
    // The leader leaves: the next in line opens the connection, and every
    // remaining tab's topics come with it.
    tabs[0].close();
    await flush();
    expect(net.open).toHaveLength(1);
    expect(net.conns).toHaveLength(2);
    net.ready(net.open[0], "fedcba9876543210fedcba9876543210");
    await flush();
    expect(new Set(net.posts.at(-1)!.body.subscribe)).toEqual(new Set([`artifact:${A}`, "gallery"]));
    tabs[1].close();
    tabs[2].close();
  });
});
