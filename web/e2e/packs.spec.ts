// A clax's page uses its packs (`clax.pack`, root contract clax@1.1; the
// Pack API reference, section 7): the Pack API reference's example clax
// (crates/clax-pack/fixtures/board, section 10), whose board pack's library
// is three modules, published with a page that seeds the board with
// `clax.db` and calls the pack. The real module the site serves is imported
// by the page and run with the real bridge, against a real daemon: the page
// sees the board's operations, moves a card, gets the `wip_limit` refusal
// the library throws past a column's limit, and a name that is no pack
// resolves null. Of two tabs moving one card, the second gets a retryable
// `conflict` (its batch held until the first's has answered, so no timing
// decides it).
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import type { Frame, Page } from "@playwright/test";
import { test, expect, type Daemon, openArtifact, publish } from "./fixtures";
import { walkthroughShot } from "./walkthrough";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

/** The example clax's directory (in Bazel, its copy beside this file's). */
const EXAMPLE = fileURLToPath(new URL("../../crates/clax-pack/fixtures/board/", import.meta.url));

/** Every file under `dir`, by its path from `dir`. */
function tree(dir: string, at = ""): Record<string, string> {
  return Object.assign({}, ...readdirSync(join(dir, at)).sort().map(n => {
    const path = at ? `${at}/${n}` : n;
    return statSync(join(dir, path)).isDirectory() ? tree(dir, path) : { [path]: readFileSync(join(dir, path), "utf8") };
  }));
}

// The page: it seeds the board once (three columns, Doing holding one card
// at most, and two cards in Backlog), lists the board pack's operations,
// and moves a card to Doing by its button, saying what the call gave.
const PAGE = `<!doctype html><html><head><title>Board</title>
<style>
:root { color-scheme: light dark; --bg: #fafafa; --fg: #1b1b1f; --line: #d4d4d8; --accent: #2563eb; }
@media (prefers-color-scheme: dark) { :root { --bg: #17171a; --fg: #ececef; --line: #3f3f46; --accent: #60a5fa; } }
body { background: var(--bg); color: var(--fg); font: 16px/1.5 system-ui, sans-serif; margin: 0; padding: 24px 16px; }
.card { border: 1px solid var(--line); border-radius: 10px; padding: 12px 16px; max-width: 360px; }
button { font: inherit; padding: 6px 12px; border-radius: 8px; border: 1px solid var(--accent); background: none; color: var(--accent); }
</style></head><body>
<h1>Board</h1>
<div class="card">
<p>Operations: <span id="ops">loading the board pack…</span></p>
<p>Cards: <span id="cards"></span></p>
<p><button data-card="c1" disabled>Move Spec to Doing</button> <button data-card="c2" disabled>Move Review to Doing</button></p>
<p id="out"></p>
</div>
<script type="module">
const db = clax.db;
await db.available;
if (!(await db.collection("cards").doc("c1").get()).exists) {
  const seed = [
    ["columns", "Backlog", { position: 0 }],
    ["columns", "Doing", { position: 1, wip_limit: 1 }],
    ["columns", "Done", { position: 2 }],
    ["cards", "c1", { title: "Spec", column: "Backlog" }],
    ["cards", "c2", { title: "Review", column: "Backlog" }],
  ];
  for (const [c, id, data] of seed) await db.collection(c).doc(id).set(data);
}
const board = await clax.pack("board");
const show = async () => {
  document.getElementById("cards").textContent = (await board.cards()).map(c => c.title + " in " + c.column).join(", ");
};
document.getElementById("ops").textContent = board ? Object.keys(board).join(", ") : "no board pack";
if (board) await show();
for (const b of document.querySelectorAll("button[data-card]")) {
  b.disabled = !board;
  b.onclick = async () => {
    try {
      const card = await board.move(b.dataset.card, "Doing");
      document.getElementById("out").textContent = card.title + " moved to " + card.column;
    } catch (e) {
      document.getElementById("out").textContent = e.code + ": " + e.message;
    }
    await show();
  };
}
window.ready = true;
</script></body></html>`;

/** The example clax with the page: its ID. */
async function board(): Promise<string> {
  const { artifact } = await publish(d.base, d.token, "Board", { ...tree(EXAMPLE), "index.html": PAGE });
  return artifact.id;
}

/** The page of `aid`, opened, once it has seeded the board and loaded its pack. */
async function open(page: Page, aid: string): Promise<Frame> {
  const f = await openArtifact(page, d.base, aid, 1);
  await f.waitForFunction(() => (window as unknown as { ready?: boolean }).ready === true);
  return f;
}

/** Calls `op` of pack `name` in the frame's page: its value, or the HostError it rejected with. */
async function call(f: Frame, name: string, op: string, args: unknown[]): Promise<unknown> {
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

/** The column card `id` of `aid` is in, as the daemon keeps it. */
async function column(aid: string, id: string): Promise<string> {
  const res = await fetch(`${d.base}/api/artifacts/${aid}/docs/cards/${id}`, { headers: { authorization: `Bearer ${d.token}` } });
  return ((await res.json()) as { doc: { data: { column: string } } }).doc.data.column;
}

test("the page sees the board's operations, moves a card, and gets the library's wip_limit refusal", async ({ page }) => {
  const aid = await board();
  const f = await open(page, aid);
  await expect(f.locator("#ops")).toHaveText("cards, move, columns.list");
  await expect(f.locator("#cards")).toHaveText("Spec in Backlog, Review in Backlog");
  await f.getByRole("button", { name: "Move Spec to Doing" }).click();
  await expect(f.locator("#out")).toHaveText("Spec moved to Doing");
  await expect(f.locator("#cards")).toHaveText("Spec in Doing, Review in Backlog");
  expect(await column(aid, "c1")).toBe("Doing");
  await walkthroughShot(page, "packs-page-moves-a-card");
  // Doing holds one card at most: rules/wip.js's refusal, by the code move declares.
  await f.getByRole("button", { name: "Move Review to Doing" }).click();
  await expect(f.locator("#out")).toHaveText("wip_limit: Doing holds 1 cards; its limit is 1");
  await walkthroughShot(page, "packs-wip-limit-refusal");
  expect(await call(f, "board", "move", ["c2", "Doing"])).toEqual({ name: "HostError", code: "wip_limit", retryable: false });
  expect(await column(aid, "c2")).toBe("Backlog");
  expect(await call(f, "board", "columns.list", [])).toEqual({ value: [{ name: "Backlog" }, { name: "Doing", wip_limit: 1 }, { name: "Done" }] });
  // A name that is no pack of the clax.
  expect(await call(f, "nope", "cards", [])).toEqual({ pack: null });
});

test("of two tabs moving one card, the second gets conflict", async ({ browser }) => {
  const aid = await board();
  const ctx = await browser.newContext();
  const [pa, pb] = [await ctx.newPage(), await ctx.newPage()];
  const a = await open(pa, aid);
  const b = await open(pb, aid);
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
  expect(await call(a, "board", "move", ["c1", "Doing"])).toEqual({ value: { id: "c1", title: "Spec", column: "Doing" } });
  release();
  expect(await second).toEqual({ name: "HostError", code: "conflict", retryable: true, op: 0, path: "cards/c1" });
  expect(await column(aid, "c1")).toBe("Doing");
  await ctx.close();
});
