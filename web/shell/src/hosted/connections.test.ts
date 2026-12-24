import { describe, expect, it } from "vitest";
import type { Connection, HostedMe } from "./api";
import { connectionsOf, GITHUB, handleHint, labelList, signInFields, signInHref } from "./connections";

const base: HostedMe = { origin: "https://clax.example", setup_open: false, signed_in: false, member: false, person: null };
const bluesky: Connection = { id: "bluesky", protocol: "atproto", label: "Bluesky", needs_handle: true };

describe("the connections a server offers", () => {
  it("are its connections, in its order, when it lists them", () => {
    expect(connectionsOf({ ...base, github: true, connections: [bluesky, GITHUB] })).toEqual([bluesky, GITHUB]);
    expect(connectionsOf({ ...base, github: true, connections: [] }), "a list wins over the old flag").toEqual([]);
  });

  it("are GitHub alone from an older server's github: true, else none", () => {
    expect(connectionsOf({ ...base, github: true })).toEqual([{ id: "github", protocol: "github", label: "GitHub", needs_handle: false }]);
    expect(connectionsOf({ ...base, github: false })).toEqual([]);
    expect(connectionsOf(base)).toEqual([]);
    expect(connectionsOf(null)).toEqual([]);
  });

  it("read as a list of their labels", () => {
    expect(labelList([])).toBe("");
    expect(labelList([GITHUB])).toBe("GitHub");
    expect(labelList([GITHUB, bluesky])).toBe("GitHub or Bluesky");
    expect(labelList([GITHUB, bluesky, { ...GITHUB, id: "acme", label: "Acme" }])).toBe("GitHub, Bluesky or Acme");
  });
});

describe("where a sign-in starts", () => {
  it("is /auth/{id}, with next when there is one", () => {
    expect(signInHref(GITHUB, null)).toBe("/auth/github");
    expect(signInHref(GITHUB, "/a/x?y=1&z")).toBe("/auth/github?next=%2Fa%2Fx%3Fy%3D1%26z");
    expect(signInHref({ ...GITHUB, id: "acme okta" }, null)).toBe("/auth/acme%20okta");
  });

  it("is posted the handle, trimmed, without a leading @, and next", () => {
    expect(signInHref(bluesky, null)).toBe("/auth/bluesky");
    expect(signInFields("  @alice.bsky.social ", "/device?code=AB")).toEqual([["hint", "alice.bsky.social"], ["next", "/device?code=AB"]]);
    expect(signInFields("did:plc:ab&c=d", null)).toEqual([["hint", "did:plc:ab&c=d"]]);
  });

  it("is posted no empty handle, and no next when there is none", () => {
    expect(signInFields("", "/x")).toEqual([["next", "/x"]]);
    expect(signInFields(" @ ", null)).toEqual([]);
    expect(signInFields(undefined, null)).toEqual([]);
  });

  it("takes a hint as typed", () => {
    expect(handleHint(" @@x ")).toBe("@x");
    expect(handleHint(null)).toBe("");
  });
});
