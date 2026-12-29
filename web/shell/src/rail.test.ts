import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { writable } from "svelte/store";
import { flush, mount } from "./test/svelte";
import type { Thread } from "./threads";
import Rail from "./ui/Rail.svelte";
import SidebarIsland from "./ui/SidebarIsland.svelte";
import { railShows } from "./ui/sidebar-chunk";
import type { Line, ThreadState, Timeline } from "./view/timeline-model";
import { type PinsSwitch, pinsSwitch } from "./view/pins-model";

afterEach(() => {
  vi.unstubAllGlobals();
  delete document.documentElement.dataset.drawer;
  document.body.replaceChildren();
});

// A timeline of `pending` threads, `waiting` of them on a person, and `lines` (oldest first).
const ids = (n: number, p: string) => Array.from({ length: n }, (_, i) => `${p}${i}`);
const tl = (pending: number, waiting: number, lines: Line[] = []): Timeline => ({ lines, pending: ids(pending, "p"), waiting: ids(waiting, "p"), stateOf: new Map() });
// Versions 1..n published a minute apart on 13 November 2026 (a Friday), from 10:00 local time; `day` moves the first `older` of them to the day before.
const versions = (n: number, older = 0): Line[] => Array.from({ length: n }, (_, i) => ({
  key: `v${i + 1}`, at: new Date(2026, 10, i < older ? 12 : 13, 10, i).toISOString(), kind: "version", who: "claude", agent: true, mine: false, v: i + 1,
  ids: [], here: [], pending: 2, waiting: 1,
}));

function rail(t: Timeline, more: Partial<{ side: "left" | "right"; working: boolean; asking: boolean; height: number; fresh: boolean; pins: PinsSwitch | null; agent: { mark: string; text: string } | null; onAgent: (a: Element) => void }> = {}) {
  const onOpen = vi.fn();
  const m = mount(Rail, { tl: t, side: "right" as "left" | "right", working: false, height: 400, onOpen, ...more });
  const button = m.root.querySelector<HTMLButtonElement>("button.rail-toggle")!;
  const svg = m.root.querySelector(".rail-plot svg")!;
  // The band's labels, positioned over it: their texts, and the vertical centres they are placed at.
  const label = (cls: string) => Array.from(m.root.querySelectorAll<HTMLElement>(`.rail-l.${cls}`));
  const labels = (cls: string) => label(cls).map(e => e.textContent);
  const ys = (cls: string) => label(cls).map(e => parseFloat(e.style.top));
  return { m, onOpen, button, svg, labels, ys };
}
// How many marks a tally path draws, and where its first starts.
const count = (p: Element | null) => (p?.getAttribute("d") ?? "").match(/M/g)?.length ?? 0;
const firstX = (p: Element | null) => Number(/^M([\d.]+)/.exec(p?.getAttribute("d") ?? "")?.[1]);
// Every x a path's absolute commands name (M and L give x,y; H gives x; V names none).
const xsOf = (p: Element | null) => Array.from((p?.getAttribute("d") ?? "").matchAll(/([MLH])(-?[\d.]+)/g), r => Number(r[2]));

describe("railShows", () => {
  const s = { panel: false, deleted: false };
  it("is true for a closed panel docked left or right, wider than a phone, outside inspecting, with or without a thread", () => {
    expect(railShows(s, "right", true, false)).toBe(true);
    expect(railShows(s, "left", true, false)).toBe(true);
    // No layout stored is docked right.
    expect(railShows(s, "", true, false)).toBe(true);
    expect(railShows(s, undefined, true, false)).toBe(true);
  });
  it("is false with the panel open, a deleted artifact, a bottom or floating drawer, at phone width, or inspecting", () => {
    expect(railShows({ ...s, panel: true }, "right", true, false)).toBe(false);
    expect(railShows({ ...s, deleted: true }, "right", true, false)).toBe(false);
    expect(railShows(s, "bottom", true, false)).toBe(false);
    expect(railShows(s, "float", true, false)).toBe(false);
    expect(railShows(s, "right", false, false)).toBe(false);
    expect(railShows(s, "right", true, true)).toBe(false);
  });
});

