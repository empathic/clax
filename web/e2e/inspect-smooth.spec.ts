// A clax's Inspect page (`/inspect/<id>`) loads in its final shape, as the
// gallery's other pages do (`pages-smooth.spec.ts`): each of its views is
// loaded one response at a time (`load-stages.ts`, through
// `gallery-stages.ts`'s staged visit), and at every stage nothing moves
// (the Layout Instability API), the header is where the first frame put
// it, no line says the page is loading, and once the page shows nothing
// in it grows; the page's heading is written once. On a second visit the
// skeleton is the shape this browser kept for that address
// (`gallery-shape.ts`), so it ends where the page does.
//
// The views: Files (none open, a text file open, an image open), Declares,
// Data (and a collection open) and Runs (and a run open), of a clax that
// has something in each; and the states: an empty clax, one that was
// deleted, and an address that names no clax. The local owner loads each
// without the bootstrap block (its navigation never carries one), a LAN
// viewer with it (its parts the owner's routes refuse it show nothing),
// and a hosted Clax's member, who administers nothing, with it: a clax
// shared with them, its Declares (refused), and a clax not shared with
// them. Moving between the views (a tab, a file, a collection, a run, and
// back) keeps the page's frame, marks the choice at once, keeps the view
// shown until the next has its data, and shows no loading line; Inspect
// opens from the artifact's more menu, and Back returns, without anything
// moving. With CLAX_WALKTHROUGH_SHOTS set (walkthrough.ts) the menu's test
// photographs the page's first frame and the settled page.
import type { Page } from "@playwright/test";
import { test, expect, type Daemon, api, contentFrame, postThread, publish, startDaemon } from "./fixtures";
import { hostedDaemon, memberOf, ownerOf, rightsOn } from "./hosted-helpers";
import { fakeMessages, finishTurn, scriptTurn } from "./fake-messages";
import { FORMS, ORDER, SUB, type Who, hasBlock, headerHolds, holds, loadingShown, onOwnPage, pageMissing, probeMain, seed, stagedMove, stagedVisit } from "./gallery-stages";
import { GALLERY_APART, HEADER_MARKS, formatShifts, formatTexts, landmarks, layoutShifts, overlaps, recordLayoutShifts, recordTexts, shiftTotal, shownTexts, textHistory } from "./layout-shift";
import { stageLoad } from "./load-stages";
import { quietEval } from "./time";
import { walkthroughShot } from "./walkthrough";

/** A 64 by 32 PNG, one colour. */
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAEAAAAAgCAIAAAAt/+nTAAAAN0lEQVR42u3PQQkAAAgEsAtmMCMayww+hcEKLNP1WgQEBAQEBAQEBAQEBAQEBAQEBAQEBAQErhbdduCmai3emwAAAABJRU5ErkJggg==";

/** The page's heading, written once as the page shows. */
const HEADING = ".insp .ih h2";

/** The claxen each test inspects. */
type Seeded = { full: string; empty: string; deleted: string; run: string };

