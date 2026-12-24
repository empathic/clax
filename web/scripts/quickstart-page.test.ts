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

  it("follow_the_connections_the_landing_pages_clax_offers", async () => {
    const GH = { id: "github", protocol: "github", label: "GitHub", needs_handle: false };
    const BSKY = { id: "bluesky", protocol: "atproto", label: "Bluesky", needs_handle: true };
    const box = () => document.querySelector('[data-id="signin"]') as HTMLElement;
    const landing = async (me: unknown) => {
      localStorage.clear();
      vi.stubGlobal("fetch", async () => ({ ok: true, json: async () => me }));
      loadBare();
      box().click();
      await settle();
    };
    for (const [what, me] of [["GitHub alone", { github: true, connections: [GH], legal: null }], ["an older server's github: true", { github: true, legal: null }]] as const) {
      await landing(me);
      const links = signInLinks();
      expect(links.map((a) => [a.textContent, a.getAttribute("href")]), what).toEqual(Array(2).fill(["Sign in with GitHub", `${location.origin}/auth/github?next=/start/`]));
      expect(links.every((a) => a.querySelector("svg")), what).toBe(true);
      expect(box().querySelector(".s")!.textContent, what).toBe("With your GitHub account");
      expect(document.getElementById("p-body")!.textContent, what).toContain("You go to GitHub to sign in, then land on your own copy of this page.");
    }
    for (const [what, me] of [["Bluesky alone", { github: false, connections: [BSKY], legal: null }], ["GitHub and Bluesky", { github: true, connections: [GH, BSKY], legal: null }], ["no connection", { github: false, connections: [], legal: null }]] as const) {
      await landing(me);
      const links = signInLinks();
      expect(links.map((a) => [a.textContent, a.getAttribute("href"), a.getAttribute("target")]), what).toEqual(Array(2).fill(["Sign in", `${location.origin}/signin?next=/start/`, "_top"]));
      expect(box().textContent, what).not.toMatch(/GitHub|Bluesky/);
      expect(document.getElementById("p-body")!.textContent, what).not.toMatch(/GitHub|Bluesky/);
      expect(document.getElementById("p-body")!.textContent, what).toContain("You choose how to sign in, then land on your own copy of this page.");
    }
    history.replaceState(null, "", "/");
  });

  it("open_clax_devs_sign_in_page_in_a_new_tab_from_an_artifact_and_name_no_provider", async () => {
    load(at("https://clax.dev"));
    await settle();
    const links = signInLinks();
    expect(links.length).toBeGreaterThan(0);
    for (const a of links) {
      expect(a.getAttribute("href")).toBe("https://clax.dev/signin");
      expect(a.getAttribute("target")).toBe("_blank");
      expect(a.textContent).toBe("Sign in");
    }
    const box = document.querySelector<HTMLElement>('[data-id="signin"]')!;
    expect(box.querySelector(".s")!.textContent).toBe("With your account");
    box.click();
    for (const text of [box.textContent, document.getElementById("p-body")!.textContent]) expect(text).not.toMatch(/GitHub|Bluesky/);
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

  it("on_another_hosted_clax_says_to_connect_it_and_names_it", async () => {
    // The local stand-in for clax.dev is on a loopback address, as a Clax on this machine is: the shell says which it is.
    const standIn = (hosted: boolean) => shellAt({ origin: "http://localhost:8788", url: "http://localhost:8788/a/abcd1234efgh", hosted });
    history.replaceState(null, "", "#attach");
    load(standIn(true), userOf(true));
    await settle();
    expect(document.getElementById("p-body")!.textContent).toContain("The first time, your browser asks if your agent can work on this Clax (localhost:8788). Press Continue, then Approve.");
    expect(document.querySelector('[data-id="signin"] .t')!.textContent).toBe("Sign in to this Clax (localhost:8788)");
    expect(document.querySelector('[data-id="signin"] .fab')!.getAttribute("aria-label")).toBe("Mark “Sign in to this Clax (localhost:8788)” done");
    expect(document.querySelector<HTMLAnchorElement>('[data-id="signin"] a.gh')!.href).toBe("http://localhost:8788/signin");
    // Without the shell saying so, the page speaks of clax.dev.
    load(standIn(false), userOf(true));
    await settle();
    expect(document.getElementById("p-body")!.textContent).toContain("asks if your agent can work on clax.dev. Press Continue, then Approve.");
    expect(document.querySelector('[data-id="signin"] .t')!.textContent).toBe("Sign in to clax.dev");
  });

  it("a_copy_on_a_clax_on_this_machine_asks_for_no_connection", async () => {
    const before = location.href;
    jsdom.reconfigure({ url: "http://abcd1234efgh.localhost:7480/#attach" });
    try {
      load(shellAt({ origin: "http://localhost:7480", url: "http://localhost:7480/a/abcd1234efgh", hosted: false }), userOf(true));
      await settle();
      expect(prompt()).toBe("Watch http://localhost:7480/a/abcd1234efgh for my comments.");
      expect(document.getElementById("p-body")!.textContent).not.toContain("The first time");
    } finally { jsdom.reconfigure({ url: before }); }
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
    expect(install("antigravity")).toEqual(["agy plugin install https://github.com/empathic/clax/tree/main/plugins/clax-antigravity"]);
    expect(install("pi")).toEqual(["pi install npm:@empathic/clax-pi"]);
    expect(install("all")).toEqual(["curl -fsSL https://github.com/empathic/clax/releases/latest/download/install.sh | bash", "clax init"]);
    // Three harnesses install from inside a session first, with the terminal command on the switch's other side.
    const ways = () => [...document.querySelectorAll("#panel .ways button")] as HTMLButtonElement[];
    const terminal = () => { ways()[1].click(); return offered(); };
    expect(install("claude")).toEqual(["/plugin marketplace add empathic/clax", "/plugin install clax@clax"]);
    expect(ways().map((b) => [b.textContent, b.getAttribute("aria-pressed")])).toEqual([["In Claude Code", "true"], ["Terminal", "false"]]);
    expect(terminal()).toEqual(["claude plugin marketplace add empathic/clax && claude plugin install clax@clax"]);
    expect(ways()[1].getAttribute("aria-pressed")).toBe("true");
    expect(install("codex")).toEqual(["/plugins"]);
    expect(panel()).toContain("Choose Add Marketplace and enter empathic/clax.");
    expect(ways()[0].textContent).toBe("In Codex CLI");
    expect(terminal()).toEqual(["codex plugin marketplace add empathic/clax && codex plugin add clax@clax"]);
    expect(install("grok")).toEqual(["/plugins install empathic/clax#plugins/clax-grok"]);
    expect(ways()[0].textContent).toBe("In Grok");
    expect(terminal()).toEqual(["grok plugin install empathic/clax#plugins/clax-grok --trust"]);
    for (const agent of ["antigravity", "pi", "all"]) {
      open(`install-${agent}`);
      expect(document.querySelector("#panel .ways")).toBeNull();
    }
    // No install step sends anyone to make a token.
    expect(panel()).not.toMatch(/token/i);
  });

  it("attaches_the_agent_after_its_install_with_the_sign_in_said", () => {
    open("install-claude", { agent: "claude" });
    // The install step holds its command alone, its tip folded.
    expect((document.querySelector("#panel details") as HTMLDetailsElement).open).toBe(false);
    nextStep().click();
    expect(document.getElementById("p-title")!.textContent).toBe("Attach your agent");
    expect(offered()).toEqual(['Watch the page "Start here: Clax in five minutes" (this page) for my comments.']);
    expect(panel()).toContain("The first time, your browser asks if your agent can work on clax.dev. Press Continue, then Approve. Approving brings you back to this page.");
    expect(panel()).toContain("it publishes a new version of this page and replies");
    expect(panel()).not.toMatch(/code/i);
    // Moving on with a harness chosen checks its install.
    expect(document.getElementById("progress-text")!.textContent).toBe("1 of 6 steps");
    // Pi's agent is attached as every other harness's is.
    const attach = (agent: string) => { open("attach", { have: "new", agent, done: { signin: true, install: true } }); return panel(); };
    expect(attach("pi")).toBe(attach("claude"));
    expect(attach("pi")).toContain("it publishes a new version of this page and replies");
    // No step asks where the pages live.
    for (const id of ["where", "hosted", "local"]) expect(document.querySelector(`[data-id="${id}"]`), id).toBeNull();
  });

  /** Whether the install box's ✓ shows checked. */
  const installChecked = () => document.querySelector('[data-id="install"] .fab')!.getAttribute("aria-pressed") === "true";
  const box = (id: string) => document.querySelector(`[data-id="${id}"]`) as HTMLElement;
  const CHOSE_CLAUDE = { have: "new", agent: "claude", done: { signin: true } };

  it("goes_back_to_every_harness_by_its_button_or_the_box_unchecking_the_install", () => {
    const chosen = () => document.querySelectorAll(".chip-agent.on, #panel .brandchoice.on").length;
    const backs: [string, () => void][] = [
      ["button", () => (document.querySelector("#panel [data-back]") as HTMLButtonElement).click()],
      ["box", () => (box("install").querySelector(".t") as HTMLElement).click()],
      ["box by keyboard", () => { box("install").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); }],
    ];
    for (const [how, back] of backs) {
      open("install-claude", { have: "new", agent: "claude", done: { signin: true, install: true } });
      const button = document.querySelector("#panel button[data-back]")!;
      expect(button.textContent, how).toBe("← All agents");
      expect(chosen(), how).toBe(1);
      back();
      expect(document.getElementById("p-title")!.textContent, how).toBe("Bring your own agent");
      expect(document.querySelectorAll("#panel .brandchoice").length, how).toBe(6);
      expect(chosen(), how).toBe(0);
      expect(installChecked(), how).toBe(false);
      expect(saved(), how).toEqual({ have: "new", agent: null, done: { signin: true } });
    }
  });

  it("opens_the_chosen_harness_from_another_step_and_goes_back_only_from_its_own", () => {
    for (const how of ["click", "keyboard"]) {
      const press = () => how === "click" ? (box("install").querySelector(".t") as HTMLElement).click()
        : box("install").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      open("attach", { have: "new", agent: "claude", done: { signin: true, install: true } });
      press();
      expect(document.getElementById("p-title")!.textContent, how).toBe("Install for Claude Code");
      expect(saved(), how).toEqual({ have: "new", agent: "claude", done: { signin: true, install: true } });
      expect(installChecked(), how).toBe(true);
      // On its own step now: the same press goes back to every harness.
      press();
      expect(document.getElementById("p-title")!.textContent, how).toBe("Bring your own agent");
      expect(saved(), how).toEqual({ have: "new", agent: null, done: { signin: true } });
    }
    // With none chosen, it opens the list.
    open("attach", { have: "new", done: { signin: true } });
    (box("install").querySelector(".t") as HTMLElement).click();
    expect(document.getElementById("p-title")!.textContent).toBe("Bring your own agent");
  });

  it("keeps_a_pill_the_box_check_and_skip_to_their_own", () => {
    open("install", { have: "new", done: { signin: true } });
    (document.querySelector('.chip-agent[data-pick="codex"]') as HTMLButtonElement).click();
    expect(document.getElementById("p-title")!.textContent).toBe("Install for Codex");
    expect(saved().agent).toBe("codex");
    (box("install").querySelector(".fab") as HTMLButtonElement).click();
    expect(saved()).toEqual({ have: "new", agent: "codex", done: { signin: true, install: true } });
    (box("install").querySelector("[data-skip]") as HTMLButtonElement).click();
    expect(document.getElementById("p-title")!.textContent).toBe("Attach your agent");
    expect(saved().done.install).toBe(true);
  });

  it("checks_the_install_when_a_chosen_harness_moves_on_and_only_then", () => {
    const moves: [string, () => void][] = [
      ["next", () => nextStep().click()],
      ["a later box", () => box("send").click()],
      ["a later check", () => (box("attach").querySelector(".fab") as HTMLButtonElement).click()],
    ];
    for (const [how, move] of moves) {
      open("install-claude", CHOSE_CLAUDE);
      expect(installChecked(), how).toBe(false);
      move();
      expect(installChecked(), how).toBe(true);
      expect(saved().done.install, how).toBe(true);
    }
    // A deep link to a later step.
    open("comment", CHOSE_CLAUDE);
    expect(saved().done.install).toBe(true);
    // No harness chosen: nothing is checked for it.
    open("attach", { have: "new", done: { signin: true } });
    expect(installChecked()).toBe(false);
    // An earlier step leaves it as it is.
    open("install-claude", { ...CHOSE_CLAUDE, done: { signin: true, install: true } });
    box("signin").click();
    expect(installChecked()).toBe(true);
    // The ClaxBot route never checks it.
    open("comment", { have: "claxbot", agent: "claude", done: { signin: true } });
    expect(saved().done.install).toBeUndefined();
    expect(box("install").classList.contains("dim")).toBe(true);
  });

  it("tells_pi_nothing_the_other_harnesses_are_not_told", () => {
    open("install-pi", { agent: "pi" });
    expect(panel()).not.toContain("cannot publish");
    expect(panel()).toContain("Then start a new Pi session.");
  });

  it("points_people_running_clax_themselves_to_the_readme", () => {
    open("install-all", { agent: "all" });
    expect(document.querySelector('#panel a[href="https://github.com/empathic/clax#readme"]')).not.toBeNull();
  });

  it("says_a_page_made_here_is_made_with_new", () => {
    open("ask");
    expect(panel()).toContain("press New in your gallery");
    expect(panel()).toContain("your agent makes the page in the Clax on its machine");
  });

  it("names_a_loopback_clax_as_a_clax_not_as_this_machine", () => {
    // jsdom's own address is loopback, as the local stand-in for clax.dev is.
    expect(location.hostname).toBe("localhost");
    loadBare();
    (document.querySelector('[data-id="attach"]') as HTMLElement).click();
    expect(panel()).toContain(`asks if your agent can work on this Clax (${location.host}). Press Continue, then Approve.`);
  });

  it("names_a_self_hosted_clax_serving_the_landing_page_by_its_host", () => {
    const before = location.href;
    jsdom.reconfigure({ url: "https://clax.example.com/start/index.html" });
    try {
      loadBare();
      (document.querySelector('[data-id="attach"]') as HTMLElement).click();
      expect(panel()).toContain("asks if your agent can work on clax.example.com. Press Continue, then Approve.");
    } finally { jsdom.reconfigure({ url: before }); }
  });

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

  it("reads_progress_saved_by_the_released_page", () => {
    // An agent no longer offered is forgotten.
    open("attach", { have: "existing", agent: "other", done: { signin: true, link: true } });
    document.getElementById("p-close")!.click();
    (document.querySelector('[data-id="comment"] .fab') as HTMLButtonElement).click();
    expect(saved()).toEqual({ have: "existing", agent: null, done: { signin: true, install: true, attach: true, comment: true } });
    expect(document.getElementById("progress-text")!.textContent).toBe("4 of 6 steps");
    open("install", { have: "new", agent: "pi", done: { signin: true, install: true } });
    expect(document.querySelector('.chip-agent[data-pick="pi"]')!.classList.contains("on")).toBe(true);
    expect(document.getElementById("progress-text")!.textContent).toBe("2 of 6 steps");
  });

  it("reads_progress_saved_with_steps_for_where_the_pages_live", () => {
    // The connect, hosted and local steps and the saved choice are gone; the rest stands.
    open("attach", { have: "new", agent: "antigravity", where: "hosted", done: { signin: true, install: true, connect: true, hosted: true } });
    expect(document.querySelector('.chip-agent[data-pick="antigravity"]')!.classList.contains("on")).toBe(true);
    expect(document.getElementById("progress-text")!.textContent).toBe("2 of 6 steps");
    (document.querySelector('[data-id="attach"] .fab') as HTMLButtonElement).click();
    expect(saved()).toEqual({ have: "new", agent: "antigravity", done: { signin: true, install: true, attach: true } });
    open("comment", { agent: "claude", where: "local", done: { install: true, local: true } });
    expect(document.getElementById("progress-text")!.textContent).toBe("1 of 6 steps");
    expect(dimmed("attach")).toBe(false);
    // Links to those steps open the steps that took their place.
    for (const [step, title] of [["connect", "Attach your agent"], ["hosted", "Attach your agent"], ["local", "Bring your own agent"], ["where", "Bring your own agent"]]) {
      open(step, { agent: "codex" });
      expect(document.getElementById("p-title")!.textContent, step).toBe(title);
    }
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
