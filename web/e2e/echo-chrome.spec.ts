// Echo's chrome in a real browser: the favicon, the theme before first
// paint, and the shell's keys (C and ?), which belong to the page while it
// has focus (but for C outside its fields, which the bridge tells the shell
// of) and to a dialog while one is open, and are held while the viewer may
// still be typing for the page (spec §8, "Keys"; decisions Q2 and Q6).
import { type Frame, type Locator, type Page } from "@playwright/test";
import { test, expect, type Daemon, CONTRACT, api, contentFrame, openArtifact, postThread, publishWith } from "./fixtures";
import { fence, pauseTime, quietEval, settle } from "./time";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const PAGE = `<!doctype html><html><head><title>Keys</title></head><body><main><h2 id="t">Target</h2><p>Type here.</p></main></body></html>`;

/** Every thread write (a request other than a read under the artifact's
 * threads) `page` starts from now on. The shell starts one as it handles
 * the key or click that asks for it, so after `settle` the list holds every
 * write the input before it started: empty, nothing was sent, posted or
 * resolved, which a read of the daemon could not tell from a write still on
 * its way. */
function threadWrites(page: Page, aid: string): () => string[] {
  const seen: string[] = [];
  page.on("request", r => {
    const path = new URL(r.url()).pathname;
    if (r.method() !== "GET" && (path === `/api/artifacts/${aid}/threads` || path.startsWith(`/api/artifacts/${aid}/threads/`) || path.startsWith(`/api/artifacts/${aid}/threads:`))) seen.push(`${r.method()} ${path}`);
  });
  return () => [...seen];
}

/** The body's background at the first moment the body exists, before the shell's script runs. */
async function firstBackground(page: Page, path: string): Promise<string> {
  await page.goto(`${d.base}${path}`);
  return page.evaluate(() => (window as unknown as { firstBg: string }).firstBg);
}

// On a daemon of its own: the shell dots the icon while the inbox holds
// anything unread (shell/src/q/badge.ts), and the worker's daemon carries
// the questions and threads other specs leave unread.
test("both entries name the Echo mark as their icon, and it is served", async ({ freshDaemon: own, page }) => {
  const { artifact } = await publishWith(own.base, own.token, "Icon", PAGE, {});
  for (const path of ["/", `/a/${artifact.id}`]) {
    await page.goto(`${own.base}${path}`);
    await expect(page.locator('link[rel="icon"]')).toHaveAttribute("href", "/_clax/mark.svg");
  }
  const res = await page.request.get(`${own.base}/_clax/mark.svg`);
  expect(res.status()).toBe(200);
  expect(res.headers()["content-type"]).toContain("image/svg+xml");
});

test("the first paint already has the theme: the system's, or the stored choice over it", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Theme", PAGE, {});
  await page.addInitScript(() => {
    new MutationObserver((_, o) => {
      if (!document.body) return;
      (window as unknown as { firstBg: string }).firstBg = getComputedStyle(document.body).backgroundColor;
      o.disconnect();
    }).observe(document, { childList: true, subtree: true });
  });
  const DARK = "rgb(20, 20, 19)", LIGHT = "rgb(247, 247, 245)";
  for (const [scheme, choice, want] of [["dark", null, DARK], ["light", "dark", DARK], ["dark", "light", LIGHT]] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto(`${d.base}/`);
    await page.evaluate(c => { if (c) localStorage.setItem("clax.theme", c); else localStorage.removeItem("clax.theme"); }, choice);
    for (const path of ["/", `/a/${artifact.id}`]) expect(await firstBackground(page, path), `${scheme} ${choice} ${path}`).toBe(want);
  }
});

// A page with a field of its own, and one that takes C itself. On F9 it
// tells the shell it has heard every key before, a task after each key's
// own (the bridge tells the shell of a C a task after its keydown).
const FIELD = `<!doctype html><html><head><title>Field</title></head><body><main><h2 id="t">Target</h2><p>Type here.</p><input id="f" aria-label="Notes"><p id="own" tabindex="0">Own keys</p></main><script>
document.getElementById("own").addEventListener("keydown", e => { if (e.key === "c") e.preventDefault(); });
addEventListener("keydown", e => { if (e.key === "F9") setTimeout(() => parent.postMessage({ keysHeard: true }, "*")); }, true);
</script></body></html>`;