describe("Rail", () => {
  it("has one expand control, collapsed, that names the counts and expands the drawer, and a press anywhere else on it does too", () => {
    const { m, button, onOpen } = rail(tl(3, 2));
    // The keys reach the expand control, then the counts; the strip's surface takes the pointer alone.
    const cbs = Array.from(m.root.querySelectorAll<HTMLButtonElement>("button.rail-cb"));
    expect(cbs.map(b => b.getAttribute("aria-label"))).toEqual(["3 pending. Show the threads", "2 need you. Show the threads"]);
    expect(Array.from(m.root.querySelectorAll("button")).filter(b => b.tabIndex >= 0)).toEqual([button, ...cbs]);
    expect(button.getAttribute("aria-label")).toBe("Expand activity: 3 pending, 2 need you");
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(button.title).toBe("Expand activity");
    expect(button.dataset.shellControl).toBe("threads");
    // A native button: Enter and Space activate it as a click.
    expect(button.type).toBe("button");
    expect(button.hasAttribute("tabindex")).toBe(false);
    flush(() => button.click());
    expect(onOpen).toHaveBeenCalledTimes(1);
    const hit = m.root.querySelector<HTMLButtonElement>("button.rail-hit")!;
    expect(hit.getAttribute("aria-hidden")).toBe("true");
    flush(() => hit.click());
    expect(onOpen).toHaveBeenCalledTimes(2);
    expect(Array.from(m.root.querySelectorAll(".rail-n"), e => e.textContent)).toEqual(["3", "2"]);
    expect(Array.from(m.root.querySelectorAll(".rail-cap"), e => e.textContent)).toEqual(["pending", "need you"]);
    m.unmount();
  });

  it("carries the Pins switch at its foot, after the expand control, on either side, where the page has pins to hide; a press toggles them and never expands the drawer", () => {
    for (const side of ["right", "left"] as const) {
      const toggle = vi.fn();
      const { m, button, onOpen } = rail(tl(3, 1), { side, pins: pinsSwitch(true, 3, toggle) });
      const sw = m.root.querySelector<HTMLButtonElement>("button.rail-pins")!;
      expect(m.root.querySelector("div.rail")!.classList.contains("has-pins")).toBe(true);
      expect(Array.from(m.root.querySelectorAll("button")).filter(b => b.tabIndex >= 0)).toEqual([button, sw, ...m.root.querySelectorAll<HTMLButtonElement>("button.rail-cb")]);
      expect(sw.getAttribute("aria-pressed")).toBe("true");
      expect(sw.getAttribute("aria-label")).toBe("Pins");
      expect(sw.title).toBe("Hide pins on the page");
      flush(() => sw.click());
      expect(toggle).toHaveBeenCalledTimes(1);
      expect(onOpen).not.toHaveBeenCalled();
      m.unmount();
    }
    // Off, it says so and how many it hides.
    const off = rail(tl(3, 1), { pins: pinsSwitch(false, 3, vi.fn()) });
    const sw = off.m.root.querySelector<HTMLButtonElement>("button.rail-pins")!;
    expect([sw.getAttribute("aria-pressed"), sw.getAttribute("aria-label"), sw.title]).toEqual(["false", "Pins off · 3", "Show pins on the page"]);
    expect(sw.querySelector("svg circle")).toBeNull();
    off.m.unmount();
    // No pin to hide: no switch, and the plot keeps the strip's foot.
    const none = rail(tl(3, 1), { pins: pinsSwitch(true, 0, vi.fn()) });
    expect(none.m.root.querySelector("button.rail-pins")).toBeNull();
    expect(none.m.root.querySelector("div.rail")!.classList.contains("has-pins")).toBe(false);
    none.m.unmount();
  });

  it("says No comments, and draws the versions alone, with no thread", () => {
    const { m, button, labels, svg } = rail(tl(0, 0, versions(3)));
    expect(button.getAttribute("aria-label")).toBe("Expand activity: no comments");
    expect(m.root.querySelector(".rail-quiet")!.textContent).toBe("No comments");
    expect(m.root.querySelector(".rail-n")).toBeNull();
    expect(labels("rail-lv")).toEqual(["v3", "v2", "v1"]);
    expect(count(svg.querySelector(".rail-tick"))).toBe(3);
    m.unmount();
  });

  it("gives each version drawn its own stretch and fly-out: its note, who published it, what it addressed and the lines since, each opening the drawer there", () => {
    const t = { id: "t1", comments: [{ body: "Make the hero  shorter" }] } as unknown as Thread;
    const lines: Line[] = [
      ...versions(2),
      { ...versions(3)[2], note: "Two columns", ids: ["t1"] },
      { key: "made:t2", at: new Date(2026, 10, 13, 10, 5).toISOString(), kind: "made", who: "Mia", agent: false, mine: false, ids: ["t2"], here: ["t2"], pending: 2, waiting: 1 },
    ];
    const t2 = { id: "t2", comments: [{ body: "The button colour" }] } as unknown as Thread;
    const stateOf = new Map<string, ThreadState>([["t1", { kind: "addressed", v: 3 }], ["t2", { kind: "unsent" }]]);
    const onShow = vi.fn();
    const m = mount(Rail, { tl: { lines, pending: ["t2"], waiting: ["t2"], stateOf }, side: "right" as const, working: false, height: 400, onOpen: vi.fn(),
      threads: [t, t2], numbers: new Map([["t1", 1], ["t2", 2]]), now: new Date(2026, 10, 13, 10, 10), onShow });
    const zones = Array.from(m.root.querySelectorAll<HTMLElement>(".rail-zone"));
    expect(zones.map(z => z.querySelector(".rail-zb")!.getAttribute("aria-label"))).toEqual(["v3: Two columns. Expand activity", "v2: published by claude. Expand activity", "v1: published by claude. Expand activity"]);
    // Stacked, each from the one above to half a step below its line: v3's line is the second (32 + 18), the made line above it.
    expect(zones.map(z => [z.style.top, z.style.height])).toEqual([["0px", "59px"], ["59px", "18px"], ["77px", "18px"]]);
    const v3 = zones[0].querySelector(".rail-fly")!;
    expect(v3.getAttribute("role")).toBe("group");
    expect(v3.querySelector(".fly-v b")!.textContent).toBe("Two columns");
    expect(v3.querySelector(".fly-sub")!.textContent).toBe("Published by claude · current, addressing 1 comment:");
    expect(Array.from(v3.querySelectorAll(".fly-addr .fly-row"), r => r.textContent)).toEqual(["1Make the hero shorter✓ v3"]);
    expect(v3.querySelector(".fly-h")!.textContent).toBe("Since v3");
    // Since v3: the thread itself, its number, words, what it needs now and when.
    const since = v3.querySelector(".fly-since .fly-row")!;
    expect(Array.from(since.children, e => e.textContent)).toEqual(["2", "The button colour", "not sent", "5 min ago"]);
    expect(since.querySelector(".fly-pill")!.classList.contains("fly-act")).toBe(true);
    flush(() => v3.querySelector<HTMLButtonElement>(".fly-since .fly-row")!.click());
    expect(onShow).toHaveBeenLastCalledWith("t2");
    // A thread's row shows no list of its own, under the pointer or not.
    expect(v3.querySelector(".fly-more")).toBeNull();
    flush(() => v3.querySelector<HTMLButtonElement>(".fly-addr .fly-row")!.click());
    expect(onShow).toHaveBeenLastCalledWith("t1");
    flush(() => zones[1].querySelector<HTMLButtonElement>(".rail-zb")!.click());
    expect(onShow).toHaveBeenLastCalledWith(null);
    expect(zones[2].querySelector(".fly-v b")!.textContent).toBe("First version");
    expect(zones[2].querySelector(".rail-fly")!.textContent).toContain("It addressed no comments.");
    m.unmount();
  });

  it("makes each count a button whose fly-out lists its threads, each opening the drawer there; the count itself opens the Threads tab", () => {
    const t = (id: string, body: string) => ({ id, comments: [{ body }] }) as unknown as Thread;
    const stateOf = new Map<string, ThreadState>([["a", { kind: "unsent" }], ["b", { kind: "with-agent", working: false }]]);
    const onShow = vi.fn(), onThreads = vi.fn(), onOpen = vi.fn();
    const m = mount(Rail, { tl: { lines: versions(1), pending: ["a", "b"], waiting: ["a"], stateOf }, side: "right" as const, working: false, height: 400, onOpen,
      threads: [t("a", "Tighten the footer"), t("b", "Two columns")], numbers: new Map([["a", 1], ["b", 2]]), onShow, onThreads });
    const counts = Array.from(m.root.querySelectorAll<HTMLElement>(".rail-count"));
    expect(counts).toHaveLength(2);
    const [pend, need] = counts.map(c => c.querySelector<HTMLButtonElement>("button.rail-cb")!);
    expect(pend.getAttribute("aria-label")).toBe("2 pending. Show the threads");
    expect(need.getAttribute("aria-label")).toBe("1 needs you. Show the threads");
    const fly = (c: HTMLElement) => c.querySelector(".rail-fly")!;
    expect(fly(counts[0]).getAttribute("aria-label")).toBe("2 pending");
    expect(Array.from(fly(counts[0]).querySelectorAll(".fly-row .fly-q"), e => e.textContent)).toEqual(["Tighten the footer", "Two columns"]);
    expect(Array.from(fly(counts[1]).querySelectorAll(".fly-row .fly-q"), e => e.textContent)).toEqual(["Tighten the footer"]);
    flush(() => fly(counts[0]).querySelectorAll<HTMLButtonElement>(".fly-row")[1].click());
    expect(onShow).toHaveBeenLastCalledWith("b");
    flush(() => need.click());
    expect(onThreads).toHaveBeenCalledTimes(1);
    expect(onOpen).not.toHaveBeenCalled();
    m.unmount();
  });

  it("lists each thread once since a version, at its newest line, with what it needs now; a line of several threads unfolds on a press", () => {
    const at = (m: number) => new Date(2026, 10, 13, 10, m).toISOString();
    const L = (key: string, kind: Line["kind"], m: number, about: string[], more: Partial<Line> = {}): Line => ({ key, at: at(m), kind, who: "Mia", agent: false, mine: true, ids: about, here: about, pending: 2, waiting: 1, ...more });
    const lines: Line[] = [
      ...versions(1),
      L("made:a", "made", 3, ["a"]), L("followed-up:a2", "followed-up", 4, ["a"]), L("made:b", "made", 5, ["b"]),
      L("answered:a3", "answered", 6, ["a"], { who: "@claude", agent: true, mine: false }), L("made:c", "made", 7, ["c", "d"]),
    ];
    const t = (id: string, body: string) => ({ id, comments: [{ body }] }) as unknown as Thread;
    const stateOf = new Map<string, ThreadState>([["a", { kind: "answered", agent: "@claude" }], ["b", { kind: "with-agent", working: true }], ["c", { kind: "unsent" }], ["d", { kind: "unsent" }]]);
    const onShow = vi.fn();
    const m = mount(Rail, { tl: { lines, pending: ["a", "b", "c", "d"], waiting: ["a", "c", "d"], stateOf }, side: "right" as const, working: false, height: 400, onOpen: vi.fn(),
      threads: [t("a", "Shorter hero"), t("b", "Bigger chart"), t("c", "Fix typo"), t("d", "New logo")], numbers: new Map([["a", 1], ["b", 2], ["c", 3], ["d", 4]]), now: new Date(2026, 10, 13, 10, 10), onShow });
    const fly = m.root.querySelector(".rail-zone .rail-fly")!;
    const since = fly.querySelector(".fly-since")!;
    // Newest first: the line of two threads, then a (its reply, not "commented" and "replied" again), then b.
    expect(Array.from(since.children, e => e.className.split(" ")[0])).toEqual(["fly-line", "fly-row", "fly-row"]);
    expect(Array.from(since.querySelectorAll(":scope > .fly-row"), r => [r.querySelector(".fly-n")!.textContent, r.querySelector(".fly-pill")!.textContent, r.querySelector(".fly-when")!.textContent]))
      .toEqual([["1", "needs reply", "4 min ago"], ["2", "working", "5 min ago"]]);
    // The line of two unfolds on a press, never under the pointer, and folds again.
    const head = since.querySelector<HTMLButtonElement>(".fly-line .fly-head")!;
    expect(head.querySelector(".fly-t")!.textContent).toBe("You made 2 comments, sent to no one");
    expect(head.getAttribute("aria-expanded")).toBe("false");
    head.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    flush();
    expect(since.querySelector(".fly-more")).toBeNull();
    flush(() => head.click());
    expect(head.getAttribute("aria-expanded")).toBe("true");
    expect(Array.from(since.querySelectorAll(".fly-more .fly-row"), r => r.querySelector(".fly-q")!.textContent)).toEqual(["Fix typo", "New logo"]);
    flush(() => since.querySelectorAll<HTMLButtonElement>(".fly-more .fly-row")[1].click());
    expect(onShow).toHaveBeenLastCalledWith("d");
    flush(() => head.click());
    expect(since.querySelector(".fly-more")).toBeNull();
    expect(fly.querySelector(".fly-foot")!.textContent).toBe("Click a thread to show it in Activity");
    m.unmount();
  });

  it("pulses a mark at the newest line while something new waits", () => {
    const quiet = rail(tl(2, 1, versions(2)));
    expect(quiet.svg.querySelector(".rail-new.on")).toBeNull();
    quiet.m.unmount();
    const r = rail(tl(2, 1, versions(2)), { fresh: true });
    expect(r.svg.querySelector(".rail-new.on")!.getAttribute("cy")).toBe("32");
    r.m.unmount();
  });

  it("says 1 needs you, and leaves the clause out when nothing waits on a person", () => {
    const one = rail(tl(3, 1));
    expect(one.button.getAttribute("aria-label")).toBe("Expand activity: 3 pending, 1 needs you");
    expect(Array.from(one.m.root.querySelectorAll(".rail-cap"), e => e.textContent)).toEqual(["pending", "needs you"]);
    // Two lines, one word each, to fit the strip.
    expect(Array.from(one.m.root.querySelectorAll(".rail-cap.two > span"), e => e.textContent)).toEqual(["needs", "you"]);
    one.m.unmount();
    const none = rail(tl(4, 0));
    expect(none.button.getAttribute("aria-label")).toBe("Expand activity: 4 pending");
    expect(Array.from(none.m.root.querySelectorAll(".rail-n"), e => e.textContent)).toEqual(["4"]);
    none.m.unmount();
  });

  it("tallies the pending threads up to the band's cap, the waiting ones in their share and at least one", () => {
    const marks = (t: Timeline) => {
      const r = rail(t);
      const out = [count(r.svg.querySelector("path.rail-mark:not(.waits)")), count(r.svg.querySelector("path.rail-mark.waits"))];
      r.m.unmount();
      return out;
    };
    // [the agents' marks, the waiting ones]
    expect(marks(tl(3, 1))).toEqual([2, 1]);
    expect(marks(tl(4, 0))).toEqual([4, 0]);
    expect(marks(tl(9, 3))).toEqual([4, 2]);
    expect(marks(tl(20, 1))).toEqual([5, 1]);
    expect(marks(tl(0, 0))).toEqual([0, 0]);
    // Every pending thread waiting, below and past the cap.
    expect(marks(tl(3, 3))).toEqual([0, 3]);
    expect(marks(tl(20, 20))).toEqual([0, 6]);
    // Docked right the outer edge is the right one: the waiting marks lie inward of the agents', as the band's waiting area does.
    const r = rail(tl(3, 1));
    expect(firstX(r.svg.querySelector("path.rail-mark.waits"))).toBeLessThan(firstX(r.svg.querySelector("path.rail-mark:not(.waits)")));
    r.m.unmount();
  });

  it("shows the working agent's token under the counts, titled with the whole sentence, which opens its card and not the drawer", () => {
    const idle = rail(tl(2, 0));
    expect(idle.m.root.querySelector(".rail-agent")).toBeNull();
    idle.m.unmount();
    const onAgent = vi.fn();
    const busy = rail(tl(2, 0), { working: true, agent: { mark: "CL", text: "@claude working on #4: Rebuilding the chart" }, onAgent });
    const tok = busy.m.root.querySelector<HTMLButtonElement>("button.rail-agent")!;
    expect(tok.title).toBe("@claude working on #4: Rebuilding the chart");
    expect(tok.getAttribute("aria-label")).toBe("@claude working on #4: Rebuilding the chart. Show the agent's card");
    expect(tok.querySelector(".tok.a.work")!.textContent).toBe("CL");
    flush(() => tok.click());
    expect(onAgent).toHaveBeenCalledWith(tok);
    expect(busy.onOpen).not.toHaveBeenCalled();
    busy.m.unmount();
  });

  it("shows a dot in the waiting colour on the inner edge, and says so, while a question waits", () => {
    const quiet = rail(tl(2, 1));
    expect(quiet.svg.querySelector(".rail-q.on")).toBeNull();
    expect(quiet.button.getAttribute("aria-label")).toBe("Expand activity: 2 pending, 1 needs you");
    quiet.m.unmount();
    for (const side of ["right", "left"] as const) {
      // The tally at its widest: the dot keeps clear of it, inside the plot.
      const r = rail(tl(9, 1), { side, asking: true, working: true });
      const q = r.svg.querySelector(".rail-q.on")!;
      expect(q).not.toBeNull();
      expect(r.button.getAttribute("aria-label")).toBe("Expand activity: 9 pending, 1 needs you, a question for you");
      const cx = Number(q.getAttribute("cx")), rq = Number(q.getAttribute("r"));
      expect(cx - rq).toBeGreaterThanOrEqual(0);
      expect(cx + rq).toBeLessThanOrEqual(55);
      const marks = xsOf(r.svg.querySelector("path.rail-mark:not(.waits)")).concat(xsOf(r.svg.querySelector("path.rail-mark.waits")));
      for (const x of marks) expect(Math.abs(x - cx)).toBeGreaterThan(rq + 2);
      // Inside the SVG, drawn or not: it adds no element as it comes and goes.
      expect(r.svg.querySelectorAll(".rail-q")).toHaveLength(1);
      r.m.unmount();
    }
  });

  it("draws the band newest first, a step per line, with its labels, all hidden from assistive technology", () => {
    const { m, svg, labels, ys } = rail(tl(2, 1, versions(3)));
    expect(m.root.querySelector(".rail-clip")!.getAttribute("aria-hidden")).toBe("true");
    expect(svg.closest(".rail-plot")).not.toBeNull();
    expect(labels("rail-lv")).toEqual(["v3", "v2", "v1"]);
    // One step (18 px) between lines.
    expect(ys("rail-lv")).toEqual([32, 50, 68]);
    // The one run's count would sit on v2's label (its centre 8 px from it): the version wins.
    expect(labels("rail-lc")).toEqual([]);
    expect(svg.querySelector(".rail-band-a")!.getAttribute("d")).not.toBe("");
    expect(svg.querySelector(".rail-band-w")!.getAttribute("d")).not.toBe("");
    m.unmount();
  });

  it("names its labels, and every part of it, with no class the theme's global rules style", () => {
    const styled = new Set([...readFileSync(join(__dirname, "theme.css"), "utf8").matchAll(/\.(-?[A-Za-z_][\w-]*)/g)].map(m => m[1]));
    const { m } = rail(tl(2, 1, versions(4, 2)), { working: true });
    // A version, a count and a day label at least.
    expect(Array.from(m.root.querySelectorAll(".rail-l"), e => [...e.classList].join(" "))).toEqual(expect.arrayContaining(["rail-l rail-lv", "rail-l rail-lc", "rail-l rail-lg"]));
    for (const e of m.root.querySelectorAll("*")) for (const c of e.classList) expect(styled.has(c), `.${c} is styled by theme.css`).toBe(false);
    m.unmount();
  });

  it("breaks the band where the day changes, with the earlier day's short name", () => {
    const { m, svg, labels, ys } = rail(tl(2, 1, versions(4, 2)));
    expect(labels("rail-lg")).toEqual(["Thu"]);
    expect(count(svg.querySelector(".rail-gap"))).toBe(1);
    // The break adds 20 px to the step.
    expect(ys("rail-lv")).toEqual([32, 50, 88, 106]);
    m.unmount();
  });

  it("draws no line below its height", () => {
    const { m, svg, labels, ys } = rail(tl(2, 1, versions(10)), { height: 100 });
    expect(labels("rail-lv")).toEqual(["v10", "v9", "v8", "v7"]);
    for (const y of [...ys("rail-lv"), ...ys("rail-lc"), ...ys("rail-lg")]) expect(y).toBeLessThanOrEqual(100);
    expect(count(svg.querySelector(".rail-tick"))).toBe(4);
    m.unmount();
  });

  it("puts the band, the tally and their labels on the left edge when docked left", () => {
    const { m, svg } = rail(tl(3, 1, versions(1)), { side: "left" });
    const agents = svg.querySelector("path.rail-mark:not(.waits)"), waits = svg.querySelector("path.rail-mark.waits");
    expect(firstX(agents)).toBeLessThan(5);
    expect(firstX(agents)).toBeLessThan(firstX(waits));
    expect(m.root.querySelector(".rail-labels")!.classList.contains("start")).toBe(true);
    // The band grows from the left edge, its spine's whole stroke inside the plot.
    expect(svg.querySelector(".rail-spine")!.getAttribute("d")).toMatch(/^M0\.5,16 V/);
    const xs = xsOf(svg.querySelector(".rail-band-a")).concat(xsOf(svg.querySelector(".rail-band-w")));
    expect(Math.min(...xs)).toBe(0.5);
    expect(Math.max(...xs)).toBe(0.5 + 3 * 4.5);
    m.unmount();
  });

  it("draws within the plot, the strip's width less its border, its spine's whole stroke inside on either side", () => {
    for (const side of ["right", "left"] as const) {
      const { m, svg } = rail(tl(6, 2, versions(2)), { side });
      expect(svg.getAttribute("width")).toBe("55");
      const spine = Number(/^M([\d.]+),/.exec(svg.querySelector(".rail-spine")!.getAttribute("d")!)![1]);
      expect(spine).toBe(side === "right" ? 54.5 : 0.5);
      for (const p of svg.querySelectorAll("path")) for (const x of xsOf(p)) { expect(x).toBeGreaterThanOrEqual(0); expect(x).toBeLessThanOrEqual(55); }
      m.unmount();
    }
  });
});

