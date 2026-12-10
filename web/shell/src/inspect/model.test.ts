import { describe, expect, it } from "vitest";
import type { FileMeta } from "../api";
import { type ClaxRun, type FileNode, TEXT_MAX, capabilityLines, changeOf, comparedFiles, docText, fileCount, fileTree, fileUrl, inspectHref, numbered, parseInspect, runRows, showAs, whoOf } from "./model";

const meta = (content_type: string, size = 10): FileMeta => ({ content_type, size });
const shape = (nodes: FileNode[]): unknown[] => nodes.map(n => (n.kind === "dir" ? [n.name, shape(n.children)] : n.name));

describe("the page's address", () => {
  it("reads the clax, the part and what is open in it, and writes them back", () => {
    expect(parseInspect("/inspect/7q3k9mzx2b4t", "")).toEqual({ id: "7q3k9mzx2b4t", tab: "files", version: null, compare: null, file: null, run: null, collection: null, candidate: null });
    const r = parseInspect("/inspect/7q3k9mzx2b4t", "?tab=runs&v=3&cmp=2&file=packs%2Fboard%2Flib.js&run=R1&c=cards&cand=C1");
    expect(r).toEqual({ id: "7q3k9mzx2b4t", tab: "runs", version: 3, compare: 2, file: "packs/board/lib.js", run: "R1", collection: "cards", candidate: "C1" });
    expect(parseInspect(new URL(inspectHref(r!), "http://x").pathname, new URL(inspectHref(r!), "http://x").search)).toEqual(r);
    expect(inspectHref({ id: "7q3k9mzx2b4t", tab: "files" })).toBe("/inspect/7q3k9mzx2b4t");
  });
  it("names no clax for another path, and falls back on what it does not know", () => {
    expect(parseInspect("/inspect/not-an-id", "")).toBeNull();
    expect(parseInspect("/inspect/7q3k9mzx2b4t/x", "")).toBeNull();
    expect(parseInspect("/a/7q3k9mzx2b4t", "")).toBeNull();
    expect(parseInspect("/inspect/7q3k9mzx2b4t", "?tab=nope&v=0")).toMatchObject({ tab: "files", version: null });
    expect(parseInspect("/inspect/7q3k9mzx2b4t", "?v=-2&cmp=x")).toMatchObject({ version: null, compare: null });
  });
});

describe("a version's files", () => {
  const files = {
    "style.css": meta("text/css"),
    "clax.json": meta("application/json"),
    "index.html": meta("text/html"),
    "packs/board/lib.js": meta("text/javascript"),
    "packs/board/agents/groomer.json": meta("application/json"),
    "packs/board/pack.json": meta("application/json"),
    "img/logo.png": meta("image/png"),
  };
  it("are a tree: directories first, then index.html and clax.json, then the rest by name", () => {
    expect(shape(fileTree(files))).toEqual([
      ["img", ["logo.png"]],
      ["packs", [["board", [["agents", ["groomer.json"]], "lib.js", "pack.json"]]]],
      "index.html", "clax.json", "style.css",
    ]);
    expect(fileCount(fileTree(files))).toBe(7);
    expect(fileTree({})).toEqual([]);
  });
  it("keeps each file's path and metadata", () => {
    const packs = fileTree(files)[1];
    expect(packs.kind === "dir" && packs.children[0].kind === "dir" && packs.children[0].children[1]).toEqual({ kind: "file", name: "lib.js", path: "packs/board/lib.js", meta: files["packs/board/lib.js"] });
  });
  it("shows source as text, raster images as images, SVG as its source, and the rest by size and type", () => {
    expect(showAs("index.html", meta("text/html; charset=utf-8")).as).toBe("text");
    expect(showAs("clax.json", meta("application/json")).as).toBe("text");
    expect(showAs("lib.js", meta("application/octet-stream")).as).toBe("text");
    expect(showAs("logo.svg", meta("image/svg+xml")).as).toBe("text");
    expect(showAs("logo.png", meta("image/png")).as).toBe("image");
    expect(showAs("a.bin", meta("application/octet-stream"))).toEqual({ as: "binary", note: "Not text or an image this page shows." });
    expect(showAs("big.json", meta("application/json", TEXT_MAX + 1))).toEqual({ as: "binary", note: "Too large to show here (over 16 MiB)." });
    expect(showAs("largest.json", meta("application/json", TEXT_MAX)).as).toBe("text");
  });
  it("numbers a text's lines from 1, a final newline ending the last", () => {
    expect(numbered("a\nb\n")).toEqual([{ n: 1, text: "a" }, { n: 2, text: "b" }]);
    expect(numbered("a\r\nb")).toEqual([{ n: 1, text: "a" }, { n: 2, text: "b" }]);
    expect(numbered("")).toEqual([{ n: 1, text: "" }]);
  });
  it("compared with another version, lists both versions' files and says what became of each", () => {
    const a = (sha256: string, size = 10): FileMeta => ({ content_type: "text/plain", size, sha256 });
    const before = { "same.txt": a("1"), "edited.txt": a("2"), "gone.txt": a("3") };
    const after = { "same.txt": a("1"), "edited.txt": a("4"), "new.txt": a("5") };
    expect(Object.keys(comparedFiles(after, before)).sort()).toEqual(["edited.txt", "gone.txt", "new.txt", "same.txt"]);
    expect(comparedFiles(after, before)["gone.txt"]).toBe(before["gone.txt"]);
    expect(["same.txt", "edited.txt", "gone.txt", "new.txt"].map(p => changeOf(before[p as keyof typeof before], after[p as keyof typeof after])))
      .toEqual(["same", "changed", "removed", "added"]);
    // Without hashes, a size tells a change; the same size tells nothing.
    expect(changeOf(meta("text/plain", 3), meta("text/plain", 4))).toBe("changed");
    expect(changeOf(meta("text/plain", 3), meta("text/plain", 3))).toBe("unknown");
  });
  it("reads a file from its version's route, each segment encoded", () => {
    expect(fileUrl("7q3k9mzx2b4t", 2, "packs/my pack/a#b.js")).toBe("/api/artifacts/7q3k9mzx2b4t/versions/2/files/packs/my%20pack/a%23b.js");
  });
});

