import { describe, expect, it } from "vitest";
import type { Version } from "../api";
import type { Comment, Thread } from "../threads";
import { foldReplies } from "./card-model";
import { type HistoryEvent, addressedNote, agentName, commentVersion, conversationOf, historyOf, isOutdated, versionAt } from "./history-model";

const V = (n: number, at: string): Version => ({ artifact_id: "a", n, label: null, created_at: at, files: {} });
const vs = [V(1, "2026-09-30T10:00:00.000Z"), V(2, "2026-09-30T11:00:00.000Z"), V(3, "2026-09-30T12:00:00.000Z")];
const C = (id: string, kind: "viewer" | "agent", name: string, at: string): Comment =>
  ({ id, thread_id: "t", author_kind: kind, author_name: name, via_harness: kind === "agent" ? "claude" : null, body: "x", created_at: at });
const T = (over: Partial<Thread>): Thread => ({
  id: "t", artifact_id: "a", version_n: 1, status: "open", sent_to_agent: true, has_clip: false, clip_url: null, created_at: "2026-09-30T10:30:00.000Z",
  resolved_at: null, resolved_by: null, feedback_state: null, comments: [],
  anchor: { kind: "element", selector: "h2", quote: null, prefix: null, suffix: null, html_hash: "h1", rect: null, custom_name: null, file: "index.html" }, ...over,
});
const names = (by: string) => (by === "viewer:u_1" ? "alex" : by.startsWith("agent:") ? by.slice(6) : "someone");

