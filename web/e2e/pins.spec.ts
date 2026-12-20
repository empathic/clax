// A pin shows its thread in place: hovered, its card opens beside it and
// closes once the pointer leaves; pressed, the card stays (reply, resolve,
// Activity →) until ×, Escape or a press outside. The top bar's Pins switch
// hides every pin for the tab's session; posting a comment turns them on.
import { type Page } from "@playwright/test";
import { test, expect, type Daemon, api, commentModeIn, openArtifact, postThread, publish, publishAs, registerSession } from "./fixtures";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const PAGE = `<main><div style="height:240px"></div><h2>Quarterly goals</h2><p>Grow revenue and keep costs flat this quarter.</p><h3>Hiring</h3><div style="height:2000px"></div></main>`;
const DESKTOP = { width: 1280, height: 860 };
/** Narrower than 900 px the drawer starts closed. */
const NARROW = { width: 880, height: 860 };
/** The drawer's thread list, open. */
const drawerList = (page: Page) => page.locator(".viewer aside.sidebar");

/** `session`: the agent session that publishes it, which a Send then waits on. */
async function withThread(page: Page, title: string, size = DESKTOP, session?: string) {
  await page.setViewportSize(size);
  const { artifact } = session ? await publishAs(d.base, d.token, session, title, { "index.html": PAGE }) : await publish(d.base, d.token, title, { "index.html": PAGE });
  const t = await postThread(d.base, artifact.id, "Make this two columns.");
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  const pin = page.locator("button.thread-pin");
  await expect(pin).toHaveCount(1);
  return { artifact, t, frame, pin };
}

test("hovering a pin shows its whole thread beside it, without opening the drawer, and leaving closes it", async ({ page }) => {
  const { pin } = await withThread(page, "Pin hover", NARROW);
  await expect(drawerList(page)).toHaveCount(0);
  const card = page.locator(".pin-card");
  await pin.hover();
  await expect(card).toBeVisible();
  await expect(card.locator(".pc-head .pc-anchor")).toContainText("h2");
  await expect(card.locator(".pc-head .pc-st")).toHaveText("Send");
  await expect(card).toContainText("Make this two columns.");
  await expect(card.getByRole("combobox", { name: "Reply" })).toBeVisible();
  // Beside the pin, not over it.
  const p = (await pin.boundingBox())!, c = (await card.boundingBox())!;
  expect(c.x >= p.x + p.width || c.x + c.width <= p.x).toBe(true);
  // Into the card and out again: it closes shortly after the pointer leaves.
  await card.hover();
  await expect(card).toBeVisible();
  await page.mouse.move(5, NARROW.height - 5);
  await expect(card).toHaveCount(0);
  await expect(drawerList(page)).toHaveCount(0);
});

