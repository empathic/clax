import { afterEach, describe, expect, it, vi } from "vitest";
import { type Component, flushSync, mount, unmount } from "svelte";
import type { FileMeta, Version } from "../api";
import type { StreamEvent } from "../stream";
import { settled } from "../test/settled";
import { HASH1, currentPack, olderPack, packsAnswer } from "../test/packs";
import InspectChecks from "./InspectChecks.svelte";
import InspectDeclares from "./InspectDeclares.svelte";
import InspectFiles from "./InspectFiles.svelte";

vi.mock("../api", async orig => ({ ...(await orig<typeof import("../api")>()), getToken: () => Promise.resolve("tk") }));

const ID = "7q3k9mzx2b4t";
const mounted: (() => void)[] = [];
afterEach(() => { for (const u of mounted.splice(0)) u(); document.body.replaceChildren(); vi.unstubAllGlobals(); });

function serve(routes: Record<string, () => Response>) {
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    asked.push(url);
    const r = routes[url];
    return r ? r() : new Response(JSON.stringify({ error: { code: "not_found", message: "no" } }), { status: 404 });
  }));
  return asked;
}
const json = (v: unknown) => () => new Response(JSON.stringify(v));

function show(c: unknown, props: Record<string, unknown>): HTMLElement {
  const target = document.createElement("div");
  document.body.append(target);
  const m = mount(c as Component<Record<string, unknown>>, { target, props });
  mounted.push(() => unmount(m));
  flushSync();
  return target;
}

