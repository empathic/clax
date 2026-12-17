// How a person reaches an artifact's threads (web/shell/src/ui/MoreMenu.svelte,
// Rail.svelte, PhoneTabs.svelte): the top bar has no Threads button. Wider
// than a phone, the closed sidebar's strip (docked left or right, with a
// thread) shows them, and the more menu leads with Show threads or Hide
// threads at every such width, the way in where there is no strip (no
// thread, the drawer at the bottom or floating). On a phone the Threads
// tab is unchanged. While an agent's question about the artifact is open,
// the strip and the more menu's button carry a dot. Hiding the threads
// leaves focus on what shows them again.
import type { Page } from "@playwright/test";
import { test, expect, type Daemon, openArtifact, postThread, publishAs, registerSession } from "./fixtures";
import { ask } from "./questions-helpers";
import { moreButton, threadsStrip, threadsTab } from "./threads-helpers";
import { walkthroughShot } from "./walkthrough";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const DESKTOP = { width: 1280, height: 800 };
const PAGE = "<main><h2>Goals</h2><p>Ship the roadmap.</p><h2>Risks</h2><p>None we know of.</p></main>";

/** Publishes an artifact with `threads` threads, the drawer as `layout` (this browser's), and opens it. */
async function open(page: Page, name: string, threads: number, layout?: "bottom" | "float"): Promise<{ aid: string; sid: string }> {
  const s = await registerSession(d.base, d.token, "claude", `reach-${name}`);
  const { artifact } = await publishAs(d.base, d.token, s.id, `Roadmap ${name}`, { "index.html": PAGE });
  for (let i = 0; i < threads; i++) await postThread(d.base, artifact.id, `Thread ${i + 1} on the goals`);
  if (layout) await page.addInitScript(l => { try { localStorage.setItem("clax.drawer", JSON.stringify({ layout: l, w: 392, h: 280 })); } catch { /* none */ } }, layout);
  await openArtifact(page, d.base, artifact.id, 1);
  await expect(moreButton(page)).toBeVisible();
  return { aid: artifact.id, sid: s.id };
}

const sidebar = (page: Page) => page.locator("aside.sidebar");
const item = (page: Page) => page.getByRole("menuitem", { name: /threads/ });
/** The drawer's own Hide threads, pressed from the keyboard. */
async function hideFromDrawer(page: Page) {
  await page.locator(".drawer").getByRole("button", { name: "Hide threads" }).focus();
  await page.keyboard.press("Enter");
  await expect(sidebar(page)).toBeHidden();
}

