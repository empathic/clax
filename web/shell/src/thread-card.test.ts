import { describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../bridge/test/trusted";
import ThreadCard from "./ui/ThreadCard.svelte";
import Toast from "./ui/Toast.svelte";
import { dismissToast, showToast, toast } from "./ui/toasts.svelte";
import { flush, mount } from "./test/svelte";
import { waitFor } from "./test/wait-for";
import type { Thread } from "./threads";
import type { Mentionable } from "./view/mention-model";
import type { AgentView } from "./view/working-model";

const created = "2026-09-29T10:00:00.000Z";
const anchor = { kind: "element" as const, selector: "a", quote: "Start free", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" };
const comment = (id: string, kind: "viewer" | "agent", name: string, body: string) => ({ id, thread_id: "t", author_kind: kind, author_name: name, via_harness: kind === "agent" ? "claude" : null, body, created_at: created });
const thread = (o: Partial<Thread> = {}): Thread => ({ id: "t", artifact_id: "a", version_n: 1, anchor, status: "open", sent_to_agent: false, has_clip: false, clip_url: null, created_at: created, resolved_at: null, resolved_by: null, feedback_state: null, comments: [comment("c1", "viewer", "Alex", "The button colour feels off.")], ...o });
const agents: AgentView[] = [{ handle: "s_c", harness: "claude", live: true, name: "claude" }, { handle: "s_w", harness: "codex", live: true, name: "web" }];
const who: Mentionable[] = [
  { kind: "any", name: "agent", detail: "Any agent" },
  { kind: "agent", name: "claude", handle: "s_c", detail: "Your agent", live: true },
  { kind: "agent", name: "web", handle: "s_w", detail: "Your agent", live: true },
  { kind: "person", name: "Mia", publicId: "u_m", detail: "" },
];
const props = (t: Thread, o: Record<string, unknown> = {}) => ({
  t, n: 4, now: new Date(created), selected: null, file: "index.html", history: [], outdated: false, agent: "claude", when: "14 min ago", who,
  dests: { agents, target: "s_c" }, onSelect: vi.fn(), onSend: vi.fn(), onResolve: vi.fn(), onReply: vi.fn(), ...o,
});
const click = (el: Element) => flush(() => { dispatchTrusted(el, new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 })); });
const type = (box: HTMLTextAreaElement, text: string) => flush(() => { box.value = text; box.setSelectionRange(text.length, text.length); box.dispatchEvent(new Event("input", { bubbles: true })); });
const primary = (root: Element) => root.querySelector<HTMLButtonElement>(".split .go")!;
const routeText = (root: Element) => root.querySelector(".route")!.textContent!.trim();

describe("ThreadCard's composer", () => {
  it("names what its one button does, and who hears of it, as the box is typed in", () => {
    const p = props(thread());
    const m = mount(ThreadCard, p);
    const box = m.root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]')!;
    expect(primary(m.root).textContent).toBe("Send to @claude");
    expect(routeText(m.root)).toBe("@ sends it to someone");
    type(box, "Looks off");
    expect(primary(m.root).textContent).toBe("Reply");
    expect(routeText(m.root)).toBe("No one notified · @ sends it");
    type(box, "Looks off @web and @Mia");
    expect(primary(m.root).textContent).toBe("Reply & send to @web");
    expect(routeText(m.root)).toBe("To @web, Mia");
    // The reply's @ routes it: the card posts it and sends nothing more.
    click(primary(m.root));
    expect(p.onReply).toHaveBeenCalledWith(p.t, "Looks off @web and @Mia");
    expect(p.onSend).not.toHaveBeenCalled();
    m.unmount();
  });

  it("sends an unsent thread with an empty box to the caller's target, and the menu's choice for this card", async () => {
    const p = props(thread());
    const m = mount(ThreadCard, p);
    click(primary(m.root));
    expect(p.onSend).toHaveBeenCalledWith(p.t, undefined);
    click(m.root.querySelector('[aria-label="Choose who it goes to"]')!);
    await waitFor(() => m.root.querySelector(".dest-menu"), "the menu");
    const items = Array.from(m.root.querySelectorAll<HTMLButtonElement>('.dest-menu [role="menuitemradio"]')).map(b => b.querySelector(".send-name")!.textContent);
    expect(items).toEqual(["@agent", "@claude", "@web", "No one"]);
    click(Array.from(m.root.querySelectorAll('.dest-menu [role="menuitemradio"]'))[0]);
    expect(primary(m.root).textContent).toBe("Send to @agent");
    click(primary(m.root));
    expect(p.onSend).toHaveBeenLastCalledWith(p.t, null);
    m.unmount();
  });

  it("on a thread an agent holds, says every reply reaches it", () => {
    const t = thread({ sent_to_agent: true, owner: { handle: "s_c", name: "claude", person: null, live: true }, feedback_state: { thread_id: "t", state: "sent", tier: null, since: created, resends: 0, exhausted: false } });
    const m = mount(ThreadCard, props(t));
    expect(routeText(m.root)).toBe("To @claude");
    expect(primary(m.root).textContent).toBe("Reply");
    expect(m.root.querySelector(".st.waiting")!.textContent).toBe("Sent to @claude, waiting for it to pick this up · 0 s");
    expect(m.root.querySelector(".owner-chip")!.textContent).toContain("@claude");
    m.unmount();
  });
});

