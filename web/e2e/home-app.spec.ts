// The home app (apps/clax_app/home, shipped as apps/clax_app/assets/home/
// home.clax): its own tests (tests/home.test.js) run by the inspect view's
// harness over a draft of it, as the agent's render runs them; and the page
// over a fake `home` capability (apps/clax_app/assets/kit/fake-home.js) in
// a plain browser: it lists, opens, starts a make and opens the menu, and
// with no capability it says to open it in Clax. Each run writes renders at
// phone and desktop sizes, light and dark, to target/flutter-app/home/.
import { mkdirSync, readFileSync, readdirSync, statSync } from "node:fs";
import { extname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import type { Page } from "@playwright/test";
import { host, hostChannel, initHost, ofType, type HostMessage } from "./app-host";
import { test, expect, api, contentFrame } from "./fixtures";
import { activationLapsed, quietEval } from "./time";

const repo = fileURLToPath(new URL("../..", import.meta.url));
const source = join(repo, "apps/clax_app/home");
const kit = join(repo, "apps/clax_app/assets/kit");
const shots = join(repo, "target/flutter-app/home");

/** Every file under `dir`, by its path relative to `dir`. */
function tree(dir: string): string[] {
  return readdirSync(dir).flatMap(n => {
    const p = join(dir, n);
    return statSync(p).isDirectory() ? tree(p).map(f => `${n}/${f}`) : [n];
  });
}

/** The home app's files as its bundle carries them: the source (less its
 * manifest) and the kit files the manifest names, under kit/. */
function homeFiles(): Record<string, string> {
  const manifest = JSON.parse(readFileSync(join(source, "manifest.json"), "utf8")) as { kit: string[] };
  const files: Record<string, string> = {};
  for (const f of tree(source)) if (f !== "manifest.json") files[f] = readFileSync(join(source, f), "utf8");
  for (const f of manifest.kit) files[`kit/${f}`] = readFileSync(join(kit, f), "utf8");
  return files;
}

test.describe("its tests in the inspect view", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 412, height: 915 } });

  test("tests/home.test.js passes over the fake home capability", async ({ page, daemon: d }) => {
    const files = homeFiles();
    const r = await api(d.base, d.token, "/api/drafts", { method: "POST", body: JSON.stringify({ title: "Home", capabilities: { db: {} }, files }) }) as { draft: { id: string } };
    const id = r.draft.id;
    await hostChannel(page);
    await page.goto(`${d.base}/a/${id}?app=1&inspect=1`);
    await contentFrame(page, id, 1);
    await initHost(page);
    await expect.poll(async () => (await ofType(page, "ready")).length).toBeGreaterThan(0);
    await host(page, `runTests({ files: ["tests/home.test.js"], testMs: 10000, totalMs: 60000 })`);
    await expect.poll(async () => (await ofType(page, "tests")).length).toBeGreaterThan(0);
    const tests = (await ofType(page, "tests"))[0] as HostMessage & { passed: number; failed: unknown[]; skipped: number };
    expect(tests.failed).toEqual([]);
    expect(tests.skipped).toBe(0);
    expect(tests.passed).toBe(89);
  });
});

type DeviceCall = HostMessage & { id: string; cap: string; method: string; args: unknown[] };

