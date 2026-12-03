// A clax's packs as `GET /api/artifacts/<id>/packs` answers them, for the
// Inspect page's tests: the board pack of crates/clax-pack/fixtures/board,
// current at version 4 unless told otherwise.
import type { PackEntry, PacksView } from "../inspect/packs";

export const HASH1 = `sha256:${"1".repeat(64)}`;
export const HASH2 = `sha256:${"2".repeat(64)}`;

export const BOARD_FILES: Record<string, string> = {
  "pack.json": '{"clax_pack":"1.0","needs":{"db":{"read":["cards","columns"],"write":["cards","columns"]}},"data":1,"page":["selection"]}',
  "surface.d.ts": "/** A kanban board. */\ndeclare const board: {\n  /** Every card. @read */\n  cards(): Promise<Card[]>;\n};",
  "lib.js": "export function cards() { return db.list('cards'); }\nexport function move(id, to) { return db.batch([]); }",
  "agents/groomer.json": '{"kind":"task","allow":["board.cards","board.move"],"model":"quick","words":{"file":"groomer.txt"}}',
  "agents/groomer.txt": "You groom the board.",
  "skills/wip-limits.json": '{"description":"How to move cards without breaking a column\'s limit.","about":["board.move","board.cards"],"text":{"file":"wip-limits.md"}}',
  "skills/wip-limits.md": "Never move a card into a full column.",
};

/** The board pack the current version carries. */
export function currentPack(over: Partial<PackEntry> = {}): PackEntry {
  return {
    name: "board", hash: HASH2, version: 4, current: true, runs: 0, clax_pack: "1.0", data: 1,
    tests: { build: "b", status: "passed", passed: 2, total: 2, accepted: null, binds: true, why: null },
    needs: { db: { read: ["cards", "columns"], write: ["cards", "columns"] } },
    operations: [
      { name: "board.cards", access: "read", waits: false, answered_by: "library" },
      { name: "board.move", access: "write", waits: false, answered_by: "library" },
      { name: "board.selection", access: "read", waits: false, answered_by: "page" },
    ],
    depends_on: [],
    files: { ...BOARD_FILES },
    ...over,
  };
}

/** An older version's board pack that running runs still use. */
export function olderPack(over: Partial<PackEntry> = {}): PackEntry {
  return { name: "board", hash: HASH1, version: 3, current: false, runs: 2, files: { "pack.json": BOARD_FILES["pack.json"] }, ...over };
}

export function packsAnswer(packs: PackEntry[] = [currentPack()], version = 4): PacksView {
  return { version, packs, environment: { tiers: ["quick", "default", "complex"], max_steps: 40, max_run_credits: 500, max_run_minutes: 30 } };
}
