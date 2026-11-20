import { describe, expect, it } from "vitest";
import type { AnchorResult } from "../../../bridge/src/protocol";
import type { Thread } from "../threads";
import { authorLabel, needsTicking, pageLabel, sidebarSections } from "./sidebar-model";

const t = (id: string, file = "index.html", extra: Partial<Thread> = {}) => ({ id, status: "open", anchor: { file }, sent_to_agent: false, feedback_state: null, ...extra }) as unknown as Thread;
const lost = { found: false, method: null, rect: null } as unknown as AnchorResult;

describe("sidebarSections", () => {
  it("orders attached then elsewhere, sends lost and unheld threads to Detached, and numbers only the attached", () => {
    const s = sidebarSections([t("a"), t("b"), t("c", "about.html"), t("d", "gone.html"), t("e", "index.html", { status: "resolved" } as Partial<Thread>)], { b: lost }, "index.html", f => f !== "gone.html");
    expect(s.open.map(x => x.id)).toEqual(["a", "c"]);
    expect(s.detached.map(x => x.id)).toEqual(["b", "d"]);
    expect(s.resolved.map(x => x.id)).toEqual(["e"]);
    expect([...s.numbers]).toEqual([["a", 1]]);
  });
  it("keeps threads about the whole artifact in Open, unnumbered and never Detached, ahead of those that changed at the same time", () => {
    const whole = (id: string) => ({ ...t(id, ""), anchor: { kind: "artifact", file: "" } }) as unknown as Thread;
    const s = sidebarSections([t("a"), whole("w"), t("c", "about.html")], { w: lost }, "index.html", f => f === "index.html" || f === "about.html");
    expect(s.open.map(x => x.id)).toEqual(["w", "a", "c"]);
    expect(s.detached).toEqual([]);
    expect([...s.numbers]).toEqual([["a", 1]]);
    expect(sidebarSections([whole("w")], {}, "about.html").open.map(x => x.id)).toEqual(["w"]);
  });
  it("puts the thread with the latest activity first in each section, and keeps the pins numbered in page order", () => {
    const at = (created_at: string, ...replies: string[]) => ({ created_at, comments: replies.map(r => ({ created_at: r })) }) as Partial<Thread>;
    const s = sidebarSections([
      t("a", "index.html", at("2026-10-01T00:00:00Z", "2026-10-01T00:00:00Z")),
      t("b", "index.html", at("2026-10-02T00:00:00Z", "2026-10-02T00:00:00Z", "2026-10-09T00:00:00Z")),
      t("c", "about.html", at("2026-10-05T00:00:00Z", "2026-10-05T00:00:00Z")),
      t("d", "index.html", { ...at("2026-10-03T00:00:00Z"), status: "resolved", resolved_at: "2026-10-04T00:00:00Z" } as Partial<Thread>),
      t("e", "index.html", { ...at("2026-10-06T00:00:00Z"), status: "resolved", resolved_at: "2026-10-07T00:00:00Z" } as Partial<Thread>),
    ], {}, "index.html");
    expect(s.open.map(x => x.id)).toEqual(["b", "c", "a"]);
    expect(s.resolved.map(x => x.id)).toEqual(["e", "d"]);
    expect([...s.numbers]).toEqual([["a", 1], ["b", 2]]);
  });
  it("defaults the page to the index when none is given", () => {
    expect(sidebarSections([t("a")], {}, undefined).file).toBe("index.html");
  });
  it("ticks only while an open thread sent to the agent shows elapsed time", () => {
    expect(needsTicking([t("a")])).toBe(false);
    expect(needsTicking([t("a", "index.html", { sent_to_agent: true, feedback_state: { thread_id: "a", state: "sent", tier: null, since: "2026-09-29T00:00:00Z", resends: 0, exhausted: false } } as Partial<Thread>)])).toBe(true);
  });
});

describe("pageLabel", () => {
  it("decodes a percent-encoded page so people can read it", () => {
    expect(pageLabel("?path=src%2Fgraph_mutations.rs&from=2f00")).toBe("?path=src/graph_mutations.rs&from=2f00");
  });
  it("keeps the page as written when it is not valid percent-encoding", () => {
    expect(pageLabel("?q=100%")).toBe("?q=100%");
    expect(pageLabel("about.html")).toBe("about.html");
  });
});

describe("authorLabel", () => {
  const c = { id: "c", thread_id: "t", author_name: "claude", body: "x", created_at: "t" };
  const agent = (person: string | null, person_name: string) =>
    ({ ...c, author_kind: "agent" as const, via_harness: "claude", agent: { name: "clax-web", person, person_name } });
  const owner = { public_id: "u_alex", display_name: "Alex", created_at: "t", owner: true };
  const sam = { public_id: "u_sam", display_name: "Sam", created_at: "t", person: true };
  const lan = { public_id: "u_lan", display_name: "Lan", created_at: "t" };

  it("names an agent's reply by its name, its person and its harness (spec §11)", () => {
    expect(authorLabel(agent(null, "Alex"), owner)).toBe("clax-web (agent, via claude)");
    expect(authorLabel(agent("u_sam", "Sam"), owner)).toBe("clax-web (Sam's agent, via claude)");
    expect(authorLabel(agent("u_sam", "Sam"), sam)).toBe("clax-web (agent, via claude)");
    expect(authorLabel(agent(null, "Alex"), sam)).toBe("clax-web (Alex's agent, via claude)");
    expect(authorLabel(agent(null, "Alex"), lan)).toBe("clax-web (Alex's agent, via claude)");
    expect(authorLabel(agent(null, "Alex"), null)).toBe("clax-web (Alex's agent, via claude)");
    // Names as stored: text, never markup.
    expect(authorLabel(agent("u_sam", "Dr: <b>Who</b>"), owner)).toBe("clax-web (Dr: <b>Who</b>'s agent, via claude)");
  });

  it("keeps the harness for a reply from before agent names, and a person's name", () => {
    expect(authorLabel({ ...c, author_kind: "agent", via_harness: "codex" }, owner)).toBe("codex");
    expect(authorLabel({ ...c, author_kind: "viewer", author_name: "<b>Mia</b>", via_harness: null }, owner)).toBe("<b>Mia</b>");
    expect(authorLabel({ ...c, author_kind: "agent", author_name: "app", via_harness: "app" }, owner)).toBe("Clax");
  });

  it("names ClaxBot's reply as ClaxBot for its person, never as the owner's agent", () => {
    const bot = { ...c, author_kind: "agent" as const, author_name: "ClaxBot (for Sam)", via_harness: null };
    expect(authorLabel(bot, owner)).toBe("ClaxBot (for Sam)");
    expect(authorLabel(bot, sam)).toBe("ClaxBot (for Sam)");
    expect(authorLabel(bot, null)).toBe("ClaxBot (for Sam)");
  });
});