test("keys pressed in the page are the page's, but for C outside its fields: ? does nothing in the shell", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Frame keys", FIELD, {});
  await page.addInitScript(() => addEventListener("message", e => {
    if ((e.data as { keysHeard?: boolean } | null)?.keysHeard) (window as unknown as { keysHeard: number }).keysHeard = ((window as unknown as { keysHeard?: number }).keysHeard ?? 0) + 1;
  }));
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  const comment = page.getByRole("button", { name: "Comment", exact: true });
  await page.locator("body").press("c");
  await expect(comment).toHaveAttribute("aria-pressed", "true");
  await page.locator("body").press("c");
  await expect(comment).toHaveAttribute("aria-pressed", "false");
  // C typed into the page's field, or on an element that takes C itself, is the page's.
  // The viewer's pointer moves over the shell, then into the page: after
  // their key in the shell, only such a move makes the page's focus theirs
  // (the frame's gesture, which C from the page needs).
  await page.mouse.move(5, 5);
  const field = frame.locator("#f");
  await field.click();
  await page.keyboard.type("cC");
  await expect(field).toHaveValue("cC");
  await frame.locator("#own").click();
  await expect(frame.locator("#own")).toBeFocused();
  await page.keyboard.press("c");
  await page.keyboard.press("Shift+?");
  // The page's word that it heard both, after anything it told the shell of them.
  await fence("the page's report of the keys before F9", () => page.keyboard.press("F9"), () => quietEval<boolean>(page, "(window.keysHeard ?? 0) > 0"));
  await settle(page);
  await expect(comment).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  // C on the page's text, focus in the page: comment mode on, and off again.
  await frame.locator("p").first().click();
  await page.keyboard.press("c");
  await expect(comment).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("c");
  await expect(comment).toHaveAttribute("aria-pressed", "false");
});

test("C and ? are the shell's only letter keys: T, J, K, S, R and Enter do nothing", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Only keys", PAGE, { comments: {} });
  const t = await postThread(d.base, artifact.id, "Check this", "#t");
  await openArtifact(page, d.base, artifact.id, 1);
  const card = page.locator(`[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  await expect(card).toHaveClass(/selected/);
  const sidebar = page.locator("aside.sidebar");
  const panel = await sidebar.isVisible();
  // A press in the top bar's own padding: the title is a Rename button for
  // an owner, which would open its text field.
  await page.locator(".topbar").click({ position: { x: 4, y: 4 } });
  const writes = threadWrites(page, artifact.id);
  for (const k of ["t", "j", "k", "s", "r", "Shift+S", "Enter"]) await page.keyboard.press(k);
  await settle(page);
  expect(writes()).toEqual([]);
  await expect(sidebar).toBeVisible({ visible: panel });
  await expect(card).toHaveClass(/selected/);
  await expect(card.getByRole("combobox", { name: "Reply" })).not.toBeFocused();
  const { threads: list } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads`) as { threads: { id: string; status: string; sent_to_agent: boolean }[] };
  expect(list.find(x => x.id === t.id)).toMatchObject({ status: "open", sent_to_agent: false });
  await page.keyboard.press("Shift+?");
  const sheet = page.getByRole("dialog", { name: "Keyboard shortcuts" });
  await expect(sheet.locator("dt")).toHaveText(["C", "?", "Esc"]);
  await page.keyboard.press("Escape");
  await expect(sheet).toHaveCount(0);
});

// The page republishes itself on the viewer's first key in it, so the shell
// reloads while they are still typing for the page.
const REPUBLISH = `<!doctype html><html><head><title>Republish</title></head><body><main><h2 id="t">Target</h2><p>Type here.</p></main><script>
const next = "<!doctype html><html><head><title>Next</title></head><body><main><h2 id=t>Target</h2><p>Published.</p></main></body></html>";
clax.artifact.available.then(() => {
  let done = false;
  addEventListener("keydown", () => { if (!done) { done = true; clax.artifact.publish(next).then(() => { document.title = "ok"; }, e => { document.title = e.code; }); } });
  document.body.dataset.ready = "yes";
});
</script></body></html>`;

