import { readFileSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { test, expect, type Daemon, CONTRACT, api, openArtifact, postThread, publishAs, publishWith, reach, registerSession, setWorking, skewWorking, setName } from "./fixtures";
import { advance } from "./time";
import { showThreads } from "./threads-helpers";

let d: Daemon;
// The trail of each test's page (the shell's console, its frames'
// navigations and its site handshake's answers), attached when the test
// fails: a content frame that never shows its page says why there.
let trail: string[] = [];
test.beforeEach(({ daemon, page }) => {
  d = daemon;
  trail = [];
  const at = () => new Date().toISOString().slice(11, 23);
  page.on("console", m => trail.push(`${at()} console ${m.type()}: ${m.text()}`));
  page.on("pageerror", e => trail.push(`${at()} pageerror: ${e.message}`));
  page.on("framenavigated", f => trail.push(`${at()} frame ${f === page.mainFrame() ? "main" : "child"}: ${f.url()}`));
  page.on("requestfailed", r => trail.push(`${at()} failed ${r.method()} ${r.url()}: ${r.failure()?.errorText}`));
  page.on("response", r => { if (r.status() >= 400 || /\/site-code$|\/_clax\/session/.test(new URL(r.url()).pathname)) trail.push(`${at()} ${r.status()} ${r.request().method()} ${r.url()}`); });
});
test.afterEach(async ({ page }, info) => {
  if (info.status === info.expectedStatus) return;
  const stage = await page.evaluate(() => ({ frames: [...document.querySelectorAll("iframe")].map(f => f.src), text: document.body.innerText.slice(0, 2000) })).catch(e => String(e));
  // A file in the test's output folder, which CI keeps (ci.yml's test logs).
  const path = info.outputPath("trail.json");
  await writeFile(path, JSON.stringify({ trail, frames: page.frames().map(f => f.url()), stage }, null, 1));
  await info.attach("trail", { path, contentType: "application/json" });
});
const PAGE = "<main><h2>Quarterly goals</h2></main>";

{
  test(`the page reads working state through the comments capability`, async ({ page }) => {
    const html = readFileSync(new URL("./pages/working-cap.html", import.meta.url), "utf8");
    const s = await registerSession(d.base, d.token, "codex", `cap`);
    const { artifact } = await publishWith(d.base, d.token, `Cap`, html, { comments: {} }, CONTRACT);
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    await expect(frame.locator("#state")).toHaveText("none");
    await setName(page, "Alex");
    // A write as the viewer needs their click in the page 5.5 s clear of
    // their input to the shell (the name field).
    await advance(page, 5_700);
    await reach(page, frame.locator("#add"));
    await frame.locator("#add").click();
    await page.getByRole("dialog").getByRole("button", { name: "Allow", exact: true }).click();
    await expect.poll(() => frame.locator("body").getAttribute("data-handle")).toBeTruthy();
    const tid = (await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads`)).threads[0].id as string;
    await setWorking(d.base, d.token, s.id, artifact.id, { message: "Chart", thread_ids: [tid] });
    await expect(frame.locator("#state")).toHaveText("Codex|Chart|1|0");
    expect(await frame.locator("body").getAttribute("data-handle")).not.toBe(tid);
    await api(d.base, d.token, `/api/sessions/${s.id}/working/${artifact.id}`, { method: "DELETE" });
    await expect(frame.locator("#state")).toHaveText("none");
  });

  test(`the summary, roster, marker, pin and gallery chip follow the working record`, async ({ page }) => {
    const s = await registerSession(d.base, d.token, "claude", `work`);
    // The shell names the agent (spec 2026-10-08 §19 item 1): `claude`, or
    // `claude-2` and so on while other tests' agents on this daemon hold it.
    const n = s.name ?? "claude";
    const { artifact } = await publishAs(d.base, d.token, s.id, `Working`, { "index.html": PAGE });
    const t = await postThread(d.base, artifact.id, "@agent two columns");
    await openArtifact(page, d.base, artifact.id, 1);
    const line1 = page.locator(".who .sum b.l1");
    await expect(line1).toHaveText("Nobody working");
    await expect(page.locator(".who-live")).toHaveAttribute("aria-live", "polite");
    // The view's topics are live, so the record reaches it as an event.
    await expect.poll(() => page.evaluate(() => (window as unknown as { claxStreamLive?: number }).claxStreamLive ?? 0)).toBeGreaterThan(0);
    await api(d.base, d.token, `/api/sessions/${s.id}/feedback?tier=piggyback`);
    // The working agent's token leaves the roster for a button right after it, labelled with its thread.
    const work = page.locator(".topbar button.who-work");
    await expect(work.locator(".wlab")).toHaveText("on #1");
    await expect(work).toHaveAccessibleName(`@${n} working on #1. Show @${n}'s card`);
    await expect(line1).toHaveCount(0);
    await expect(page.locator(".who-live")).toContainText(`@${n} working on #1`);
    await expect(page.locator(".topbar .tok.a.work")).toHaveCount(1);
    await expect(page.locator(".who .tok.a.work")).toHaveCount(0);
    await expect(page.locator(".topbar")).toHaveClass(/working/);
    await showThreads(page);
    const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
    await expect(card.locator(".st.ag")).toContainText(`@${n} is working on it`);
    await expect(card.locator(".hist")).toContainText(`${n} working on it`);
    await expect(page.locator(".thread-pin.onit")).toHaveCount(1);
    await setWorking(d.base, d.token, s.id, artifact.id, { message: "Two columns" });
    await expect(work).toHaveAttribute("title", new RegExp(`^@${n} working.*: Two columns · \\d+:\\d\\d\\. Show @${n}'s card$`));
    const gallery = await page.context().newPage();
    await gallery.goto(`${d.base}/`);
    // Other tests' artifacts on this daemon share the title text, so the card is the one linking to this artifact.
    const galleryCard = gallery.locator(".card-wrap").filter({ has: gallery.locator(`a.card[href="/a/${artifact.id}"]`) });
    await expect(galleryCard.locator(".chip.ag")).toHaveText(`@${n} working on 1`);
    await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads/${t.id}/comments`, { method: "POST", session: s.id, body: JSON.stringify({ body: "Done.", author_kind: "agent" }) });
    await expect(card.locator(".st.ag")).toHaveCount(0);
    await expect(line1).toHaveText("Nobody working");
    await expect(work).toHaveCount(0);
    await expect(page.locator(".topbar")).not.toHaveClass(/working/);
    expect(await topbarMotion(page), "nothing in the top bar moves once the record ends").toEqual([]);
    await expect(galleryCard.locator(".chip.ag")).toHaveCount(0);
  });

  test(`a record lapses 2 minutes after its last renewal`, async ({ page }) => {
    const s = await registerSession(d.base, d.token, "pi", `lapse`);
    const { artifact } = await publishAs(d.base, d.token, s.id, `Lapse`, { "index.html": PAGE });
    await setWorking(d.base, d.token, s.id, artifact.id, { message: "Tidying" });
    await openArtifact(page, d.base, artifact.id, 1);
    await expect(page.locator(".topbar button.who-work")).toHaveAccessibleName(/: Tidying\. Show @/);
    expect((await topbarMotion(page)).length, "the words' dot breathes while the record lives").toBeGreaterThan(0);
    await skewWorking(d.base, d.token, 121);
    await expect(page.locator(".who .sum b.l1")).toHaveText("Nobody working");
    await expect(page.locator(".topbar button.who-work")).toHaveCount(0);
    await expect(page.locator(".topbar")).not.toHaveClass(/working/);
    expect(await topbarMotion(page), "a lapsed record leaves nothing moving").toEqual([]);
  });
}

test("at phone width in dark mode with reduced motion the words stand in for the roster and nothing moves", async ({ page }) => {
  const s = await registerSession(d.base, d.token, "claude", "phone-work");
  const { artifact } = await publishAs(d.base, d.token, s.id, "A long title for a phone-width working check", { "index.html": PAGE });
  await setWorking(d.base, d.token, s.id, artifact.id, { message: "Rebuilding the quarterly chart with the new numbers" });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await openArtifact(page, d.base, artifact.id, 1);
  // The working agent's token stands in for the roster.
  const work = page.locator(".topbar button.who-work");
  await expect(work).toBeVisible();
  await expect(page.locator(".topbar button.who")).toBeHidden();
  await expect(work).toHaveAccessibleName(/working: Rebuilding the quarterly chart with the new numbers\. Show @/);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  expect(await whole(page), "the token is whole").toBe(true);
  expect(await topbarMotion(page), "nothing in the top bar moves under reduced motion").toEqual([]);
});

/** The running animations of the top bar's elements (and their pseudo-elements), by class. */
async function topbarMotion(page: import("@playwright/test").Page): Promise<string[]> {
  return page.evaluate(() => document.getAnimations().filter(a => a.playState === "running").map(a => (a.effect as KeyframeEffect | null)?.target).filter((t): t is Element => !!t?.closest(".topbar")).map(t => t.className));
}

/** Whether the working button's token sits whole inside it and the window, and its label (where shown) too. */
async function whole(page: import("@playwright/test").Page): Promise<boolean> {
  return page.locator(".topbar button.who-work").evaluate(b => {
    const box = b.getBoundingClientRect();
    const inside = (e: Element | null) => { if (!e) return true; const r = e.getBoundingClientRect(); return r.top >= box.bottom || (r.left >= box.left - 0.5 && r.right <= box.right + 0.5); };
    return inside(b.querySelector(".tok")) && inside(b.querySelector(".wlab")) && box.right <= innerWidth;
  });
}

for (const width of [1070, 720]) {
  test(`at ${width} px the working agent's token says what it is on, whole, and opens the agent's card`, async ({ page }) => {
    const s = await registerSession(d.base, d.token, "claude", `bar-${width}`);
    const n = s.name ?? "claude";
    const { artifact } = await publishAs(d.base, d.token, s.id, `Quarterly launch plan for the first quarter`, { "index.html": PAGE });
    const t = await postThread(d.base, artifact.id, "@agent two columns");
    await setWorking(d.base, d.token, s.id, artifact.id, { thread_ids: [t.id], message: "Rebuilding the chart" });
    await page.setViewportSize({ width, height: 800 });
    await openArtifact(page, d.base, artifact.id, 1);
    const work = page.getByRole("button", { name: `@${n} working on #1: Rebuilding the chart. Show @${n}'s card` });
    await expect(work).toBeVisible();
    expect(await whole(page)).toBe(true);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    await expect(page.locator(".topbar button.who")).toBeVisible();
    expect(await page.locator(".topbar button.who").evaluate(e => e.scrollWidth <= e.clientWidth + 1), "the roster's tokens are whole").toBe(true);
    if (width >= 1000) {
      await expect(work.locator(".wlab")).toHaveText("on #1");
      expect(await work.locator(".wlab").evaluate(l => l.getBoundingClientRect().top < l.parentElement!.getBoundingClientRect().bottom), "the label shows, not wrapped out of sight").toBe(true);
      // The button hugs its token and the short label (its text checked
      // above): no more than their widths, the gap between them and its end
      // padding, whatever the font's widths.
      const fit = await work.evaluate(b => {
        const w = (sel: string) => b.querySelector(sel)!.getBoundingClientRect().width;
        const cs = getComputedStyle(b);
        return { width: b.getBoundingClientRect().width, content: w(".tok") + parseFloat(cs.columnGap) + w(".wlab") + parseFloat(cs.paddingLeft) + parseFloat(cs.paddingRight) };
      });
      expect(fit.width, "token and label add little to the roster").toBeLessThanOrEqual(fit.content + 1);
      // This is the owner's bar with Inbox, Fork, Publish to clax.dev and the
      // theme switch: Inbox drops its word before the label goes.
      const inbox = page.locator(".topbar .inbox-link");
      if (await inbox.count()) {
        expect(await inbox.locator(".word").evaluate(e => getComputedStyle(e).position), "Inbox's word gave way first").toBe("absolute");
        await expect(inbox).toHaveAccessibleName(/^Inbox/);
      }
    }
    // By keyboard: one Tab stop; the card opens on the agent, and Escape gives focus back.
    await work.focus();
    await page.keyboard.press("Enter");
    const card = page.locator(".agent-card");
    await expect(card.locator("h3")).toHaveText(`@${n}`);
    await expect(card.locator(".now")).toContainText("Rebuilding the chart");
    await expect(work.locator(".tok.a.ring")).toHaveCount(1);
    await page.keyboard.press("Escape");
    await expect(card).toHaveCount(0);
    await expect(work).toBeFocused();
  });
}

test("with several agents working the newest one's token is labelled and the others keep their tokens", async ({ page }) => {
  const a = await registerSession(d.base, d.token, "claude", "bar-many-a");
  const b = await registerSession(d.base, d.token, "codex", "bar-many-b");
  const { artifact } = await publishAs(d.base, d.token, a.id, "Several", { "index.html": PAGE });
  await setWorking(d.base, d.token, a.id, artifact.id, { message: "One" });
  await setWorking(d.base, d.token, b.id, artifact.id, {});
  await openArtifact(page, d.base, artifact.id, 1);
  const work = page.locator(".topbar button.who-work");
  await expect(work).toHaveAttribute("title", /· 1 more agent working\. Show @/);
  await expect(page.locator(".topbar .tok.a.work")).toHaveCount(2);
  await expect(page.locator(".who .tok.a.work")).toHaveCount(1);
  expect(await page.locator(".who .tok.a.work").evaluate(e => getComputedStyle(e, "::before").animationName), "only the labelled token moves").toBe("none");
});
