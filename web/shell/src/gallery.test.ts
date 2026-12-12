import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { relativeTime } from "./format";
import { LOAD_RETRY } from "./reach";
import { FakeWorker, workerWith } from "./test/fake-worker";
import { freshModules } from "./test/modules";
import { settled } from "./test/settled";
import { MOUNT_TIMEOUT_MS, WAIT_MS } from "./test/timeouts";

describe("relativeTime", () => {
  const now = new Date("2026-09-28T12:00:00Z");
  it("buckets", () => {
    expect(relativeTime("2026-09-28T11:59:40Z", now)).toBe("just now");
    expect(relativeTime("2026-09-28T11:55:00Z", now)).toBe("5 min ago");
    expect(relativeTime("2026-09-28T09:00:00Z", now)).toBe("3 h ago");
    expect(relativeTime("2026-09-26T12:00:00Z", now)).toBe("2 d ago");
    expect(relativeTime("2026-01-01T00:00:00Z", now)).toBe("2026-01-01");
  });
});

/** Polls until `check` returns a truthy value; fails after `WAIT_MS`. */
async function waitFor<T>(check: () => T | null | undefined | false, what = "condition"): Promise<T> {
  const deadline = Date.now() + WAIT_MS;
  for (;;) {
    const v = check();
    if (v) return v;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await new Promise(r => setTimeout(r, 10));
  }
}
const ARTIFACTS = [
  { id: "7q3k9mzx2b4t", title: "Pinned one", description: "d", icon: "chart", pinned: true, current_version: 3, updated_at: "2026-09-28T11:00:00Z" },
  { id: "aaaaaaaaaaaa", title: "Other", description: "sales report", icon: null, pinned: false, current_version: 1, updated_at: "2026-09-27T11:00:00Z" },
];

type Call = { url: string; method: string; body?: string };
/** The tags the list's artifacts carry, by artifact ID. */
let tagsOn: Record<string, { id: string; name: string; colour: string }[]> = {};
/** Fields a single-artifact list answer changes, by artifact ID. */
let edits: Record<string, Record<string, unknown>> = {};
const ATTENTION = { artifacts: { aaaaaaaaaaaa: { addressed: [], addressed_v: null, new_replies: ["t"], open_in: ["t"], seen: 1 } } };
/** The inbox's owner routes: the summary and open questions, or 403 (not the owner). */
type Inbox = { summary: Record<string, unknown>; questions: unknown[] } | 403;
function stubApi(tokenStatus: number = 200, attention: "ok" | "fail" | "none" = "none", inbox?: Inbox) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    calls.push({ url, method: init?.method ?? "GET", body: init?.body as string | undefined });
    if (inbox && /^\/api\/(inbox|questions)/.test(url)) {
      if (inbox === 403) return new Response(JSON.stringify({ error: { code: "forbidden" } }), { status: 403 });
      return new Response(JSON.stringify(url.startsWith("/api/inbox/summary") ? inbox.summary : { questions: inbox.questions, open: inbox.questions.length }));
    }
    if (url.endsWith("/api/viewers/me/attention")) {
      if (attention === "fail") throw new Error("network");
      if (attention === "ok") return new Response(JSON.stringify(ATTENTION));
    }
    if (url.endsWith("/api/artifacts")) return new Response(JSON.stringify({ artifacts: ARTIFACTS.map(a => (tagsOn[a.id] ? { ...a, tags: tagsOn[a.id] } : a)) }));
    const one = url.match(/^\/api\/artifacts\?artifact=(\w+)$/);
    if (one) return new Response(JSON.stringify({ artifacts: ARTIFACTS.filter(a => a.id === one[1]).map(a => ({ ...a, ...edits[a.id] })) }));
    if (url.startsWith("/api/viewers/me/attention?artifact=")) return new Response(JSON.stringify({ artifacts: {} }));
    if (url.includes("haiku")) return new Response(JSON.stringify(["one\ntwo\nthree"]));
    if (url.endsWith("/api/viewers/me")) return new Response(JSON.stringify({ viewer: { public_id: "v1", display_name: "Ada", created_at: "2026-09-01T00:00:00Z" } }));
    if (url.endsWith("/api/token")) return tokenStatus === 200 ? new Response(JSON.stringify({ token: "t" })) : new Response("{}", { status: tokenStatus });
    if (init?.method === "PATCH") return new Response(JSON.stringify({ artifact: ARTIFACTS[0] }));
    if (init?.method === "DELETE") return new Response(null, { status: 204 });
    return new Response("{}", { status: 404 });
  }));
  return calls;
}

// The mounted gallery's teardown: its footer haiku resolves a lazy import, so
// each test unmounts its gallery before the next resets the module registry.
let unmountGallery: (() => void) | null = null;

async function mountGallery(props: Record<string, unknown> = {}) {
  const { default: Gallery } = await import("./ui/Gallery.svelte");
  // From the same module registry as the gallery (each test resets it), so
  // both use one Svelte runtime.
  const { mount } = await import("./test/svelte");
  const { root, unmount } = mount(Gallery, props);
  unmountGallery = unmount;
  await waitFor(() => root.querySelector("a.card, .empty, .empty-gallery"), "gallery to render");
  return root;
}

