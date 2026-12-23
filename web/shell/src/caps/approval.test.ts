import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api";
import { TITLE_SHOWN_MAX, approveCapabilities, barText, claxName, claxTitles, pendingItems } from "./approval";

const SHA = "a".repeat(64);

describe("the approval bar's copy", () => {
  it("the bar names the version and what it asks for", () => {
    expect(barText({ version: 4, capabilities: ["net", "sample"], hosts: ["api.example.com"], declaration_sha256: SHA }))
      .toBe("v4 asks for: the internet (api.example.com), Claude");
    // New hosts on an approved net, and a first declaration.
    expect(barText({ version: 2, capabilities: [], hosts: ["b.example.com"], declaration_sha256: SHA })).toBe("v2 asks for: the internet (b.example.com)");
    expect(barText({ version: 1, capabilities: ["shell", "account"], hosts: [], declaration_sha256: SHA })).toBe("v1 asks for: Clax's controls, sign-in");
  });

  it("a \"*\" host is named any site, and approving it is said to reach any site", () => {
    const p = { version: 3, capabilities: ["net"], hosts: ["*"], declaration_sha256: SHA };
    expect(barText(p)).toBe("v3 asks for: the internet (any site)");
    expect(pendingItems(p)[0].detail).toBe("Fetch from any site on the internet, through Clax.");
    expect(pendingItems(p, false)[0].detail).toBe("Fetch from any site on the internet, through Clax. The owner is asked at the page's first request.");
  });

  it("claxen waiting in frame.sites are named with their IDs, last", () => {
    expect(barText({ version: 3, capabilities: [], hosts: [], frames: ["8r4m0nay3c5v", "7q3k9mzx2b4t"], declaration_sha256: SHA }))
      .toBe("v3 asks for: other claxen (8r4m0nay3c5v, 7q3k9mzx2b4t)");
    expect(pendingItems({ version: 3, capabilities: ["sample"], hosts: ["a.example.com"], frames: ["8r4m0nay3c5v"], declaration_sha256: SHA }).map(i => i.label))
      .toEqual(["the internet (a.example.com)", "Claude", "other claxen (8r4m0nay3c5v)"]);
  });

  it("a clax waiting to be framed is named by its title where it is known, in quotes, else by its ID", () => {
    const titles = new Map([["8r4m0nay3c5v", "Budget"]]);
    const p = { version: 3, capabilities: [], hosts: [], frames: ["8r4m0nay3c5v", "7q3k9mzx2b4t"], declaration_sha256: SHA };
    expect(barText(p, titles)).toBe("v3 asks for: other claxen (“Budget” (8r4m0nay3c5v), 7q3k9mzx2b4t)");
    expect(pendingItems(p, true, titles)[0].detail).toBe("Show these claxen inside this page, each as its own site.");
  });

  it("a title never stands alone: its ID is beside it, it cannot imitate the list, and a long one is cut", () => {
    const [B, C] = ["8r4m0nay3c5v", "7q3k9mzx2b4t"];
    // A title written to read as two entries, the first with a borrowed ID:
    // its quotes, brackets, comma and the ID it spells are gone.
    const forged = new Map([[B, "Budget” (2b4t7q3k9mzx), “Calendar"]]);
    const name = claxName(B, forged);
    expect(name).toBe(`“Budget' … 'Calendar” (${B})`);
    expect(name.match(/[“”(),]/g)).toEqual(["“", "”", "(", ")"]);
    expect(name.endsWith(`” (${B})`)).toBe(true);
    // Other brackets and commas, full-width ones too, and an ID-shaped run between them.
    expect(claxName(B, new Map([[B, "A［2b4t7q3k9mzx］，B〔x〕<y>{z}"]]))).toBe(`“A … B x y z” (${B})`);
    // A word as long as an ID, or a run of the alphabet inside a longer word, stays.
    expect(claxName(B, new Map([[B, "Strengthened plans 2026-q4"]]))).toBe(`“Strengthened plans 2026-q4” (${B})`);
    expect(claxName(B, new Map([[B, "abcdefghjkmnp"]]))).toBe(`“abcdefghjkmnp” (${B})`);
    // A title that is only an ID is named by the clax's own ID, after an elision.
    expect(claxName(B, new Map([[B, C]]))).toBe(`“…” (${B})`);
    const listed = pendingItems({ version: 1, capabilities: [], hosts: [], frames: [B], declaration_sha256: SHA }, true, forged)[0].label;
    expect(listed).toBe(`other claxen (“Budget' … 'Calendar” (${B}))`);
    expect(listed.match(/[0-9a-hjkmnp-tv-z]{12}/g)).toEqual([B]);
    // Every titled clax carries its ID, whole, in each list it is named in.
    const titles = new Map([[B, "Budget"], [C, "x".repeat(200)]]);
    const label = pendingItems({ version: 1, capabilities: [], hosts: [], frames: [B, C], declaration_sha256: SHA }, true, titles)[0].label;
    expect(label).toBe(`other claxen (“Budget” (${B}), “${"x".repeat(TITLE_SHOWN_MAX - 1)}…” (${C}))`);
    // Direction marks and line breaks cannot reorder or hide the ID.
    expect(claxName(B, new Map([[B, "a\u202Eb\nc"]]))).toBe(`“a b c” (${B})`);
    expect(claxName(B, new Map([[B, " \u200F "]]))).toBe(B);
  });

  it("each item says what approving lets the page do", () => {
    expect(pendingItems({ version: 1, capabilities: ["sample"], hosts: [], declaration_sha256: SHA })[0].detail)
      .toBe("Ask Claude, paid for by this machine's Anthropic API key, within a daily spending cap.");
  });
});

