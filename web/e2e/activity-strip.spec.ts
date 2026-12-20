// The collapsed Activity drawer's strip (web/shell/src/ui/Rail.svelte,
// ShellRail.svelte, StripFlag.svelte): posting a comment while the drawer
// is collapsed leaves it collapsed, the strip marks what is new and a box
// beside it says what happened, with Send and Show; the box fades six
// seconds after it appears, on the shell's clock, unless the pointer is in
// it. An agent's reply while collapsed is told the same way. Each version
// on the strip has its own fly-out, whose lines open the drawer there.
// Between 701 and 899 px wide the drawer starts collapsed.
import type { Page } from "@playwright/test";
import { test, expect, type Daemon, api, commentModeIn, openArtifact, postThread, publishAs, publishNext, registerSession } from "./fixtures";
import { advance } from "./time";
import { walkthroughShot } from "./walkthrough";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });
test.use({ viewport: { width: 820, height: 900 } });

const PAGE = "<main><h2>Quarterly goals</h2><p>Grow revenue and keep costs flat this quarter.</p></main>";
const strip = (page: Page) => page.locator(".viewer .rail-toggle");
const flag = (page: Page) => page.locator(".viewer .strip-flag");

async function fresh(title: string, threads = 0) {
  const s = await registerSession(d.base, d.token, "claude", `strip-${title}`);
  const { artifact } = await publishAs(d.base, d.token, s.id, title, { "index.html": PAGE });
  const ids: string[] = [];
  for (let i = 0; i < threads; i++) ids.push((await postThread(d.base, artifact.id, `Comment ${i + 1} on the goals`)).id);
  return { sid: s.id, aid: artifact.id, ids };
}

test("a comment posted with the drawer collapsed leaves it collapsed: the strip marks it, the box offers Send, and fades six seconds on", async ({ page }) => {
  const { aid } = await fresh("Quiet");
  const frame = await openArtifact(page, d.base, aid, 1);
  await expect(strip(page)).toBeVisible();
  await expect(strip(page)).toHaveAttribute("aria-expanded", "false");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await commentModeIn(frame);
  await frame.locator("h2").hover();
  await frame.locator("h2").click();
  const composer = page.locator(".composer");
  await composer.locator("textarea").fill("Make this two columns.");
  await composer.getByRole("button", { name: "Post comment" }).click();
  await expect(flag(page).locator("p")).toHaveText("Comment 1 posted. Not sent to anyone yet.");
  await expect(page.locator("div.drawer")).toHaveCount(0);
  await expect(strip(page)).toBeVisible();
  await expect(page.locator(".viewer .rail-new.on")).toHaveCount(1);
  await page.mouse.move(0, 0);
  await walkthroughShot(page, "strip-flag-posted", { clip: page.locator(".viewer"), pad: 0 });
  // Send goes to the agent a Send goes to, and the box says so.
  await flag(page).getByRole("button", { name: /^Send to @/ }).click();
  await expect(flag(page).locator("p")).toHaveText(/^Comment 1 sent to @/);
  const { threads } = await api(d.base, d.token, `/api/artifacts/${aid}/threads`) as { threads: { sent_to_agent: boolean }[] };
  expect(threads[0].sent_to_agent).toBe(true);
  // The pointer in it holds it past its six seconds; once it leaves, it fades. The strip's mark stays.
  await flag(page).hover();
  await advance(page, 6000);
  await expect(flag(page)).not.toHaveClass(/strip-flag-out/);
  await page.mouse.move(0, 0);
  await expect(flag(page)).toHaveClass(/strip-flag-out/);
  await advance(page, 350);
  await expect(flag(page)).toHaveCount(0);
  await expect(page.locator(".viewer .rail-new.on")).toHaveCount(1);
  // Opening the drawer clears the mark.
  await strip(page).click();
  await expect(page.locator("div.drawer")).toBeVisible();
  await page.locator(".drawer .drawer-toggle").click();
  await expect(strip(page)).toBeVisible();
  await expect(page.locator(".viewer .rail-new.on")).toHaveCount(0);
});

test("an agent's reply with the drawer collapsed is told beside the strip, and Show opens the drawer on its thread", async ({ page }) => {
  const { aid, sid, ids: [tid] } = await fresh("Reply", 1);
  // An agent replies only on a thread sent to it.
  await api(d.base, d.token, `/api/artifacts/${aid}/threads/${tid}/send`, { method: "POST", body: "{}" });
  await openArtifact(page, d.base, aid, 1);
  await expect(strip(page)).toHaveAccessibleName("Expand activity: 1 pending");
  await api(d.base, d.token, `/api/artifacts/${aid}/threads/${tid}/comments`, { method: "POST", session: sid, body: JSON.stringify({ body: "Two columns from 720 px up.", author_kind: "agent" }) });
  await expect(flag(page).locator("p")).toHaveText(/ replied on comment 1\.$/);
  await expect(page.locator("div.drawer")).toHaveCount(0);
  await flag(page).getByRole("button", { name: "Show" }).click();
  await expect(page.locator("div.drawer")).toBeVisible();
  await expect(flag(page)).toHaveCount(0);
});