describe("the card's version badge", () => {
  const strip = (t: string) => t.replace(/\/\*[\s\S]*?\*\//g, "");
  const css = strip(readFileSync(join(__dirname, "theme.css"), "utf8"));
  const rule = (sel: string) => [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].filter(m => m[1].trim() === sel).map(m => m[2]).join(";");
  it("is quiet: muted, no bigger than the meta line, and enlarged by no group or width", () => {
    const v = rule(".card .v");
    expect(v).toMatch(/color: var\(--muted\)/);
    const size = Number(/font: \d+ (\d+(?:\.\d+)?)px/.exec(v)![1]);
    const meta = Number(/font-size: (\d+(?:\.\d+)?)px/.exec(rule(".card .by"))![1]);
    expect(size).toBeLessThanOrEqual(meta);
    // Only the one rule sizes it: neither the phone width nor the "needs
    // your eyes" group sets a display size on it again.
    expect(css.match(/\.card \.v\b/g)).toHaveLength(1);
    expect(strip(readFileSync(join(__dirname, "ui/NeedsGroup.svelte"), "utf8"))).not.toMatch(/\.v\b/);
  });
});

describe("Gallery", { timeout: MOUNT_TIMEOUT_MS }, () => {
  beforeEach(freshModules);
  afterEach(() => { unmountGallery?.(); unmountGallery = null; vi.unstubAllGlobals(); document.body.replaceChildren(); edits = {}; });

  it("renders cards led by the title, with the version as a badge on the meta line, the link, and no description", async () => {
    stubApi();
    const root = await mountGallery();
    const cards = root.querySelectorAll("a.card");
    expect(cards.length).toBe(2);
    expect(cards[0].getAttribute("href")).toBe("/a/7q3k9mzx2b4t");
    expect(cards[0].textContent).toContain("Pinned one");
    expect(cards[0].querySelector(".v")?.textContent).toBe("v3");
    // The title comes first; the version heads the meta line, shown as
    // "v3" to the eye and said as "Version 3" to a screen reader.
    expect(cards[0].querySelector(".cb2")?.firstElementChild?.tagName).toBe("H3");
    const v = cards[0].querySelector(".by > .v")!;
    expect(v.getAttribute("aria-hidden")).toBe("true");
    expect(v.nextElementSibling?.className).toBe("sr");
    expect(v.nextElementSibling?.textContent).toBe("Version 3, ");
    expect(cards[0].querySelector("p")).toBeNull();
    // One star: the owner's Pin button's, not the title's too.
    expect(root.querySelector('.card-tools button[title="Unpin"]')).not.toBeNull();
    expect(root.querySelectorAll(".card-wrap")[0].textContent!.match(/★/g)).toHaveLength(1);
    expect(cards[0].querySelector(".pin")).toBeNull();
    expect(cards[1].querySelector(".by")?.textContent).toContain("command line");
    expect(root.querySelector(".gbar .sub")?.textContent).toBe("local artifacts · seen as Ada");
  });

  it("retries a first list that found no Clax (a CDN's page) until Clax answers, and shows no failure meanwhile", async () => {
    stubApi();
    const base = fetch as unknown as (u: string, i?: RequestInit) => Promise<Response>;
    let down = true;
    vi.stubGlobal("fetch", vi.fn(async (u: string, i?: RequestInit) => (down && u === "/api/artifacts" ? new Response("error code: 1016", { status: 530, headers: { "content-type": "text/plain" } }) : base(u, i))));
    const { default: Gallery } = await import("./ui/Gallery.svelte");
    const { mount } = await import("./test/svelte");
    const { root, unmount } = mount(Gallery, {});
    unmountGallery = unmount;
    const clock = (globalThis as unknown as { claxTestClock: { dueIn(l: string): number | null; advance(ms: number): number } }).claxTestClock;
    await waitFor(() => clock.dueIn(LOAD_RETRY) !== null, "the retry's wait");
    expect(root.querySelector(".empty")).toBeNull();
    down = false;
    clock.advance(clock.dueIn(LOAD_RETRY)!);
    await waitFor(() => root.querySelectorAll("a.card").length === 2, "the list");
  });

  it("names a hosted daemon's site in the bar, for its owner and for anyone else", async () => {
    for (const [token, hostedMe] of [[200, false], [403, true]] as const) {
      await freshModules();
      const calls = stubApi(token);
      const plain = globalThis.fetch as (u: string, i?: RequestInit) => Promise<Response>;
      vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
        if (url === "/api/token" && token === 200) return new Response(JSON.stringify({ token: "cxo_shell" }));
        if (url === "/api/hosted/me" && hostedMe) return new Response(JSON.stringify({ origin: "https://clax.example", setup_open: false, signed_in: true, person: null }));
        return plain(url, init);
      }));
      const root = await mountGallery();
      await waitFor(() => root.querySelector(".gbar .sub")?.textContent?.startsWith(location.host), `the site in the bar (token ${token})`);
      expect(root.querySelector(".gbar .sub")?.textContent).toBe(`${location.host} · seen as Ada`);
      expect(calls.length).toBeGreaterThan(0);
      // Signing out is in Settings: the bar has no menu of its own for it.
      expect(root.querySelector(".gbar .sub button, .gbar .acct-btn")).toBeNull();
      unmountGallery?.(); unmountGallery = null; vi.unstubAllGlobals(); document.body.replaceChildren();
    }
  });

  it("puts the pinned artifact first even when the API lists it second", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.endsWith("/api/artifacts")) return new Response(JSON.stringify({ artifacts: [ARTIFACTS[1], ARTIFACTS[0]] }));
      return new Response("{}", { status: 404 });
    }));
    const root = await mountGallery();
    const cards = root.querySelectorAll("a.card");
    expect(cards[0].getAttribute("href")).toBe("/a/7q3k9mzx2b4t");
    expect(cards[1].getAttribute("href")).toBe("/a/aaaaaaaaaaaa");  });

  it("shows one three-line haiku in the footer once the list loads", async () => {
    stubApi();
    const root = await mountGallery();
    const pre = await waitFor(() => root.querySelector(".gfoot pre"), "the footer haiku");
    expect(pre.textContent!.split("\n")).toHaveLength(3);
  });

  it("labels agent-published cards with the harness and a green dot only while the session is live", async () => {
    const owned = (id: string, live: boolean) => ({ ...ARTIFACTS[1], id, owner_session_id: "s" + id, owner_live: live, owner_harness: "claude-code" });
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.endsWith("/api/artifacts")) return new Response(JSON.stringify({ artifacts: [owned("live00000000", true), owned("gone00000000", false), ARTIFACTS[1]] }));
      return new Response("{}", { status: 404 });
    }));
    const root = await mountGallery();
    const cards = root.querySelectorAll("a.card");
    expect(cards[0].querySelector(".by")?.textContent).toContain("claude-code");
    expect(cards[0].querySelector(".live-dot")).not.toBeNull();
    expect(cards[1].querySelector(".by")?.textContent).toContain("claude-code");
    expect(cards[1].querySelector(".live-dot")).toBeNull();
    expect(cards[2].querySelector(".by")?.textContent).not.toContain("claude-code");
    expect(cards[2].querySelector(".by")?.textContent).toContain("command line");
  });

  it("marks a live page's card Live and names its page by URL", async () => {
    const live = { ...ARTIFACTS[1], id: "live00000000", title: "Settings", kind: "live", live: { origin: "http://localhost:5173", path: "/settings", page_url: "http://localhost:5173/settings" } };
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.endsWith("/api/artifacts")) return new Response(JSON.stringify({ artifacts: [live, ARTIFACTS[1]] }));
      return new Response("{}", { status: 404 });
    }));
    const root = await mountGallery();
    const cards = root.querySelectorAll("a.card");
    // At the cards' first render, with the other markers.
    expect(cards[0].querySelector(".chip.live")?.textContent).toBe("Live");
    expect(cards[0].querySelector(".by")?.textContent).toContain("localhost:5173/settings");
    expect(cards[0].querySelector(".by")?.textContent).not.toContain("command line");
    expect(cards[1].querySelector(".chip.live")).toBeNull();
  });

  it("shows a working chip on a card an agent works on, none on the others, and the roster in the footer", async () => {
    const working = [{ key: "k", agent: "a_1111aaaa", harness: "claude", message: null, thread_ids: [], started_at: "2026-09-28T11:00:00Z", last_heartbeat: "2026-09-28T11:00:00Z" }];
    const parts = { people: [{ public_id: "v1", display_name: "Ada", seen: null }], agents: [{ handle: "a_1111aaaa", harness: "claude", live: true }] };
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.endsWith("/api/artifacts")) return new Response(JSON.stringify({ artifacts: [{ ...ARTIFACTS[0], working, participants: parts }, ARTIFACTS[1]] }));
      return new Response("{}", { status: 404 });
    }));
    const root = await mountGallery();
    const cards = root.querySelectorAll("a.card");
    // The chips and rosters are there at the cards' first render, from the list.
    expect(Array.from(cards[0].querySelectorAll(".chip.ag")).map(c => c.textContent)).toEqual(["claude working"]);
    expect(cards[1].querySelector(".chip.ag")).toBeNull();
    expect(cards[1].querySelector(".mks")).toBeNull();
    expect(cards[0].querySelector(".ft .agt .tok.work")?.textContent).toBe("cl");
  });

  it("floats what needs this viewer's eyes above everything else, with its markers and the version last seen", async () => {
    stubApi(200, "ok");
    const root = await mountGallery();
    const needs = await waitFor(() => root.querySelector(".grp.needs"), "the needs group");
    expect(needs.querySelector("h2")?.textContent).toContain("Needs your eyes");
    const other = needs.querySelector(".card-wrap")!;
    expect(other.textContent).toContain("Other");
    expect(other.querySelector(".chip.rep")?.textContent).toBe("1 new reply");
    expect(other.querySelector(".chip.oth")?.textContent).toBe("1 open");
    expect(other.querySelector(".ft .seen")?.textContent).toBe("seen v1");
    const rest = root.querySelector(".grp.rest")!;
    expect(rest.querySelector("h2")?.textContent).toContain("Everything else");
    expect(rest.textContent).toContain("Pinned one");
    expect(rest.textContent).not.toContain("Other");
  });

  it("leads with the inbox's unread summary for the owner: the two oldest questions as cards, then the newest rows, then how many more", async () => {
    const { item, view } = await import("./q/fixtures");
    const qs = [1, 2, 3].map(n => view({ id: `Q${n}`, created_at: `2026-10-07T09:0${n}:00.000Z` }));
    FakeWorker.all = [];
    vi.stubGlobal("SharedWorker", FakeWorker);
    stubApi(200, "ok", { summary: { unread: 5, waiting: 3, questions: qs, latest: [item("reply")] }, questions: qs });
    const root = await mountGallery();
    (await workerWith("inbox", "questions")).live(["inbox", "questions"]);
    const sum = await waitFor(() => root.querySelector<HTMLElement>(".inbox-sum:not([hidden]) .qcard") && root.querySelector<HTMLElement>(".inbox-sum"), "the inbox summary");
    const needs = await waitFor(() => root.querySelector(".grp.needs"), "the needs group");
    expect(sum.compareDocumentPosition(needs) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(sum.querySelector("h2")!.textContent).toBe("Inbox · 5 unread");
    expect([...sum.querySelectorAll<HTMLElement>(".qcard")].map(c => c.dataset.question)).toEqual(["Q1", "Q2"]);
    const more = [...sum.querySelectorAll<HTMLAnchorElement>("a.more")];
    expect(more.map(a => [a.textContent, a.getAttribute("href")])).toEqual([["1 more question in the inbox", "/inbox?kind=question"], ["1 more in the inbox", "/inbox"]]);
    expect([...sum.querySelectorAll(".irow")].map(r => r.getAttribute("data-item"))).toEqual([item("reply").id]);
    // And Inbox in the header, with the count of what waits on the person, not of what is unread.
    expect(root.querySelector(".gbar .inbox-link .count")!.textContent).toBe("3");
  });

  it("shows no summary when nothing is unread", async () => {
    FakeWorker.all = [];
    vi.stubGlobal("SharedWorker", FakeWorker);
    stubApi(200, "ok", { summary: { unread: 0, questions: [], latest: [] }, questions: [] });
    const root = await mountGallery();
    (await workerWith("inbox", "questions")).live(["inbox", "questions"]);
    await waitFor(() => root.querySelector(".gbar .inbox-link"), "the Inbox link");
    expect(root.querySelector<HTMLElement>(".inbox-sum")!.hidden).toBe(true);
    expect(root.querySelector(".gbar .inbox-link .count")).toBeNull();
  });

  it("asks no more whether it is the owner's browser, and loads no question module, once it is gone", async () => {
    for (const late of [200, 500]) {
      FakeWorker.all = [];
      vi.stubGlobal("SharedWorker", FakeWorker);
      // The question module, if anything imports it.
      let loaded = false;
      vi.doMock("./q/index.ts", () => { loaded = true; return { start() {}, stop() {} }; });
      const calls = stubApi(500, "ok");
      const real = globalThis.fetch as (url: string, init?: RequestInit) => Promise<Response>;
      // The owner check's own token request (uncached) is answered only once the gallery is gone.
      let answer!: () => void;
      const held = new Promise<void>(r => { answer = r; });
      const asked = () => calls.filter(c => c.url === "/api/token" && c.method === "owner").length;
      vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
        if (url === "/api/token" && init?.cache === "no-store") {
          calls.push({ url, method: "owner" });
          await held;
          return new Response(late === 200 ? JSON.stringify({ token: "t" }) : "{}", { status: late });
        }
        return real(url, init);
      }));
      await mountGallery();
      await waitFor(() => asked() > 0, "the owner check");
      unmountGallery?.();
      unmountGallery = null;
      vi.useFakeTimers();
      try {
        answer();
        // Past the first retry's backoff (at most 600 ms).
        await vi.advanceTimersByTimeAsync(2000);
      } finally {
        vi.useRealTimers();
      }
      await vi.dynamicImportSettled();
      expect(asked(), String(late)).toBe(1);
      expect(loaded, String(late)).toBe(false);
      expect(calls.some(c => /^\/api\/(inbox|questions)/.test(c.url)), String(late)).toBe(false);
      vi.doUnmock("./q/index.ts");
      await freshModules();
    }
  });

  it("loads nothing of the inbox, and asks nothing of it, for a browser with none", async () => {
    FakeWorker.all = [];
    vi.stubGlobal("SharedWorker", FakeWorker);
    // No token, and the inbox refused: neither the owner's browser nor a connected person's (a LAN viewer).
    const calls = stubApi(403, "ok", 403);
    const root = await mountGallery();
    await workerWith("gallery");
    await waitFor(() => calls.some(c => c.url === "/api/viewers/me"), "the viewer lookup");
    await settled();
    expect(root.querySelector(".inbox-sum, .inbox-link")).toBeNull();
    expect(FakeWorker.all.some(w => w.topics.includes("inbox"))).toBe(false);
    expect(calls.some(c => /^\/api\/(inbox|questions)/.test(c.url))).toBe(false);
  });

  it("shows no inbox at /inbox to a browser with none, and fetches nothing of it", async () => {
    history.replaceState(null, "", "/inbox");
    try {
      const calls = stubApi(403, "ok", 403);
      const root = await mountGallery();
      await waitFor(() => root.querySelector("main .empty"), "the note");
      expect(root.querySelector("main .empty")!.textContent).toContain("This browser has no inbox");
      expect(root.querySelector(".inbox, .inbox-link")).toBeNull();
      expect(calls.some(c => /^\/api\/(inbox|questions|artifacts)/.test(c.url))).toBe(false);
    } finally {
      history.replaceState(null, "", "/");
    }
  });

  it("without attention shows every card in one group and no needs group", async () => {
    stubApi(200, "fail");
    const root = await mountGallery();
    expect(root.querySelector(".ft .ros")).not.toBeNull();
    expect(root.querySelector(".grp.needs")).toBeNull();
    expect(root.querySelectorAll(".card-wrap").length).toBe(2);
    expect(root.querySelector(".grp.rest h2")?.textContent).toContain("Artifacts");
  });

  it("shows the mark with its halves apart when the gallery is empty", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url: string) => url.endsWith("/api/artifacts") ? new Response(JSON.stringify({ artifacts: [] })) : new Response("{}", { status: 404 })));
    const root = await mountGallery();
    expect(root.querySelector(".empty-gallery .mark[data-apart]")).not.toBeNull();
    expect(root.textContent).toContain("When an agent publishes a page, it lands here.");
    expect(root.textContent).toContain("clax publish");
  });

  it("marks a tenth version with the rally chip", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.endsWith("/api/artifacts")) return new Response(JSON.stringify({ artifacts: [{ ...ARTIFACTS[0], current_version: 10 }, ARTIFACTS[1]] }));
      return new Response("{}", { status: 404 });
    }));
    const root = await mountGallery();
    const cards = root.querySelectorAll("a.card");
    expect(cards[0].querySelector(".chip.rally")?.textContent).toBe("rally of 10");
    expect(cards[1].querySelector(".chip.rally")).toBeNull();
  });

  it("search narrows cards by title and description", async () => {
    stubApi();
    const root = await mountGallery();
    const input = root.querySelector("input[type=search]") as HTMLInputElement;
    expect(input.placeholder).toBe("Search artifacts");
    expect(input.getAttribute("aria-label")).toBe("Search artifacts");
    input.value = "SALES";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await waitFor(() => root.querySelectorAll("a.card").length === 1, "one card");
    const cards = root.querySelectorAll("a.card");
    expect(cards[0].textContent).toContain("Other");
    input.value = "pinned";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await waitFor(() => root.querySelector("a.card")?.textContent?.includes("Pinned one"), "pinned card");
    expect(root.querySelectorAll("a.card").length).toBe(1);
  });

  it("without a token renders no buttons", async () => {
    const calls = stubApi(403);
    const root = await mountGallery();
    await waitFor(() => calls.some(c => c.url.endsWith("/api/token")), "token request");
    await new Promise(r => setTimeout(r, 0));
    expect(root.querySelectorAll(".card-wrap").length).toBe(2);
    expect(root.querySelectorAll(".card-tools button").length).toBe(0);
    // Without the Pin button, the title carries the pinned star.
    expect(root.querySelectorAll(".card-wrap")[0].querySelector(".pin")).not.toBeNull();
    expect(root.querySelectorAll(".card-wrap")[0].textContent!.match(/★/g)).toHaveLength(1);
  });

  it("pin button sends PATCH with pinned true and refetches that card", async () => {
    const calls = stubApi();
    const root = await mountGallery();
    // The live refreshes load with the haiku, once the cards are on screen.
    await waitFor(() => root.querySelector(".gfoot"), "the live module to load");
    const pin = await waitFor(() => root.querySelectorAll(".card-wrap")[1]?.querySelector('button[title="Pin"]') as HTMLButtonElement | null, "pin button");
    const wrap = root.querySelectorAll(".card-wrap")[1];
    expect(wrap.querySelector("a button")).toBeNull();
    expect(pin.getAttribute("aria-label")).toBe("Pin Other");
    edits = { aaaaaaaaaaaa: { pinned: true } };
    pin.click();
    await waitFor(() => root.querySelector('button[aria-label="Unpin Other"]'), "the card to show its pin");
    const patch = calls.find(c => c.method === "PATCH")!;
    expect(patch.url).toBe("/api/artifacts/aaaaaaaaaaaa");
    expect(JSON.parse(patch.body!)).toEqual({ pinned: true });
    expect(calls.filter(c => c.method === "GET" && c.url.startsWith("/api/artifacts")).map(c => c.url)).toEqual(["/api/artifacts", "/api/artifacts?artifact=aaaaaaaaaaaa"]);
  });

  it("a version on the gallery topic updates its card in place, fetching only this viewer's attention on it", async () => {
    FakeWorker.all = [];
    vi.stubGlobal("SharedWorker", FakeWorker);
    const calls = stubApi(200, "ok");
    const root = await mountGallery();
    // The question module holds its topics too, which have not gone live.
    const w = await workerWith("gallery", "inbox", "questions");
    const before = calls.length;
    w.emit("gallery", "version", { artifact_id: "aaaaaaaaaaaa", n: 2, title: "Other", at: "2026-09-28T11:30:00Z" });
    const card = () => Array.from(root.querySelectorAll("a.card")).find(c => c.textContent!.includes("Other"));
    await waitFor(() => card()?.querySelector(".v")?.textContent === "v2", "the card to show v2");
    await waitFor(() => calls.length > before, "the attention request");
    expect(calls.slice(before).map(c => c.url).sort()).toEqual(["/api/viewers/me/attention?artifact=aaaaaaaaaaaa"]);
    expect(Array.from(root.querySelectorAll("a.card")).find(c => c.textContent!.includes("Pinned one"))?.querySelector(".v")?.textContent).toBe("v3");
  });

  it("renders its content once, grouped, with the summary above it, and never an ungrouped list first", async () => {
    const { item, view } = await import("./q/fixtures");
    const qs = [view({ id: "Q1", created_at: "2026-10-07T09:01:00.000Z" })];
    FakeWorker.all = [];
    vi.stubGlobal("SharedWorker", FakeWorker);
    stubApi(200, "ok", { summary: { unread: 2, questions: qs, latest: [item("reply")] }, questions: qs });
    // Each change to the page: whether it shows cards, the needs group, the summary and the skeleton.
    const seen: string[] = [];
    const host = document.createElement("div");
    document.body.append(host);
    const look = () => {
      const q = (sel: string) => (host.querySelector(sel) ? 1 : 0);
      const now = `cards ${q("a.card")} needs ${q(".grp.needs")} summary ${q(".inbox-sum:not([hidden]) .qcard")} skeleton ${q(".gskel")} sub ${host.querySelector(".gbar .sub")?.textContent ?? ""}`;
      if (seen.at(-1) !== now) seen.push(now);
    };
    new MutationObserver(look).observe(host, { childList: true, subtree: true, characterData: true });
    const { default: Gallery } = await import("./ui/Gallery.svelte");
    const { mount } = await import("./test/svelte");
    const m = mount(Gallery, {}, host);
    unmountGallery = m.unmount;
    await waitFor(() => host.querySelector("a.card"), "the cards");
    look();
    expect(seen.filter(x => x.startsWith("cards 1"))).toEqual(["cards 1 needs 1 summary 1 skeleton 0 sub local artifacts · seen as Ada"]);
    expect(seen.some(x => /^cards 0 .* skeleton 0/.test(x))).toBe(false);
    // The subtitle is written once, in its final form.
    expect([...new Set(seen.map(x => x.replace(/.* sub /, "")).filter(Boolean))]).toEqual(["local artifacts · seen as Ada"]);
  });

  it("renders the daemon's first-load data at mount, asking nothing it holds", async () => {
    const calls = stubApi(403);
    const boot: import("./view/gallery-boot").GalleryBoot = {
      v: 1, kind: "gallery",
      status: { viewer: 200, hosted: 404, feedback: 200, bot: 404, summary: 403, artifacts: 200, attention: 200, questions: 403 },
      viewer: { viewer: { public_id: "v1", display_name: "Ada" }, may_create: false }, hosted: null, feedback: { enabled: false }, bot: null, inbox: false,
      summary: null, artifacts: { artifacts: ARTIFACTS }, attention: ATTENTION, questions: null,
    };
    const { default: Gallery } = await import("./ui/Gallery.svelte");
    const { mount } = await import("./test/svelte");
    const m = mount(Gallery, { boot });
    unmountGallery = m.unmount;
    // At mount, before any request answers: the header and the grouped cards.
    expect(m.root.querySelector(".gbar .sub")!.textContent).toBe("local artifacts · seen as Ada");
    expect(m.root.querySelector(".grp.needs a.card h3")!.textContent).toBe("Other");
    expect(m.root.querySelector(".grp.rest a.card h3")!.textContent).toContain("Pinned one");
    expect(m.root.querySelector(".gskel")).toBeNull();
    await waitFor(() => m.root.querySelector(".gfoot"), "the live module");
    const asked = calls.map(c => c.url).filter(u => !u.includes("haiku"));
    expect(asked.filter(u => ["/api/viewers/me", "/api/hosted/me", "/api/me/bot", "/_app/feedback/config", "/api/artifacts", "/api/viewers/me/attention"].includes(u))).toEqual([]);
  });

  it("delete calls DELETE only after confirm", async () => {
    const calls = stubApi();
    const confirmSpy = vi.fn(() => false);
    vi.stubGlobal("confirm", confirmSpy);
    const root = await mountGallery();
    const del = await waitFor(() => root.querySelector('button[title="Delete"]') as HTMLButtonElement | null, "delete button");
    del.click();
    expect(confirmSpy).toHaveBeenCalledWith('Delete "Pinned one"? This removes every version.');
    expect(calls.some(c => c.method === "DELETE")).toBe(false);
    confirmSpy.mockReturnValue(true);
    del.click();
    const d = await waitFor(() => calls.find(c => c.method === "DELETE"), "DELETE request");
    expect(d.url).toBe("/api/artifacts/7q3k9mzx2b4t");
  });
});