test.describe("in app mode, through the shell", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 412, height: 915 } });

  // The app's answers to the home app's calls, as HomeHost gives them for
  // its recorded home app; every call is answered once, and kept.
  const SAMPLE_APPS = [
    { id: "app-run", title: "Run tracker", updatedAt: "2026-10-16T11:00:00Z", build: null, icon: { monogram: "RT", hue: 20 } },
    { id: "app-groceries", title: "Groceries", updatedAt: "2026-10-16T10:00:00Z", build: null, icon: { word: "groceries" } },
  ];
  const answer = (m: string): unknown => ({ available: true, apps: SAMPLE_APPS, makes: [], unread: 0, needsKey: false })[m] ?? null;

  test("a touch long press arms the tile, and its release asks the app for the menu, which the shell accepts", async ({ page, daemon: d }) => {
    const files = Object.fromEntries(Object.entries(homeFiles()).map(([k, v]) => [k, { content: v, encoding: "utf8" }]));
    const { artifact } = await api(d.base, d.token, "/api/artifacts", { method: "POST", body: JSON.stringify({ title: "Home", capabilities: { home: {}, db: {} }, files }) }) as { artifact: { id: string } };
    await hostChannel(page);
    await page.goto(`${d.base}/a/${artifact.id}?app=1`);
    const frame = await contentFrame(page, artifact.id, 1);
    await initHost(page);
    const answered = new Set<string>();
    const calls: DeviceCall[] = [];
    const serveCalls = async () => {
      for (const c of (await ofType(page, "device")) as DeviceCall[]) {
        if (c.cap !== "home" || answered.has(c.id)) continue;
        answered.add(c.id);
        calls.push(c);
        await host(page, `deviceResult(${JSON.stringify({ id: c.id, ok: true, value: answer(c.method) })})`);
      }
      return calls.map(c => c.method);
    };
    await expect.poll(async () => { await serveCalls(); return frame.locator(".h-tile").count(); }).toBe(2);
    // Once the grid is drawn with its apps, the page says so: Clax lifts
    // its own home screen on that, not on the frame's ready.
    await expect.poll(serveCalls).toContain("shown");
    const order = calls.map(c => c.method);
    expect(order.indexOf("shown")).toBeGreaterThan(order.indexOf("apps"));
    expect(order.filter(m => m === "shown")).toHaveLength(1);

    const box = (await frame.locator('[data-id="app-groceries"] .h-icon').boundingBox())!;
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    const cdp = await page.context().newCDPSession(page);
    const touch = (type: "touchStart" | "touchEnd") => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y, id: 1 }] });
    // The frame's own document, read without granting user activation.
    const origin = new URL(frame.url()).origin;
    const contexts: { id: number; origin: string; auxData?: { isDefault?: boolean } }[] = [];
    cdp.on("Runtime.executionContextCreated", e => { contexts.push(e.context as (typeof contexts)[number]); });
    await cdp.send("Runtime.enable");
    const ctx = contexts.find(c => c.origin === origin && c.auxData?.isDefault)!;
    expect(ctx).toBeTruthy();
    const held = async () => ((await cdp.send("Runtime.evaluate", { contextId: ctx.id, expression: `'held' in document.querySelector('[data-id="app-groceries"]').dataset`, returnByValue: true, userGesture: false })).result.value) as boolean;
    // An earlier tap on the page, off every tile, puts focus in the frame, as
    // the person's taps on the home screen have on a phone. The shell takes a
    // call only with focus in the frame (shell/src/caps/gesture.ts), and the
    // long press below brings none: Chromium moves focus at a touch's tap,
    // which here follows the release (and on a phone a long press makes no
    // tap at all), while the app calls `menu` at the release itself, so that
    // focus could reach the shell before the call or after it.
    const [ex, ey] = [x, y + 300];
    await host(page, `attestPointer({ pointer: 1, phase: "down", x: ${ex}, y: ${ey} })`);
    await page.touchscreen.tap(ex, ey);
    await host(page, `attestPointer({ pointer: 1, phase: "up", x: ${ex}, y: ${ey} })`);
    await expect.poll(() => quietEval<boolean>(page, `document.activeElement === document.querySelector("iframe.frame")`)).toBe(true);
    // No tap in the last 5 s, as on a phone left on the home screen a while.
    await activationLapsed(page);
    // The finger goes down, as the app attests it, and stays down until the tile arms.
    await host(page, `attestPointer({ pointer: 1, phase: "down", x: ${x}, y: ${y} })`);
    await touch("touchStart");
    await expect.poll(held).toBe(true);
    expect(await serveCalls()).not.toContain("menu");
    await touch("touchEnd");
    await host(page, `attestPointer({ pointer: 1, phase: "up", x: ${x}, y: ${y} })`);
    await expect.poll(serveCalls).toContain("menu");
    const menu = calls.find(c => c.method === "menu")!;
    expect(menu.args).toEqual([{ id: "app-groceries", rect: { x: expect.any(Number), y: expect.any(Number), w: 60, h: 60 }, items: [{ id: "star", label: "Star" }] }]);
    // The release's click opens nothing, and nothing says the call failed.
    expect((await serveCalls()).filter(m => m === "open")).toEqual([]);
    await expect(frame.locator(".h-notice")).toHaveCount(0);
  });
});

const ORIGIN = "http://home.test";
const TYPES: Record<string, string> = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".txt": "text/plain" };

/** Serves the home app at ORIGIN; with `fake`, `window.clax.home` is the
 * fake capability over that state (`window.fakeHome` keeps its calls) and
 * `window.clax.db` a fake `db` seeded with `fake.docs` and kept across
 * reloads, each available once kit/fake-home.js has loaded; else the page
 * has no `clax` at all. */
