import { describe, expect, it } from "vitest";
import type { Thread } from "../threads";
import { type CardInput, type Dest, deliveryLine, foldReplies, primary, route, sendable, sentLine, stranded } from "./card-model";
import { newComment, waitingSend } from "./route-model";
import { type Mentionable, findMentions } from "./mention-model";

const anchor = { kind: "element" as const, selector: "a", quote: "Start", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" };
const thread = (o: Partial<Thread> = {}): Thread => ({ id: "t1", artifact_id: "a", version_n: 1, anchor, status: "open", sent_to_agent: false, has_clip: false, clip_url: null, created_at: "", resolved_at: null, resolved_by: null, comments: [], feedback_state: null, ...o });
const who: Mentionable[] = [
  { kind: "any", name: "agent", detail: "" },
  { kind: "agent", name: "claude", handle: "s_c", detail: "", live: true },
  { kind: "agent", name: "web", handle: "s_w", detail: "", live: true },
  { kind: "person", name: "Mia", publicId: "u_m", detail: "" },
];
const claude: Dest = { kind: "agent", handle: "s_c", name: "claude", fallback: true };
const input = (t: Thread, text: string, o: Partial<CardInput> = {}): CardInput => ({ t, text, mentions: findMentions(text, who), fallback: claude, canSend: true, ...o });
const held = thread({ sent_to_agent: true, owner: { handle: "s_c", name: "claude", person: null, live: true }, feedback_state: { thread_id: "t1", state: "delivered", tier: null, since: "", resends: 0, exhausted: false } });

describe("the primary button says what it will do", () => {
  it("on an unsent thread: Send to the caller's agent with an empty box, Reply with text, and Reply & send when an @ or the menu sends it", () => {
    const t = thread();
    expect(primary(input(t, ""))).toMatchObject({ label: "Send to @claude", disabled: false, post: false, send: claude });
    expect(primary(input(t, "Looks off"))).toMatchObject({ label: "Reply", disabled: false, post: true, send: null });
    expect(primary(input(t, "Look @web"))).toMatchObject({ label: "Reply & send to @web", post: true, send: null });
    expect(primary(input(t, "Look @agent"))).toMatchObject({ label: "Reply & send to @agent", post: true, send: null });
    expect(primary(input(t, "Look", { chosen: { kind: "any" } }))).toMatchObject({ label: "Reply & send to @agent", post: true, send: { kind: "any" } });
    expect(primary(input(t, "", { chosen: { kind: "none" } }))).toMatchObject({ label: "Reply", disabled: true });
  });

  it("with no Send ready (only other people's agents live) opens the menu; with none live, names the publishing agent", () => {
    expect(primary(input(thread(), "", { fallback: null }))).toMatchObject({ label: "Send to …", pick: true });
    expect(primary(input(thread(), "", { fallback: { kind: "any", fallback: true, label: "claude" } }))).toMatchObject({ label: "Send to @claude" });
  });

  it("on a sent thread: Reply, unless the text sends it to another agent", () => {
    expect(primary(input(held, ""))).toMatchObject({ label: "Reply", disabled: true });
    expect(primary(input(held, "thanks @claude"))).toMatchObject({ label: "Reply" });
    expect(primary(input(held, "thanks @agent"))).toMatchObject({ label: "Reply" });
    expect(primary(input(held, "over to @web"))).toMatchObject({ label: "Reply & send to @web" });
  });

  it("without a Send for this viewer, only Reply", () => {
    expect(primary(input(thread(), "", { canSend: false }))).toMatchObject({ label: "Reply", disabled: true });
  });
});

describe("the route line says who hears of it", () => {
  const text = (r: ReturnType<typeof route>) => (r.state === "to" ? `To ${r.to.map(p => p.text).join(", ")}` : r.state);
  it("idle with nothing typed, no one with plain text, the agent or person an @ names", () => {
    const t = thread();
    expect(text(route(input(t, "")))).toBe("idle");
    expect(text(route(input(t, "plain")))).toBe("none");
    expect(text(route(input(t, "ask @Mia")))).toBe("To Mia");
    expect(text(route(input(t, "@claude and @Mia")))).toBe("To @claude, Mia");
    expect(text(route(input(t, "go @agent")))).toBe("To @agent (any agent here)");
    expect(text(route(input(t, "go", { chosen: claude })))).toBe("To @claude");
  });

  it("on a thread an agent holds, every reply reaches it, and an agent named instead of it", () => {
    expect(text(route(input(held, "")))).toBe("To @claude");
    expect(text(route(input(held, "ok")))).toBe("To @claude");
    expect(text(route(input(held, "@agent ok")))).toBe("To @claude");
    expect(text(route(input(held, "@web over to you")))).toBe("To @web");
  });
});

describe("the card's other lines", () => {
  const sent = (owner: Thread["owner"]) => thread({ sent_to_agent: true, owner, feedback_state: { thread_id: "t1", state: "sent", tier: null, since: "", resends: 0, exhausted: false } });
  it("names where a waiting send went", () => {
    expect(sentLine(sent({ name: "claude", person: null, live: true }))).toBe("Sent to @claude, waiting for it to pick this up");
    expect(sentLine(sent(undefined))).toBe("Sent to @agent: waiting for any agent here");
    expect(sentLine(held)).toBeNull();
  });

  it("names the agent a send went to, seen or not, and says it in neutral words where no agent is named", () => {
    const now = new Date("2026-11-13T10:02:00Z");
    const fs = (state: NonNullable<Thread["feedback_state"]>["state"], more: Partial<NonNullable<Thread["feedback_state"]>> = {}) => ({ thread_id: "t1", state, tier: "stop_hook" as const, since: "2026-11-13T10:00:00Z", resends: 0, exhausted: false, ...more });
    const named = { name: "claude", person: null, live: true };
    const at = (owner: Thread["owner"], f: ReturnType<typeof fs> | null) => deliveryLine(thread({ sent_to_agent: true, owner, feedback_state: f }), now);
    const words = (l: ReturnType<typeof deliveryLine>) => (l ? `${l.before}${l.agent ? `@${l.agent}` : ""}${l.after}` : null);
    expect(at(named, fs("sent"))).toEqual({ before: "Sent to ", agent: "claude", after: ", waiting for it to pick this up · 2 min 0 s" });
    expect(words(at(undefined, fs("sent")))).toBe("Sent to @agent: waiting for any agent here · 2 min 0 s");
    expect(words(at(named, fs("delivered", { resends: 1 })))).toBe("sent to @claude, not seen yet · 2 min 0 s ago · resent once");
    expect(words(at(undefined, fs("delivered")))).toBe("sent, not seen yet · 2 min 0 s ago");
    expect(words(at(named, fs("delivered", { exhausted: true })))).toBe("sent to @claude, never acknowledged");
    expect(at(named, fs("acknowledged"))).toEqual({ before: "seen by ", agent: "claude", after: "" });
    expect(words(at(undefined, fs("acknowledged")))).toBe("seen by the agent");
    expect(words(at(named, fs("agent_ended")))).toBe("no agent is running to take it: send it to one");
    expect(words(at(named, null))).toBe("sent to @claude");
    expect(words(at(undefined, null))).toBe("sent to an agent");
    expect(deliveryLine(thread({ sent_to_agent: false }), now)).toBeNull();
  });

  it("knows a resolve drops a send still waiting, which an undo sends again", () => {
    expect(waitingSend(sent(undefined))).toBe(true);
    expect(waitingSend(held)).toBe(false);
    expect(waitingSend(thread())).toBe(false);
  });

  it("folds a long thread to its first comment, the earlier replies and the last two", () => {
    expect(foldReplies(4, false)).toBeNull();
    expect(foldReplies(6, false)).toEqual({ head: 1, hidden: 3, tail: 2 });
    expect(foldReplies(6, true)).toBeNull();
  });
});

describe("a thread ClaxBot took, or an agent works on", () => {
  const now = new Date("2026-11-13T10:02:00Z");
  const ended = thread({ sent_to_agent: true, owner: { handle: "s_c", name: "claude", person: null, live: false }, feedback_state: { thread_id: "t1", state: "agent_ended", tier: null, since: "2026-11-13T10:00:00Z", resends: 0, exhausted: false } });
  const text = (r: ReturnType<typeof route>) => (r.state === "to" ? `To ${r.to.map(p => p.text).join(", ")}` : r.state);
  const bot = { bot: true };

  it("has no Send to it: never sent, or sent to an agent that ended", () => {
    expect(sendable(thread(), bot)).toBe(false);
    expect(sendable(ended, bot)).toBe(false);
    expect(stranded(ended, bot)).toBe(false);
    expect(primary(input(thread(), "", { taken: bot }))).toMatchObject({ label: "Reply", disabled: true, send: null });
    expect(primary(input(ended, "", { taken: bot }))).toMatchObject({ label: "Reply", disabled: true, send: null });
    expect(primary(input(ended, "thanks @agent", { taken: bot }))).toMatchObject({ label: "Reply" });
    // Without it, the same threads offer a Send.
    expect(sendable(thread())).toBe(true);
    expect(stranded(ended)).toBe(true);
  });

  it("sends ClaxBot every reply, as a thread's holder gets them", () => {
    expect(text(route(input(thread(), "", { taken: bot })))).toBe("To ClaxBot");
    expect(text(route(input(ended, "more please", { taken: bot })))).toBe("To ClaxBot");
    expect(text(route(input(ended, "@web over to you", { taken: bot })))).toBe("To @web");
  });

  it("does not say no agent is running to take it", () => {
    const words = (l: ReturnType<typeof deliveryLine>) => (l ? `${l.before}${l.agent ?? ""}${l.after}` : null);
    expect(words(deliveryLine(ended, now))).toBe("no agent is running to take it: send it to one");
    expect(deliveryLine(ended, now, bot)).toBeNull();
    expect(deliveryLine(ended, now, { working: true })).toBeNull();
  });

  it("an agent working on it takes the Send away too", () => {
    expect(sendable(thread(), { working: true })).toBe(false);
    expect(primary(input(thread(), "", { taken: { working: true } }))).toMatchObject({ label: "Reply", send: null });
  });
});

describe("newComment", () => {
  const of = (text: string) => newComment(text, findMentions(text, who));
  it("says who a new comment reaches, as the daemon routes a new thread, and names the button for it", () => {
    expect(of("")).toEqual({ route: expect.objectContaining({ state: "idle" }), label: "Post comment" });
    expect(of("Too wide")).toEqual({ route: expect.objectContaining({ state: "none" }), label: "Post comment" });
    expect(of("@agent too wide")).toEqual({ route: expect.objectContaining({ state: "to", to: [{ kind: "agent", text: "@agent (any agent here)" }] }), label: "Post & send to @agent" });
    expect(of("@claude and @agent, @Mia")).toEqual({ route: expect.objectContaining({ state: "to", to: [{ kind: "agent", text: "@claude" }, { kind: "person", text: "Mia" }] }), label: "Post & send to @claude" });
  });
});