describe("the gallery's pending states", { timeout: MOUNT_TIMEOUT_MS }, () => {
  beforeEach(async () => { await freshModules(); FakeWorker.all = []; vi.stubGlobal("SharedWorker", FakeWorker); });
  afterEach(async () => {
    unmountGallery?.(); unmountGallery = null; vi.unstubAllGlobals(); document.body.replaceChildren(); history.replaceState(null, "", "/");
    for (const m of ["./ui/gallery-working.ts", "./ui/TagsPage.svelte", "./q/index.ts", "./q/InboxPage.svelte"]) vi.doUnmock(m);
    await freshModules();
  });
  /** Mounts the gallery at `path`, recording every state `main` passes through. */
  async function mountAt(path: string) {
    history.replaceState(null, "", path);
    const { default: Gallery } = await import("./ui/Gallery.svelte");
    const { mount } = await import("./test/svelte");
    const { root, unmount } = mount(Gallery, {});
    unmountGallery = unmount;
    const main = root.querySelector("main.gal")!;
    const states: string[] = [];
    const look = () => {
      const s = `busy ${main.getAttribute("aria-busy") ?? "-"} skeleton ${main.querySelector(".gskel") ? 1 : 0} status ${main.querySelectorAll("[role=status]").length} cards ${main.querySelectorAll("a.card").length} banner ${main.querySelector(":scope > .bbanner") ? 1 : 0} summary ${main.querySelector(".inbox-sum") ? 1 : 0}`;
      if (states.at(-1) !== s) states.push(s);
    };
    look();
    new MutationObserver(look).observe(root, { subtree: true, childList: true, attributes: true });
    return { root, main, states };
  }
  const failing = (what: string) => () => { throw new Error(`${what} did not load`); };

  it("is busy, with one polite status, until the content is in, then neither", async () => {
    stubApi(403);
    const { main, states } = await mountAt("/");
    await waitFor(() => main.querySelector("a.card"), "the cards");
    expect(states[0]).toBe("busy true skeleton 1 status 1 cards 0 banner 0 summary 0");
    expect(states.at(-1)).toBe("busy - skeleton 0 status 0 cards 2 banner 0 summary 0");
  });

  for (const [path, chunk, mod] of [
    ["/tags", "the lazy module", "./ui/gallery-working.ts"],
    ["/tags", "the Tags page", "./ui/TagsPage.svelte"],
    ["/inbox", "the question module", "./q/index.ts"],
    ["/inbox", "the inbox page", "./q/InboxPage.svelte"],
  ] as const) {
    it(`ends the skeleton at ${path} with a message and a way to reload when ${chunk} does not load`, async () => {
      vi.doMock(mod, failing(chunk));
      stubApi(200, "ok", { summary: { unread: 0, questions: [], latest: [] }, questions: [] });
      const { main, states } = await mountAt(path);
      const alert = await waitFor(() => main.querySelector<HTMLElement>("[role=alert]"), "the message");
      expect(alert.textContent).toContain("This page could not load.");
      expect(alert.querySelector("button")!.textContent).toBe("Reload to try again");
      expect(main.querySelector(".gskel")).toBeNull();
      expect(main.hasAttribute("aria-busy")).toBe(false);
      expect(states.at(-1)).toMatch(/^busy - skeleton 0/);
    });
  }

  it("shows ClaxBot's usage banner from the content's first render, above the cards", async () => {
    stubApi(403);
    const plain = globalThis.fetch as (u: string, i?: RequestInit) => Promise<Response>;
    const { meBot, week } = await import("./bot/fixtures");
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => (url === "/api/me/bot" ? new Response(JSON.stringify(meBot({ week: week({ spent_milli: 1_700_000 }) }))) : plain(url, init))));
    const { main, states } = await mountAt("/");
    await waitFor(() => main.querySelector("a.card"), "the cards");
    // Never cards without the banner above them.
    expect(states.filter(s => !/cards 0/.test(s))).toEqual(["busy - skeleton 0 status 1 cards 2 banner 1 summary 0"]);
    expect(main.firstElementChild!.className).toContain("bbanner");
    expect(document.querySelector(".gbar .bot-meter.warn")).not.toBeNull();
  });

  it("takes the banner away and shows bought credits in the header once ClaxBot's answer changes", async () => {
    stubApi(403);
    const plain = globalThis.fetch as (u: string, i?: RequestInit) => Promise<Response>;
    const { meBot, week } = await import("./bot/fixtures");
    let now = meBot({ week: week({ spent_milli: 0, weekly_milli: 0, exhausted: true }) });
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => (url === "/api/me/bot" ? new Response(JSON.stringify(now)) : plain(url, init))));
    const { main } = await mountAt("/");
    await waitFor(() => main.querySelector(".bbanner.out"), "the banner");
    const meter = () => document.querySelector(".gbar .bot-meter")!;
    expect(meter().className).toBe("bot-meter out");
    now = meBot({ week: week({ spent_milli: 0, weekly_milli: 0, purchased_milli: 1_000_000 }) });
    const { refresh } = await import("./bot/me");
    await refresh();
    await waitFor(() => !main.querySelector(".bbanner"), "the banner to go");
    expect(meter().className).toBe("bot-meter");
    expect(meter().querySelector(".long")!.textContent).toBe("ClaxBot · 1,000 bought · no weekly credits");
    expect(meter().getAttribute("aria-label")).toBe("ClaxBot: 1,000 bought credits left, no weekly credits");
  });

  it("brings Inbox into the header, and not the summary over the cards, when the owner's browser is known only after them", async () => {
    stubApi(500, "ok", { summary: { unread: 2, questions: [], latest: [] }, questions: [] });
    const real = globalThis.fetch as (url: string, init?: RequestInit) => Promise<Response>;
    // The owner check's own token request (uncached) answers that this is the owner's browser.
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => (url === "/api/token" && init?.cache === "no-store" ? new Response(JSON.stringify({ token: "t" })) : real(url, init))));
    const { root, main, states } = await mountAt("/");
    await waitFor(() => root.querySelector(".gbar .inbox-link"), "Inbox in the header");
    expect(states.some(s => /summary 1/.test(s))).toBe(false);
    expect(main.querySelectorAll("a.card")).toHaveLength(2);
  });
});