describe("Declares", () => {
  it("shows each pack: hash, version, current or still used, tests, needs, operations, agents, skills and files", async () => {
    const asked = serve({
      [`/api/artifacts/${ID}/permissions`]: json({ declared: { bot: {} }, in_force: { bot: {} }, pending: null }),
      [`/api/artifacts/${ID}/packs`]: json(packsAnswer([
        currentPack({ tests: { build: "b", status: "failed", passed: 1, total: 2, binds: false, why: "tests_failed" }, depends_on: [{ name: "notes", hash: HASH1, operations: ["notes.list"] }], agents: [{ name: "groomer", words_by: { version: 4, kind: "claxbot", run: "01JBOTRUN" } }] }),
        olderPack(),
      ])),
    });
    const onOpen = vi.fn();
    const el = show(InspectDeclares, { id: ID, onOpen });
    await vi.waitFor(() => expect(el.querySelectorAll("li[data-pack]").length).toBe(2));
    expect(asked).toContain(`/api/artifacts/${ID}/packs`);
    expect(asked.some(u => u.includes("pack-approvals"))).toBe(false);

    const [cur, old] = [...el.querySelectorAll<HTMLElement>("li[data-pack]")];
    expect(cur.querySelector(".ipn")!.textContent).toContain("sha256:222222222222");
    expect(cur.querySelector(".ipn")!.textContent).toContain("v4");
    expect(cur.querySelector("[data-use]")!.textContent).toBe("Current");
    expect(cur.querySelector("[data-tests]")!.textContent).toBe("Its tests fail on this build of Clax (1 of 2 pass).");
    expect(cur.querySelector("[data-binds]")!.textContent).toBe("New ClaxBot runs leave it out: its tests failed here.");
    expect(cur.querySelector("[aria-label=Needs]")!.textContent).toContain("Reads the collections cards and columns");
    expect([...cur.querySelectorAll("[data-op]")].map(o => o.getAttribute("data-op"))).toEqual(["board.cards", "board.move", "board.selection"]);
    expect(cur.querySelector("[data-op='board.selection']")!.textContent).toContain("answered by the open page");
    expect(cur.querySelector("[data-dep]")!.textContent).toBe("Calls “notes” (notes.list) at sha256:111111111111");
    const agent = cur.querySelector("[data-agent=groomer]")!;
    expect(agent.textContent).toContain("quick tier; may call board.cards, board.move");
    expect(agent.querySelector("pre")!.textContent).toBe("You groom the board.");
    expect(agent.querySelector("[data-words-by=claxbot]")!.textContent).toBe("Its words were last written by a ClaxBot run (01JBOTRUN) in v4, not published by a person.");
    expect(agent.querySelector("[data-start]")!.textContent).toBe("Started only by whoever answers for this clax");
    expect(cur.querySelector("[data-skill=wip-limits]")!.textContent).toContain("About board.move, board.cards");
    expect([...cur.querySelectorAll("[data-file]")].map(f => f.getAttribute("data-file")))
      .toEqual(["agents/groomer.json", "agents/groomer.txt", "skills/wip-limits.json", "skills/wip-limits.md", "surface.d.ts", "lib.js", "pack.json"]);

    // An older version's pack: how many running runs use it, and its files; nothing of what only the current one has.
    expect(old.querySelector("[data-use]")!.textContent).toBe("Still used by 2 running runs");
    expect(old.querySelector(".ipn")!.textContent).toContain("v3");
    expect(old.querySelector("[aria-label=Operations]")).toBeNull();
    // A file opens in Files at the version that carries it.
    old.querySelector<HTMLAnchorElement>("[data-file='pack.json'] a")!.click();
    expect(onOpen).toHaveBeenCalledWith(3, "packs/board/pack.json");

    // A pack asks nobody for anything: nothing about it speaks of approval.
    expect(el.querySelector("[aria-label=Packs]")!.textContent).not.toMatch(/approv|in force|waiting|serving|withdrawn/i);
  });

  it("shows an author's text as text, never as markup", async () => {
    serve({
      [`/api/artifacts/${ID}/permissions`]: () => new Response("{}", { status: 403 }),
      [`/api/artifacts/${ID}/packs`]: json(packsAnswer([currentPack({ name: "<b>board</b>", files: { "agents/a.json": '{"words":"<img src=x>‮"}' } })])),
    });
    const el = show(InspectDeclares, { id: ID, onOpen: vi.fn() });
    await vi.waitFor(() => expect(el.querySelector("li[data-pack]")).not.toBeNull());
    expect(el.querySelector("b, img")).toBeNull();
    expect(el.querySelector(".ipn strong")!.textContent).toBe("<b>board</b>");
    expect(el.querySelector("[data-agent=a] pre")!.textContent).toBe("<img src=x>⟨U+202E⟩");
  });

  it("shows nothing of what the viewer may not read", async () => {
    serve({});
    const el = show(InspectDeclares, { id: ID, onOpen: vi.fn() });
    await vi.waitFor(() => expect(el.textContent).toContain("Nothing to show here."));
  });
});