test.describe("wider than a phone", () => {
  test.use({ viewport: DESKTOP });

  test("the top bar has no Threads button; with a thread the strip shows the threads and takes focus back when they hide", async ({ page }) => {
    await open(page, "strip", 2);
    await expect(sidebar(page).locator(".thread-card")).toHaveCount(2);
    await expect(page.locator('.topbar [data-shell-control="threads"]')).toHaveCount(0);
    await expect(page.locator(".topbar").getByRole("button", { name: /^Threads/ })).toHaveCount(0);
    await hideFromDrawer(page);
    // Focus goes to the strip, which shows them again.
    await expect(threadsStrip(page)).toBeFocused();
    await expect(threadsStrip(page)).toHaveAccessibleName("Threads: 2 pending, 2 need you. Show threads");
    await page.mouse.move(0, 0);
    await walkthroughShot(page, "desktop-strip");
    await threadsStrip(page).click();
    await expect(sidebar(page).locator(".thread-card")).toHaveCount(2);
    await expect(threadsStrip(page)).toHaveCount(0);
    await walkthroughShot(page, "desktop-sidebar-open");
    // The menu reads as the sidebar is.
    await moreButton(page).click();
    await expect(item(page).first()).toHaveAccessibleName("Hide threads, 2 open");
    await page.keyboard.press("Escape");
  });

  test("with no thread there is no strip: the more menu's Show threads and Hide threads show and hide them, and focus goes back to its button", async ({ page }) => {
    await open(page, "menu", 0);
    await expect(sidebar(page)).toBeVisible();
    await hideFromDrawer(page);
    await expect(page.locator(".viewer > .rail")).toHaveCount(0);
    // No strip: focus goes to the more menu's button, whose menu shows them again.
    await expect(moreButton(page)).toBeFocused();
    await page.keyboard.press("Enter");
    const first = page.getByRole("menuitem").first();
    await expect(first).toBeFocused();
    await expect(first).toHaveText("Show threads 0");
    await expect(first).toHaveAccessibleName("Show threads, 0 open");
    // First among the view's own items, before Open raw.
    await expect(page.getByRole("menuitem").nth(1)).toHaveText("Open raw");
    await walkthroughShot(page, "more-menu-threads", { clip: page.locator(".more-menu"), pad: 56 });
    await page.keyboard.press("Enter");
    await expect(sidebar(page)).toBeVisible();
    await expect(page.getByRole("menu")).toHaveCount(0);
    await expect(moreButton(page)).toBeFocused();
    await moreButton(page).click();
    await expect(page.getByRole("menuitem").first()).toHaveText("Hide threads 0");
    await page.getByRole("menuitem").first().click();
    await expect(sidebar(page)).toBeHidden();
  });

  for (const layout of ["bottom", "float"] as const) {
    test(`with the drawer ${layout === "float" ? "floating" : "at the bottom"}, a thread and no strip, the more menu shows and hides the threads`, async ({ page }) => {
      await open(page, layout, 1, layout);
      await expect(page.locator(".drawer .thread-card")).toHaveCount(1);
      await hideFromDrawer(page);
      await expect(page.locator(".viewer > .rail")).toHaveCount(0);
      await expect(moreButton(page)).toBeFocused();
      await moreButton(page).click();
      await expect(page.getByRole("menuitem").first()).toHaveText("Show threads 1");
      if (layout === "float") await walkthroughShot(page, "floating-layout");
      await page.getByRole("menuitem").first().click();
      await expect(page.locator(".drawer .thread-card")).toHaveCount(1);
    });
  }

  test("while an agent's question is open, the strip and the more menu's button carry a dot, which moves nothing; with the threads shown the button's goes", async ({ page }) => {
    const { aid, sid } = await open(page, "question", 1);
    await expect(sidebar(page).locator(".thread-card")).toHaveCount(1);
    await hideFromDrawer(page);
    await expect(threadsStrip(page)).toBeVisible();
    const before = { strip: await threadsStrip(page).boundingBox(), more: await moreButton(page).boundingBox(), stage: await page.locator(".stage").boundingBox() };
    await expect(page.locator(".viewer .rail-q.on")).toHaveCount(0);
    await ask(d.base, d.token, sid, { source: "ask", artifact_id: aid, questions: [{ question: "Should the goals lead?", header: "Goals", options: [{ label: "Yes" }, { label: "No" }] }] });
    await expect(page.locator(".viewer .rail-q.on")).toHaveCount(1);
    await expect(page.locator(".topbar .more.asks")).toHaveCount(1);
    await expect(threadsStrip(page)).toHaveAccessibleName("Threads: 1 pending, 1 needs you, a question for you. Show threads");
    await expect(moreButton(page)).toHaveAccessibleName("More, a question for you");
    // The dot on the button is drawn over its corner, its own box.
    const dot = await moreButton(page).evaluate(b => { const s = getComputedStyle(b, "::after"); return { position: s.position, w: s.width, bg: s.backgroundColor }; });
    expect(dot.position).toBe("absolute");
    expect(dot.w).toBe("7px");
    expect({ strip: await threadsStrip(page).boundingBox(), more: await moreButton(page).boundingBox(), stage: await page.locator(".stage").boundingBox() }).toEqual(before);
    await page.mouse.move(0, 0);
    await walkthroughShot(page, "question-dots");
    await threadsStrip(page).click();
    await expect(sidebar(page)).toBeVisible();
    await expect(page.locator(".topbar .more.asks")).toHaveCount(0);
    await expect(moreButton(page)).toHaveAccessibleName("More");
  });
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("Threads stays a tab with its count, and the more menu has no Threads item", async ({ page }) => {
    await open(page, "phone", 1);
    await expect(threadsTab(page)).toHaveText("Threads 1");
    await expect(threadsTab(page)).toHaveAttribute("aria-pressed", "false");
    await page.mouse.move(0, 0);
    await walkthroughShot(page, "phone-tab");
    await moreButton(page).click();
    await expect(page.getByRole("menuitem").first()).toHaveText("Versions");
    await expect(item(page)).toHaveCount(0);
    await page.keyboard.press("Escape");
    await threadsTab(page).click();
    await expect(sidebar(page).locator(".thread-card")).toHaveCount(1);
  });
});