test("each version on the strip has its own fly-out with its note and what it addressed, and a thread there opens the drawer on it", async ({ page }) => {
  const { aid, sid, ids: [tid] } = await fresh("Versions", 1);
  await publishNext(d.base, d.token, sid, aid, 1, { note: "Two columns", addresses: [tid] });
  await postThread(d.base, aid, "Tighten the footer.");
  await openArtifact(page, d.base, aid, 2);
  const zones = page.locator(".viewer .rail-zone");
  await expect(zones).toHaveCount(2);
  const v2 = zones.nth(0).locator(".rail-fly"), v1 = zones.nth(1).locator(".rail-fly");
  await expect(v2).toBeHidden();
  await zones.nth(0).hover();
  await expect(v2).toBeVisible();
  await expect(v2.locator(".fly-v b")).toHaveText("Two columns");
  await expect(v2.locator(".fly-sub").first()).toHaveText(/ · current, addressing 1 comment:$/);
  // Since v2, the thread posted after it: its words and what it needs, not "commented".
  const since = v2.locator(".fly-since > .fly-row");
  await expect(since).toHaveCount(1);
  await expect(since.locator(".fly-q")).toHaveText("Tighten the footer.");
  await expect(since.locator(".fly-pill")).toHaveText("not sent");
  await expect(v1).toBeHidden();
  await walkthroughShot(page, "strip-flyout", { clip: page.locator(".viewer"), pad: 0 });
  // Its neighbour has its own.
  await zones.nth(1).hover();
  await expect(v1).toBeVisible();
  await expect(v1.locator(".fly-v b")).toHaveText("First version");
  await expect(v2).toBeHidden();
  // From the keyboard too: the version's button opens its fly-out.
  await page.mouse.move(0, 0);
  await zones.nth(0).locator(".rail-zb").focus();
  await expect(v2).toBeVisible();
  await v2.locator(".fly-addr .fly-row").click();
  await expect(page.locator("div.drawer")).toBeVisible();
  // The thread is revealed: its card shows, expanded where it folds, in
  // view at the top of the list, with focus on its head.
  const head = page.locator(`div.drawer .thread-card[data-thread="${tid}"] button.card-head`);
  await expect(head).toHaveCount(1);
  await expect(head).toBeFocused();
  await expect(head).toBeInViewport();
  if (await head.getAttribute("aria-expanded") !== null) await expect(head).toHaveAttribute("aria-expanded", "true");
});

test("the strip's counts show their threads on hover, a row reveals its thread, and a press on a count opens the Threads tab", async ({ page }) => {
  const { aid, ids: [tid] } = await fresh("Counts", 1);
  const other = (await postThread(d.base, aid, "Tighten the footer.")).id;
  await openArtifact(page, d.base, aid, 1);
  const counts = page.locator(".viewer aside.rail .rail-count");
  await expect(counts).toHaveCount(2);
  const fly = counts.nth(0).locator(".rail-fly");
  await expect(fly).toBeHidden();
  await counts.nth(0).hover();
  await expect(fly).toBeVisible();
  await expect(fly.locator(".fly-v b")).toHaveText("2 pending");
  await expect(fly.locator(".fly-row")).toHaveCount(2);
  await fly.locator(".fly-row").filter({ hasText: "Tighten the footer." }).click();
  const head = page.locator(`div.drawer .thread-card[data-thread="${other}"] button.card-head`);
  await expect(head).toBeFocused();
  // Collapsed again, a press on "need you" opens the drawer on its Threads tab.
  await page.getByRole("button", { name: "Collapse activity" }).click();
  await expect(counts).toHaveCount(2);
  await counts.nth(1).getByRole("button", { name: /need you\. Show the threads$/ }).click();
  await expect(page.locator("div.drawer").getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(`div.drawer .thread-card[data-thread="${tid}"]`)).toBeVisible();
});

