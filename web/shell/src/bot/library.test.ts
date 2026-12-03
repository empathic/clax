import { describe, expect, it } from "vitest";
import { libraryLines } from "./library";

describe("what a pack's library did for a call", () => {
  it("counts every inner call, nested ones included, and the log lines", () => {
    const l = libraryLines({
      calls: [
        { op: "db.get", ok: true, target: "readings/r1" },
        { op: "notes.add", ok: true, calls: [{ op: "db.batch", ok: true, writes: { set: 1 } }] },
        { op: "db.batch", ok: false, error: "conflict", writes: { set: 1, update: 2, delete: 1 } },
      ],
      logs: ["adding r1", "done"],
      compute: { line: "library.compute.reading", mib_ms: 5_120, cpu_ms: 4 },
    });
    expect(l.summary).toBe("4 inner calls, 2 log lines");
    expect(l.lines).toEqual([
      { depth: 0, op: "db.get", ok: true, named: "readings/r1", error: null },
      { depth: 0, op: "notes.add", ok: true, named: null, error: null },
      { depth: 1, op: "db.batch", ok: true, named: "1 write: 1 set", error: null },
      { depth: 0, op: "db.batch", ok: false, named: "4 writes: 1 set, 2 update, 1 delete", error: "conflict" },
    ]);
    expect(l.logs).toEqual(["adding r1", "done"]);
    expect(l.compute).toBe("4 ms CPU · 0.005 CPU·GB-s charged (library.compute.reading)");
  });

  it("says one in the singular, and logs alone when the library made no call", () => {
    expect(libraryLines({ calls: [{ op: "db.collections", ok: true }], logs: ["x"] }).summary).toBe("1 inner call, 1 log line");
    expect(libraryLines({ calls: [], logs: ["a", "b"] }).summary).toBe("2 log lines");
    expect(libraryLines({ calls: [] }).summary).toBe("0 inner calls");
  });

  it("shows a reader's redacted form as ops and outcomes alone, with no logs or compute", () => {
    const l = libraryLines({ calls: [{ op: "db.get", ok: false }, { op: "db.batch", ok: true }] });
    expect(l.summary).toBe("2 inner calls");
    expect(l.lines).toEqual([
      { depth: 0, op: "db.get", ok: false, named: null, error: null },
      { depth: 0, op: "db.batch", ok: true, named: null, error: null },
    ]);
    expect([l.logs, l.compute]).toEqual([[], null]);
  });
});
