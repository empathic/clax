// The gallery loads in its final shape: nothing on it moves, the header's
// subtitle is written once, no card's title or group's heading is shown and
// then replaced, and the page is never blank: its first frame, before any
// script or data, is the header and the skeleton. Each load is played one
// response at a time (`load-stages.ts`), every request held and released
// in a fixed order with two painted frames between, so each late piece (the
// entry's script, the viewer, the list, the attention that groups it, the
// lazy module, the inbox's summary, the stream) lands as a frame of its own
// on any machine, and the Layout Instability API sees whatever it moves
// (`layout-shift.ts`). A gallery seeded with every such piece: a card that
// needs the viewer, a pinned one, tagged ones, a named viewer and an
// agent's open question. The gallery is loaded by the local owner, whose
// navigation carries no bootstrap block (the shell asks every route), and
// by a LAN viewer, whose page carries the block (the routes' answers
// already in it); and again after going to an artifact and coming back.
// The pages beside the gallery have their own spec (`pages-smooth.spec.ts`);
// both share their staged visit (`gallery-stages.ts`).
//
// The Layout Instability API sees only nodes that move, and the frame's
// header, `main` and skeleton are replaced, not moved, by the mounted page
// and its content. So each stage of a load also records where the page's
// landmarks are (`layout-shift.ts` `landmarks`): the header's (its bar,
// mark, title, search box, theme switch, links slot, and `main`) must be
// in the same place at every stage, the frame's included, and the content
// the skeleton predicts (the first row of cards in each group, the groups'
// headings, the summary, the tag bar) where the skeleton put it. A first
// visit without the block has nothing to predict the content from; a
// second visit has the shape the first left (`gallery-shape.ts`), and a
// page with the block has the block. Each phone case runs with a fine
// pointer and with touch, whose controls are taller.
import type { Page } from "@playwright/test";
import { test, expect, type Daemon, asLocalViewer, proofHeaders, publishAs, registerSession } from "./fixtures";
import { showThreads } from "./threads-helpers";
import { CONTENT_MARKS, GALLERY_APART, HEADER_MARKS, formatShifts, landmarks, overlaps, formatTexts, layoutShifts, placesDiffer, recordLayoutShifts, shiftTotal, shownTexts, textHistory } from "./layout-shift";
import { FORMS, NAME, SUB, type Stage, type Who, hasBlock, headerHolds, loadingShown, seed, stagedVisit } from "./gallery-stages";
import { quietEval } from "./time";
import { walkthroughShot } from "./walkthrough";

const HEADINGS = ["main.gal > .grp.needs h2", "main.gal > .grp.rest h2"];

/** What is still missing of the gallery's late pieces for `who` (none once it has settled). */
const galleryMissing = (who: Who) => (page: Page) => quietEval<string[]>(page, `(() => {
  const q = s => document.querySelector(s);
  const n = s => document.querySelectorAll(s).length;
  const missing = [];
  if (!/seen as ${NAME[who]}/.test(q(${JSON.stringify(SUB)})?.textContent ?? "")) missing.push("the subtitle naming the viewer");
  if (n(".grp.needs .card-wrap:not(.new-tile)") !== 1) missing.push("Roadmap under Needs your eyes");
  if (n(".grp.rest .card-wrap:not(.new-tile)") !== 4) missing.push("four cards under Everything else");
  if (!q(".tagbar")) missing.push("the tag bar");
  if (!q(".gfoot")) missing.push("the haiku");
  if (!(window.claxStreamLive > 0)) missing.push("the live stream");
  if (${JSON.stringify(who)} === "owner") {
    if (n(".new-tile") !== 1) missing.push("the New tile");
    if (!q(".gbar .inbox-link")) missing.push("Inbox in the header");
    if (!q(".gbar .queues-link")) missing.push("Queues in the header");
    if (!q(".gbar .settings-link")) missing.push("Settings in the header");
    if (!q(".inbox-sum:not([hidden]) .qcard")) missing.push("the inbox's unread summary");
  }
  return missing;
})()`);



/** The content the skeleton predicted against where it landed: each
 * skeleton stage's places of the content's landmarks against the settled
 * page's, the cards of each group's first row only. */
