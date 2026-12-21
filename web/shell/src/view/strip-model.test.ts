import { describe, expect, it } from "vitest";
import type { Version } from "../api";
import type { Comment, Thread } from "../threads";
import { type News, flagOf, flyRows, news, segments } from "./strip-model";
import type { Line, LineKind } from "./timeline-model";

const line = (key: string, kind: LineKind, more: Partial<Line> = {}): Line => ({
  key, at: "2026-12-20T10:00:00.000Z", kind, who: "claude", agent: kind === "version", mine: false, ids: [], here: [], pending: 0, waiting: 0, ...more,
});
const comment = (id: string, kind: Comment["author_kind"], name = kind === "agent" ? "claude" : "Mia"): Comment => ({
  id, thread_id: id.split(".")[0], author_kind: kind, author_name: name, via_harness: kind === "agent" ? "claude-code" : null, body: "Shorter", created_at: "2026-12-20T10:00:00.000Z",
});
const thread = (id: string, comments: Comment[], more: Partial<Thread> = {}): Thread => ({
  id, artifact_id: "7q3k9mzx2b4t", version_n: 1, status: "open", sent_to_agent: false, has_clip: false, clip_url: null, created_at: "2026-12-20T10:00:00.000Z",
  resolved_at: null, resolved_by: null, feedback_state: null, comments,
  anchor: { kind: "element", selector: "h2", quote: "Goals", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" },
  ...more,
});
const version = (n: number, more: Partial<Version> = {}): Version => ({ artifact_id: "7q3k9mzx2b4t", n, label: null, created_at: "2026-12-20T10:00:00.000Z", files: {}, ...more });

describe("segments", () => {
  it("gives each version the lines after it, up to the next version, newest first, the newest version current", () => {
    const lines = [line("r", "answered"), line("v3", "version", { v: 3 }), line("s", "sent"), line("m", "made"), line("v2", "version", { v: 2 }), line("v1", "version", { v: 1 })];
    expect(segments(lines).map(g => [g.line.key, g.since.map(l => l.key), g.current])).toEqual([
      ["v3", ["r"], true],
      ["v2", ["s", "m"], false],
      ["v1", [], false],
    ]);
  });

  it("leaves out a line older than the oldest version, and has none without a version", () => {
    expect(segments([line("v1", "version", { v: 1 }), line("m", "made")]).map(g => g.since.length)).toEqual([0]);
    expect(segments([line("m", "made")])).toEqual([]);
  });
});

describe("flyRows", () => {
  const all = () => true;
  it("lists a thread once, at its newest line about it alone, newest first", () => {
    const since = [line("r", "answered", { ids: ["a"] }), line("f", "followed-up", { ids: ["b"] }), line("m2", "made", { ids: ["a"] }), line("m1", "made", { ids: ["b"] })];
    expect(flyRows(since, all).map(r => (r.kind === "thread" ? [r.id, r.key] : r.key))).toEqual([["a", "r:a"], ["b", "f:b"]]);
  });

  it("keeps a line of several threads as one row, which does not stand for any one of them", () => {
    const since = [line("s", "sent", { ids: ["a", "b"] }), line("m", "made", { ids: ["a"] })];
    expect(flyRows(since, all).map(r => (r.kind === "many" ? ["many", r.ids] : ["thread", r.id]))).toEqual([["many", ["a", "b"]], ["thread", "a"]]);
  });

  it("leaves out threads it does not know, a line of several left with one is that thread's, and a line left with none is dropped", () => {
    const since = [line("s", "sent", { ids: ["a", "gone"] }), line("m", "made", { ids: ["gone"] }), line("v", "made", { ids: [] })];
    expect(flyRows(since, id => id !== "gone")).toEqual([{ kind: "thread", key: "s:a", at: since[0].at, id: "a" }]);
  });
});

describe("news", () => {
  const a = thread("a", [comment("a.1", "viewer")]);
  it("tells of an agent's new comment on a thread already there, by the thread's owner's handle", () => {
    const after = thread("a", [comment("a.1", "viewer"), comment("a.2", "agent", "Claude")], { owner: { handle: "claude", name: null, person: null, live: true } });
    expect(news({ threads: [a], versions: [version(1)] }, { threads: [after], versions: [version(1)] })).toEqual([{ kind: "replied", tid: "a", who: "@claude" }]);
    // A person's new comment is not news here.
    expect(news({ threads: [a], versions: [] }, { threads: [thread("a", [comment("a.1", "viewer"), comment("a.2", "viewer")])], versions: [] })).toEqual([]);
  });

  it("tells of a thread newly sent, to its owner or to whichever agent takes it", () => {
    expect(news({ threads: [a], versions: [] }, { threads: [{ ...a, sent_to_agent: true, owner: { handle: "claude", name: null, person: null, live: true } }], versions: [] }))
      .toEqual([{ kind: "sent", tid: "a", to: "claude" }]);
    expect(news({ threads: [a], versions: [] }, { threads: [{ ...a, sent_to_agent: true }], versions: [] })).toEqual([{ kind: "sent", tid: "a", to: null }]);
  });

  it("tells of a thread ClaxBot newly took, sent to ClaxBot", () => {
    expect(news({ threads: [a], versions: [], claimed: [] }, { threads: [a], versions: [], claimed: ["a"] })).toEqual([{ kind: "sent", tid: "a", to: "claxbot" }]);
    expect(news({ threads: [a], versions: [], claimed: ["a"] }, { threads: [a], versions: [], claimed: ["a"] })).toEqual([]);
  });

  it("does not tell of a thread new to it: this view's posts come apart, and others' are not news", () => {
    expect(news({ threads: [], versions: [version(1)] }, { threads: [a], versions: [version(1)] })).toEqual([]);
  });

  it("tells of the newest new version, by its agent's handle, else its harness; not of the versions a first load brings", () => {
    const after = { threads: [], versions: [version(1), version(2, { agent: "claude", note: "Two columns" }), version(3, { agent_harness: "claude-code", note: null })] };
    expect(news({ threads: [], versions: [version(1)] }, after)).toEqual([{ kind: "published", v: 3, who: expect.any(String), note: null }]);
    expect(news({ threads: [], versions: [version(1)] }, { threads: [], versions: [version(1), version(2, { agent: "claude", note: "Two columns" })] }))
      .toEqual([{ kind: "published", v: 2, who: "@claude", note: "Two columns" }]);
    expect(news({ threads: [], versions: [] }, after)).toEqual([]);
  });

  it("names an agent by participant handle as the shell names it, after an @", () => {
    const names = new Map([["a_1111aaaa", "claude"]]);
    const after = { threads: [], versions: [version(1), version(2, { agent: "a_1111aaaa", note: null })] };
    expect(news({ threads: [], versions: [version(1)] }, after, names)).toEqual([{ kind: "published", v: 2, who: "@claude", note: null }]);
    expect(flagOf({ kind: "sent", tid: "a", to: "a_1111aaaa" }, () => 4, () => undefined, names).text).toBe("Comment 4 sent to @claude.");
  });
});

describe("flagOf", () => {
  const num = (tid: string) => ({ a: 5 } as Record<string, number>)[tid];
  const flag = (n: News, t?: Thread) => flagOf(n, num, () => t);
  it("says a posted comment is not sent yet and offers to send it, or that it went with the post", () => {
    expect(flag({ kind: "posted", tid: "a" }, thread("a", []))).toEqual({ text: "Comment 5 posted. Not sent to anyone yet.", tid: "a", send: true });
    expect(flag({ kind: "posted", tid: "a" }, thread("a", [], { sent_to_agent: true, owner: { handle: "claude", name: null, person: null, live: true } })))
      .toEqual({ text: "Comment 5 posted and sent to @claude.", tid: "a", send: false });
    expect(flag({ kind: "posted", tid: "b" }, thread("b", [])).text).toBe("Your comment posted. Not sent to anyone yet.");
  });

  it("says a posted comment ClaxBot took went to ClaxBot, and offers no Send", () => {
    const names = new Map([["claxbot", "ClaxBot"]]);
    expect(flagOf({ kind: "posted", tid: "a" }, num, () => thread("a", []), names, ["a"])).toEqual({ text: "Comment 5 posted and sent to @ClaxBot.", tid: "a", send: false });
    expect(flagOf({ kind: "sent", tid: "a", to: "claxbot" }, num, () => thread("a", []), names).text).toBe("Comment 5 sent to @ClaxBot.");
  });

  it("says a send, a reply and a version", () => {
    expect(flag({ kind: "sent", tid: "a", to: "claude" })).toEqual({ text: "Comment 5 sent to @claude.", tid: "a", send: false });
    expect(flag({ kind: "sent", tid: "a", to: null }).text).toBe("Comment 5 sent to an agent.");
    expect(flag({ kind: "replied", tid: "a", who: "@claude" })).toEqual({ text: "@claude replied on comment 5.", tid: "a", send: false });
    expect(flag({ kind: "published", v: 4, who: "@claude", note: "Free tier row added" })).toEqual({ text: "@claude published v4: Free tier row added.", tid: null, send: false });
    expect(flag({ kind: "published", v: 4, who: "@claude", note: "Done." }).text).toBe("@claude published v4: Done.");
    expect(flag({ kind: "published", v: 4, who: "@claude", note: null }).text).toBe("@claude published v4.");
  });
});