describe("what it declares", () => {
  it("says of each declared capability whether it is in force or waits", () => {
    expect(capabilityLines({ declared: { sample: {}, db: {}, net: {} }, in_force: { db: {} }, pending: { version: 2, capabilities: ["net"], hosts: [], declaration_sha256: "x" } })).toEqual([
      { name: "db", state: "In force" },
      { name: "net", state: "Waiting for approval" },
      { name: "sample", state: "Declared, not in force" },
    ]);
  });
});

describe("its runs", () => {
  const run = (id: string, started_at: string, o: Partial<ClaxRun> = {}): ClaxRun => ({
    id, artifact_id: "a", thread_ids: [], request: "thread", status: "finished", model: "m", key_source: "instance",
    acting_for: { id: "*owner", name: null }, started_at, credits_milli: 1500, origin: "thread", agent: null, eval: null, ...o,
  });
  const now = new Date("2026-12-02T12:00:00Z");
  it("are rows newest first: kind, agent, who, how it ended and what it cost", () => {
    const rows = runRows([
      run("A", "2026-12-02T10:00:00Z"),
      run("B", "2026-12-02T11:59:30Z", { origin: "agent", agent: "board/groomer", request: "other", status: "stopped", reason: "cancelled", acting_for: { id: "u_bea", name: "Bea" }, credits_milli: 0 }),
      run("C", "2026-12-02T11:00:00Z", { origin: "eval", agent: "board/groomer", eval: "E1", status: "running" }),
      run("D", "2026-12-01T11:00:00Z", { origin: "page", agent: "board/groomer", status: "gave_up" }),
    ], now);
    expect(rows.map(r => [r.id, r.kind, r.agent, r.who, r.ended, r.cost, r.when])).toEqual([
      ["B", "Agent", "board/groomer", "Bea", "Stopped: it was stopped", "0 credits", "just now"],
      ["C", "Eval", "board/groomer", "The owner", "Working", "1.5 credits", "1 h ago"],
      ["A", "Thread", null, "The owner", "Finished", "1.5 credits", "2 h ago"],
      ["D", "Page", "board/groomer", "The owner", "Gave up", "1.5 credits", "1 d ago"],
    ]);
  });
  it("names whoever a run acts for, by name, else by key", () => {
    expect(whoOf({ acting_for: { id: "u_x", name: null } })).toBe("u_x");
    expect(whoOf({ acting_for: null })).toBe("Someone");
  });
});

describe("its data", () => {
  it("shows a document's data as indented JSON", () => {
    expect(docText({ a: [1] })).toBe('{\n  "a": [\n    1\n  ]\n}');
    expect(docText(undefined)).toBe("null");
  });
});