describe("the sidebar island with the panel closed", () => {
  const at = "2026-11-13T10:00:00.000Z";
  const thread: Thread = {
    id: "tr1", artifact_id: "7q3k9mzx2b4t", version_n: 1, status: "open", sent_to_agent: false, has_clip: false, clip_url: null, created_at: at,
    resolved_at: null, resolved_by: null, feedback_state: null,
    anchor: { kind: "element", selector: "body > h2", quote: "Goals", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" },
    comments: [{ id: "tr1.1", thread_id: "tr1", author_kind: "viewer", author_name: "Mia", via_harness: null, body: "Shorter", created_at: at }],
  };
  function island(threads: Thread[] = [thread], media: (q: string) => unknown = (q: string) => ({ matches: q === "(min-width: 701px)", media: q, addEventListener() {}, removeEventListener() {} })) {
    vi.stubGlobal("matchMedia", media);
    const state = writable({ error: null, origin: "", data: { versions: [], artifact: { owner_harness: "claude" } }, panel: false, deleted: false, threads, working: [], me: null,
      resolved: {}, selected: null, file: "index.html", commenting: false, agents: [], attention: null, decided: null, selection: { ids: [], anchor: null }, batchNote: "", batchBusy: false, sendTo: null as string | null,
      posted: null as string | null });
    const ctl = { id: "7q3k9mzx2b4t", state, setNotice: vi.fn(), setStrip: vi.fn(), openCount: () => threads.length, holds: () => true, shown: () => 1,
      togglePanel: vi.fn(() => state.update(x => ({ ...x, panel: !x.panel }))), sendThread: vi.fn(), chooseTarget: vi.fn(),
      showInDrawer: vi.fn(() => state.update(x => ({ ...x, panel: true }))) };
    return { m: mount(SidebarIsland, { ctl: ctl as never }), ctl };
  }
  const strip = (m: { root: HTMLElement }) => vi.waitFor(() => { flush(); const b = m.root.querySelector<HTMLButtonElement>("button.rail-toggle"); expect(b).not.toBeNull(); return b!; });

  it("hands focus to the drawer's collapse control when the strip held it", async () => {
    const { m } = island();
    const button = await strip(m);
    button.focus();
    flush(() => button.click());
    await vi.waitFor(() => { flush(); expect(document.activeElement?.getAttribute("aria-label")).toBe("Collapse activity"); });
    expect(document.activeElement?.getAttribute("aria-expanded")).toBe("true");
    expect(m.root.querySelector(".drawer")!.contains(document.activeElement)).toBe(true);
    m.unmount();
  });

  it("stops waiting for the drawer once the strip goes, though the drawer never came", async () => {
    const { m, ctl } = island();
    const button = await strip(m);
    // The panel does not open: no drawer comes, and the strip stays.
    ctl.togglePanel.mockImplementation(() => {});
    const made: { disconnect: ReturnType<typeof vi.fn> }[] = [];
    const Real = MutationObserver;
    vi.stubGlobal("MutationObserver", class extends Real { constructor(cb: MutationCallback) { super(cb); const d = vi.fn(() => super.disconnect()); this.disconnect = d; made.push({ disconnect: d }); } });
    button.focus();
    flush(() => button.click());
    expect(made).toHaveLength(1);
    expect(made[0].disconnect).not.toHaveBeenCalled();
    m.unmount();
    await Promise.resolve();
    expect(made[0].disconnect).toHaveBeenCalled();
  });

  it("leaves focus where it was when the strip did not hold it", async () => {
    const { m } = island();
    const button = await strip(m);
    (document.activeElement as HTMLElement | null)?.blur();
    flush(() => button.click());
    await vi.waitFor(() => { flush(); expect(m.root.querySelector(".drawer button.drawer-toggle")).not.toBeNull(); });
    await vi.dynamicImportSettled();
    flush();
    expect(document.activeElement).toBe(document.body);
    m.unmount();
  });

  it("follows the window across 700 px: the strip goes at phone width and comes back wider", async () => {
    const heard = new Set<() => void>();
    let wide = true;
    // Every query, live: `matches` as the window is now, and its change events.
    const media = (q: string) => ({ get matches() { return q === "(min-width: 701px)" ? wide : q === "(max-width: 700px)" ? !wide : false; }, media: q,
      addEventListener: (_: string, f: () => void) => heard.add(f), removeEventListener: (_: string, f: () => void) => heard.delete(f) });
    const { m } = island([thread], media);
    await strip(m);
    const resize = (to: boolean) => { wide = to; flush(() => { for (const f of heard) f(); }); };
    resize(false);
    expect(m.root.querySelector(".rail")).toBeNull();
    resize(true);
    expect(m.root.querySelector("button.rail-toggle")).not.toBeNull();
    m.unmount();
  });

  it("names its empty box as the drawer's is named", () => {
    const { m } = island();
    expect(m.root.querySelector('aside.rail[aria-busy="true"]')!.getAttribute("aria-label")).toBe("Activity");
    m.unmount();
  });

  it("holds the strip's box until its chunk loads, then shows the strip, which opens the threads", async () => {
    const { m, ctl } = island();
    expect(m.root.querySelector('aside.rail[aria-busy="true"]')).not.toBeNull();
    expect(m.root.querySelector("button.rail-toggle")).toBeNull();
    const button = await vi.waitFor(() => { flush(); const b = m.root.querySelector<HTMLButtonElement>("button.rail-toggle"); expect(b).not.toBeNull(); return b!; });
    expect(m.root.querySelector("aside.rail[aria-busy]")).toBeNull();
    expect(button.closest("aside.rail")).not.toBeNull();
    expect(button.closest("aside.rail")!.getAttribute("aria-label")).toBe("Activity");
    expect(button.getAttribute("aria-label")).toBe("Expand activity: 1 pending, 1 needs you");
    flush(() => button.click());
    expect(ctl.togglePanel).toHaveBeenCalledTimes(1);
    m.unmount();
  });

  it("shows the question's dot as <html data-questions> comes and goes, the strip's box unchanged", async () => {
    const { m } = island();
    const button = await strip(m);
    const shown = button.closest("div.rail")!;
    expect(shown.querySelector(".rail-q.on")).toBeNull();
    const svg = shown.querySelector(".rail-plot svg")!;
    document.documentElement.toggleAttribute("data-questions", true);
    try {
      await vi.waitFor(() => { flush(); expect(shown.querySelector(".rail-q.on")).not.toBeNull(); });
      expect(button.getAttribute("aria-label")).toBe("Expand activity: 1 pending, 1 needs you, a question for you");
      // The same button and drawing: the dot is drawn in place.
      expect(m.root.querySelector("button.rail-toggle")).toBe(button);
      expect(shown.querySelector(".rail-plot svg")).toBe(svg);
    } finally { document.documentElement.removeAttribute("data-questions"); }
    await vi.waitFor(() => { flush(); expect(shown.querySelector(".rail-q.on")).toBeNull(); });
    m.unmount();
  });

  it("counts a thread an agent opened as needing the viewer only while <html data-questions> names it", async () => {
    const { m } = island([{ ...thread, comments: [{ ...thread.comments[0], author_kind: "agent", author_name: "claude", via_harness: "claude-code" }] }]);
    const button = await strip(m);
    const reads = (label: string) => vi.waitFor(() => { flush(); expect(button.getAttribute("aria-label")).toBe(label); });
    await reads("Expand activity: 1 pending");
    try {
      // A question in another thread, then one in this one.
      document.documentElement.setAttribute("data-questions", "tr2");
      await reads("Expand activity: 1 pending, a question for you");
      document.documentElement.setAttribute("data-questions", "tr1 tr2");
      await reads("Expand activity: 1 pending, 1 needs you, a question for you");
    } finally { document.documentElement.removeAttribute("data-questions"); }
    await reads("Expand activity: 1 pending");
    m.unmount();
  });

  it("shows no strip docked at the bottom", () => {
    document.documentElement.dataset.drawer = "bottom";
    const bottom = island();
    expect(bottom.m.root.querySelector(".rail")).toBeNull();
    bottom.m.unmount();
  });

  it("shows the strip with no threads, saying so", async () => {
    const { m } = island([]);
    const button = await strip(m);
    expect(button.getAttribute("aria-label")).toBe("Expand activity: no comments");
    expect(m.root.querySelector(".rail-quiet")!.textContent).toBe("No comments");
    m.unmount();
  });

  describe("while the drawer stays collapsed", () => {
    const clock = () => (globalThis as unknown as { claxTestClock: { advance(ms: number): void; dueIn(l: string): number | null } }).claxTestClock;
    const box = (m: { root: HTMLElement }) => m.root.querySelector<HTMLElement>(".strip-flag");
    const posted = async () => {
      const { m, ctl } = island();
      await strip(m);
      flush(() => ctl.state.update(x => ({ ...x, posted: "tr1" })));
      return { m, ctl };
    };

    it("says a comment it posted is sent to no one, offers to send it and to show it, and marks the strip", async () => {
      const { m, ctl } = await posted();
      // Announced in the strip's status region, there before the box.
      expect(box(m)!.parentElement!.getAttribute("role")).toBe("status");
      expect(box(m)!.querySelector("p")!.textContent).toMatch(/^(Comment 1|Your comment) posted\. Not sent to anyone yet\.$/);
      expect(m.root.querySelector(".rail-new.on")).not.toBeNull();
      const [send, show] = Array.from(box(m)!.querySelectorAll<HTMLButtonElement>(".strip-flag-acts button"));
      expect(send.textContent).toBe("Send to @agent");
      flush(() => send.click());
      expect(ctl.sendThread).toHaveBeenCalledWith(thread);
      // Its send tells of itself, in the same box.
      flush(() => ctl.state.update(x => ({ ...x, threads: [{ ...thread, sent_to_agent: true }] })));
      expect(box(m)!.querySelector("p")!.textContent).toMatch(/sent to an agent\.$/);
      expect(Array.from(box(m)!.querySelectorAll(".strip-flag-acts button"))).toEqual([show]);
      flush(() => show.click());
      expect(ctl.showInDrawer).toHaveBeenCalledWith(expect.objectContaining({ id: thread.id }));
      m.unmount();
    });

    it("fades six seconds after it appears, the strip's mark staying; not while the pointer or focus is in it", async () => {
      // The test clock is real time plus its skew: real time stands still
      // here, so the box falls due 6000 ms after it appears however long the
      // steps between take, and the advance below stops 1 ms short of it.
      const realNow = performance.now();
      const frozen = vi.spyOn(performance, "now").mockImplementation(() => realNow);
      onTestFinished(() => frozen.mockRestore());
      const { m } = await posted();
      // (to float rounding: the clock adds its skew to the reading)
      expect(clock().dueIn("strip-flag")).toBeCloseTo(6000, 6);
      flush(() => clock().advance(5999));
      expect(box(m)).not.toBeNull();
      flush(() => box(m)!.dispatchEvent(new Event("pointerenter")));
      flush(() => clock().advance(1));
      expect(box(m)!.classList.contains("strip-flag-out")).toBe(false);
      flush(() => box(m)!.dispatchEvent(new Event("pointerleave")));
      expect(box(m)!.classList.contains("strip-flag-out")).toBe(true);
      flush(() => clock().advance(350));
      expect(box(m)).toBeNull();
      expect(m.root.querySelector(".rail-new.on")).not.toBeNull();
      m.unmount();
    });

    it("tells of an agent's reply and of a new version, and × dismisses the box", async () => {
      const { m, ctl } = island();
      await strip(m);
      const reply = { id: "tr1.2", thread_id: "tr1", author_kind: "agent" as const, author_name: "claude", via_harness: "claude-code", body: "Done", created_at: at };
      flush(() => ctl.state.update(x => ({ ...x, threads: [{ ...thread, comments: [...thread.comments, reply], owner: { handle: "claude", name: null, person: null, live: true } }] })));
      expect(box(m)!.querySelector("p")!.textContent).toMatch(/^@claude replied on (comment 1|your comment)\.$/);
      flush(() => box(m)!.querySelector<HTMLButtonElement>(".strip-flag-x")!.click());
      expect(box(m)).toBeNull();
      m.unmount();
    });
  });
});