describe("Files compared with another version", () => {
  const v = (n: number, files: Record<string, { size: number; sha256: string }>): Version =>
    ({ artifact_id: ID, n, label: null, created_at: "2026-12-01T00:00:00Z", files: Object.fromEntries(Object.entries(files).map(([p, m]) => [p, { content_type: "text/plain", ...m }])) }) as Version;
  const versions = [
    v(2, { "a.txt": { size: 4, sha256: "2a" }, "new.txt": { size: 3, sha256: "n" } }),
    v(1, { "a.txt": { size: 4, sha256: "1a" }, "gone.txt": { size: 3, sha256: "g" } }),
  ];
  const file = (n: number, p: string) => `/api/artifacts/${ID}/versions/${n}/files/${p}`;
  const props = (over: Record<string, unknown>) => ({ id: ID, versions, current: 2, version: null, compare: 1, file: null, onFile: vi.fn(), onVersion: vi.fn(), onCompare: vi.fn(), ...over });

  it("lists both versions' files, each marked as what became of it", () => {
    serve({});
    const el = show(InspectFiles, props({}));
    const marks = Object.fromEntries([...el.querySelectorAll<HTMLElement>(".ifile")].map(b => [b.title, b.getAttribute("data-change")]));
    expect(marks).toEqual({ "a.txt": "changed", "gone.txt": "removed", "new.txt": "added" });
    expect(el.querySelector(".icount")!.textContent).toContain("from v1 to v2");
  });

  it("shows the open file as a line diff between the two, its text as text", async () => {
    serve({ [file(1, "a.txt")]: () => new Response("one\ntwo\n"), [file(2, "a.txt")]: () => new Response("one\n<b>2</b>\n") });
    const el = show(InspectFiles, props({ file: "a.txt" }));
    await vi.waitFor(() => expect(el.querySelector("[aria-label=Changes]")).not.toBeNull());
    expect([...el.querySelectorAll(".idiff span")].map(s => s.textContent)).toEqual(["  one", "- two", "+ <b>2</b>"]);
    expect(el.querySelector(".idiff b")).toBeNull();
    expect(el.querySelector("[data-compare]")!.textContent).toContain("From v1 to v2.");
  });

  it("shows a file only one side has as all removed or all added", async () => {
    serve({ [file(1, "gone.txt")]: () => new Response("bye") });
    const el = show(InspectFiles, props({ file: "gone.txt" }));
    await vi.waitFor(() => expect(el.querySelector("[aria-label=Changes]")).not.toBeNull());
    expect([...el.querySelectorAll(".idiff span")].map(s => s.textContent)).toEqual(["- bye"]);
    expect(el.querySelector("[data-compare]")!.getAttribute("data-compare")).toBe("removed");
  });

  it("offers every other version to compare with, and none", () => {
    serve({});
    const onCompare = vi.fn();
    const el = show(InspectFiles, props({ compare: null, onCompare }));
    const select = el.querySelectorAll("select")[1];
    expect([...select.options].map(o => o.value)).toEqual(["", "1"]);
    select.value = "1";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    expect(onCompare).toHaveBeenCalledWith(1);
  });
});