async function serve(page: Page, fake?: Record<string, unknown>) {
  const files = homeFiles();
  await page.route(`${ORIGIN}/**`, route => {
    const path = new URL(route.request().url()).pathname.replace(/^\//, "") || "index.html";
    const body = files[path];
    if (body === undefined) return route.fulfill({ status: 404, body: "" });
    return route.fulfill({ status: 200, contentType: TYPES[extname(path)] ?? "application/octet-stream", body });
  });
  if (fake) {
    await page.addInitScript((state) => {
      const w = window as unknown as Record<string, unknown>;
      type Kit = { fakeHome(s: unknown): object; fakeDb(docs: unknown, o: unknown): object };
      // A namespace whose `available` loads the kit on first read; its
      // other members are those of what `make` builds from it, read live
      // (a test may replace one on `window.fakeHome`).
      const lazy = (make: (kit: Kit) => object) => {
        let made: object | null = null;
        let loaded: Promise<boolean> | undefined;
        return new Proxy({}, {
          get: (_, k) => k === "available"
            ? (loaded ??= import(`${location.origin}/kit/fake-home.js`).then((mod: Kit) => { made = make(mod); return true; }))
            : made ? Reflect.get(made, k) : undefined,
        });
      };
      w.clax = {
        home: lazy(({ fakeHome }) => (w.fakeHome = fakeHome(state))),
        db: lazy(({ fakeDb }) => (w.fakeDb ??= fakeDb((state as { docs?: Record<string, unknown> }).docs ?? {}, { persist: "clax-home-db" })) as object),
      };
    }, fake);
  }
  await page.goto(`${ORIGIN}/index.html`);
}

const calls = (page: Page) => page.evaluate(() => (window as unknown as { fakeHome: { calls: unknown[] } }).fakeHome.calls);

/** Stops `page`'s fake clock (installed before it loaded, and running on
 * in real time until now) once the page has drawn: from here time moves
 * only as the test moves it (`page.clock.runFor`). On a running clock a
 * timer of the page (the hold, a reorder, the hover that groups) can fall
 * due between two steps of a gesture on a slow run: a drag that takes more
 * than REORDER_MS on its way to an app has the neighbours make room, and
 * the app it was to be held over moves away from under the pointer. The
 * jump forward, far past any test's timeout, fires only what was already
 * due on the drawn page. */
async function stopClock(page: Page) {
  await page.clock.pauseAt(await page.evaluate(() => Date.now()) + 60 * 60_000);
}

test.describe("over a fake host", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 412, height: 915 } });

  test("lists, opens, starts a make and opens the menu", async ({ page }) => {
    await serve(page, { unread: 3 });
    await expect(page.locator(".h-tile")).toHaveCount(11);
    await expect(page.locator(".h-label").first()).toHaveText("A packing list for a weekend away");
    await page.locator('[data-id="app-groceries"]').tap();
    await page.getByRole("button", { name: "New app" }).tap();
    await page.locator('[data-id="app-habits"]').click({ button: "right" });
    await page.getByRole("button", { name: "Inbox, 3 unread" }).tap();
    await expect.poll(() => calls(page)).toEqual([
      { method: "open", args: ["app-groceries"] },
      { method: "newApp", args: [] },
      { method: "menu", args: ["app-habits", await page.locator('[data-id="app-habits"] .h-face').evaluate(el => {
        const r = el.getBoundingClientRect();
        return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) };
      }), { items: [{ id: "star", label: "Star" }] }] },
      { method: "openInbox", args: [] },
    ]);
    // Four to a row on a phone, cells at most 112 px.
    const boxes = await page.locator(".h-tile").evaluateAll(els => els.slice(0, 5).map(e => e.getBoundingClientRect()).map(r => ({ x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width) })));
    expect(new Set(boxes.slice(0, 4).map(b => b.y)).size).toBe(1);
    expect(boxes[4].y).toBeGreaterThan(boxes[0].y);
    expect(boxes[0].w).toBeLessThan(113);
  });

  test("stars from the menu, marks a new app, and keeps the arrangement across a reload", async ({ page }) => {
    const seen = ["app-run", "app-groceries", "app-habits", "app-recipes", "app-budget", "app-plants", "app-mood"];
    await serve(page, { makes: [], docs: { "layout/main": { v: 1, starred: [], order: [], seen } } });
    await expect(page.locator('[data-id="app-notes"][data-new]')).toHaveCount(1);
    await page.evaluate(() => { (window as unknown as { fakeHome: { menuPick: string } }).fakeHome.menuPick = "star"; });
    await page.locator('[data-id="app-plants"]').click({ button: "right" });
    await expect(page.locator('.h-section[data-section="starred"] [data-id="app-plants"]')).toHaveCount(1);
    await page.reload();
    await expect(page.locator('.h-section[data-section="starred"] [data-id="app-plants"]')).toHaveCount(1);
    await expect(page.locator('[data-id="app-notes"][data-new]')).toHaveCount(1);
    await page.locator('[data-id="app-notes"]').tap();
    await expect(page.locator('[data-id="app-notes"][data-new]')).toHaveCount(0);
    await page.reload();
    await expect(page.locator(".h-tile[data-id]")).toHaveCount(8);
    await expect(page.locator("[data-new]")).toHaveCount(0);
  });

  test("a touch hold then drag reorders, and a mouse drag to Starred stars", async ({ page }) => {
    await page.clock.install();
    await serve(page, { makes: [] });
    await expect(page.locator(".h-tile[data-id]")).toHaveCount(8);
    await stopClock(page);
    const box = async (sel: string) => (await page.locator(sel).boundingBox())!;
    const from = await box('[data-id="app-run"]');
    const to = await box('[data-id="app-budget"]');
    const cdp = await page.context().newCDPSession(page);
    const touch = (type: "touchStart" | "touchMove" | "touchEnd", x: number, y: number) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y, id: 1 }] });
    const [x0, y0] = [from.x + from.width / 2, from.y + from.height / 2];
    const [x1, y1] = [to.x + to.width / 2, to.y + to.height / 2];
    await touch("touchStart", x0, y0);
    await page.clock.runFor(450);
    for (let i = 1; i <= 8; i++) { await touch("touchMove", x0 + (x1 - x0) * i / 8, y0 + (y1 - y0) * i / 8); await page.clock.runFor(30); }
    await page.clock.runFor(150);
    await touch("touchEnd", x1, y1);
    await page.clock.runFor(1500);
    await expect.poll(() => page.locator('.h-section[data-section="all"] .h-tile[data-id]').evaluateAll(els => els.map(e => (e as HTMLElement).dataset.id).indexOf("app-run"))).toBe(4);
    await expect.poll(() => page.locator(".h-tile[data-id]").evaluateAll(els => els.every(e => !(e as HTMLElement).style.transform))).toBe(true);
    // The release opened nothing.
    expect((await calls(page)).filter(c => (c as { method: string }).method === "open")).toEqual([]);
    const notes = await box('[data-id="app-notes"]');
    await page.mouse.move(notes.x + 30, notes.y + 30);
    await page.mouse.down();
    await page.mouse.move(notes.x + 30, notes.y + 10, { steps: 2 });
    await expect(page.locator(".h-drop")).toBeVisible();
    // The zone opens above the grid without moving the tiles under the
    // pointer; held near the top edge, the page scrolls it into view.
    const bar = await box(".h-bar");
    await page.mouse.move(notes.x + 30, bar.y + bar.height + 8, { steps: 4 });
    await page.clock.runFor(1000);
    const zone = await box(".h-drop");
    expect(zone.y).toBeGreaterThanOrEqual(bar.y + bar.height);
    await page.mouse.move(zone.x + 40, zone.y + 40, { steps: 6 });
    await page.mouse.up();
    await page.clock.runFor(1500);
    await expect(page.locator('.h-section[data-section="starred"] [data-id="app-notes"]')).toHaveCount(1);
  });

  // With reduced motion too: the drag opens the Starred drop zone above the
  // grid and the page scrolls with it, so the pointer stays on the app it is
  // held over in the top rows, and the new group's name field takes focus.
  for (const reduced of [false, true]) test(`${reduced ? "with reduced motion, " : ""}a mouse held over another app makes a group and offers its name; a tap fans the group out`, async ({ page }) => {
    if (reduced) await page.emulateMedia({ reducedMotion: "reduce" });
    await page.clock.install();
    await serve(page, { makes: [] });
    await expect(page.locator(".h-tile[data-id]")).toHaveCount(8);
    await stopClock(page);
    const box = async (sel: string) => (await page.locator(sel).boundingBox())!;
    const from = await box('[data-id="app-mood"]');
    const to = await box('[data-id="app-habits"]');
    const [x0, y0] = [from.x + from.width / 2, from.y + from.height / 2];
    const [x1, y1] = [to.x + to.width / 2, to.y + to.height / 2];
    await page.mouse.move(x0, y0);
    await page.mouse.down();
    await page.mouse.move(x0 + 30, y0, { steps: 2 });
    await page.mouse.move(x1, y1, { steps: 4 });
    await page.clock.runFor(650);
    await expect(page.locator('[data-id="app-habits"][data-grouping]')).toHaveCount(1);
    await page.mouse.up();
    await page.clock.runFor(1500);
    await expect(page.locator(".h-group")).toHaveCount(1);
    await expect(page.locator(".h-group .h-folder-face > .h-face")).toHaveCount(2);
    await expect(page.locator(".h-group .h-label")).toHaveText("Group");
    const name = page.getByRole("textbox", { name: "Group name" });
    await expect(name).toBeFocused();
    await expect(name).toHaveValue("Group");
    await page.keyboard.type("Moods");
    await page.keyboard.press("Enter");
    await expect(name).toHaveCount(0);
    await expect(page.locator(".h-group .h-label")).toHaveText("Moods");
    await page.locator(".h-group").click();
    await page.clock.runFor(1000);
    await expect(page.locator(".h-fan .h-tile[data-id]")).toHaveCount(2);
  });

  test("with reduced motion an app dropped on a group goes straight in, with no flight", async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.clock.install();
    const ids = ["app-run", "app-groceries", "app-habits", "app-recipes", "app-budget", "app-plants", "app-mood", "app-notes"];
    // A starred app, so the drag opens no zone to star by dropping, and
    // the group clear of the band at the top where a drag scrolls the page.
    const layout = { v: 1, starred: ["app-run"], order: ["app-habits", "app-recipes", "app-budget", "g:g1", "app-plants", "app-mood"], groups: { g1: { name: "Lists", apps: ["app-groceries", "app-notes"] } }, seen: ids };
    await serve(page, { makes: [], docs: { "layout/main": layout } });
    await expect(page.locator(".h-group")).toHaveCount(1);
    await stopClock(page);
    await page.evaluate(() => {
      const w = window as unknown as { flew: boolean };
      w.flew = false;
      new MutationObserver(() => { if (document.querySelector(".h-gather")) w.flew = true; }).observe(document.body, { childList: true });
    });
    const from = (await page.locator('[data-id="app-plants"]').boundingBox())!;
    const to = (await page.locator(".h-group .h-folder-face").boundingBox())!;
    await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
    await page.mouse.down();
    await page.mouse.move(from.x + from.width / 2 + 30, from.y + from.height / 2, { steps: 2 });
    await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 4 });
    await page.clock.runFor(650);
    await expect(page.locator(".h-group[data-grouping]")).toHaveCount(1);
    await page.mouse.up();
    await page.clock.runFor(100);
    await expect(page.locator('.h-group [data-app="app-plants"]')).toBeVisible();
    expect(await page.evaluate(() => (window as unknown as { flew: boolean }).flew)).toBe(false);
  });

  test("a tap fans a group out below it, and a tap on the top bar gathers it", async ({ page }) => {
    await page.clock.install();
    const ids = ["app-run", "app-groceries", "app-habits", "app-recipes", "app-budget", "app-plants", "app-mood", "app-notes"];
    const layout = { v: 1, starred: [], order: ["app-run", "g:g1", ...ids.filter(id => !["app-run", "app-groceries", "app-notes"].includes(id))], groups: { g1: { name: "Lists", apps: ["app-groceries", "app-notes"] } }, seen: ids };
    await serve(page, { makes: [], docs: { "layout/main": layout } });
    await expect(page.locator(".h-group .h-folder-face > .h-face")).toHaveCount(2);
    await stopClock(page);
    const before = (await page.locator('[data-id="app-mood"]').boundingBox())!;
    await page.locator(".h-group").tap();
    await page.clock.runFor(1000);
    await expect(page.locator(".h-fan .h-tile[data-id]")).toHaveCount(2);
    await expect.poll(async () => (await page.locator('[data-id="app-mood"]').boundingBox())!.y).toBeGreaterThan(before.y);
    await page.locator(".h-title").tap();
    await page.clock.runFor(1000);
    await expect(page.locator(".h-fan")).toHaveCount(0);
    await expect.poll(async () => (await page.locator('[data-id="app-mood"]').boundingBox())!.y).toBe(before.y);
    // Back gathers it too.
    await page.locator(".h-group").tap();
    await page.clock.runFor(1000);
    await expect(page.locator(".h-fan")).toHaveCount(1);
    await page.goBack();
    await page.clock.runFor(1000);
    await expect(page.locator(".h-fan")).toHaveCount(0);
  });

  test("search finds an app as it is typed and Enter opens it, back closes it, and a pull down opens nothing", async ({ page }) => {
    await serve(page, { makes: [] });
    await expect(page.locator(".h-tile[data-id]")).toHaveCount(8);
    await page.getByRole("button", { name: "Search", exact: true }).tap();
    await expect(page.getByRole("searchbox", { name: "Search apps" })).toBeFocused();
    await page.keyboard.type("gro");
    await expect(page.locator(".h-results .h-tile[data-id]")).toHaveCount(1);
    await page.keyboard.press("Enter");
    await expect.poll(async () => (await calls(page)).at(-1)).toEqual({ method: "open", args: ["app-groceries"] });
    await page.goBack();
    await expect(page.locator(".h-search")).toHaveCount(0);
    await expect(page.locator('.h-section[data-section="all"] .h-tile[data-id]')).toHaveCount(8);
    const cdp = await page.context().newCDPSession(page);
    const touch = (type: "touchStart" | "touchMove" | "touchEnd", y: number) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x: 200, y, id: 1 }] });
    await touch("touchStart", 120);
    for (let y = 140; y <= 300; y += 20) await touch("touchMove", y);
    await touch("touchEnd", 300);
    await expect(page.locator(".h-search")).toHaveCount(0);
    await expect(page.locator(".h-search-ghost")).toHaveCount(0);
  });

  test("Rename from a group's menu opened over search leaves one entry, which one back pops", async ({ page }) => {
    const ids = ["app-run", "app-groceries", "app-habits", "app-recipes", "app-budget", "app-plants", "app-mood", "app-notes"];
    const layout = { v: 1, starred: [], order: ["app-run", "g:g1", ...ids.filter(id => !["app-run", "app-groceries", "app-notes"].includes(id))], groups: { g1: { name: "Lists", apps: ["app-groceries", "app-notes"] } }, seen: ids };
    await serve(page, { makes: [], docs: { "layout/main": layout } });
    await expect(page.locator(".h-group")).toHaveCount(1);
    const hash = () => page.evaluate(() => location.hash);
    // Search open with its field empty shows the grid, and the group's menu opens over it.
    await page.getByRole("button", { name: "Search", exact: true }).tap();
    await expect(page.getByRole("searchbox", { name: "Search apps" })).toBeFocused();
    await page.locator(".h-group").click({ button: "right" });
    await expect(page.locator(".h-group-menu")).toBeVisible();
    await expect.poll(hash).toBe("#menu");
    await page.getByRole("menuitem", { name: "Rename" }).click();
    await expect(page.getByRole("textbox", { name: "Group name" })).toBeFocused();
    await expect(page.locator(".h-search")).toHaveCount(0);
    await expect.poll(hash).toBe("#name");
    await page.goBack();
    await expect(page.locator(".h-name")).toHaveCount(0);
    await expect.poll(hash).toBe("");
    await expect(page.locator(".h-search, .h-group-menu")).toHaveCount(0);
  });

  test("without the home capability it says to open it in Clax", async ({ page }) => {
    await serve(page);
    await expect(page.locator(".h-message")).toContainText("This is a Clax home screen.Open it in the Clax app.");
    await expect(page.locator(".h-grid")).toHaveCount(0);
  });
});