describe("ThreadCard's resolve", () => {
  it("sits in the head as Resolve thread, and shows a toast whose Undo puts the thread back", () => {
    const onUndo = vi.fn();
    const t = thread();
    const p = props(t, { onUndo });
    const m = mount(ThreadCard, p);
    const host = mount(Toast, {});
    const res = m.root.querySelector<HTMLButtonElement>("header .res")!;
    expect(res.textContent).toBe("✓ Resolve thread");
    expect(m.root.querySelector(".cbar")!.textContent).not.toContain("Resolve");
    click(res);
    expect(p.onResolve).toHaveBeenCalledWith(t);
    expect(host.root.querySelector(".toast-text")!.textContent).toBe("✓ Thread 4 resolved");
    click(host.root.querySelector(".toast-act")!);
    expect(onUndo).toHaveBeenCalledWith(t);
    expect(toast.current).toBeNull();
    m.update(props({ ...t, status: "resolved" }, { onUndo }));
    expect(m.root.querySelector("header .res")!.textContent).toBe("Reopen");
    host.unmount();
    m.unmount();
  });

  it("leaves after its time on the clock it is given, and a new toast replaces the last", () => {
    let fire = () => {};
    const timer = vi.fn((_ms: number, fn: () => void) => { fire = fn; return () => {}; });
    showToast({ text: "one" }, { timer, host: false });
    expect(timer).toHaveBeenCalledWith(7000, expect.any(Function), "toast");
    showToast({ text: "two", ms: 100 }, { timer, host: false });
    expect(toast.current?.text).toBe("two");
    flush(fire);
    expect(toast.current).toBeNull();
    dismissToast();
  });
});

describe("ThreadCard's long threads", () => {
  it("folds older replies to a count, keeping the first comment and the last two, and keeps them open once opened", () => {
    const t = thread({ comments: [1, 2, 3, 4, 5, 6].map(i => comment(`c${i}`, i % 2 ? "viewer" : "agent", "x", `body ${i}`)) });
    const p = props(t);
    const m = mount(ThreadCard, p);
    const bodies = () => Array.from(m.root.querySelectorAll(".msg .body")).map(b => b.textContent);
    expect(bodies()).toEqual(["body 1", "body 5", "body 6"]);
    const fold = m.root.querySelector<HTMLButtonElement>(".earlier")!;
    expect(fold.textContent).toBe("⋯3 earlier replies");
    click(fold);
    expect(bodies()).toHaveLength(6);
    m.unmount();
    const again = mount(ThreadCard, p);
    expect(again.root.querySelectorAll(".msg .body")).toHaveLength(6);
    again.unmount();
  });
});