test("a pressed pin's card stays, follows its pin as the page scrolls, replies there and closes on Escape", async ({ page }) => {
  const { pin, frame, artifact, t } = await withThread(page, "Pin press");
  await pin.click();
  const card = page.locator(".pin-card");
  await expect(card).toBeVisible();
  await expect(pin).toHaveAttribute("aria-expanded", "true");
  await page.mouse.move(5, DESKTOP.height - 5);
  await expect(card).toBeVisible();
  // The press brought the thread into view: wait until its pin is still.
  let last = -1;
  await expect.poll(async () => { const y = (await pin.boundingBox())!.y; const still = y === last; last = y; return still; }).toBe(true);
  // It follows its pin as the page scrolls.
  const before = (await card.boundingBox())!.y;
  const pinBefore = (await pin.boundingBox())!.y;
  await frame.evaluate(() => window.scrollBy(0, 40));
  await expect.poll(async () => (await pin.boundingBox())?.y).not.toBe(pinBefore);
  await expect.poll(async () => Math.round((await card.boundingBox())!.y - before)).toBe(Math.round((await pin.boundingBox())!.y - pinBefore));
  // A reply from the card posts on the thread.
  const box = card.getByRole("combobox", { name: "Reply" });
  await box.fill("And a third column.");
  await card.getByRole("button", { name: "Reply", exact: true }).click();
  await expect(card.locator(".msg")).toHaveCount(2);
  const res = await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads/${t.id}`);
  expect(JSON.stringify(res)).toContain("And a third column.");
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
});

test("Activity → opens the drawer on the thread and closes the card; Resolve resolves it and closes the card", async ({ page }) => {
  const { pin } = await withThread(page, "Pin actions", NARROW);
  await pin.click();
  const card = page.locator(".pin-card");
  await expect(card).toBeVisible();
  await expect(drawerList(page)).toHaveCount(0);
  // At the card's width the head keeps its anchor label readable: the two
  // text buttons are icons, still named, titled, and the label at least 96 px.
  await expect(card.locator(".pc-head")).toHaveClass(/compact/);
  expect((await card.locator(".pc-anchor").boundingBox())!.width).toBeGreaterThanOrEqual(96);
  await expect(card.locator(".pc-head .pc-act")).toHaveText("→");
  await expect(card.locator(".pc-head .pc-act")).toHaveAttribute("title", "Show this thread in Activity");
  await card.getByRole("button", { name: /^Activity/ }).click();
  await expect(card).toHaveCount(0);
  await expect(drawerList(page)).toBeVisible();
  await pin.click();
  await card.locator(".pc-head").getByRole("button", { name: "Resolve" }).click();
  await expect(card).toHaveCount(0);
  await expect(pin).toHaveCount(0);
  // Focus goes to the toast's Undo, not to <body>: Enter undoes it.
  const undo = page.locator(".toast-host .toast-act");
  await expect(undo).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(pin).toHaveCount(1);
});

test("a tall card whose pin is near the stage's foot flips above it and keeps its reply row wholly in view", async ({ page }) => {
  await page.setViewportSize(DESKTOP);
  const low = `<main><div style="height:${DESKTOP.height - 150}px"></div><h2>Low heading</h2></main>`;
  const { artifact } = await publish(d.base, d.token, "Pin low", { "index.html": low });
  const t = await postThread(d.base, artifact.id, "This heading needs a better name.");
  for (const body of ["Something shorter, maybe.", "Or a question instead of a statement?", "Whatever we pick, keep it under five words.", "And lower case, as the others are."]) {
    await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads/${t.id}/comments`, { method: "POST", body: JSON.stringify({ body }) });
  }
  await openArtifact(page, d.base, artifact.id, 1);
  const pin = page.locator("button.thread-pin");
  await expect(pin).toHaveCount(1);
  await pin.click();
  const card = page.locator(".pin-card");
  await expect(card).toBeVisible();
  const go = card.locator(".split .go");
  await expect(go).toBeVisible();
  const p = (await pin.boundingBox())!;
  expect(p.y + p.height).toBeGreaterThan(DESKTOP.height - 120);
  // Above its pin rather than cut by the window's foot, and wholly inside it.
  await expect.poll(async () => { const c = (await card.boundingBox())!; return c.y >= 0 && c.y + c.height <= DESKTOP.height; }).toBe(true);
  const c = (await card.boundingBox())!;
  expect(c.y + c.height).toBeLessThanOrEqual(p.y + p.height + 8);
  const b = (await go.boundingBox())!;
  expect(b.y).toBeGreaterThanOrEqual(c.y);
  expect(b.y + b.height).toBeLessThanOrEqual(Math.min(c.y + c.height, DESKTOP.height));
  // Its head and its reply box stay in view while the messages scroll.
  await card.evaluate(el => { el.scrollTop = 0; });
  const head = card.locator(".pc-head");
  const box = card.getByRole("combobox", { name: "Reply" });
  const top = (await head.boundingBox())!.y;
  await card.evaluate(el => { el.scrollTop = el.scrollHeight; });
  expect((await head.boundingBox())!.y).toBe(top);
  const r = (await box.boundingBox())!;
  expect(r.y + r.height).toBeLessThanOrEqual(c.y + c.height);
});

