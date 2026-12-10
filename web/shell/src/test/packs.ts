// A pack as `GET /api/artifacts/<id>/pack-approvals` describes it, for the
// packs' approval tests: the board pack of crates/clax-pack/fixtures/board,
// waiting at its first hash unless told otherwise.
import type { PackApproval, PackApprovalsView, PackView } from "../caps/pack-approval";

export const HASH1 = `sha256:${"1".repeat(64)}`;
export const HASH2 = `sha256:${"2".repeat(64)}`;

export const BOARD_TEXTS: Record<string, string> = {
  "pack.json": '{"clax_pack":"1.0","needs":{"db":{"read":["cards","columns"],"write":["cards","columns"]}},"data":1,"page":["selection"]}',
  "surface.d.ts": "/** A kanban board. */\ndeclare const board: {\n  /** Every card. @read */\n  cards(): Promise<Card[]>;\n};",
  "lib.js": "export function cards() { return db.list('cards'); }\nexport function move(id, to) { return db.batch([]); }",
  "agents/groomer.json": '{"kind":"task","allow":["board.cards","board.move"],"model":"quick","words":{"file":"groomer.txt"}}',
  "agents/groomer.txt": "You groom the board.",
};

export function approval(over: Partial<PackApproval> = {}): PackApproval {
  return {
    name: "board", hash: HASH1, version: 3, needs: {}, deps: [], thread_ops: ["board.cards"], data: 1,
    approved_at: "2026-11-20T10:00:00Z", by: "owner", withdrawn_at: null, withdrawn_by: null, ...over,
  };
}

export function packView(over: Partial<PackView> = {}): PackView {
  return {
    name: "board", hash: HASH1, clax_pack: "1.0", data: 1, state: "waiting", in_force: null, approvals: [],
    needs: { db: { read: ["cards", "columns"], write: ["cards", "columns"] } },
    operations: [
      { name: "board.cards", access: "read", waits: false, answered_by: "library" },
      { name: "board.move", access: "write", waits: false, answered_by: "library" },
      { name: "board.selection", access: "read", waits: false, answered_by: "page" },
    ],
    thread_default: ["board.cards"],
    texts: { ...BOARD_TEXTS },
    changes: { since: null, added: Object.keys(BOARD_TEXTS), removed: [], changed: [] },
    ...over,
  };
}

export function packsAnswer(packs: PackView[] = [packView()], version = 4): PackApprovalsView {
  return { version, packs };
}
