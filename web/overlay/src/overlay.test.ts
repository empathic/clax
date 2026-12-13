import { render as renderComponent } from "@testing-library/svelte";
import { flushSync, tick } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Anchor } from "../../bridge/src/protocol";
import type { RenderResult } from "../../bridge/src/clip";
import type { NewReport, Reopening, Verification } from "../../sdk/src/reporter";
import type { Badge, DiagLine, Report, ReportPage } from "../../sdk/src/types";
import { mount, type Mounted } from "../../shell/src/test/svelte";
import type { FlattenDeps, Surface } from "./annotate";
import type { CaptureDeps } from "./capture";
import { PAGE_ANCHOR, POLL_MS, type ReporterApi, Session, type Timers } from "./model";
import Overlay from "./Overlay.svelte";
import { PluginHost } from "../../sdk/src/plugin";
import { browser, classic, logs, presentations } from "./plugins";
import type { Picked, Picker } from "./picker";
import { settled } from "../../shell/src/test/settled";

const anchor: Anchor = { kind: "element", selector: "#total", quote: "Total: $12", prefix: "Items: 3", suffix: null, html_hash: "h:4f2a", rect: { x: 10, y: 20, w: 100, h: 20, scrollX: 0, scrollY: 40, viewportW: 1024 }, custom_name: null, file: "index.html", label: "Total: $12", name: "Total" };
/** An element pick at `anchor` whose clip `render` draws, leaving nothing out. */
const picked = (render: () => Promise<ArrayBuffer>): Picked =>
  ({ anchor, mode: "element", rect: () => ({ x: 0, y: 0, w: 100, h: 20 }), render: () => render().then(png => ({ png, omitted: [], at: { x: 0, y: 0, w: 100, h: 20 }, scale: 1 })) });
const when = new Date("2026-10-29T07:12:03.120Z");
const lines: DiagLine[] = [{ at: "2026-10-29T07:12:00Z", level: "error", kind: "error", text: "TypeError: total is undefined" }];

function report(id: string, bodies: string[], over: Partial<Report> = {}): Report {
  return {
    id, queue_id: "q1", artifact: { id: "a1", external_id: "e", title: "Shop", url: "https://shop.example/", metadata: null, metadata_version: 0, revision: null },
    anchor, status: "open", state: "open", reporter_id: "u1", metadata: null, metadata_version: 0, has_clip: false, claim: null, created_at: "",
    comments: bodies.map((body, i) => ({ id: `${id}c${i}`, author_kind: i ? "agent" : "reporter", author_name: i ? "Triage agent" : "u1", body, created_at: "" })),
    ...over,
  };
}
const proposed = (id: string) => report(id, ["The end date is wrong", "Fixed the end date in 0.6.1"], {
  state: "fix_proposed",
  fixes: [{ n: 1, summary: "Fixed the end date in 0.6.1", url: "https://github.com/o/leave/pull/12", verify_url: "https://leave.example/req/1", proposer_name: "Triage agent", proposer_kind: "agent", created_at: "", outcome: "pending" }],
});

function manualTimers() {
  const due: { fn: () => void; ms: number; id: number }[] = [];
  let next = 0;
  return {
    set: (fn: () => void, ms: number) => { const id = ++next; due.push({ fn, ms, id }); return id; },
    clear: (h: unknown) => { const i = due.findIndex(d => d.id === h); if (i >= 0) due.splice(i, 1); },
    /** Runs the timers due after `ms`. */
    fire(ms: number) { for (const d of due.filter(x => x.ms === ms)) { due.splice(due.indexOf(d), 1); d.fn(); } },
    pending: () => due.map(d => d.ms),
  } satisfies Timers & Record<string, unknown>;
}
const settle = settled;

/** Flattening as a canvas would, without one: the marks' count is the PNG. */
let drawn: number[];
const flatten: FlattenDeps = {
  decode: async () => ({ width: 100, height: 20, image: {} as CanvasImageSource }),
  surface: () => {
    let marks = 0;
    const ctx = new Proxy({}, { get: (_, k) => (k === "measureText" ? () => ({ width: 10 }) : k === "drawImage" ? () => {} : typeof k === "string" && /Rect|stroke|fillText/.test(k) ? () => { marks++; } : () => {}), set: () => true }) as Surface["ctx"];
    return { ctx, png: async () => { drawn.push(marks); return new Blob([new Uint8Array([7, marks])], { type: "image/png" }); } };
  },
};

let view: Mounted<Record<string, unknown>>;
let modes: boolean[];
let areas: boolean[];
let done: number;
let keyboards: number;
let onPick: (p: Picked) => void;
let onCancel: () => void;
let filed: NewReport[];
let verified: [string, Verification | undefined][];
let reopened: [string, Reopening][];
let seen: string[];
let badges: Badge[];
let pages: ReportPage[];
let listed: number;
let comments: [string, string][];
/** The reports `client.report` answers; any other is 404. */
let linkable: Report[];
let previewed: () => Promise<Report[]>;
let previewAsks: number;
let timers: ReturnType<typeof manualTimers>;
let host: HTMLElement;
let screens: number;
let contexts: number;
let client: ReporterApi;
const urls = URL as unknown as { createObjectURL?: unknown; revokeObjectURL?: unknown };
const had = { create: urls.createObjectURL, revoke: urls.revokeObjectURL };

const pickerOf = () => (p: (x: Picked) => void, c: () => void): Picker => {
  onPick = p;
  onCancel = c;
  return { set: on => modes.push(on), areasOnly: on => areas.push(on), keyboard: () => { keyboards++; }, done: () => { done++; }, destroy: () => {} };
};
const capture: CaptureDeps = {
  supported: false,
  renderViewport: async (): Promise<RenderResult> => { screens++; return { png: new Uint8Array([137, 80, 78, 71]).buffer, omitted: [], at: { x: 0, y: 0, w: 800, h: 600 }, scale: 1 }; },
};
const session = () => new Session({ context: () => { contexts++; return { release: { version: "0.6.0", commit: "f7e862ab0" }, flags: { claxbot: true }, app: { view: "cart" } }; }, metadata: () => ({ build: "7" }), recorder: { lines: () => lines, count: () => 1, stop: () => {} }, now: () => when }, window);
const props = (over: Record<string, unknown> = {}) => ({ client, doc: document, host, picker: pickerOf(), externalId: "shop-cart", session: session(), capture, flatten, timers, plugins: new PluginHost(classic()), ...over });

beforeEach(() => {
  urls.createObjectURL = () => "blob:clip";
  urls.revokeObjectURL = () => {};
  modes = [];
  areas = [];
  done = 0;
  keyboards = 0;
  filed = [];
  verified = [];
  reopened = [];
  seen = [];
  badges = [];
  pages = [];
  listed = 0;
  comments = [];
  linkable = [];
  previewed = async () => [];
  previewAsks = 0;
  drawn = [];
  screens = 0;
  contexts = 0;
  timers = manualTimers();
  client = {
    fileReport: async r => { filed.push(r); return report("t9", [r.body]); },
    myReports: async () => { listed++; return pages.shift() ?? { reports: [], next: null }; },
    comment: async (id, body) => { comments.push([id, body]); return report(id, ["first", body]); },
    verify: async (id, v) => { verified.push([id, v]); return report(id, ["The end date is wrong"], { state: "verified", status: "resolved" }); },
    reopen: async (id, r) => { reopened.push([id, r]); return report(id, ["The end date is wrong", r.body], { state: "open" }); },
    badge: async () => badges.shift() ?? { waiting: 0, report_ids: [] },
    seen: async id => { seen.push(id); },
    report: async id => {
      const r = linkable.find(x => x.id === id);
      if (!r) throw Object.assign(new Error("not found"), { code: "not_found", status: 404 });
      return r;
    },
    previews: () => { previewAsks++; return previewed(); },
  };
  host = document.createElement("div");
  document.body.append(host);
  view = mount(Overlay as never, props(), host);
});
afterEach(() => {
  view.unmount();
  host.remove();
  urls.createObjectURL = had.create;
  urls.revokeObjectURL = had.revoke;
});

const q = <E extends HTMLElement = HTMLElement>(s: string) => view.root.querySelector<E>(s);
/** A button's name as a screen reader hears it: its text without what is aria-hidden. */
const nameOf = (b: Element) => { const c = b.cloneNode(true) as Element; c.querySelectorAll('[aria-hidden="true"]').forEach(n => n.remove()); return c.textContent?.trim(); };
const button = (label: string) => [...view.root.querySelectorAll("button")].find(b => nameOf(b) === label);
const typeIn = (sel: string, v: string) => { const t = q<HTMLTextAreaElement>(sel)!; t.value = v; t.dispatchEvent(new Event("input", { bubbles: true })); flushSync(); };
const type = (v: string) => typeIn(".composer textarea", v);
const click = (b: HTMLElement | undefined | null) => { if (!b) throw new Error("no such button"); b.click(); flushSync(); };
const key = (k: string, target: EventTarget = document.body) => { target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, composed: true })); flushSync(); };

