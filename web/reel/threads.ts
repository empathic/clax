// Showing and hiding an artifact page's threads in a vignette, as a person
// does at its width: the top bar has no Activity button. Wider than a phone,
// the expand control of the strip the closed drawer leaves (docked left or
// right) and the drawer's own collapse control, else the more menu's Show
// activity or Hide activity. On camera the director's pointer presses them;
// off camera they are pressed in the page, with no pointer moved.
import type { Locator, Page } from "@playwright/test";
import { quietIn } from "./camera.ts";
import type { Director } from "./director.ts";

const MORE = ".topbar .more > button.icon";
const STRIP = ".viewer .rail-toggle";
const COLLAPSE = ".drawer .drawer-toggle";
const item = (page: Page, verb: "Show" | "Hide") => page.getByRole("menuitem", { name: new RegExp(`^${verb} activity`) });
const shown = (page: Page) => page.locator("aside.sidebar").isVisible();

/** Presses `sel` (or the more menu's `verb` item) in `page` without moving the pointer. */
async function press(page: Page, sel: string | "Show" | "Hide"): Promise<void> {
  const expr = sel === "Show" || sel === "Hide"
    ? `[...document.querySelectorAll('.more-menu [role="menuitem"]')].find(e => e.textContent.startsWith(${JSON.stringify(`${sel} activity`)})).click()`
    : `document.querySelector(${JSON.stringify(sel)}).click()`;
  await quietIn(page, page.mainFrame(), expr);
}

/** Shows `page`'s threads unless they show: on camera with `d`, else off it. */
export async function showThreads(page: Page, d?: Director): Promise<void> {
  await page.locator(MORE).waitFor({ state: "visible" });
  if (await shown(page)) return;
  const viaStrip = await page.locator(STRIP).isVisible();
  if (d) {
    const click = (l: Locator) => d.click(l);
    if (viaStrip) await click(page.locator(STRIP));
    else { await click(page.locator(MORE)); await click(item(page, "Show")); }
  } else if (viaStrip) await press(page, STRIP);
  else { await press(page, MORE); await item(page, "Show").waitFor(); await press(page, "Show"); }
  await page.locator("aside.sidebar").waitFor({ state: "visible" });
}

/** Hides `page`'s threads if they show, off camera. */
export async function hideThreads(page: Page): Promise<void> {
  await page.locator(MORE).waitFor({ state: "visible" });
  if (!(await shown(page))) return;
  if (await page.locator(COLLAPSE).isVisible()) await press(page, COLLAPSE);
  else { await press(page, MORE); await item(page, "Hide").waitFor(); await press(page, "Hide"); }
  await page.locator("aside.sidebar").waitFor({ state: "hidden" });
  // Collapsing hands the focus to what expands the drawer again (the strip's
  // control, else the more menu's button): its focus ring, from a press made
  // off camera, would stand on film with no press seen.
  await quietIn(page, page.mainFrame(), `document.activeElement?.matches(${JSON.stringify(`${STRIP}, ${MORE}`)}) && document.activeElement.blur()`);
}