describe("ThreadCard's mentions", () => {
  it("draws a posted comment's mentions: an agent as a button that opens it, @agent and a person marked", async () => {
    const onagent = vi.fn();
    const t = thread({ comments: [comment("c1", "viewer", "Alex", "@claude and @agent, ask Mia: @Mia")] });
    const m = mount(ThreadCard, props(t, { onagent }));
    const body = await waitFor(() => m.root.querySelector(".md.body button.agent-name") && m.root.querySelector(".md.body"), "the comment's mentions");
    const name = body.querySelector<HTMLButtonElement>("button.agent-name.mention")!;
    expect(name.textContent).toBe("@claude");
    expect(body.querySelector(".mention.ag:not(button)")!.textContent).toBe("@agent");
    expect(body.querySelector(".mention:not(.ag)")!.textContent).toBe("@Mia");
    name.click();
    expect(onagent).toHaveBeenCalledWith("claude", name);
    m.unmount();
  });

  it("leaves a mention inside a link's text as text: no button inside a link", async () => {
    const t = thread({ comments: [comment("c1", "viewer", "Alex", "See [@claude's notes](https://example.com/notes) and @claude")] });
    const m = mount(ThreadCard, props(t));
    const body = await waitFor(() => m.root.querySelector(".md.body a") && m.root.querySelector(".md.body"), "the comment's link");
    expect(body.querySelector("a")!.textContent).toBe("@claude's notes");
    expect(body.querySelector("a button, a .mention")).toBeNull();
    expect(body.querySelectorAll("button.agent-name.mention")).toHaveLength(1);
    m.unmount();
  });

  it("writes the owner agent and an agent's reply as handles that open the agent", () => {
    const onagent = vi.fn();
    const reply = { ...comment("c2", "agent", "claude", "Done."), agent: { name: "claude", person: null, person_name: "" } };
    const t = thread({ sent_to_agent: true, owner: { name: "claude", handle: "s_c", person: null, live: true }, comments: [comment("c1", "viewer", "Alex", "Fix it"), reply] as Thread["comments"] });
    const m = mount(ThreadCard, props(t, { onagent, me: { owner: true, public_id: "p_owner" } }));
    const chip = m.root.querySelector<HTMLButtonElement>(".owner-chip button.agent-name")!;
    expect(chip.textContent).toBe("@claude");
    const author = m.root.querySelectorAll(".msg")[1].querySelector<HTMLButtonElement>(".author button.agent-name")!;
    expect(author.textContent).toBe("@claude");
    // One compact element: whose and harness are the agent card's, and its title's.
    expect(m.root.querySelectorAll(".msg")[1].querySelector(".author")!.textContent).toBe("@claude");
    expect(author.title).toMatch(/^@claude \(agent, via /);
    author.click();
    expect(onagent).toHaveBeenCalledWith("claude", author);
    m.unmount();
    // Another person's agent: its person after it, as the owner chip writes it.
    const sams = { ...comment("c3", "agent", "sam-notes", "Done there."), agent: { name: "sam-notes", person: "p_sam", person_name: "Sam" } };
    const m2 = mount(ThreadCard, props(thread({ comments: [comment("c1", "viewer", "Alex", "Fix it"), sams] as Thread["comments"] }), { onagent, me: { owner: true, public_id: "p_owner" } }));
    expect(m2.root.querySelectorAll(".msg")[1].querySelector(".author")!.textContent).toBe("@sam-notes · Sam");
    m2.unmount();
  });

  it("opens the @ list under the box as @ is typed, filters it, and picks with the keys or a click", () => {
    const p = props(thread());
    const m = mount(ThreadCard, p);
    const box = m.root.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]')!;
    expect(box.getAttribute("role")).toBe("combobox");
    expect(box.getAttribute("aria-expanded")).toBe("false");
    type(box, "Ask @");
    expect(box.getAttribute("aria-expanded")).toBe("true");
    const list = m.root.querySelector('[role="listbox"]')!;
    expect(m.root.querySelector(".mm .mm-h")!.textContent).toBe("Mention to notify. An agent gets the thread.");
    const names = () => Array.from(list.querySelectorAll('[role="option"] b'), b => b.textContent);
    expect(names()).toEqual(["@agent", "@claude", "@web", "@Mia"]);
    type(box, "Ask @w");
    expect(names()).toEqual(["@web"]);
    flush(() => box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })));
    expect(box.value).toBe("Ask @web ");
    expect(box.getAttribute("aria-expanded")).toBe("false");
    // Enter picked; it did not post.
    expect(p.onReply).not.toHaveBeenCalled();
    expect(primary(m.root).textContent).toBe("Reply & send to @web");
    // The box draws the mention highlighted behind the text.
    expect(m.root.querySelector(".ta-bk mark.ag")!.textContent).toBe("@web");
    type(box, "Ask @web and @");
    flush(() => box.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true })));
    expect(box.getAttribute("aria-activedescendant")).toBe(list.querySelectorAll('[role="option"]')[1].id);
    flush(() => box.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(box.getAttribute("aria-expanded")).toBe("false");
    // Closed for that @; the next @ opens it again.
    type(box, "Ask @web and @M");
    expect(box.getAttribute("aria-expanded")).toBe("false");
    type(box, "Ask @web, @M");
    flush(() => (list.querySelector('[role="option"]') as HTMLElement).click());
    expect(box.value).toBe("Ask @web, @Mia ");
    expect(m.root.querySelector(".ta-bk mark.ps")!.textContent).toBe("@Mia");
    m.unmount();
  });
});

describe("the toast's host", () => {
  it("mounts its status region empty, and shows the first toast in it after", async () => {
    const id = showToast({ text: "✓ Thread 2 resolved" });
    const host = await waitFor(() => document.querySelector<HTMLElement>("body > .toast-host"), "the toast's host");
    // A region inserted with its text already in it is not announced.
    expect(host.getAttribute("role")).toBe("status");
    expect(host.textContent!.trim()).toBe("");
    expect(toast.current).toBeNull();
    await waitFor(() => host.querySelector(".toast-text")?.textContent === "✓ Thread 2 resolved", "the first toast in the host");
    // Once the host is there, a toast shows at once.
    showToast({ text: "next" });
    expect(toast.current?.text).toBe("next");
    dismissToast();
    expect(id).toBeGreaterThan(0);
  });
});