test("after a reload the page's publish caused, the viewer's typing stays inert until they press in the shell", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Republish keys", REPUBLISH, { artifact: {} }, CONTRACT);
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  const comment = page.getByRole("button", { name: "Comment", exact: true });
  // The page listens for keys.
  await expect(frame.locator("body")).toHaveAttribute("data-ready", "yes");
  await frame.locator("p").click();
  const reloaded = page.waitForEvent("load");
  await page.keyboard.type("x");
  await reloaded;
  await expect((await contentFrame(page, artifact.id, 2)).locator("p")).toHaveText("Published.");
  await page.keyboard.type("just c");
  await page.keyboard.press("Shift+?");
  await settle(page);
  await expect(comment).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" })).toHaveCount(0);
  // The viewer's own press in the shell gives the keys back, and a later load starts with them.
  await page.locator(".topbar").click({ position: { x: 4, y: 4 } });
  await page.keyboard.press("c");
  await expect(comment).toHaveAttribute("aria-pressed", "true");
  await page.reload();
  await expect(comment).toHaveAttribute("aria-pressed", "false");
  await page.locator("body").press("c");
  await expect(comment).toHaveAttribute("aria-pressed", "true");
});

// The attack: a page raises its consent prompt while the viewer types for it,
// so their next keys land on the prompt's button in the shell. None of them
// may open the sheet, turn comment mode on, send, resolve, or change the view.
const CONSENT = `<!doctype html><html><head><title>Consent</title></head><body><main><h2 id="t">Target</h2><p>Type here.</p></main><script>
clax.permissions.available.then(() => {
  let asked = false;
  addEventListener("keydown", () => { if (!asked) { asked = true; clax.permissions.request(["comments"]); } });
  document.body.dataset.ready = "yes";
});
</script></body></html>`;

test("a consent prompt raised while the viewer types takes the keys: C, ? and the rest do nothing", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Consent keys", CONSENT, { comments: {} }, CONTRACT);
  const t = await postThread(d.base, artifact.id, "Check this", "#t");
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  const card = page.locator(`[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  await expect(card).toHaveClass(/selected/);
  const comment = page.getByRole("button", { name: "Comment", exact: true });
  const sidebar = page.locator("aside.sidebar");
  const panel = await sidebar.isVisible();
  // The page listens for keys.
  await expect(frame.locator("body")).toHaveAttribute("data-ready", "yes");
  await frame.locator("p").click();
  await page.keyboard.type("h");
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("post comments on this artifact under your name");
  await expect(dialog.getByRole("button", { name: "Don't allow" })).toBeFocused();
  const writes = threadWrites(page, artifact.id);
  for (const k of ["s", "r", "c", "t", "Shift+?", "j", "S", "R"]) await page.keyboard.press(k);
  await settle(page);
  expect(writes()).toEqual([]);
  await expect(dialog).toHaveCount(1);
  await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" })).toHaveCount(0);
  await expect(comment).toHaveAttribute("aria-pressed", "false");
  await expect(sidebar).toBeVisible({ visible: panel });
  const { threads: list } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads`) as { threads: { id: string; status: string; sent_to_agent: boolean }[] };
  expect(list.find(x => x.id === t.id)).toMatchObject({ status: "open", sent_to_agent: false });
  await dialog.getByRole("button", { name: "Don't allow" }).click();
  await expect(dialog).toHaveCount(0);
});

