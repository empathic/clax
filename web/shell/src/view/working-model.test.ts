import { describe, expect, it } from "vitest";
import { agentNames, agentShown, barWork, chips, clock, harnessLabel, harnessName, stripText, summary, threadMarker, type Working } from "./working-model";

const w = (over: Partial<Working>): Working => ({
  key: "k", agent: "a_1111aaaa", harness: "claude", message: null, thread_ids: [], started_at: "2026-09-30T10:00:00.000Z", last_heartbeat: "2026-09-30T10:00:00.000Z", ...over,
});
const now = new Date("2026-09-30T10:00:42.000Z");
const agents = [{ handle: "a_1111aaaa", harness: "claude", live: true }, { handle: "a_2222bbbb", harness: "codex", live: true }];

describe("working-model", () => {
  it("names the Clax app's agent \"Clax\", and other harnesses by their own name", () => {
    expect(harnessName("app")).toBe("Clax");
    expect(harnessName("claude")).toBe("claude");
    expect(harnessLabel("app")).toBe("Clax");
    expect(harnessLabel("claude")).toBe("Claude Code");
    expect(harnessLabel("grok")).toBe("Grok Build");
    expect(harnessLabel("antigravity")).toBe("Antigravity");
  });

  it("reads \"Clax\" for the app's agent in its name, the summary, the chips and the strip", () => {
    const app = w({ agent: "a_4444dddd", harness: "app", thread_ids: ["t1"] });
    const names = agentNames([app], [{ handle: "a_4444dddd", harness: "app", live: true }]);
    expect(names.get("a_4444dddd")).toBe("Clax");
    expect(summary({ working: [app], names, mine: new Set(), open: 1, idle: [], addressed: null, published: null, rally: false, now }).line1).toBe("Clax working on 1");
    expect(chips([app], names)).toEqual(["Clax working on 1"]);
    expect(threadMarker([app], "t1", new Map())?.text).toBe("Clax is working on it");
    expect(stripText(app, new Map(), new Map(), new Set())).toBe("Clax is working on 1 thread");
  });

  it("names the app's agent \"Clax\" whatever its session name, and never with a counter or a handle", () => {
    const named = agentNames([w({ agent: "a_4444dddd", harness: "app", name: "app-2" })], [{ handle: "a_4444dddd", harness: "app", name: "app-2", live: true }]);
    expect(named.get("a_4444dddd")).toBe("Clax");
    const two = agentNames([w({ agent: "a_4444dddd", harness: "app" }), w({ agent: "a_5555eeee", harness: "app" })], [{ handle: "a_4444dddd", harness: "app", live: true }]);
    expect([two.get("a_4444dddd"), two.get("a_5555eeee")]).toEqual(["Clax", "Clax"]);
  });

  it("names agents by harness, and tells two of one harness apart", () => {
    expect(agentNames([w({})], agents).get("a_1111aaaa")).toBe("claude");
    const two = agentNames([w({}), w({ agent: "a_3333cccc" })], [...agents, { handle: "a_3333cccc", harness: "claude", live: true }]);
    expect([two.get("a_1111aaaa"), two.get("a_3333cccc")]).toEqual(["claude 1111", "claude 3333"]);
  });

  it("names another Clax's agent with whose Clax it relays from", () => {
    const relayed = [{ handle: "a_1111aaaa", harness: "claude", name: "claude", live: true, via: "Alex's Clax" }];
    expect(agentNames([], relayed).get("a_1111aaaa")).toBe("claude · via Alex's Clax");
  });

  it("names agents by their agent name where they have one, the working record's for one not listed", () => {
    const named = [{ handle: "a_1111aaaa", harness: "claude", name: "summary-writer", live: true }, { handle: "a_2222bbbb", harness: "claude", name: "budget-checker", live: true }];
    const n = agentNames([w({ agent: "a_4444dddd", name: "fact-finder" })], named);
    expect([n.get("a_1111aaaa"), n.get("a_2222bbbb"), n.get("a_4444dddd")]).toEqual(["summary-writer", "budget-checker", "fact-finder"]);
    // Two that share a name (an ended one's, reused) are told apart.
    const dup = agentNames([], [named[0], { handle: "a_5555eeee", harness: "claude", name: "summary-writer", live: false }]);
    expect(dup.get("a_5555eeee")).toBe("summary-writer 5555");
  });

  it("reads the summary for one agent, all yours, some yours, a message, and nobody", () => {
    const names = agentNames([w({})], agents);
    const base = { names, open: 3, idle: [], addressed: null, published: null, rally: false, now };
    expect(summary({ ...base, working: [w({ thread_ids: ["a", "b"] })], mine: new Set(["a", "b"]) }))
      .toEqual({ line1: "@claude working on 2", agent: true, line2: "all yours", elapsed: "0:42" });
    expect(summary({ ...base, working: [w({ thread_ids: ["a", "b"] })], mine: new Set(["a"]) }).line2).toBe("1 yours");
    expect(summary({ ...base, working: [w({ message: "Rebuilding the chart" })], mine: new Set() }).line1).toBe("@claude: Rebuilding the chart");
    expect(summary({ ...base, working: [], mine: new Set(), idle: ["codex"] })).toEqual({ line1: "Nobody working", agent: false, line2: "3 open threads · codex idle", elapsed: null });
    expect(summary({ ...base, working: [], mine: new Set(), idle: ["codex", "pi"] }).line2).toBe("3 open threads · codex, pi idle");
    expect(summary({ ...base, working: [], mine: new Set(), idle: ["codex", "pi", "claude", "x"] }).line2, "past two, the count alone").toBe("3 open threads · 4 agents idle");
    expect(summary({ ...base, working: [], mine: new Set(), addressed: "v5 addressed 3" })).toEqual({ line1: "v5 addressed 3", agent: false, line2: "yours, not looked at yet", elapsed: null });
    expect(summary({ ...base, working: [], mine: new Set(), rally: true }).line2).toBe("3 open threads · rally of 10");
    expect(summary({ ...base, working: [], mine: new Set(), addressed: "v5 addressed 3", rally: true }).line2).toBe("yours, not looked at yet");
    expect(summary({ ...base, working: [], mine: new Set(), published: 3 })).toEqual({ line1: "v3 published", agent: false, line2: "reload to see it", elapsed: null });
    expect(summary({ ...base, working: [], mine: new Set(), published: 4, live: true })).toEqual({ line1: "v4 snapshot taken", agent: false, line2: "reload to see it", elapsed: null });
  });

  it("lists several agents and counts distinct threads", () => {
    const list = [w({ thread_ids: ["a", "b"] }), w({ key: "k2", agent: "a_2222bbbb", harness: "codex", thread_ids: ["b", "c"], started_at: "2026-09-30T10:00:10.000Z" })];
    expect(summary({ working: list, names: agentNames(list, agents), mine: new Set(), open: 3, idle: [], addressed: null, published: null, rally: false, now }).line1).toBe("@codex, @claude working on 3");
    expect(chips(list, agentNames(list, agents))).toEqual(["@codex working on 2", "@claude working on 2"]);
  });

  it("marks a thread and writes the strip", () => {
    const list = [w({ thread_ids: ["t1", "t3"] })];
    const names = agentNames(list, agents);
    expect(threadMarker(list, "t1", names)).toEqual({ text: "@claude is working on it", since: "2026-09-30T10:00:00.000Z" });
    expect(threadMarker(list, "t2", names)).toBeNull();
    const handed = [w({ thread_ids: ["t1", "t3"], background_thread_ids: ["t3"] })];
    expect(threadMarker(handed, "t1", names)?.text).toBe("@claude is working on it");
    expect(threadMarker(handed, "t3", names)?.text).toBe("@claude is working on it in the background");
    expect(stripText(list[0], names, new Map([["t1", 1], ["t3", 3]]), new Set(["t1"]))).toBe("@claude is working on #1 (yours) and #3");
    expect(stripText(w({ thread_ids: ["x", "y", "z", "q"] }), names, new Map(), new Set())).toBe("@claude is working on 4 threads");
  });

  it("gives the top bar's working token its agent, a short label, and the whole sentence with the message", () => {
    const list = [w({ thread_ids: ["t4"], message: "Rebuilding the chart" })];
    const names = agentNames(list, agents);
    const numbers = new Map([["t1", 1], ["t3", 3], ["t4", 4]]);
    expect(barWork([], names, numbers, now)).toBeNull();
    expect(barWork(list, names, numbers, now)).toEqual({ agent: "a_1111aaaa", who: "@claude", label: "on #4", message: "Rebuilding the chart", elapsed: "0:42", text: "@claude working on #4: Rebuilding the chart", others: 0 });
    expect(barWork([w({})], names, numbers, now)).toMatchObject({ label: "", message: null, text: "@claude working" });
    expect(barWork([w({ thread_ids: ["t3", "t1"] })], names, numbers, now), "several threads: the count, the sentence by number").toMatchObject({ label: "on 2", text: "@claude working on #1 and #3" });
    expect(barWork([w({ thread_ids: ["x"] })], names, numbers, now)?.label, "a thread without a number: the count").toBe("on 1");
    // One agent's two records (its background work beside its turn) read as one agent.
    const two = [w({ thread_ids: ["t1"] }), w({ key: "k2", thread_ids: ["t3"], background_thread_ids: ["t3"], started_at: "2026-09-30T10:00:30.000Z", message: "Checking" })];
    expect(barWork(two, names, numbers, now)).toMatchObject({ agent: "a_1111aaaa", label: "on 2", message: "Checking", elapsed: "0:12", others: 0 });
    // Several agents: the newest one's, and how many others work.
    const many = [w({ thread_ids: ["t1", "t3"], message: "Mine" }), w({ key: "k2", agent: "a_2222bbbb", harness: "codex", thread_ids: ["t4"], started_at: "2026-09-30T10:00:10.000Z" })];
    expect(barWork(many, agentNames(many, agents), numbers, now)).toEqual({ agent: "a_2222bbbb", who: "@codex", label: "on #4", message: null, elapsed: "0:32", text: "@codex working on #4", others: 1 });
  });

  it("writes an agent as its handle, keeping what the shell adds after its name, but not the Clax app's or a harness label", () => {
    expect(agentShown("claude")).toBe("@claude");
    expect(agentShown("claude (Sam's)")).toBe("@claude (Sam's)");
    expect(agentShown("claude · via Sam's Clax")).toBe("@claude · via Sam's Clax");
    expect(agentShown("claude 1a2b")).toBe("@claude 1a2b");
    expect(agentShown("Clax", "app")).toBe("Clax");
    expect(agentShown("Claude Code")).toBe("Claude Code");
  });

  it("formats the clock", () => {
    expect([clock("2026-09-30T10:00:00.000Z", now), clock("2026-09-30T08:59:00.000Z", now)]).toEqual(["0:42", "1:01:42"]);
  });
});