function contentHolds(stages: Stage[]): string[] {
  const end = stages.at(-1)!.places;
  const out: string[] = [];
  for (const s of stages.filter(x => x.skeleton)) {
    const marks = CONTENT_MARKS.filter(m => {
      const g = /^(needs|rest) card (\d)$/.exec(m.name);
      if (!g || g[2] === "0") return true;
      return s.places[m.name]?.y === s.places[`${g[1]} card 0`]?.y;
    });
    for (const d of placesDiffer(marks, s.places, end)) out.push(`skeleton after ${s.stage ?? "(the first frame)"}: ${d}`);
    // A landmark the skeleton showed and the content does not, or the reverse.
    for (const m of ["needs heading", "rest heading", "summary", "tag bar", "needs card 0", "rest card 0"]) {
      if (!!s.places[m] !== !!end[m]) out.push(`skeleton after ${s.stage ?? "(the first frame)"}: ${m} ${s.places[m] ? "shown, but not in the content" : "not shown, but in the content"}`);
    }
  }
  return out;
}

/** Seeds an empty gallery: only the viewer's name. */
async function seedEmpty(page: Page, d: Daemon, who: Who): Promise<void> {
  if (who === "viewer") await asLocalViewer(page.context(), d);
  const side = await page.context().newPage();
  await side.goto(`${d.base}/healthz`);
  await side.evaluate(async ([proof, name]) => {
    const h = { ...proof, "content-type": "application/json" };
    await fetch("/api/viewers/me", { headers: proof });
    await fetch("/api/viewers/me", { method: "PUT", headers: h, body: JSON.stringify({ display_name: name }) });
  }, [who === "owner" ? proofHeaders(d.base) : {}, NAME[who]] as const);
  await side.close();
}
const emptyMissing = (who: Who) => (page: Page) => quietEval<string[]>(page, `(() => {
  const missing = [];
  if (!document.querySelector("main.gal > .empty-gallery")) missing.push("the empty gallery");
  if (!/seen as ${NAME[who]}/.test(document.querySelector(${JSON.stringify(SUB)})?.textContent ?? "")) missing.push("the subtitle naming the viewer");
  return missing;
})()`);