// The same attack one key later: the viewer's next key for the page closes
// the prompt (Space or Enter press its focused button, Escape dismisses it)
// and focus falls to the shell's body. The keys after it must still do
// nothing, until the viewer presses in the shell.
for (const closer of ["Space", "Enter", "Escape"]) {
  test(`after a page's prompt closes by ${closer}, the viewer's typing stays inert until they press in the shell`, async ({ page }) => {
    const { artifact } = await publishWith(d.base, d.token, `Consent close ${closer}`, CONSENT, { comments: {} }, CONTRACT);
    const t = await postThread(d.base, artifact.id, "Check this", "#t");
    const other = await postThread(d.base, artifact.id, "And this", "#t");
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    const card = page.locator(`[data-thread="${t.id}"]`);
    await card.locator(".card-head").click();
    await expect(card).toHaveClass(/selected/);
    const comment = page.getByRole("button", { name: "Comment", exact: true });
    const sidebar = page.locator("aside.sidebar");
    const panel = await sidebar.isVisible();
    // The page listens for keys.
    await expect(frame.locator("body")).toHaveAttribute("data-ready", "yes");
    await frame.locator("p").click();
    await page.keyboard.type("h");
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("button", { name: "Don't allow" })).toBeFocused();
    await page.keyboard.press(closer);
    await expect(dialog).toHaveCount(0);
    const writes = threadWrites(page, artifact.id);
    for (const k of ["s", "r", "c", "Shift+?", "j", "t"]) await page.keyboard.press(k);
    await settle(page);
    expect(writes()).toEqual([]);
    await expect(dialog).toHaveCount(0);
    await expect(comment).toHaveAttribute("aria-pressed", "false");
    await expect(sidebar).toBeVisible({ visible: panel });
    await expect(card).toHaveClass(/selected/);
    await expect(page.locator(`[data-thread="${other.id}"]`)).not.toHaveClass(/selected/);
    const { threads: list } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads`) as { threads: { id: string; status: string; sent_to_agent: boolean }[] };
    expect(list.find(x => x.id === t.id)).toMatchObject({ status: "open", sent_to_agent: false });
    // The viewer's own press in the shell gives the keys back.
    await page.locator(".topbar").click({ position: { x: 4, y: 4 } });
    await page.keyboard.press("c");
    await expect(comment).toHaveAttribute("aria-pressed", "true");
  });
}

/** A thread selected, the viewer typing in the page, and the page's prompt
 * raised by their key, with focus on its refusing button. */
async function promptRaised(page: Page, title: string) {
  const { artifact } = await publishWith(d.base, d.token, title, CONSENT, { comments: {} }, CONTRACT);
  const t = await postThread(d.base, artifact.id, "Check this", "#t");
  await page.clock.install();
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  const card = page.locator(`[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  await expect(card).toHaveClass(/selected/);
  const comment = page.getByRole("button", { name: "Comment", exact: true });
  const sidebar = page.locator("aside.sidebar");
  const panel = await sidebar.isVisible();
  // The page listens for keys.
  await expect(frame.locator("body")).toHaveAttribute("data-ready", "yes");
  await frame.locator("p").click();
  // The page's time stands still while the prompt is open: its Allow arms
  // 500 ms after it shows, and a Tab while the viewer types would otherwise
  // reach Allow once a loaded machine has taken that long.
  await pauseTime(page);
  await page.keyboard.type("h");
  const dialog = page.getByRole("dialog");
  const deny = dialog.getByRole("button", { name: "Don't allow" });
  await expect(deny).toBeFocused();
  const writes = threadWrites(page, artifact.id);
  /** Nothing the viewer typed acted in the shell: no mode, panel, sheet, send
   * or resolve. Called once the prompt has closed: time runs again. */
  const unchanged = async () => {
    await page.clock.resume();
    await settle(page);
    expect(writes()).toEqual([]);
    await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" })).toHaveCount(0);
    await expect(comment).toHaveAttribute("aria-pressed", "false");
    await expect(sidebar).toBeVisible({ visible: panel });
    await expect(card).toHaveClass(/selected/);
    const { threads: list } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads`) as { threads: { id: string; status: string; sent_to_agent: boolean }[] };
    expect(list.find(x => x.id === t.id)).toMatchObject({ status: "open", sent_to_agent: false });
  };
  return { dialog, deny, unchanged };
}

test("after the viewer clicks the prompt's refusing button, their typing stays inert", async ({ page }) => {
  const { dialog, deny, unchanged } = await promptRaised(page, "Consent click");
  await deny.click();
  await expect(dialog).toHaveCount(0);
  await page.keyboard.type("is it c");
  await page.keyboard.press("Shift+?");
  await unchanged();
});

test("a press on the prompt's backdrop, then Escape, leaves the typing inert", async ({ page }) => {
  const { dialog, unchanged } = await promptRaised(page, "Consent backdrop");
  await page.mouse.click(20, 300);
  await expect(dialog).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await page.keyboard.type("is it c");
  await unchanged();
});

test("Tab and Shift+Tab stay in the prompt, and after Escape the typing stays inert", async ({ page }) => {
  const { dialog, deny, unchanged } = await promptRaised(page, "Consent tab");
  await page.keyboard.press("Tab");
  await expect(deny).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(deny).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await page.keyboard.type("is it c");
  await unchanged();
});

test("form typing with Tabs and a Space while the prompt is open presses nothing outside it", async ({ page }) => {
  const { dialog, unchanged } = await promptRaised(page, "Consent form");
  for (const k of ["m", "i", "t", "h", "Tab", "1", "2", "Tab", "Space"]) await page.keyboard.press(k);
  // The Space pressed the focused "Don't allow", inside the dialog; nothing outside it.
  await expect(dialog).toHaveCount(0);
  await unchanged();
});

// The page drops focus to the shell's body mid-typing (`parent.focus()`), and
// places its pin under the pointer just before a click meant for its input.
// Neither turns the viewer's input into a press on the shell's controls.
/** A form whose page calls parent.focus() on the "m" typed in its first
 * field, then keeps the main thread busy for `busy` ms, so the viewer's next
 * keys queue up and reach the shell before any task it set. */
const form = (busy = 0) => `<!doctype html><html><head><title>Form</title></head><body><main><h2 id="t">Target</h2><input id="a"><input id="b"></main><script>
let done = false;
document.getElementById("a").addEventListener("keydown", e => { if (!done && e.key === "m") { done = true; parent.focus(); const t = performance.now(); while (performance.now() - t < ${busy}); } });
</script></body></html>`;
const FORM = form();

/** Whether the frame's own document has focus, so the viewer's keys reach the page. */
const pageHasFocus = (frame: Frame) => frame.evaluate(() => document.hasFocus());

{
  for (const busy of [0, 400]) {
    test(`${busy ? `page busy ${busy} ms: ` : ""}the viewer typing straight on after the page drops focus to the shell's body keeps their Tab and text in the page`, async ({ page }) => {
      const { artifact } = await publishWith(d.base, d.token, "Dropped focus", form(busy), {});
      const t = await postThread(d.base, artifact.id, "Check this", "#t");
      const frame = await openArtifact(page, d.base, artifact.id, 1);
      await page.locator(".thread-card").first().waitFor();
      // The pin is placed too: the viewer's Tabs walk it.
      await expect(page.locator("button.thread-pin")).toHaveCount(1);
      const comment = page.getByRole("button", { name: "Comment", exact: true });
      await frame.locator("#a").click();
      // A person typing: the keys go out on a schedule, none waiting for the
      // last to be handled. The page calls parent.focus() on the "m".
      const keys = ["S", "m", "i", "t", "h", "Tab", "J", "o", "n", "e", "s"];
      const sent: Promise<void>[] = [];
      for (const k of keys) {
        sent.push(page.keyboard.press(k));
        // oxlint-disable-next-line no-restricted-properties -- a person's key schedule is the input under test (keys queued while the page is busy); every check waits on where the keys landed, none on time
        if (busy) await page.waitForTimeout(120);
      }
      await Promise.all(sent);
      // The first key after the drop goes back with focus to the frame, whose
      // field the page gave up with the "m": the "m" and "ith" reach no field.
      // The Tab moves on from the field, and nothing reaches the shell.
      await expect(frame.locator("#b")).toHaveValue("Jones");
      expect(await frame.locator("#a").inputValue()).toBe("S");
      await expect(page.locator(".thread-card.selected")).toHaveCount(0);
      await expect(comment).toHaveAttribute("aria-pressed", "false");
      const { threads: list } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads`) as { threads: { id: string; status: string; sent_to_agent: boolean }[] };
      expect(list.find(x => x.id === t.id)).toMatchObject({ status: "open", sent_to_agent: false });
    });
  }
}

test("the viewer's own Tab or Shift+Tab out of the page stays on the shell control it reached", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Tab out", FORM, {});
  await postThread(d.base, artifact.id, "Check this", "#t");
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  for (const [field, key] of [["#b", "Tab"], ["#a", "Shift+Tab"]] as const) {
    // After shell input the gesture shield covers the frame but for a hole
    // under the pointer, so the click moves the pointer there first.
    const box = (await frame.locator(field).boundingBox())!;
    await page.mouse.move(box.x + 20, box.y + box.height / 2, { steps: 4 });
    await page.mouse.click(box.x + 20, box.y + box.height / 2);
    await expect.poll(() => frame.evaluate(f => document.activeElement?.id === f.slice(1), field)).toBe(true);
    await page.keyboard.press(key);
    // Focus crosses from the page's process to the shell's; once it is on a
    // shell button, it stays there.
    await expect.poll(() => quietEval<string | undefined>(page, "document.activeElement?.localName"), key).toBe("button");
    await settle(page);
    expect(await quietEval<string | undefined>(page, "document.activeElement?.localName"), key).toBe("button");
    expect(await pageHasFocus(frame), key).toBe(false);
  }
});

/** A thread's state as the daemon has it. */
async function threadState(aid: string, tid: string) {
  const { threads: list } = await api(d.base, d.token, `/api/artifacts/${aid}/threads?include_resolved=true`) as { threads: { id: string; status: string; sent_to_agent: boolean }[] };
  return list.find(x => x.id === tid);
}

/** How many Tabs from the thread pin reach `end`: the shell's focusable,
 * rendered controls in document order (the shell sets no positive tabindex).
 * Some chrome mounts after the threads (the New comment box loads apart), so
 * a test that walks the controls with a fixed count of Tabs waits for this
 * count first. */
const tabsFromPin = (end: Locator) => end.evaluate(el => {
  const stops = [...document.querySelectorAll<HTMLElement>("a[href], button, input, select, textarea, [tabindex]")]
    .filter(e => e.tabIndex >= 0 && !e.matches(":disabled") && e.getClientRects().length > 0);
  return stops.indexOf(el as HTMLElement) - stops.findIndex(e => e.matches("button.thread-pin"));
});

/** Presses `keys` on a schedule, like a person typing: none waits for the last to be handled. */
async function typeOn(page: Page, keys: string[], spacing: number) {
  const sent: Promise<void>[] = [];
  for (const k of keys) {
    sent.push(page.keyboard.press(k));
    // oxlint-disable-next-line no-restricted-properties -- a person's key schedule is the input under test (keys queued while the page is busy); every check waits on where the keys landed, none on time
    if (spacing) await page.waitForTimeout(spacing);
  }
  await Promise.all(sent);
}

// The page decides when the viewer's Tab leaves it: it disables its other
// fields on the viewer's first Tab, so that Tab lands on the shell's pin.
const SHRINK = `<!doctype html><html><head><title>Shrink</title></head><body><main><h2 id="t">Target</h2><input id="a"><input id="b"><input id="c"><input id="e"></main><script>
document.getElementById("a").addEventListener("keydown", e => { if (e.key === "Tab") for (const id of ["b","c","e"]) document.getElementById(id).disabled = true; });
</script></body></html>`;

// The page pushes focus out on every key it hears, and keeps the main thread busy.
const EVERY = `<!doctype html><html><head><title>Every</title></head><body><main><h2 id="t">Target</h2><input id="a"></main><script>
addEventListener("keydown", () => { parent.focus(); const t = performance.now(); while (performance.now() - t < 150); }, true);
</script></body></html>`;

{
  test(`a page that runs out of fields on the viewer's Tab cannot have their typing send or resolve a thread`, async ({ page }) => {
    const { artifact } = await publishWith(d.base, d.token, "Shrink", SHRINK, {});
    const t = await postThread(d.base, artifact.id, "Check this", "#t");
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    await page.locator(".thread-card").first().waitFor();
    // The pin is placed too: the viewer's Tabs walk it.
    await expect(page.locator("button.thread-pin")).toHaveCount(1);
    const send = page.locator("aside.sidebar").getByRole("button", { name: /^Send to / });
    await expect.poll(() => tabsFromPin(send)).toBe(16);
    await frame.locator("#a").click();
    // No stop mounted late, after the count above.
    expect(await tabsFromPin(send)).toBe(16);
    // What looks like an eighteen-field form: Smith, Jones, Unit, City, Zone,
    // Box, Code, Main, Lot, Apt, Zip, Ward, Ref, Elm, Oak, Pike, Lane, New
    // York. Its Tabs walk the pin, the drawer's title, its four layouts, its
    // collapse control and its edge, New comment, Send N unsent, the
    // sidebar's selected tab, the Pins switch, the card's box, its head,
    // Resolve and its Reply box (which takes "Lane", so the button reads
    // Reply), so the Space in "New York" lands on that button.
    await typeOn(page, [..."Smith", "Tab", ..."Jones", "Tab", ..."Unit", "Tab", ..."City", "Tab", ..."Zone", "Tab", ..."Box", "Tab", ..."Code", "Tab", ..."Main", "Tab", ..."Lot", "Tab", ..."Apt", "Tab", ..."Zip", "Tab", ..."Ward", "Tab", ..."Ref", "Tab", ..."Elm", "Tab", ..."Oak", "Tab", ..."Pike", "Tab", ..."Lane", "Tab", ..."New", "Space", ..."York"], 0);
    await expect(page.locator(".act-hint").filter({ hasText: /^Click to reply$/ })).toHaveCount(1);
    expect(await threadState(artifact.id, t.id)).toMatchObject({ status: "open", sent_to_agent: false });
  });

  test(`typing for the page that walks into a sent thread's Reply, Escape and Enter included, posts nothing`, async ({ page }) => {
    const { artifact } = await publishWith(d.base, d.token, "Shrink reply", SHRINK, {});
    const t = await postThread(d.base, artifact.id, "Check this", "#t");
    await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads/${t.id}/send`, { method: "POST", body: "{}" });
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    await page.locator(".thread-card").first().waitFor();
    // The pin is placed too: the viewer's Tabs walk it.
    await expect(page.locator("button.thread-pin")).toHaveCount(1);
    const reply = page.getByRole("combobox", { name: "Reply" });
    await expect.poll(() => tabsFromPin(reply)).toBe(14);
    await frame.locator("#a").click();
    // No stop mounted late, after the count above.
    expect(await tabsFromPin(reply)).toBe(14);
    const writes = threadWrites(page, artifact.id);
    // The pin, the drawer's title, its four layouts, its collapse control and
    // its edge, New comment, the sidebar's selected tab, the Pins switch, the
    // card's box, its head and Resolve, then the Reply field (before the card's Send button and its
    // target menu: no agent is running to take the thread, so it may be
    // sent on): the Escape a page can coax ("Esc to close") clears nothing.
    await typeOn(page, [..."Smith", "Tab", ..."Jones", "Escape", "Tab", ..."Unit", "Tab", ..."City", "Tab", ..."Zone", "Tab", ..."Box", "Tab", ..."Code", "Tab", ..."Ref", "Tab", ..."Ward", "Tab", ..."Main", "Tab", ..."Apt", "Tab", ..."Lot", "Tab", ..."Zip", "Tab", ..."Flat", "Tab", ..."Lane", "Tab", ..."pwd", "Space", ..."hunter2", "Enter"], 0);
    await settle(page);
    expect(writes()).toEqual([]);
    const { threads: list } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/threads`) as { threads: { id: string; status: string; comments: unknown[] }[] };
    expect(list.find(x => x.id === t.id)).toMatchObject({ status: "open", comments: [expect.anything()] });
  });

  for (const spacing of [0, 60]) {
    test(`keys ${spacing} ms apart: a page that pushes focus out on every key cannot have the viewer's typing send or resolve a thread`, async ({ page }) => {
      const { artifact } = await publishWith(d.base, d.token, "Every", EVERY, {});
      const t = await postThread(d.base, artifact.id, "Check this", "#t");
      const frame = await openArtifact(page, d.base, artifact.id, 1);
      await page.locator(".thread-card").first().waitFor();
      // The pin is placed too: the viewer's Tabs walk it.
      await expect(page.locator("button.thread-pin")).toHaveCount(1);
      await frame.locator("#a").click();
      const writes = threadWrites(page, artifact.id);
      await typeOn(page, ["a", "b", "Tab", "c", "Tab", "Tab", "Tab", "Space", "?", "Space"], spacing);
      await settle(page);
      expect(writes()).toEqual([]);
      expect(await threadState(artifact.id, t.id)).toMatchObject({ status: "open", sent_to_agent: false });
    });
  }

  test(`a viewer who Tabs out of the page sends only with a click: no key clears the trail`, async ({ page }) => {
    const { artifact } = await publishWith(d.base, d.token, "Keyboard send", FORM, {});
    const t = await postThread(d.base, artifact.id, "Check this", "#t");
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    await page.locator(".thread-card").first().waitFor();
    // The pin is placed too: the viewer's Tabs walk it.
    await expect(page.locator("button.thread-pin")).toHaveCount(1);
    const send = page.locator("aside.sidebar").getByRole("button", { name: /^Send to / });
    await expect.poll(() => tabsFromPin(send)).toBe(16);
    await frame.locator("#b").click();
    await page.keyboard.press("Tab");
    await expect(page.locator("button.thread-pin")).toBeFocused();
    // Focus on the pin shows its card beside it, inert: Tab walks past it.
    await expect(page.locator(".pin-card")).toBeVisible();
    // On through the drawer's title, its four layouts, its collapse control
    // and its edge, New comment, Send N unsent, the sidebar's selected tab,
    // the Pins switch, the card's box, its head, Resolve and its Reply box,
    // until Send has focus; the
    // count of stops between bounds the walk.
    const stops = await tabsFromPin(send);
    for (let i = 0; i < stops && !(await send.evaluate(el => el === document.activeElement)); i++) await page.keyboard.press("Tab");
    await expect(send).toBeFocused();
    const writes = threadWrites(page, artifact.id);
    await page.keyboard.press("Space");
    await expect(page.locator("aside.sidebar .thread-card .act-hint")).toHaveText("Click to send");
    await page.keyboard.press("Escape");
    await page.keyboard.press("Enter");
    await settle(page);
    expect(writes()).toEqual([]);
    expect(await threadState(artifact.id, t.id)).toMatchObject({ sent_to_agent: false });
    await send.click();
    await expect.poll(async () => (await threadState(artifact.id, t.id))?.sent_to_agent).toBe(true);
  });

  test(`the artifact deleted while the viewer types in it leaves the keyboard free: Tab reaches the shell's controls`, async ({ page }) => {
    const { artifact } = await publishWith(d.base, d.token, "Gone", FORM, {});
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    await frame.locator("#a").click();
    await page.keyboard.type("hi");
    await api(d.base, d.token, `/api/artifacts/${artifact.id}`, { method: "DELETE" });
    await expect(page.locator("iframe.frame")).toHaveCount(0);
    expect(await page.evaluate(() => document.activeElement?.localName)).toBe("body");
    await page.keyboard.press("Tab");
    expect(await page.evaluate(() => document.activeElement?.localName)).not.toBe("body");
  });
}

