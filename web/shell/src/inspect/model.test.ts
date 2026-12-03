import { describe, expect, it } from "vitest";
import type { FileMeta } from "../api";
import type { PackApprovalsView, PackView } from "../caps/pack-approval";
import { type ClaxRun, type FileNode, TEXT_MAX, capabilityLines, docText, fileCount, fileTree, fileUrl, inspectHref, numbered, packLines, parseInspect, runRows, showAs, whoOf } from "./model";

const meta = (content_type: string, size = 10): FileMeta => ({ content_type, size });
const shape = (nodes: FileNode[]): unknown[] => nodes.map(n => (n.kind === "dir" ? [n.name, shape(n.children)] : n.name));

describe("the page's address", () => {
  it("reads the clax, the part and what is open in it, and writes them back", () => {
    expect(parseInspect("/inspect/7q3k9mzx2b4t", "")).toEqual({ id: "7q3k9mzx2b4t", tab: "files", version: null, file: null, run: null, collection: null });
    const r = parseInspect("/inspect/7q3k9mzx2b4t", "?tab=runs&v=3&file=packs%2Fboard%2Flib.js&run=R1&c=cards");
    expect(r).toEqual({ id: "7q3k9mzx2b4t", tab: "runs", version: 3, file: "packs/board/lib.js", run: "R1", collection: "cards" });
    expect(parseInspect(new URL(inspectHref(r!), "http://x").pathname, new URL(inspectHref(r!), "http://x").search)).toEqual(r);
    expect(inspectHref({ id: "7q3k9mzx2b4t", tab: "files" })).toBe("/inspect/7q3k9mzx2b4t");
  });
  it("names no clax for another path, and falls back on what it does not know", () => {
    expect(parseInspect("/inspect/not-an-id", "")).toBeNull();
    expect(parseInspect("/inspect/7q3k9mzx2b4t/x", "")).toBeNull();
    expect(parseInspect("/a/7q3k9mzx2b4t", "")).toBeNull();
    expect(parseInspect("/inspect/7q3k9mzx2b4t", "?tab=nope&v=0")).toMatchObject({ tab: "files", version: null });
    expect(parseInspect("/inspect/7q3k9mzx2b4t", "?v=-2")).toMatchObject({ version: null });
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
    expect(showAs("big.json", meta("application/json", TEXT_MAX + 1))).toEqual({ as: "binary", note: "Too large to show here (over 1 MiB)." });
  });
  it("numbers a text's lines from 1, a final newline ending the last", () => {
    expect(numbered("a\nb\n")).toEqual([{ n: 1, text: "a" }, { n: 2, text: "b" }]);
    expect(numbered("a\r\nb")).toEqual([{ n: 1, text: "a" }, { n: 2, text: "b" }]);
    expect(numbered("")).toEqual([{ n: 1, text: "" }]);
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
  const pack = (state: PackView["state"], o: Partial<PackView> = {}): PackView => ({
    name: "board", hash: `sha256:${"a".repeat(64)}`, clax_pack: "1", data: 1, state, in_force: null, approvals: [], ...o,
  });
  const view = (...packs: PackView[]): PackApprovalsView => ({ version: 3, packs });
  it("names each pack's hash and says what its state means, for each of the four", () => {
    const lines = packLines(view(pack("waiting"), pack("in_force"), pack("serving"), pack("withdrawn")));
    expect(lines.map(l => [l.hash, l.state])).toEqual([
      [`sha256:${"a".repeat(12)}`, "Waiting for approval"],
      [`sha256:${"a".repeat(12)}`, "In force"],
      [`sha256:${"a".repeat(12)}`, "Approved, not in force"],
      [`sha256:${"a".repeat(12)}`, "Withdrawn: its calls are refused"],
    ]);
    expect(lines[0].words).toMatch(/^Waits for your approval/);
    expect(lines[3].words).toMatch(/^Withdrawn/);
    expect(lines[0].full).toBe(`sha256:${"a".repeat(64)}`);
  });
  it("says what its tests did on this build, and which earlier hashes still serve", () => {
    const older = `sha256:${"b".repeat(64)}`;
    const [l] = packLines(view(pack("waiting", {
      in_force: older,
      tests: { build: "b", status: "passed", passed: 2, total: 2, accepted: null },
      approvals: [{ name: "board", hash: older, version: 1, needs: {}, deps: [], thread_ops: [], data: 1, approved_at: "t", by: "owner", withdrawn_at: null, withdrawn_by: null }],
    })));
    expect(l.tests).toBe("Its 2 library tests pass on this build of Clax.");
    expect(l.serving).toEqual([`sha256:${"b".repeat(12)}: approved for v1, in force`]);
    expect(packLines(null)).toEqual([]);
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
