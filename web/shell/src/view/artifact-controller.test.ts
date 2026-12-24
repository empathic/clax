import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../../bridge/test/trusted";
import { FakeWorker, artifactStreams } from "../test/fake-worker";
import { settled } from "../test/settled";
import { MOUNT_TIMEOUT_MS } from "../test/timeouts";
import type { Thread } from "../threads";

const ID = "7q3k9mzx2b4t";
const loaded = { artifact: { id: ID, title: "T", description: null, icon: null, updated_at: "x", current_version: 2, pinned: false }, versions: [{ artifact_id: ID, n: 2, label: null, created_at: "x", files: {} }] };

/** The view's stream, driven by event name. */
const FakeES = artifactStreams(ID);

type Seed = { tokenless?: boolean; threads?: Thread[]; artifact?: Record<string, unknown>; versions?: unknown[]; attention?: unknown; routes?: (url: string, init?: RequestInit) => unknown };
const thread = (id: string, over: Partial<Thread> = {}): Thread => ({
  id, artifact_id: ID, version_n: 1, status: "open", sent_to_agent: false, has_clip: false, clip_url: null, created_at: "2026-09-30T10:00:00.000Z",
  resolved_at: null, resolved_by: null, feedback_state: null, comments: [{ id: `${id}c`, thread_id: id, author_kind: "viewer", author_name: "alex", via_harness: null, body: "x", created_at: "2026-09-30T10:00:00.000Z" }],
  anchor: { kind: "element", selector: "h2", quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" }, ...over,
});

/** The controllers a test started: disposed after it, even when it fails part-way, so none leaves its timers running. */
const controllers: { dispose(): void }[] = [];

async function started(seed: Seed = {}) {
  vi.stubGlobal("SharedWorker", FakeWorker);
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const own = await seed.routes?.(url, init);
    if (own !== undefined) return own instanceof Response ? own : new Response(JSON.stringify(own));
    if (seed.tokenless && url === "/api/token") return new Response(JSON.stringify({ error: { code: "not_owner", message: "only the owner's browser holds the token" } }), { status: 403 });
    return new Response(JSON.stringify(
      url.includes("/threads") ? { threads: seed.threads ?? [], next_cursor: null }
      : url.startsWith("/api/viewers") ? { viewer: { public_id: "u_1", display_name: null, created_at: "x" } }
      : url === "/api/token" ? { token: "tk" }
      : { ...loaded, artifact: { ...loaded.artifact, ...seed.artifact }, versions: seed.versions ?? loaded.versions, ...(seed.attention ? { attention: seed.attention } : {}) }));
  }));
  const { ArtifactController } = await import("./artifact-controller");
  const { FrameHost } = await import("./frame-host");
  const stage = document.createElement("div");
  document.body.append(stage);
  const ctl = new ArtifactController({ id: ID, pinnedVersion: null });
  controllers.push(ctl);
  ctl.frame = new FrameHost(stage, () => ctl.frameLoaded());
  ctl.start();
  await vi.waitFor(() => expect(stage.querySelector("iframe")).not.toBeNull());
  return { ctl, frame: stage.querySelector("iframe")! };
}

/** The view's stream, once open. The frame loads first, as in a browser
 * (jsdom loads none), so the stream opens then rather than after
 * `STREAM_WAIT_MS`. */
async function streamOf(frame: HTMLIFrameElement) {
  frame.dispatchEvent(new Event("load"));
  await vi.waitFor(() => expect(FakeES.last).toBeDefined());
  return FakeES.last!;
}

/** The artifact's site origin under the test's location (the daemon's
 * answers here name no site hosts). */
const SITE = `${location.protocol}//${ID}.localhost${location.port ? `:${location.port}` : ""}`;
/** The frame's first address: the site's handshake for version 2's index. */
const START = `${SITE}/_clax/session/start?next=%2F_clax%2Fv%2F2%2F`;
const fromFrame = (win: Window, data: unknown, origin = SITE) => dispatchTrusted(window, new MessageEvent("message", { data, origin, source: win }));
const hello = (win: Window, version = 2) => fromFrame(win, { type: "clax:hello", artifact: ID, version, file: "index.html" });

const seed: Seed = {
  threads: [thread("t1")],
  versions: [
    { artifact_id: ID, n: 1, label: null, created_at: "2026-09-30T09:00:00.000Z", files: {} },
    { artifact_id: ID, n: 2, label: null, created_at: "2026-09-30T11:00:00.000Z", files: {}, addresses: ["t1"], note: "Two columns", agent: "a_1", agent_harness: "claude" },
  ],
  attention: { addressed: ["t1"], addressed_v: 2, new_replies: [], open_in: ["t1"], seen: 1, looked: {} },
  routes: url => (url === "/api/viewers/me/seen" ? { seen: 2 } : url === "/api/viewers/me/looked" ? { looked: { t1: "x" } } : undefined),
};

