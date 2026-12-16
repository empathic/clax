// The quickstart page's own script (web/quickstart/index.html), run under
// jsdom with a stubbed `window.clax`: a signed-in person on clax.dev has
// step 1 ticked and is told so. The page runs on its artifact's own site,
// which sends no referrer, so clax.dev and the page's address in Clax are
// known from the `shell` capability's `address()`.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { settled } from "../shell/src/test/settled";

const html = readFileSync(join(__dirname, "../quickstart/index.html"), "utf8");
const doc = new DOMParser().parseFromString(html, "text/html");
// The page's script: the inline one in its body (the head's marks the reel's early layout).
const script = [...doc.body.querySelectorAll("script")].find((s) => !s.src)!.textContent!;
const body = (() => {
  const b = doc.body.cloneNode(true) as HTMLElement;
  b.querySelectorAll("script").forEach((s) => s.remove());
  return b.innerHTML;
})();

/** A viewer the `user` capability names: a person (`guest: false`) or a guest. */
const userOf = (guest: boolean) => ({
  me: async () => ({ id: "u1", name: "ada" }),
  profiles: async () => ({ u1: { name: "Ada Lovelace", guest } }),
  id: async () => "u1",
});

/** A capability's namespace as `window.clax` carries it: `ns` with
 * `available` true, or (for null) one whose `available` is false. */
const capability = (ns: unknown) => ns ? { ...(ns as object), available: Promise.resolve(true) } : { available: Promise.resolve(false) };

/** A `shell` whose `address()` answers `address` (rejecting when it is an Error). */
const shellAt = (address: unknown) => ({
  can: async () => false,
  highlight: async () => false,
  commentMode: async () => false,
  address: async () => { if (address instanceof Error) throw address; return address; },
});

// The window listeners each load of the page adds (its hashchange), taken
// off after the test: the window outlives the page's body, and a listener
// left on it would run an earlier load's code on a later test's events.
const listeners: [string, EventListenerOrEventListenerObject][] = [];
const listen = window.addEventListener.bind(window);

/** Runs the page for a viewer `user` names, with `shell` (null: not served) and `referrer`. */
function load(shell: unknown, user = userOf(false), referrer = "") {
  document.body.innerHTML = body;
  vi.stubGlobal("addEventListener", (type: string, fn: EventListenerOrEventListenerObject, opts?: boolean | AddEventListenerOptions) => {
    listeners.push([type, fn]);
    listen(type, fn, opts);
  });
  // The site's no-referrer policy: a page that read the referrer would find nothing, or a spoof.
  Object.defineProperty(document, "referrer", { value: referrer, configurable: true });
  vi.stubGlobal("clax", { user: capability(user), shell: capability(shell), db: capability(null) });
  new Function(script)();
}

const at = (origin: string) => shellAt({ origin, url: `${origin}/a/abcd1234efgh`, hosted: origin === "https://clax.dev" });

const toast = () => document.getElementById("toast")!;
const saved = () => JSON.parse(localStorage.getItem("clax-quickstart") ?? "null");
/** Lets the page's capability calls settle. */
const settle = settled;

// The page draws its edges on an animation frame. jsdom runs frames from an
// interval while one is pending, which a test that ends first would leave
// running; here a frame is a timeout, and the test's end clears those left.
const frames: ReturnType<typeof setTimeout>[] = [];

beforeEach(() => {
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    // oxlint-disable-next-line clax-timing/timer-delay -- requestAnimationFrame's stand-in under jsdom: a frame is a later task, as in a browser, and no check waits on its length
    const id = setTimeout(() => cb(performance.now()), 16);
    frames.push(id);
    return id;
  });
  localStorage.clear();
  sessionStorage.clear();
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  vi.stubGlobal("ResizeObserver", class { observe() {} });
  Element.prototype.scrollIntoView = () => {};
});
afterEach(() => {
  vi.unstubAllGlobals();
  for (const [type, fn] of listeners.splice(0)) window.removeEventListener(type, fn);
  for (const id of frames.splice(0)) clearTimeout(id);
  document.body.replaceChildren();
  history.replaceState(null, "", location.pathname);
});

/** Runs the page as a hosted Clax's landing page: at `/start/index.html`, in the landing chrome rather than as an artifact. */
function loadBare() {
  history.replaceState(null, "", "/start/index.html");
  document.body.innerHTML = body;
  vi.stubGlobal("addEventListener", (type: string, fn: EventListenerOrEventListenerObject, opts?: boolean | AddEventListenerOptions) => {
    listeners.push([type, fn]);
    listen(type, fn, opts);
  });
  new Function(script)();
}

/** The jsdom instance vitest runs the page in, to give the page another address. */
declare const jsdom: { reconfigure(settings: { url: string }): void };