test.describe("dark colours", () => {
  test.use({ viewport: { width: 1280, height: 800 }, colorScheme: "dark" });

  test("a menu item's hover and press differ from the menu and each other", async ({ page }) => {
    await serve(page, {});
    await page.getByRole("button", { name: "More" }).click();
    const item = page.locator(".h-menu-item").first();
    const bg = (sel: string) => page.locator(sel).first().evaluate(el => getComputedStyle(el).backgroundColor);
    const menu = await bg(".h-menu");
    await item.hover();
    const hover = await bg(".h-menu-item");
    const box = (await item.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    const press = await bg(".h-menu-item");
    await page.mouse.up();
    expect(new Set([menu, hover, press]).size, `${menu} ${hover} ${press}`).toBe(3);
  });

  test("selected text is dark on the pink selection", async ({ page }) => {
    await serve(page, {});
    await expect(page.locator(".h-tile")).toHaveCount(11);
    const sel = await page.locator(".h-label").first().evaluate(el => {
      const s = getComputedStyle(el, "::selection");
      return { fg: s.color, bg: s.backgroundColor };
    });
    expect(sel).toEqual({ fg: "rgb(28, 27, 25)", bg: "rgb(246, 211, 199)" });
  });

  test("a lifted tile carries a 1 px border-hover outline", async ({ page }) => {
    await serve(page, {});
    await expect(page.locator(".h-tile")).toHaveCount(11);
    const shadow = await page.locator('[data-id="app-habits"]').evaluate(el => {
      const face = el.querySelector(".h-face") as HTMLElement;
      face.style.transition = "none";
      el.setAttribute("data-held", "");
      return getComputedStyle(face).boxShadow;
    });
    expect(shadow).toContain("rgb(58, 58, 54) 0px 0px 0px 1px");
  });
});

test.describe("on a desktop", () => {
  test.use({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });

  test("the grid is centred at most 960 wide, and a notice at most 560", async ({ page }) => {
    await serve(page, {});
    await expect(page.locator(".h-tile")).toHaveCount(11);
    const grid = (await page.locator(".h-grid").first().boundingBox())!;
    expect(grid.width).toBeLessThanOrEqual(960);
    expect(Math.abs(grid.x - (1280 - grid.x - grid.width))).toBeLessThanOrEqual(1);
    await page.evaluate(() => { (window as unknown as { fakeHome: { open: () => Promise<never> } }).fakeHome.open = () => Promise.reject({ code: "unavailable" }); });
    await page.locator('[data-id="app-run"]').click();
    const notice = (await page.locator(".h-notice").boundingBox())!;
    expect(Math.round(notice.width)).toBe(560);
  });

  test("a tile lifts under a fine pointer: scale 1.03 and level 1", async ({ page }) => {
    await serve(page, {});
    await expect(page.locator(".h-tile")).toHaveCount(11);
    const face = page.locator('[data-id="app-habits"] .h-face');
    await face.evaluate(el => { (el as HTMLElement).style.transition = "none"; });
    await page.locator('[data-id="app-habits"]').hover();
    const lifted = await face.evaluate(el => ({ transform: getComputedStyle(el).transform, shadow: getComputedStyle(el).boxShadow }));
    expect(lifted.transform).toBe("matrix(1.03, 0, 0, 1.03, 0, 0)");
    expect(lifted.shadow).toContain("rgba(20, 20, 15, 0.05) 0px 4px 16px");
  });
});

test.describe("renders", () => {
  const sizes = { phone: { width: 412, height: 915 }, desktop: { width: 1280, height: 800 } } as const;
  for (const [size, viewport] of Object.entries(sizes)) {
    for (const scheme of ["light", "dark"] as const) {
      test.describe(`${size} ${scheme}`, () => {
        test.use({ viewport, colorScheme: scheme, deviceScaleFactor: 2, isMobile: size === "phone", hasTouch: size === "phone" });
        test(`home ${size} ${scheme}`, async ({ page }) => {
          mkdirSync(shots, { recursive: true });
          await serve(page, {});
          await expect(page.locator(".h-tile")).toHaveCount(11);
          await page.evaluate(() => Promise.all([...document.images].map(i => i.decode().catch(() => {}))));
          await page.screenshot({ path: join(shots, `home-${size}-${scheme}.png`), animations: "disabled" });
          await page.evaluate(async () => {
            const { mount } = await import(`${location.origin}/home.js`);
            const { fakeHome, SAMPLE } = await import(`${location.origin}/kit/fake-home.js`);
            const home = fakeHome({
              needsKey: true, unread: 12,
              makes: [
                { id: "m1", request: "A step counter", state: "making", progress: { done: 3, total: 7 } },
                { id: "m2", request: "A tide table", state: "offline", progress: null },
                { id: "m3", request: "A chore chart", state: "failed", progress: null },
              ],
              // Each sync badge on a tile, the warm ↓ among them.
              apps: SAMPLE.apps.map((a: { id: string }) => (a.id === "app-notes"
                ? { ...a, build: { done: 2, total: 5 } }
                : { ...a, sync: ({ "app-run": "live", "app-groceries": "update", "app-habits": "ahead", "app-recipes": "diverged" } as Record<string, string>)[a.id] ?? null })),
            });
            home.open = () => Promise.reject({ code: "no_gesture", message: "tap" });
            mount(document.getElementById("app"), home);
          });
          await expect(page.locator(".h-key")).toBeVisible();
          await page.locator('[data-id="app-run"]').click();
          await expect(page.locator(".h-notice")).toHaveText("Tap again to open Run tracker");
          await page.evaluate(() => Promise.all([...document.images].map(i => i.decode().catch(() => {}))));
          await page.screenshot({ path: join(shots, `home-states-${size}-${scheme}.png`), animations: "disabled" });
          await page.evaluate(async () => {
            const { mount } = await import(`${location.origin}/home.js`);
            const { fakeHome, fakeDb, SAMPLE } = await import(`${location.origin}/kit/fake-home.js`);
            const ids = SAMPLE.apps.map((a: { id: string }) => a.id);
            const db = fakeDb({ "layout/main": { v: 1, starred: ["app-run", "app-notes"], order: ids.filter((id: string) => !["app-run", "app-notes", "app-mood"].includes(id)), seen: ids.filter((id: string) => id !== "app-mood") } });
            mount(document.getElementById("app"), fakeHome({ makes: [] }), { db });
          });
          await expect(page.locator(".h-heading")).toHaveCount(2);
          await page.evaluate(() => Promise.all([...document.images].map(i => i.decode().catch(() => {}))));
          await page.screenshot({ path: join(shots, `home-starred-${size}-${scheme}.png`), animations: "disabled" });
          // A drag caught midway: the tile lifted under the pointer, its
          // neighbours moved aside to show where it lands.
          const habits = (await page.locator('[data-id="app-habits"]').boundingBox())!;
          const cells = () => page.locator(".h-tile[data-id]").evaluateAll(els => els.map(e => `${(e as HTMLElement).style.gridColumn}/${(e as HTMLElement).style.gridRow}`));
          const placed = await cells();
          await page.mouse.move(habits.x + habits.width / 2, habits.y + 40);
          await page.mouse.down();
          await page.mouse.move(habits.x + habits.width / 2 + 60, habits.y + 80, { steps: 4 });
          await expect(page.locator(".h-page[data-dragging]")).toHaveCount(1);
          // The neighbours make room once the pointer rests in the new slot.
          await expect.poll(cells).not.toEqual(placed);
          await expect.poll(() => page.locator(".h-tile[data-id]:not([data-dragging])").evaluateAll(els => els.every(e => !(e as HTMLElement).style.transform))).toBe(true);
          await page.screenshot({ path: join(shots, `home-drag-${size}-${scheme}.png`), animations: "disabled" });
          await page.mouse.up();
          // With nothing starred, a drag opens the zone to star by dropping:
          // scrolled into view, with the pointer over it.
          await page.evaluate(async () => {
            const { mount } = await import(`${location.origin}/home.js`);
            const { fakeHome, fakeDb, SAMPLE } = await import(`${location.origin}/kit/fake-home.js`);
            const ids = SAMPLE.apps.map((a: { id: string }) => a.id);
            mount(document.getElementById("app"), fakeHome({ makes: [] }), { db: fakeDb({ "layout/main": { v: 1, starred: [], order: ids, seen: ids } }) });
          });
          await expect(page.locator(".h-tile[data-id]")).toHaveCount(8);
          const plants = (await page.locator('[data-id="app-plants"]').boundingBox())!;
          await page.mouse.move(plants.x + plants.width / 2, plants.y + 40);
          await page.mouse.down();
          await page.mouse.move(plants.x + plants.width / 2, plants.y + 20, { steps: 2 });
          await expect(page.locator(".h-drop")).toHaveCount(1);
          await page.evaluate(() => scrollTo(0, 0));
          const drop = (await page.locator(".h-drop").boundingBox())!;
          await page.mouse.move(drop.x + drop.width / 2, drop.y + drop.height / 2, { steps: 4 });
          await expect(page.locator(".h-drop[data-over]")).toHaveCount(1);
          await expect.poll(() => page.locator(".h-tile[data-id]:not([data-dragging])").evaluateAll(els => els.every(e => !(e as HTMLElement).style.transform))).toBe(true);
          await page.screenshot({ path: join(shots, `home-drop-${size}-${scheme}.png`), animations: "disabled" });
          await page.mouse.up();
          // Two starred apps, a group of three and a group of four, then
          // the second fanned out, then an app held over another, on a
          // folder's backing to group.
          await page.evaluate(async () => {
            const { mount } = await import(`${location.origin}/home.js`);
            const { fakeHome, fakeDb, SAMPLE } = await import(`${location.origin}/kit/fake-home.js`);
            const at = SAMPLE.apps[7].updatedAt;
            const apps = [...SAMPLE.apps,
              { id: "app-tide", title: "Tide table", updatedAt: at, build: null, icon: { monogram: "TT", hue: 200 } },
              { id: "app-steps", title: "Step counter", updatedAt: at, build: null, icon: { word: "fitness" } },
              { id: "app-water", title: "Water", updatedAt: at, build: null, icon: { word: "water" } }];
            const ids = apps.map((a: { id: string }) => a.id);
            const layout = {
              v: 1, starred: ["app-run", "app-notes"], order: ["g:g1", "app-steps", "g:g2", "app-water"], seen: ids,
              groups: { g1: { name: "Lists", apps: ["app-groceries", "app-budget", "app-plants"] }, g2: { name: "Fun", apps: ["app-habits", "app-recipes", "app-mood", "app-tide"] } },
            };
            mount(document.getElementById("app"), fakeHome({ makes: [], apps }), { db: fakeDb({ "layout/main": layout }) });
          });
          await expect(page.locator(".h-group")).toHaveCount(2);
          await page.evaluate(() => Promise.all([...document.images].map(i => i.decode().catch(() => {}))));
          await page.screenshot({ path: join(shots, `home-groups-${size}-${scheme}.png`), animations: "disabled" });
          await page.locator('.h-group[data-group="g2"]').click();
          await expect(page.locator(".h-fan .h-tile[data-id]")).toHaveCount(4);
          await expect.poll(() => page.locator(".h-tile[data-key]").evaluateAll(els => els.every(e => !(e as HTMLElement).style.transform))).toBe(true);
          await page.evaluate(() => Promise.all([...document.images].map(i => i.decode().catch(() => {}))));
          await page.screenshot({ path: join(shots, `home-fan-${size}-${scheme}.png`), animations: "disabled" });
          // One of its apps caught mid-drag out of the row, the row closed
          // up behind it; the page losing focus then puts it back.
          const recipes = (await page.locator('.h-fan [data-id="app-recipes"]').boundingBox())!;
          await page.mouse.move(recipes.x + recipes.width / 2, recipes.y + recipes.height / 2);
          await page.mouse.down();
          await page.mouse.move(recipes.x + recipes.width / 2 + 30, recipes.y + recipes.height / 2 + 110, { steps: 4 });
          await expect(page.locator('.h-fan [data-id="app-recipes"][data-dragging]')).toHaveCount(1);
          await expect.poll(() => page.locator(".h-fan .h-tile:not([data-dragging])").evaluateAll(els => els.every(e => !(e as HTMLElement).style.marginLeft))).toBe(true);
          await expect.poll(() => page.locator(".h-tile[data-id]:not([data-dragging])").evaluateAll(els => els.every(e => !(e as HTMLElement).style.transform))).toBe(true);
          await page.screenshot({ path: join(shots, `home-fan-drag-${size}-${scheme}.png`), animations: "disabled" });
          await page.evaluate(() => dispatchEvent(new Event("blur")));
          await page.mouse.up();
          await expect(page.locator(".h-page[data-dragging]")).toHaveCount(0);
          await expect(page.locator(".h-fan .h-tile[data-id]")).toHaveCount(4);
          await page.locator(".h-title").click();
          await expect(page.locator(".h-fan")).toHaveCount(0);
          await expect.poll(() => page.locator(".h-tile[data-key]").evaluateAll(els => els.every(e => !(e as HTMLElement).style.transform))).toBe(true);
          const water = (await page.locator('[data-id="app-water"]').boundingBox())!;
          const steps = (await page.locator('[data-id="app-steps"]').boundingBox())!;
          await page.mouse.move(water.x + water.width / 2, water.y + water.height / 2);
          await page.mouse.down();
          await page.mouse.move(water.x + water.width / 2 + 20, water.y + water.height / 2, { steps: 2 });
          await page.mouse.move(steps.x + steps.width / 2, steps.y + steps.height / 2, { steps: 2 });
          await expect(page.locator('[data-id="app-steps"][data-grouping]')).toHaveCount(1);
          await expect.poll(() => page.locator(".h-tile[data-key]:not([data-dragging])").evaluateAll(els => els.every(e => !(e as HTMLElement).style.transform))).toBe(true);
          await page.screenshot({ path: join(shots, `home-grouping-${size}-${scheme}.png`), animations: "disabled" });
          await page.mouse.up();
          // Search for "re" over a starred app, a group and the rest:
          // one match from each, the group's named under it; then a
          // query that matches nothing; then a pull caught midway.
          await page.evaluate(async () => {
            const { mount } = await import(`${location.origin}/home.js`);
            const { fakeHome, fakeDb, SAMPLE } = await import(`${location.origin}/kit/fake-home.js`);
            const ids = SAMPLE.apps.map((a: { id: string }) => a.id);
            const layout = {
              v: 1, starred: ["app-recipes", "app-notes"], order: ["app-run", "g:g1", "app-habits", "app-mood"], seen: ids,
              groups: { g1: { name: "Lists", apps: ["app-groceries", "app-budget", "app-plants"] } },
            };
            mount(document.getElementById("app"), fakeHome({ makes: [] }), { db: fakeDb({ "layout/main": layout }) });
          });
          await expect(page.locator(".h-group")).toHaveCount(1);
          await page.getByRole("button", { name: "Search", exact: true }).click();
          await page.keyboard.type("re");
          // The pointer leaves the button, so it shows no hover.
          await page.mouse.move(1, viewport.height - 1);
          await expect(page.locator(".h-results .h-tile[data-id]")).toHaveCount(3);
          await expect(page.locator(".h-results .h-in-group")).toHaveText(["Lists"]);
          await page.evaluate(() => Promise.all([...document.images].map(i => i.decode().catch(() => {}))));
          await page.screenshot({ path: join(shots, `home-search-${size}-${scheme}.png`), animations: "disabled" });
          await page.keyboard.type("zzz");
          await expect(page.locator(".h-results-empty")).toHaveText("No apps match “rezzz”");
          await page.screenshot({ path: join(shots, `home-search-none-${size}-${scheme}.png`), animations: "disabled" });
          await page.keyboard.press("Escape");
          await expect(page.locator(".h-search")).toHaveCount(0);
          // A starred app, a group and eight apps, every tile in one
          // cell, from a layout an earlier release wrote with big tiles
          // on; then one tile caught mid-drag.
          await page.evaluate(async () => {
            const { mount } = await import(`${location.origin}/home.js`);
            const { fakeHome, fakeDb, SAMPLE } = await import(`${location.origin}/kit/fake-home.js`);
            const at = SAMPLE.apps[7].updatedAt;
            const apps = [...SAMPLE.apps,
              { id: "app-tide", title: "Tide table", updatedAt: at, build: null, icon: { monogram: "TT", hue: 200 } },
              { id: "app-steps", title: "Step counter", updatedAt: at, build: null, icon: { word: "fitness" } },
              { id: "app-water", title: "Water", updatedAt: at, build: null, icon: { word: "water" } }];
            const ids = apps.map((a: { id: string }) => a.id);
            const now = new Date();
            const day = now.toISOString().slice(0, 10);
            const o = (n: number) => ({ n, last: now.toISOString(), days: { [day]: n } });
            const layout = {
              bigTiles: true, big: ["app-budget", "app-mood", "app-plants"],
              v: 1, starred: ["app-run"], seen: ids,
              order: ["app-groceries", "app-budget", "g:g1", "app-habits", "app-mood", "app-recipes", "app-tide", "app-plants", "app-water"],
              groups: { g1: { name: "Lists", look: "folder", apps: ["app-notes", "app-steps"] } },
              opens: { "app-budget": o(9), "app-mood": o(6), "app-plants": o(5), "app-habits": o(4) },
            };
            mount(document.getElementById("app"), fakeHome({ makes: [], apps }), { db: fakeDb({ "layout/main": layout }) });
          });
          await expect(page.locator(".h-tile[data-id]")).toHaveCount(9);
          expect(await page.locator(".h-tile[data-id]").evaluateAll(els => els.every(e => !(e as HTMLElement).style.gridColumn.endsWith("span 2")))).toBe(true);
          await page.evaluate(() => Promise.all([...document.images].map(i => i.decode().catch(() => {}))));
          await page.screenshot({ path: join(shots, `home-arranged-${size}-${scheme}.png`), animations: "disabled" });
          const mood = (await page.locator('[data-id="app-mood"]').boundingBox())!;
          await page.mouse.move(mood.x + mood.width / 2, mood.y + mood.height / 2);
          await page.mouse.down();
          await page.mouse.move(mood.x + mood.width / 2 + 40, mood.y + mood.height / 2 - 70, { steps: 4 });
          await expect(page.locator(".h-page[data-dragging]")).toHaveCount(1);
          await expect.poll(() => page.locator(".h-tile[data-id]:not([data-dragging])").evaluateAll(els => els.every(e => !(e as HTMLElement).style.transform))).toBe(true);
          await page.screenshot({ path: join(shots, `home-arranged-drag-${size}-${scheme}.png`), animations: "disabled" });
          // The page losing focus ends the drag where it began.
          await page.evaluate(() => dispatchEvent(new Event("blur")));
          await page.mouse.up();
          await expect(page.locator(".h-page[data-dragging]")).toHaveCount(0);
          await page.evaluate(async () => {
            const { mount } = await import(`${location.origin}/home.js`);
            const { fakeHome } = await import(`${location.origin}/kit/fake-home.js`);
            mount(document.getElementById("app"), fakeHome({ apps: [], makes: [] }));
          });
          await expect(page.locator(".h-message")).toBeVisible();
          await page.screenshot({ path: join(shots, `home-empty-${size}-${scheme}.png`) });
          expect(relative(repo, shots)).toBe("target/flutter-app/home");
        });
      });
    }
  }
});