describe("Gallery and People", { timeout: MOUNT_TIMEOUT_MS }, () => {
  beforeEach(async () => { await freshModules(); FakeWorker.all = []; vi.stubGlobal("SharedWorker", FakeWorker); });
  afterEach(() => { unmountGallery?.(); unmountGallery = null; vi.unstubAllGlobals(); document.body.replaceChildren(); history.replaceState(null, "", "/"); });
  const COLLAB = [{ type: "clax-artifacts", actions: ["read"], locations: ["*"] }];
  /** The routes as a browser sees them: the owner's (the token is served), a connected person's, or a LAN viewer's. */
  function stubAs(who: "owner" | "person" | "viewer") {
    const calls: Call[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      calls.push({ url, method: init?.method ?? "GET" });
      const ok = (b: unknown) => new Response(JSON.stringify(b));
      if (url === "/api/token") return who === "owner" ? ok({ token: "t" }) : new Response("{}", { status: 403 });
      if (url === "/api/viewers/me") return ok({ viewer: { public_id: "v1", display_name: "Sam", created_at: "", ...who === "person" && { person: true } } });
      if (url === "/api/artifacts") return ok({ artifacts: ARTIFACTS });
      if (url === "/api/people/me") return who === "viewer" ? new Response(JSON.stringify({ error: { code: "forbidden", message: "only the owner or a connected person has People" } }), { status: 403 }) : ok({ person: { public_id: "v1", display_name: "Sam", owner: who === "owner", rights: COLLAB }, grants: [], agents: [] });
      if (url === "/api/people") return ok({ people: [], unconnected: { on: true, approval_id: "ap" } });
      if (url === "/api/people/invites") return ok({ invites: [] });
      if (url.startsWith("/api/grants")) return ok({ grants: [] });
      if (url === "/api/approvals") return ok({ approvals: [] });
      if (url.startsWith("/api/approvals/requests")) return ok({ requests: [], open: 0, banner: null });
      if (/^\/api\/(inbox|questions)/.test(url) && who === "viewer") return new Response(JSON.stringify({ error: { code: "forbidden" } }), { status: 403 });
      if (/^\/api\/(inbox|questions)/.test(url) && !url.startsWith("/api/inbox/summary") && !url.startsWith("/api/questions")) return ok({ items: [], next_cursor: null, unread: 0, total: 0 });
      if (/^\/api\/(inbox|questions)/.test(url)) return ok(url.startsWith("/api/inbox/summary") ? { unread: 0, questions: [], latest: [] } : { questions: [], open: 0 });
      return new Response("{}", { status: 404 });
    }));
    return calls;
  }
  async function mountAt(path: string) {
    history.replaceState(null, "", path);
    const { default: Gallery } = await import("./ui/Gallery.svelte");
    const { mount } = await import("./test/svelte");
    const { root, unmount } = mount(Gallery, {});
    unmountGallery = unmount;
    return root;
  }

  it("shows the Settings gear in the header to the owner and to a connected person, and not to a LAN viewer", async () => {
    for (const who of ["owner", "person"] as const) {
      stubAs(who);
      const root = await mountAt("/");
      const link = await waitFor(() => root.querySelector<HTMLAnchorElement>(".gbar a.settings-link"), `Settings for the ${who}`);
      expect(link.getAttribute("href")).toBe("/settings");
      // The gear ends the header's links, before the search box and the theme switch, which never move.
      expect(root.querySelector(".gbar .glinks")!.lastElementChild).toBe(link);
      expect([...root.querySelector(".gbar")!.children].slice(-2).map(e => e.className)).toEqual(["search", "icon theme-switch"]);
      expect(link.hasAttribute("aria-current")).toBe(false);
      unmountGallery!(); unmountGallery = null; await freshModules();
    }
    const calls = stubAs("viewer");
    const root = await mountAt("/");
    await waitFor(() => root.querySelector("a.card"), "the cards");
    await waitFor(() => calls.some(c => c.url === "/api/viewers/me") && calls.some(c => c.url === "/api/token"), "the viewer and token requests");
    // The header's links render with its subtitle, once its answers are in.
    await waitFor(() => root.querySelector(".gbar .sub")?.textContent?.includes("seen as Sam"), "the header");
    expect(root.querySelector(".settings-link")).toBeNull();
  });

  it("takes Settings away when a screen finds a person revoked, once the daemon says so", async () => {
    const calls = stubAs("person");
    const root = await mountAt("/");
    await waitFor(() => root.querySelector(".gbar a.settings-link"), "the gear");
    const plain = globalThis.fetch as (u: string, i?: RequestInit) => Promise<Response>;
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url === "/api/viewers/me") { calls.push({ url, method: "GET" }); return new Response(JSON.stringify({ viewer: { public_id: "v1", display_name: "Sam", person: true, person_revoked_at: "2026-10-12T10:00:00Z" } })); }
      return plain(url, init);
    }));
    const before = calls.length;
    dispatchEvent(new Event("clax:people-gone"));
    await waitFor(() => !root.querySelector(".gbar a.settings-link"), "the gear to go");
    expect(calls.slice(before).map(c => c.url).filter(u => u === "/api/viewers/me" || u === "/api/hosted/me").sort()).toEqual(["/api/hosted/me", "/api/viewers/me"]);
  });

  it("gives a connected person's browser its inbox at /inbox, Inbox in the header, and the inbox and questions topics", async () => {
    const calls = stubAs("person");
    const root = await mountAt("/inbox");
    await waitFor(() => root.querySelector("main .inbox"), "the inbox page");
    (await workerWith("inbox", "questions")).live(["inbox", "questions"]);
    await waitFor(() => root.querySelector(".gbar .inbox-link"), "the Inbox link");
    expect(root.querySelector("main .empty")).toBeNull();
    // Its viewer said so: no look at the inbox first.
    expect(calls.some(c => c.url === "/api/inbox?limit=1")).toBe(false);
  });

  it("is Settings at /settings/people, showing People: no artifacts are fetched, and the screen follows the people and agents topics", async () => {
    const calls = stubAs("owner");
    const root = await mountAt("/settings/people");
    await waitFor(() => root.querySelector(".stg .ppl h2")?.textContent === "People" && root.querySelector(".stg .ppl .note"), "the People screen");
    expect(root.querySelector(".gbar a.settings-link")!.getAttribute("aria-current")).toBe("page");
    expect(root.querySelector(".gbar .search")).toBeNull();
    expect(calls.some(c => c.url === "/api/artifacts")).toBe(false);
    await workerWith("people", "agents");
  });

  it("is the Queues page at a queue's and a report's view, and the gallery at another page's sub-path", async () => {
    for (const path of ["/queues/q1", "/queues/q1/t1"]) {
      const calls = stubAs("owner");
      const root = await mountAt(path);
      await waitFor(() => root.querySelector(".qview, .rview"), `the Queues page at ${path}`);
      expect(calls.some(c => c.url === "/api/artifacts")).toBe(false);
      unmountGallery!(); unmountGallery = null; await freshModules();
    }
    const calls = stubAs("owner");
    const root = await mountAt("/tags/x");
    await waitFor(() => calls.some(c => c.url === "/api/artifacts") && root.querySelector("a.card"), "the gallery");
    expect(root.querySelector(".stg, .qview, .tagsp")).toBeNull();
  });
});

