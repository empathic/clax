import { describe, expect, it } from "vitest";
import type { Refused } from "../view/blocked";
import { type BlockedView, NAMED_MAX, blockedNotice } from "./content-security-policy-model";

const ID = "7q3k9mzx2b4t", B = "8r4m0nay3c5v", C = "5z0enzp367xg";
const HOSTED = { id: ID, site: `https://${ID}.sites.example`, shell: "https://clax.example" };
const LOCAL = { id: ID, site: `http://${ID}.localhost:7480`, shell: "http://localhost:7480" };
const view = (v: Partial<BlockedView> = {}): BlockedView => ({ admin: true, unrestricted: false, active: [], waiting: [], ...HOSTED, ...v });
const sites = (...origins: string[]): Refused[] => origins.map(origin => ({ origin, frame: false }));
const frames = (...origins: string[]): Refused[] => origins.map(origin => ({ origin, frame: true }));
const siteOf = (id: string) => `https://${id}.sites.example`;

const ANOTHER = "This clax tried to reach another site, and Clax blocked it.";
const SHELL = "This clax tried to show a Clax address in a frame, and Clax blocked it. A clax shows another clax at that clax's own site, and declares it (frame.sites): ask the agent that made the page to fix this.";
const UNDECLARED = "This clax tried to show another clax, and Clax blocked it. The page must declare that clax by its ID (frame.sites): ask the agent that made the page to do that.";
const WAITS = "This clax tried to show another clax, which waits for your approval. Review it to let it show.";

describe("blockedNotice, of other sites", () => {
  it("tells an administrator how many sites, and names them", () => {
    expect(blockedNotice(sites("https://cdn.example.com"), view())).toEqual({ lines: [{ text: ANOTHER, sites: "https://cdn.example.com" }], actions: ["permissions"] });
    expect(blockedNotice(sites("https://a.example", "wss://b.example"), view())).toEqual({ lines: [{ text: "This clax tried to reach 2 other sites, and Clax blocked it.", sites: "https://a.example, wss://b.example" }], actions: ["permissions"] });
  });
  it("names at most NAMED_MAX and says how many more", () => {
    const origins = Array.from({ length: NAMED_MAX + 4 }, (_, i) => `https://h${i}.example`);
    const [l] = blockedNotice(sites(...origins), view())!.lines;
    expect(l.text).toBe(`This clax tried to reach ${NAMED_MAX + 4} other sites, and Clax blocked it.`);
    expect(l.sites).toBe(`${origins.slice(0, NAMED_MAX).join(", ")}, and 4 more`);
  });
  it("gives anyone else one line, naming no site", () => {
    expect(blockedNotice(sites("https://a.example", "https://b.example"), view({ admin: false }))).toEqual({ lines: [{ text: "This page tried to load from other sites, and Clax blocked it.", sites: null }], actions: [] });
  });
  it("once the clax is served unrestricted, asks an administrator to reload and tells anyone else nothing", () => {
    expect(blockedNotice(sites("https://a.example"), view({ unrestricted: true }))).toEqual({ lines: [{ text: "This clax is now served without Clax's Content Security Policy. Reload to let it reach these sites.", sites: "https://a.example" }], actions: ["reload"] });
    expect(blockedNotice(sites("https://a.example"), view({ admin: false, unrestricted: true }))).toBeNull();
  });
  it("says nothing of nothing", () => {
    expect(blockedNotice([], view())).toBeNull();
    expect(blockedNotice([], view({ admin: false }))).toBeNull();
  });
  it("names once a site both framed and loaded from", () => {
    expect(blockedNotice([...sites("https://a.example"), ...frames("https://a.example")], view())).toEqual({ lines: [{ text: ANOTHER, sites: "https://a.example" }], actions: ["permissions"] });
  });
});

