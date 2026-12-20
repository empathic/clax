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
  it("reads @agent as a word, not inside an address or a longer word", () => {
    expect(names("@agent please")).toEqual([["@agent", "any"]]);
    expect(names("thanks @agent.")).toEqual([["@agent", "any"]]);
    expect(names("(@AGENT)")).toEqual([["@AGENT", "any"]]);
    for (const none of ["me@agent.dev", "@agents", "@agent_x", "@agent-x", "x.@agent", "@agent.x"]) expect(names(none)).toEqual([]);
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

  it("writes an agent as its handle when its name has a name's form", () => {
    expect(agentLabel("claude")).toBe("@claude");
    expect(agentLabel("Claude Code")).toBe("Claude Code");
  });
});
