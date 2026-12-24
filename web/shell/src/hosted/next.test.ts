import { describe, expect, it } from "vitest";
import { loopbackReturn, safeNext } from "./next";

const origin = "https://clax.example";

describe("safeNext", () => {
  it("keeps a path on this origin, query and all", () => {
    const back = "/site-signin?host=abc.clax.run&next=%2Fp%3Fq%3D1&state=s1";
    expect(safeNext(back, origin)).toBe(back);
    expect(safeNext("/a/7q3k9mzx2b4t", origin)).toBe("/a/7q3k9mzx2b4t");
    expect(safeNext("/", origin)).toBe("/");
    // The approval page's own way back through a sign-in, with the page it opens nested.
    const device = `/device?code=WXYZ-4821&next=${encodeURIComponent("/a/7q3k9mzx2b4t?thread=t1#c2")}`;
    expect(safeNext(device, origin)).toBe(device);
  });

  it("refuses every form that could leave the origin, and an absent one", () => {
    for (const raw of [
      null, undefined, "",
      "https://evil.example/", "http:/evil.example", "javascript:alert(1)", "evil.example",
      "//evil.example/x", "///evil.example", "/\\evil.example", "\\\\evil.example", "/x\\y",
      "/\tevil", "/\nevil", "/\u0000", "/café",
      `/${"a".repeat(2048)}`,
    ]) expect(safeNext(raw, origin), JSON.stringify(raw)).toBeNull();
  });
});

describe("safeNext and the sign-in routes", () => {
  it("refuses every form of a route that starts or finishes a sign-in", () => {
    for (const raw of [
      "/auth/bluesky?hint=did:plc:mallory", "/auth/github", "/auth/bluesky/callback?code=c", "/auth", "/auth/",
      "/x/../auth/bluesky?hint=m.example", "/./auth/bluesky", "/%61uth/bluesky", "/auth%2Fbluesky", "/%2e%2e/auth/bluesky",
    ]) expect(safeNext(raw, origin), raw).toBeNull();
  });

  it("keeps a path that only names one", () => {
    for (const raw of ["/authors", "/a/auth", "/signin?next=%2Fauth%2Fbluesky", "/device?code=AB&next=%2Fauth%2Fgithub"]) expect(safeNext(raw, origin), raw).toBe(raw);
  });
});

describe("loopbackReturn", () => {
  it("accepts only this machine's http pages, normalised", () => {
    for (const [raw, out] of [
      ["http://[::1]:1/p", "http://[::1]:1/p"],
      ["HTTP://LOCALHOST/", "http://localhost/"],
      ["http://localhost", "http://localhost/"],
      ["http://127.0.0.1:7480/a/x?publish=1", "http://127.0.0.1:7480/a/x?publish=1"],
    ]) expect(loopbackReturn(raw), raw).toBe(out);
  });

  it("refuses everything else", () => {
    const long = `http://localhost/${"a".repeat(2049 - 17)}`;
    expect(long.length).toBe(2049);
    for (const raw of ["http://user@localhost/", "http://localhost/#x", "http://localhost.evil.example/", "https://localhost/", long, "", null, undefined]) {
      expect(loopbackReturn(raw), String(raw)).toBeNull();
    }
  });
});
