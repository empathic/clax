import { createRawSnippet } from "svelte";
import { describe, expect, it, vi } from "vitest";
import type { Version } from "./api";
import Sidebar from "./ui/Sidebar.svelte";
import { flush, mount } from "./test/svelte";
import type { Comment, Thread, Viewer } from "./threads";
import { SEEN_AFTER_MS } from "./view/sidebar-model";

// Local times, so the days fall where a viewer's clock puts them.
const at = (day: number, h: number, m = 0) => new Date(2026, 10, day, h, m).toISOString();
const NOW = new Date(2026, 10, 13, 12, 0);
const me: Viewer = { public_id: "p_me", display_name: "Alex", created_at: at(1, 9) };
const anchor = { kind: "element" as const, selector: "body > h2", quote: "Goals", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" };
const comment = (id: string, kind: "viewer" | "agent", when: string, body: string, who = kind === "agent" ? "claude" : "Mia"): Comment => ({
  id, thread_id: id.split(".")[0], author_kind: kind, author_name: who, author_public_id: kind === "viewer" ? (who === "Alex" ? "p_me" : `p_${who}`) : null,
  via_harness: kind === "agent" ? "claude" : null, body, created_at: when,
});
const version = (n: number, when: string, addresses: string[] = []): Version =>
  ({ artifact_id: "7q3k9mzx2b4t", n, label: null, created_at: when, files: {}, agent_harness: "claude", addresses });

// Which rows are open and which days unfolded outlive a sidebar (for the
// page's life): each test has threads, and days, of its own.
let made = 0;
const thread = (name: string, when: string, body: string, o: Partial<Thread> = {}): Thread => {
  const id = `${name}${made}`;
  return { id, artifact_id: "7q3k9mzx2b4t", version_n: 1, anchor, status: "open", sent_to_agent: false, has_clip: false, clip_url: null, created_at: when,
    resolved_at: null, resolved_by: null, feedback_state: null, comments: [comment(`${id}.1`, "viewer", when, body)], ...o };
};
const resolvedBy = (t: Thread, when: string): Thread => ({ ...t, status: "resolved", resolved_at: when, resolved_by: "viewer:p_me" });

// Today: v1, Mia's unsent comment (a), the viewer's comment (b) sent in a
// batch, and v2, which addressed b.
function today() {
  made++;
  const a = thread("a", at(13, 9, 10), "Shorter headline");
  const b = thread("b", at(13, 9, 20), "Starter should be $9", { sent_to_agent: true, addressed_in: [2],
    comments: [comment(`b${made}.1`, "viewer", at(13, 9, 20), "Starter should be $9", "Alex"), comment(`b${made}.2`, "agent", at(13, 9, 50), "Done")],
    sends: [{ batch_id: `k${made}`, size: 1, note: null, sent_by: "Alex", sent_at: at(13, 9, 30) }] });
  return { a, b, versions: [version(1, at(13, 9)), version(2, at(13, 10), [b.id])] };
}

function setup(more: Record<string, unknown> = {}) {
  const { a, b, versions } = today();
  const calls = { select: vi.fn(), change: vi.fn(), seen: vi.fn() };
  const props = { versions, shown: 2, agent: "claude", threads: [a, b], resolved: {}, now: NOW, selected: null as string | null, me,
    onSelect: calls.select, onSend: vi.fn(), onResolve: vi.fn(), onReply: vi.fn(), onSeen: calls.seen,
    view: { now: "timeline" as "timeline" | "threads", onChange: calls.change }, ...more };
  const view = mount(Sidebar, props);
  const root = view.root;
  const row = (t: Thread) => root.querySelector<HTMLButtonElement>(`button.tl-row[data-row="${t.id}"]`);
  const card = (t: Thread) => root.querySelector(`.thread-card[data-thread="${t.id}"]`);
  return { view, root, props, calls, row, card, a, b };
}
const loaded = (root: HTMLElement) => vi.waitFor(() => expect(root.querySelector('[role="tablist"]')).not.toBeNull());
const texts = (root: HTMLElement) => Array.from(root.querySelectorAll(".tl-line .tl-text"), e => e.textContent);

describe("Reply drafts across the views", () => {
  const reply = (root: HTMLElement, t: Thread) => root.querySelector<HTMLInputElement>(`.thread-card[data-thread="${t.id}"] textarea[aria-label="Reply"]`);
  const type = (input: HTMLInputElement, text: string) => flush(() => { input.value = text; input.dispatchEvent(new Event("input", { bubbles: true })); });
  const show = (s: ReturnType<typeof setup>, now: "timeline" | "threads", more: Record<string, unknown> = {}) => s.view.update({ ...s.props, ...more, view: { now, onChange: s.calls.change } });

  it("keeps a draft typed in the Timeline through a switch to the Threads view and back", async () => {
    const s = setup();
    await loaded(s.root);
    flush(() => s.row(s.a)!.click());
    type(reply(s.root, s.a)!, "half a thought");
    show(s, "threads");
    await vi.waitFor(() => expect(s.root.querySelector(".section-open")).not.toBeNull());
    expect(reply(s.root, s.a)!.value).toBe("half a thought");
    show(s, "timeline");
    await vi.waitFor(() => expect(s.root.querySelector(".timeline")).not.toBeNull());
    expect(s.row(s.a)!.getAttribute("aria-expanded")).toBe("true");
    expect(reply(s.root, s.a)!.value).toBe("half a thought");
    s.view.unmount();
  });

  it("keeps a draft typed in the Threads view for the thread's card in the Timeline", async () => {
    const s = setup({ view: { now: "threads", onChange: vi.fn() } });
    await loaded(s.root);
    type(reply(s.root, s.b)!, "Not quite");
    show(s, "timeline");
    await vi.waitFor(() => expect(s.root.querySelector(".timeline")).not.toBeNull());
    flush(() => s.row(s.b)!.click());
    expect(reply(s.root, s.b)!.value).toBe("Not quite");
    // Another thread's card has no draft.
    flush(() => s.row(s.a)!.click());
    expect(reply(s.root, s.a)!.value).toBe("");
    s.view.unmount();
  });

  it("drops a draft once it is posted", async () => {
    const onReply = vi.fn();
    const s = setup({ view: { now: "threads", onChange: vi.fn() }, onReply });
    await loaded(s.root);
    const input = reply(s.root, s.a)!;
    type(input, "Shorter still");
    flush(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })));
    expect(onReply).toHaveBeenCalledExactlyOnceWith(s.a, "Shorter still");
    show(s, "timeline", { onReply });
    await vi.waitFor(() => expect(s.root.querySelector(".timeline")).not.toBeNull());
    flush(() => s.row(s.a)!.click());
    expect(reply(s.root, s.a)!.value).toBe("");
    s.view.unmount();
  });

  it("keeps a draft whose post failed, with why beside the box, through a switch of view", async () => {
    const onReply = vi.fn(async () => { throw new TypeError("Failed to fetch"); });
    const s = setup({ view: { now: "threads", onChange: vi.fn() }, onReply });
    await loaded(s.root);
    const input = reply(s.root, s.a)!;
    type(input, "Shorter still");
    flush(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })));
    await vi.waitFor(() => { flush(); expect(s.card(s.a)!.querySelector(".reply ~ .act-hint")!.textContent).toBe("Could not post: Clax did not answer."); });
    expect(input.value).toBe("Shorter still");
    show(s, "timeline", { onReply });
    await vi.waitFor(() => expect(s.root.querySelector(".timeline")).not.toBeNull());
    flush(() => s.row(s.a)!.click());
    expect(reply(s.root, s.a)!.value).toBe("Shorter still");
    s.view.unmount();
  });

  it("drops a draft once its box is emptied", async () => {
    const s = setup({ view: { now: "threads", onChange: vi.fn() } });
    await loaded(s.root);
    const input = reply(s.root, s.a)!;
    type(input, "Shorter");
    type(input, "");
    show(s, "timeline");
    await vi.waitFor(() => expect(s.root.querySelector(".timeline")).not.toBeNull());
    flush(() => s.row(s.a)!.click());
    expect(reply(s.root, s.a)!.value).toBe("");
    s.view.unmount();
  });

  it("tells the live layers of real typing only: a card given back its draft announces nothing", async () => {
    const onText = vi.fn();
    const writers = createRawSnippet(() => ({ render: () => "<span></span>" }));
    const s = setup({ view: { now: "threads", onChange: vi.fn() }, live: { writers, onText } });
    await loaded(s.root);
    type(reply(s.root, s.a)!, "half a thought");
    expect(onText).toHaveBeenLastCalledWith(s.a.id, "half a thought");
    // Its card goes with the view: others stop seeing the draft, as when any card goes.
    show(s, "timeline", { live: { writers, onText } });
    await vi.waitFor(() => expect(s.root.querySelector(".timeline")).not.toBeNull());
    expect(onText).toHaveBeenLastCalledWith(s.a.id, "");
    onText.mockClear();
    flush(() => s.row(s.a)!.click());
    expect(reply(s.root, s.a)!.value).toBe("half a thought");
    expect(onText).not.toHaveBeenCalled();
    // Typing again is told, as before.
    type(reply(s.root, s.a)!, "half a thought, and more");
    expect(onText).toHaveBeenLastCalledWith(s.a.id, "half a thought, and more");
    s.view.unmount();
  });

  it("keeps a reply draft without a view (the extension's side panel) across remounts", () => {
    const first = setup({ view: undefined });
    type(reply(first.root, first.a)!, "half a thought");
    first.view.unmount();
    // The same thread in a new sidebar restores its persisted draft.
    const again = mount(Sidebar, { ...first.props, view: undefined });
    expect(reply(again.root, first.a)!.value).toBe("half a thought");
    again.unmount();
  });
});

