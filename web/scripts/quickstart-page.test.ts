// The quickstart page's own script (web/quickstart/index.html), run under
// jsdom with a stubbed `window.claude`: a signed-in person on clax.dev has
// step 1 ticked and is told so. The page runs on its artifact's own site,
// which sends no referrer, so clax.dev and the page's address in Clax are
// known from the `shell` capability's `address()`.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { settled } from "../shell/src/test/settled";

const html = readFileSync(join(__dirname, "../quickstart/index.html"), "utf8");
const doc = new DOMParser().parseFromString(html, "text/html");
const script = [...doc.querySelectorAll("script")].find((s) => !s.src)!.textContent!;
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
  vi.stubGlobal("claude", {
    use: async (name: string) => {
      if (name === "user") return user;
      if (name === "shell") return shell;
      throw new Error(`no ${name}`);
    },
  });
  new Function(script)();
}

const at = (origin: string) => shellAt({ origin, url: `${origin}/a/abcd1234efgh` });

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
  it("sign_in_on_the_clax_serving_the_landing_page_in_the_window_around_its_chrome", async () => {
    loadBare();
    await settle();
    const links = signInLinks();
    expect(links.length).toBeGreaterThan(0);
    for (const a of links) {
      expect(a.getAttribute("href")).toBe(`${location.origin}/auth/github`);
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

  it("is_hosted_under_clax_dev_only", async () => {
    for (const [origin, hosted] of [["https://eu.clax.dev", true], ["https://clax.dev.evil.example", false], ["https://notclax.dev", false], ["http://localhost:7480", false], ["https://clax.example.com", false]] as const) {
      localStorage.clear();
      load(at(origin));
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

  it("names_the_page_by_its_title_without_an_address", async () => {
    history.replaceState(null, "", "#attach");
    load(null);
    await settle();
    // jsdom's host is no artifact's site, so the page has neither address nor ID.
    expect(prompt()).toBe('Watch the page "Start here: Clax in five minutes" (this page) for my comments.');
  });
});

describe("bringing your own agent", () => {
  /** The commands and prompts the open panel offers to copy. */
  const offered = () => [...document.querySelectorAll("#panel .cmd pre")].map((p) => p.textContent);
  const panel = () => document.getElementById("p-body")!.textContent ?? "";
  /** The open panel's button to the step after it. */
  const nextStep = () => document.querySelector("#panel .actions [data-go]") as HTMLButtonElement;
  const dimmed = (id: string) => document.querySelector(`[data-id="${id}"]`)!.classList.contains("dim");
  const save = (state: unknown) => localStorage.setItem("clax-quickstart", JSON.stringify(state));
  /** Opens step `id` for a reader whose saved progress is `state`. */
  function open(id: string, state: unknown = {}) {
    save(state);
    history.replaceState(null, "", `#${id}`);
    load(null);
  }

  it("offers_every_harness_its_plugins_documented_install", () => {
    load(null);
    const chips = [...document.querySelectorAll("#chart .chip-agent")].map((c) => c.getAttribute("data-pick"));
    expect(chips).toEqual(["claude", "codex", "grok", "antigravity", "pi", "all"]);
    const install = (agent: string) => { open(`install-${agent}`); return offered(); };
    expect(install("claude")).toEqual(["claude plugin marketplace add empathic/clax && claude plugin install clax@clax"]);
    expect(install("codex")).toEqual(["codex plugin marketplace add empathic/clax && codex plugin add clax@clax"]);
    expect(install("grok")).toEqual(["grok plugin install empathic/clax#plugins/clax-grok --trust"]);
    expect(install("antigravity")).toEqual(["agy plugin install https://github.com/empathic/clax/tree/main/plugins/clax-antigravity"]);
    expect(install("pi")).toEqual(["pi install npm:@empathic/clax-pi"]);
    expect(install("all")).toEqual(["curl -fsSL https://github.com/empathic/clax/releases/latest/download/install.sh | bash", "clax init"]);
    // No install step sends anyone to make a token.
    expect(panel()).not.toMatch(/token/i);
  });

  it("keeps_pages_on_clax_dev_by_one_sentence_to_the_agent", () => {
    // Every harness that runs the clax binary gets the same sentence, Antigravity included, and no command.
    for (const agent of ["claude", "codex", "grok", "antigravity", "all"]) {
      open("hosted", { agent });
      expect(offered(), agent).toEqual(["Keep my Clax pages on clax.dev"]);
    }
    expect(document.getElementById("p-title")!.textContent).toBe("On clax.dev");
    expect(panel()).toContain("Your browser asks you to approve.");
    expect(panel()).toContain("private until you share them");
    expect(panel()).not.toMatch(/connect|session/i);
    expect(nextStep().dataset.go).toBe("attach");
  });

  it("tells_pi_its_pages_stay_on_this_machine", () => {
    // Pi's extension works through this machine's Clax: no sentence moves its pages.
    open("hosted", { agent: "pi" });
    expect(offered()).toEqual([]);
    expect(panel()).toContain("Pi keeps its pages on this machine");
    expect(panel()).toContain("publish a page to clax.dev");
  });

  it("names_a_loopback_clax_as_a_clax_not_as_this_machine", () => {
    // jsdom's own address is loopback, as the local stand-in for clax.dev is.
    expect(location.hostname).toBe("localhost");
    loadBare();
    (document.querySelector('[data-id="hosted"]') as HTMLElement).click();
    expect(document.getElementById("p-title")!.textContent).toBe(`On this Clax (${location.host})`);
    expect(offered()).toEqual([`Keep my Clax pages on ${location.origin}`]);
    // Any Clax but clax.dev is connected in the reader's own Clax, and set by the reader.
    expect(panel()).toContain("Press Connect, then Approve. Then run the command your agent gives you.");
  });

  it("names_a_self_hosted_clax_serving_the_landing_page_by_its_host", () => {
    const before = location.href;
    jsdom.reconfigure({ url: "https://clax.example.com/start/index.html" });
    try {
      loadBare();
      (document.querySelector('[data-id="hosted"]') as HTMLElement).click();
      expect(document.getElementById("p-title")!.textContent).toBe("On clax.example.com");
      expect(offered()).toEqual(["Keep my Clax pages on clax.example.com"]);
      expect(panel()).toContain("Press Connect, then Approve. Then run the command your agent gives you.");
    } finally { jsdom.reconfigure({ url: before }); }
  });

  it("sends_a_local_clax_to_a_page_of_its_own_not_this_one", () => {
    open("local", { agent: "claude", where: "local" });
    expect(offered()).toEqual(["Make me a Clax page that explains this repository, and open it."]);
    expect(panel()).toContain("This page lives on clax.dev, so your agent cannot change it.");
    // Neither sign-in nor the hosted steps are on this route.
    for (const id of ["signin", "hosted", "attach"]) expect(dimmed(id), id).toBe(true);
    expect(dimmed("local")).toBe(false);
    expect(document.getElementById("progress-text")!.textContent).toBe("0 of 5 steps");
    nextStep().click();
    expect(document.getElementById("p-title")!.textContent).toBe("Comment on a page");
    expect(panel()).toContain("On the page your agent made");
  });

  it("chooses_where_the_pages_live_in_a_step_after_the_install", () => {
    open("install-claude", { agent: "claude" });
    // The install step holds its command alone: no choice, and its tip folded.
    expect(document.querySelector("#panel [data-where]")).toBeNull();
    expect((document.querySelector("#panel details") as HTMLDetailsElement).open).toBe(false);
    nextStep().click();
    expect(document.getElementById("p-title")!.textContent).toBe("Where should your pages live?");
    expect([...document.querySelectorAll("#panel [data-where] b")].map((b) => b.textContent)).toEqual(["On clax.dev", "On this machine"]);
    (document.querySelector('#panel [data-where="local"]') as HTMLButtonElement).click();
    expect(saved()).toMatchObject({ agent: "claude", where: "local" });
    expect(document.getElementById("p-title")!.textContent).toBe("On this machine");
    // With the choice made, the install step leads straight to it.
    open("install-claude", { agent: "claude", where: "local" });
    expect(nextStep().dataset.go).toBe("local");
    open("where", { agent: "claude" });
    (document.querySelector('#panel [data-where="hosted"]') as HTMLButtonElement).click();
    expect(saved()).toMatchObject({ where: "hosted" });
    expect(document.getElementById("p-title")!.textContent).toBe("On clax.dev");
    expect(dimmed("local")).toBe(true);
    expect(document.getElementById("progress-text")!.textContent).toBe("0 of 7 steps");
  });

  it("reads_progress_saved_by_the_released_page", () => {
    // An attached agent had reached clax.dev; an agent no longer offered is forgotten.
    open("attach", { have: "existing", agent: "other", done: { signin: true, link: true } });
    document.getElementById("p-close")!.click();
    (document.querySelector('[data-id="comment"] .fab') as HTMLButtonElement).click();
    expect(saved()).toMatchObject({ agent: null, where: null, done: { signin: true, install: true, hosted: true, attach: true, comment: true } });
    expect(document.getElementById("progress-text")!.textContent).toBe("5 of 7 steps");
    // A saved Pi route still opens, with the clax.dev step still to do.
    open("install", { have: "new", agent: "pi", done: { signin: true, install: true } });
    expect(document.querySelector('.chip-agent[data-pick="pi"]')!.classList.contains("on")).toBe(true);
    expect(document.getElementById("progress-text")!.textContent).toBe("2 of 7 steps");
  });

  it("reads_progress_saved_with_a_connect_step", () => {
    // A done connect step is the clax.dev step done.
    open("attach", { have: "new", agent: "antigravity", where: "hosted", done: { signin: true, install: true, connect: true } });
    expect(document.querySelector('.chip-agent[data-pick="antigravity"]')!.classList.contains("on")).toBe(true);
    expect(document.querySelector('[data-id="hosted"] .fab')!.classList.contains("on")).toBe(true);
    expect(document.getElementById("progress-text")!.textContent).toBe("3 of 7 steps");
    (document.querySelector('[data-id="attach"] .fab') as HTMLButtonElement).click();
    expect(saved().done).toEqual({ signin: true, install: true, hosted: true, attach: true });
    // A link to the connect step opens the step that took its place.
    open("connect", { agent: "codex", where: "hosted" });
    expect(document.getElementById("p-title")!.textContent).toBe("On clax.dev");
    // The route on this machine reads as it was saved.
    open("comment", { agent: "claude", where: "local", done: { install: true, local: true } });
    expect(document.getElementById("progress-text")!.textContent).toBe("2 of 5 steps");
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