describe("the overlay", () => {
  it("starts Element mode from the launcher's mode bar, and Cancel or Escape ends it", async () => {
    expect(q(".launcher")).not.toBeNull();
    click(button("Report"));
    expect(modes).toEqual([true]);
    // The hint is said once the bar is there (a live region filled after it mounts).
    expect(q('.modebar [role="status"]')?.textContent).toBe("");
    await tick();
    flushSync();
    expect(q(".modebar")?.textContent).toMatch(/Click what your report is about/);
    expect(q('.modebar button[aria-pressed="true"]')?.textContent).toMatch(/Element/);
    click(button("Cancel"));
    expect(modes).toEqual([true, false]);
    expect(q(".modebar")).toBeNull();
    click(button("Report"));
    onCancel();
    flushSync();
    expect(modes).toEqual([true, false, true, false]);
    expect(q(".modebar")).toBeNull();
  });

  it("switches modes with E, A and S, and leaves with Escape", async () => {
    click(button("Report"));
    key("a");
    expect(areas.at(-1)).toBe(true);
    expect(q('.modebar button[aria-pressed="true"]')?.textContent).toMatch(/Area/);
    expect(q(".modebar")?.textContent).toMatch(/Drag over/);
    key("e");
    expect(areas.at(-1)).toBe(false);
    // Typing in a field of the page is not a mode key.
    const field = document.createElement("input");
    document.body.append(field);
    key("a", field);
    expect(areas.at(-1)).toBe(false);
    field.remove();
    key("Escape");
    expect(q(".modebar")).toBeNull();
    expect(modes.at(-1)).toBe(false);
  });

  it("S takes a screen capture", async () => {
    click(button("Report"));
    key("s");
    await settle();
    expect(screens).toBe(1);
    expect(modes.at(-1)).toBe(false);
    expect(q(".modebar")).toBeNull();
    expect(q(".composer .quote")?.textContent).toBe("What the page shows");
    expect(q<HTMLImageElement>(".composer .annotator img")?.getAttribute("src")).toBe("blob:clip");
    type("The banner covers the total");
    click(button("Send"));
    await settle();
    expect(filed).toHaveLength(1);
    expect(filed[0].anchor).toEqual(PAGE_ANCHOR);
    expect(filed[0].context).toMatchObject({ v: 1, captured_at: when.toISOString(), release: { version: "0.6.0" }, capture: { mode: "screen", method: "dom", omitted: [] } });
    // A Screen capture has no marks: its PNG is sent as taken.
    expect(drawn).toEqual([]);
  });

  it("opens the composer at a pick with the clip and its outline, and sends the report with them", async () => {
    click(button("Report"));
    let rendered: (b: ArrayBuffer) => void = () => {};
    onPick(picked(() => new Promise(r => { rendered = r; })));
    flushSync();
    await settle();
    expect(modes.at(-1)).toBe(false);
    expect(contexts).toBe(1);
    expect(q(".composer .quote")?.textContent).toBe("«Total: $12»");
    expect(q(".composer [role=status]")?.textContent).toMatch(/Taking the screenshot/);
    rendered(new Uint8Array([137, 80, 78, 71]).buffer);
    await settle();
    expect(done).toBe(1);
    const img = q<HTMLImageElement>(".composer .annotator img");
    expect(img?.getAttribute("src")).toBe("blob:clip");
    expect(img?.alt).toBe("Screenshot of the picked part of the page");
    // The pick's outline is drawn as a box, which Undo removes.
    expect(view.root.querySelectorAll(".annotator svg [data-kind=box]")).toHaveLength(1);
    expect(q(".composer textarea")?.getAttribute("aria-label")).toBe("Report");
    expect(button("Send")?.disabled).toBe(true);
    type("The total should include tax");
    click(button("Send"));
    await settle();
    expect(filed).toHaveLength(1);
    expect(filed[0]).toMatchObject({ body: "The total should include tax", anchor, externalId: "shop-cart", metadata: { build: "7" }, url: location.href });
    // The box was drawn into the PNG sent.
    expect(drawn).toEqual([1]);
    expect(filed[0].clip).toBeInstanceOf(Blob);
    expect(q(".composer")).toBeNull();
    expect(q(".filed")?.textContent).toMatch(/Filed/);
    expect(document.activeElement).toBe(button("View in Your reports"));
  });

  it("sends the clip without the outline once it is undone, and no clip when unticked", async () => {
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    click(button("Undo"));
    expect(view.root.querySelectorAll(".annotator svg [data-kind]")).toHaveLength(0);
    type("Plain");
    click(button("Send"));
    await settle();
    expect(drawn).toEqual([]);
    expect(filed[0].clip).toBeInstanceOf(Blob);
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    click(q('input[aria-label="Include screenshot"]'));
    type("No picture");
    click(button("Send"));
    await settle();
    expect("clip" in filed[1]).toBe(false);
  });

  it("hides the screenshot preview while Include screenshot is unticked", async () => {
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    expect(q(".annotator")).not.toBeNull();
    click(q('input[aria-label="Include screenshot"]'));
    await settle();
    expect(q(".annotator")).toBeNull();
    click(q('input[aria-label="Include screenshot"]'));
    await settle();
    expect(q(".annotator")).not.toBeNull();
  });

  it("sends recent errors only when ticked", async () => {
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    const box = q<HTMLInputElement>('input[aria-label="Include recent errors (1)"]')!;
    expect(box.checked).toBe(false);
    type("Without");
    click(button("Send"));
    await settle();
    expect("diagnostics" in filed[0]).toBe(false);
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    click(q('input[aria-label="Include recent errors (1)"]'));
    type("With");
    click(button("Send"));
    await settle();
    expect(filed[1].diagnostics).toEqual(lines);
  });

  it("preview shows the context JSON", async () => {
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    const details = q<HTMLDetailsElement>(".composer details.sent")!;
    expect(details.querySelector("summary")?.textContent).toBe("What's sent");
    const json = details.querySelector("pre.context")!.textContent!;
    expect(JSON.parse(json)).toMatchObject({ v: 1, captured_at: when.toISOString(), release: { version: "0.6.0", commit: "f7e862ab0" }, flags: { claxbot: true }, app: { view: "cart" }, capture: { mode: "element", method: "dom" } });
    expect(details.textContent).toMatch(/Recent errors are not sent/);
    // How long a report is kept is said where what's sent is.
    expect(details.textContent).toMatch(/Kept until deleted/);
    click(q('input[aria-label="Include recent errors (1)"]'));
    expect(details.querySelector(".diag")?.textContent).toMatch(/TypeError: total is undefined/);
  });

  it("offers the exact screenshot, taken with the overlay stepped aside, and keeps the page render when it is refused", async () => {
    view.unmount();
    const seenOpacity: string[] = [];
    let answer: "ok" | "denied" = "ok";
    const exact: CaptureDeps = {
      ...capture,
      supported: true,
      painted: async () => {},
      display: async () => {
        seenOpacity.push(host.style.getPropertyValue("opacity"));
        return answer === "ok" ? { ok: true, png: new Uint8Array([9, 9]).buffer, thisTab: true } : { ok: false, reason: "denied", message: "no" };
      },
    };
    view = mount(Overlay as never, props({ capture: exact }), host);
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    expect(view.root.querySelectorAll(".annotator svg [data-kind=box]")).toHaveLength(1);
    click(button("Use exact screenshot"));
    await settle();
    // The overlay's host is transparent while the browser captures, and shown again after.
    expect(seenOpacity).toEqual(["0"]);
    expect(host.style.getPropertyValue("opacity")).toBe("");
    // The reporter's marks are moved onto the exact screenshot, and the composer says so.
    expect(view.root.querySelectorAll(".annotator svg [data-kind=box]")).toHaveLength(1);
    expect(q(".composer .marks")?.textContent).toMatch(/Your marks were moved onto the new screenshot/);
    expect(button("Use exact screenshot")).toBeUndefined();
    type("Exact");
    click(button("Send"));
    await settle();
    expect(filed[0].context?.capture).toEqual({ mode: "element", method: "display" });
    // Refused: the page render stays, and the composer says why.
    answer = "denied";
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    click(button("Use exact screenshot"));
    await settle();
    expect(q(".composer .warn")?.textContent).toMatch(/You cancelled screen sharing/);
    expect(view.root.querySelectorAll(".annotator svg [data-kind=box]")).toHaveLength(1);
  });

  it("draws every kind of mark from the keyboard, announced, and redacts the pick in one step", async () => {
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    const stage = q(".annotator .stage")!;
    expect(stage.tabIndex).toBe(0);
    stage.focus();
    const said = async () => { await tick(); flushSync(); return q(".annotator [aria-live]")?.textContent; };
    const marks = () => [...view.root.querySelectorAll(".annotator svg [data-kind]")].map(n => n.getAttribute("data-kind"));
    for (const [tool, kind] of [["Box", "box"], ["Arrow", "arrow"], ["Redact", "redact"]] as const) {
      click(button(tool));
      stage.focus();
      key("Enter", stage);
      expect(await said()).toMatch(/first corner set/);
      key("ArrowRight", stage);
      key("ArrowDown", stage);
      key("Enter", stage);
      expect(await said()).toMatch(/added\./);
      expect(marks().at(-1)).toBe(kind);
    }
    // Escape drops a first corner, and leaves the draft be.
    key("Enter", stage);
    key("Escape", stage);
    expect(await said()).toBe("Mark cancelled.");
    expect(q(".composer")).not.toBeNull();
    click(button("Text"));
    stage.focus();
    key("Enter", stage);
    const input = q<HTMLInputElement>('.annotator input[aria-label="Text to add"]')!;
    input.value = "this one";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    flushSync();
    expect(marks().at(-1)).toBe("text");
    expect(await said()).toBe("Text added.");
    click(button("Redact the pick"));
    const last = view.root.querySelectorAll(".annotator svg [data-kind=redact]");
    const r = last[last.length - 1];
    expect(["x", "y", "width", "height"].map(a => r.getAttribute(a))).toEqual(["0", "0", "100", "20"]);
    type("Marked");
    click(button("Send"));
    await settle();
    expect(drawn).toEqual([7]);
  });

  it("starts the crosshair where the stage shows the image, keeps it in view, and says a repeated message again", async () => {
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    const stage = q(".annotator .stage")!;
    const svg = q(".annotator svg")!;
    // A drawing 800 px tall, scrolled 300 px down a 240 px stage (the image is 100 x 20 px).
    const rect = (top: number, height: number) => () => ({ top, bottom: top + height, left: 0, right: 354, width: 354, height, x: 0, y: top, toJSON() {} }) as DOMRect;
    stage.getBoundingClientRect = rect(0, 240);
    svg.getBoundingClientRect = rect(-300, 800);
    stage.focus();
    key("ArrowDown", stage);
    const cross = () => Number(q(".annotator .crosshair")?.getAttribute("data-y"));
    // The middle of the stage is 420 px down the drawing: 10.5 of its 20 px; then one step down.
    expect(cross()).toBe(11 + 3);
    expect(stage.scrollTop).toBe(32);
    const texts: string[] = [];
    const live = q(".annotator [aria-live]")!;
    new MutationObserver(() => texts.push(live.textContent ?? "")).observe(live, { childList: true, characterData: true, subtree: true });
    for (let i = 0; i < 2; i++) {
      key("Enter", stage);
      await settle();
      key("Escape", stage);
      await settle();
    }
    expect(texts.filter(t => t === "Mark cancelled.")).toHaveLength(2);
  });

  it("shows the page the report points at in What's sent, from what is sent", async () => {
    document.title = "Cart";
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    const page = q(".composer details.sent dl.page")!;
    const rows = Object.fromEntries([...page.querySelectorAll("dt")].map(dt => [dt.textContent, dt.nextElementSibling?.textContent]));
    expect(rows).toMatchObject({ Title: "Cart", Address: location.href, Artifact: "shop-cart", Kind: "element", Selector: "#total", Text: "Total: $12" });
    // And the whole anchor, every field as sent.
    expect(JSON.parse(q(".composer details.sent pre.anchor")!.textContent!)).toEqual(anchor);
  });

  it("asks before a new report drops a Still broken note, and a reopen's capture can be retaken", async () => {
    pages.push({ reports: [proposed("t1")], next: null });
    click(button("Your reports"));
    await settle();
    click(q(".panel .row"));
    click(button("Still broken"));
    await settle();
    click(button("Element"));
    onPick(picked(async () => new Uint8Array([5]).buffer));
    await settle();
    typeIn(".composer textarea", "Still wrong");
    click(button("Retake the screenshot"));
    expect(q(".modebar")).not.toBeNull();
    key("Escape");
    expect(q(".modebar")).toBeNull();
    await settle();
    expect(document.activeElement).toBe(q(".composer textarea"));
    click(button("Report"));
    expect(q('[role="alertdialog"]')?.textContent).toMatch(/Still broken/);
    click(button("Keep writing"));
    expect(q('[role="alertdialog"]')).toBeNull();
    expect(q<HTMLTextAreaElement>('.composer[aria-label="Still broken"] textarea')?.value).toBe("Still wrong");
    click(button("Report"));
    click(button("Drop it"));
    expect(q('.composer[aria-label="Still broken"]')).toBeNull();
    expect(q(".modebar")).not.toBeNull();
    expect(modes.at(-1)).toBe(true);
  });

  it("is a toolbar: the arrow keys move between its buttons, and Element again picks from the keyboard", () => {
    click(button("Report"));
    const focused = () => nameOf(document.activeElement!);
    expect(focused()).toBe("Element");
    const press = (k: string) => key(k, document.activeElement!);
    press("ArrowRight");
    expect(focused()).toBe("Area");
    press("ArrowRight");
    press("ArrowRight");
    expect(focused()).toBe("Your reports");
    press("ArrowRight");
    expect(focused()).toBe("Cancel");
    press("ArrowRight");
    expect(focused()).toBe("Element");
    press("ArrowLeft");
    expect(focused()).toBe("Cancel");
    press("Home");
    expect(focused()).toBe("Element");
    press("End");
    expect(focused()).toBe("Cancel");
    // No arrow started picking, and the bar kept focus.
    expect(keyboards).toBe(0);
    expect(q(".modebar")?.contains(document.activeElement)).toBe(true);
    // E (or the pressed Element button) again: picking from the keyboard,
    // focus leaving the bar so Enter picks.
    key("e");
    expect(keyboards).toBe(1);
    expect(q(".modebar")?.contains(document.activeElement)).toBe(false);
    click(button("Element"));
    expect(keyboards).toBe(2);
    // Not from another mode: E there chooses Element.
    key("a");
    key("e");
    expect(keyboards).toBe(2);
    expect(q('.modebar button[aria-pressed="true"]')?.textContent).toMatch(/Element/);
  });

  it("gives focus back to Report when the mode bar closes", () => {
    click(button("Report"));
    key("Escape");
    expect(document.activeElement).toBe(q(".report-btn"));
  });

  it("announces what the keyboard outlines in the mode bar", async () => {
    view.unmount();
    let hover: ((what: string | null) => void) | undefined;
    const withHover = (p: (x: Picked) => void, c: () => void, h?: (what: string | null) => void): Picker => { hover = h; return pickerOf()(p, c); };
    view = mount(Overlay as never, props({ picker: withHover }), host);
    click(button("Report"));
    hover?.("h2: Total");
    flushSync();
    expect(q(".modebar [aria-live]")?.textContent).toBe("Outlined h2: Total.");
  });

  it("filed event fires with the report", async () => {
    view.unmount();
    const heard: Report[] = [];
    view = mount(Overlay as never, props({ onFiled: (r: Report) => heard.push(r) }), host);
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    type("Wrong");
    click(button("Send"));
    await settle();
    expect(heard.map(r => r.id)).toEqual(["t9"]);
    expect(q(".filed p")?.textContent).toBe("Filed. Replies and fixes show in Your reports.");
    pages.push({ reports: [report("t9", ["Wrong"])], next: null });
    click(button("View in Your reports"));
    await settle();
    expect(q(".panel")).not.toBeNull();
    expect(q('.panel li.open')?.textContent).toMatch(/Wrong/);
  });

  it("opens Your reports from the mode bar, and has no such button when reports are off", async () => {
    click(button("Report"));
    flushSync();
    expect(q(".modebar")).not.toBeNull();
    pages.push({ reports: [report("t9", ["Wrong"])], next: null });
    click(button("Your reports"));
    await settle();
    expect(q(".modebar")).toBeNull();
    expect(q(".panel")).not.toBeNull();
    view.unmount();
    view = mount(Overlay as never, props({ reports: "off" }), host);
    click(button("Report"));
    flushSync();
    expect([...host.querySelectorAll(".modebar button")].map(b => b.textContent)).not.toContain("Your reports");
  });

  it("opens Your reports from the mode bar with R", async () => {
    click(button("Report"));
    flushSync();
    pages.push({ reports: [report("t9", ["Wrong"])], next: null });
    key("r");
    await settle();
    expect(q(".modebar")).toBeNull();
    expect(q(".panel")).not.toBeNull();
  });

  it("reads Your reports in a full view: each report a heading, with its page and dates; Escape goes back", async () => {
    pages.push({ reports: [report("t9", ["Wrong"])], next: null });
    click(button("Report"));
    flushSync();
    click(button("Your reports"));
    await settle();
    click(button("Full view"));
    flushSync();
    expect(q(".panel.full")).not.toBeNull();
    expect(q(".panel h4 button.row")).not.toBeNull();
    click(q(".panel h4 button.row") as HTMLElement);
    flushSync();
    expect(q(".by")?.textContent).toMatch(/Filed by/);
    key("Escape", q(".panel") as HTMLElement);
    await settle();
    expect(q(".panel.full")).toBeNull();
    expect(q(".panel")).not.toBeNull();
    expect(nameOf(document.activeElement!)).toBe("Full view");
  });

  it("Full view: the clip with Fit/1x/2x, the anchor line, Conversation and Context, refetching the clip no more than once across a poll", async () => {
    const ctx = {
      v: 1 as const, captured_at: "2026-10-29T07:12:03.120Z",
      environment: {
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        platform: "MacIntel", viewport: { w: 1024, h: 768, dpr: 2 }, color_scheme: "dark" as const,
        url: "https://shop.example/cart?step=2", title: "Shopping cart",
      },
    };
    let clipCalls = 0;
    client.clipUrl = async (id: string) => { clipCalls++; return `blob:clip-${id}`; };
    const withClip = () => report("t9", ["Wrong total"], { has_clip: true, context: ctx });
    pages.push({ reports: [withClip()], next: null });
    view.unmount();
    view = mount(Overlay as never, props(), host);
    click(button("Report"));
    flushSync();
    click(button("Your reports"));
    await settle();
    click(button("Full view"));
    flushSync();
    click(q(".panel h4 button.row") as HTMLElement);
    flushSync();
    await settle();
    expect(clipCalls).toBe(1);
    expect([...view.root.querySelectorAll(".zoom button")].map(b => b.textContent?.trim())).toEqual(["Fit", "1×", "2×"]);
    const img = q<HTMLImageElement>(".clipbox img");
    expect(img?.src).toContain("blob:clip-t9");
    expect(img?.alt).toMatch(/Element: Total: \$12/);
    expect(q(".anchor")?.textContent).toMatch(/On Element: Total: \$12/);
    expect([...q(".panel")!.querySelectorAll("h5")].map(h => h.textContent)).toEqual(["Conversation", "Context"]);
    expect(q(".thread .c")).toBeNull();
    expect(q(".ctx")?.textContent).toMatch(/Captured/);
    expect(q(".ctx")?.textContent).toMatch(/Chrome 131/);
    expect(q(".ctx")?.textContent).toMatch(/1024 × 768 @2x · dark/);
    expect(q(".ctx")?.textContent).toMatch(/Shopping cart/);
    // Zoom is a plain toggle, not a refetch.
    click([...view.root.querySelectorAll(".zoom button")].find(b => b.textContent?.trim() === "1×") as HTMLElement);
    expect(clipCalls).toBe(1);
    // "Your reports" polls every POLL_MS; the same report (a new object) must not refetch the clip.
    pages.push({ reports: [withClip()], next: null });
    timers.fire(POLL_MS);
    await settle();
    expect(clipCalls).toBe(1);
  });

  it("shows no clip in Full view when the client exposes no clipUrl, even with has_clip", async () => {
    pages.push({ reports: [report("t9", ["Wrong total"], { has_clip: true })], next: null });
    click(button("Report"));
    flushSync();
    click(button("Your reports"));
    await settle();
    click(button("Full view"));
    flushSync();
    click(q(".panel h4 button.row") as HTMLElement);
    flushSync();
    await settle();
    expect(q(".clip")).toBeNull();
  });

  it("turns the full view on and off with F, but not while typing a reply", async () => {
    pages.push({ reports: [report("t9", ["Wrong"])], next: null });
    click(button("Report"));
    flushSync();
    click(button("Your reports"));
    await settle();
    const panel = q(".panel") as HTMLElement;
    key("f", panel);
    await settle();
    expect(q(".panel.full")).not.toBeNull();
    const field = document.createElement("textarea");
    q(".panel")!.append(field);
    key("f", field);
    await settle();
    expect(q(".panel.full")).not.toBeNull();
    field.remove();
    key("f", q(".panel") as HTMLElement);
    await settle();
    expect(q(".panel.full")).toBeNull();
  });

  it("groups Your reports by where each stands, newest first in a group, and opens any number at once", async () => {
    const a = { ...report("t1", ["Old open"]), state: "open" as const, created_at: "2026-11-01T00:00:00Z" };
    const b = { ...report("t2", ["New open"]), state: "open" as const, created_at: "2026-11-05T00:00:00Z" };
    const c = { ...report("t3", ["Done"]), state: "resolved" as const, created_at: "2026-11-06T00:00:00Z" };
    pages.push({ reports: [a, c, b], next: null });
    click(button("Report"));
    flushSync();
    click(button("Your reports"));
    await settle();
    expect([...host.querySelectorAll(".panel h3.group")].map(h => h.textContent?.replace(/\s+\d+$/, ""))).toEqual(["Open", "Closed"]);
    const rows = [...host.querySelectorAll<HTMLButtonElement>(".panel button.row")];
    expect(rows.map(r => r.querySelector(".sum")?.textContent)).toEqual(["New open", "Old open", "Done"]);
    click(rows[0]);
    flushSync();
    click(rows[2]);
    flushSync();
    expect(host.querySelectorAll('.panel button.row[aria-expanded="true"]').length).toBe(2);
  });

  it("holds the host page still while the full view is open, and gives its scroll back after", async () => {
    pages.push({ reports: [report("t9", ["Wrong"])], next: null });
    document.documentElement.style.overflow = "";
    click(button("Report"));
    flushSync();
    click(button("Your reports"));
    await settle();
    click(button("Full view"));
    flushSync();
    expect(document.documentElement.style.overflow).toBe("hidden");
    click(button("Back to panel"));
    flushSync();
    expect(document.documentElement.style.overflow).toBe("");
  });

  it("tells the host whether a report is under way, once per change", async () => {
    view.unmount();
    const told: boolean[] = [];
    view = mount(Overlay as never, props({ onActive: (on: boolean) => told.push(on) }), host);
    flushSync();
    expect(told).toEqual([false]);
    click(button("Report"));
    flushSync();
    expect(told).toEqual([false, true]);
    // Picking, and the form after the pick, are one report under way: nothing new is told.
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    expect(told).toEqual([false, true]);
    click(button("Cancel"));
    await settle();
    expect(told).toEqual([false, true, false]);
  });

  /** Files a report "Wrong" from an element pick, started by `start` (the launcher's Report by default). */
  const fileOne = async (start = () => click(button("Report"))) => {
    start();
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    type("Wrong");
    click(button("Send"));
    await settle();
  };

  it("given onShowReports, the Filed notice names reportsLabel and hands the host the report filed, with focus on Report", async () => {
    view.unmount();
    const asked: { id?: string; focus: Element | null }[] = [];
    view = mount(Overlay as never, props({ reportsLabel: "Feedback", onShowReports: (r?: Report) => asked.push({ id: r?.id, focus: document.activeElement }) }), host);
    await fileOne();
    expect(q(".filed p")?.textContent).toBe("Filed. Replies and fixes show in Feedback.");
    expect(document.activeElement).toBe(button("View in Feedback"));
    click(button("View in Feedback"));
    await settle();
    expect(asked).toEqual([{ id: "t9", focus: q(".report-btn") }]);
    expect(q(".filed")).toBeNull();
    expect(q(".panel")).toBeNull();
    expect(listed).toBe(0);
    expect(document.activeElement).toBe(q(".report-btn"));
  });

  it("given onShowReports and no launcher, the Filed notice gives focus back to the page, where the host may move it", async () => {
    view.unmount();
    const field = document.createElement("input");
    document.body.append(field);
    const asked: (Element | null)[] = [];
    const r = renderComponent(Overlay as never, { props: props({ launcher: false, onShowReports: () => { asked.push(document.activeElement); field.focus(); } }) as never, target: host });
    flushSync();
    try {
      await fileOne(() => { (r.component as unknown as { report(): void }).report(); flushSync(); });
      expect(document.activeElement).toBe(button("View in Your reports"));
      click(button("View in Your reports"));
      await settle();
      expect(asked).toEqual([document.body]);
      expect(document.activeElement).toBe(field);
      expect(q(".filed")).toBeNull();
      expect(q(".panel")).toBeNull();
    } finally {
      field.remove();
      r.unmount();
      view = mount(Overlay as never, props(), host);
    }
  });

  it("given onShowReports, the launcher's Your reports calls it with no report and closes the mode bar; showReports() still opens the panel", async () => {
    view.unmount();
    const asked: (Report | undefined)[][] = [];
    const r = renderComponent(Overlay as never, { props: props({ onShowReports: (...a: (Report | undefined)[]) => asked.push(a) }) as never, target: host });
    flushSync();
    const at = <E extends HTMLElement = HTMLElement>(s: string) => host.querySelector<E>(s);
    try {
      click(at(".report-btn"));
      expect(at(".modebar")).not.toBeNull();
      click(at(".reports-btn"));
      await settle();
      expect(asked).toEqual([[undefined]]);
      expect(at(".modebar")).toBeNull();
      expect(modes.at(-1)).toBe(false);
      expect(at(".panel")).toBeNull();
      expect(listed).toBe(0);
      (r.component as unknown as { showReports(): void }).showReports();
      await settle();
      expect(at(".panel")).not.toBeNull();
      // Open, the launcher's button closes the panel, as without the hook.
      click(at(".reports-btn"));
      expect(at(".panel")).toBeNull();
      expect(asked).toHaveLength(1);
    } finally {
      r.unmount();
      view = mount(Overlay as never, props(), host);
    }
  });

  it("launcher false mounts no launcher and report() opens the mode bar", async () => {
    view.unmount();
    const r = renderComponent(Overlay as never, { props: props({ launcher: false }) as never, target: host });
    flushSync();
    expect(host.querySelector(".launcher")).toBeNull();
    expect(host.querySelector(".report-btn")).toBeNull();
    const api = r.component as unknown as { report(o?: { mode?: string }): void; showReports(): void };
    api.report();
    flushSync();
    expect(host.querySelector(".modebar")).not.toBeNull();
    expect(modes).toEqual([true]);
    api.report({ mode: "area" });
    flushSync();
    expect(areas.at(-1)).toBe(true);
    api.showReports();
    await settle();
    expect(host.querySelector(".panel")).not.toBeNull();
    expect(host.querySelector(".modebar")).toBeNull();
    r.unmount();
    view = mount(Overlay as never, props(), host);
  });

  it("a reporter who may not file has no Report button, and report() does nothing", () => {
    view.unmount();
    view = mount(Overlay as never, props({ canFile: false }), host);
    expect(button("Report")).toBeUndefined();
    expect(button("Your reports")).toBeDefined();
  });

  it('with reports: "off", the launcher is Report alone: no Your reports, no panel, no polling, and a send still files', async () => {
    view.unmount();
    let asked = 0;
    client.badge = async () => { asked++; return { waiting: 0, report_ids: [] }; };
    const r = renderComponent(Overlay as never, { props: props({ reports: "off" }) as never, target: host });
    flushSync();
    await settle();
    const api = r.component as unknown as { showReports(): void };
    const at = (s: string) => host.querySelector(s);
    expect(at(".reports-btn")).toBeNull();
    expect([...at(".launcher")!.querySelectorAll("button")].map(nameOf)).toEqual(["Report"]);
    api.showReports();
    await settle();
    expect(at(".panel")).toBeNull();
    (at(".report-btn") as HTMLButtonElement).click();
    flushSync();
    onPick(picked(async () => new ArrayBuffer(0)));
    await settle();
    const t = at(".composer textarea") as HTMLTextAreaElement;
    t.value = "Off but still filed";
    t.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync();
    [...host.querySelectorAll("button")].find(b => nameOf(b) === "Send")!.click();
    flushSync();
    await settle();
    expect(filed.map(f => f.body)).toEqual(["Off but still filed"]);
    expect(at(".filed")?.textContent).not.toMatch(/Your reports/);
    expect(at(".panel")).toBeNull();
    expect(listed).toBe(0);
    expect(asked).toBe(0);
    expect(timers.pending()).not.toContain(POLL_MS);
    r.unmount();
    view = mount(Overlay as never, props(), host);
  });

  it('with reports: "button" (the default), Your reports sits beside Report', () => {
    expect([...q(".launcher")!.querySelectorAll("button")].map(nameOf)).toEqual(["Your reports", "Report"]);
  });

  it("files the page's URL with its query and without its fragment", async () => {
    const was = location.href;
    history.replaceState(null, "", "/leave?team=7#req-2");
    try {
      click(button("Report"));
      onPick(picked(async () => new ArrayBuffer(0)));
      await settle();
      type("Wrong date");
      click(button("Send"));
      await settle();
      expect(filed[0].url).toBe(`${location.origin}/leave?team=7`);
    } finally {
      history.replaceState(null, "", was);
    }
  });

  it("drops a kept draft's screenshot when the app moves to another page, names the page a screenshot is of, and never sends one of a page left", async () => {
    const was = location.href;
    history.replaceState(null, "", "/dashboard");
    try {
      click(button("Report"));
      onPick(picked(async () => new Uint8Array([1]).buffer));
      await settle();
      expect(q(".composer .of")?.textContent).toBe("Of /dashboard.");
      type("The diff is empty");
      click(button("Your reports"));
      await settle();
      // The app's own route change: pushState, no event.
      history.pushState(null, "", "/pr/12/files");
      click(q('[aria-label="Close your reports"]'));
      click(button("Send"));
      await settle();
      expect(filed).toEqual([]);
      expect(q(".composer .annotator img")).toBeNull();
      expect(q(".composer .of")).toBeNull();
      expect(view.root.textContent).toContain("The page changed, so the screenshot of /dashboard was dropped.");
      expect(q<HTMLTextAreaElement>(".composer textarea")?.value).toBe("The diff is empty");
      click(button("Send"));
      await settle();
      expect(filed[0]).toMatchObject({ url: `${location.origin}/pr/12/files`, body: "The diff is empty" });
      expect(filed[0].clip ?? null).toBeNull();
    } finally {
      history.replaceState(null, "", was);
    }
  });

  it("keeps the screenshot when only the query changes (a filter, a tab): the same page", async () => {
    const was = location.href;
    history.replaceState(null, "", "/dashboard");
    try {
      click(button("Report"));
      onPick(picked(async () => new Uint8Array([1]).buffer));
      await settle();
      history.replaceState(null, "", "/dashboard?tab=open");
      type("Counts are off");
      click(button("Send"));
      await settle();
      expect(filed).toHaveLength(1);
      expect(filed[0].clip).toBeTruthy();
    } finally {
      history.replaceState(null, "", was);
    }
  });

  it("drops a capture that ends after the app moved to another page", async () => {
    const was = location.href;
    history.replaceState(null, "", "/dashboard");
    try {
      let finish!: (b: ArrayBuffer) => void;
      click(button("Report"));
      onPick(picked(() => new Promise<ArrayBuffer>(ok => { finish = ok; })));
      await settle();
      history.pushState(null, "", "/pr/12/files");
      finish(new Uint8Array([1]).buffer);
      await settle();
      expect(q(".composer .annotator img")).toBeNull();
      expect(view.root.textContent).toContain("the screenshot of /dashboard was dropped");
    } finally {
      history.replaceState(null, "", was);
    }
  });

  it("Your reports opened over a draft hides the composer and keeps the draft for when it closes", async () => {
    click(button("Report"));
    onPick(picked(async () => new Uint8Array([1]).buffer));
    await settle();
    type("Half written");
    click(button("Your reports"));
    await settle();
    expect(q(".composer")).toBeNull();
    expect(q(".panel")).not.toBeNull();
    click(q('[aria-label="Close your reports"]'));
    expect(q(".panel")).toBeNull();
    expect(q<HTMLTextAreaElement>(".composer textarea")?.value).toBe("Half written");
    expect(q<HTMLImageElement>(".composer .annotator img")?.getAttribute("src")).toBe("blob:clip");
    type("Half written, now done");
    click(button("Send"));
    await settle();
    expect(filed.map(r => r.body)).toEqual(["Half written, now done"]);
  });

  it("stacks the panel above the launcher", async () => {
    click(button("Your reports"));
    await settle();
    const dock = [...q(".dock")!.children].map(c => c.className.split(" ")[0]);
    expect(dock).toEqual(["panel", "launcher"]);
  });

  it("sends without a clip when the clip cannot be drawn", async () => {
    click(button("Report"));
    onPick(picked(() => Promise.reject(new Error("a cross-origin image"))));
    await settle();
    expect(q(".composer [role=status]")?.textContent).toMatch(/No screenshot: a cross-origin image/);
    type("Broken");
    click(button("Send"));
    await settle();
    expect(filed).toHaveLength(1);
    expect("clip" in filed[0]).toBe(false);
  });

  it("waits for a clip still being taken before it sends", async () => {
    click(button("Report"));
    let rendered: (b: ArrayBuffer) => void = () => {};
    onPick(picked(() => new Promise(r => { rendered = r; })));
    await settle();
    type("Soon");
    click(button("Send"));
    await settle();
    expect(filed).toHaveLength(0);
    expect(button("Sending…")).toBeDefined();
    rendered(new Uint8Array([1]).buffer);
    await settle();
    expect(filed).toHaveLength(1);
    expect(filed[0].clip).toBeInstanceOf(Blob);
  });

  it("keeps the text when a send fails, and says why", async () => {
    client.fileReport = async () => { throw Object.assign(new Error("x"), { code: "network" }); };
    click(button("Report"));
    onPick(picked(async () => new ArrayBuffer(0)));
    await settle();
    type("Keep me");
    click(button("Send"));
    await settle();
    expect(q("[role=alert]")?.textContent).toMatch(/Not sent: The feedback service could not be reached/);
    expect(q<HTMLTextAreaElement>(".composer textarea")?.value).toBe("Keep me");
    expect(button("Send")?.disabled).toBe(false);
  });

  it("Cancel drops the draft", async () => {
    click(button("Report"));
    onPick(picked(async () => new ArrayBuffer(0)));
    await settle();
    click(button("Cancel"));
    expect(q(".composer")).toBeNull();
    expect(document.activeElement).toBe(q(".report-btn"));
  });

  it("with no launcher, gives focus back to the host's own trigger that opened it", async () => {
    view.unmount();
    const r = renderComponent(Overlay as never, { props: props({ launcher: false }) as never, target: host });
    flushSync();
    const trigger = document.createElement("button");
    trigger.textContent = "Feedback";
    document.body.append(trigger);
    try {
      trigger.focus();
      (r.component as unknown as { report(o?: { mode?: string }): void }).report({ mode: "note" });
      flushSync();
      await settle();
      const t = host.querySelector<HTMLTextAreaElement>(".composer textarea")!;
      expect(document.activeElement).toBe(t);
      t.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      flushSync();
      expect(host.querySelector(".composer")).toBeNull();
      expect(document.activeElement).toBe(trigger);
    } finally {
      trigger.remove();
    }
  });

  it("Escape in the composer drops the draft and gives focus back to Report", async () => {
    click(button("Report"));
    onPick(picked(async () => new ArrayBuffer(0)));
    await settle();
    const t = q<HTMLTextAreaElement>(".composer textarea")!;
    expect(document.activeElement).toBe(t);
    t.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    flushSync();
    expect(q(".composer")).toBeNull();
    expect(document.activeElement).toBe(q(".report-btn"));
  });

  it("polls Your reports every POLL_MS only while it is open, and shows replies", async () => {
    pages.push({ reports: [report("t1", ["Typo in header", "Fixed, thanks"])], next: null });
    expect(listed).toBe(0);
    click(button("Your reports"));
    await settle();
    expect(listed).toBe(1);
    expect(q(".panel")?.textContent).toMatch(/Typo in header/);
    expect(q(".panel")?.textContent).toMatch(/1 reply/);
    click(q(".panel .row"));
    expect(q(".panel .thread")?.textContent).toMatch(/Fixed, thanks/);
    expect(q(".panel .thread")?.textContent).toMatch(/Triage agent/);
    expect(timers.pending()).toContain(POLL_MS);
    pages.push({ reports: [report("t1", ["Typo in header", "Fixed, thanks", "Deployed"])], next: null });
    timers.fire(POLL_MS);
    await settle();
    expect(listed).toBe(2);
    expect(q(".panel")?.textContent).toMatch(/2 replies/);
    click(q('[aria-label="Close your reports"]'));
    expect(q(".panel")).toBeNull();
    expect(timers.pending()).not.toContain(POLL_MS);
    timers.fire(POLL_MS);
    await settle();
    expect(listed).toBe(2);
  });

  describe("a link to one report", () => {
    const at = location.href;
    afterEach(() => history.replaceState(null, "", at));
    /** Mounts the overlay anew on a page whose address is `path`. */
    async function landOn(path: string, over: Record<string, unknown> = {}) {
      view.unmount();
      history.replaceState({ kept: 1 }, "", path);
      view = mount(Overlay as never, props(over), host);
      await settle();
    }

    it("opens Your reports on the report, past the first page, and leaves the URL", async () => {
      linkable = [proposed("t7")];
      pages.push({ reports: [report("t1", ["Typo"])], next: "c2" });
      await landOn("/invoices/4821?tab=lines&clax-report=t7#top");
      expect(location.pathname + location.search + location.hash).toBe("/invoices/4821?tab=lines#top");
      expect(history.state).toEqual({ kept: 1 });
      expect(q(".panel")).not.toBeNull();
      expect(q('.panel li.open .fix.waiting')?.textContent).toMatch(/Fixed the end date/);
      expect(seen).toEqual(["t7"]);
      expect(view.root.querySelectorAll(".panel .row")).toHaveLength(2);
    });

    it("a report the reporter cannot read leaves the page as it was", async () => {
      await landOn("/page?clax-report=t404");
      expect(location.search).toBe("");
      expect(q(".panel")).toBeNull();
      expect(listed).toBe(0);
    });

    it("hands the report to the host's own page when it has one", async () => {
      linkable = [report("t7", ["Typo"])];
      const shown: (Report | undefined)[] = [];
      await landOn("/page?clax-report=t7", { onShowReports: (r?: Report) => shown.push(r) });
      expect(shown.map(r => r?.id)).toEqual(["t7"]);
      expect(q(".panel")).toBeNull();
    });
  });

  it("marks a report read when it is opened", async () => {
    pages.push({ reports: [report("t1", ["Typo"])], next: null });
    click(button("Your reports"));
    await settle();
    click(q(".panel .row"));
    await settle();
    expect(seen).toEqual(["t1"]);
  });

  it("replies on a report from Your reports", async () => {
    pages.push({ reports: [report("t1", ["Typo"])], next: null });
    click(button("Your reports"));
    await settle();
    click(q(".panel .row"));
    const t = q<HTMLTextAreaElement>(".panel textarea")!;
    expect(t.getAttribute("aria-label")).toBe("Reply");
    t.value = "Still there";
    t.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync();
    click(button("Reply"));
    await settle();
    expect(comments).toEqual([["t1", "Still there"]]);
    expect(q(".panel .thread")?.textContent).toMatch(/Still there/);
  });

  it("fix_proposed report shows It's fixed and Still broken; It's fixed calls verify", async () => {
    pages.push({ reports: [proposed("t1")], next: null });
    click(button("Your reports"));
    await settle();
    expect(q(".panel .state")?.textContent).toBe("Fix ready for you to check");
    click(q(".panel .row"));
    const fix = q(".panel .fix.waiting")!;
    expect(fix.textContent).toMatch(/Fixed the end date in 0\.6\.1/);
    expect(fix.querySelector<HTMLAnchorElement>('a[data-link="change"]')?.href).toBe("https://github.com/o/leave/pull/12");
    expect(fix.querySelector<HTMLAnchorElement>('a[data-link="verify"]')?.href).toBe("https://leave.example/req/1");
    expect(button("Still broken")).toBeDefined();
    // The reply box says who hears a reply while the fix waits.
    expect(q(".panel .reply-note")?.textContent).toMatch(/Triage agent.*queue's people.*Still broken/s);
    const before = contexts;
    click(button("It's fixed"));
    await settle();
    expect(verified.map(([id]) => id)).toEqual(["t1"]);
    expect(verified[0][1]?.context).toMatchObject({ v: 1, release: { version: "0.6.0" } });
    expect(verified[0][1]?.context && "capture" in verified[0][1].context).toBe(false);
    expect(contexts).toBe(before + 1);
    expect(q(".panel .state")?.textContent).toBe("Fixed: you confirmed it");
    expect(button("It's fixed")).toBeUndefined();
  });

  it("a person's waiting fix: the reply box names the queue's people, not an agent at work", async () => {
    const r = proposed("t1");
    r.fixes = [{ ...r.fixes![0], proposer_name: "Mia", proposer_kind: "person" }];
    pages.push({ reports: [r], next: null });
    click(button("Your reports"));
    await settle();
    click(q(".panel .row"));
    const note = q(".panel .reply-note")?.textContent ?? "";
    expect(note).toMatch(/queue's people.*Mia.*Still broken/s);
    expect(note).not.toMatch(/at work/);
  });

  it("a fix from a server that names no proposer kind reads as an agent's, as before the kind", async () => {
    const r = proposed("t1");
    const { proposer_kind: _, ...older } = r.fixes![0];
    r.fixes = [older];
    pages.push({ reports: [r], next: null });
    click(button("Your reports"));
    await settle();
    click(q(".panel .row"));
    expect(q(".panel .reply-note")?.textContent ?? "").toMatch(/goes to Triage agent while they are still at work/);
  });

  it("a verified or resolved report of the reporter's own offers Still broken, which reopens it", async () => {
    const confirmed = report("t1", ["The end date is wrong"], { state: "verified", status: "resolved", mine: true });
    const closed = report("t2", ["Typo"], { state: "resolved", status: "resolved", resolve_reason: "wontfix", mine: true });
    pages.push({ reports: [confirmed, closed], next: null });
    click(button("Your reports"));
    await settle();
    const rows = () => [...view.root.querySelectorAll<HTMLElement>(".panel .row")];
    click(rows()[1]);
    expect(q(".panel .verdict.reopen button")?.textContent).toBe("Still broken");
    click(rows()[0]);
    expect(button("It's fixed")).toBeUndefined();
    click(q(".panel .verdict.reopen button"));
    await settle();
    expect(q('.composer[aria-label="Still broken"]')?.textContent).toMatch(/The end date is wrong/);
    typeIn(".composer textarea", "Broken again since 0.7");
    click(button("Send"));
    await settle();
    expect(reopened.map(([id, r]) => [id, r.body])).toEqual([["t1", "Broken again since 0.7"]]);
  });

  it("another reporter's report offers no verdict and no Still broken", async () => {
    const theirs = { ...proposed("t1"), mine: false };
    const closed = report("t2", ["Typo"], { state: "verified", status: "resolved", mine: false });
    pages.push({ reports: [theirs, closed], next: null });
    click(button("Your reports"));
    await settle();
    for (const i of [0, 1]) {
      click(view.root.querySelectorAll<HTMLElement>(".panel .row")[i]);
      expect(button("Still broken")).toBeUndefined();
      expect(button("It's fixed")).toBeUndefined();
    }
  });

  it("Still broken requires a note and sends reopen with the new clip", async () => {
    pages.push({ reports: [proposed("t1")], next: null });
    click(button("Your reports"));
    await settle();
    click(q(".panel .row"));
    click(button("Still broken"));
    await settle();
    // The panel gives way to a note and the mode bar, with no mode on yet.
    expect(q(".panel")).toBeNull();
    const composer = q('.composer[aria-label="Still broken"]')!;
    expect(composer.textContent).toMatch(/The end date is wrong/);
    expect(q(".modebar")).not.toBeNull();
    expect(q('.modebar button[aria-pressed="true"]')).toBeNull();
    expect(modes).toEqual([]);
    expect(button("Send")?.disabled).toBe(true);
    click(button("Element"));
    expect(modes).toEqual([true]);
    onPick(picked(async () => new Uint8Array([5]).buffer));
    await settle();
    expect(q(".modebar")).toBeNull();
    expect(q<HTMLImageElement>(".composer .annotator img")?.getAttribute("src")).toBe("blob:clip");
    typeIn(".composer textarea", "Still says 3 to 7 on the summary");
    click(button("Send"));
    await settle();
    expect(reopened).toHaveLength(1);
    const [id, r] = reopened[0];
    expect(id).toBe("t1");
    expect(r.body).toBe("Still says 3 to 7 on the summary");
    expect(r.clip).toBeInstanceOf(Blob);
    expect(drawn).toEqual([1]);
    expect(r.context).toMatchObject({ v: 1, capture: { mode: "element", method: "dom" } });
    expect(q(".composer")).toBeNull();
    expect(q(".panel")).not.toBeNull();
  });

  it("pulses the launcher once when the badge rises, shows its count, and opens on the waiting report", async () => {
    view.unmount();
    const heard: number[] = [];
    badges.push({ waiting: 0, report_ids: [] }, { waiting: 1, report_ids: ["t1"] });
    view = mount(Overlay as never, props({ onBadge: (n: number) => heard.push(n) }), host);
    await settle();
    expect(heard).toEqual([0]);
    expect(q(".reports-btn .count")).toBeNull();
    window.dispatchEvent(new Event("focus"));
    await settle();
    expect(heard).toEqual([0, 1]);
    expect(q(".reports-btn .count")?.textContent).toBe("1");
    expect(q(".launcher.pulse")).not.toBeNull();
    pages.push({ reports: [report("t0", ["Older"]), proposed("t1")], next: null });
    click(button("Your reports 1"));
    await settle();
    expect(q(".panel li.open")?.textContent).toMatch(/The end date is wrong/);
    expect(seen).toEqual(["t1"]);
  });

  describe("the preview banner", () => {
    /** Mounts the overlay anew, with `previews` answering `answer` first. */
    const remount = async (...answers: (() => Promise<Report[]>)[]) => {
      view.unmount();
      previewAsks = 0;
      previewed = () => (answers.shift() ?? (async () => []))();
      view = mount(Overlay as never, props(), host);
      await settle();
    };
    const banner = () => q('section[aria-label="A fix for your report"]');

    it("names the report and its fix when this origin carries one", async () => {
      await remount(async () => [proposed("t1")]);
      expect(previewAsks).toBe(1);
      const b = banner()!;
      expect(b.textContent).toMatch(/This preview has a fix for your report/);
      expect(b.textContent).toMatch(/The end date is wrong/);
      expect(b.textContent).toMatch(/Fix 1:.*Fixed the end date in 0\.6\.1/);
      expect(b.querySelector<HTMLAnchorElement>("a")?.href).toBe("https://github.com/o/leave/pull/12");
      expect(b.textContent).not.toMatch(/more/);
    });

    it("shows the first of several and counts the rest", async () => {
      await remount(async () => [proposed("t1"), proposed("t2")]);
      expect(banner()?.textContent).toMatch(/and 1 more/);
    });

    it("shows nothing when no fix waits here, or when the ask fails", async () => {
      expect(banner()).toBeNull();
      await remount(async () => { throw Object.assign(new Error("not found"), { code: "not_found" }); });
      expect(previewAsks).toBeGreaterThan(0);
      expect(banner()).toBeNull();
      expect(q(".launcher")).not.toBeNull();
    });

    it("It's fixed verifies the report and the banner goes", async () => {
      await remount(async () => [proposed("t1")]);
      click(button("It's fixed"));
      await settle();
      expect(verified.map(([id]) => id)).toEqual(["t1"]);
      expect(verified[0][1]?.context).toMatchObject({ v: 1 });
      expect(banner()).toBeNull();
    });

    it("a refused verdict says so and keeps the banner", async () => {
      await remount(async () => [proposed("t1")]);
      client.verify = async () => { throw Object.assign(new Error("gone"), { code: "not_fix_proposed" }); };
      click(button("It's fixed"));
      await settle();
      expect(q(".notice")?.textContent).toBe("Not sent: No fix is waiting for your check any more.");
      expect(banner()).not.toBeNull();
    });

    it("Still broken opens the reopen note, and its send asks again", async () => {
      await remount(async () => [proposed("t1")], async () => [proposed("t1")]);
      click(button("Still broken"));
      await settle();
      expect(banner()).toBeNull();
      expect(q('.composer[aria-label="Still broken"]')?.textContent).toMatch(/The end date is wrong/);
      typeIn(".composer textarea", "Still says 3 to 7");
      click(button("Send"));
      await settle();
      expect(reopened.map(([id, r]) => [id, r.body])).toEqual([["t1", "Still says 3 to 7"]]);
      expect(banner()).toBeNull();
    });

    it("Add a note… opens the report in Your reports, whose reply comments on it", async () => {
      await remount(async () => [proposed("t1")]);
      pages.push({ reports: [proposed("t1")], next: null });
      click(button("Add a note…"));
      await settle();
      expect(banner()).toBeNull();
      expect(q(".panel li.open")?.textContent).toMatch(/The end date is wrong/);
      expect(seen).toEqual(["t1"]);
      typeIn(".panel textarea", "Works, but slow");
      click(button("Reply"));
      await settle();
      expect(comments).toEqual([["t1", "Works, but slow"]]);
    });
  });

  it("while comment mode is on, presses on the overlay stop before the page's listeners, and others go on", () => {
    click(button("Report"));
    const heard: string[] = [];
    const page = (e: Event) => { heard.push((e.target as Element).tagName); };
    document.addEventListener("mousedown", page, true);
    const outside = document.createElement("p");
    document.body.append(outside);
    try {
      q(".modebar button")!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, composed: true }));
      outside.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, composed: true }));
      click(button("Cancel"));
      expect(heard).toEqual(["P"]);
      click(button("Report"));
      expect(modes.at(-1)).toBe(true);
      click(button("Picking…"));
      q(".launcher button")!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, composed: true }));
      expect(heard).toEqual(["P", "BUTTON"]);
    } finally {
      document.removeEventListener("mousedown", page, true);
      outside.remove();
    }
  });
});