describe("Checks, a proposed version open", () => {
  const meta = (o: Partial<FileMeta>): FileMeta => ({ content_type: "text/plain", size: 4, sha256: "x", ...o }) as FileMeta;
  const base = { artifact_id: ID, n: 1, label: null, created_at: "2026-12-01T00:00:00Z", files: {
    "index.html": meta({ content_type: "text/html", sha256: "i" }),
    "packs/board/lib.js": meta({ content_type: "text/javascript", sha256: "l1" }),
    "logo.png": meta({ content_type: "image/png", sha256: "p1" }),
  } } as Version;
  const url = `/api/artifacts/${ID}/candidates/c1`;
  const full = (o: Record<string, unknown>) => ({
    id: "c1", state: "checking", base: 1, version_n: null, reason: null, person: "u_ada", created_at: "2026-12-03T10:00:00Z", settled_at: null,
    url, checks_done: 0, checks_total: 1, files_kept: true, checks: [], carried: [], detail: null, ...o,
  });
  const props = (over: Record<string, unknown>) => ({ id: ID, versions: [base], current: 1, candidate: "c1", file: null, onCandidate: vi.fn(), onFile: vi.fn(), ...over });
  const routes = (c: unknown, more: Record<string, () => Response> = {}) => ({
    [`/api/artifacts/${ID}/candidates`]: json({ candidates: [] }),
    [`/api/artifacts/${ID}/versions/1/checks`]: json({ checks: [] }),
    [url]: json({ candidate: c }),
    ...more,
  });
  const row = (el: HTMLElement, path: string) => [...el.querySelectorAll<HTMLElement>(".icfile")].find(r => r.querySelector("button")!.textContent === path)!;

  it("says files are withheld, and never calls a base file the reader may not see in it removed", async () => {
    // The proposer's change to lib.js is withheld from this reader.
    serve(routes(full({ files: { "index.html": base.files["index.html"], "logo.png": base.files["logo.png"] }, files_withheld: 1 })));
    const el = show(InspectChecks, props({}));
    await vi.waitFor(() => expect(el.querySelectorAll(".icfile").length).toBe(3));
    const lib = row(el, "packs/board/lib.js");
    expect(lib.querySelector("small")!.textContent).toMatch(/^withheld or removed · /);
    expect(lib.querySelector("button")!.disabled).toBe(true);
    expect(el.querySelector("[data-withheld]")!.textContent).toBe("1 file of it is withheld from you.");
  });

  it("calls a base file the candidate does not carry removed when nothing is withheld", async () => {
    serve(routes(full({ files: { "index.html": base.files["index.html"], "logo.png": base.files["logo.png"] } })));
    const el = show(InspectChecks, props({}));
    await vi.waitFor(() => expect(el.querySelectorAll(".icfile").length).toBe(3));
    expect(row(el, "packs/board/lib.js").querySelector("small")!.textContent).toMatch(/^removed · /);
    expect(el.querySelector("[data-withheld]")).toBeNull();
  });

  it("shows the diff's text with each control character by its code point", async () => {
    const files = { ...base.files, "packs/board/lib.js": meta({ content_type: "text/javascript", sha256: "l2" }) };
    serve(routes(full({ files }), {
      [`/api/artifacts/${ID}/versions/1/files/packs/board/lib.js`]: () => new Response("ok\n"),
      [`${url}/files/packs/board/lib.js`]: () => new Response("ok\nif (admin‮) {}\n"),
    }));
    const el = show(InspectChecks, props({ file: "packs/board/lib.js" }));
    await vi.waitFor(() => expect(el.querySelector("[aria-label='What changed in packs/board/lib.js']")).not.toBeNull());
    expect([...el.querySelectorAll(".idiff span")].map(s => s.textContent!.trimEnd())).toEqual(["  ok", "+ if (admin⟨U+202E⟩) {}"]);
  });

  it("follows the candidate's events: its line and checks as they are decided", async () => {
    let on: ((e: StreamEvent) => void) | null = null;
    const watched: string[][] = [];
    const stream = { watch: (topics: string[], f: (e: StreamEvent) => void) => { watched.push(topics); on = f; return () => { on = null; }; } };
    let state: "checking" | "refused" = "checking";
    const check = () => ({ id: "k1", name: "cases:board", pack: "board", hash: null, build: "b", state: state === "checking" ? "running" : "failed", passed: state === "checking" ? null : 1, total: state === "checking" ? null : 2,
      failing: state === "checking" ? [] : [{ name: "board/move", code: "x" }], compute: null, credits_milli: null, charged: null, started_at: "x", ended_at: null });
    const now = () => full({ files: base.files, state, reason: state === "refused" ? "tests_failed" : null, failing_case: state === "refused" ? "board/move" : undefined, checks_done: state === "refused" ? 1 : 0, checks: [check()] });
    serve({
      [`/api/artifacts/${ID}/candidates`]: () => new Response(JSON.stringify({ candidates: [now()] })),
      [`/api/artifacts/${ID}/versions/1/checks`]: json({ checks: [] }),
      [url]: () => new Response(JSON.stringify({ candidate: now() })),
    });
    const el = show(InspectChecks, props({ stream }));
    await vi.waitFor(() => expect(el.querySelector(".icheck")).not.toBeNull());
    expect(watched).toEqual([[`artifact:${ID}`]]);
    expect(el.querySelector(".icheck")!.className).toContain("running");
    state = "refused";
    on!({ type: "candidate", topic: `artifact:${ID}`, artifact_id: ID, candidate_id: "c1", state: "refused", checks_done: 1, checks_total: 1 } as unknown as StreamEvent);
    await settled();
    expect(el.querySelector(".icheck")!.className).toContain("failed");
    expect(el.querySelector(".ifacts")!.textContent).toContain("not published: a test failed (board/move)");
  });

  it("compares only text, as Files does: a changed image is not read", async () => {
    const files = { ...base.files, "logo.png": meta({ content_type: "image/png", sha256: "p2" }) };
    const asked = serve(routes(full({ files })));
    const el = show(InspectChecks, props({ file: "logo.png" }));
    await vi.waitFor(() => expect(el.textContent).toContain("Only text is compared"));
    expect(asked.some(u => u.includes("logo.png"))).toBe(false);
    expect(el.querySelector(".idiff")).toBeNull();
  });
});
