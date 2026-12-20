import { describe, expect, it } from "vitest";
import type { AgentView } from "./working-model";
import { type Mentionable, agentLabel, findMentions, insertMention, mentionOptions, mentionQuery, mentionables, segments } from "./mention-model";

const any: Mentionable = { kind: "any", name: "agent", detail: "" };
const web: Mentionable = { kind: "agent", name: "web", handle: "s_web", detail: "", live: true };
const web2: Mentionable = { kind: "agent", name: "web-2", handle: "s_web2", detail: "", live: true };
const mia: Mentionable = { kind: "person", name: "Mia Kovač", publicId: "u_m", detail: "" };
const jun: Mentionable = { kind: "person", name: "Jun", publicId: "u_j", detail: "" };
const who = [any, web, web2, mia, jun];
const names = (text: string) => findMentions(text, who).map(m => [text.slice(m.start, m.end), m.who.kind]);

describe("findMentions, as the daemon reads them", () => {
  it("reads @agent, in lower case only, as a word, not inside an address or a longer word", () => {
    expect(names("@agent please")).toEqual([["@agent", "any"]]);
    expect(names("thanks @agent.")).toEqual([["@agent", "any"]]);
    expect(names("(@agent)")).toEqual([["@agent", "any"]]);
    // The daemon matches `@agent` case-sensitively: `@Agent` sends to no one, so it is no mention.
    for (const none of ["@Agent fix this", "(@AGENT)", "me@agent.dev", "@agents", "@agent_x", "@agent-x", "x.@agent", "@agent.x"]) expect(names(none)).toEqual([]);
  });

  it("reads a live agent's whole name in any case at a boundary, a sentence's full stop ending it", () => {
    expect(names("@web please")).toEqual([["@web", "agent"]]);
    expect(names("thanks @WEB.")).toEqual([["@WEB", "agent"]]);
    expect(names("(@web) and @web-2, @web")).toEqual([["@web", "agent"], ["@web-2", "agent"], ["@web", "agent"]]);
    for (const none of ["@web-3", "@webby", "@web_x", "@web.x", "a@web"]) expect(names(none)).toEqual([]);
  });

  it("reads a person's whole display name, spaces and all, followed by an end, a space or punctuation", () => {
    expect(names("ask @mia kovač.")).toEqual([["@mia kovač", "person"]]);
    expect(names("@Jun, look")).toEqual([["@Jun", "person"]]);
    expect(names("@mia alone")).toEqual([]);
    expect(names("@junior")).toEqual([]);
  });

  it("cuts a text into plain runs and mentions, for drawing it", () => {
    expect(segments("hi @web and @Jun!", who).map(s => [s.text, s.mention?.kind ?? null])).toEqual([["hi ", null], ["@web", "agent"], [" and ", null], ["@Jun", "person"], ["!", null]]);
    expect(segments("@nobody here", who)).toEqual([{ text: "@nobody here", mention: null }]);
  });
});

describe("the @ menu", () => {
  it("finds the @ being typed at the caret, and none inside a word", () => {
    expect(mentionQuery("Can you look, @", 15)).toEqual({ at: 14, query: "" });
    expect(mentionQuery("@we", 3)).toEqual({ at: 0, query: "we" });
    expect(mentionQuery("mail me@we", 10)).toBeNull();
    expect(mentionQuery("@web done", 9)).toBeNull();
  });

  it("filters by a name or any word of it, keeping @agent, agents, then people", () => {
    expect(mentionOptions(who, "").map(o => o.name)).toEqual(["agent", "web", "web-2", "Mia Kovač", "Jun"]);
    expect(mentionOptions(who, "w").map(o => o.name)).toEqual(["web", "web-2"]);
    expect(mentionOptions(who, "kov").map(o => o.name)).toEqual(["Mia Kovač"]);
    expect(mentionOptions(who, "2").map(o => o.name)).toEqual(["web-2"]);
  });

  it("completes the @ to the name picked, with a space after it", () => {
    expect(insertMention("Look, @w", 6, 8, web)).toEqual({ text: "Look, @web ", caret: 11 });
    expect(insertMention("@w now", 0, 2, mia)).toEqual({ text: "@Mia Kovač now", caret: 11 });
  });
});

