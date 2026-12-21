// A pin shows its thread in place: hovered, its card opens beside it and
// closes once the pointer leaves; pressed, the card stays (reply, resolve,
// Activity →) until ×, Escape or a press outside. The Pins switch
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
  await expect(card.locator(".pc-head .pc-st")).toHaveText("not sent");
  // A state, not a verb, and its title says what it means and how to act on it.
  await expect(card.locator(".pc-head .pc-st")).toHaveAttribute("title", "No agent has this thread yet. Send it below, or mention one with @");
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
  // At the card's width the head's buttons keep their words (the anchor
  // label gives way first), and rest as buttons: a hairline edge each,
  // unlike the state pill, which has none.
  await expect(card.locator(".pc-head")).not.toHaveClass(/compact/);
  await expect(card.locator(".pc-head .pc-res")).toHaveText(/^✓\s?Resolve$/);
  await expect(card.locator(".pc-head .pc-act")).toHaveText("Activity →");
  await expect(card.locator(".pc-head .pc-act")).toHaveAttribute("title", "Show this thread in Activity");
  const edge = (sel: string) => card.locator(sel).evaluate(e => { const c = getComputedStyle(e); return c.borderTopWidth !== "0px" && c.borderTopStyle !== "none" && c.borderTopColor !== "rgba(0, 0, 0, 0)"; });
  for (const b of [".pc-res", ".pc-act"]) expect(await edge(`.pc-head ${b}`)).toBe(true);
  // No × in the head: its close control is out of sight until focused, and still named for assistive technology.
  const closer = card.getByRole("button", { name: "Close" });
  await expect(closer).toHaveCount(1);
  expect(await closer.evaluate(e => getComputedStyle(e).clipPath)).toBe("inset(50%)");
  expect(await edge(".pc-head .pc-st")).toBe(false);
  // The anchor label shows only where it is readable, and never pushes a button out of the card.
  const head = (await card.locator(".pc-head").boundingBox())!;
  const x = (await card.locator(".pc-head .pc-act").boundingBox())!;
  expect(x.x + x.width).toBeLessThanOrEqual(head.x + head.width + 0.5);
  const label = card.locator(".pc-head .pc-anchor");
  if (await label.isVisible()) expect((await label.boundingBox())!.width).toBeGreaterThanOrEqual(48);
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

/** Whether the card's newest message ends above its reply row, nothing of it under the row or its fade. */
const newestClear = (page: Page) => page.locator(".pin-card").evaluate(c => {
  const msgs = c.querySelectorAll(".msg");
  const last = msgs[msgs.length - 1]?.getBoundingClientRect();
  const reply = c.querySelector(".reply")?.getBoundingClientRect();
  return !!last && !!reply && last.bottom <= reply.top && last.top >= c.querySelector(".pc-head")!.getBoundingClientRect().bottom;
});