for (const [form, use] of FORMS) {
  test.describe(`on a ${form}`, () => {
    test.use(use);

    for (const [who, again] of [["owner", false], ["owner", true], ["viewer", false]] as const) {
      const how = who === "owner" ? `the owner, no bootstrap block${again ? ", a second visit" : ""}` : "a LAN viewer, with the block";
      test(`the gallery loads without moving anything, and writes its subtitle, titles and headings once (${how})`, async ({ page, freshDaemon: d }) => {
        const ids = await seed(page, d, who);
        const titles = ids.map(id => `a.card[href="/a/${id}"] h3`);
        const { order, stages } = await stagedVisit(page, d, "/", galleryMissing(who), [...HEADINGS, ...titles], again);
        expect(await hasBlock(page), "the page's bootstrap block").toBe(who === "viewer");
        const shifts = await layoutShifts(page);
        const texts = await textHistory(page);
        const released = `released in order:\n  ${order.join("\n  ")}`;
        expect.soft(shiftTotal(shifts), `${formatShifts(shifts)}\n${released}`).toBe(0);
        expect.soft(await overlaps(page, GALLERY_APART), "boxes that overlap, or leave the header, at the settled page").toEqual([]);
        expect.soft(shownTexts(texts[SUB]), formatTexts(SUB, texts[SUB])).toHaveLength(1);
        for (const sel of [...HEADINGS, ...titles]) expect.soft(shownTexts(texts[sel]), formatTexts(sel, texts[sel])).toHaveLength(1);
        expect.soft(headerHolds(stages, again), released).toEqual([]);
        expect.soft(loadingShown(stages), `loading lines shown\n${released}`).toEqual([]);
        // The content in the skeleton's place: predicted by a kept shape or the block.
        if (again || who === "viewer") expect.soft(contentHolds(stages), released).toEqual([]);
      });
    }

    // The browser may paint a document it has parsed only in part (its
    // bytes arrive in pieces, or a loaded machine's parser yields), and
    // what it has shown then must not move when the rest arrives. The
    // header's start is the gallery's first visible content; the search
    // box comes after its mark, and on a phone the box's row wraps the
    // bar, which must already be wrapped before the box is read. (The
    // title, visually hidden on a phone, is no landmark here.)
    test("the header's mark is in its place before the parser reaches the search box", async ({ freshDaemon: d, page }) => {
      const html = await (await fetch(`${d.base}/`)).text();
      const cut = html.indexOf('<input type="search" class="search"');
      expect(cut, "the search box in the gallery's document").toBeGreaterThan(html.indexOf('class="home"'));
      // The document alone: the shell's scripts, which mount the gallery in its place, empty.
      await page.route("**/_clax/shell/**", r => r.fulfill({ status: 200, contentType: "text/javascript", body: "" }));
      await page.route(`${d.base}/`, r => r.fulfill({ status: 200, contentType: "text/html; charset=utf-8", body: html.slice(0, cut) }));
      await page.goto(`${d.base}/`);
      const part = await landmarks(page, HEADER_MARKS);
      expect(part.mark, "the mark in the part of the document").not.toBeNull();
      await walkthroughShot(page, `gallery-bar-before-search-${form.replaceAll(" ", "-")}`, { clip: page.locator(".gbar") });
      await page.unroute(`${d.base}/`);
      await page.goto(`${d.base}/`);
      const whole = await landmarks(page, HEADER_MARKS);
      const marks = HEADER_MARKS.filter(m => m.name === "mark").concat({ ...HEADER_MARKS.find(m => m.name === "header bar")!, keys: ["x", "y", "w"] });
      expect(placesDiffer(marks, part, whole)).toEqual([]);
    });

    for (const [who, again] of [["owner", true], ["viewer", false], ["viewer", true]] as const) {
      test(`an empty gallery never shows a skeleton card (${who === "owner" ? "the owner" : "a LAN viewer, with the block"}${again ? ", a second visit" : ""})`, async ({ page, freshDaemon: d }) => {
        await seedEmpty(page, d, who);
        const { stages } = await stagedVisit(page, d, "/", emptyMissing(who), [], again);
        expect.soft(Math.max(...stages.map(s => s.skeletonCards)), "skeleton cards seen at any stage").toBe(0);
        expect.soft(headerHolds(stages, again)).toEqual([]);
        expect.soft(shiftTotal(await layoutShifts(page))).toBe(0);
        expect.soft(await overlaps(page, GALLERY_APART), "boxes that overlap, or leave the header, at the settled page").toEqual([]);
      });
    }

    test("the gallery comes back from an artifact without moving anything, reading none of its block", async ({ page, freshDaemon: d }) => {
      const [roadmap] = await seed(page, d, "viewer");
      await page.addInitScript(() => { Reflect.deleteProperty(window, "SharedWorker"); });
      await recordLayoutShifts(page);
      await page.goto(`${d.base}/`);
      const settled = galleryMissing("viewer");
      await expect.poll(() => settled(page)).toEqual([]);
      await page.locator(`a.card[href="/a/${roadmap}"]`).click();
      await page.waitForURL(`**/a/${roadmap}**`);
      // Whatever comes back from the cache, the gallery asks its routes itself.
      const asked: string[] = [];
      page.on("request", r => { const u = new URL(r.url()); if (u.pathname.startsWith("/api/")) asked.push(u.pathname); });
      await page.goBack();
      await page.waitForURL(`${d.base}/`);
      await expect.poll(() => settled(page)).toEqual([]);
      // A page restored whole from the back/forward cache loads nothing; one loaded again asks.
      if (await quietEval<string>(page, `performance.getEntriesByType("navigation")[0].type`) === "back_forward") {
        for (const route of ["/api/viewers/me", "/api/artifacts", "/api/viewers/me/attention"]) expect(asked, route).toContain(route);
      }
      const shifts = await layoutShifts(page);
      expect(shiftTotal(shifts), formatShifts(shifts)).toBe(0);
      expect.soft(await overlaps(page, GALLERY_APART), "boxes that overlap, or leave the header, at the settled page").toEqual([]);
    });
  });
}

