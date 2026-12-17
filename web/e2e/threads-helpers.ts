// Showing and hiding an artifact page's threads the way a person does at
// the page's width: the top bar has no Threads button. On a phone the
// Threads tab; wider, the strip the closed sidebar leaves on its edge
// (docked left or right, with a thread), else the more menu's Show threads
// or Hide threads.
import type { Page } from "@playwright/test";
import { expect } from "./fixtures";

/** The phone's Threads tab. */
export const threadsTab = (page: Page) => page.locator('.phone-tabs [data-shell-control="threads"]');
/** The strip a closed sidebar leaves on its edge. */
export const threadsStrip = (page: Page) => page.locator(".viewer button.rail");
/** The top bar's more menu button. */
export const moreButton = (page: Page) => page.locator(".topbar .more > button.icon");

/** Picks the more menu's threads item, `verb` ("Show" or "Hide"). */
export async function viaMore(page: Page, verb: "Show" | "Hide"): Promise<void> {
  await moreButton(page).click();
  await page.getByRole("menuitem", { name: new RegExp(`^${verb} threads`) }).click();
}

/** Whether the threads show: the sidebar, or the phone's sheet. */
export const threadsShown = (page: Page) => page.locator("aside.sidebar").isVisible();

/** Shows the threads, unless they show: the Threads tab where it shows,
 * else the strip where it shows (its box shows before its code is in),
 * else the more menu's Show threads. It first waits for the top bar's
 * controls, which show once the view is ready. */
export async function showThreads(page: Page): Promise<void> {
  await expect(moreButton(page)).toBeVisible();
  if (await threadsShown(page)) return;
  if (await threadsTab(page).isVisible()) await threadsTab(page).click();
  else if (await page.locator(".viewer > aside.rail").isVisible()) await threadsStrip(page).click();
  else await viaMore(page, "Show");
  await expect(page.locator("aside.sidebar")).toBeVisible();
}

/** Hides the threads, if they show: the phone's Page tab, else the more
 * menu's Hide threads. */
export async function hideThreads(page: Page): Promise<void> {
  if (!(await threadsShown(page))) return;
  const pageTab = page.locator(".phone-tabs").getByRole("button", { name: "Page" });
  if (await pageTab.isVisible()) await pageTab.click();
  else await viaMore(page, "Hide");
  await expect(page.locator("aside.sidebar")).toBeHidden();
}
