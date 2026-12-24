import { describe, expect, it } from "vitest";
import type { Connection, HostedMe } from "./api";
import { connectionsOf, GITHUB, handleHint, labelList, signInHref } from "./connections";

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

  it("carries a handle connection's hint, trimmed, without a leading @, encoded", () => {
    expect(signInHref(bluesky, "/device?code=AB", "  @alice.bsky.social ")).toBe("/auth/bluesky?next=%2Fdevice%3Fcode%3DAB&hint=alice.bsky.social");
    expect(signInHref(bluesky, null, "did:plc:ab&c=d")).toBe("/auth/bluesky?hint=did%3Aplc%3Aab%26c%3Dd");
  });

  it("omits an empty hint, and any hint for a connection that takes none", () => {
    expect(signInHref(bluesky, "/x", "")).toBe("/auth/bluesky?next=%2Fx");
    expect(signInHref(bluesky, null, " @ ")).toBe("/auth/bluesky");
    expect(signInHref(bluesky, null)).toBe("/auth/bluesky");
    expect(signInHref(GITHUB, null, "octo")).toBe("/auth/github");
  });

  it("takes a hint as typed", () => {
    expect(handleHint(" @@x ")).toBe("@x");
    expect(handleHint(null)).toBe("");
  });
});