/** A daemon with ClaxBot on, its Messages API `fake`. */
const botDaemon = (fake: { base: string }) => startDaemon({
  config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\n`,
  env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000" },
});

/** Publishes `title` with `files` (each `[content, encoding]`) and `capabilities`; answers its ID. */
async function publishFiles(d: Daemon, title: string, files: Record<string, [string, "utf8" | "base64"]>, capabilities: Record<string, unknown> = {}): Promise<string> {
  const body = { title, contract: "clax@1.0", capabilities, files: Object.fromEntries(Object.entries(files).map(([k, [content, encoding]]) => [k, { content, encoding }])) };
  const r = await api(d.base, d.token, "/api/artifacts", { method: "POST", body: JSON.stringify(body) }) as { artifact: { id: string } };
  return r.artifact.id;
}

/** Seeds `d` (the gallery's seed, naming the viewer) with a clax that has
 * something in each view (three files, two capabilities, two documents in
 * a collection, a finished ClaxBot run on a thread), an empty one, and one
 * deleted. */
async function seedInspect(page: Page, d: Daemon, who: Who): Promise<Seeded> {
  await seed(page, d, who);
  const full = await publishFiles(d, "Totals", {
    "index.html": ["<main><h2>Totals</h2></main>", "utf8"],
    "notes/round.txt": ["Round to cents.\nThen sum the column.\n", "utf8"],
    "logo.png": [PNG, "base64"],
  }, { db: {}, net: { hosts: ["api.clax.invalid"] } });
  for (const [path, n] of [["notes/a", 1], ["notes/b", 2]] as const) await api(d.base, d.token, `/api/artifacts/${full}/docs/${path}`, { method: "PUT", body: JSON.stringify({ data: { n }, lww: true }) });
  const t = await postThread(d.base, full, "The totals row should round to cents.");
  const { run } = await api(d.base, d.token, "/api/bot/runs", { method: "POST", body: JSON.stringify({ thread_ids: [t.id], artifact_id: full }) }) as { run: { id: string } };
  await expect.poll(async () => ((await api(d.base, d.token, `/api/bot/runs/${run.id}`)) as { status: string }).status).toBe("finished");
  const empty = await publishFiles(d, "Blank", { "index.html": ["<main></main>", "utf8"] });
  const deleted = await publishFiles(d, "Gone", { "index.html": ["<main></main>", "utf8"] });
  await api(d.base, d.token, `/api/artifacts/${deleted}`, { method: "DELETE" });
  return { full, empty, deleted, run: run.id };
}

/** Starts a daemon whose ClaxBot finishes one run, seeded for `who`. */
async function inspectDaemon(page: Page, who: Who): Promise<{ d: Daemon; s: Seeded; stop: () => Promise<void> }> {
  const fake = await fakeMessages([
    scriptTurn("tu_1", "Read the page", "const a = await clax.artifact.get();\nreturn a.title;", "Reading the page first."),
    finishTurn("The totals row now rounds to cents."),
  ]);
  const d = await botDaemon(fake);
  try {
    return { d, s: await seedInspect(page, d, who), stop: async () => { await d.stop(); await fake.stop(); } };
  } catch (e) {
    await d.stop(); await fake.stop();
    throw e;
  }
}

/** What a view shows once it has its first data, as a JavaScript expression answering true or what is missing. */
const NONE = `!!document.querySelector(".insp .ipart .inone") && /Nothing to show here/.test(document.querySelector(".insp .ipart").textContent) || "the line saying there is nothing to show"`;
const VIEWS = {
  files: `(() => { const t = [...document.querySelectorAll(".insp nav[aria-label=Files] .ifile")].map(b => b.title); return ["index.html", "notes/round.txt", "logo.png"].every(f => t.includes(f)) && !!document.querySelector(".insp .iview .inone") || "the files' tree (" + t.join(", ") + ")"; })()`,
  text: `/Round to cents\\./.test(document.querySelector(".insp .isrc .itx")?.textContent ?? "") || "the open file's text"`,
  image: `(() => { const i = document.querySelector(".insp img.iimg"); return !!i && i.complete && i.naturalWidth === 64 || "the open image"; })()`,
  declares: `document.querySelectorAll(".insp ul[aria-label=Capabilities] li").length === 2 || "the two capabilities"`,
  data: `document.querySelectorAll(".insp ul[aria-label=Collections] button").length === 1 || "the collection"`,
  docs: `document.querySelectorAll(".insp ul[aria-label=Documents] li").length === 2 || "the collection's two documents"`,
  runs: `document.querySelectorAll(".insp ul[aria-label=Runs] button[data-run]").length === 1 || "the run's row"`,
  run: `(/Done/.test(document.querySelector(".insp ol[aria-label=Steps]")?.textContent ?? "") && /Thread run/.test(document.querySelector(".insp .irun .ifacts")?.textContent ?? "")) || "the run's steps and facts"`,
  emptyFiles: `(() => { const t = [...document.querySelectorAll(".insp nav[aria-label=Files] .ifile")].map(b => b.title); return t.includes("index.html") && !t.includes("logo.png") || "the empty clax's tree (" + t.join(", ") + ")"; })()`,
  none: NONE,
  missing: `/No such clax, or you may not read it\\./.test(document.querySelector(".insp .ierr")?.textContent ?? "") || "the line saying there is no such clax"`,
  nowhere: `/This is no clax's address\\./.test(document.querySelector(".insp .ierr")?.textContent ?? "") || "the line saying the address names no clax"`,
};

/** The addresses each staged load visits: a clax with something in each
 * view, and the states (an empty clax, a deleted one, and an address that
 * names none; a part the viewer may not read is a LAN viewer's Declares
 * and Data, and a clax the viewer may not read the hosted member's). */
type Part = "views" | "states";
const PARTS: Record<Part, string> = { views: "each view of a clax with something in it", states: "an empty clax, a deleted one and an address that names none" };

/** Each address of `part` to load, with what it shows once it has its first data, for `who`. */
function addresses(s: Seeded, who: Who, part: Part): [string, string][] {
  const owner = who === "owner";
  if (part === "views") return [
    [`/inspect/${s.full}`, VIEWS.files],
    [`/inspect/${s.full}?file=notes%2Fround.txt`, VIEWS.text],
    [`/inspect/${s.full}?file=logo.png`, VIEWS.image],
    [`/inspect/${s.full}?tab=declares`, owner ? VIEWS.declares : NONE],
    [`/inspect/${s.full}?tab=data`, owner ? VIEWS.data : NONE],
    ...(owner ? [[`/inspect/${s.full}?tab=data&c=notes`, VIEWS.docs] as [string, string]] : []),
    [`/inspect/${s.full}?tab=runs`, VIEWS.runs],
    [`/inspect/${s.full}?tab=runs&run=${s.run}`, VIEWS.run],
  ];
  return [
    [`/inspect/${s.empty}`, VIEWS.emptyFiles],
    [`/inspect/${s.empty}?tab=runs`, NONE],
    [`/inspect/${s.deleted}`, VIEWS.missing],
    ["/inspect/nope", VIEWS.nowhere],
  ];
}

/** The heading's texts: written once, with the page. */
async function headingOnce(p: Page): Promise<void> {
  const h = (await textHistory(p))[HEADING];
  expect.soft(shownTexts(h), formatTexts(HEADING, h)).toHaveLength(1);
}

for (const [form, use] of FORMS) {
  test.describe(`on a ${form}`, () => {
    test.use(use);

    const loads = (["owner", "viewer"] as const).flatMap(who => [false, true].flatMap(again => (["views", "states"] as const).map(part => ({ who, again, part }))));
    for (const { who, again, part } of loads) {
      const how = `${who === "owner" ? "the owner, without the block" : "a LAN viewer, with the block"}${again ? ", a second visit" : ""}`;
      test(`the Inspect page loads ${PARTS[part]} without moving anything or saying it is loading (${how})`, async ({ page }) => {
        const { d, s, stop } = await inspectDaemon(page, who);
        try {
          for (const [path, here] of addresses(s, who, part)) {
            await test.step(path, () => onOwnPage(page, async p => {
              const { order, stages } = await stagedVisit(p, d, path, pageMissing(here, who, who === "owner"), [HEADING], again);
              expect.soft(await hasBlock(p), "the page's bootstrap block").toBe(who === "viewer");
              await holds(p, order, stages, again);
              await headingOnce(p);
            }));
          }
        } finally { await stop(); }
      });
    }

    test("moving between the Inspect page's views keeps its frame, marks the choice at once and shows each view once it has its data", async ({ page }) => {
      const { d, s, stop } = await inspectDaemon(page, "owner");
      try {
        await page.addInitScript(() => { Reflect.deleteProperty(window, "SharedWorker"); });
        await recordLayoutShifts(page);
        await page.goto(`${d.base}/inspect/${s.full}`);
        await expect.poll(() => pageMissing(VIEWS.files)(page)).toEqual([]);
        const tab = (name: string) => page.getByRole("tab", { name, exact: true });
        const moves: [string, () => Promise<void>, string, string][] = [
          ["Declares", () => tab("Declares").click(), `.itabs a[aria-selected=true]`, VIEWS.declares],
          ["Data", () => tab("Data").click(), `.itabs a[aria-selected=true]`, VIEWS.data],
          ["a collection", () => page.getByRole("button", { name: /^notes/ }).click(), `.icols button[aria-pressed=true]`, VIEWS.docs],
          ["Runs", () => tab("Runs").click(), `.itabs a[aria-selected=true]`, VIEWS.runs],
          ["a run", () => page.locator(`button[data-run="${s.run}"]`).click(), `button[data-run][aria-pressed=true], .irun`, VIEWS.run],
          ["back to the runs", () => page.getByRole("button", { name: "← All runs" }).click(), `.itabs a[aria-selected=true]`, VIEWS.runs],
          ["Files", () => tab("Files").click(), `.itabs a[aria-selected=true]`, VIEWS.files],
          ["a file", () => page.getByRole("button", { name: /^round\.txt/ }).click(), `.ifile[aria-current=true]`, VIEWS.text],
          ["an image", () => page.getByRole("button", { name: /^logo\.png/ }).click(), `.ifile[aria-current=true]`, VIEWS.image],
          ["Back", () => page.goBack().then(() => {}), `.ifile[aria-current=true]`, VIEWS.text],
        ];
        for (const [name, act, mark, here] of moves) {
          await test.step(name, async () => {
            let marked: string | null = null;
            const { order, stages } = await stagedMove(page, async () => {
              await act();
              // The choice shows at once, its answers still held.
              marked = await quietEval<string | null>(page, `document.querySelector(${JSON.stringify(`.insp ${mark}`)})?.textContent?.trim() ?? null`);
            }, pageMissing(here), ".insp .itabs");
            const released = `released in order:\n  ${order.join("\n  ")}`;
            expect.soft(marked, `the choice marked before its answers came (${name})`).not.toBeNull();
            expect.soft(loadingShown(stages), `loading lines shown\n${released}`).toEqual([]);
            expect.soft([...new Set(stages.map(x => x.frame))], `the page's tabs\n${released}`).toHaveLength(1);
            expect.soft(stages.filter(x => x.bottom === 0).map(x => `after ${x.stage}: main shows nothing`), released).toEqual([]);
            expect.soft(headerHolds(stages, true), released).toEqual([]);
          });
        }
        expect.soft(shiftTotal(await layoutShifts(page)), formatShifts(await layoutShifts(page))).toBe(0);
      } finally { await stop(); }
    });

    test("on a hosted Clax a member's Inspect page loads with what the member's own routes answer, without moving anything", async ({ browser }) => {
      const { d, origin } = await hostedDaemon();
      try {
        const ada = await ownerOf(browser, origin);
        const shared = (await publish(d.base, d.token, "Totals", { "index.html": "<main><h2>Totals</h2></main>", "notes/round.txt": "Round to cents.\n" })).artifact.id;
        const kept = (await publish(d.base, d.token, "Private", { "index.html": "<main><h2>Private</h2></main>" })).artifact.id;
        // Bea may read Totals alone, and administers nothing.
        const bea = await memberOf(browser, ada, origin, "Bea", rightsOn(shared));
        const at = { ...d, base: origin };
        const tree = `(() => { const t = [...document.querySelectorAll(".insp nav[aria-label=Files] .ifile")].map(b => b.title); return t.includes("notes/round.txt") || "the files' tree (" + t.join(", ") + ")"; })()`;
        for (const [path, here] of [
          [`/inspect/${shared}`, tree],
          [`/inspect/${shared}?file=notes%2Fround.txt`, VIEWS.text],
          [`/inspect/${shared}?tab=declares`, NONE],
          [`/inspect/${kept}`, VIEWS.missing],
        ] as [string, string][]) {
          await test.step(path, () => onOwnPage(bea, async p => {
            const { order, stages } = await stagedVisit(p, at, path, pageMissing(here, "viewer"), [HEADING]);
            expect.soft(await hasBlock(p), "the page's bootstrap block").toBe(true);
            await holds(p, order, stages, false);
            await headingOnce(p);
          }));
        }
      } finally { await d.stop(); }
    });

    test("Inspect opens from the artifact's more menu and Back returns, without anything moving", async ({ page }) => {
      const { d, s, stop } = await inspectDaemon(page, "owner");
      try {
        await page.addInitScript(() => { Reflect.deleteProperty(window, "SharedWorker"); });
        await recordLayoutShifts(page);
        await recordTexts(page, [SUB, HEADING]);
        await page.goto(`${d.base}/a/${s.full}`);
        await contentFrame(page, s.full, 1);
        await page.getByRole("button", { name: "More" }).click();
        const item = page.getByRole("menuitem", { name: "Inspect" });
        await expect(item).toBeVisible();
        const load = await stageLoad(page, ORDER);
        await item.click();
        await page.waitForURL(`${d.base}/inspect/${s.full}`, { waitUntil: "commit" });
        // The Inspect page's document, its frame decided before its body
        // parsed: each stage is read from it, never from the artifact's.
        await expect.poll(() => quietEval<string | null>(page, `location.pathname.startsWith("/inspect/") && document.querySelector("main.gal") ? document.documentElement.dataset.page ?? null : null`)).toBe("page");
        const stages: { stage: string | null; places: Awaited<ReturnType<typeof landmarks>>; loading: string[] }[] = [];
        const first = async () => {
          const shows = await quietEval<Record<string, boolean>>(page, `(() => {
            const seen = s => { const e = document.querySelector(s); if (!e) return false; const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== "hidden"; };
            return { header: seen(".gbar") && seen(".gbar .theme-switch") && seen(".gbar .home"), skeleton: seen("main.gal .gskel"), search: seen(".gbar .search") };
          })()`);
          expect(shows, "the Inspect page's first frame: the header, no search box, the skeleton").toEqual({ header: true, skeleton: true, search: false });
          await walkthroughShot(page, `inspect-frame-${form === "desktop" ? "desktop" : "phone"}`);
        };
        const each = async (stage: string | null) => { stages.push({ stage, places: await landmarks(page, HEADER_MARKS), loading: (await probeMain(page)).loading }); };
        let last: string[] = [];
        const order = await load.drive(async () => (last = await pageMissing(VIEWS.files)(page)).length === 0, { first, each }).catch((e: unknown) => {
          throw new Error(`${String(e)}\nstill missing: ${last.join(", ")}\nreleased in order:\n  ${load.released.join("\n  ")}`);
        });
        await page.unrouteAll({ behavior: "ignoreErrors" });
        const released = `released in order:\n  ${order.join("\n  ")}`;
        const shifts = await layoutShifts(page);
        expect.soft(shiftTotal(shifts), `${formatShifts(shifts)}\n${released}`).toBe(0);
        expect.soft(loadingShown(stages.map(x => ({ ...x, skeleton: false, cards: 0, skeletonCards: 0, bottom: 0 }))), released).toEqual([]);
        expect.soft(headerHolds(stages.map(x => ({ ...x, skeleton: false, cards: 0, skeletonCards: 0, bottom: 0 })), false), released).toEqual([]);
        expect.soft(await overlaps(page, GALLERY_APART), "boxes that overlap at the settled page").toEqual([]);
        await headingOnce(page);
        await walkthroughShot(page, `inspect-loaded-${form === "desktop" ? "desktop" : "phone"}`);

        // Back: the artifact's page again, its stage where its frame put it, nothing moving.
        await page.goBack();
        await expect(page).toHaveURL(`${d.base}/a/${s.full}`);
        await contentFrame(page, s.full, 1);
        const back = await layoutShifts(page);
        expect.soft(shiftTotal(back), formatShifts(back)).toBe(0);
      } finally { await stop(); }
    });
  });
}