describe("history-model", () => {
  it("names the Clax app's agent \"Clax\", another agent by its harness, and an unknown one \"agent\"", () => {
    expect(agentName("app")).toBe("Clax");
    expect(agentName("claude")).toBe("claude");
    expect(agentName(null)).toBe("agent");
    const t = { ...T({ comments: [C("1", "viewer", "alex", "2026-10-05T10:00:00.000Z")] }), addressed_pending: { harness: "app", at: "2026-10-05T10:05:00.000Z" } };
    expect(historyOf(t, [], by => by).at(-1)?.who).toBe("Clax");
  });

  it("tags an event with the version current when it happened", () => {
    expect(versionAt(vs, "2026-09-30T09:00:00.000Z")).toBe(1);
    expect(versionAt(vs, "2026-09-30T11:30:00.000Z")).toBe(2);
    expect(versionAt(vs, "2026-09-30T13:00:00.000Z")).toBe(3);
  });

  it("names a snapshot's address by the agent whose reply addressed it, as the reply does", () => {
    const codex = { ...C("2", "agent", "codex", "2026-09-30T11:30:00.000Z"), via_harness: "codex" };
    const t = T({ comments: [C("1", "viewer", "alex", "2026-09-30T10:30:00.000Z"), codex], addressed_in: [3] });
    // Version 3 is a live page's snapshot: no agent published it.
    expect(historyOf(t, vs, names).find(e => e.verb === "addressed it")?.who).toBe("@codex");
    // A version an agent published keeps its own name.
    expect(historyOf(t, [...vs.slice(0, 2), { ...vs[2], agent_harness: "claude" }], names).find(e => e.verb === "addressed it")?.who).toBe("@claude");
    // With no agent reply, the agent stays unnamed.
    expect(historyOf(T({ addressed_in: [3] }), vs, names).find(e => e.verb === "addressed it")?.who).toBe("agent");
  });

  it("names a version's publisher by its agent's name, as the timeline does", () => {
    const t = T({ addressed_in: [3] });
    const published = [...vs.slice(0, 2), { ...vs[2], agent: "a_1", agent_harness: "claude" }];
    expect(historyOf(t, published, names, { agents: new Map([["a_1", "launch-plan"]]) }).find(e => e.verb === "addressed it")?.who).toBe("@launch-plan");
    // A handle the shell cannot name falls back to the harness.
    expect(historyOf(t, published, names, { agents: new Map() }).find(e => e.verb === "addressed it")?.who).toBe("@claude");
  });

  it("names a version a ClaxBot run published by its session's name, which no roster lists", () => {
    const t = T({ addressed_in: [3] });
    const published = [...vs.slice(0, 2), { ...vs[2], agent: "a_bot1111", agent_harness: "claxbot", agent_name: "ClaxBot" }];
    expect(historyOf(t, published, names, { agents: new Map() }).find(e => e.verb === "addressed it")?.who).toBe("@ClaxBot");
  });

  it("shows an address waiting for a live page's next snapshot", () => {
    const t = { ...T({ comments: [C("1", "viewer", "alex", "2026-10-05T10:00:00.000Z")] }), addressed_pending: { harness: "claude", at: "2026-10-05T10:05:00.000Z" } };
    const h = historyOf(t, [], by => by);
    expect(h.at(-1)).toEqual({ v: null, who: "@claude", agent: true, verb: "addressed it · waiting for a snapshot" });
    expect(historyOf({ ...t, status: "resolved" }, [], by => by).some(e => e.verb.includes("waiting"))).toBe(false);
  });

  it("leaves the comments to their own lines, each tagged with its version: the first with the one it was made on, a person's reply with the one current then, an agent's with none", () => {
    const t = T({
      comments: [C("1", "viewer", "alex", "2026-09-30T10:30:00.000Z"), C("2", "viewer", "Mia", "2026-09-30T11:10:00.000Z"), C("3", "agent", "Agent", "2026-09-30T11:20:00.000Z")],
      status: "resolved", resolved_by: "viewer:u_1", resolved_at: "2026-09-30T12:10:00.000Z",
    });
    expect(historyOf(t, vs, names)).toEqual([{ v: 3, who: "alex", agent: false, verb: "resolved" }]);
    expect(t.comments.map(c => commentVersion(t, c, vs))).toEqual([1, 2, null]);
    // Without the page's versions, a reply has no tag; the first comment still names its own.
    expect(t.comments.map(c => commentVersion(t, c, []))).toEqual([1, null, null]);
  });

  it("puts each version that addressed the thread in time order, and labels the agent's reply with it", () => {
    const withAgent = vs.map(v => ({ ...v, agent: "a_1", agent_harness: "claude" }));
    const reply = C("2", "agent", "Agent", "2026-09-30T11:20:00.000Z");
    const t = T({ comments: [C("1", "viewer", "alex", "2026-09-30T10:30:00.000Z"), reply], addressed_in: [3] });
    expect(historyOf(t, withAgent, names)).toEqual([{ v: 3, who: "@claude", agent: true, verb: "addressed it" }]);
    expect(addressedNote(t, reply, withAgent)).toBe(3);
    expect(addressedNote(t, t.comments[0], withAgent)).toBeNull();
  });

  it("reads a batch send with how many others went with it and its note", () => {
    const t = T({
      comments: [C("c1", "viewer", "alex", "2026-09-30T10:30:00.000Z")],
      sends: [
        { batch_id: "b1", size: 3, note: "Before the demo", sent_by: "alex", sent_at: "2026-09-30T11:10:00.000Z" },
        { batch_id: "b2", size: 2, note: null, sent_by: "Mia", sent_at: "2026-09-30T12:10:00.000Z" },
        { batch_id: "b3", size: 1, note: null, sent_by: "Mia", sent_at: "2026-09-30T12:20:00.000Z" },
      ],
    });
    expect(historyOf(t, vs, names)).toEqual([
      { v: 2, who: "alex", agent: false, verb: "sent it with 2 others · “Before the demo”" },
      { v: 3, who: "Mia", agent: false, verb: "sent it with 1 other" },
      { v: 3, who: "Mia", agent: false, verb: "sent it" },
    ]);
  });

  it("tags the opening comment with the version it was made on, even when a newer one was out", () => {
    // v2 was published at 11:00; the viewer, still on v1, commented at 11:30.
    const t = T({ version_n: 1, comments: [C("1", "viewer", "alex", "2026-09-30T11:30:00.000Z"), C("2", "viewer", "Mia", "2026-09-30T11:40:00.000Z")] });
    expect(t.comments.map(c => commentVersion(t, c, vs))).toEqual([1, 2]);
  });

  it("tags a person's event with no version while the versions are not known, never a guessed v1", () => {
    const t = T({ comments: [C("1", "viewer", "alex", "2026-09-30T10:30:00.000Z")], status: "resolved", resolved_by: "viewer:u_1", resolved_at: "2026-09-30T12:10:00.000Z",
      sends: [{ batch_id: "b", size: 1, note: null, sent_by: "alex", sent_at: "2026-09-30T11:10:00.000Z" }] });
    expect(historyOf(t, [], names).map(e => e.v)).toEqual([null, null]);
    expect(historyOf(t, vs, names).map(e => e.v)).toEqual([2, 3]);
  });

  it("calls a thread outdated when a later version changed its element but still has it", () => {
    const found = (method: "exact" | "selector" | "quote" | "custom") => ({ id: "t", found: true, method, rect: null });
    expect(isOutdated(T({}), found("selector"), 2)).toBe(true);
    expect(isOutdated(T({}), found("quote"), 2)).toBe(true);
    expect(isOutdated(T({}), found("exact"), 2)).toBe(false);
    expect(isOutdated(T({}), found("selector"), 1)).toBe(false);
    expect(isOutdated(T({}), { id: "t", found: false, method: null, rect: null }, 2)).toBe(false);
    expect(isOutdated(T({ anchor: { ...T({}).anchor, html_hash: null } }), found("selector"), 2)).toBe(false);
    expect(isOutdated(T({}), found("custom"), 2)).toBe(false);
  });
});