test("a press inside the agent card a pin's card opened leaves the pin's card open", async ({ page }) => {
  const s = await registerSession(d.base, d.token, "claude", "pin-agent-card");
  const { pin, artifact, t } = await withThread(page, "Pin agent card", DESKTOP, s.id);
  await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads/${t.id}/send`, { method: "POST", body: "{}" });
  await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads/${t.id}/comments`, { method: "POST", session: s.id, body: JSON.stringify({ body: "Two columns now.", author_kind: "agent" }) });
  await pin.click();
  const card = page.locator(".pin-card");
  await card.locator(".msg.agent .author button.agent-name").click();
  const agent = page.locator(".agent-card");
  await expect(agent).toBeVisible();
  await agent.locator("h3").click();
  await expect(card).toBeVisible();
  await expect(agent).toBeVisible();
});

test("the Pins switch hides every pin for the tab's session, counts them, and a posted comment turns them back on", async ({ page }) => {
  const { artifact, pin } = await withThread(page, "Pins switch");
  const sw = page.locator(".topbar button.pins-switch");
  await expect(sw).toHaveAttribute("aria-pressed", "true");
  await expect(sw).toHaveText("Pins");
  await sw.click();
  await expect(pin).toHaveCount(0);
  await expect(sw).toHaveAttribute("aria-pressed", "false");
  await expect(sw).toHaveText("Pins off · 1");
  // Kept across a reload in this tab.
  await page.reload();
  await expect(page.locator(".topbar button.pins-switch")).toHaveText("Pins off · 1");
  await expect(page.locator("button.thread-pin")).toHaveCount(0);
  // Comment mode still works while the pins are off, and posting turns them on.
  const f = await openArtifact(page, d.base, artifact.id, 1);
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await commentModeIn(f);
  await f.locator("h3").hover();
  await f.locator("h3").click();
  const composer = page.locator(".composer");
  await composer.locator("textarea").fill("Who are we hiring?");
  await composer.getByRole("button", { name: /^Post/ }).click();
  await expect(page.locator(".topbar button.pins-switch")).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator("button.thread-pin")).toHaveCount(2);
});

test("a pin is neutral while an agent has its thread, and takes the people colour once the agent answers", async ({ page }) => {
  const s = await registerSession(d.base, d.token);
  const { artifact, t, pin } = await withThread(page, "Pin tones", DESKTOP, s.id);
  await expect(pin).not.toHaveClass(/\bag\b/);
  // Sent from the pin's card, the thread is the agent's: its pin goes neutral.
  await pin.click();
  await page.locator(".pin-card").getByRole("button", { name: /^Send to / }).click();
  await expect(pin).toHaveClass(/\bag\b/);
  await expect(page.locator(".pin-card .pc-st")).toHaveText("sent");
  await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads/${t.id}/comments`, { method: "POST", session: s.id, body: JSON.stringify({ body: "Which columns?", author_kind: "agent" }) });
  await expect(pin).not.toHaveClass(/\bag\b/);
});

test("a focused pin shows its card, inert until Enter keeps it; then Tab goes into the card and Escape returns to the pin", async ({ page }) => {
  const { pin } = await withThread(page, "Pin keys");
  const card = page.locator(".pin-card");
  await pin.focus();
  await expect(card).toBeVisible();
  await expect(card).toHaveAttribute("inert", "");
  await page.keyboard.press("Enter");
  await expect(card).not.toHaveAttribute("inert", "");
  await page.keyboard.press("Tab");
  await expect.poll(() => card.evaluate(c => c.contains(document.activeElement))).toBe(true);
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  await expect(pin).toBeFocused();
});
