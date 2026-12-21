import { describe, expect, it } from "vitest";
import type { Thread } from "../threads";
import { agentCard, resolveAgent, sessionAge } from "./agent-card-model";
import type { AgentView, Working } from "./working-model";

const ALEX = { public_id: "u_alex", name: "Alex", owner: true };
const SAM = { public_id: "u_sam", name: "Sam", owner: false };
const NOW = new Date("2026-12-20T12:00:00Z");
const agents: AgentView[] = [
  { handle: "a_cl", harness: "claude", live: true, name: "claude", person: ALEX, started_at: "2026-12-20T11:18:00Z", branch: "ux/side-drawer" },
  { handle: "a_sam", harness: "codex", live: true, name: "sam-notes", person: SAM, started_at: "2026-12-20T09:00:00Z" },
  { handle: "a_old", harness: "pi", live: false, name: "pi", person: ALEX, started_at: "2026-12-19T09:00:00Z" },
];
const names = new Map([["a_cl", "claude"], ["a_sam", "sam-notes"], ["a_old", "pi"]]);
const working: Working[] = [{ key: "w1", agent: "a_cl", harness: "claude", message: null, thread_ids: ["t3", "t2"], started_at: "2026-12-20T11:58:48Z", last_heartbeat: "2026-12-20T11:59:50Z" }];
const thread = (id: string, owner: Thread["owner"], status: "open" | "resolved" = "open") => ({ id, status, owner }) as unknown as Thread;
const threads = [
  thread("t2", { handle: "a_cl", name: "claude", person: null, live: true }),
  thread("t3", { handle: "a_cl", name: "claude", person: null, live: true }),
  thread("t4", { handle: "a_cl", name: "claude", person: null, live: true }, "resolved"),
  thread("t5", { handle: "a_sam", name: "sam-notes", person: "u_sam", live: true }),
];
const numbers = new Map([["t2", 2], ["t3", 3], ["t4", 4], ["t5", 5]]);
const base = { agents, names, working, threads, numbers, me: "u_alex", now: NOW };

describe("resolveAgent", () => {
  it("takes a handle, else a shown or agent name with or without its @, ignoring case", () => {
    expect(resolveAgent("a_sam", agents, names)).toBe("a_sam");
    expect(resolveAgent("@Claude", agents, names)).toBe("a_cl");
    expect(resolveAgent("sam-notes", agents, new Map())).toBe("a_sam");
    expect(resolveAgent("nobody", agents, names)).toBeNull();
  });
  it("finds an agent at work that the artifact does not list yet", () => {
    const w: Working[] = [{ ...working[0], agent: "a_new", name: "grok" }];
    expect(resolveAgent("@grok", agents, names, w)).toBe("a_new");
  });
});

describe("sessionAge", () => {
  it("reads minutes, then hours, then days", () => {
    expect(sessionAge("2026-12-20T11:59:30Z", NOW)).toBe("just now");
    expect(sessionAge("2026-12-20T11:18:00Z", NOW)).toBe("42 min");
    expect(sessionAge("2026-12-20T09:55:00Z", NOW)).toBe("2 h 5 min");
    expect(sessionAge("2026-12-20T09:00:00Z", NOW)).toBe("3 h");
    expect(sessionAge("2026-12-19T22:00:00Z", NOW)).toBe("14 h");
    expect(sessionAge("2026-12-16T12:00:00Z", NOW)).toBe("4 d");
    expect(sessionAge("not a time", NOW)).toBeNull();
  });
});

describe("agentCard", () => {
  it("shows the viewer's own agent with its harness, branch, session age, work and open threads", () => {
    expect(agentCard({ ...base, handle: "a_cl" })).toEqual({
      handle: "a_cl", name: "claude", whose: "Your agent", harness: "Claude Code", branch: "ux/side-drawer", session: "42 min", here: true,
      working: { threads: [{ id: "t2", n: 2 }, { id: "t3", n: 3 }], message: null, elapsed: "1:12" },
      owned: [{ id: "t2", n: 2 }, { id: "t3", n: 3 }],
    });
  });
  it("names another person's agent with them, and shows nothing for a branch it was not sent", () => {
    const c = agentCard({ ...base, handle: "a_sam" });
    expect(c).toMatchObject({ whose: "Sam's agent", harness: "Codex", branch: null, session: "3 h", working: null, owned: [{ id: "t5", n: 5 }] });
    expect(agentCard({ ...base, handle: "a_cl", me: "u_sam" })?.whose).toBe("Alex's agent");
  });
  it("gives an ended agent no session age and says it is not here", () => {
    expect(agentCard({ ...base, handle: "a_old" })).toMatchObject({ here: false, session: null, owned: [] });
  });
  it("leaves out what the daemon did not send: no person, no start, another Clax's relay", () => {
    const bare: AgentView[] = [{ handle: "a_x", harness: "claude", live: true }, { handle: "a_rel", harness: "claude", live: true, name: "claude", person: SAM, via: "Sam's Clax" }];
    expect(agentCard({ ...base, agents: bare, names: new Map(), handle: "a_x" })).toMatchObject({ name: "claude", whose: null, session: null, branch: null });
    expect(agentCard({ ...base, agents: bare, names: new Map(), handle: "a_rel" })?.whose).toBe("Via Sam's Clax");
  });
  it("is null for an agent the artifact does not know", () => {
    expect(agentCard({ ...base, handle: "a_none" })).toBeNull();
  });
});