test("a thread selected in the drawer is named in the address, so a reload opens on it, revealed", async ({ page }) => {
  const { aid, ids: [first, second] } = await fresh("Reload", 2);
  await openArtifact(page, d.base, aid, 1);
  await strip(page).click();
  await page.locator("div.drawer").getByRole("tab", { name: /^Threads/ }).click();
  const card = (tid: string) => page.locator(`div.drawer .thread-card[data-thread="${tid}"]`);
  await card(first).locator("button.card-head").click();
  await expect.poll(() => new URL(page.url()).searchParams.get("thread")).toBe(first);
  await page.reload();
  await expect(card(first)).toHaveClass(/selected/);
  await expect(card(first).locator("button.card-head")).toBeInViewport();
  expect(new URL(page.url()).searchParams.get("thread")).toBe(first);
  await expect(card(second)).not.toHaveClass(/selected/);
});

test("a thread's ✓ vN pill shows that version in the timeline, from the pin card and from the timeline's row", async ({ page }) => {
  const { aid, sid, ids: [tid] } = await fresh("Vlink", 1);
  await publishNext(d.base, d.token, sid, aid, 1, { note: "Two columns", addresses: [tid] });
  await openArtifact(page, d.base, aid, 2);
  await page.locator(`button.thread-pin[data-pin="${tid}"]`).click();
  const pill = page.locator(".pin-card").getByRole("button", { name: /Show v2 in the timeline$/ });
  await expect(pill).toHaveText("✓ v2");
  await pill.click();
  await expect(page.locator(".pin-card")).toHaveCount(0);
  const drawer = page.locator("div.drawer");
  await expect(drawer.getByRole("tab", { name: /^Timeline/ })).toHaveAttribute("aria-selected", "true");
  const line = drawer.locator('.tl-line[data-key="line:version:2"]');
  await expect(line).toHaveClass(/marked/);
  await expect(line).toBeInViewport();
  // The row's own pill does the same.
  const link = drawer.locator(`.tl-thread:has(button.tl-row[data-row="${tid}"]) button.tl-vlink`);
  await expect(link).toHaveAttribute("title", "Show v2 in the timeline");
  await link.click();
  await expect(line).toHaveClass(/marked/);
  await expect(line).toBeInViewport();
  await walkthroughShot(page, "version-link", { clip: drawer, pad: 0 });
});

/** No text in `el` is cut: it is as wide as its words. */
const whole = (el: import("@playwright/test").Locator) => el.evaluate(e => e.scrollWidth <= e.clientWidth + 1);
/** `inner` lies wholly inside `outer`. */
async function inside(inner: import("@playwright/test").Locator, outer: import("@playwright/test").Locator) {
  const [a, b] = [(await inner.boundingBox())!, (await outer.boundingBox())!];
  expect(a.x).toBeGreaterThanOrEqual(b.x);
  expect(a.x + a.width).toBeLessThanOrEqual(b.x + b.width + 0.5);
}

for (const layout of ["right", "left"] as const) {
  test(`with a long agent name, docked ${layout}, the composer's row and the strip's box keep every label whole and inside`, async ({ page }) => {
    const res = await fetch(`${d.base}/api/sessions`, { method: "POST", headers: { "content-type": "application/json", authorization: `Bearer ${d.token}` },
      body: JSON.stringify({ harness: "claude", harness_session_id: `strip-long-${layout}`, cwd: "/tmp/launch", repo: "launch-site", branch: "ux/q1-plan-review" }) });
    const s = (await res.json()).session as { id: string; name: string };
    const { artifact } = await publishAs(d.base, d.token, s.id, `Long ${layout}`, { "index.html": PAGE });
    await page.addInitScript(l => { localStorage.setItem("clax.drawer", JSON.stringify({ layout: l })); }, layout);
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    await expect(strip(page)).toBeVisible();
    await page.getByRole("button", { name: "Comment", exact: true }).click();
    await commentModeIn(frame);
    await frame.locator("h2").hover();
    await frame.locator("h2").click();
    const composer = page.locator(".composer");
    const box = composer.locator("textarea");
    // The route line keeps its words; the button keeps its label, inside the box.
    for (const text of ["Make this two columns.", `@${s.name} make this two columns.`]) {
      await box.fill(text);
      expect(await whole(composer.locator(".route .rt"))).toBe(true);
      await inside(composer.locator("button.primary"), composer);
    }
    await expect(composer.locator("button.primary")).toHaveAttribute("title", new RegExp(`^Post & send to @${s.name} `));
    await box.fill("Make this two columns.");
    await composer.getByRole("button", { name: "Post comment" }).click();
    // The box beside the strip holds its buttons.
    const send = flag(page).getByRole("button", { name: `Send to @${s.name}` });
    await expect(send).toBeVisible();
    await inside(send, flag(page));
    await inside(flag(page).getByRole("button", { name: "Show" }), flag(page));
    expect(await whole(send)).toBe(true);
    const f = (await flag(page).boundingBox())!;
    expect(f.x).toBeGreaterThanOrEqual(0);
    expect(f.x + f.width).toBeLessThanOrEqual(820);
  });
}