describe("the dialog (Addendum 10: Changeling's Send feedback as the reference) and white label (Addendum 11)", () => {
  // Changeling's own words, as its container gives them: the code names no one.
  const copy = {
    title: "Send feedback",
    intro: "Tell Changeling’s operators what went wrong or what you would like. Your report goes to Changeling’s feedback queue, where the operators and their agents read and answer it.",
    retention: "Reports are kept until an operator deletes them.",
    reportsLabel: "Your reports",
    reportsUrl: "https://changeling.example/feedback",
  };
  const open = async (over: Record<string, unknown> = {}) => {
    view.unmount();
    // The host's own data (its flags) is the host's words: this one names no vendor, so what is left is the overlay's.
    const neutral = new Session({ context: () => ({ release: { version: "0.6.0" }, flags: { beta: true } }), recorder: { lines: () => lines, count: () => 1, stop: () => {} }, now: () => when }, window);
    const r = renderComponent(Overlay as never, { props: props({ session: neutral, launcher: false, presentation: "dialog", plugins: new PluginHost([...classic(), presentations()]), copy, ...over }) as never, target: host });
    flushSync();
    (r.component as unknown as { report(o?: { mode?: string }): void }).report({ mode: "note" });
    await settle();
    return r;
  };
  /** Every string a reader or a curious user meets: text, attributes (names and values), and accessible names. */
  const everything = (root: Element) => {
    const out: string[] = [root.textContent ?? ""];
    for (const el of [root, ...root.querySelectorAll("*")]) {
      out.push(el.localName);
      for (const a of el.attributes) out.push(a.name, a.value);
      if (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) out.push(el.placeholder, el.value);
    }
    return out;
  };

  it("lays out the reference dialog: heading, intro, What happened?, Attach, What will be sent, retention, Cancel / Send feedback", async () => {
    const r = await open();
    try {
      const dialog = host.querySelector<HTMLElement>('[role="dialog"]')!;
      expect(dialog.getAttribute("aria-modal")).toBe("true");
      expect(host.querySelector(`#${dialog.getAttribute("aria-labelledby")}`)?.textContent).toBe("Send feedback");
      expect(host.querySelector(`#${dialog.getAttribute("aria-describedby")}`)?.textContent).toBe(copy.intro);
      expect([...host.querySelectorAll(".head button, .head a")].map(b => b.textContent?.trim())).toEqual(["Close · Esc", "Your reports ↗"]);
      const yours = host.querySelector<HTMLAnchorElement>(".head a")!;
      expect([yours.href, yours.target, yours.rel]).toEqual([copy.reportsUrl, "_blank", "noreferrer"]);
      const note = host.querySelector<HTMLTextAreaElement>("#cx-note")!;
      expect(host.querySelector(`label[for="cx-note"]`)?.textContent).toBe("What happened?");
      expect(note.placeholder).toBe("What you did, what you expected, what you saw");
      expect(host.querySelector("fieldset.attach legend")?.textContent).toBe("Attach");
      expect(host.querySelector("fieldset.attach")?.textContent).toMatch(/A screenshot of this page.*Pick an element on the page.*without one, the report is about the whole page/s);
      const sendBtn = [...host.querySelectorAll<HTMLButtonElement>(".actions button")];
      expect(sendBtn.map(b => b.textContent)).toEqual(["Cancel", "Send feedback"]);
      expect(sendBtn[1].disabled).toBe(true);
      expect(host.querySelector(".retention")?.textContent).toBe(copy.retention);
      note.value = "The total is wrong";
      note.dispatchEvent(new Event("input", { bubbles: true }));
      await settle();
      expect(sendBtn[1].disabled).toBe(false);
      const sent = host.querySelector<HTMLElement>('section[aria-labelledby="cx-sending-title"]')!;
      expect(sent.querySelector("h3")?.textContent).toBe("What will be sent");
      const rows = Object.fromEntries([...sent.querySelectorAll("dt")].map(dt => [dt.textContent, dt.nextElementSibling?.textContent]));
      expect(rows).toMatchObject({ Note: "The total is wrong", Page: location.href.replace(/#.*$/, ""), Version: "0.6.0", Screenshot: "Not attached", Element: "None: the whole page" });
    } finally { r.unmount(); }
  });

  it("without a reports URL, opens Your reports in its own view; without copy, says nothing of whose it is", async () => {
    const r = await open({ copy: {} });
    try {
      expect(host.querySelector(".head a")).toBeNull();
      expect(host.querySelector<HTMLButtonElement>(".head .yours-btn")?.textContent).toBe("Your reports");
      expect(host.querySelector(".intro")).toBeNull();
      expect(host.querySelector('[role="dialog"]')?.hasAttribute("aria-describedby")).toBe(false);
      expect(host.querySelector(".retention")).toBeNull();
    } finally { r.unmount(); }
  });

  it("matches Changeling's dialog (Addendum 1): the screenshot an unticked opt-in, the log lines listed, a Browser row", async () => {
    const logLines = [{ at: "2026-11-03T12:00:00Z", level: "warn" as const, text: "slow render" }, { at: "2026-11-03T12:00:01Z", level: "error" as const, text: "fetch failed" }];
    const r = await open({ plugins: new PluginHost([...classic(), presentations(), logs({ source: () => logLines }), browser()]) });
    try {
      const shot = [...host.querySelectorAll<HTMLLabelElement>("fieldset.attach label")].find(l => l.textContent?.trim() === "A screenshot of this page")!;
      const box = shot.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
      expect(box.checked).toBe(false);
      expect(host.querySelector(".listing")).toBeNull();
      const logBox = host.querySelector<HTMLInputElement>('input[aria-label="The app\'s recent log lines"]')!;
      expect(logBox.checked).toBe(false);
      logBox.click();
      await settle();
      expect(host.querySelector(".listing")?.textContent).toBe("warn slow render\nerror fetch failed");
      const rows = Object.fromEntries([...host.querySelectorAll(".sending dt")].map(dt => [dt.textContent, dt.nextElementSibling?.textContent]));
      expect(rows.Browser).toContain(navigator.userAgent);
      expect(rows.Screenshot).toBe("Not attached");
      // Ticking the screenshot takes one: the mode bar opens.
      box.click();
      await settle();
      expect(host.querySelector(".modebar")).not.toBeNull();
    } finally { r.unmount(); }
  });

  it("with an install (Addendum 2): its one-line lede names where the report goes in the install's words, Your reports goes to the reporter page, and none of it says Clax", async () => {
    const queueInfo = { name: "Changeling's feedback queue", page: "https://feedback.example/queues/q1", reporterPage: "https://feedback.example/reporter/q1" };
    const wording = { productName: null, reportLabel: "Send feedback", queueLabel: "Goes to" };
    const r = await open({ queueInfo, wording, copy: { retention: copy.retention } });
    try {
      const dialog = host.querySelector<HTMLElement>('[role="dialog"]')!;
      const lede = host.querySelector(`#${dialog.getAttribute("aria-describedby")}`)!;
      expect(lede.textContent).toBe("Goes to Changeling's feedback queue");
      expect(lede.classList.contains("queue-line")).toBe(true);
      expect(host.querySelector(".intro")).toBeNull();
      const yours = host.querySelector<HTMLAnchorElement>(".head a.yours-btn")!;
      expect([yours.href, yours.textContent]).toEqual([queueInfo.reporterPage, "Your reports ↗"]);
      expect(host.querySelector(".composer")!.getAttribute("aria-label")).toBe("New report");
      expect(everything(host).filter(s => /clax/i.test(s))).toEqual([]);
    } finally { r.unmount(); }
    // The install's reports_button off: no Your reports in the dialog's header.
    const off = await open({ queueInfo, wording, reports: "off" });
    try {
      expect(host.querySelector(".head .yours-btn")).toBeNull();
      expect([...host.querySelectorAll(".head button, .head a")].map(b => b.textContent?.trim())).toEqual(["Close · Esc"]);
    } finally { off.unmount(); }
  });

  it("never names Clax: no 'clax' in its text, element names, attributes or accessible names, in the dialog, its notices, or Your reports", async () => {
    client.clipUrl = async (id: string) => `blob:clip-${id}`;
    pages.push({ reports: [report("t9", ["The total is wrong"], {
      has_clip: true,
      context: {
        v: 1, captured_at: "2026-10-29T07:12:03.120Z",
        environment: { user_agent: "Mozilla/5.0 Chrome/131.0.0.0 Safari/537.36", platform: "MacIntel", viewport: { w: 1024, h: 768, dpr: 1 }, color_scheme: "light", url: "https://shop.example/cart", title: "Cart" },
      },
    })], next: null });
    const r = await open();
    try {
      const comp = r.component as unknown as { showReports(): void };
      const note = host.querySelector<HTMLTextAreaElement>("#cx-note")!;
      note.value = "The total is wrong";
      note.dispatchEvent(new Event("input", { bubbles: true }));
      await settle();
      const strings = everything(host);
      host.querySelector<HTMLFormElement>(".composer")!.requestSubmit();
      await settle();
      strings.push(...everything(host));
      comp.showReports();
      await settle();
      // The Full view, expanded on the fixture report above: its clip, anchor line and Context render too.
      const fullBtn = [...host.querySelectorAll("button")].find(b => b.textContent?.includes("Full view"));
      fullBtn?.click();
      flushSync();
      (host.querySelector(".panel h4 button.row") as HTMLElement | null)?.click();
      flushSync();
      await settle();
      strings.push(...everything(host));
      // A failure's words too.
      client.fileReport = async () => { throw Object.assign(new Error("offline"), { code: "network" }); };
      (r.component as unknown as { report(o?: { mode?: string }): void }).report({ mode: "note" });
      await settle();
      const n = host.querySelector<HTMLTextAreaElement>("#cx-note");
      if (n) { n.value = "again"; n.dispatchEvent(new Event("input", { bubbles: true })); await settle(); host.querySelector<HTMLFormElement>(".composer")?.requestSubmit(); await settle(); }
      strings.push(...everything(host));
      expect(strings.join("\n")).toMatch(/Send feedback/);
      expect(strings.filter(s => /clax/i.test(s))).toEqual([]);
    } finally { r.unmount(); }
  });
});

describe("the overlay of an install", () => {
  const queueInfo = { name: "Changelist bugs", page: "https://clax.example/queues/q1", reporterPage: "https://clax.example/reporter/q1" };
  const remount = (over: Record<string, unknown>) => { view.unmount(); view = mount(Overlay as never, props(over), host); };

  it("names its queue at the top of the Report panel, in its words, as the note's description", async () => {
    remount({ queueInfo, wording: { productName: "Acme", reportLabel: "Feedback", queueLabel: "Sends to" } });
    expect(button("Report")).toBeUndefined();
    click(button("Feedback"));
    key("s");
    await settle();
    const form = q<HTMLFormElement>(".composer")!;
    expect(form.getAttribute("aria-label")).toBe("Acme: New report");
    // The line is the panel's first child, so nothing above it moves it.
    expect(form.firstElementChild?.className).toContain("queue-line");
    const line = q("#cx-queue")!;
    expect(line.textContent).toBe("Sends to Changelist bugs");
    expect(q<HTMLAnchorElement>("#cx-queue a")!.href).toBe(queueInfo.reporterPage);
    expect(q(".composer textarea")!.getAttribute("aria-describedby")).toBe("cx-queue");
    expect(form.textContent).not.toMatch(/Clax/);
  });

  it("opens the reporter's view through a fresh view link", async () => {
    const opened: { opener: unknown; location: { href: string }; close(): void } = { opener: window, location: { href: "" }, close: () => {} };
    const open = vi.spyOn(window, "open").mockReturnValue(opened as unknown as Window);
    remount({ queueInfo, client: { ...client, viewLink: async () => "https://clax.example/reporter/q1/enter?code=cxrc_1" } });
    click(button("Report"));
    key("s");
    await settle();
    click(q("#cx-queue a"));
    await settle();
    expect(open).toHaveBeenCalledWith("about:blank", "_blank");
    expect(opened.location.href).toBe("https://clax.example/reporter/q1/enter?code=cxrc_1");
    expect(opened.opener).toBeNull();
    open.mockRestore();
  });

  it("names no queue without an install, and offers no Element mode with the picker off", async () => {
    expect(q("#cx-queue")).toBeNull();
    remount({ elementPicker: false });
    click(button("Report"));
    await tick();
    flushSync();
    expect(q('.modebar button[aria-pressed="true"]')?.textContent).toMatch(/Area/);
    expect([...view.root.querySelectorAll(".modebar .modes button")].map(b => nameOf(b))).toEqual(["Area", "Screen"]);
    key("e");
    expect(q('.modebar button[aria-pressed="true"]')?.textContent).toMatch(/Area/);
    expect(modes.at(-1)).toBe(true);
    expect(areas.at(-1)).toBe(true);
  });
});