describe("mentionables", () => {
  const agent = (o: Partial<AgentView>): AgentView => ({ handle: "s1", harness: "claude", live: true, name: "web", ...o });
  it("lists @agent, then live named agents (this viewer's first), then people other than this viewer; never ClaxBot", () => {
    const list = mentionables([
      agent({ handle: "s2", name: "sam-notes", person: { public_id: "u_s", name: "Sam", owner: false } as AgentView["person"] }),
      agent({ handle: "s1", name: "web" }),
      agent({ handle: "s3", name: "old", live: false }),
      agent({ handle: "s4", name: null }),
      agent({ handle: "bot", name: "claxbot", builtin: true }),
    ], [{ public_id: "u_me", display_name: "Alex", seen: null }, { public_id: "u_m", display_name: "Mia", seen: null }, { public_id: "u_x", display_name: null, seen: null }], { me: "u_me", working: new Set(["s1"]) });
    expect(list.map(m => `${m.kind}:${m.name}`)).toEqual(["any:agent", "agent:web", "agent:sam-notes", "person:Mia"]);
    expect(list[1].detail).toBe("Your agent · Claude Code · working");
    expect(list[2].detail).toBe("Sam's agent · Claude Code · idle");
  });

  it("lists the agents an @ reaches beyond the artifact after those on it, marked elsewhere, this viewer's first", () => {
    const here = [agent({ handle: "s1", name: "web" })];
    const reach = [
      { handle: null, name: "notes", person: "u_s", live: true },
      { handle: "s1", name: "WEB", person: null, live: true, harness: "claude" },
      { handle: "s5", name: "docs", person: null, live: true, harness: "codex" },
      { handle: "s6", name: "gone", person: null, live: false },
      { handle: "bot", name: "claxbot", person: null, live: true, builtin: true },
      { handle: "s7", name: "Claude Code", person: null, live: true },
    ];
    const list = mentionables(here, [{ public_id: "u_s", display_name: "Sam", seen: null }], { me: "u_me", owner: true, reach });
    expect(list.map(m => `${m.kind}:${m.name}${m.kind === "agent" && m.elsewhere ? " (elsewhere)" : ""}`)).toEqual(["any:agent", "agent:web", "agent:docs (elsewhere)", "agent:notes (elsewhere)", "person:Sam"]);
    expect(list[2]).toMatchObject({ handle: "s5", detail: "Your agent · Codex · not on this artifact" });
    // Another person's agent comes without a handle: its name stands for it.
    expect(list[3]).toMatchObject({ handle: "notes", detail: "Sam's agent · not on this artifact" });
  });

  it("takes the owner's agents as another's for a connected person, and reads their mentions as the daemon routes them", () => {
    const reach = [{ handle: null, name: "web", person: null, live: true }, { handle: "s2", name: "mine", person: "u_me", live: true }];
    const list = mentionables([], [], { me: "u_me", owner: false, reach });
    expect(list.map(m => [m.name, m.detail])).toEqual([["agent", list[0].detail], ["mine", "Your agent · not on this artifact"], ["web", "The owner's agent · not on this artifact"]]);
    expect(findMentions("@web please", list).map(m => m.who.name)).toEqual(["web"]);
    // Without the listing, only the artifact's own agents are named.
    expect(findMentions("@web please", mentionables([], []))).toEqual([]);
  });

  it("writes an agent as its handle when its name has a name's form", () => {
    expect(agentLabel("claude")).toBe("@claude");
    expect(agentLabel("Claude Code")).toBe("Claude Code");
  });
});