// A document painted while it streams in (the browser paints what it has
// parsed when the network pauses) shows none of `#app` until the parser
// is past it (gallery.css, the inline `clax-framed` script after it): the
// first frame painted with any of the frame is the whole frame, never a
// header bar with nothing in it. The page's own HTML is served cut at
// points inside the frame, each a document the parser has finished, and
// whole, with every script held.
test("a gallery document cut inside its frame shows none of it, and whole shows all of it", async ({ page, freshDaemon: d }) => {
  const html = await (await fetch(`${d.base}/`, { headers: { accept: "text/html" } })).text();
  const app = html.indexOf('<div id="app">');
  const framed = html.indexOf('<script id="clax-framed">');
  expect(app, "the frame").toBeGreaterThan(0);
  expect(framed, "the script after the frame").toBeGreaterThan(app);
  const cuts = [
    html.indexOf("<header", app) + "<header".length + 20,
    html.indexOf("</svg>", app) + "</svg>".length,
    html.indexOf('<input type="search"', app),
    html.indexOf('<main class="gal"', app) + 400,
    html.indexOf("</main>", app),
    framed,
  ];
  await page.route("**/*", r => (r.request().isNavigationRequest() ? r.fallback() : r.abort()));
  const shows = async (body: string) => {
    await page.route(`${d.base}/`, r => r.fulfill({ status: 200, contentType: "text/html", body }), { times: 1 });
    await page.goto(`${d.base}/`);
    return quietEval<string>(page, `getComputedStyle(document.getElementById("app")).visibility`);
  };
  for (const at of cuts) expect.soft(await shows(html.slice(0, at)), `cut at ${at}: ${JSON.stringify(html.slice(at - 40, at))}`).toBe("hidden");
  expect(await shows(html)).toBe("visible");
  expect(await quietEval<boolean>(page, `(() => { const r = document.querySelector("#app > .gbar .home .mark").getBoundingClientRect(); return r.width > 0 && r.height > 0; })()`), "the mark, painted").toBe(true);
});

test.describe("short shell views fit without spurious overflow", () => {
  for (const vp of [{ width: 1280, height: 900 }, { width: 899, height: 728 }]) {
    test(`empty gallery, single-card gallery, /tags, and artifact view have no spurious overflow at ${vp.width}x${vp.height}`, async ({ page, freshDaemon: d }) => {
      await page.setViewportSize(vp);
      await seedEmpty(page, d, "owner");

      const checkNoRootOverflow = async (label: string) => {
        const m = await page.evaluate(() => ({
          sh: document.documentElement.scrollHeight,
          ch: document.documentElement.clientHeight,
          sw: document.documentElement.scrollWidth,
          cw: document.documentElement.clientWidth,
        }));
        expect(m.sh, `${label}: vertical overflow (${m.sh} > ${m.ch})`).toBeLessThanOrEqual(m.ch);
        expect(m.sw, `${label}: horizontal overflow (${m.sw} > ${m.cw})`).toBeLessThanOrEqual(m.cw);
      };

      // 1. Empty gallery.
      await page.goto(`${d.base}/`);
      await expect(page.locator("main.gal > .empty-gallery")).toBeVisible();
      await checkNoRootOverflow("empty gallery");

      // 2. Single-card gallery (publish one artifact).
      const s = await registerSession(d.base, d.token, "claude", `fit-${vp.width}`);
      const { artifact } = await publishAs(d.base, d.token, s.id, "Single card", { "index.html": "<main><h2>Solo</h2><p>Short artifact.</p></main>" });
      await page.goto(`${d.base}/`);
      await expect(page.locator(`a.card[href="/a/${artifact.id}"]`)).toBeVisible();
      await expect(page.locator(".gfoot-slot .gfoot")).toBeVisible();
      await checkNoRootOverflow("1-card gallery");

      // 3. Short /tags page.
      await page.goto(`${d.base}/tags`);
      await expect(page.locator("main.gal")).not.toHaveAttribute("aria-busy", "true");
      await expect(page.locator("main.gal .gskel")).toHaveCount(0);
      await checkNoRootOverflow("/tags");

      // 4. Artifact view root and open sidebar have no spurious overflow.
      await page.goto(`${d.base}/a/${artifact.id}`);
      await expect(page.locator("iframe.frame")).toBeVisible();
      await checkNoRootOverflow("artifact view");
      await showThreads(page);
      const sb = page.locator(".sidebar");
      await expect(sb).toBeVisible();
      const sbOverflow = await sb.evaluate(el => ({ sw: el.scrollWidth, cw: el.clientWidth }));
      expect(sbOverflow.sw, `sidebar horizontal overflow (${sbOverflow.sw} > ${sbOverflow.cw})`).toBeLessThanOrEqual(sbOverflow.cw);
    });
  }
});
