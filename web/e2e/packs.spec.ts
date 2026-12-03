// A clax's page uses its packs (`claude.pack`, the Pack API reference 8.11
// and 8.10): the real modules the site serves, imported by the page and
// run with the real bridge, against a real daemon. One tab moves a card;
// of two tabs moving one card the second gets `conflict` (its batch held
// until the first's has answered, so no timing decides it); and a pack's
// library calls another's in the page.
import { test, expect, type Daemon, openArtifact, publish } from "./fixtures";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const BOARD_SURFACE = `/** A board. */
declare const board: {
  /** Moves a card to a column. @write @throws not_found */
  move(id: string, to: string): Promise<unknown>;
};
`;
const BOARD_LIB = `// The board's library.
export async function move(id, to) {
  const card = await clax.db.get("cards", id);
  if (card === null) throw clax.error("not_found", "there is no card " + id);
  await clax.db.batch([{ op: "update", collection: "cards", id, data: { column: to }, if_version: card.version }]);
  return { id, column: to };
}
`;
const SPRINTS_SURFACE = `/** Sprints over the board. */
declare const sprints: {
  /** Starts a card: moves it to Doing. @write @throws not_found */
  start(id: string): Promise<unknown>;
};
`;
const SPRINTS_LIB = `// Sprints: a call of the board's library.
export async function start(id) {
  return [await clax.board.move(id, "Doing"), (await clax.db.get("cards", id)).data.column];
}
`;
const PAGE = `<!doctype html><html><head><title>Board</title></head><body><p id="p">board</p></body></html>`;

const FILES: Record<string, string> = {
  "index.html": PAGE,
  "clax.json": JSON.stringify({ capabilities: { db: {} }, bot: { packs: ["board", "sprints"] } }),
  "packs/board/pack.json": JSON.stringify({ clax_pack: "1.0", needs: { db: { read: ["cards"], write: ["cards"] } } }),
  "packs/board/surface.d.ts": BOARD_SURFACE,
  "packs/board/lib.js": BOARD_LIB,
  "packs/sprints/pack.json": JSON.stringify({ clax_pack: "1.0", needs: { db: { read: ["cards"], write: [] }, packs: { board: ["move"] } } }),
  "packs/sprints/surface.d.ts": SPRINTS_SURFACE,
  "packs/sprints/lib.js": SPRINTS_LIB,
};

/** A board clax with card c1 in Backlog: its ID. */
async function board(): Promise<string> {
  const { artifact } = await publish(d.base, d.token, "Board", FILES);
  const res = await fetch(`${d.base}/api/artifacts/${artifact.id}/docs/cards/c1`, {
    method: "PUT",
    headers: { "content-type": "application/json", authorization: `Bearer ${d.token}` },
    body: JSON.stringify({ data: { title: "Spec", column: "Backlog" } }),
  });
  expect(res.ok).toBe(true);
  return artifact.id;
}

/** Calls `op` of pack `name` in the frame's page: its value, or the code it rejected with. */
async function call(f: import("@playwright/test").Frame, name: string, op: string, args: unknown[]): Promise<unknown> {
  return f.evaluate(async ([n, o, a]) => {
    const pack = (await (window as unknown as { claude: { pack(n: string): Promise<Record<string, (...x: unknown[]) => Promise<unknown>> | null> } }).claude.pack(n));
    if (!pack) return { pack: null };
    try {
      return { value: await pack[o](...a) };
    } catch (e) {
      return { code: (e as { code?: string }).code, op: (e as { op?: number }).op, path: (e as { path?: string }).path };
    }
  }, [name, op, args] as const);
}

async function column(aid: string): Promise<string> {
  const res = await fetch(`${d.base}/api/artifacts/${aid}/docs/cards/c1`, { headers: { authorization: `Bearer ${d.token}` } });
  return ((await res.json()) as { doc: { data: { column: string } } }).doc.data.column;
}

test("the page moves a card through the board's library", async ({ page }) => {
  const aid = await board();
  const f = await openArtifact(page, d.base, aid, 1);
  expect(await call(f, "board", "move", ["c1", "Doing"])).toEqual({ value: { id: "c1", column: "Doing" } });
  expect(await column(aid)).toBe("Doing");
  expect(await call(f, "nope", "move", [])).toEqual({ pack: null });
});

test("of two tabs moving one card, the second gets conflict", async ({ browser }) => {
  const aid = await board();
  const ctx = await browser.newContext();
  const [pa, pb] = [await ctx.newPage(), await ctx.newPage()];
  const a = await openArtifact(pa, d.base, aid, 1);
  const b = await openArtifact(pb, d.base, aid, 1);
  // B's batch waits at the network until A's move has answered.
  let held!: () => void;
  const reached = new Promise<void>(r => { held = r; });
  let release!: () => void;
  const released = new Promise<void>(r => { release = r; });
  await pb.route("**/_clax/api/docs:batch", async route => {
    held();
    await released;
    await route.continue();
  });
  const second = call(b, "board", "move", ["c1", "Done"]);
  await reached;
  expect(await call(a, "board", "move", ["c1", "Doing"])).toEqual({ value: { id: "c1", column: "Doing" } });
  release();
  expect(await second).toEqual({ code: "conflict", op: 0, path: "cards/c1" });
  expect(await column(aid)).toBe("Doing");
  await ctx.close();
});

test("a pack's library calls another's in the page", async ({ page }) => {
  const aid = await board();
  const f = await openArtifact(page, d.base, aid, 1);
  expect(await call(f, "sprints", "start", ["c1"])).toEqual({ value: [{ id: "c1", column: "Doing" }, "Doing"] });
  expect(await column(aid)).toBe("Doing");
});
