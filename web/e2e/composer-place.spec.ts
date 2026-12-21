import { type Page } from "@playwright/test";
import { test, expect, type Daemon, commentModeIn, openArtifact, publish } from "./fixtures";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const STYLE = `<style>body{margin:0;font:16px/24px sans-serif}main{padding:16px}#para{width:280px}#tall{height:2000px}</style>`;
const INDEX = `<!doctype html><html><head><title>Place</title>${STYLE}</head><body><main><h1 id="title">Quarterly goals</h1><p id="para">Grow revenue and keep costs flat.</p><div id="tall"></div></main></body></html>`;

type Box = { x: number; y: number; width: number; height: number };
const overlaps = (a: Box, b: Box) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

/** Comments on `#para`: the composer opens; the paragraph's box in the page's coordinates. */
async function pick(page: Page) {
  const frame = await openArtifact(page, d.base, (await publish(d.base, d.token, `Place`, { "index.html": INDEX })).artifact.id, 1);
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await commentModeIn(frame);
  const para = frame.locator("#para");
  await para.hover();
  await para.click();
  const composer = page.locator(".composer");
  await expect(composer).toBeVisible();
  const fb = (await page.locator("iframe.frame").boundingBox())!;
  const pb = (await para.boundingBox())!;
  return { composer, para: pb, frame: fb };
}

{
  test(`the composer opens beside its pick, covering none of it, and its grip moves it by drag (Escape puts it back) and by the arrow keys`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    const { composer, para } = await pick(page);
    const at = (await composer.boundingBox())!;
    expect(overlaps(at, para), "the pick stays in view").toBe(false);
    expect(at.y, "under the pick").toBeGreaterThan(para.y + para.height);
    expect(Math.abs(at.x - para.x), "lined up with the pick's left").toBeLessThan(2);
    await expect(composer.locator("textarea")).toBeFocused();

    // A drag moves it; Escape during a drag puts it back.
    const grip = composer.getByRole("button", { name: "Move the comment box" });
    const g = (await grip.boundingBox())!;
    await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
    await page.mouse.down();
    await page.mouse.move(g.x + 200, g.y + 120, { steps: 6 });
    await expect.poll(async () => Math.round((await composer.boundingBox())!.x - at.x)).toBeGreaterThan(150);
    await page.keyboard.press("Escape");
    await page.mouse.up();
    await expect(composer, "Escape in a drag closes nothing").toBeVisible();
    expect((await composer.boundingBox())!.x).toBeCloseTo(at.x, 0);

    // A whole drag keeps it where it was put.
    await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
    await page.mouse.down();
    await page.mouse.move(g.x + g.width / 2 + 300, g.y + g.height / 2 + 100, { steps: 6 });
    await page.mouse.up();
    const put = (await composer.boundingBox())!;
    expect(put.x - at.x).toBeCloseTo(300, 0);
    expect(put.y - at.y).toBeCloseTo(100, 0);
    await composer.locator("textarea").fill("kept where it was put");
    expect((await composer.boundingBox())!.x).toBeCloseTo(put.x, 0);

    // By keyboard: 8 px a press, 40 with Shift; never past the stage.
    await grip.focus();
    await page.keyboard.press("ArrowLeft");
    expect((await composer.boundingBox())!.x).toBeCloseTo(put.x - 8, 0);
    await page.keyboard.press("Shift+ArrowUp");
    expect((await composer.boundingBox())!.y).toBeCloseTo(put.y - 40, 0);
    for (let i = 0; i < 40; i++) await page.keyboard.press("Shift+ArrowRight");
    const stage = (await page.locator(".stage").boundingBox())!;
    const edge = (await composer.boundingBox())!;
    expect(edge.x + edge.width).toBeCloseTo(stage.x + stage.width - 16, 0);
    await expect(composer.locator("textarea")).toHaveValue("kept where it was put");
  });

  test(`at phone width the composer stays the sheet at the stage's foot, with no grip`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const { composer } = await pick(page);
    await expect(composer.getByRole("button", { name: "Move the comment box" })).toHaveCount(0);
    const b = (await composer.boundingBox())!;
    expect(b.x).toBe(0);
    expect(b.width).toBe(390);
  });
}