test("a card shows its newest message whole above its reply row: at rest nothing fades over it, and capped it opens at its end and stays there as the reply grows", async ({ page }) => {
  const { artifact, t, pin } = await withThread(page, "Pin newest");
  await pin.click();
  const card = page.locator(".pin-card");
  await expect(card).toBeVisible();
  // Short, uncapped: the reply row sits after the message and nothing fades over it.
  await expect.poll(() => newestClear(page)).toBe(true);
  await expect(card).not.toHaveAttribute("data-under");
  // The row's shadow eases in: read once it has settled.
  const fade = () => card.locator(".reply").evaluate(e => / -10px /.test(` ${getComputedStyle(e).boxShadow} `));
  await expect.poll(fade).toBe(false);
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  const long = "A remark long enough to take several lines of the card, so that a few of them fill it past its cap and its messages scroll. ".repeat(3);
  for (let i = 0; i < 3; i++) await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads/${t.id}/comments`, { method: "POST", body: JSON.stringify({ body: `${i + 1}. ${long}` }) });
  await expect(card).toHaveCount(0);
  await pin.click();
  await expect(card).toBeVisible();
  await expect.poll(() => card.evaluate(c => c.scrollHeight > c.clientHeight + 1)).toBe(true);
  // Capped, it opens at its end: the newest message whole above the reply row.
  await expect.poll(() => newestClear(page)).toBe(true);
  await expect(card).not.toHaveAttribute("data-under");
  // A reply of several lines grows the row (its route and button wrap too); the newest message stays whole above it.
  await card.getByRole("combobox", { name: "Reply" }).fill("One\nTwo\nThree\nFour");
  await expect.poll(() => newestClear(page)).toBe(true);
  // Scrolled up, the messages pass under the row, which says so with its fade.
  await card.evaluate(c => { c.scrollTop = 0; });
  await expect(card).toHaveAttribute("data-under", "");
  await expect.poll(fade).toBe(true);
});

// Ten threads on ten headings in the page's first screen: in the drawer the
// last of them is well below its fold, in either tab.
const MANY = `<main>${Array.from({ length: 10 }, (_, i) => `<h3 id="h${i}" style="margin:0 0 40px">Heading ${i + 1}</h3>`).join("")}<div style="height:1200px"></div></main>`;
for (const where of ["Threads", "Timeline", "collapsed"] as const) {
  test(`Activity → brings the thread to the top of the drawer, its card open and its head in view, from a drawer ${where === "collapsed" ? "collapsed" : `open on ${where}`}`, async ({ page }) => {
    await page.setViewportSize(DESKTOP);
    const { artifact } = await publish(d.base, d.token, `Pin reveal ${where}`, { "index.html": MANY });
    let last = "";
    for (let i = 0; i < 10; i++) last = (await postThread(d.base, artifact.id, `Thread on heading ${i + 1}: ${"a longer remark that takes a few lines in the drawer. ".repeat(3)}`, `#h${i}`)).id;
    await openArtifact(page, d.base, artifact.id, 1);
    const pin = page.locator(`button.thread-pin[data-pin="${last}"]`);
    await expect(pin).toBeVisible();
    const list = drawerList(page);
    if (where === "collapsed") {
      await page.getByRole("button", { name: "Collapse activity" }).click();
      await expect(list).toHaveCount(0);
    } else {
      await list.getByRole("tab", { name: new RegExp(`^${where}`) }).click();
      await list.evaluate(e => { e.scrollTop = 0; });
    }
    await pin.click();
    await page.locator(".pin-card").getByRole("button", { name: /^Activity/ }).click();
    await expect(page.locator(".pin-card")).toHaveCount(0);
    // Its card in the drawer (not the pin card's), open, its head near the top of the drawer's scroll area.
    const card = list.locator(`.thread-card[data-thread="${last}"]`);
    await expect(card).toBeVisible();
    const head = where === "Threads" || where === "collapsed" && await list.getByRole("tab", { name: /^Threads/ }).getAttribute("aria-selected") === "true"
      ? card : list.locator(`.tl-row[data-row="${last}"]`);
    await expect(head).toBeVisible();
    // Focus goes to the thread's head there, not back to the pin, whose focus would open its card again.
    await expect(card.locator("button.card-head")).toBeFocused();
    await expect(pin).not.toBeFocused();
    // Wholly in view, and at the top, or as near it as the list's end allows.
    await expect.poll(async () => {
      const [h, l] = [(await head.boundingBox())!, (await list.boundingBox())!];
      const end = await list.evaluate(e => e.scrollTop >= e.scrollHeight - e.clientHeight - 1);
      return h.y >= l.y && (h.y - l.y <= 40 || end && h.y + Math.min(h.height, 120) <= l.y + l.height);
    }).toBe(true);
    expect(await list.evaluate(e => e.scrollTop)).toBeGreaterThan(0);
    await expect(page.locator(".pin-card")).toHaveCount(0);
  });
}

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

test("the Pins switch, in the drawer's tab row and the more menu, hides every pin for the tab's session, counts them, and a posted comment turns them back on", async ({ page }) => {
  const { artifact, pin } = await withThread(page, "Pins switch");
  // Not in the top bar itself.
  const named = { name: /^Pins( off · \d+)?$/ };
  await expect(page.locator(".topbar").getByRole("button", named)).toHaveCount(0);
  const sw = () => drawerList(page).getByRole("button", named);
  await expect(sw()).toHaveAttribute("aria-pressed", "true");
  await expect(sw()).toHaveText("Pins");
  await sw().click();
  await expect(pin).toHaveCount(0);
  await expect(sw()).toHaveAttribute("aria-pressed", "false");
  await expect(sw()).toHaveText("Pins off · 1");
  // Kept across a reload in this tab.
  await page.reload();
  await expect(sw()).toHaveText("Pins off · 1");
  await expect(page.locator("button.thread-pin")).toHaveCount(0);
  // With the drawer collapsed, the more menu shows and hides them.
  await page.getByRole("button", { name: "Collapse activity" }).click();
  await expect(drawerList(page)).toHaveCount(0);
  const more = page.getByRole("button", { name: "More", exact: true });
  await more.click();
  await page.getByRole("menuitem", { name: "Show pins, 1 on the page" }).click();
  await expect(page.locator("button.thread-pin")).toHaveCount(1);
  await expect(more).toBeFocused();
  await more.click();
  await page.getByRole("menuitem", { name: "Hide pins, 1 on the page" }).click();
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
  await expect(page.locator("button.thread-pin")).toHaveCount(2);
  await more.click();
  await expect(page.getByRole("menuitem", { name: "Hide pins, 2 on the page" })).toBeVisible();
});