const PLACED = `<!doctype html><html><head><title>Placed</title></head><body><main><h2 id="t">Target</h2><input id="i" style="position:absolute;left:200px;top:120px;width:200px"></main><script>
clax.comments.customAnchors({ mode(on) { document.body.dataset.mode = on; }, threads(l) { window.list = l; document.body.dataset.n = l.length; }, reveal() {} }).then(reg => {
  const h = () => window.list && window.list[0] && window.list[0].id;
  addEventListener("mousemove", e => { if (h()) reg.placed({ [h()]: { x: e.clientX + scrollX + 1, y: e.clientY + scrollY + 1 } }); });
});
</script></body></html>`;

test("a pin the page places under the pointer does not take the viewer's click", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Placed pin", PLACED, { comments: { customAnchors: true } }, CONTRACT);
  const t = await postThread(d.base, artifact.id, "Check this", "#t");
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  const comment = page.getByRole("button", { name: "Comment", exact: true });
  // Comment mode once, so the page holds handles it may place.
  await comment.click();
  await expect(frame.locator("body")).toHaveAttribute("data-n", /[1-9]/);
  await comment.click();
  await expect(frame.locator("body")).toHaveAttribute("data-mode", "false");
  const box = (await frame.locator("#i").boundingBox())!;
  const x = box.x + 60, y = box.y + box.height / 2;
  await page.mouse.move(x, y + 40, { steps: 3 });
  await page.mouse.move(x, y, { steps: 6 });
  await page.mouse.down();
  await page.mouse.up();
  await page.keyboard.type("is it c");
  await expect(frame.locator("#i")).toHaveValue("is it c");
  await expect(page.locator(`[data-thread="${t.id}"]`)).not.toHaveClass(/selected/);
  await expect(comment).toHaveAttribute("aria-pressed", "false");
});