describe("who approves", () => {
  it("the owner's approval lets the page reach its hosts; a member's leaves the owner to be asked at the first request", () => {
    const p = { version: 1, capabilities: ["net", "sample"], hosts: ["a.example.com"], declaration_sha256: SHA };
    const asOwner = pendingItems(p).map(i => i.detail);
    expect(asOwner).toEqual(["Fetch from the hosts listed, through Clax.", "Ask Claude, paid for by this machine's Anthropic API key, within a daily spending cap."]);
    const asMember = pendingItems(p, false).map(i => i.detail);
    expect(asMember[0]).toBe("Fetch from the hosts listed, through Clax. The owner is asked at the page's first request.");
    expect(asMember[1]).toContain("The owner is asked at the page's first request.");
    expect(pendingItems({ ...p, capabilities: ["shell"], hosts: [] }, false)[0].detail).toBe(pendingItems({ ...p, capabilities: ["shell"], hosts: [] })[0].detail);
  });
});

describe("claxTitles", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("reads each clax once and leaves out one it does not list or cannot read", async () => {
    const urls: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      urls.push(url);
      if (url.endsWith("=8r4m0nay3c5v")) return new Response(JSON.stringify({ artifacts: [{ id: "8r4m0nay3c5v", title: "Budget" }] }));
      if (url.endsWith("=7q3k9mzx2b4t")) return new Response(JSON.stringify({ artifacts: [] }));
      return new Response(JSON.stringify({ error: { code: "internal", message: "no" } }), { status: 500 });
    }));
    const t = await claxTitles(["8r4m0nay3c5v", "7q3k9mzx2b4t", "8r4m0nay3c5v", "2b4t7q3k9mzx"]);
    expect([...t]).toEqual([["8r4m0nay3c5v", "Budget"]]);
    expect(urls.sort()).toEqual(["/api/artifacts?artifact=2b4t7q3k9mzx", "/api/artifacts?artifact=7q3k9mzx2b4t", "/api/artifacts?artifact=8r4m0nay3c5v"]);
  });
});

describe("approveCapabilities", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("puts the version and the declaration's digest, with the token", async () => {
    const calls: { url: string; init?: RequestInit }[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      calls.push({ url, init });
      return url === "/api/token" ? new Response(JSON.stringify({ token: "tk" })) : new Response("{}");
    }));
    await approveCapabilities("a1", 3, SHA);
    const put = calls.find(c => c.url === "/api/artifacts/a1/capability-approval")!;
    expect(put.init?.method).toBe("PUT");
    expect(JSON.parse(String(put.init?.body))).toEqual({ version: 3, declaration_sha256: SHA });
  });

  it("names the waiting frame sites the person was shown, and those alone", async () => {
    const bodies: unknown[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url !== "/api/token") bodies.push(JSON.parse(String(init?.body)));
      return url === "/api/token" ? new Response(JSON.stringify({ token: "tk" })) : new Response("{}");
    }));
    await approveCapabilities("a1", 3, SHA, ["8r4m0nay3c5v", "7q3k9mzx2b4t"]);
    expect(bodies).toEqual([{ version: 3, declaration_sha256: SHA, frames: ["8r4m0nay3c5v", "7q3k9mzx2b4t"] }]);
  });

  it("rejects with the refusal's status and code", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url: string) => url === "/api/token"
      ? new Response(JSON.stringify({ token: "tk" }))
      : new Response(JSON.stringify({ error: { code: "stale_version", message: "newer", current: 5 } }), { status: 409 })));
    const e = await approveCapabilities("a1", 3, SHA).catch(x => x);
    expect(e).toBeInstanceOf(ApiError);
    expect(e).toMatchObject({ status: 409, code: "stale_version" });
  });
});