describe("conversationOf", () => {
  const at = (hm: string) => `2026-09-30T${hm}:00.000Z`;
  const v4 = [...vs, V(4, at("13:00"))];
  const by = (n: number): HistoryEvent => ({ v: n, who: "@claude", agent: true, verb: "addressed it" });
  const working: HistoryEvent = { v: null, who: "@claude", agent: true, verb: "working on it" };
  const cs = (...hms: string[]) => hms.map((hm, i) => C(`c${i}`, i % 2 ? "agent" : "viewer", i % 2 ? "claude" : "alex", at(hm)));
  const shape = (r: ReturnType<typeof conversationOf<Comment>>) => ({
    rows: r.rows.map(x => ("c" in x ? x.c.id : "e" in x ? `v${x.e.v}` : `earlier ${x.earlier}`)),
    foot: r.foot.map(e => (e.v === null ? e.verb : `v${e.v}`)),
  });

  it("places each version's address after the comments made before it was published", () => {
    const c = cs("10:30", "10:50", "11:10", "11:50", "12:10", "12:50");
    expect(shape(conversationOf(c, [by(2), by(3), working], v4))).toEqual({ rows: ["c0", "c1", "v2", "c2", "c3", "v3", "c4", "c5"], foot: ["working on it"] });
  });

  it("leaves an address no comment follows at the foot, with the live line after it", () => {
    const c = cs("10:30", "10:50", "11:10", "11:50");
    expect(shape(conversationOf(c, [by(2), by(3), working], v4))).toEqual({ rows: ["c0", "c1", "v2", "c2", "c3"], foot: ["v3", "working on it"] });
    expect(shape(conversationOf(c, [by(2), by(3)], []))).toEqual({ rows: ["c0", "c1", "c2", "c3"], foot: ["v2", "v3"] });
  });

  it("puts a comment made at the version's own time before its address", () => {
    const c = cs("10:30", "11:00", "11:00", "11:30");
    expect(shape(conversationOf(c, [by(2)], v4)).rows).toEqual(["c0", "c1", "c2", "v2", "c3"]);
  });

  it("never places an address before the comment that opened the thread", () => {
    expect(shape(conversationOf(cs("11:30", "11:40"), [by(2)], v4)).rows).toEqual(["c0", "v2", "c1"]);
  });

  it("keeps sends, the resolve and an address waiting for a snapshot at the foot", () => {
    const send: HistoryEvent = { v: 1, who: "alex", agent: false, verb: "sent it" };
    const pending: HistoryEvent = { v: null, who: "@claude", agent: true, verb: "addressed it · waiting for a snapshot" };
    const c = cs("10:30", "10:50", "11:10");
    expect(shape(conversationOf(c, [send, by(2), pending], v4))).toEqual({ rows: ["c0", "c1", "v2", "c2"], foot: ["v1", pending.verb] });
  });

  it("folds an address with the hidden replies around it; the fold counts replies only", () => {
    const c = cs("10:10", "10:20", "10:30", "11:10", "11:20", "12:10", "12:20");
    const h = [by(2), by(3), by(4)];
    expect(shape(conversationOf(c, h, v4, foldReplies(c.length, false)))).toEqual({ rows: ["c0", "earlier 4", "v3", "c5", "c6"], foot: ["v4"] });
    expect(shape(conversationOf(c, h, v4, foldReplies(c.length, true)))).toEqual({ rows: ["c0", "c1", "c2", "v2", "c3", "c4", "v3", "c5", "c6"], foot: ["v4"] });
  });
});