describe("Sidebar views", () => {
  it("without a view, is the thread list alone, with no tabs", () => {
    const { view, root, a, b } = setup({ view: undefined });
    expect(root.querySelector('[role="tablist"]')).toBeNull();
    expect(root.querySelector(".timeline")).toBeNull();
    expect(Array.from(root.querySelectorAll("h2"), h => h.querySelector(".t")!.textContent)).toEqual(["Open", "Detached", "Resolved"]);
    expect(Array.from(root.querySelectorAll(".section-open .thread-card"), c => c.getAttribute("data-thread"))).toEqual([b.id, a.id]);
    view.unmount();
  });

  it("in the Threads view, leads the list with the tabs and shows today's sections", async () => {
    const { view, root, a, b } = setup({ view: { now: "threads", onChange: vi.fn() }, onSendUnsent: vi.fn() });
    await loaded(root);
    const tabs = Array.from(root.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    // The Threads tab's badge counts the threads that wait on a person.
    expect(tabs.map(t => [t.firstChild!.textContent, t.getAttribute("aria-selected")])).toEqual([["Timeline", "false"], ["Threads", "true"]]);
    expect(root.querySelector(".timeline")).toBeNull();
    expect(Array.from(root.querySelectorAll(".section-open .thread-card"), c => c.getAttribute("data-thread"))).toEqual([b.id, a.id]);
    // The tabs sit below what stays in both views, directly above the list.
    const panel = root.querySelector('[role="tabpanel"]')!;
    expect(panel.getAttribute("aria-labelledby")).toBe(tabs[1].id);
    expect(root.querySelector('[role="tablist"]')!.parentElement!.nextElementSibling).toBe(panel);
    expect(root.querySelector(".send-unsent")!.compareDocumentPosition(root.querySelector(".sb-tabs")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(panel.querySelector(".section-open")).not.toBeNull();
    view.unmount();
  });

  it("in the Timeline view, lists a line per event newest first, each thread under its newest line only", async () => {
    const { view, root, row, a, b } = setup();
    await loaded(root);
    expect(root.querySelector(".section-open")).toBeNull();
    expect(root.querySelector(".section-resolved")).toBeNull();
    expect(root.querySelector(".tl-day")!.textContent).toBe("Today");
    expect(texts(root)).toEqual(["v2 · published by @claude", "You sent a comment", "Mia commented, sent to no one", "v1 · published by @claude"]);
    const lines = Array.from(root.querySelectorAll(".tl-line"));
    // A line's rows follow its head, up to the next line or day.
    const rowsAfter = (l: Element) => { const out: (string | null)[] = []; for (let e = l.nextElementSibling; e?.classList.contains("tl-thread"); e = e.nextElementSibling) out.push(e.querySelector("button.tl-row")!.getAttribute("data-row")); return out; };
    expect(lines.map(rowsAfter)).toEqual([[b.id], [], [a.id], []]);
    expect(row(b)!.querySelector(".tl-q")!.textContent).toBe("Starter should be $9");
    expect(row(b)!.querySelector(".tl-st")!.textContent).toBe("✓ v2");
    expect(row(a)!.querySelector(".tl-st")!.textContent).toBe("not sent");
    expect(row(a)!.querySelector(".tl-st")!.classList.contains("act")).toBe(true);
    // A line whose rows wait on a person carries the mark; the band is drawn beside the list.
    expect(lines.map(l => l.classList.contains("wants"))).toEqual([false, false, true, false]);
    expect(root.querySelector(".timeline > svg.tl-band")!.getAttribute("aria-hidden")).toBe("true");
    expect(root.querySelector(".thread-card")).toBeNull();
    view.unmount();
  });

  it("says a detached row is detached before its text, leaving its number column empty like a row with no pin", async () => {
    const { view, root, row, props, a, b } = setup({ file: "index.html", holds: (f: string) => f === "index.html", threads: [] });
    const gone = { ...a, anchor: { ...anchor, file: "gone.html" } };
    view.update({ ...props, threads: [gone, b] });
    await loaded(root);
    expect(row(gone)!.querySelector(".tl-n")!.textContent).toBe("");
    expect(row(gone)!.querySelector(".tl-q > .tl-det")!.textContent).toBe("detached");
    expect(row(gone)!.querySelector(".tl-q")!.textContent).toBe("detached · Shorter headline");
    expect(row(gone)!.querySelector(".tl-st")!.textContent).toBe("not sent");
    expect(row(b)!.querySelector(".tl-det")).toBeNull();
    view.unmount();
  });

  it("draws a row as a control: a chevron, the number as a neutral chip, the state as a pill toned by whose move it is", async () => {
    const { view, root, row, a, b } = setup();
    await loaded(root);
    expect(row(a)!.querySelector("svg.tl-chev")!.getAttribute("aria-hidden")).toBe("true");
    expect(row(a)!.getAttribute("aria-expanded")).toBe("false");
    expect(row(a)!.querySelector(".tl-n > .tl-num")!.textContent).toMatch(/^\d+$/);
    expect(row(a)!.querySelector(".tl-st")!.className).toBe("tl-st act");
    // b's "✓ v2" keeps its place in the row; its link is laid over it (the next describe).
    expect(row(b)!.querySelector(".tl-st")!.className).toBe("tl-st quiet tl-st-held");
    expect(getComputedStyle(row(a)!.querySelector(".tl-n")!).fontSize).toBe("12px");
    flush(() => row(a)!.click());
    expect(row(a)!.getAttribute("aria-expanded")).toBe("true");
    expect(row(a)!.closest(".tl-thread")!.classList.contains("open")).toBe(true);
    view.unmount();
  });

  it("heads each day at the level of the thread list's sections, so the outline skips none", async () => {
    const { view, root, props } = setup();
    view.update({ ...props, versions: [version(1, at(12, 9)), ...props.versions.slice(1)] });
    await loaded(root);
    const days = Array.from(root.querySelectorAll(".tl-day"));
    expect(days.map(d => [d.tagName, d.textContent])).toEqual([["H2", "Today"], ["H2", "Yesterday · 1 version"]]);
    view.unmount();
  });

  it("opens a row into the thread's card, and folds it again", async () => {
    const { view, root, row, card, b } = setup();
    await loaded(root);
    expect(row(b)!.getAttribute("aria-expanded")).toBe("false");
    flush(() => row(b)!.click());
    expect(row(b)!.getAttribute("aria-expanded")).toBe("true");
    expect(card(b)!.textContent).toContain("Done");
    expect(row(b)!.closest(".tl-thread")!.contains(card(b))).toBe(true);
    flush(() => row(b)!.click());
    expect(card(b)).toBeNull();
    view.unmount();
  });

  it("keeps an open card, its draft and its focus when a new comment moves its thread to a newer line", async () => {
    const { view, root, row, card, props, a, b } = setup();
    await loaded(root);
    flush(() => row(a)!.click());
    const before = card(a)!;
    const input = before.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]')!;
    input.focus();
    flush(() => { input.value = "half a thought"; input.dispatchEvent(new Event("input", { bubbles: true })); });
    // Someone else replies: the thread's newest line is now a newer one.
    const later = { ...a, comments: [...a.comments, comment(`${a.id}.2`, "viewer", at(13, 11), "Agreed")] };
    const scrolled: Element[] = [];
    const own = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this); };
    try {
      view.update({ ...props, threads: [later, b] });
    } finally {
      Element.prototype.scrollIntoView = own;
    }
    expect(texts(root)[0]).toBe("Mia replied");
    // It moved to another line: the list does not follow it.
    expect(scrolled).toEqual([]);
    expect(card(a)).toBe(before);
    expect(card(a)!.querySelector('textarea[aria-label="Reply"]')).toBe(input);
    expect(input.value).toBe("half a thought");
    expect(document.activeElement).toBe(input);
    view.unmount();
  });

  it("gives focus back to a row's own button when its thread moves to a newer line", async () => {
    const { view, root, row, props, a, b } = setup();
    await loaded(root);
    const button = row(a)!;
    // The browser takes focus from a moved element; the move here does too.
    const move = Node.prototype.insertBefore;
    Node.prototype.insertBefore = function <T extends Node>(this: Node, n: T, ref: Node | null): T {
      if (n instanceof Element && n.contains(document.activeElement)) (document.activeElement as HTMLElement).blur();
      return move.call(this, n, ref) as T;
    };
    try {
      button.focus();
      const later = { ...a, comments: [...a.comments, comment(`${a.id}.2`, "viewer", at(13, 11), "Agreed")] };
      view.update({ ...props, threads: [later, b] });
    } finally {
      Node.prototype.insertBefore = move;
    }
    expect(texts(root)[0]).toBe("Mia replied");
    expect(row(a)).toBe(button);
    expect(document.activeElement).toBe(button);
    view.unmount();
  });

  it("never scrolls a moved open row into view", async () => {
    const scrolled: Element[] = [];
    const own = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this); };
    try {
      const { view, root, row, props, a, b } = setup();
      await loaded(root);
      flush(() => row(a)!.click());
      flush(() => row(b)!.click());
      // Both are open, read with the mouse. Nothing holds focus.
      (document.activeElement as HTMLElement | null)?.blur();
      scrolled.length = 0;
      const a2 = { ...a, comments: [...a.comments, comment(`${a.id}.2`, "viewer", at(13, 11), "Agreed")] };
      view.update({ ...props, threads: [a2, b] });
      expect(texts(root)[0]).toBe("Mia replied");
      expect(scrolled).toEqual([]);
      scrolled.length = 0;
      view.update({ ...props, threads: [a2, { ...b, comments: [...b.comments, comment(`${b.id}.3`, "viewer", at(13, 11, 30), "Thanks", "Alex")] }] });
      expect(texts(root)[0]).toBe("You replied");
      expect(scrolled).toEqual([]);
      view.unmount();
    } finally {
      Element.prototype.scrollIntoView = own;
    }
  });

  it("keeps the card open, with its reply box, when the viewer's own reply on an addressed row writes a newer line", async () => {
    const onReply = vi.fn();
    const { view, root, row, card, props, a, b } = setup({ onReply });
    await loaded(root);
    flush(() => row(b)!.click());
    const before = card(b)!;
    const input = before.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]')!;
    input.focus();
    flush(() => { input.value = "Not quite"; input.dispatchEvent(new Event("input", { bubbles: true })); });
    flush(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })));
    expect(onReply).toHaveBeenCalledWith(b, "Not quite");
    const replied = { ...b, comments: [...b.comments, comment(`${b.id}.3`, "viewer", at(13, 11), "Not quite", "Alex")] };
    view.update({ ...props, onReply, threads: [a, replied] });
    expect(texts(root)[0]).toBe("You replied");
    expect(row(b)!.getAttribute("aria-expanded")).toBe("true");
    expect(card(b)).toBe(before);
    expect(card(b)!.querySelector('textarea[aria-label="Reply"]')).toBe(input);
    expect(document.activeElement).toBe(input);
    view.unmount();
  });

  it("opens the selected thread's row", async () => {
    const { view, root, row, card, props, a } = setup();
    await loaded(root);
    view.update({ ...props, selected: a.id });
    await vi.waitFor(() => expect(row(a)!.getAttribute("aria-expanded")).toBe("true"));
    expect(card(a)).not.toBeNull();
    view.unmount();
  });

  it("closes the row a selection opened when the selection moves on", async () => {
    const { view, root, row, props, a, b } = setup();
    await loaded(root);
    view.update({ ...props, selected: a.id });
    expect(row(a)!.getAttribute("aria-expanded")).toBe("true");
    view.update({ ...props, selected: b.id });
    expect(row(b)!.getAttribute("aria-expanded")).toBe("true");
    expect(row(a)!.getAttribute("aria-expanded")).toBe("false");
    view.unmount();
  });

  it("still closes a row the selection opened when it is selected again after a clear, then the selection moves on", async () => {
    const { view, root, row, props, a, b } = setup();
    await loaded(root);
    view.update({ ...props, selected: a.id });
    view.update({ ...props, selected: null });
    view.update({ ...props, selected: a.id });
    expect(row(a)!.getAttribute("aria-expanded")).toBe("true");
    view.update({ ...props, selected: b.id });
    expect(row(a)!.getAttribute("aria-expanded")).toBe("false");
    view.unmount();
  });

  it("keeps a row the viewer opened or toggled by hand when the selection moves on", async () => {
    const { view, root, row, props, a, b } = setup();
    await loaded(root);
    flush(() => row(a)!.click());
    view.update({ ...props, selected: a.id });
    view.update({ ...props, selected: b.id });
    expect(row(a)!.getAttribute("aria-expanded")).toBe("true");
    // Opened by the selection, then closed and opened again by hand.
    view.update({ ...props, selected: null });
    flush(() => row(b)!.click());
    view.update({ ...props, selected: b.id });
    flush(() => row(b)!.click());
    flush(() => row(b)!.click());
    view.update({ ...props, selected: a.id });
    expect(row(b)!.getAttribute("aria-expanded")).toBe("true");
    view.unmount();
  });

  it("keeps a row the selection opened while its card holds focus or a reply draft", async () => {
    const c = thread("c", at(13, 11), "Say how many seats");
    const { view, root, row, card, props, a, b } = setup();
    const all = { ...props, threads: [a, b, c] };
    view.update(all);
    await loaded(root);
    view.update({ ...all, selected: a.id });
    card(a)!.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]')!.focus();
    view.update({ ...all, selected: b.id });
    expect(row(a)!.getAttribute("aria-expanded")).toBe("true");
    const input = card(b)!.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]')!;
    flush(() => { input.value = "half a thought"; input.dispatchEvent(new Event("input", { bubbles: true })); });
    view.update({ ...all, selected: c.id });
    expect(row(b)!.getAttribute("aria-expanded")).toBe("true");
    view.unmount();
  });

  it("opens another page's thread unfolded under its row, and folding the card closes the row", async () => {
    const { view, root, row, card, a, b } = setup({ file: "about.html" });
    await loaded(root);
    flush(() => row(a)!.click());
    const head = card(a)!.querySelector<HTMLButtonElement>(".card-head")!;
    expect(head.getAttribute("aria-expanded")).toBe("true");
    expect(card(a)!.querySelector('textarea[aria-label="Reply"]')).not.toBeNull();
    flush(() => head.click());
    expect(card(a)).toBeNull();
    expect(row(a)!.getAttribute("aria-expanded")).toBe("false");
    expect(row(b)).not.toBeNull();
    view.unmount();
  });

  it("folds an earlier day to its summary and its pending rows, and unfolds it on click", async () => {
    const c = thread("c", at(12, 9, 10), "Mention cancelling");
    const d = resolvedBy(thread("d", at(12, 9, 20), "Old typo"), at(12, 9, 40));
    const { view, root, row } = setup({ threads: [c, d], versions: [version(1, at(12, 9)), version(2, at(13, 10))] });
    await loaded(root);
    const fold = root.querySelector<HTMLButtonElement>("button.tl-fold")!;
    expect(fold.textContent).toBe("Yesterday · 1 version · 2 comments · 1 resolved");
    expect(fold.getAttribute("aria-expanded")).toBe("false");
    expect(texts(root)).toEqual(["v2 · published by @claude"]);
    expect(row(c)).not.toBeNull();
    expect(row(d)).toBeNull();
    flush(() => fold.click());
    expect(texts(root)).toEqual(["v2 · published by @claude", "You resolved a comment", "Mia made 2 comments, 1 not sent", "v1 · published by @claude"]);
    expect(row(d)).not.toBeNull();
    // Its heading folds it again.
    flush(() => root.querySelector<HTMLButtonElement>('button.tl-fold[aria-expanded="true"]')!.click());
    expect(row(d)).toBeNull();
    view.unmount();
  });

  it("moves focus to a folded day's summary when closing a card takes away the row that held it", async () => {
    const c = thread("c", at(12, 9, 10), "Mention cancelling");
    const { view, root, row, card, props } = setup({ threads: [c], versions: [version(1, at(12, 9)), version(2, at(13, 10))] });
    await loaded(root);
    const fold = root.querySelector<HTMLButtonElement>('button.tl-fold[aria-expanded="false"]')!;
    flush(() => row(c)!.click());
    expect(card(c)).not.toBeNull();
    // Resolved (here, at a time of that day): no longer pending, the row
    // stays in the folded day while it is open.
    view.update({ ...props, threads: [resolvedBy(c, at(12, 9, 30))] });
    expect(root.querySelector('button.tl-fold[aria-expanded="false"]')).toBe(fold);
    expect(row(c)).not.toBeNull();
    row(c)!.focus();
    flush(() => row(c)!.click());
    expect(row(c)).toBeNull();
    expect(document.activeElement).toBe(fold);
    view.unmount();
  });

  it("keeps an open row in a folded day: a thread reopened whose newest line is now an earlier day's version", async () => {
    const c = thread("c", at(12, 9, 10), "Mention cancelling", { sent_to_agent: true, addressed_in: [2], status: "resolved", resolved_at: at(13, 9), resolved_by: "viewer:p_me" });
    const versions = [version(1, at(12, 9)), version(2, at(12, 10), [c.id]), version(3, at(13, 10))];
    const { view, root, row, card, props } = setup({ threads: [c], versions });
    await loaded(root);
    flush(() => row(c)!.click());
    expect(card(c)).not.toBeNull();
    view.update({ ...props, threads: [{ ...c, status: "open", resolved_at: null, resolved_by: null }] });
    expect(root.querySelector("button.tl-fold")!.getAttribute("aria-expanded")).toBe("false");
    expect(row(c)!.getAttribute("aria-expanded")).toBe("true");
    expect(row(c)!.querySelector(".tl-st")!.textContent).toBe("✓ v2");
    expect(card(c)).not.toBeNull();
    view.unmount();
  });

  it("keeps an open row when a new day's first event folds the day it is in", async () => {
    const d = thread("d", at(12, 9, 10), "Mention cancelling", { sent_to_agent: true, addressed_in: [2] });
    const versions = [version(1, at(12, 9)), version(2, at(12, 10), [d.id])];
    const { view, root, row, card, props } = setup({ threads: [d], versions });
    await loaded(root);
    expect(root.querySelector("button.tl-fold")).toBeNull();
    flush(() => row(d)!.click());
    view.update({ ...props, threads: [d, thread("e", at(13, 11), "New today")] });
    expect(root.querySelector("button.tl-fold")!.getAttribute("aria-expanded")).toBe("false");
    expect(row(d)!.getAttribute("aria-expanded")).toBe("true");
    expect(card(d)).not.toBeNull();
    view.unmount();
  });

  it("unfolds the day of a thread that is selected", async () => {
    const e = resolvedBy(thread("e", at(11, 9, 20), "Old typo"), at(11, 9, 40));
    const { view, root, row, props } = setup({ threads: [e], versions: [version(1, at(11, 9)), version(2, at(13, 10))] });
    await loaded(root);
    expect(row(e)).toBeNull();
    view.update({ ...props, selected: e.id });
    await vi.waitFor(() => expect(row(e)?.getAttribute("aria-expanded")).toBe("true"));
    view.unmount();
  });

  it("marks a collapsed row's thread looked once it has been half visible for SEEN_AFTER_MS", async () => {
    const seen = new Map<Element, (e: { intersectionRatio: number }[]) => void>();
    vi.stubGlobal("IntersectionObserver", class { constructor(private cb: (e: { intersectionRatio: number }[]) => void) {} observe(el: Element) { seen.set(el, this.cb); } disconnect() {} });
    try {
      const { view, root, row, calls, a } = setup();
      await loaded(root);
      vi.useFakeTimers();
      seen.get(row(a)!)!([{ intersectionRatio: 1 }]);
      vi.advanceTimersByTime(SEEN_AFTER_MS - 1);
      expect(calls.seen).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(calls.seen).toHaveBeenCalledWith(a);
      view.unmount();
    } finally {
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("keeps a collapsed row's half-visible timer when its thread is updated, and reports the thread as it is then", async () => {
    const seen = new Map<Element, (e: { intersectionRatio: number }[]) => void>();
    vi.stubGlobal("IntersectionObserver", class { constructor(private cb: (e: { intersectionRatio: number }[]) => void) {} observe(el: Element) { seen.set(el, this.cb); } disconnect() {} });
    try {
      const { view, root, row, calls, props, a, b } = setup();
      await loaded(root);
      vi.useFakeTimers();
      seen.get(row(a)!)!([{ intersectionRatio: 1 }]);
      vi.advanceTimersByTime(SEEN_AFTER_MS - 1);
      // The same thread as a new object, as each refetch gives it; its lines are unchanged.
      const later = { ...a, comments: [...a.comments] };
      view.update({ ...props, threads: [later, b] });
      vi.advanceTimersByTime(1);
      expect(calls.seen).toHaveBeenCalledTimes(1);
      expect(calls.seen).toHaveBeenCalledWith(later);
      view.unmount();
    } finally {
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("read-only, opens a card with no reply box", async () => {
    const { view, root, row, card, a } = setup({ readOnly: true });
    await loaded(root);
    flush(() => row(a)!.click());
    expect(card(a)).not.toBeNull();
    expect(root.querySelector('textarea[aria-label="Reply"]')).toBeNull();
    view.unmount();
  });

  it("with comments off, says above the timeline why its cards have no reply box", async () => {
    const { view, root, row, a } = setup({ noReply: "Comments are off here." });
    await loaded(root);
    const note = root.querySelector('[role="tabpanel"] > .no-reply');
    expect(note?.textContent).toBe("Comments are off here.");
    expect(note!.nextElementSibling!.classList.contains("timeline")).toBe(true);
    flush(() => row(a)!.click());
    expect(root.querySelector('textarea[aria-label="Reply"]')).toBeNull();
    view.unmount();
  });

  it("with comments off and every thread resolved, still says above the timeline why its cards have no reply box", async () => {
    const { a, b } = today();
    const { view, root } = setup({ noReply: "Comments are off here.", threads: [resolvedBy(a, at(13, 11)), resolvedBy(b, at(13, 11, 5))] });
    await loaded(root);
    expect(root.querySelector('[role="tabpanel"] > .no-reply')?.textContent).toBe("Comments are off here.");
    view.unmount();
  });

  it("ticks with Shift over the open cards in the timeline's order, newest line first", async () => {
    const onToggle = vi.fn();
    const c = thread("c", at(13, 11), "Say how many seats");
    const { view, root, row, props, a, b } = setup({ selection: { ids: [], anchor: null }, onToggle });
    view.update({ ...props, threads: [a, b, c] });
    await loaded(root);
    for (const t of [a, c]) flush(() => row(t)!.click());
    const box = (t: Thread) => root.querySelector<HTMLInputElement>(`.thread-card[data-thread="${t.id}"] .thread-check`)!;
    flush(() => box(a).dispatchEvent(new MouseEvent("click", { bubbles: true, shiftKey: true })));
    expect(onToggle).toHaveBeenLastCalledWith(a, true, [c.id, a.id]);
    flush(() => row(b)!.click());
    flush(() => box(c).click());
    expect(onToggle).toHaveBeenLastCalledWith(c, false, [c.id, b.id, a.id]);
    view.unmount();
  });

  it("switches views from the tabs, by click and by arrow key", async () => {
    const { view, root, calls } = setup();
    await loaded(root);
    const tab = (name: string) => Array.from(root.querySelectorAll<HTMLButtonElement>('[role="tab"]')).find(t => t.firstChild!.textContent === name)!;
    expect(tab("Timeline").getAttribute("aria-selected")).toBe("true");
    expect([tab("Timeline").tabIndex, tab("Threads").tabIndex]).toEqual([0, -1]);
    flush(() => tab("Threads").click());
    expect(calls.change).toHaveBeenLastCalledWith("threads");
    tab("Timeline").focus();
    flush(() => tab("Timeline").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true })));
    expect(calls.change).toHaveBeenLastCalledWith("threads");
    expect(document.activeElement).toBe(tab("Threads"));
    view.unmount();
  });

  it("ends the tab row with the Pins switch where it is given: pressed while the pins show, saying how many it hides while off", async () => {
    const plain = setup();
    await loaded(plain.root);
    expect(plain.root.querySelector(".sb-pins")).toBeNull();
    plain.view.unmount();
    const toggle = vi.fn();
    const s = setup({ view: { now: "timeline", onChange: vi.fn(), pins: { on: true, count: 3, toggle } } });
    await loaded(s.root);
    const sw = () => s.root.querySelector<HTMLButtonElement>(".sb-tabs > button.sb-pins")!;
    expect(sw().getAttribute("aria-pressed")).toBe("true");
    expect(sw().textContent).toBe("Pins");
    expect(sw().title).toBe("Hide comment pins on the page");
    flush(() => sw().click());
    expect(toggle).toHaveBeenCalledTimes(1);
    s.view.update({ ...s.props, view: { now: "timeline" as const, onChange: vi.fn(), pins: { on: false, count: 3, toggle } } } as typeof s.props);
    flush();
    expect(sw().getAttribute("aria-pressed")).toBe("false");
    expect(sw().textContent).toBe("Pins off · 3");
    expect(sw().title).toBe("Show comment pins on the page");
    s.view.unmount();
  });

  it("badges the Threads tab with how many threads wait on a person, and says so in its name", async () => {
    const c = thread("c", at(13, 11), "Say how many seats");
    const tab = (root: HTMLElement) => root.querySelector<HTMLButtonElement>("#sb-tab-threads")!;
    const first = setup();
    first.view.update({ ...first.props, threads: [first.a, first.b, c] });
    await loaded(first.root);
    expect(tab(first.root).querySelector(".sb-badge")!.textContent).toBe("2");
    expect(tab(first.root).getAttribute("aria-label")).toBe("Threads, 2 need you");
    expect(tab(first.root).title).toBe("2 need you");
    expect(first.root.querySelector(".tl-needs")).toBeNull();
    first.view.unmount();
    const one = setup();
    one.view.update({ ...one.props, threads: [one.a] });
    await loaded(one.root);
    expect(tab(one.root).getAttribute("aria-label")).toBe("Threads, 1 needs you");
    one.view.unmount();
    const none = setup();
    none.view.update({ ...none.props, threads: [none.b] });
    await loaded(none.root);
    expect(tab(none.root).querySelector(".sb-badge")).toBeNull();
    expect(tab(none.root).hasAttribute("aria-label")).toBe(false);
    none.view.unmount();
  });

  it("with no threads, follows the v1 line with the Open section's hint", async () => {
    const { view, root } = setup({ threads: [], versions: [version(1, at(13, 9))] });
    await loaded(root);
    expect(texts(root)).toEqual(["v1 · published by @claude"]);
    expect(root.querySelector(".timeline .empty-open")!.textContent).toMatch(/^Nothing open\. Press C/);
    view.unmount();
  });
});

describe("A thread's ✓ vN pill", () => {
  it("shows version N's line in the timeline, marked, while it is listed; plain once it is not", async () => {
    const { view, root, props, row, b } = setup();
    await loaded(root);
    const link = root.querySelector<HTMLButtonElement>(`.tl-thread:has(button.tl-row[data-row="${b.id}"]) button.tl-vlink`)!;
    expect(link.textContent).toBe("✓ v2");
    expect(link.title).toBe("Show v2 in the timeline");
    // The row's own pill keeps its place, out of sight, and the row is still one control.
    expect(row(b)!.querySelector(".tl-st")!.classList.contains("tl-st-held")).toBe(true);
    expect(link.closest("button.tl-row")).toBeNull();
    const line = () => root.querySelector<HTMLElement>('.tl-line[data-key="line:version:2"]')!;
    expect(line().classList.contains("marked")).toBe(false);
    flush(() => link.click());
    expect(line().classList.contains("marked")).toBe(true);
    // v2 no longer listed: the pill is words again.
    flush(() => view.update({ ...props, versions: props.versions.slice(0, 1) }));
    expect(root.querySelector("button.tl-vlink")).toBeNull();
    view.unmount();
  });
});

describe("The timeline's band", () => {
  // Each band row's heading laid out 40 px below the one before, from 60 px
  // (centre 70); the list itself at the top.
  const laidOut = () => {
    const own = Element.prototype.getBoundingClientRect;
    Element.prototype.getBoundingClientRect = function (this: Element) {
      const all = [...document.querySelectorAll("[data-band]")];
      const i = all.indexOf(this);
      return { top: i < 0 ? 0 : 60 + 40 * i, height: i < 0 ? 0 : 20, left: 0, right: 0, bottom: 0, width: 0, x: 0, y: 0, toJSON() {} } as DOMRect;
    };
    return () => { Element.prototype.getBoundingClientRect = own; };
  };
  const d = (root: HTMLElement, cls: string) => root.querySelector(`.timeline > svg.tl-band path.${cls}`)!.getAttribute("d");

  it("draws a folded day as one row, at the counts after its newest line", async () => {
    const restore = laidOut();
    try {
      // Yesterday: v1, Mia's comment c (still unsent), d made and resolved.
      // Today: e (unsent) and v2, so the newest line counts 2 and the folded day 1.
      const c = thread("c", at(12, 9, 10), "Mention cancelling");
      const old = resolvedBy(thread("d", at(12, 9, 20), "Old typo"), at(12, 9, 40));
      const e = thread("e", at(13, 9, 30), "New today", { comments: [comment(`e${made}.1`, "viewer", at(13, 9, 30), "New today", "Alex")] });
      const { view, root } = setup({ threads: [c, old, e], versions: [version(1, at(12, 9)), version(2, at(13, 10))] });
      await loaded(root);
      const { band } = await import("./view/band-model");
      expect(root.querySelector("button.tl-fold")!.textContent).toBe("Yesterday · 1 version · 2 comments · 1 resolved");
      // v2 (2 pending, 2 waiting), e's line (2, 2), the folded day (1, 1); above them the counts now.
      const want = band([{ y: 35, pending: 2, waiting: 2 }, { y: 70, pending: 2, waiting: 2, v: 2 }, { y: 110, pending: 2, waiting: 2 }, { y: 150, pending: 1, waiting: 1 }],
        { top: 0, x0: 30, dir: 1, unit: 4.5 });
      expect(d(root, "tl-band-w")).toBe(want.waiting);
      expect(d(root, "tl-band-a")).toBe(want.agent);
      // Had it drawn the day's oldest line (v1, nothing pending), its row would be empty.
      expect(want.waiting).not.toBe(band([{ y: 35, pending: 2, waiting: 2 }, { y: 70, pending: 2, waiting: 2, v: 2 }, { y: 110, pending: 2, waiting: 2 }, { y: 150, pending: 0, waiting: 0 }],
        { top: 0, x0: 30, dir: 1, unit: 4.5 }).waiting);
      view.unmount();
    } finally {
      restore();
    }
  });

  it("docked left, draws the band from the list's left edge, with no labels, and the list's padding on that side", async () => {
    const restore = laidOut();
    try {
      const { view, root } = setup({ view: { now: "timeline", onChange: vi.fn(), side: "left" } });
      await loaded(root);
      const list = root.querySelector(".timeline")!;
      expect([list.classList.contains("left"), list.classList.contains("right")]).toEqual([true, false]);
      const { band, strokes } = await import("./view/band-model");
      // The counts now (1 pending, waiting), v2 (1, 1), b's sent line (2, 1), a's line (1, 1), v1 (0, 0).
      const want = band([{ y: 35, pending: 1, waiting: 1 }, { y: 70, pending: 1, waiting: 1, v: 2 }, { y: 110, pending: 2, waiting: 1 }, { y: 150, pending: 1, waiting: 1 }, { y: 190, pending: 0, waiting: 0, v: 1 }],
        { top: 0, x0: 0, dir: -1, unit: 4.5 });
      expect(d(root, "tl-band-a")).toBe(want.agent);
      expect(d(root, "tl-band-w")).toBe(want.waiting);
      expect(d(root, "tl-tick")).toBe(strokes(want).ticks);
      expect(d(root, "tl-spine")).toMatch(/^M0,0 V/);
      // The expanded form's band carries no labels.
      expect(root.querySelector(".timeline > svg.tl-band text")).toBeNull();
      expect(root.querySelectorAll(".timeline > svg.tl-band > *")).toHaveLength(4);
      view.unmount();
    } finally {
      restore();
    }
  });
});

describe("sidebarView", () => {
  const fresh = async () => { vi.resetModules(); return (await import("./ui/sidebar-view.svelte")).sidebarView; };

  it("starts on the timeline, and remembers a choice", async () => {
    localStorage.removeItem("clax.sidebar");
    const v = await fresh();
    expect(v.now).toBe("timeline");
    v.set("threads");
    expect(v.now).toBe("threads");
    expect(JSON.parse(localStorage.getItem("clax.sidebar")!)).toEqual({ view: "threads" });
    expect((await fresh()).now).toBe("threads");
    localStorage.setItem("clax.sidebar", '{"view":"nonsense"}');
    expect((await fresh()).now).toBe("timeline");
  });

  it("keeps the default when storage throws", async () => {
    vi.stubGlobal("localStorage", { getItem: () => { throw new Error("denied"); }, setItem: () => { throw new Error("denied"); } });
    try {
      const v = await fresh();
      expect(v.now).toBe("timeline");
      v.set("threads");
      expect(v.now).toBe("threads");
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