test("the collapsed strip's Pins switch hides and shows every pin, and the drawer stays collapsed", async ({ page }) => {
  const { pin } = await withThread(page, "Strip pins");
  await page.getByRole("button", { name: "Collapse activity" }).click();
  await expect(drawerList(page)).toHaveCount(0);
  const strip = page.locator(".viewer aside.rail");
  const sw = strip.getByRole("button", { name: /^Pins( off · \d+)?$/ });
  await expect(sw).toHaveAttribute("aria-pressed", "true");
  await expect(sw).toHaveAttribute("title", "Hide pins on the page");
  await sw.click();
  await expect(pin).toHaveCount(0);
  await expect(sw).toHaveAttribute("aria-pressed", "false");
  await expect(sw).toHaveAccessibleName("Pins off · 1");
  await expect(sw).toHaveAttribute("title", "Show pins on the page");
  await expect(drawerList(page)).toHaveCount(0);
  // By keyboard, after the expand control.
  await page.getByRole("button", { name: /^Expand activity/ }).focus();
  await page.keyboard.press("Tab");
  await expect(sw).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator("button.thread-pin")).toHaveCount(1);
  await expect(drawerList(page)).toHaveCount(0);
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

test("a pin card's anchor label says what the comment is anchored to, and a press brings that part of the page into view", async ({ page }) => {
  await page.setViewportSize(DESKTOP);
  const low = `<main><div style="height:${DESKTOP.height - 180}px"></div><h2 id="x">Low heading</h2><div style="height:1600px"></div></main>`;
  const { artifact } = await publish(d.base, d.token, `Anchor label`, { "index.html": low });
  const tid = (await postThread(d.base, artifact.id, "About the low heading", "#x")).id;
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  await page.locator(`button.thread-pin[data-pin="${tid}"]`).click();
  const label = page.locator(".pin-card .pc-head button.pc-anchor");
  await expect(label).toHaveAttribute("title", /^Anchored to .* on the page\. Press to show it\.\nThe comment stays with this part of the page across versions\.$/);
  const y0 = await frame.evaluate(() => scrollY);
  // The label shows where the head has room beside its pill and buttons (`headFit`); a press works either way.
  if (await label.isVisible()) await label.click();
  else await label.dispatchEvent("click");
  // Brought to the frame's centre: the page scrolls down to it.
  await expect.poll(() => frame.evaluate(() => scrollY)).toBeGreaterThan(y0 + 50);
  await expect(page.locator(".pin-card")).toHaveCount(1);
});

test("a pin card that stays closes on a press in the page and keeps its reply draft; a click on its pin lets it go, and Enter there closes it", async ({ page }) => {
  const { pin, frame } = await withThread(page, "Pin dismiss");
  const card = page.locator(".pin-card");
  await pin.click();
  await expect(card).toBeVisible();
  await card.getByRole("combobox", { name: "Reply" }).fill("Half a thought");
  // A press in the page, away from the card: it closes.
  const fb = (await page.locator("iframe.frame").boundingBox())!;
  await page.mouse.click(fb.x + 20, fb.y + fb.height - 20);
  await expect(card).toHaveCount(0);
  await expect.poll(() => frame.evaluate(() => document.hasFocus())).toBe(true);
  // Opened again, its draft is there.
  await pin.click();
  await expect(card.getByRole("combobox", { name: "Reply" })).toHaveValue("Half a thought");
  // A click on the pin of the card that stays lets it go: a hover card, open while the pointer is on the pin or the card…
  await pin.click();
  await expect(card).toBeVisible();
  await expect(pin).toHaveAttribute("aria-expanded", "true");
  // …and gone once it leaves both.
  await page.mouse.move(5, DESKTOP.height - 5);
  await expect(card).toHaveCount(0);
  // Enter on the pin of a card that stays closes it.
  await pin.click();
  await expect(card).toBeVisible();
  await pin.focus();
  await page.keyboard.press("Enter");
  await expect(card).toHaveCount(0);
});