const signInLinks = () => [...document.querySelectorAll<HTMLAnchorElement>("a.gh")];

describe("the quickstart's sign-in links", () => {
  it("sign_in_on_the_clax_serving_the_landing_page_in_the_window_around_its_chrome_and_come_back_to_the_persons_own_copy", async () => {
    loadBare();
    await settle();
    const links = signInLinks();
    expect(links.length).toBeGreaterThan(0);
    for (const a of links) {
      expect(a.getAttribute("href")).toBe(`${location.origin}/auth/github?next=/start/`);
      expect(a.getAttribute("target")).toBe("_top");
    }
    history.replaceState(null, "", "/");
  });

  it("open_clax_dev_in_a_new_tab_from_an_artifact", async () => {
    load(at("https://clax.dev"));
    await settle();
    const links = signInLinks();
    expect(links.length).toBeGreaterThan(0);
    for (const a of links) {
      expect(a.getAttribute("href")).toBe("https://clax.dev/auth/github");
      expect(a.getAttribute("target")).toBe("_blank");
    }
  });
});

describe("the quickstart notices a sign-in", () => {
  it("ticks_sign_in_and_says_so_for_a_person_on_clax_dev", async () => {
    load(at("https://clax.dev"));
    await settle();
    expect(toast().hidden).toBe(false);
    expect(toast().textContent).toBe("Signed in as Ada Lovelace — on to step 2");
    expect(saved().done.signin).toBe(true);
    expect(document.querySelector('[data-id="signin"] .fab')!.classList.contains("on")).toBe(true);
  });

  it("notices_a_sign_in_only_where_the_shell_says_the_clax_is_hosted", async () => {
    for (const [origin, hosted] of [["https://eu.clax.dev", true], ["http://localhost:8788", true], ["http://localhost:7480", false], ["https://clax.dev", false]] as const) {
      localStorage.clear();
      load(shellAt({ origin, url: `${origin}/a/abcd1234efgh`, hosted }));
      await settle();
      expect(saved()?.done?.signin === true, origin).toBe(hosted);
      document.body.replaceChildren();
    }
  });

  it("does_not_trust_the_referrer", async () => {
    // No shell answer: a referrer that names clax.dev decides nothing.
    load(null, userOf(false), "https://clax.dev/a/abcd1234efgh");
    await settle();
    expect(toast().hidden).toBe(true);
    expect(saved()?.done?.signin).toBeUndefined();
  });

  it("leaves_sign_in_alone_on_a_local_clax", async () => {
    load(at("http://localhost:7480"));
    await settle();
    expect(toast().hidden).toBe(true);
    expect(saved()?.done?.signin).toBeUndefined();
  });

  it("leaves_sign_in_alone_for_a_guest", async () => {
    load(at("https://clax.dev"), userOf(true));
    await settle();
    expect(toast().hidden).toBe(true);
    expect(saved()?.done?.signin).toBeUndefined();
  });

  it("leaves_sign_in_alone_when_the_shell_cannot_say", async () => {
    for (const shell of [shellAt(null), shellAt(new Error("capability_removed")), shellAt({ origin: 1 })]) {
      load(shell);
      await settle();
      expect(saved()?.done?.signin).toBeUndefined();
      document.body.replaceChildren();
    }
  });
});

describe("the attach step names the page's address", () => {
  const prompt = () => [...document.querySelectorAll(".cmd pre")].map((p) => p.textContent).find((t) => t?.startsWith("Watch ")) ?? null;

  it("gives_the_address_the_shell_says", async () => {
    history.replaceState(null, "", "#attach");
    // A guest: a person's sign-in would move the open step on to the next.
    load(at("https://clax.dev"), userOf(true));
    await settle();
    expect(prompt()).toBe("Watch https://clax.dev/a/abcd1234efgh for my comments.");
  });

  it("on_another_hosted_clax_names_it", async () => {
    // The local stand-in for clax.dev is on a loopback address, as a Clax on this machine is: the shell says which it is.
    const standIn = (hosted: boolean) => shellAt({ origin: "http://localhost:8788", url: "http://localhost:8788/a/abcd1234efgh", hosted });
    history.replaceState(null, "", "#attach");
    load(standIn(true), userOf(true));
    await settle();
    expect(document.querySelector('[data-id="signin"] .t')!.textContent).toBe("Sign in to this Clax (localhost:8788)");
    expect(document.querySelector('[data-id="signin"] .fab')!.getAttribute("aria-label")).toBe("Mark “Sign in to this Clax (localhost:8788)” done");
    expect(document.querySelector<HTMLAnchorElement>('[data-id="signin"] a.gh')!.href).toBe("http://localhost:8788/auth/github");
    // Without the shell saying so, the page speaks of clax.dev.
    load(standIn(false), userOf(true));
    await settle();
    expect(document.querySelector('[data-id="signin"] .t')!.textContent).toBe("Sign in to clax.dev");
  });

  it("names_the_page_by_its_title_without_an_address", async () => {
    history.replaceState(null, "", "#attach");
    load(null);
    await settle();
    // jsdom's host is no artifact's site, so the page has neither address nor ID.
    expect(prompt()).toBe('Watch the page "Start here: Clax in five minutes" (this page) for my comments.');
  });
});