describe("blockedNotice, of a framed clax", () => {
  it.each<[string, Refused[], Partial<BlockedView>, string, string, string[]]>([
    ["Clax's own address", frames("https://clax.example"), {}, SHELL, "https://clax.example", []],
    ["Clax's own address on this machine", frames("http://localhost:7480"), LOCAL, SHELL, "http://localhost:7480", []],
    ["its other loopback name", frames("http://127.0.0.1:7480"), LOCAL, SHELL, "http://127.0.0.1:7480", []],
    ["a clax not declared", frames(siteOf(B)), {}, UNDECLARED, B, []],
    ["a clax not declared, on this machine", frames(`http://${B}.localhost:7480`), LOCAL, UNDECLARED, B, []],
    ["claxen not declared", frames(siteOf(B), siteOf(C)), {}, "This clax tried to show 2 other claxen, and Clax blocked it. The page must declare each of them by its ID (frame.sites): ask the agent that made the page to do that.", `${B}, ${C}`, []],
    ["a clax that waits", frames(siteOf(B)), { waiting: [B] }, WAITS, B, ["review"]],
    ["claxen that wait", frames(siteOf(B), siteOf(C)), { waiting: [C, B] }, "This clax tried to show 2 other claxen, which wait for your approval. Review them to let them show.", `${B}, ${C}`, ["review"]],
    ["a clax approved since", frames(siteOf(B)), { active: [B] }, "This clax may now show another clax. Reload to show it.", B, ["reload"]],
    ["claxen approved since", frames(siteOf(B), siteOf(C)), { active: [B, C] }, "This clax may now show 2 other claxen. Reload to show them.", `${B}, ${C}`, ["reload"]],
  ])("tells an administrator what to do about %s", (_, refused, v, text, named, actions) => {
    expect(blockedNotice(refused, view(v))).toEqual({ lines: [{ text, sites: named }], actions });
  });

  it.each<[string, Refused[], Partial<BlockedView>]>([
    ["a load that is no frame, from Clax's own address", sites("https://clax.example"), {}],
    ["a load that is no frame, from another clax's site", sites(siteOf(B)), {}],
    ["the site domain itself", frames("https://sites.example"), {}],
    ["a name that is no ID", frames("https://www.sites.example"), {}],
    ["a letter no ID has", frames("https://8r4m0nay3c5u.sites.example"), {}],
    ["a name below an ID", frames(`https://a.${B}.sites.example`), {}],
    ["an ID under another domain", frames(`https://${B}.sites.example.evil.example`), {}],
    ["an ID on another port", frames(`https://${B}.sites.example:8443`), {}],
    ["an ID by another scheme", frames(`http://${B}.sites.example`), {}],
    ["another port of this machine", frames("http://localhost:3000"), LOCAL],
  ])("takes %s for another site", (_, refused, v) => {
    expect(blockedNotice(refused, view(v))).toEqual({ lines: [{ text: ANOTHER, sites: refused[0].origin }], actions: ["permissions"] });
  });

  it("says each thing that happened, first what the administrator can act on", () => {
    const refused = [...frames("https://clax.example", siteOf(C)), ...sites("https://cdn.example.com"), ...frames(siteOf(B))];
    expect(blockedNotice(refused, view({ waiting: [B] }))).toEqual({
      lines: [{ text: WAITS, sites: B }, { text: ANOTHER, sites: "https://cdn.example.com" }, { text: UNDECLARED, sites: C }, { text: SHELL, sites: "https://clax.example" }],
      actions: ["review", "permissions"],
    });
  });

  it.each<[string, Refused[], string]>([
    ["Clax's own address", frames("https://clax.example"), "This page tried to show a Clax address in a frame, and Clax blocked it."],
    ["another clax", frames(siteOf(B)), "This page tried to show another clax, and Clax blocked it."],
    ["both", frames("https://clax.example", siteOf(B)), "This page tried to show another clax, and Clax blocked it."],
    ["another clax, and other sites", [...sites("https://a.example"), ...frames(siteOf(B))], "This page tried to show another clax and to load from other sites, and Clax blocked both."],
    ["Clax's own address, and other sites", [...sites("https://a.example"), ...frames("https://clax.example")], "This page tried to show a Clax address in a frame and to load from other sites, and Clax blocked both."],
  ])("gives anyone else one line for %s", (_, refused, text) => {
    expect(blockedNotice(refused, view({ admin: false }))).toEqual({ lines: [{ text, sites: null }], actions: [] });
  });
  it("tells anyone else nothing of a clax approved since", () => {
    expect(blockedNotice(frames(siteOf(B)), view({ admin: false, active: [B] }))).toBeNull();
  });

  it("once the clax is served unrestricted, asks to reload for another clax, and still says what to do about Clax's own address", () => {
    const reload = { text: "This clax is now served without Clax's Content Security Policy. Reload to let it reach these sites.", sites: siteOf(B) };
    expect(blockedNotice(frames(siteOf(B)), view({ unrestricted: true }))).toEqual({ lines: [reload], actions: ["reload"] });
    expect(blockedNotice(frames("https://clax.example", siteOf(B)), view({ unrestricted: true }))).toEqual({ lines: [reload, { text: SHELL, sites: "https://clax.example" }], actions: ["reload"] });
    expect(blockedNotice(frames("https://clax.example"), view({ unrestricted: true, admin: false }))).toBeNull();
  });
});
