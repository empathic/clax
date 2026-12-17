import { describe, expect, it } from "vitest";
import { personLine, roster, stateFor, viewingLabel } from "./presence-model";

describe("presence-model", () => {
  it("is here while visible and active, away when hidden or idle 5 minutes", () => {
    expect([stateFor(true, 1000), stateFor(false, 0), stateFor(true, 5 * 60_000)]).toEqual(["here", "away", "away"]);
  });
  it("reads a person's line", () => {
    const now = new Date("2026-09-30T10:03:00Z");
    expect(personLine({ public_id: "u", display_name: "Mia", state: "here", where: "«p95 chart»", since: "x" }, now)).toBe("here, looking at «p95 chart»");
    expect(personLine({ public_id: "u", display_name: "Mia", state: "here", where: null, since: "x" }, now)).toBe("here");
    expect(personLine({ public_id: "u", display_name: "Jun", state: "gone", where: null, since: "2026-09-30T10:00:00Z" }, now)).toBe("last here 3 min ago");
  });
  it("lists present viewers who never commented, and no gone ones", () => {
    const p = (id: string, state: "here" | "away" | "gone") => ({ public_id: id, display_name: id, state, where: null, since: "x" });
    expect(roster([], [p("u_a", "here"), p("u_b", "away")]).map(x => x.public_id)).toEqual(["u_a", "u_b"]);
    expect(roster([{ public_id: "u_a", display_name: "A", seen: 2 }], [p("u_a", "here"), p("u_c", "gone")])).toEqual([{ public_id: "u_a", display_name: "A", seen: 2 }]);
  });
  it("lists the viewer before presence says they are here, and once", () => {
    const p = (id: string) => ({ public_id: id, display_name: id, state: "here" as const, where: null, since: "x" });
    const me = { public_id: "u_me", display_name: null };
    expect(roster([], [], me)).toEqual([{ public_id: "u_me", display_name: null, seen: null }]);
    expect(roster([], [p("u_me")], me).map(x => x.public_id)).toEqual(["u_me"]);
    expect(roster([{ public_id: "u_me", display_name: "Me", seen: 1 }], [], me)).toEqual([{ public_id: "u_me", display_name: "Me", seen: 1 }]);
    expect(roster([], [p("u_a")], me).map(x => x.public_id)).toEqual(["u_a", "u_me"]);
  });
});

describe("viewingLabel", () => {
  it("counts everyone viewing once more than the viewer is", () => {
    expect(viewingLabel(null)).toBeNull();
    expect(viewingLabel(1)).toBeNull();
    expect(viewingLabel(7)).toBe("7 viewing");
  });
});
