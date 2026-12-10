// A clax's Inspect page (`/inspect/<id>`, the artifact view's more menu)
// on a real daemon: a clax carrying a pack (which works from its publish),
// a second version that changes its library, and a finished run of its
// agent, driven against a scripted Messages API (fake-messages.ts).
// Inspect opens from the more menu and shows a file's stored contents, a
// file compared between the two versions, the pack as Declares shows it
// and the run's steps; a reload keeps what is open. With
// CLAX_INSPECT_SHOTS set, it also renders the page at desktop and phone
// width in light and dark into that directory.
import { mkdirSync } from "node:fs";
import { api, contentFrame, expect, publish, startDaemon, test } from "./fixtures";
import { fakeMessages, scriptTurn } from "./fake-messages";

const SHOTS = process.env.CLAX_INSPECT_SHOTS;

/** A daemon of the test's own, on `fake`. */
const botDaemon = (fake: { base: string }) => startDaemon({
  config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\n`,
  env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000" },
});

/** A board pack whose library counts the cards, with one agent. */
const FILES: Record<string, string> = {
  "index.html": "<!doctype html><html><head><title>Board</title></head><body><p>board</p></body></html>",
  "style.css": "body { color: teal; }\n",
  "clax.json": JSON.stringify({ capabilities: { db: {} }, bot: { packs: ["board"] } }),
  "packs/board/pack.json": JSON.stringify({ clax_pack: "1.0", needs: { db: { read: ["cards"], write: [] } } }),
  "packs/board/surface.d.ts": [
    "/** A board for tests. */",
    "declare const board: {",
    "  /** How many cards the board holds. @read */",
    "  count(): Promise<number>;",
    "};",
    "interface Kinds {",
    "  /** Counts the cards. @allow board.* */",
    "  task(request: Task): Outcome;",
    "}",
    "interface Task { ask: string }",
    "interface Outcome { summary: string; count: number }",
    "",
  ].join("\n"),
  "packs/board/lib.js": "// The board's library.\nexport async function count() {\n  const page = await clax.db.list(\"cards\");\n  console.log(`listed ${page.docs.length} cards`);\n  return 2;\n}\n",
  "packs/board/agents/counter.json": JSON.stringify({ kind: "task", allow: ["board.count"], model: "quick", words: "You count the cards." }),
};

test("Inspect opens from the more menu and shows a file, a comparison, the pack and a run's steps", async ({ page }) => {
  const fake = await fakeMessages([
    scriptTurn("tu_1", "Count the cards", "return await clax.board.count();", "Counting the cards."),
    { blocks: [{ type: "tool_use", id: "tu_finish", name: "finish", input: { summary: "Two cards.", count: 2 } }], stop: "tool_use" },
  ]);
  const d = await botDaemon(fake);
  try {
    const { artifact } = await publish(d.base, d.token, "Board", FILES);
    const id = artifact.id;
    const { run } = await api(d.base, d.token, `/api/artifacts/${id}/agent-runs`, { method: "POST", body: JSON.stringify({ agent: "board/counter", request: { ask: "Count" } }) }) as { run: { id: string } };
    await expect.poll(async () => ((await api(d.base, d.token, `/api/artifacts/${id}/agent-runs/${run.id}`)) as { run: { status: string } }).run.status).toBe("finished");
    // A second version changes the library's count.
    await publish(d.base, d.token, "Board", { ...FILES, "packs/board/lib.js": FILES["packs/board/lib.js"].replace("return 2;", "return 3;") }, 1, id);
    const { packs } = await api(d.base, d.token, `/api/artifacts/${id}/packs`) as { packs: { name: string; hash: string; version: number; current: boolean }[] };
    const board = packs.find(p => p.name === "board" && p.current)!;

    await page.goto(`${d.base}/a/${id}`);
    await contentFrame(page, id, 2);
    await page.getByRole("button", { name: "More" }).click();
    await page.getByRole("menuitem", { name: "Inspect" }).click();
    await expect(page).toHaveURL(`${d.base}/inspect/${id}`);
    await expect(page.getByRole("heading", { name: /Inspect/ })).toContainText("Board");

    // Files: the tree holds the pack's files; one opens to its stored text.
    const files = page.getByRole("navigation", { name: "Files" });
    await expect(files.getByRole("button", { name: /^lib\.js/ })).toBeVisible();
    await files.getByRole("button", { name: /^clax\.json/ }).click();
    await expect(page).toHaveURL(`${d.base}/inspect/${id}?file=clax.json`);
    await expect(page.getByRole("region", { name: "Contents" })).toContainText('"bot":{"packs":["board"]}');

    // Compared with v1, the library's changed line shows as removed and added.
    await page.getByLabel("Compare with").selectOption("1");
    await files.getByRole("button", { name: /^lib\.js/ }).click();
    await expect(page).toHaveURL(`${d.base}/inspect/${id}?cmp=1&file=packs%2Fboard%2Flib.js`);
    const changes = page.getByRole("region", { name: "Changes" });
    await expect(changes.locator(".del")).toHaveText("-   return 2;");
    await expect(changes.locator(".add")).toHaveText("+   return 3;");

    // Declares: the current pack, its hash, the version that carries it, its agent and its files.
    await page.getByRole("tab", { name: "Declares" }).click();
    const pack = page.locator('li[data-pack="board"][data-current]');
    await expect(pack.locator("[data-use]")).toHaveText("Current");
    await expect(pack).toContainText(board.hash.slice(0, 19));
    await expect(pack).toContainText(`v${board.version}`);
    await expect(pack.locator('[data-agent="counter"]')).toContainText("quick tier; may call board.count");
    await expect(pack.locator('[data-file="lib.js"]')).toBeVisible();

    // Runs: the agent's run, and its steps.
    await page.getByRole("tab", { name: "Runs" }).click();
    const row = page.locator(`button[data-run="${run.id}"]`);
    await expect(row).toContainText("Agent");
    await expect(row).toContainText("board/counter");
    await expect(row).toContainText("Finished");
    await row.click();
    const steps = page.getByRole("list", { name: "Steps" });
    await expect(steps).toContainText("Counting the cards.");
    const script = steps.locator("li.script > details");
    await script.locator(":scope > summary").click();
    await expect(script.getByLabel("Calls", { exact: true })).toContainText("board.count");
    // Under the pack call, what its library did, collapsed to a count.
    const lib = script.locator("details.lib");
    await expect(lib.locator("summary")).toHaveText("1 inner call, 1 log line");
    await lib.locator("summary").click();
    await expect(lib.getByLabel("Inner calls")).toContainText("db.list");
    await expect(lib.getByLabel("Inner calls")).toContainText("cards");
    await expect(lib.getByLabel("Library logs")).toHaveText("listed 0 cards");
    await expect(script.getByLabel("Code")).toContainText("return await clax.board.count();");
    await expect(steps.locator(".finish")).toContainText("Done");

    // A reload keeps the run open.
    await page.reload();
    await expect(page.getByRole("list", { name: "Steps" })).toContainText("Counting the cards.");
    expect(fake.left()).toBe(0);

    if (SHOTS) {
      mkdirSync(SHOTS, { recursive: true });
      for (const [size, viewport] of [["desktop", { width: 1440, height: 900 }], ["phone", { width: 390, height: 844 }]] as const) {
        await page.setViewportSize(viewport);
        for (const theme of ["light", "dark"] as const) {
          await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
          await page.goto(`${d.base}/inspect/${id}?file=packs%2Fboard%2Flib.js`);
          await expect(page.getByRole("region", { name: "Contents" })).toContainText("return 3;");
          await page.screenshot({ path: `${SHOTS}/inspect-files-${theme}-${size}.png`, fullPage: true });
          expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(viewport.width);
          await page.goto(`${d.base}/inspect/${id}?tab=runs&run=${run.id}`);
          await expect(page.getByRole("list", { name: "Steps" })).toContainText("Counting the cards.");
          const card = page.locator("li.script > details");
          await card.locator(":scope > summary").click();
          await card.locator("details.lib summary").click();
          await expect(card.getByLabel("Inner calls")).toContainText("db.list");
          await page.screenshot({ path: `${SHOTS}/inspect-run-${theme}-${size}.png`, fullPage: true });
          expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(viewport.width);
        }
      }
    }
  } finally {
    await d.stop();
    await fake.stop();
  }
});

test("Checks shows a proposed version with its checks and its files compared with its base", async ({ page, daemon: d }) => {
  const { artifact } = await publish(d.base, d.token, "Board", FILES);
  const id = artifact.id;
  // A version that changes the pack's library is proposed, checked and published.
  await publish(d.base, d.token, "Board", { ...FILES, "packs/board/lib.js": FILES["packs/board/lib.js"].replace("return 2;", "return 3;") }, 1, id);
  await page.goto(`${d.base}/inspect/${id}?tab=checks`);
  const row = page.locator(".icandrow").first();
  await expect(row).toContainText("published as v2");
  await row.getByRole("button").click();
  await expect(page.locator(".ichecks")).toContainText("cases:board");
  const lib = page.locator(".icfile.changed", { hasText: "packs/board/lib.js" });
  await lib.getByRole("button").click();
  await expect(page.getByLabel("What changed in packs/board/lib.js")).toContainText("+   return 3;");
});