describe("bringing your own agent", () => {
  const panel = () => document.getElementById("p-body")!.textContent ?? "";

  it("the_landing_page_names_the_documents_signing_in_agrees_to", async () => {
    const before = location.href;
    jsdom.reconfigure({ url: "http://localhost:8788/start/index.html" });
    try {
      const asked: string[] = [];
      const me = (legal: unknown) => vi.stubGlobal("fetch", async (url: string) => { asked.push(url); return { ok: true, json: async () => ({ legal }) }; });
      me(null);
      loadBare();
      (document.querySelector('[data-id="signin"]') as HTMLElement).click();
      await settle();
      expect(asked).toEqual(["/api/hosted/me"]);
      expect(document.querySelector('[data-id="signin"] .t')!.textContent).toBe("Sign in to this Clax (localhost:8788)");
      expect(panel()).not.toContain("you agree to");
      me({ terms_url: "/terms", privacy_url: "/privacy", version: "1" });
      loadBare();
      (document.querySelector('[data-id="signin"]') as HTMLElement).click();
      await settle();
      expect(panel()).toContain("By signing in, you agree to the Terms of Service and the Privacy Policy.");
      expect([...document.querySelectorAll<HTMLAnchorElement>("#panel .legal a")].map((a) => a.getAttribute("href"))).toEqual(["/terms", "/privacy"]);
    } finally { jsdom.reconfigure({ url: before }); }
  });
});

describe("the reel", () => {
  const fig = () => document.getElementById("reel")!;
  const watch = () => document.getElementById("reel-show")!;
  const loaded = () => fig().querySelector("video")!.dispatchEvent(new Event("loadedmetadata"));

  it("shows_only_once_the_video_loads", () => {
    load(null);
    expect(fig().hidden).toBe(true);
    expect(watch().hidden).toBe(true);
    loaded();
    expect(fig().hidden).toBe(false);
    expect(watch().hidden).toBe(true);
  });

  it("stays_hidden_once_hidden_and_comes_back_on_request", () => {
    load(null);
    loaded();
    (document.getElementById("reel-hide") as HTMLButtonElement).click();
    expect(fig().hidden).toBe(true);
    expect(watch().hidden).toBe(false);
    // A later visit keeps it hidden, offering it back.
    load(null);
    loaded();
    expect(fig().hidden).toBe(true);
    expect(watch().hidden).toBe(false);
    watch().click();
    expect(fig().hidden).toBe(false);
    expect(localStorage.getItem("clax-quickstart-reel-hidden")).toBeNull();
  });

  it("works_without_storage", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("blocked"); });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("blocked"); });
    try {
      load(null);
      loaded();
      expect(fig().hidden).toBe(false);
      (document.getElementById("reel-hide") as HTMLButtonElement).click();
      expect(fig().hidden).toBe(true);
    } finally { vi.restoreAllMocks(); }
  });
});

describe("the quickstart's progress kept for a person", () => {
  it("draws_the_progress_it_reads_as_its_first_state_with_no_transition", async () => {
    const db = {
      doc: () => ({ get: async () => ({ exists: true, data: () => ({ done: { signin: true } }) }), set: async () => {} }),
      collection: () => ({ onSnapshot: () => () => {} }),
    };
    document.body.innerHTML = body;
    vi.stubGlobal("addEventListener", (type: string, fn: EventListenerOrEventListenerObject, opts?: boolean | AddEventListenerOptions) => {
      listeners.push([type, fn]);
      listen(type, fn, opts);
    });
    vi.stubGlobal("clax", { user: capability(userOf(false)), db: capability(db), shell: capability(at("http://localhost:7480")) });
    // Whether the root held still each time the sign-in step's button turned on.
    const still: boolean[] = [];
    new MutationObserver(() => {
      if (document.querySelector('[data-id="signin"] .fab')?.classList.contains("on")) still.push(document.documentElement.classList.contains("qs-still"));
    }).observe(document.body, { subtree: true, attributes: true, attributeFilter: ["class"] });
    new Function(script)();
    await settle();
    expect(still[0]).toBe(true);
    // The next frame lets later changes animate.
    await vi.waitFor(() => expect(document.documentElement.classList.contains("qs-still")).toBe(false));
  });
});