describe("Gallery tags", { timeout: MOUNT_TIMEOUT_MS }, () => {
  const Q4 = { id: "t_aaaaaaaaaa", name: "Q4", colour: "blue" };
  const DESIGN = { id: "t_bbbbbbbbbb", name: "design", colour: "purple" };
  beforeEach(async () => { await freshModules(); tagsOn = { "7q3k9mzx2b4t": [DESIGN, Q4], aaaaaaaaaaaa: [Q4] }; });
  afterEach(() => { unmountGallery?.(); unmountGallery = null; vi.unstubAllGlobals(); document.body.replaceChildren(); tagsOn = {}; history.replaceState(null, "", "/"); });
  const titles = (root: Element) => [...root.querySelectorAll("a.card h3")].map(h => h.textContent);
  const bar = (root: Element) => [...root.querySelectorAll<HTMLButtonElement>(".tagbar button.tag")];

  it("filters to the artifacts carrying every tag in the address, and keeps the filter there as it changes", async () => {
    stubApi();
    history.replaceState(null, "", "/?tag=design");
    const root = await mountGallery();
    expect(titles(root)).toEqual(["Pinned one"]);
    // The bar lists the tags in use, the filter's pressed; a filter shows one list.
    expect(bar(root).map(b => [b.textContent, b.getAttribute("aria-pressed"), b.dataset.c])).toEqual([["design", "true", "purple"], ["Q4", "false", "blue"]]);
    expect(bar(root)[1].getAttribute("aria-label")).toBe("Filter by tag Q4");
    expect(root.querySelector(".grp:not(.inbox-sum) h2")).toBeNull();
    const manage = await waitFor(() => root.querySelector<HTMLAnchorElement>(".tagbar a.tb-m")?.textContent === "Manage tags" && root.querySelector<HTMLAnchorElement>(".tagbar a.tb-m"), "Manage tags");
    expect(manage.getAttribute("href")).toBe("/tags");
    // Clear shows everything, and takes the filter out of the address.
    root.querySelector<HTMLButtonElement>(".tagbar .tb-x")!.click();
    await waitFor(() => titles(root).length === 2, "both cards");
    expect(location.search).toBe("");
    // A card's tag adds it to the filter; the bar's tags press and unpress (match all).
    const chip = [...root.querySelectorAll(".card-wrap")].find(c => c.textContent!.includes("Other"))!.querySelector<HTMLButtonElement>(".ctags button.tag")!;
    expect(chip.getAttribute("aria-label")).toBe("Filter by tag Q4");
    chip.click();
    await waitFor(() => location.search === "?tag=Q4", "the card's tag in the address");
    expect(titles(root)).toEqual(["Pinned one", "Other"]);
    bar(root).find(b => b.textContent === "design")!.click();
    await waitFor(() => titles(root).length === 1, "one card");
    expect(location.search).toBe("?tag=Q4&tag=design");
    // Back and forward bring the address's filter back.
    history.replaceState(null, "", "/?tag=q4");
    dispatchEvent(new PopStateEvent("popstate"));
    await waitFor(() => titles(root).length === 2, "the filter from the address");
    history.replaceState(null, "", "/?tag=nothing");
    dispatchEvent(new PopStateEvent("popstate"));
    await waitFor(() => root.querySelector(".empty")?.textContent === "No artifacts carry every tag chosen.", "no match");
    // A tag no artifact carries still shows, pressed, so it can be taken out.
    expect(bar(root).at(-1)!.textContent).toBe("nothing");
    expect(bar(root).at(-1)!.getAttribute("aria-pressed")).toBe("true");
  });

  it("matches a search against tag names, and shows no bar without tags", async () => {
    stubApi(403);
    const root = await mountGallery();
    const search = root.querySelector<HTMLInputElement>(".search")!;
    search.value = "desig";
    search.dispatchEvent(new Event("input", { bubbles: true }));
    await waitFor(() => titles(root).length === 1, "the search");
    expect(titles(root)).toEqual(["Pinned one ★"]);
    // A viewer without the token reads the list.
    expect(root.querySelector(".tagbar a.tb-m")!.textContent).toBe("All tags");
    unmountGallery!(); unmountGallery = null; await freshModules();
    tagsOn = {};
    stubApi();
    const bare = await mountGallery();
    expect(bare.querySelector(".tagbar")).toBeNull();
    expect(bare.querySelector(".ctags")).toBeNull();
  });

  it("is the Tags page at /tags: no artifacts are fetched, the owner may make, edit and delete, and anyone else reads", async () => {
    for (const may of [true, false]) {
      const calls: Call[] = [];
      vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
        calls.push({ url, method: init?.method ?? "GET" });
        const ok = (b: unknown) => new Response(JSON.stringify(b));
        if (url === "/api/token") return may ? ok({ token: "t" }) : new Response("{}", { status: 403 });
        if (url === "/api/viewers/me") return ok({ viewer: null, may_create: false });
        if (init?.method === "DELETE") return new Response(JSON.stringify({ error: { code: "not_found", message: "no such tag" } }), { status: 404 });
        if (url === "/api/tags") return ok({ tags: [{ ...Q4, description: "The quarter", created_at: "", updated_at: "", count: 2 }, { ...DESIGN, description: null, created_at: "", updated_at: "", count: 1 }], colours: ["gray", "blue", "purple"], may_manage: may });
        return new Response("{}", { status: 404 });
      }));
      history.replaceState(null, "", "/tags");
      const { default: Gallery } = await import("./ui/Gallery.svelte");
      const { mount } = await import("./test/svelte");
      const m = mount(Gallery, {});
      unmountGallery = m.unmount;
      const rows = await waitFor(() => m.root.querySelectorAll(".tagsp .trow").length === 2 && [...m.root.querySelectorAll(".tagsp .trow")], "the tags");
      expect(rows[0].querySelector("a.tag")!.getAttribute("href")).toBe("/?tag=Q4");
      expect(rows[0].textContent).toContain("The quarter");
      expect(rows[0].textContent).toContain("Blue · 2 artifacts");
      expect(rows[1].textContent).toContain("1 artifact");
      expect(m.root.querySelector(".gbar .search")).toBeNull();
      expect(!!m.root.querySelector(".tagsp .th button.primary")).toBe(may);
      expect(rows[0].querySelectorAll("button").length).toBe(may ? 2 : 0);
      expect(calls.some(c => c.url === "/api/artifacts")).toBe(false);
      // What this viewer may do: the owner manages; a reader who makes no artifacts reads.
      await waitFor(() => m.root.querySelector(".tsub"), "the line under the heading");
      if (!may) expect(m.root.querySelector(".tsub")!.textContent).toBe("The owner keeps this list.");
      if (may) {
        // A refused delete says why, past the list's reload.
        vi.stubGlobal("confirm", () => true);
        const loads = calls.filter(c => c.url === "/api/tags").length;
        rows[0].querySelector<HTMLButtonElement>("button.tdel")!.click();
        await waitFor(() => calls.filter(c => c.url === "/api/tags").length > loads && m.root.querySelector(".terr")?.textContent === "Could not delete Q4: it was deleted.", "the refusal after the reload");
        expect(m.root.querySelector(".terr")!.textContent).toBe("Could not delete Q4: it was deleted.");
      }
      unmountGallery(); unmountGallery = null; await freshModules(); vi.unstubAllGlobals();
    }
  });
});

describe("getToken", () => {
  beforeEach(freshModules);
  afterEach(() => { vi.unstubAllGlobals(); });

  it("retries after a transient failure", async () => {
    let n = 0;
    vi.stubGlobal("fetch", vi.fn(async () => {
      if (n++ === 0) throw new Error("network");
      return new Response(JSON.stringify({ token: "tok" }));
    }));
    const { getToken } = await import("./api");
    expect(await getToken()).toBeNull();
    expect(await getToken()).toBe("tok");
  });

  it("caches a definitive 403", async () => {
    const f = vi.fn(async () => new Response("{}", { status: 403 }));
    vi.stubGlobal("fetch", f);
    const { getToken } = await import("./api");
    expect(await getToken()).toBeNull();
    expect(await getToken()).toBeNull();
    expect(f).toHaveBeenCalledTimes(1);
  });
});
