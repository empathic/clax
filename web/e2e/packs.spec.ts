// A clax's page uses its packs (`clax.pack`, root contract clax@1.1; the
// Pack API reference 8.11 and 8.10): the real modules the site serves,
// imported by the page and run with the real bridge, against a real
// daemon. The page's own button moves a card through the board's library
// (photographed with CLAX_WALKTHROUGH_SHOTS set, walkthrough.ts); of two
// tabs moving one card the second gets a retryable `conflict` HostError
// (its batch held until the first's has answered, so no timing decides
// it); and a pack's library calls another's in the page.
import { test, expect, type Daemon, openArtifact, publish } from "./fixtures";
import { walkthroughShot } from "./walkthrough";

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
// The page: one card, and a button that moves it through clax.pack("board").
const PAGE = `<!doctype html><html><head><title>Board</title>
<style>
:root { color-scheme: light dark; --bg: #fafafa; --fg: #1b1b1f; --line: #d4d4d8; --accent: #2563eb; }
@media (prefers-color-scheme: dark) { :root { --bg: #17171a; --fg: #ececef; --line: #3f3f46; --accent: #60a5fa; } }
body { background: var(--bg); color: var(--fg); font: 16px/1.5 system-ui, sans-serif; margin: 0; padding: 24px 16px; }
.card { border: 1px solid var(--line); border-radius: 10px; padding: 12px 16px; max-width: 360px; }
button { font: inherit; padding: 6px 12px; border-radius: 8px; border: 1px solid var(--accent); background: none; color: var(--accent); }
</style></head><body>
<h1>Board</h1>
<div class="card"><strong>Spec</strong><p>Column: <span id="col">Backlog</span></p><button id="move" disabled>Move to Doing</button><p id="status">Loading the board pack…</p></div>
<script type="module">
const board = await clax.pack("board");
const status = document.getElementById("status");
const move = document.getElementById("move");
status.textContent = board ? "The board pack is loaded." : "This page has no board pack.";
move.disabled = !board;
move.onclick = async () => {
  try {
    const r = await board.move("c1", "Doing");
    document.getElementById("col").textContent = r.column;
    status.textContent = 'Moved by clax.pack("board").move.';
  } catch (e) {
    status.textContent = e.code + (e.retryable ? ": try again" : "");
  }
};
</script></body></html>`;

const FILES: Record<string, string> = {
  "index.html": PAGE,
  "clax.json": JSON.stringify({ contract: "clax@1.1", capabilities: { db: {} }, packs: ["board", "sprints"] }),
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

/** Calls `op` of pack `name` in the frame's page: its value, or the HostError it rejected with. */
async function call(f: import("@playwright/test").Frame, name: string, op: string, args: unknown[]): Promise<unknown> {
  return f.evaluate(async ([n, o, a]) => {
    const pack = (await (window as unknown as { clax: { pack(n: string): Promise<Record<string, (...x: unknown[]) => Promise<unknown>> | null> } }).clax.pack(n));
    if (!pack) return { pack: null };
    try {
      return { value: await pack[o](...a) };
    } catch (e) {
      const x = e as { name?: string; code?: string; retryable?: boolean; op?: number; path?: string };
      return { name: x.name, code: x.code, retryable: x.retryable, op: x.op, path: x.path };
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
  await expect(f.locator("#status")).toHaveText("The board pack is loaded.");
  await f.getByRole("button", { name: "Move to Doing" }).click();
  await expect(f.locator("#status")).toHaveText('Moved by clax.pack("board").move.');
  await expect(f.locator("#col")).toHaveText("Doing");
  expect(await column(aid)).toBe("Doing");
  await walkthroughShot(page, "packs-page-moves-a-card");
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
  expect(await second).toEqual({ name: "HostError", code: "conflict", retryable: true, op: 0, path: "cards/c1" });
  expect(await column(aid)).toBe("Doing");
  await ctx.close();
});

test("a pack's library calls another's in the page", async ({ page }) => {
  const aid = await board();
  const f = await openArtifact(page, d.base, aid, 1);
  expect(await call(f, "sprints", "start", ["c1"])).toEqual({ value: [{ id: "c1", column: "Doing" }, "Doing"] });
  expect(await column(aid)).toBe("Doing");
});