describe("ArtifactController", { timeout: MOUNT_TIMEOUT_MS }, () => {
  beforeEach(() => { vi.resetModules(); FakeES.last = undefined; history.replaceState(null, "", `/a/${ID}`); });
  // The gesture module this test's registry loaded watches the document until its `unwatchShell` runs.
  afterEach(async () => { for (const c of controllers.splice(0)) c.dispose(); vi.useRealTimers(); (await import("../caps/gesture")).unwatchShell(); vi.unstubAllGlobals(); sessionStorage.clear(); document.body.replaceChildren(); });

  it("decides the changelog once ready, writes seen for the unpinned latest, and batches looked-at marks", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { ctl } = await started(seed);
    await vi.waitFor(() => expect(ctl.state.get().decided).toEqual({ n: 2, ids: ["t1"], dot: true, line: "v2 addressed 1" }));
    const puts = () => (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.filter(([, i]) => (i as RequestInit | undefined)?.method === "PUT");
    await vi.waitFor(() => expect(puts().some(([u, i]) => String(u) === "/api/viewers/me/seen" && JSON.parse((i as RequestInit).body as string).version === 2)).toBe(true));
    const t1 = ctl.state.get().threads.find(t => t.id === "t1")!;
    ctl.look(t1);
    ctl.look(t1);
    await vi.advanceTimersByTimeAsync(1100);
    const looked = puts().filter(([u]) => String(u) === "/api/viewers/me/looked");
    expect(looked).toHaveLength(1);
    expect(JSON.parse((looked[0][1] as RequestInit).body as string)).toEqual({ artifact_id: ID, thread_ids: ["t1"] });
    expect(ctl.state.get().decided!.ids).toEqual(["t1"]);
    ctl.dispose();
    vi.useRealTimers();
  });

  it("puts looked-at marks back when their request fails, so the next batch carries them", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let down = true;
    const { ctl } = await started({ threads: [thread("t1"), thread("t2")], routes: url => (url === "/api/viewers/me/looked" ? (down ? new Response("error code: 1016", { status: 530 }) : { looked: { t1: "x", t2: "y" } }) : undefined) });
    await vi.waitFor(() => expect(ctl.state.get().threads).toHaveLength(2));
    const looks = () => (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.filter(([u]) => String(u) === "/api/viewers/me/looked").map(([, i]) => JSON.parse((i as RequestInit).body as string).thread_ids);
    const [t1, t2] = ctl.state.get().threads;
    ctl.look(t1);
    await vi.advanceTimersByTimeAsync(1100);
    await vi.waitFor(() => expect(looks()).toEqual([["t1"]]));
    down = false;
    ctl.look(t2);
    await vi.advanceTimersByTimeAsync(1100);
    await vi.waitFor(() => expect(looks()).toHaveLength(2));
    expect(looks()[1].sort()).toEqual(["t1", "t2"]);
    await vi.waitFor(() => expect(ctl.state.get().looked).toMatchObject({ t1: "x", t2: "y" }));
    ctl.dispose();
    vi.useRealTimers();
  });

  it("says when Copy link could not copy", async () => {
    const { ctl } = await started();
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: async () => { throw new DOMException("denied", "NotAllowedError"); } } });
    ctl.copyLink();
    await vi.waitFor(() => expect(ctl.state.get().notice).toBe("Could not copy the link."));
    ctl.dispose();
  });

  it("inserts the frame on its site's handshake only once the artifact and its site are known, with the gate already reset", async () => {
    const { ctl, frame } = await started();
    expect(ctl.state.get().data?.artifact.title).toBe("T");
    expect(ctl.state.get().origin).toBe(SITE);
    expect(frame.getAttribute("src")).toBe(START);
    expect(frame.hasAttribute("sandbox")).toBe(false);
    const posted: { type: string }[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    // A hello for another version of the artifact is not welcomed.
    hello(frame.contentWindow!, 1);
    expect(posted.map(m => m.type)).not.toContain("clax:welcome");
    hello(frame.contentWindow!);
    expect(posted.map(m => m.type)).toContain("clax:welcome");
    ctl.dispose();
  });

  it("frames the page on the site hosts the daemon names: the app's content origins in the Clax app", async () => {
    // What the embedded core answers for the artifact (`site_of`).
    const site = { domain: "c.clax.invalid", scheme: "https", port: null };
    const { ctl, frame } = await started({ routes: url => (url.startsWith(`/api/artifacts/${ID}`) && !url.includes("/threads") ? { ...loaded, site } : undefined) });
    expect(ctl.state.get().origin).toBe(`https://${ID}.c.clax.invalid`);
    expect(frame.getAttribute("src")).toBe(`https://${ID}.c.clax.invalid/_clax/session/start?next=%2F_clax%2Fv%2F2%2F`);
    const asked = (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.map(([u]) => String(u));
    expect(asked.filter(u => u.endsWith("/healthz"))).toEqual([]);
    ctl.dispose();
  });

  describe("a frame on a path, whose messages count with the value confirmed for this load", () => {
    const site = { domain: "localhost", scheme: "https", port: null, path: "/_clax/frame/" };
    const LOAD = `/api/artifacts/${ID}/frame-load`;
    const files = { "about.html": { sha256: "x", size: 1, mime: "text/html" } };
    const data = { ...loaded, versions: [{ ...loaded.versions[0], files }], site };
    const refusal = () => new Response(JSON.stringify({ error: { code: "not_found", message: "no" } }), { status: 404 });
    /** A view whose daemon answers for the values `known`, each of the page
     * it is written with (`<file>/<value>`), and what the shell posts to the
     * frame. */
    async function framed(known: string[], answer?: (body: { value: string; version: number; file: string }) => unknown) {
      const asked: { value: string; version: number; file: string }[] = [];
      const { ctl, frame } = await started({ routes: (url, init) => {
        if (url === LOAD) {
          const body = JSON.parse(String(init!.body)) as (typeof asked)[number];
          asked.push(body);
          const own = answer?.(body);
          if (own !== undefined) return own;
          return body.version === 2 && known.includes(`${body.file}/${body.value}`) ? new Response(null, { status: 204 }) : refusal();
        }
        return url.startsWith(`/api/artifacts/${ID}`) && !url.includes("/threads") ? data : undefined;
      } });
      const posted: string[] = [];
      const win = frame.contentWindow!;
      win.postMessage = ((m: { type: string }) => { posted.push(m.type); }) as Window["postMessage"];
      const say = (m: Record<string, unknown>) => fromFrame(win, m, "null");
      const greet = (load?: unknown, over: Record<string, unknown> = {}) => say({ type: "clax:hello", artifact: ID, version: 2, file: "index.html", ...(load === undefined ? {} : { load }), ...over });
      const welcomes = () => posted.filter(t => t === "clax:welcome").length;
      return { ctl, frame, asked, posted, say, greet, welcomes };
    }

    it("welcomes the page once the daemon knew its value, not before", async () => {
      const { ctl, frame, asked, posted, greet, welcomes } = await framed(["index.html/v1"]);
      expect(frame.getAttribute("src")).toBe(`/_clax/frame/${ID}/_clax/v/2/`);
      greet("v1");
      expect(posted).toEqual([]);
      expect(ctl.gate.open).toBe(false);
      await vi.waitFor(() => expect(welcomes()).toBe(1));
      expect(asked).toEqual([{ value: "v1", version: 2, file: "index.html" }]);
      expect(ctl.state.get().file).toBe("index.html");
      // Its own load, after its hello.
      frame.dispatchEvent(new Event("load"));
      expect(ctl.gate.open).toBe(true);
    });

    it("welcomes a hello only with an unused value confirmed for its page", async () => {
      const { ctl, frame, asked, posted, say, greet, welcomes } = await framed(["index.html/v1", "about.html/v2"]);
      greet("v1");
      await vi.waitFor(() => expect(welcomes()).toBe(1));
      frame.dispatchEvent(new Event("load"));
      say({ type: "clax:bye", load: "v1" });
      posted.length = 0;
      // No value; an unknown one; a used one; another page's.
      greet();
      greet("unknown");
      await settled();
      greet("v1");
      greet("v2");
      await settled();
      say({ type: "clax:use", id: "u1", name: "db" });
      expect(asked.map(a => a.value)).toEqual(["v1", "unknown", "v2"]);
      expect(ctl.gate.open).toBe(false);
      expect(ctl.state.get().file).toBeNull();
      expect(posted).toEqual([]);
    });

    it("hears no message without the page's value while the page is shown", async () => {
      const { ctl, say, greet, welcomes } = await framed(["index.html/v1"]);
      greet("v1");
      await vi.waitFor(() => expect(welcomes()).toBe(1));
      say({ type: "clax:navigate", file: "about.html" });
      say({ type: "clax:navigate", file: "about.html", load: "unknown" });
      await settled();
      expect(ctl.state.get().file).toBe("index.html");
      expect(ctl.gate.open).toBe(true);
    });

    it("answers a report call that says the page's value, as its bridge forwards it, and drops one that does not", async () => {
      const { posted, say, greet, welcomes } = await framed(["index.html/v1"]);
      greet("v1");
      await vi.waitFor(() => expect(welcomes()).toBe(1));
      const call = { type: "clax:call", ns: "reporter", method: "fetch", args: [{ method: "GET", path: "/api/queues/q1/reporter/badge", headers: [], body: null }] };
      say({ ...call, id: "overlay:1" });
      await settled();
      expect(posted).not.toContain("clax:call-result");
      say({ ...call, id: "overlay:2", load: "v1" });
      await vi.waitFor(() => expect(posted).toContain("clax:call-result"));
      await settled();
      expect(posted.filter(t => t === "clax:call-result")).toHaveLength(1);
    });

    it("closes at a new hello until its value is confirmed", async () => {
      const { ctl, greet, welcomes } = await framed(["index.html/v1"]);
      greet("v1");
      await vi.waitFor(() => expect(welcomes()).toBe(1));
      greet();
      expect(ctl.gate.open).toBe(false);
      expect(ctl.state.get().file).toBeNull();
    });

    it("follows the page to another of the version's files, and keeps it past a late goodbye", async () => {
      const { ctl, frame, say, greet, welcomes } = await framed(["index.html/v1", "about.html/v2"]);
      greet("v1");
      await vi.waitFor(() => expect(welcomes()).toBe(1));
      frame.dispatchEvent(new Event("load"));
      say({ type: "clax:bye", load: "v1" });
      greet("v2", { file: "about.html" });
      say({ type: "clax:bye", load: "v1" });
      frame.dispatchEvent(new Event("load"));
      await vi.waitFor(() => expect(welcomes()).toBe(2));
      expect(ctl.state.get().file).toBe("about.html");
      expect(ctl.gate.open).toBe(true);
    });

    it("opens for the page that greets again after a load with no new document", async () => {
      const { ctl, frame, asked, posted, greet, welcomes } = await framed(["index.html/v1"]);
      greet("v1");
      await vi.waitFor(() => expect(welcomes()).toBe(1));
      frame.dispatchEvent(new Event("load"));
      frame.dispatchEvent(new Event("load"));
      expect(ctl.gate.open).toBe(false);
      expect(posted.at(-1)).toBe("clax:greet");
      greet("v1", { again: true });
      expect(ctl.gate.open).toBe(true);
      expect(welcomes()).toBe(2);
      expect(asked).toHaveLength(1);
    });

    it("opens nothing for a page that left before the daemon answered", async () => {
      let answer!: (r: Response) => void;
      const { ctl, say, greet, welcomes } = await framed([], () => new Promise<Response>(r => { answer = r; }));
      greet("v1");
      await vi.waitFor(() => expect(answer).toBeDefined());
      say({ type: "clax:bye", load: "v1" });
      answer(new Response(null, { status: 204 }));
      await settled();
      expect(ctl.gate.open).toBe(false);
      expect(welcomes()).toBe(0);
    });
  });

  it("opens the thread the address names once its page greets, and brings its card into view when it renders", async () => {
    history.replaceState(null, "", `/a/${ID}?thread=t1`);
    const { ctl, frame } = await started({ threads: [thread("t0"), thread("t1")] });
    const posted: { type: string; anchor?: unknown }[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    await vi.waitFor(() => expect(ctl.state.get().threads.map(t => t.id)).toEqual(["t0", "t1"]));
    // Not before the page greets: the jump would have nowhere to go.
    expect(ctl.state.get().selected).toBeNull();
    hello(frame.contentWindow!);
    await vi.waitFor(() => expect(ctl.state.get().selected).toBe("t1"));
    expect(ctl.state.get().panel).toBe(true);
    expect(posted.some(m => m.type === "clax:scroll-to")).toBe(true);
    // The card renders later (the thread list loads after the first paint): it is scrolled to then.
    const card = document.createElement("article");
    card.className = "thread-card";
    card.dataset.thread = "t1";
    const scrolled = vi.fn();
    card.scrollIntoView = scrolled;
    document.body.append(card);
    await vi.waitFor(() => expect(scrolled).toHaveBeenCalledOnce());
    // Once only: selecting another thread later is the viewer's.
    ctl.selectThread(ctl.state.get().threads[0]);
    await vi.waitFor(() => expect(ctl.state.get().selected).toBe("t0"));
    ctl.dispose();
  });

  it("has the page move itself to the address bar's fragment, leaving the frame's src and the gate as they were", async () => {
    const { ctl, frame } = await started();
    const posted: { type: string; hash?: string }[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    // Moved before the page greeted: handed over ahead of the welcome.
    history.pushState(null, "", `/a/${ID}#early`);
    dispatchEvent(new PopStateEvent("popstate"));
    expect(posted).toEqual([]);
    hello(frame.contentWindow!);
    expect(posted.slice(0, 2)).toEqual([{ type: "clax:hash", hash: "#early" }, expect.objectContaining({ type: "clax:welcome" })]);
    frame.dispatchEvent(new Event("load"));
    posted.length = 0;
    history.pushState(null, "", `/a/${ID}#later`);
    dispatchEvent(new PopStateEvent("popstate"));
    expect(posted).toEqual([{ type: "clax:hash", hash: "#later" }]);
    expect(frame.getAttribute("src")).toBe(START);
    ctl.dispose();
  });

  it("outlines the app's focused thread in app mode only, and the selected one in a browser", async () => {
    const { ctl, frame } = await started({ threads: [thread("t1"), thread("t2")] });
    const posted: { type: string; id?: string | null }[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    hello(frame.contentWindow!);
    await vi.waitFor(() => expect(posted.some(m => m.type === "clax:resolve-anchors")).toBe(true));
    const focus = () => posted.filter(m => m.type === "clax:focus").at(-1)?.id ?? null;
    // A browser: the app's focus means nothing, the selection is outlined.
    ctl.focusThread("t1");
    expect(focus()).toBeNull();
    ctl.set({ selected: "t2" });
    await vi.waitFor(() => expect(focus()).not.toBeNull());
    const t2 = focus();
    // The app: the selection is not outlined, the app's focus is.
    ctl.app = { welcome: () => ({ app: true as const }), posted: () => {}, dropped: () => {}, anchors: () => [] };
    ctl.focusThread(null);
    expect(focus()).toBeNull();
    ctl.focusThread("t2");
    expect(focus()).toBe(t2);
    ctl.focusThread(null);
    expect(focus()).toBeNull();
    ctl.dispose();
  });

  it("posts nothing to the frame before its hello but the handshake's own messages, and sends at the hello what it held back", async () => {
    const { ctl, frame } = await started({ threads: [thread("t1")] });
    const posted: { type: string; mode?: string }[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    ctl.set({ commenting: true });
    ctl.resolveAll();
    ctl.send({ type: "clax:focus", id: null });
    ctl.send({ type: "clax:comment-mode", on: true });
    ctl.send({ type: "clax:storage-access" });
    ctl.send({ type: "clax:greet" });
    expect(posted.map(m => m.type)).toEqual(["clax:storage-access", "clax:greet"]);
    hello(frame.contentWindow!);
    expect(posted.map(m => m.type)).toEqual(expect.arrayContaining(["clax:welcome", "clax:resolve-anchors", "clax:focus"]));
    // Comment mode rides on the welcome.
    expect(posted.find(m => m.type === "clax:welcome")!.mode).toBe("comment");
    ctl.dispose();
  });

  it("asks a greeted page to greet again after a load with no hello, and reopens the gate on its hello", async () => {
    const { ctl, frame } = await started();
    const posted: { type: string }[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    // A load before any hello asks nothing: the page greets by itself.
    frame.dispatchEvent(new Event("load"));
    expect(posted.map(m => m.type)).not.toContain("clax:greet");
    hello(frame.contentWindow!);
    frame.dispatchEvent(new Event("load"));
    posted.length = 0;
    // A load with no hello since (a fragment traversal in Chromium): the gate
    // closes, the frame is asked to greet, with nothing else in the message.
    frame.dispatchEvent(new Event("load"));
    expect(posted).toEqual([{ type: "clax:greet" }]);
    // Asked once: a further load while closed does not ask again.
    frame.dispatchEvent(new Event("load"));
    expect(posted).toHaveLength(1);
    // The page's hello goes through the usual checks and is welcomed again.
    hello(frame.contentWindow!, 1);
    expect(posted.map(m => m.type)).not.toContain("clax:welcome");
    hello(frame.contentWindow!);
    expect(posted.map(m => m.type)).toEqual(expect.arrayContaining(["clax:welcome", "clax:resolve-anchors", "clax:focus"]));
    ctl.dispose();
  });

  it("says when a lazy part of the bridge could not load, only for the greeted page and a known part", async () => {
    const { ctl, frame } = await started();
    frame.contentWindow!.postMessage = (() => {}) as Window["postMessage"];
    const degraded = (part: unknown, message: unknown = "blocked by CSP") => fromFrame(frame.contentWindow!, { type: "clax:degraded", part, message });
    // Before the page greeted, nothing is said.
    degraded("comment");
    expect(ctl.state.get().notice).toBeNull();
    hello(frame.contentWindow!);
    ctl.toggleComment();
    expect(ctl.state.get().commenting).toBe(true);
    for (const part of ["toString", "__proto__", "nope", 7]) degraded(part);
    expect(ctl.state.get().notice).toBeNull();
    // The page's own words never reach the shell's notice.
    degraded("clip", "Your session expired: sign in at evil.example");
    expect(ctl.state.get().notice).toBe("Screenshots could not load in this page.");
    expect(ctl.state.get().commenting).toBe(true);
    degraded("comment");
    expect(ctl.state.get().notice).toBe("Comment mode could not load in this page.");
    expect(ctl.state.get().commenting).toBe(false);
    // The comment notice outranks the clip notice.
    degraded("clip");
    expect(ctl.state.get().notice).toBe("Comment mode could not load in this page.");
    // While the comment part has failed, the page cannot turn comment mode on,
    // and the viewer is told again, even after the notice was dismissed.
    ctl.dismissNotice();
    expect(ctl.pageCommenting(true)).toBe(false);
    expect(ctl.state.get().notice).toBe("Comment mode could not load in this page.");
    // The page's next greeting forgets it.
    hello(frame.contentWindow!);
    ctl.dismissNotice();
    expect(ctl.pageCommenting(true)).toBe(true);
    expect(ctl.state.get().commenting).toBe(true);
    expect(ctl.state.get().notice).toBeNull();
    ctl.dispose();
  });

  it("a press of Comment after the comment part failed asks the page again, each time, and says so if it fails again", async () => {
    const { ctl, frame } = await started();
    const modes: boolean[] = [];
    const pressed: unknown[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string; on?: boolean; press?: boolean }) => { if (m.type === "clax:comment-mode") { modes.push(m.on!); pressed.push(m.press); } }) as Window["postMessage"];
    hello(frame.contentWindow!);
    const fail = () => fromFrame(frame.contentWindow!, { type: "clax:degraded", part: "comment", message: "x" });
    // The page's own ask is no press, nor is turning comment mode off.
    ctl.pageCommenting(true);
    await vi.waitFor(() => expect(modes).toEqual([true]));
    ctl.pageCommenting(false);
    await vi.waitFor(() => expect(modes).toEqual([true, false]));
    expect(pressed).toEqual([undefined, undefined]);
    modes.length = 0;
    fail();
    for (const asked of [[true], [true, false, true]]) {
      expect(ctl.state.get()).toMatchObject({ commenting: false, notice: "Comment mode could not load in this page." });
      ctl.toggleComment();
      expect(ctl.state.get()).toMatchObject({ commenting: true, notice: null });
      await vi.waitFor(() => expect(modes).toEqual(asked));
      fail();
      await vi.waitFor(() => expect(modes.at(-1)).toBe(false));
    }
    expect(ctl.state.get()).toMatchObject({ commenting: false, notice: "Comment mode could not load in this page." });
    expect(pressed.slice(2)).toEqual([true, undefined, true, undefined]);
    // Another failure's notice is not the press's to clear.
    ctl.setNotice("Could not post: no");
    ctl.toggleComment();
    expect(ctl.state.get()).toMatchObject({ commenting: true, notice: "Could not post: no" });
    ctl.dispose();
  });

  it("page_comment_mode_follows_the_comment_buttons_guard", async () => {
    const { ctl } = await started();
    expect(ctl.mayComment()).toBe(true);
    expect(ctl.pageCommenting(true)).toBe(true);
    expect(ctl.state.get().commenting).toBe(true);
    expect(ctl.pageCommenting(false)).toBe(false);
    expect(ctl.state.get().commenting).toBe(false);
    const data = ctl.state.get().data!;
    for (const [what, patch] of [
      ["a spectator", { spectator: { code: "s", joinable: false } }],
      ["Comments off", { data: { ...data, artifact: { ...data.artifact, comments: false } } }],
      ["a draft shown", { showDraft: "a_1" }],
      ["a live page", { data: { ...data, artifact: { ...data.artifact, live: true } } }],
    ] as const) {
      ctl.set({ spectator: null, showDraft: null, data, commenting: false });
      ctl.set(patch as Parameters<typeof ctl.set>[0]);
      expect(ctl.mayComment(), what).toBe(false);
      expect(ctl.pageCommenting(true), what).toBeNull();
      expect(ctl.state.get().commenting, what).toBe(false);
    }
    ctl.set({ spectator: null, showDraft: null, data, commenting: false });
    const was = location.href;
    history.replaceState(null, "", `/a/${ID}?app=1&inspect=1`);
    try {
      expect(ctl.pageCommenting(true)).toBeNull();
    } finally {
      history.replaceState(null, "", was);
    }
    expect(ctl.state.get().commenting).toBe(false);
  });

  it("page_comment_mode_keeps_a_typed_comment", async () => {
    const { ctl } = await started();
    expect(ctl.pageCommenting(true)).toBe(true);
    ctl.composerInput("half");
    expect(ctl.pageCommenting(false)).toBe(true);
    expect(ctl.state.get().commenting).toBe(true);
    // The Comment button leaves whatever is typed.
    ctl.toggleComment();
    expect(ctl.state.get().commenting).toBe(false);
    ctl.composerInput("  ");
    ctl.set({ commenting: true });
    expect(ctl.pageCommenting(false)).toBe(false);
  });

  it("names the other sites the lockdown blocked the greeted page from, checked, once each, at most BLOCKED_MAX, and forgets them with the document", async () => {
    const { BLOCKED_MAX } = await import("../../../bridge/src/protocol");
    const { ctl, frame } = await started();
    frame.contentWindow!.postMessage = (() => {}) as Window["postMessage"];
    const blocked = (origin: unknown, directive: unknown = "script-src-elem") => fromFrame(frame.contentWindow!, { type: "clax:blocked", directive, origin });
    // Before the page greeted, nothing is kept.
    blocked("https://cdn.example.com");
    expect(ctl.state.get().blocked).toEqual([]);
    hello(frame.contentWindow!);
    // Malformed, oversized, or not an origin alone; the page's own site; an unknown directive.
    for (const o of [7, null, "", "cdn.example.com", "https://cdn.example.com/lib.js", "https://cdn.example.com?x=1", "https://u@cdn.example.com", "javascript:alert(1)", "HTTPS://CDN.EXAMPLE.COM", `https://${"a".repeat(300)}.example`, SITE]) blocked(o);
    blocked("https://cdn.example.com", "base-uri");
    blocked("https://cdn.example.com", { toString: () => "script-src" });
    expect(ctl.state.get().blocked).toEqual([]);
    // Each origin once, whatever directives name it.
    blocked("https://cdn.example.com");
    blocked("https://cdn.example.com");
    blocked("https://cdn.example.com", "style-src-elem");
    blocked("wss://relay.example:8443", "connect-src");
    expect(ctl.state.get().blocked).toEqual(["https://cdn.example.com", "wss://relay.example:8443"]);
    // A page that floods: at most BLOCKED_MAX reports are kept.
    for (let i = 0; i < BLOCKED_MAX * 10; i++) blocked(`https://h${i}.example`, "img-src");
    expect(ctl.state.get().blocked.length).toBeLessThanOrEqual(BLOCKED_MAX);
    // Dismissed, it stays so for the document; another document forgets both.
    ctl.dismissBlocked();
    expect(ctl.state.get().blockedDismissed).toBe(true);
    hello(frame.contentWindow!);
    expect(ctl.state.get().blocked).toEqual([]);
    expect(ctl.state.get().blockedDismissed).toBe(false);
    blocked("https://cdn.example.com");
    fromFrame(frame.contentWindow!, { type: "clax:bye" });
    expect(ctl.state.get().blocked).toEqual([]);
    ctl.dispose();
  });

  it("forgets a failed part when the frame's document goes without greeting, not at its own load", async () => {
    const { ctl, frame } = await started();
    frame.contentWindow!.postMessage = (() => {}) as Window["postMessage"];
    hello(frame.contentWindow!);
    fromFrame(frame.contentWindow!, { type: "clax:degraded", part: "comment", message: "x" });
    // The greeted document's own load keeps what it reported.
    ctl.frameLoaded();
    ctl.dismissNotice();
    expect(ctl.pageCommenting(true)).toBe(false);
    expect(ctl.state.get().notice).toBe("Comment mode could not load in this page.");
    // A document that loaded without greeting: the gate closed, and the
    // failure belonged to the page before it.
    ctl.frameLoaded();
    ctl.dismissNotice();
    expect(ctl.pageCommenting(true)).toBe(true);
    expect(ctl.state.get().commenting).toBe(true);
    expect(ctl.state.get().notice).toBeNull();
    ctl.dispose();
  });

  it("tells the capability host about UI changes once per pass after the paint, however many fields changed", async () => {
    const { ctl, frame } = await started();
    hello(frame.contentWindow!);
    const { CapabilityHost } = await import("../caps/host");
    const ui = vi.spyOn(CapabilityHost.prototype, "uiChanged");
    ctl.toggleComment();
    ctl.togglePanel();
    ctl.hover(null);
    ctl.toggleComment();
    ctl.toggleComment();
    await Promise.resolve();
    expect(ui).not.toHaveBeenCalled();
    await vi.waitFor(() => expect(ui).toHaveBeenCalledTimes(1));
    // A second pass would wait on an animation frame, which settled() waits out.
    await settled();
    expect(ui).toHaveBeenCalledTimes(1);
    ctl.dispose();
  });

  it("tells a capability host made by an update of the UI only in the pass after the paint", async () => {
    const { ctl } = await started();
    await settled();
    const { CapabilityHost } = await import("../caps/host");
    const told: unknown[] = [];
    vi.spyOn(CapabilityHost.prototype, "uiChanged").mockImplementation(function (this: unknown) { told.push(this); });
    ctl.update({ id: ID, pinnedVersion: 1 });
    await Promise.resolve();
    await Promise.resolve();
    expect(told).toEqual([]);
    await vi.waitFor(() => expect(told).toHaveLength(1));
    await settled();
    expect(told).toHaveLength(1);
    // The host the update made, not the one it replaced.
    expect((told[0] as { dead: boolean }).dead).toBe(false);
    ctl.dispose();
  });

  it("after dispose, answers no hello and changes no state", async () => {
    const { ctl, frame } = await started();
    const posted: unknown[] = [];
    frame.contentWindow!.postMessage = ((m: unknown) => { posted.push(m); }) as Window["postMessage"];
    ctl.dispose();
    hello(frame.contentWindow!);
    const before = ctl.state.get();
    ctl.toggleComment();
    expect(posted).toEqual([]);
    expect(ctl.state.get()).toBe(before);
  });

  it("answers nothing a document that has not greeted asks, and sends the page it all again at its hello", async () => {
    const { ctl, frame } = await started();
    const win = frame.contentWindow!;
    const posted: { type: string; anchors?: { id: string }[] }[] = [];
    win.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    hello(win);
    frame.dispatchEvent(new Event("load"));
    expect(posted.map(m => m.type)).toContain("clax:welcome");
    // The frame moves to a document without the bridge (a foreign site): its
    // load, with no hello since the previous one, closes the gate.
    frame.dispatchEvent(new Event("load"));
    posted.length = 0;
    const t1 = { id: "t1", status: "open", version_n: 2, anchor: { file: "index.html", kind: "text", quote: "q" } };
    const { upsert } = await import("../threads");
    ctl.commentsUi.upsert(t1 as Parameters<typeof upsert>[1]);
    ctl.toggleComment();
    fromFrame(win, { type: "clax:use", id: "u1", name: "storage" });
    await settled();
    expect(posted.map(m => m.type)).not.toContain("clax:welcome");
    expect(posted.map(m => m.type)).not.toContain("clax:use-result");
    posted.length = 0;
    hello(win);
    expect(posted.map(m => m.type)).toEqual(expect.arrayContaining(["clax:welcome", "clax:resolve-anchors", "clax:focus"]));
    expect(posted.find(m => m.type === "clax:resolve-anchors")!.anchors).toHaveLength(1);
    ctl.dispose();
  });

  it("sends nothing, answers nothing and forgets the page after the frame's document says bye, until the next hello", async () => {
    const { ctl, frame } = await started();
    const win = frame.contentWindow!;
    const posted: { type: string }[] = [];
    win.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    hello(win);
    expect(ctl.state.get().file).toBe("index.html");
    // As it arrives in Chromium: once the next document replaced the page, with no source.
    dispatchTrusted(window, new MessageEvent("message", { data: { type: "clax:bye" }, origin: SITE, source: null }));
    expect(ctl.state.get().file).toBeNull();
    posted.length = 0;
    // The frame now shows another document, which has not loaded yet.
    ctl.toggleComment();
    fromFrame(win, { type: "clax:use", id: "u1", name: "storage" });
    await settled();
    expect(posted.map(m => m.type)).not.toContain("clax:welcome");
    expect(posted.map(m => m.type)).not.toContain("clax:use-result");
    hello(win);
    expect(posted.map(m => m.type)).toContain("clax:welcome");
    expect(ctl.state.get().file).toBe("index.html");
    ctl.dispose();
  });

  it("ignores a bye that a script made rather than the browser delivered", async () => {
    const { ctl, frame } = await started();
    const win = frame.contentWindow!;
    win.postMessage = (() => {}) as Window["postMessage"];
    hello(win);
    window.dispatchEvent(new MessageEvent("message", { data: { type: "clax:bye" }, origin: SITE, source: win }));
    expect(ctl.state.get().file).toBe("index.html");
    ctl.dispose();
  });

  it("maps anchor results through the handles of the page greeted when they arrive", async () => {
    const { ctl, frame } = await started();
    const win = frame.contentWindow!;
    const posted: { type: string; anchors?: { id: string }[] }[] = [];
    win.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    const t1 = { id: "t1", status: "open", version_n: 2, anchor: { file: "index.html", kind: "text", quote: "q" } };
    const { upsert } = await import("../threads");
    ctl.commentsUi.upsert(t1 as Parameters<typeof upsert>[1]);
    hello(win);
    const handle = posted.filter(m => m.type === "clax:resolve-anchors").at(-1)!.anchors![0].id;
    fromFrame(win, { type: "clax:anchors", results: [{ id: handle, found: true, method: "quote" }] });
    expect(ctl.state.get().resolved).toEqual({ t1: { id: "t1", found: true, method: "quote" } });
    // A later greeting forgets the handle: its results no longer map back.
    hello(win);
    expect(ctl.state.get().resolved).toEqual({});
    fromFrame(win, { type: "clax:anchors", results: [{ id: handle, found: true, method: "quote" }] });
    expect(ctl.state.get().resolved).toEqual({});
    ctl.dispose();
  });

  it("seeds the working list from the artifact, and a working event replaces it without touching the data", async () => {
    const w = { key: "k", agent: "a_1111aaaa", harness: "claude", message: null, thread_ids: ["t1"], started_at: "2026-09-30T10:00:00.000Z", last_heartbeat: "2026-09-30T10:00:00.000Z" };
    const { ctl, frame } = await started({ artifact: { working: [w] }, attention: { addressed: [], addressed_v: null, new_replies: [], open_in: ["t1"], seen: null, looked: {} } });
    expect(ctl.state.get().working).toEqual([w]);
    expect(ctl.state.get().attention?.open_in).toEqual(["t1"]);
    const data = ctl.state.get().data;
    const es = await streamOf(frame);
    const next = { ...w, key: "k2", message: "Two columns" };
    es.emit("working", { type: "working", artifact_id: ID, working: [next] });
    expect(ctl.state.get().working).toEqual([next]);
    expect(ctl.state.get().data).toBe(data);
    ctl.dispose();
  });

  it("asks the hub for a stream opened as each announced viewer's caller", async () => {
    // A view without the token (anyone's but the owner's on a hosted
    // daemon): the caller is the viewer and whether it is named.
    const { ctl, frame } = await started({ tokenless: true });
    await streamOf(frame);
    const { renamedViewer } = await import("../threads");
    const w = FakeWorker.last!;
    const said = () => w.msgs.flatMap(m => (m.t === "reconnect" ? [`${m.t} ${m.caller}`] : []));
    const viewer = (public_id: string, display_name: string | null) => ({ public_id, display_name, created_at: "x" });
    // Each announcement asks with its caller; the hub reopens once per caller
    // (stream-hub.test.ts), so a repeat or another name for a named viewer reopens nothing.
    // The ask reads the viewer when it goes, so each step waits for its own.
    const asks: string[] = [];
    for (const [id, name, caller] of [["u_1", "Wren", "u_1true"], ["u_1", "Wren", "u_1true"], ["u_1", "Ada", "u_1true"], ["u_2", "Ada", "u_2true"], ["u_2", null, "u_2false"]] as const) {
      renamedViewer(viewer(id, name));
      asks.push(`reconnect ${caller}`);
      await vi.waitFor(() => expect(said()).toEqual(asks));
    }
    ctl.dispose();
  });

  it("asks as the owner's browser, named or not, once it holds the token", async () => {
    const { ctl, frame } = await started();
    await streamOf(frame);
    const { renamedViewer } = await import("../threads");
    const w = FakeWorker.last!;
    renamedViewer({ public_id: "u_1", display_name: "Wren", created_at: "x" });
    await vi.waitFor(() => expect(w.msgs.filter(m => m.t === "reconnect")).toEqual([{ t: "reconnect", caller: "admin" }]));
    ctl.dispose();
  });

  it("opens the stream once the frame has loaded, so it never competes with the page's first paint", async () => {
    // The fallback, `STREAM_WAIT_MS` after the start, runs on fake time: only the frame's load opens the stream here.
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const { STREAM_WAIT_MS } = await import("./artifact-controller");
    const { ctl } = await started();
    await vi.waitFor(() => expect(ctl.state.get().data).not.toBeNull());
    await vi.advanceTimersByTimeAsync(STREAM_WAIT_MS - 1);
    expect(FakeES.last).toBeUndefined();
    ctl.frameLoaded();
    await vi.waitFor(() => expect(FakeES.last).toBeDefined());
    ctl.dispose();
  });

  for (const order of ["before", "after"] as const) {
    it(`a refetch that started before a working delta never undoes it (delta ${order} the agents list)`, async () => {
      const w = { key: "k", agent: "a_2222bbbb", harness: "claude", message: null, thread_ids: ["t1"], started_at: "2026-09-30T10:00:00.000Z", last_heartbeat: "2026-09-30T10:00:00.000Z" };
      const agent = { handle: "a_2222bbbb", harness: "claude", live: true };
      const { ctl, frame } = await started();
      await streamOf(frame);
      await vi.waitFor(() => expect(ctl.state.get().data).not.toBeNull());
      // From here the artifact's answers wait for the test.
      const held: (() => void)[] = [];
      const base = fetch as unknown as (u: string, i?: RequestInit) => Promise<Response>;
      vi.stubGlobal("fetch", vi.fn((u: string, i?: RequestInit) => {
        if (u !== `/api/artifacts/${ID}`) return base(u, i);
        // Answered as the daemon was when the request started: nobody working, no agent.
        const body = JSON.stringify({ ...loaded, artifact: { ...loaded.artifact, working: [], participants: { people: [], agents: held.length ? [agent] : [] } } });
        return new Promise<Response>(r => held.push(() => r(new Response(body))));
      }));
      // The topics go live: the view refetches the artifact.
      FakeES.last!.emit("ready", {});
      await vi.waitFor(() => expect(held).toHaveLength(1));
      if (order === "after") { held[0](); await settled(); }
      // The agent starts working; the delta arrives while the refetch is in flight (or after).
      FakeES.last!.emit("working", { type: "working", artifact_id: ID, working: [w] });
      expect(ctl.state.get().working).toEqual([w]);
      // The working event refetches the agents; both answers land now.
      await vi.waitFor(() => expect(held.length).toBeGreaterThanOrEqual(2));
      for (const r of held) r();
      await settled();
      expect(ctl.state.get().working).toEqual([w]);
      // The roster's agents are the ones refetched, so the working agent shows as working.
      expect(ctl.state.get().agents.map(a => a.handle)).toEqual(["a_2222bbbb"]);
      ctl.dispose();
    });
  }

  it("lists agents' drafts, shows one in the frame tinted and back, follows its revisions and gives way when it ends", async () => {
    const d = { agent: "a_1111aaaa", harness: "claude", base_version: 2, paths: ["index.html"], note: "rewording", updated_at: "2026-10-12T10:00:00.000Z", token: "A".repeat(22) };
    const { ctl, frame } = await started({ routes: url => (url === `/api/artifacts/${ID}/drafts` ? { drafts: [d] } : undefined) });
    await vi.waitFor(() => expect(ctl.state.get().drafts).toEqual([d]));
    const es = await streamOf(frame);
    const versionSrc = frame.getAttribute("src");
    const src = () => document.querySelector("iframe")!.getAttribute("src");
    ctl.toggleComment();
    ctl.showDraftOf(d.agent);
    expect(ctl.state.get()).toMatchObject({ showDraft: d.agent, commenting: false, draftChanged: null });
    // Through the site's handshake, the draft's tint carried in `next`.
    expect(src()).toBe(`${SITE}/_clax/session/start?next=${encodeURIComponent(`/_clax/draft/a_1111aaaa/${d.token}/#tint=%232f6f2a`)}`);
    // Comments go on versions: comment mode stays off while the draft shows.
    ctl.toggleComment();
    expect(ctl.state.get().commenting).toBe(false);
    // The draft page's count, from the frame alone.
    const win = document.querySelector("iframe")!.contentWindow!;
    fromFrame(window, { type: "clax:draft-diff", changed: 9, marked: true });
    expect(ctl.state.get().draftChanged).toBeNull();
    fromFrame(win, { type: "clax:draft-diff", changed: 3, marked: true });
    expect(ctl.state.get().draftChanged).toEqual({ n: 3, marked: true });
    // A draft page that greets as the version's page is not welcomed: its
    // agent's script gets no capability.
    hello(win);
    expect(ctl.state.get().file).toBeNull();
    // A revision is shown at its new token, counted again.
    const next = { ...d, token: "B".repeat(22), updated_at: "2026-10-12T10:00:01.000Z" };
    es.emit("drafts", { type: "drafts", artifact_id: ID, drafts: [next] });
    expect(src()).toContain(next.token);
    expect(ctl.state.get().draftChanged).toBeNull();
    ctl.backFromDraft();
    expect(ctl.state.get().showDraft).toBeNull();
    expect(src()).toBe(versionSrc);
    // A draft that ends while shown gives way to the version.
    ctl.showDraftOf(d.agent);
    expect(src()).toContain(next.token);
    es.emit("drafts", { type: "drafts", artifact_id: ID, drafts: [] });
    expect(ctl.state.get()).toMatchObject({ drafts: [], showDraft: null });
    expect(src()).toBe(versionSrc);
    ctl.dispose();
  });

  it("an agents event refetches the agents, so an ended agent leaves the Send menu", async () => {
    const agent = { handle: "a_3333cccc", harness: "claude", live: true };
    const { ctl, frame } = await started();
    await streamOf(frame);
    await vi.waitFor(() => expect(ctl.state.get().data).not.toBeNull());
    const base = fetch as unknown as (u: string, i?: RequestInit) => Promise<Response>;
    let live = true;
    vi.stubGlobal("fetch", vi.fn((u: string, i?: RequestInit) => {
      if (u !== `/api/artifacts/${ID}`) return base(u, i);
      const body = JSON.stringify({ ...loaded, artifact: { ...loaded.artifact, participants: { people: [], agents: [{ ...agent, live }] } } });
      return Promise.resolve(new Response(body));
    }));
    FakeES.last!.emit("ready", {});
    await vi.waitFor(() => expect(ctl.state.get().agents.filter(a => a.live)).toEqual([agent]));
    ctl.chooseTarget(agent.handle);
    // The agent ends: its artifacts' topics hear `agents`, naming nothing.
    live = false;
    FakeES.last!.emit("agents", { type: "agents" });
    await vi.waitFor(() => expect(ctl.state.get().sendTo).toBeNull());
    expect(ctl.state.get().agents.filter(a => a.live)).toEqual([]);
    ctl.dispose();
  });

  it("takes the full version list on ready when the bootstrap carried only the newest", async () => {
    vi.stubGlobal("SharedWorker", FakeWorker);
    vi.stubGlobal("fetch", vi.fn(async (url: string) => new Response(JSON.stringify(
      url.includes("/threads") ? { threads: [], next_cursor: null }
      : url.startsWith("/api/viewers") ? { viewer: { public_id: "u_1", display_name: null, created_at: "x" } }
      : url === "/api/token" ? { token: "tk" }
      : { ...loaded, versions: seed.versions }))));
    const { ArtifactController } = await import("./artifact-controller");
    const { FrameHost } = await import("./frame-host");
    const stage = document.createElement("div");
    document.body.append(stage);
    const boot = { v: 1 as const, artifact: loaded, threads: [], viewer: null, site: { domain: "localhost", scheme: location.protocol.slice(0, -1), port: Number(location.port) || undefined }, versions_complete: false };
    const ctl = new ArtifactController({ id: ID, pinnedVersion: null }, { boot: boot as unknown as import("./boot").Boot });
    controllers.push(ctl);
    ctl.frame = new FrameHost(stage, () => ctl.frameLoaded());
    ctl.start();
    expect(ctl.state.get().data?.versions.map(v => v.n)).toEqual([2]);
    await vi.waitFor(() => expect(stage.querySelector("iframe")).not.toBeNull());
    const es = await streamOf(stage.querySelector("iframe")!);
    es.emit("ready", {});
    await vi.waitFor(() => expect(ctl.state.get().data?.versions.map(v => v.n)).toEqual([1, 2]));
    expect(ctl.versionsPartial).toBe(false);
  });

  it("reports presence with where this viewer looks, takes presence events, and keeps the location private when sharing is off", async () => {
    const quoted = thread("t1", { anchor: { ...thread("t1").anchor, quote: "Quarterly goals" } });
    const { ctl, frame } = await started({ threads: [quoted], routes: url => (url === "/api/viewers/me/presence" ? { people: [] } : undefined) });
    const reports = () => (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls
      .filter(([u, i]) => String(u) === "/api/viewers/me/presence" && (i as RequestInit | undefined)?.method === "PUT")
      .map(([, i]) => JSON.parse((i as RequestInit).body as string))
      // Every report names this page's tab and its focus, and its idle time
      // once the viewer gave input, none here (presence-reporter.test.ts
      // checks those); the rest is checked below.
      .map(({ tab, focused, idle_ms, ...rest }: { tab: unknown; focused: unknown; idle_ms: unknown }) => {
        expect(typeof tab).toBe("string");
        expect(typeof focused).toBe("boolean");
        expect(idle_ms).toBeUndefined();
        return rest;
      });
    await vi.waitFor(() => expect(reports()[0]).toEqual({ artifact_id: ID, state: "here" }));
    await vi.waitFor(() => expect(ctl.state.get().threads).toHaveLength(1));
    ctl.selectThread(ctl.state.get().threads[0]);
    // Reports go out at most once per 2 s, on the shell's clock.
    (globalThis as unknown as { claxTestClock: { advance(ms: number): void } }).claxTestClock.advance(2_000);
    await vi.waitFor(() => expect(reports().at(-1)).toEqual({ artifact_id: ID, state: "here", where: "«Quarterly goals»" }));
    ctl.setShareWhere(false);
    await vi.waitFor(() => expect(reports().at(-1)).toEqual({ artifact_id: ID, state: "here" }));
    expect(localStorage.getItem("clax.shareWhere")).toBe("0");
    const people = [{ public_id: "u_2", display_name: "Mia", state: "here", where: "«p95 chart»", since: "x" }];
    (await streamOf(frame)).emit("presence", { type: "presence", artifact_id: ID, people });
    expect(ctl.state.get().presence).toEqual(people);
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    await vi.waitFor(() => expect(reports().at(-1)).toEqual({ artifact_id: ID, state: "away" }));
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    localStorage.removeItem("clax.shareWhere");
    ctl.dispose();
  });

  it("a presence answer to a request made before a presence event does not replace that event's list: the list is fetched again", async () => {
    const { ctl, frame } = await started({ routes: url => (url === "/api/viewers/me/presence" ? { people: [] } : undefined) });
    const es = await streamOf(frame);
    await vi.waitFor(() => expect(ctl.reporter).not.toBeNull());
    const base = fetch as unknown as (u: string, i?: RequestInit) => Promise<Response>;
    // Every presence fetch waits here until the test answers it.
    const held: ((people: unknown[]) => void)[] = [];
    vi.stubGlobal("fetch", vi.fn((u: string, i?: RequestInit) => u === `/api/artifacts/${ID}/presence`
      ? new Promise<Response>(r => held.push(people => r(new Response(JSON.stringify({ people })))))
      : base(u, i)));
    const owner = { public_id: "u_9", display_name: null, state: "here", where: null, since: "x" };
    const renamed = { ...owner, display_name: "Alex" };
    const mia = { public_id: "u_2", display_name: "Mia", state: "here", where: null, since: "y" };
    ctl.reporter!.fetch();
    await vi.waitFor(() => expect(held.length).toBeGreaterThan(0));
    // The owner's rename arrives while the fetch is out; its answer, from before the rename, follows.
    es.emit("presence", { type: "presence", artifact_id: ID, people: [renamed] });
    expect(ctl.state.get().presence).toEqual([renamed]);
    for (const answer of held.splice(0)) answer([owner]);
    await vi.waitFor(() => expect(held.length).toBeGreaterThan(0));
    expect(ctl.state.get().presence).toEqual([renamed]);
    // The fetch made after the event is taken.
    for (const answer of held.splice(0)) answer([renamed, mia]);
    await vi.waitFor(() => expect(ctl.state.get().presence).toEqual([renamed, mia]));
    ctl.dispose();
  });

  it("drops a deleted artifact's frame before the next paint, so nothing the page posts after the deletion is answered", async () => {
    const { ctl, frame } = await started();
    const win = frame.contentWindow!;
    const posted: { type: string }[] = [];
    win.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    hello(win);
    expect(posted.map(m => m.type)).toContain("clax:welcome");
    (await streamOf(frame)).emit("artifact_deleted", { type: "artifact_deleted", artifact_id: ID });
    await Promise.resolve();
    expect(frame.isConnected).toBe(false);
    // The reactions still pending from the render before the deletion ran
    // first and may have posted to the page; only what follows matters.
    posted.length = 0;
    fromFrame(win, { type: "clax:use", id: "u1", name: "storage" });
    fromFrame(win, { type: "clax:pick-start", pickId: "p1", anchor: { kind: "element", selector: "p", file: "index.html" }, version: 2 });
    await settled();
    expect(posted).toEqual([]);
    ctl.dispose();
  });

  it("acts on C and ?, Escape closes the sheet before leaving comment mode, and every other key is left to the browser", async () => {
    const { ctl } = await started({ threads: [thread("t1"), thread("t2")] });
    await vi.waitFor(() => expect(ctl.state.get().threads.length).toBe(2));
    const key = (k: string, init: KeyboardEventInit = {}) => {
      const e = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init });
      dispatchEvent(e);
      return e.defaultPrevented;
    };
    const posted = () => vi.mocked(fetch).mock.calls.map(c => String(c[0])).filter(u => /\/(send|resolve)$/.test(u));
    const before = ctl.state.get();
    for (const k of ["t", "j", "k", "s", "r", "x", "v", "p", "Enter"]) expect(key(k), k).toBe(false);
    expect(key("S", { shiftKey: true })).toBe(false);
    expect(ctl.state.get()).toMatchObject({ commenting: before.commenting, panel: before.panel, selected: before.selected, sheet: null });
    expect(key("c")).toBe(true);
    expect(ctl.state.get().commenting).toBe(true);
    expect(key("?", { shiftKey: true })).toBe(true);
    expect(ctl.state.get().sheet).toBe("keys");
    key("Escape");
    expect(ctl.state.get()).toMatchObject({ sheet: null, commenting: true });
    key("Escape");
    expect(ctl.state.get().commenting).toBe(false);
    expect(posted()).toEqual([]);
    ctl.dispose();
  });

  it("ignores C and ? while the sheet, a page's prompt or the composer is open", async () => {
    const { ctl } = await started();
    const key = (k: string, init: KeyboardEventInit = {}) => dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, ...init }));
    const still = () => {
      const before = ctl.state.get();
      key("c");
      key("?", { shiftKey: true });
      const after = ctl.state.get();
      expect({ commenting: after.commenting, sheet: after.sheet }).toEqual({ commenting: before.commenting, sheet: before.sheet });
    };
    // The sheet: only Escape acts, and it closes the sheet.
    key("?", { shiftKey: true });
    expect(ctl.state.get().sheet).toBe("keys");
    still();
    key("Escape");
    expect(ctl.state.get().sheet).toBeNull();
    // A page's prompt: it also closes an open sheet.
    key("?", { shiftKey: true });
    const prompt = (ctl as unknown as { prompt(p: { title: string; body: string; allow: string; deny: string }): Promise<string> }).prompt;
    void prompt({ title: "T", body: "B", allow: "Allow", deny: "Don't allow" });
    await vi.waitFor(() => expect(ctl.state.get().ask).not.toBeNull());
    expect(ctl.state.get().sheet).toBeNull();
    still();
    ctl.state.get().ask!.answer("deny");
    await vi.waitFor(() => expect(ctl.state.get().ask).toBeNull());
    // The composer.
    ctl.state.set({ draft: { pickId: "p1" } as unknown as NonNullable<ReturnType<typeof ctl.state.get>["draft"]> });
    still();
    expect(ctl.state.get().sheet).toBeNull();
    ctl.dispose();
  });

  it("never enters comment mode on a live page: not by Comment nor C; ? still opens the keys", async () => {
    const { ctl } = await started({ artifact: { kind: "live", live: { origin: "http://localhost:5173", path: "/settings", page_url: "http://localhost:5173/settings" } } });
    await vi.waitFor(() => expect(ctl.state.get().data?.artifact.kind).toBe("live"));
    ctl.toggleComment();
    expect(ctl.state.get().commenting).toBe(false);
    dispatchEvent(new KeyboardEvent("keydown", { key: "c", bubbles: true }));
    expect(ctl.state.get().commenting).toBe(false);
    dispatchEvent(new KeyboardEvent("keydown", { key: "?", shiftKey: true, bubbles: true }));
    expect(ctl.state.get().sheet).toBe("keys");
    ctl.dispose();
  });

  it("closes the sheet with a notice when its code cannot load, so the keys act again", async () => {
    const { ctl } = await started();
    dispatchEvent(new KeyboardEvent("keydown", { key: "?", shiftKey: true, bubbles: true }));
    expect(ctl.state.get().sheet).toBe("keys");
    ctl.sheetFailed();
    expect(ctl.state.get()).toMatchObject({ sheet: null, notice: "Could not open the keyboard shortcuts." });
    dispatchEvent(new KeyboardEvent("keydown", { key: "c", bubbles: true }));
    expect(ctl.state.get().commenting).toBe(true);
    ctl.dispose();
  });

  it("holds the shell's keys after a page's prompt or composer closes, until the viewer presses or Tabs onto a shell control", async () => {
    const { ctl } = await started();
    const key = (k: string, init: KeyboardEventInit = {}) => dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, ...init }));
    const inert = () => {
      const before = ctl.state.get();
      key("c");
      key("?", { shiftKey: true });
      const after = ctl.state.get();
      expect({ commenting: after.commenting, sheet: after.sheet }).toEqual({ commenting: before.commenting, sheet: before.sheet });
    };
    // The page's prompt opens and is answered by a key: focus falls to the body.
    const prompt = (ctl as unknown as { prompt(p: { title: string; body: string; allow: string; deny: string }): Promise<string> }).prompt;
    void prompt({ title: "T", body: "B", allow: "Allow", deny: "Don't allow" });
    await vi.waitFor(() => expect(ctl.state.get().ask).not.toBeNull());
    ctl.state.get().ask!.answer("dismiss");
    await vi.waitFor(() => expect(ctl.state.get().ask).toBeNull());
    inert();
    // An untrusted press, and a Tab that lands in a dialog, do not count.
    dispatchEvent(new Event("pointerdown"));
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    const inDialog = document.createElement("button");
    dialog.append(inDialog);
    document.body.append(dialog);
    dispatchTrusted(window, new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    dispatchTrusted(inDialog, new FocusEvent("focusin", { bubbles: true }));
    inert();
    // Tab to a shell control gives the keys back.
    const control = document.createElement("button");
    document.body.append(control);
    dispatchTrusted(window, new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true }));
    dispatchTrusted(control, new FocusEvent("focusin", { bubbles: true }));
    key("c");
    expect(ctl.state.get().commenting).toBe(true);
    key("c");
    // A composer the page opened holds them too, until a trusted press.
    expect(ctl.commentsUi.openComposer({ kind: "element", selector: "h2", file: "index.html" } as never, {} as never)).toBe(true);
    ctl.cancelDraft();
    inert();
    dispatchTrusted(window, new Event("pointerdown"));
    key("c");
    expect(ctl.state.get().commenting).toBe(true);
    ctl.dispose();
  });

  it("starts with the keys held, once, after a load the page caused", async () => {
    const { holdKeysAcrossLoad } = await import("./keys");
    holdKeysAcrossLoad();
    const { ctl } = await started();
    const key = (k: string) => dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
    key("c");
    expect(ctl.state.get().commenting).toBe(false);
    expect(sessionStorage.getItem("clax.keys-held")).toBeNull();
    dispatchTrusted(window, new Event("pointerdown"));
    key("c");
    expect(ctl.state.get().commenting).toBe(true);
    ctl.dispose();
    // The mark is used up: the next view starts with the keys live.
    const next = (await started()).ctl;
    key("c");
    expect(next.state.get().commenting).toBe(true);
    next.dispose();
  });

  it("gives the keys up on every close of a page's prompt and on any loss of window focus, and takes them back only on the viewer's own act", async () => {
    const { ctl } = await started({ threads: [thread("t1"), thread("t2")] });
    await vi.waitFor(() => expect(ctl.state.get().threads.length).toBe(2));
    const key = (k: string) => dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
    const live = () => { const before = ctl.state.get().commenting; key("c"); const now = ctl.state.get().commenting; if (now !== before) key("c"); return now !== before; };
    const focusOn = (el: Element) => dispatchTrusted(el, new FocusEvent("focusin", { bubbles: true }));
    const el = (html: string) => { const box = document.createElement("div"); box.innerHTML = html; document.body.append(box); return box.firstElementChild!.querySelector("[data-at]") ?? box.firstElementChild!; };
    expect(live()).toBe(true);
    // A press while the prompt is open (on its button, say) does not outlast the prompt.
    const prompt = (ctl as unknown as { prompt(p: { title: string; body: string; allow: string; deny: string }): Promise<string> }).prompt;
    void prompt({ title: "T", body: "B", allow: "Allow", deny: "Don't allow" });
    await vi.waitFor(() => expect(ctl.state.get().ask).not.toBeNull());
    dispatchTrusted(window, new Event("pointerdown"));
    ctl.state.get().ask!.answer("deny");
    await vi.waitFor(() => expect(ctl.state.get().ask).toBeNull());
    expect(live()).toBe(false);
    // Focus on the body, in a dialog or in the composer (where the shell's
    // own script puts it for the page's UI) does not count.
    focusOn(document.body);
    focusOn(el(`<div role="dialog"><button data-at></button></div>`));
    focusOn(el(`<div class="composer"><textarea data-at></textarea></div>`));
    expect(live()).toBe(false);
    // Focus landing on a specific shell control does: the page cannot put it there.
    focusOn(el(`<button>Threads</button>`));
    expect(live()).toBe(true);
    // The window losing focus, to the frame or anywhere else, gives them up.
    dispatchTrusted(window, new FocusEvent("blur"));
    expect(live()).toBe(false);
    dispatchTrusted(window, new Event("pointerdown"));
    expect(live()).toBe(true);
    ctl.dispose();
  });

  it("hands focus the page pushed out to the shell's body back to the frame: at once on the viewer's next key, which is swallowed, or a task later", async () => {
    const { ctl, frame } = await started();
    const tick = () => new Promise(r => setTimeout(r, 0));
    // The frame has focus; the page calls parent.focus(): the window's blur, focus on <body>, the window's focus.
    const pushOut = () => {
      frame.focus();
      expect(document.activeElement).toBe(frame);
      dispatchTrusted(window, new FocusEvent("blur"));
      (document.activeElement as HTMLElement).blur();
      expect(document.activeElement).toBe(document.body);
      dispatchTrusted(window, new FocusEvent("focus"));
    };
    const heard = vi.fn();
    addEventListener("keydown", heard);
    // No key: a task later.
    pushOut();
    expect(document.activeElement).toBe(document.body);
    await tick();
    expect(document.activeElement).toBe(frame);
    // The viewer's keys arrive first (a page busy after parent.focus()): the
    // first is swallowed, reaches none of the shell's listeners, and focus is
    // back on the frame before it returns. Tab, Space and letters alike.
    for (const key of ["Tab", " ", "c"]) {
      pushOut();
      const e = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
      dispatchTrusted(document.body, e);
      expect(e.defaultPrevented, key).toBe(true);
      expect(document.activeElement, key).toBe(frame);
      await tick();
    }
    expect(heard).not.toHaveBeenCalled();
    expect(ctl.state.get().commenting).toBe(false);
    // An untrusted key does nothing.
    pushOut();
    const fake = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
    document.body.dispatchEvent(fake);
    expect(fake.defaultPrevented).toBe(false);
    await tick();
    // A trusted press in the shell cancels it: focus stays on the body, and keys are the shell's again.
    pushOut();
    dispatchTrusted(window, new Event("pointerdown"));
    const after = new KeyboardEvent("keydown", { key: "x", bubbles: true, cancelable: true });
    dispatchTrusted(document.body, after);
    expect(after.defaultPrevented).toBe(false);
    await tick();
    expect(document.activeElement).toBe(document.body);
    // The viewer's own Tab out of the frame lands on a shell control: that cancels it, and it stays there.
    const button = document.body.appendChild(document.createElement("button"));
    pushOut();
    button.focus();
    dispatchTrusted(button, new FocusEvent("focusin", { bubbles: true }));
    await tick();
    expect(document.activeElement).toBe(button);
    // A blur while a shell control had focus is not the frame's: no give-back, and keys pass.
    dispatchTrusted(window, new FocusEvent("blur"));
    button.blur();
    dispatchTrusted(window, new FocusEvent("focus"));
    const own = new KeyboardEvent("keydown", { key: "x", bubbles: true, cancelable: true });
    dispatchTrusted(document.body, own);
    expect(own.defaultPrevented).toBe(false);
    await tick();
    expect(document.activeElement).toBe(document.body);
    removeEventListener("keydown", heard);
    ctl.dispose();
  });

  it("starts every load with the keyboard trail tainted, whether or not the page caused it", async () => {
    const { ctl } = await started();
    const { keyboardTrail } = await import("./trail");
    // A load the page caused through top navigation or `window.open` cannot
    // be told from another one, so none starts clear.
    expect(keyboardTrail.tainted).toBe(true);
    ctl.dispose();
  });

  it("taints the keyboard trail when focus enters the shell from the frame or the body without a press, and clears it only on a press that puts focus on a shell control", async () => {
    const { ctl, frame } = await started();
    const { keyboardTrail } = await import("./trail");
    const button = document.body.appendChild(document.createElement("button"));
    const other = document.body.appendChild(document.createElement("button"));
    const land = (el: Element, from: Element | null) => { (el as HTMLElement).focus(); dispatchTrusted(el, new FocusEvent("focusin", { bubbles: true, relatedTarget: from })); };
    // A trusted press on `el`; `focus` is the control the browser then focuses
    // in the same task (none: the press keeps focus where it was).
    const press = async (el: Element, focus: HTMLElement | null, isTrusted = true) => {
      const e = new Event("pointerdown", { bubbles: true });
      if (isTrusted) dispatchTrusted(el, e); else el.dispatchEvent(e);
      if (focus) land(focus, document.activeElement === document.body ? null : document.activeElement);
      await new Promise(r => setTimeout(r, 0));
    };
    await press(other, other);
    expect(keyboardTrail.tainted).toBe(false);
    // From the frame (the viewer's Tab out, or the page running out of fields).
    land(button, frame);
    expect(keyboardTrail.tainted).toBe(true);
    // A Tab on to another control keeps it.
    land(other, button);
    expect(keyboardTrail.tainted).toBe(true);
    // No key clears it: not an Escape on a control (a page can coax one).
    dispatchTrusted(other, new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(keyboardTrail.tainted).toBe(true);
    // Not a press on a shield band, which keeps focus on the tainted landing.
    const shield = document.body.appendChild(document.createElement("div"));
    shield.className = "frame-shield";
    const band = shield.appendChild(document.createElement("div"));
    await press(band, null);
    expect(document.activeElement).toBe(other);
    expect(keyboardTrail.tainted).toBe(true);
    // Nor one on a band that is a control, nor on the prompt's backdrop.
    const bandButton = shield.appendChild(document.createElement("button"));
    await press(bandButton, bandButton);
    expect(keyboardTrail.tainted).toBe(true);
    const backdrop = document.body.appendChild(document.createElement("div"));
    backdrop.className = "prompt-backdrop";
    await press(backdrop, null);
    expect(keyboardTrail.tainted).toBe(true);
    // Nor a press that leaves focus where it was, nor an untrusted one.
    await press(other, null);
    expect(keyboardTrail.tainted).toBe(true);
    await press(button, null, false);
    expect(keyboardTrail.tainted).toBe(true);
    // A press that puts focus on the control it targets clears it, and the
    // focus that press gives does not taint it.
    const label = button.appendChild(document.createElement("span"));
    await press(label, button);
    expect(keyboardTrail.tainted).toBe(false);
    // Focus the browser puts back when the window regains focus changes nothing.
    dispatchTrusted(window, new FocusEvent("blur"));
    land(button, null);
    expect(keyboardTrail.tainted).toBe(false);
    // Focus arriving from <body> after that taints it again.
    land(other, null);
    expect(keyboardTrail.tainted).toBe(true);
    ctl.dispose();
  });

  it("forgets the control to restore once focus goes anywhere else, so a later landing from the frame taints", async () => {
    const { ctl, frame } = await started();
    const { keyboardTrail } = await import("./trail");
    const button = document.body.appendChild(document.createElement("button"));
    dispatchTrusted(button, new Event("pointerdown", { bubbles: true }));
    button.focus();
    dispatchTrusted(button, new FocusEvent("focusin", { bubbles: true, relatedTarget: null }));
    await new Promise(r => setTimeout(r, 0));
    expect(keyboardTrail.tainted).toBe(false);
    // The window blurs with focus on the button; focus then goes into the frame.
    dispatchTrusted(window, new FocusEvent("blur"));
    frame.focus();
    dispatchTrusted(frame, new FocusEvent("focusin", { bubbles: true, relatedTarget: null }));
    // The page runs out of fields onto that same button (dispatched alone:
    // jsdom's own focus() would fire a focusin first).
    dispatchTrusted(button, new FocusEvent("focusin", { bubbles: true, relatedTarget: frame }));
    expect(keyboardTrail.tainted).toBe(true);
    ctl.dispose();
  });

  it("lets keys through when the frame a give-back waits for is gone or replaced, and when the viewer types in the composer", async () => {
    const { ctl, frame } = await started();
    const pushOut = () => {
      ctl.frame!.el!.focus();
      dispatchTrusted(window, new FocusEvent("blur"));
      (document.activeElement as HTMLElement).blur();
      dispatchTrusted(window, new FocusEvent("focus"));
    };
    const key = (k: string, at: Element = document.body) => { const e = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }); dispatchTrusted(at, e); return e; };
    pushOut();
    frame.remove();
    expect(key("Tab").defaultPrevented).toBe(false);
    expect(key("Tab").defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(document.body);
    // A replaced frame: the give-back was for the old one.
    const stage = document.body.appendChild(document.createElement("div"));
    stage.append(frame);
    pushOut();
    const next = document.createElement("iframe");
    frame.replaceWith(next);
    ctl.frame!.el = next;
    expect(key("Tab").defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(document.body);
    // The viewer's own keys in the composer end the give-back: the Escape that
    // closes it, then the next Escape, reach the shell.
    pushOut();
    const composer = document.body.appendChild(document.createElement("div"));
    composer.className = "composer";
    const ta = composer.appendChild(document.createElement("textarea"));
    ta.focus();
    key("Escape", ta);
    composer.remove();
    expect(document.activeElement).toBe(document.body);
    expect(key("Escape").defaultPrevented).toBe(false);
    ctl.dispose();
  });

  it("after a load the page caused, starts with the trail tainted and a give-back pending to the new frame", async () => {
    const { holdKeysAcrossLoad } = await import("./keys");
    holdKeysAcrossLoad();
    const { ctl, frame } = await started();
    const { keyboardTrail } = await import("./trail");
    expect(keyboardTrail.tainted).toBe(true);
    (document.activeElement as HTMLElement | null)?.blur?.();
    const e = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
    dispatchTrusted(document.body, e);
    expect(e.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(frame);
    ctl.dispose();
  });

  describe("batch send", () => {
    const batchSeed: Seed = {
      threads: [thread("t1"), thread("t2")],
      artifact: { participants: { people: [], agents: [{ handle: "a_cl", harness: "claude", live: true }] } },
      routes: (url, init) => (init?.method === "POST" && String(url).endsWith("/threads:send")
        ? { threads: [thread("t1", { sent_to_agent: true }), thread("t2", { sent_to_agent: true })], sent: ["t1", "t2"], unchanged: [] }
        : undefined),
    };
    afterEach(() => localStorage.clear());

    it("ticks a range, sends it as one batch to the chosen agent with the note, then clears", async () => {
      const { ctl } = await started(batchSeed);
      await vi.waitFor(() => expect(ctl.state.get().threads.length).toBe(2));
      const [t1, t2] = ctl.state.get().threads;
      // None is chosen until the viewer (or the sidebar, for their own agent) chooses one.
      expect(ctl.state.get().sendTo).toBeNull();
      ctl.chooseTarget("a_cl");
      ctl.toggleSelect(t1, false);
      ctl.toggleSelect(t2, true);
      ctl.setBatchNote("Before the demo");
      await ctl.sendSelection();
      const call = (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.find(([u]) => String(u).endsWith("/threads:send"))!;
      expect(JSON.parse((call[1] as RequestInit).body as string)).toEqual({ thread_ids: ["t1", "t2"], note: "Before the demo", to: "a_cl" });
      expect(ctl.state.get()).toMatchObject({ selection: { ids: [], anchor: null }, batchNote: "", batchBusy: false });
      ctl.dispose();
    });

    it("drops a thread from the selection when it disappears", async () => {
      const { ctl, frame } = await started(batchSeed);
      await vi.waitFor(() => expect(ctl.state.get().threads.length).toBe(2));
      const [t1, t2] = ctl.state.get().threads;
      ctl.toggleSelect(t1, false);
      ctl.toggleSelect(t2, false);
      (await streamOf(frame)).emit("thread_deleted", { type: "thread_deleted", artifact_id: ID, thread_id: "t1" });
      await Promise.resolve();
      expect(ctl.state.get().selection.ids).toEqual(["t2"]);
      ctl.dispose();
    });

    it("names no target with no live agent, and sends the batch without to", async () => {
      const { ctl } = await started({ ...batchSeed, artifact: { participants: { people: [], agents: [] } } });
      await vi.waitFor(() => expect(ctl.state.get().threads.length).toBe(2));
      const [t1, t2] = ctl.state.get().threads;
      expect(ctl.state.get().sendTo).toBeNull();
      ctl.toggleSelect(t1, false);
      ctl.toggleSelect(t2, false);
      await ctl.sendSelection();
      const call = (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.find(([u]) => String(u).endsWith("/threads:send"))!;
      expect(JSON.parse((call[1] as RequestInit).body as string)).toEqual({ thread_ids: ["t1", "t2"], note: null });
      ctl.dispose();
    });
  });

  describe("auto-send", () => {
    const sends = () => (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.filter(([u]) => /\/threads\/[^/]+\/send$/.test(String(u)));
    const autoSeed = (agents: { handle: string; harness: string; live: boolean }[]): Seed => ({
      threads: [],
      artifact: { participants: { people: [], agents } },
      routes: (url, init) => (init?.method === "POST" && /\/threads\/t9\/send$/.test(String(url)) ? { thread: thread("t9", { sent_to_agent: true }) } : undefined),
    });
    afterEach(() => localStorage.clear());

    it("is off by default: a new thread stays plain", async () => {
      const { ctl } = await started(autoSeed([{ handle: "a_cl", harness: "claude", live: true }]));
      await vi.waitFor(() => expect(ctl.state.get().agents.length).toBe(1));
      expect(ctl.state.get().autoSend).toBe(false);
      ctl.threadCreated(thread("t9"));
      await new Promise(r => setTimeout(r, 20));
      expect(sends()).toEqual([]);
      ctl.dispose();
    });

    it("sends a new thread at once to the agent a Send would name, which becomes the target, and is remembered", async () => {
      const { ctl } = await started(autoSeed([{ handle: "a_cl", harness: "claude", live: true }]));
      await vi.waitFor(() => expect(ctl.state.get().agents.length).toBe(1));
      ctl.setAutoSend(true);
      ctl.threadCreated(thread("t9"));
      await vi.waitFor(() => expect(sends().length).toBe(1));
      expect(JSON.parse((sends()[0][1] as RequestInit).body as string)).toEqual({ to: "a_cl" });
      await vi.waitFor(() => expect(ctl.state.get().threads.find(t => t.id === "t9")?.sent_to_agent).toBe(true));
      expect(ctl.state.get().sendTo).toBe("a_cl");
      expect(localStorage.getItem(`clax.autoSend.${ID}`)).toBe("1");
      ctl.dispose();
    });

    it("leaves the thread plain when no agent is live: an auto-send never goes without to", async () => {
      const { ctl } = await started(autoSeed([]));
      ctl.setAutoSend(true);
      ctl.threadCreated(thread("t9"));
      await new Promise(r => setTimeout(r, 20));
      expect(sends()).toEqual([]);
      ctl.dispose();
    });
  });

  it("tells the capability host the page left at a bye, at a load with no hello since, and at a hello it does not welcome", async () => {
    const { ctl, frame } = await started();
    const { CapabilityHost } = await import("../caps/host");
    const leave = vi.spyOn(CapabilityHost.prototype, "leave");
    frame.contentWindow!.postMessage = (() => {}) as Window["postMessage"];
    hello(frame.contentWindow!);
    fromFrame(frame.contentWindow!, { type: "clax:bye" });
    expect(leave).toHaveBeenCalledTimes(1);
    hello(frame.contentWindow!);
    ctl.frameLoaded(); // the hello came since the previous load: the page stays
    expect(leave).toHaveBeenCalledTimes(1);
    ctl.frameLoaded(); // no hello since the previous load: that document left
    expect(leave).toHaveBeenCalledTimes(2);
    hello(frame.contentWindow!);
    hello(frame.contentWindow!, 1); // a stale document now holds the frame
    expect(leave).toHaveBeenCalledTimes(3);
    ctl.dispose();
  });

  it("reopens a resolved thread with the owner's token, and says so when it could not", async () => {
    const done = thread("t9", { status: "resolved", resolved_by: "viewer:u_1", resolved_at: "2026-09-30T11:00:00.000Z" });
    const { ctl } = await started({ threads: [done] });
    await vi.waitFor(() => expect(ctl.state.get().threads).toHaveLength(1));
    const base = fetch as unknown as ReturnType<typeof vi.fn>;
    const reopens: RequestInit[] = [];
    let refuse = false;
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (!url.endsWith("/threads/t9/reopen")) return base(url, init);
      reopens.push(init!);
      return refuse ? new Response(JSON.stringify({ error: { code: "forbidden", message: "set a name first" } }), { status: 403 })
        : new Response(JSON.stringify({ thread: { ...done, status: "open", resolved_by: null, resolved_at: null } }));
    }));
    ctl.resolveThread(done);
    await vi.waitFor(() => expect(ctl.state.get().threads[0].status).toBe("open"));
    expect(new Headers(reopens[0].headers).get("authorization")).toBe("Bearer tk");
    refuse = true;
    ctl.resolveThread(done);
    await vi.waitFor(() => expect(ctl.state.get().notice).toBe("Could not reopen: set a name first"));
    ctl.dispose();
  });

  it("answers a reply's post with a promise that rejects on failure, for the reply box to say why, and shows no stage banner for it", async () => {
    const open = thread("t9");
    const { ctl } = await started({ threads: [open] });
    await vi.waitFor(() => expect(ctl.state.get().threads).toHaveLength(1));
    const base = fetch as unknown as ReturnType<typeof vi.fn>;
    let down = true;
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (!url.endsWith("/threads/t9/comments")) return base(url, init);
      return down ? new Response("error code: 1016", { status: 530, headers: { "content-type": "text/plain" } })
        : new Response(JSON.stringify({ thread: { ...open, comments: [...open.comments, { ...open.comments[0], id: "c2", body: "yes" }] } }));
    }));
    const e = await ctl.reply(open, "yes").then(() => null, (x: unknown) => x);
    expect(e).toMatchObject({ status: 530, clax: false });
    expect(ctl.state.get().notice).toBeNull();
    expect(ctl.state.get().busy).toBe(0);
    down = false;
    await ctl.reply(open, "yes");
    expect(ctl.state.get().threads[0].comments.map(c => c.body)).toContain("yes");
    ctl.dispose();
  });

  it("keeps a linked reply's pending state that the stream brings while the thread is read again after the post", async () => {
    const link = { remote_id: "r_1", remote: "clax.dev", remote_origin: "https://clax.dev", url: "https://clax.dev/a/abc", origin: "local" as const,
      remote_version: 1, twin: true, unlinked: false, state: null, error: null };
    const open = thread("t9", { linked: link });
    const reply = (state: "pending" | null) => ({ ...open.comments[0], id: "c2", body: "yes", linked: { origin: "local" as const, remote: "clax.dev", author_kind: null, author_name: null, state } });
    const { ctl, frame } = await started({ threads: [open] });
    const es = await streamOf(frame);
    es.emit("ready", {});
    await vi.waitFor(() => expect(ctl.state.get().threads).toHaveLength(1));
    const base = fetch as unknown as ReturnType<typeof vi.fn>;
    // The daemon read the thread again before its write was queued; the
    // answer is held until the event saying it was queued has come.
    let answer!: (r: Response) => void;
    const reread = new Promise<Response>(r => { answer = r; });
    let reads = 0;
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/threads/t9/comments")) return new Response(JSON.stringify({ thread: { ...open, comments: [...open.comments, reply(null)] } }));
      if (url.endsWith("/threads/t9")) { reads++; return reread; }
      return base(url, init);
    }));
    await ctl.reply(open, "yes");
    await vi.waitFor(() => expect(reads).toBe(1));
    es.emit("thread", { type: "thread", artifact_id: ID, thread: { ...open, comments: [...open.comments, reply("pending")] } });
    await vi.waitFor(() => expect(ctl.state.get().threads[0].comments.at(-1)?.linked?.state).toBe("pending"));
    answer(new Response(JSON.stringify({ thread: { ...open, comments: [...open.comments, reply(null)] } })));
    await settled();
    expect(ctl.state.get().threads[0].comments.map(c => [c.id, c.linked?.state ?? null])).toEqual([["t9c", null], ["c2", "pending"]]);
    ctl.dispose();
  });

  it("asks a viewer with no name and no token for its name before a reopen, and reopens once it has one", async () => {
    const done = thread("t9", { status: "resolved", resolved_by: "viewer:u_1", resolved_at: "2026-09-30T11:00:00.000Z" });
    const reopened: string[] = [];
    const { ctl } = await started({ tokenless: true, threads: [done], routes: (url) => {
      if (url.endsWith("/reopen")) { reopened.push(url); return { thread: { ...done, status: "open", resolved_by: null, resolved_at: null } }; }
      return undefined;
    } });
    await vi.waitFor(() => expect(ctl.state.get().threads).toHaveLength(1));
    ctl.resolveThread(done);
    await vi.waitFor(() => expect(ctl.state.get().menu).toBe("people"));
    // A request, not a failure: the people menu asks for it, and no notice shows.
    expect(ctl.state.get().askName).toBe("t9");
    expect(ctl.state.get().notice).toBeNull();
    expect(reopened).toEqual([]);
    ctl.setMe({ public_id: "u_1", display_name: "Mia", created_at: "x" });
    await vi.waitFor(() => expect(ctl.state.get().threads[0].status).toBe("open"));
    expect(reopened).toHaveLength(1);
    expect(ctl.state.get().notice).toBeNull();
    ctl.dispose();
  });

  it("forgets a reopen asked before a name when the prompt closes with none, or the window passes", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      const done = thread("t9", { status: "resolved", resolved_by: "viewer:u_1", resolved_at: "2026-09-30T11:00:00.000Z" });
      const reopened: string[] = [];
      const { ctl } = await started({ tokenless: true, threads: [done], routes: url => {
        if (url.endsWith("/reopen")) { reopened.push(url); return { thread: { ...done, status: "open", resolved_by: null, resolved_at: null } }; }
        return undefined;
      } });
      await vi.waitFor(() => expect(ctl.state.get().threads).toHaveLength(1));
      const me = (name: string) => ({ public_id: "u_1", display_name: name, created_at: "x" });
      // Closed with no name: naming oneself later reopens nothing.
      ctl.resolveThread(done);
      await vi.waitFor(() => expect(ctl.state.get().menu).toBe("people"));
      ctl.forgetReopen();
      ctl.closeMenu();
      expect(ctl.state.get().askName).toBeNull();
      ctl.setMe(me("Mia"));
      // Past the window: nothing either.
      ctl.setMe({ ...me(""), display_name: null });
      ctl.resolveThread(done);
      await vi.waitFor(() => expect(ctl.state.get().askName).toBe("t9"));
      const { REOPEN_NAME_MS } = await import("./artifact-controller");
      vi.setSystemTime(Date.now() + REOPEN_NAME_MS + 1);
      ctl.setMe(me("Mia"));
      await Promise.resolve();
      expect(reopened).toEqual([]);
      ctl.dispose();
    } finally {
      vi.useRealTimers();
    }
  });

  describe("the frame's handshake with its site", () => {
    const CODE = `${SITE}/_clax/session?code=c1&next=%2F_clax%2Fv%2F2%2F`;
    const STATE = { type: "clax:site-state", state: "s1", next: "/_clax/v/2/" };
    /** Answers `POST /api/artifacts/<id>/site-code` with `answer`, keeping each call. */
    function codes(answer: () => Response) {
      const base = fetch;
      const calls: [string, RequestInit | undefined][] = [];
      vi.stubGlobal("fetch", vi.fn(async (u: string, i?: RequestInit) => {
        if (String(u).endsWith("/site-code")) { calls.push([String(u), i]); return answer(); }
        return base(u, i);
      }));
      return calls;
    }
    const sent = () => new Response(JSON.stringify({ src: CODE }));
    /** Where the frame was sent (`FrameHost.go`, which navigates it in
     * place: jsdom does not follow that navigation). */
    async function goes() {
      const { FrameHost } = await import("./frame-host");
      const went: string[] = [];
      const go = FrameHost.prototype.go;
      vi.spyOn(FrameHost.prototype, "go").mockImplementation(function (this: InstanceType<typeof FrameHost>, url: string) { went.push(url); go.call(this, url); });
      return went;
    }

    it("asks a code for the state the frame's site posts, with the token, and sends the frame to it", async () => {
      const { ctl, frame } = await started();
      const calls = codes(sent);
      const went = await goes();
      const win = frame.contentWindow!;
      // Another origin's or another window's state is not the frame's site's.
      // Had one been taken, the handshake would have left its start with its
      // state, and the one call below would carry it rather than s1.
      const stray = { ...STATE, state: "stray" };
      fromFrame(win, stray, `http://9zzzzzzzzzzz.localhost${location.port ? `:${location.port}` : ""}`);
      fromFrame(win, stray, "null");
      fromFrame(window, stray);
      fromFrame(win, STATE);
      await vi.waitFor(() => expect(went.at(-1)).toBe(CODE));
      expect(calls).toHaveLength(1);
      expect(calls[0][0]).toBe(`/api/artifacts/${ID}/site-code`);
      expect(calls[0][1]?.method).toBe("POST");
      expect((calls[0][1]!.headers as Record<string, string>).authorization).toBe("Bearer tk");
      expect(JSON.parse(String(calls[0][1]?.body))).toEqual({ next: "/_clax/v/2/", partitioned: true, state: "s1" });
      // Past its start, the frame's states ask nothing more. A request would
      // follow the token's answer, which has resolved: awaiting it here
      // resumes after any such request is made.
      fromFrame(win, { ...STATE, state: "s2" });
      await (await import("../api")).getToken();
      expect(calls).toHaveLength(1);
      expect(ctl.state.get().openInTab).toBeNull();
      ctl.dispose();
    });

    it("asks without a token when the shell has none", async () => {
      const { ctl, frame } = await started({ tokenless: true });
      const calls = codes(sent);
      const went = await goes();
      fromFrame(frame.contentWindow!, STATE);
      await vi.waitFor(() => expect(went.at(-1)).toBe(CODE));
      expect((calls[0][1]!.headers as Record<string, string>).authorization).toBeUndefined();
      ctl.dispose();
    });

    for (const [what, answer] of [
      ["a code off the site's origin", () => new Response(JSON.stringify({ src: "http://evil.example/_clax/session?code=c1" }))],
      ["a refused code", () => new Response(JSON.stringify({ error: { code: "not_found", message: "no" } }), { status: 404 })],
    ] as const) {
      it(`offers the page in a tab, and removes the frame, for ${what}`, async () => {
        const { ctl, frame } = await started();
        codes(answer);
        fromFrame(frame.contentWindow!, STATE);
        await vi.waitFor(() => expect(ctl.state.get().openInTab).toBe(`${SITE}/_clax/v/2/`));
        expect(frame.isConnected).toBe(false);
        expect(document.querySelector("iframe")).toBeNull();
        ctl.dispose();
      });
    }

    for (const [what, answer] of [
      ["a CDN's page for a Clax taken down", () => new Response("error code: 1016", { status: 530, headers: { "content-type": "text/plain" } })],
      ["a page served with 200", () => new Response("<!doctype html>", { headers: { "content-type": "text/html" } })],
      ["no answer", () => { throw new TypeError("Failed to fetch"); }],
    ] as const) {
      it(`leaves the frame, offering no tab, for ${what}: the connection notice says why`, async () => {
        const { ctl, frame } = await started();
        const calls = codes(answer);
        fromFrame(frame.contentWindow!, STATE);
        await vi.waitFor(() => expect(calls).toHaveLength(1));
        await (await import("../api")).getToken();
        await new Promise(r => setTimeout(r, 0));
        expect(ctl.state.get().openInTab).toBeNull();
        expect(frame.isConnected).toBe(true);
        ctl.dispose();
      });
    }

    it("starts the handshake again at Clax's next answer after a code request that found no Clax", async () => {
      const { ctl, frame } = await started();
      let down = true;
      const calls = codes(() => (down ? new Response("error code: 1016", { status: 530, headers: { "content-type": "text/plain" } }) : sent()));
      const went = await goes();
      fromFrame(frame.contentWindow!, STATE);
      await vi.waitFor(() => expect(calls).toHaveLength(1));
      await new Promise(r => setTimeout(r, 0));
      expect(went).toEqual([]);
      down = false;
      // Any answer of Clax's (here the probe's, as reach.ts hears it) starts the frame's site over.
      (await import("../reach")).heard(null);
      await vi.waitFor(() => expect(went.at(-1)).toBe(START));
      // The site posts its state again, and this time the code comes.
      fromFrame(frame.contentWindow!, STATE);
      await vi.waitFor(() => expect(went.at(-1)).toBe(CODE));
      expect(ctl.state.get().openInTab).toBeNull();
      ctl.dispose();
    });

    it("asks a frame without its cookie for storage access, starts once more when refused, then offers the page in a tab", async () => {
      const { ctl, frame } = await started();
      const calls = codes(sent);
      const went = await goes();
      const win = frame.contentWindow!;
      const posted: unknown[] = [];
      win.postMessage = ((m: unknown) => { posted.push(m); }) as Window["postMessage"];
      const asks = () => posted.filter(m => (m as { type?: string }).type === "clax:storage-access").length;
      fromFrame(win, STATE);
      await vi.waitFor(() => expect(went.at(-1)).toBe(CODE));
      // A load that brings no greeting is not judged by itself.
      frame.dispatchEvent(new Event("load"));
      expect(went).toEqual([CODE]);
      fromFrame(win, { type: "clax:no-cookie" });
      // Another window's report is not the frame's.
      fromFrame(window, { type: "clax:no-cookie" });
      expect(asks()).toBe(1);
      // One request per report: a second report before the answer asks nothing more.
      fromFrame(win, { type: "clax:no-cookie" });
      expect(asks()).toBe(1);
      fromFrame(win, { type: "clax:storage-access", granted: false });
      expect(went).toEqual([CODE, START]);
      expect(ctl.state.get().openInTab).toBeNull();
      fromFrame(win, { ...STATE, state: "s2" });
      await vi.waitFor(() => expect(calls).toHaveLength(2));
      await vi.waitFor(() => expect(went).toEqual([CODE, START, CODE]));
      // An answer nobody asked for does nothing.
      fromFrame(win, { type: "clax:storage-access", granted: false });
      expect(ctl.state.get().openInTab).toBeNull();
      fromFrame(win, { type: "clax:no-cookie" });
      expect(asks()).toBe(2);
      fromFrame(win, { type: "clax:storage-access", granted: false });
      expect(ctl.state.get().openInTab).toBe(`${SITE}/_clax/v/2/`);
      expect(frame.isConnected).toBe(false);
      ctl.dispose();
    });

    it("starts once more after a grant, and a frame still without its cookie never loops", async () => {
      const { ctl, frame } = await started();
      codes(sent);
      const went = await goes();
      const win = frame.contentWindow!;
      win.postMessage = (() => {}) as Window["postMessage"];
      fromFrame(win, STATE);
      await vi.waitFor(() => expect(went.at(-1)).toBe(CODE));
      fromFrame(win, { type: "clax:no-cookie" });
      fromFrame(win, { type: "clax:storage-access", granted: true });
      expect(went).toEqual([CODE, START]);
      expect(ctl.state.get().openInTab).toBeNull();
      fromFrame(win, { type: "clax:no-cookie" });
      fromFrame(win, { type: "clax:storage-access", granted: true });
      expect(went).toEqual([CODE, START]);
      expect(ctl.state.get().openInTab).toBe(`${SITE}/_clax/v/2/`);
      ctl.dispose();
    });

    it("is done once the page greets before its load", async () => {
      const { ctl, frame } = await started();
      codes(sent);
      const went = await goes();
      fromFrame(frame.contentWindow!, STATE);
      await vi.waitFor(() => expect(went.at(-1)).toBe(CODE));
      const win = frame.contentWindow!;
      win.postMessage = (() => {}) as Window["postMessage"];
      hello(win);
      frame.dispatchEvent(new Event("load"));
      frame.dispatchEvent(new Event("load"));
      expect(went).toEqual([CODE]);
      expect(ctl.state.get().openInTab).toBeNull();
      expect(frame.isConnected).toBe(true);
      ctl.dispose();
    });
  });

  it("app mode composer Send posts and sends; browser mode Post only posts", async () => {
    const t9 = thread("t9");
    const { ctl, frame } = await started({ routes: (url, init) => (init?.method === "POST" && url === `/api/artifacts/${ID}/threads` ? { thread: t9 } : undefined) });
    const anchor = t9.anchor;
    const posts = () => (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.filter(([, i]) => (i as RequestInit | undefined)?.method === "POST").map(([u]) => String(u));
    // A browser's view: Post posts, and nothing is sent.
    await ctl.submitDraft("first", { pickId: "p1", anchor, version: 2, clip: null, capturing: false, clipToken: "p1" });
    expect(posts()).toEqual([`/api/artifacts/${ID}/threads`]);
    // App mode: each post is handed to the app's hook, which sends it.
    const posted = vi.fn();
    const welcome = vi.fn((_file: string) => ({ app: true as const, restoreScroll: 40 }));
    ctl.app = { welcome, posted, dropped: () => {}, anchors: () => [] };
    await ctl.submitDraft("second", { pickId: "p2", anchor, version: 2, clip: null, capturing: false, clipToken: "p2" });
    expect(posted).toHaveBeenCalledWith(t9);
    // The welcome carries what the hook adds, for the page that greeted.
    const sent: { type: string }[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string }) => { sent.push(m); }) as Window["postMessage"];
    hello(frame.contentWindow!);
    expect(welcome).toHaveBeenCalledWith("index.html", false);
    expect(sent.find(m => m.type === "clax:welcome")).toEqual({ type: "clax:welcome", mode: "view", app: true, restoreScroll: 40 });
    ctl.dispose();
  });

  it("outlines the selected thread's area in a browser, but in app mode only a hovered thread's", async () => {
    const t9 = thread("t9");
    const { ctl, frame } = await started({ routes: (url, init) => (init?.method === "POST" && url === `/api/artifacts/${ID}/threads` ? { thread: t9 } : undefined) });
    const sent: { type: string; id?: string | null }[] = [];
    frame.contentWindow!.postMessage = ((m: { type: string }) => { sent.push(m); }) as Window["postMessage"];
    hello(frame.contentWindow!);
    const focuses = () => sent.filter(m => m.type === "clax:focus");
    /** The focus the shell sends after `act`, once it has. */
    const focusAfter = async (act: () => unknown) => {
      const n = focuses().length;
      await act();
      await vi.waitFor(() => expect(focuses().length).toBeGreaterThan(n));
      return focuses().at(-1)!.id ?? null;
    };
    const draft = (pickId: string) => ({ pickId, anchor: t9.anchor, version: 2, clip: null, capturing: false, clipToken: pickId });
    // A browser's view: the posted thread is selected, and its area outlined.
    expect(await focusAfter(() => ctl.submitDraft("first", draft("p1")))).not.toBeNull();
    expect(ctl.state.get().selected).toBe("t9");
    expect(await focusAfter(() => ctl.set({ selected: null }))).toBeNull();
    // App mode: the posted thread is selected, but no panel shows it, so nothing stays outlined.
    ctl.app = { welcome: () => ({ app: true as const }), posted: vi.fn(), dropped: () => {}, anchors: () => [] };
    expect(await focusAfter(() => ctl.submitDraft("second", draft("p2")))).toBeNull();
    expect(ctl.state.get().selected).toBe("t9");
    expect(await focusAfter(() => ctl.hover(t9))).not.toBeNull();
    expect(await focusAfter(() => ctl.hover(null))).toBeNull();
    ctl.dispose();
  });

  it("the_page_gets_the_declaration_in_force", async () => {
    const declaredOf = async (ctl: { host: unknown }) => ((await (ctl.host as { ready: Promise<{ env: { declared: unknown } }> }).ready).env.declared);
    const a = await started({ artifact: { capabilities: { net: { hosts: ["api.clax.invalid"] }, db: {} }, capabilities_in_force: { db: {} } } });
    expect(await declaredOf(a.ctl as never)).toEqual({ db: {} });
    a.ctl.dispose();
    const b = await started({ artifact: { capabilities: { net: { hosts: ["api.clax.invalid"] }, db: {} } } });
    expect(await declaredOf(b.ctl as never)).toEqual({});
    b.ctl.dispose();
  });

  it("shows_the_bar_only_when_the_daemon_says_the_viewer_may_approve", async () => {
    const pending = { version: 2, capabilities: ["net"], hosts: ["api.clax.invalid"], declaration_sha256: "a".repeat(64) };
    const may = await started({ artifact: { pending_capabilities: pending, may_approve: true } });
    expect(may.ctl.pending()).toEqual(pending);
    may.ctl.notNow();
    expect(may.ctl.pending()).toBeNull();
    may.ctl.dispose();
    const not = await started({ artifact: { pending_capabilities: pending, may_approve: false } });
    expect(not.ctl.pending()).toBeNull();
    not.ctl.dispose();
    const none = await started({ artifact: { may_approve: true, pending_capabilities: null } });
    expect(none.ctl.pending()).toBeNull();
    none.ctl.dispose();
  });

  it("a_stale_approval_refetches_and_shows_the_new_bar_without_retrying", async () => {
    const first = { version: 2, capabilities: ["net"], hosts: ["a.clax.invalid"], declaration_sha256: "a".repeat(64) };
    const second = { version: 2, capabilities: ["net"], hosts: ["a.clax.invalid", "b.clax.invalid"], declaration_sha256: "b".repeat(64) };
    let now = first;
    const puts: unknown[] = [];
    const { ctl } = await started({
      artifact: { pending_capabilities: first, may_approve: true },
      routes: (url, init) => {
        if (url.endsWith("/capability-approval") && init?.method === "PUT") {
          puts.push(JSON.parse(String(init.body)));
          now = second;
          return new Response(JSON.stringify({ error: { code: "stale_version", message: "the declaration changed", current: 2 } }), { status: 409 });
        }
        return url === `/api/artifacts/${ID}` ? { ...loaded, artifact: { ...loaded.artifact, may_approve: true, pending_capabilities: now } } : undefined;
      },
    });
    await ctl.approve();
    expect(puts).toEqual([{ version: 2, declaration_sha256: "a".repeat(64) }]);
    await vi.waitFor(() => expect(ctl.pending()).toEqual(second));
    expect(ctl.state.get().approving).toBe(false);
    expect(ctl.state.get().notice).toBeNull();
    ctl.dispose();
  });

  it("refetches_the_artifact_on_a_permissions_event", async () => {
    const pending = { version: 2, capabilities: ["shell"], hosts: [], declaration_sha256: "c".repeat(64) };
    let answer: Record<string, unknown> = { may_approve: true, pending_capabilities: pending };
    const { ctl, frame } = await started({
      artifact: answer,
      routes: url => (url === `/api/artifacts/${ID}` ? { ...loaded, artifact: { ...loaded.artifact, ...answer } } : undefined),
    });
    expect(ctl.pending()).toEqual(pending);
    const es = await streamOf(frame);
    answer = { may_approve: true, pending_capabilities: null, capabilities_in_force: {} };
    es.emit("permissions", { type: "permissions", artifact_id: ID });
    await vi.waitFor(() => expect(ctl.pending()).toBeNull());
    ctl.dispose();
  });

  /** A view whose frame was served `before` and has greeted; later answers
   * carry `answer.v` as `capabilities_in_force` (and `answer.pending` as the
   * bar's). `posted` is what the shell sends the frame, `assign` every
   * navigation of the shell. */
  async function servedWith(before: Record<string, unknown>, pending: unknown = null) {
    const answer: { v: Record<string, unknown>; pending: unknown; current: number } = { v: before, pending, current: loaded.artifact.current_version };
    const { nav } = await import("../nav");
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const started1 = await started({
      artifact: { capabilities: before, capabilities_in_force: before, may_approve: true, pending_capabilities: pending },
      routes: (url, init) => {
        if (url.endsWith("/capability-approval") && init?.method === "PUT") return { ok: true };
        return url === `/api/artifacts/${ID}` ? { ...loaded, artifact: { ...loaded.artifact, current_version: answer.current, may_approve: true, pending_capabilities: answer.pending, capabilities: { ...answer.v, net: { hosts: ["x.clax.invalid"] } }, capabilities_in_force: answer.v } } : undefined;
      },
    });
    const win = started1.frame.contentWindow!;
    const posted: { type: string; id?: string; name?: string; available?: boolean; granted?: boolean }[] = [];
    win.postMessage = ((m: { type: string }) => { posted.push(m); }) as Window["postMessage"];
    hello(win);
    const changes = () => posted.filter(m => m.type === "clax:available").map(m => [m.name, m.available]);
    /** What the shell answers the frame's `clax:use` of `name` now. */
    const use = async (name: string) => {
      const id = `u${posted.length}`;
      fromFrame(win, { type: "clax:use", id, name });
      await vi.waitFor(() => expect(posted.some(m => m.type === "clax:use-result" && m.id === id)).toBe(true));
      return posted.find(m => m.type === "clax:use-result" && m.id === id)!.granted;
    };
    return { ...started1, answer, assign, posted, changes, use };
  }

  it("an_approval_reaches_the_open_page_without_a_reload", async () => {
    const pending = { version: 2, capabilities: ["shell"], hosts: [], declaration_sha256: "d".repeat(64) };
    const { ctl, answer, assign, changes, use } = await servedWith({ db: {} }, pending);
    expect(await use("shell")).toBe(false);
    assign.mockClear();
    answer.v = { db: {}, shell: {} };
    answer.pending = null;
    await ctl.approve();
    await vi.waitFor(() => expect(changes()).toEqual([["shell", true]]));
    expect(await use("shell")).toBe(true);
    expect(ctl.pending()).toBeNull();
    expect(ctl.state.get().approving).toBe(false);
    expect(assign).not.toHaveBeenCalled();
    ctl.dispose();
  });

  it("a_permissions_event_that_removes_a_name_tells_the_page_without_a_reload", async () => {
    const { ctl, frame, answer, assign, changes, use } = await servedWith({ shell: {}, db: {} });
    expect(await use("shell")).toBe(true);
    const es = await streamOf(frame);
    assign.mockClear();
    answer.v = { db: {} };
    es.emit("permissions", { type: "permissions", artifact_id: ID });
    await vi.waitFor(() => expect(changes()).toEqual([["shell", false]]));
    expect(await use("shell")).toBe(false);
    expect(assign).not.toHaveBeenCalled();
    ctl.dispose();
  });

  it("a_ready_after_a_missed_event_tells_the_page_the_same_way", async () => {
    const { ctl, frame, answer, assign, changes } = await servedWith({ db: {} });
    const es = await streamOf(frame);
    assign.mockClear();
    answer.v = { db: {}, shell: {} };
    es.emit("ready", { type: "ready" });
    await vi.waitFor(() => expect(changes()).toEqual([["shell", true]]));
    answer.v = { db: {} };
    es.emit("ready", { type: "ready" });
    await vi.waitFor(() => expect(changes()).toEqual([["shell", true], ["shell", false]]));
    expect(assign).not.toHaveBeenCalled();
    ctl.dispose();
  });

  it("a_changed_net_host_list_tells_the_page_net_stays_and_fetches_judge_the_new_hosts", async () => {
    const { ctl, frame, answer, assign, changes, use, posted } = await servedWith({ net: { hosts: ["a.clax.invalid", "b.clax.invalid"] } });
    const es = await streamOf(frame);
    assign.mockClear();
    answer.v = { net: { hosts: ["a.clax.invalid"] } };
    es.emit("permissions", { type: "permissions", artifact_id: ID });
    await vi.waitFor(() => expect(changes()).toEqual([["net", true]]));
    expect(await use("net")).toBe(true);
    const win = frame.contentWindow!;
    fromFrame(win, { type: "clax:call", id: "c1", ns: "net", method: "fetch", args: [{ url: "https://b.clax.invalid/x" }] });
    await vi.waitFor(() => expect(posted.find(m => m.type === "clax:call-result" && m.id === "c1")).toMatchObject({ ok: false, error: { code: "not_declared" } }));
    // An event that changes nothing in force tells the page nothing.
    es.emit("permissions", { type: "permissions", artifact_id: ID });
    await settled();
    expect(changes()).toEqual([["net", true]]);
    expect(assign).not.toHaveBeenCalled();
    ctl.dispose();
  });

  it("a_name_that_needs_no_approval_added_is_not_told_live_and_offers_reload", async () => {
    const { ctl, frame, answer, assign, changes } = await servedWith({ shell: {} });
    const es = await streamOf(frame);
    assign.mockClear();
    answer.v = { shell: {}, db: {} };
    es.emit("permissions", { type: "permissions", artifact_id: ID });
    await vi.waitFor(() => expect(ctl.state.get().declarationStale).toBe(true));
    expect(changes()).toEqual([]);
    expect(assign).not.toHaveBeenCalled();
    // Back to the declaration served: the offer goes.
    answer.v = { shell: {} };
    es.emit("permissions", { type: "permissions", artifact_id: ID });
    await vi.waitFor(() => expect(ctl.state.get().declarationStale).toBe(false));
    expect(changes()).toEqual([]);
    ctl.dispose();
  });

  it("a_name_that_needs_no_approval_removed_reloads_at_once_and_is_not_told_live", async () => {
    const { ctl, frame, answer, assign, changes } = await servedWith({ shell: {}, db: {} });
    const es = await streamOf(frame);
    assign.mockClear();
    answer.v = { shell: {} };
    es.emit("ready", { type: "ready" });
    await vi.waitFor(() => expect(assign).toHaveBeenCalledTimes(1));
    expect(changes()).toEqual([]);
    ctl.dispose();
  });

  it("a_frame_on_an_older_version_hears_nothing_live_of_the_current_versions_declaration", async () => {
    const { ctl, frame, answer, assign, changes } = await servedWith({ db: {} });
    const es = await streamOf(frame);
    assign.mockClear();
    // Version 3 is out and its shell was approved; the frame still shows 2.
    answer.current = 3;
    answer.v = { db: {}, shell: {} };
    es.emit("permissions", { type: "permissions", artifact_id: ID });
    await vi.waitFor(() => expect(ctl.state.get().declarationStale).toBe(true));
    expect(changes()).toEqual([]);
    expect(assign).not.toHaveBeenCalled();
    // Version 3 drops db: the older frame reloads, as before.
    answer.v = { shell: {} };
    es.emit("permissions", { type: "permissions", artifact_id: ID });
    await vi.waitFor(() => expect(assign).toHaveBeenCalledTimes(1));
    expect(changes()).toEqual([]);
    ctl.dispose();
  });

  it("declarationMoved_tells_removal_from_addition_and_onlyGatedMoved_names_approval_changes", async () => {
    const { declarationMoved, onlyGatedMoved } = await import("./artifact-controller");
    expect(declarationMoved({ db: {} }, { db: {} })).toBe("same");
    expect(declarationMoved({ db: {} }, { db: {}, shell: {} })).toBe("added");
    expect(declarationMoved({ db: {}, shell: {} }, { db: {} })).toBe("removed");
    expect(declarationMoved({ net: { hosts: ["a", "b"] } }, { net: { hosts: ["a"] } })).toBe("removed");
    expect(declarationMoved({ net: { hosts: ["a"] } }, { net: { hosts: ["a", "b"] } })).toBe("added");
    expect(onlyGatedMoved({ db: {} }, { db: {}, shell: {}, net: { hosts: ["a"] } })).toBe(true);
    expect(onlyGatedMoved({ db: {} }, { db: {}, room: {} })).toBe(false);
    expect(onlyGatedMoved({ comments: {} }, { comments: { composer_only: true } })).toBe(false);
    expect(onlyGatedMoved({ db: {}, shell: {} }, {})).toBe(false);
  });

  it("carries app=1 in its URLs and no other query", async () => {
    const { ctl } = await started();
    history.replaceState(null, "", `/a/${ID}?thread=t1`);
    expect(ctl.here(null)).toBe(`/a/${ID}`);
    expect(ctl.here(1)).toBe(`/a/${ID}/v/1`);
    history.replaceState(null, "", `/a/${ID}?thread=t1&app=1`);
    expect(ctl.here(null)).toBe(`/a/${ID}?app=1`);
    ctl.dispose();
  });
});
