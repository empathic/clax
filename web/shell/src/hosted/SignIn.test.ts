import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flush, mount } from "../test/svelte";
import { settle, stubFetch } from "../people/fixtures";
import { nav } from "../nav";
import SignIn from "./SignIn.svelte";
import type { SignInBoot } from "./signin-boot";
import { SIGNIN_SKELETON_HTML } from "../view/gallery-frame";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.replaceChildren(); history.replaceState(null, "", "/"); });

const me = { origin: "https://clax.example", setup_open: false, signed_in: true, person: { public_id: "u_sam", display_name: "Sam", owner: false, guest: false } };
const waiting = (kind: string | null) => ({ client_name: "Clax on Pixel", peer_ip: "203.0.113.9", client_kind: kind, created_at: "2026-10-22T10:00:00Z", expires_at: "2026-10-22T10:10:00Z", same_address: true });

async function approvalPage(kind: string | null, owner = false, return_to: string | null = null, scope: string[] | null = null) {
  history.replaceState(null, "", "/device?code=WXYZ-4821");
  stubFetch({
    "GET /api/hosted/me": { ...me, person: { ...me.person, owner } },
    "GET /api/hosted/device/WXYZ-4821": { ...waiting(kind), return_to, scope },
    "POST /api/hosted/device/WXYZ-4821/approve": { token: { id: "t1" } },
    "POST /api/hosted/device/WXYZ-4821/deny": {},
  });
  const m = mount(SignIn, {});
  await settle();
  return m;
}

describe("the device approval page", () => {
  it("tells the person the Clax app may manage the sharing of their apps", async () => {
    const text = (await approvalPage("clax-app")).root.textContent ?? "";
    expect(text).toContain("Clax on Pixel");
    expect(text).toContain("the Clax app");
    expect(text).toContain("It gets an agent token of yours: what it publishes is yours, within your rights, and an app it publishes stays private until you share it.");
    expect(text).not.toContain("public as yours");
    expect(text).toContain("it may also change who can see or edit the pages you made, and whether anyone may comment on them.");
    expect(text).not.toContain("any page on this site");
  });

  it("tells the owner the Clax app may change who can see or edit any page on this site", async () => {
    const text = (await approvalPage("clax-app", true)).root.textContent ?? "";
    expect(text).toContain("change who can see or edit the pages you made and, as the owner, any page on this site");
  });

  it("says plainly what another machine's Clax may do, and shares nothing", async () => {
    const m = await approvalPage(null);
    const text = m.root.textContent ?? "";
    expect(text).toContain("Clax on Pixel wants to work on your pages here as you, Sam. Check that the code you were given is WXYZ-4821.");
    expect(m.root.querySelector('[data-testid="device-own"]')!.textContent).toBe("It can then publish pages and reply to comments for you. What it publishes stays private until you share it. You can disconnect it in Settings, under Agents & machines.");
    expect(text).not.toContain("203.0.113.9");
    expect(text).not.toContain("the Clax app");
    expect(text).not.toContain("change who can see or edit");
  });
});

describe("a device asking only to request a report queue", () => {
  const press = async (m: Awaited<ReturnType<typeof approvalPage>>, label: string) => {
    [...m.root.querySelectorAll("button")].find(b => b.textContent === label)!.click();
    await settle();
  };

  it("says it asks to request a report queue, never that it signs in or publishes as the person", async () => {
    const m = await approvalPage(null, false, null, ["queue.request"]);
    const text = m.root.textContent ?? "";
    expect(text).toContain("Clax on Pixel, from 203.0.113.9, asks to request a report queue from you, Sam. Check that it shows the code WXYZ-4821.");
    expect(m.root.querySelector('[data-testid="device-queue"]')!.textContent).toBe("It gets a token that can only ask you for a report queue: you approve or deny the queue itself in your inbox. The token ends once that request is decided, or after an hour, and shows on People, where you can revoke it.");
    expect(text).not.toContain("publish");
    expect(text).not.toContain("agent token");
    await press(m, "Approve");
    const after = m.root.textContent ?? "";
    expect(after).toContain("Clax on Pixel may now ask you for a report queue. Its request will wait in your inbox.");
    expect(after).not.toContain("is signed in as you");
  });

  it("keeps the whole sign-in's text without a scope", async () => {
    const m = await approvalPage(null);
    const text = m.root.textContent ?? "";
    expect(text).toContain("Clax on Pixel wants to work on your pages here as you, Sam.");
    expect(text).not.toContain("report queue");
    await press(m, "Approve");
    expect(m.root.textContent).toContain("Clax on Pixel is signed in as you.");
  });
});

describe("returning to the Clax that asked", () => {
  const to = "http://localhost:7480/a/x?publish=1";
  const press = async (m: Awaited<ReturnType<typeof approvalPage>>, label: string) => {
    [...m.root.querySelectorAll("button")].find(b => b.textContent === label)!.click();
    await settle();
  };

  it("approving_returns_to_the_loopback_page", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await approvalPage(null, false, to);
    expect(m.root.textContent).toContain("Approving or denying takes you back to localhost:7480.");
    // Sent here by the person's own Clax: plain words, no code to compare, no address.
    expect(m.root.textContent).toContain("Clax on Pixel wants to work on your pages here as you, Sam.");
    expect(m.root.querySelector('[data-testid="device-own"]')!.textContent).toContain("What it publishes stays private until you share it.");
    expect(m.root.textContent).not.toContain("WXYZ-4821");
    expect(m.root.textContent).not.toContain("203.0.113.9");
    await press(m, "Approve");
    expect(assign).toHaveBeenCalledWith("http://localhost:7480/a/x?publish=1&clax_signin=approved");
  });

  it("denying_returns_too", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await approvalPage(null, false, to);
    await press(m, "Deny");
    expect(assign).toHaveBeenCalledWith("http://localhost:7480/a/x?publish=1&clax_signin=denied");
  });

  it("keeps_close_this_tab_without_a_return_address", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await approvalPage(null, false, null);
    expect(m.root.textContent).toContain("Check that the code you were given is WXYZ-4821.");
    expect(m.root.textContent).not.toContain("takes you back to");
    await press(m, "Approve");
    expect(m.root.textContent).toContain("You can close this tab.");
    expect(assign).not.toHaveBeenCalled();
  });

  it("keeps_the_code_when_the_request_came_from_another_address", async () => {
    history.replaceState(null, "", "/device?code=WXYZ-4821");
    stubFetch({ "GET /api/hosted/me": me, "GET /api/hosted/device/WXYZ-4821": { ...waiting(null), same_address: false, return_to: to } });
    const m = mount(SignIn, {});
    await settle();
    expect(m.root.textContent).toContain("Check that the code you were given is WXYZ-4821.");
    expect(m.root.querySelector('[data-testid="other-address"]')).not.toBeNull();
  });

  it("ignores_a_return_address_that_is_not_loopback", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await approvalPage(null, false, "http://evil.example/");
    await press(m, "Approve");
    expect(assign).not.toHaveBeenCalled();
  });
});

describe("opening the page after Approve", () => {
  const LOOP = "http://localhost:7480/inbox?connect=r1";
  const PAGE = "/a/7q3k9mzx2b4t?thread=t1#c2";
  const at = async (search: string, device: Record<string, unknown> = {}) => {
    history.replaceState(null, "", `/device${search}`);
    stubFetch({
      "GET /api/hosted/me": me,
      "GET /api/hosted/device/WXYZ-4821": { ...waiting(null), return_to: LOOP, scope: null, ...device },
      "POST /api/hosted/device/WXYZ-4821/approve": { token: { id: "t1" } },
      "POST /api/hosted/device/WXYZ-4821/deny": {},
    });
    const m = mount(SignIn, {});
    await settle();
    return m;
  };
  const withNext = (next: string) => `?code=WXYZ-4821&next=${encodeURIComponent(next)}`;
  const press = async (m: Awaited<ReturnType<typeof at>>, label: string) => {
    [...m.root.querySelectorAll("button")].find(b => b.textContent === label)!.click();
    await settle();
  };
  let assign: ReturnType<typeof vi.spyOn>;
  beforeEach(() => {
    assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
  });

  it("approving_opens_the_page_on_this_origin", async () => {
    const m = await at(withNext(PAGE));
    expect(location.pathname + location.search).toBe("/device");
    expect(m.root.querySelector('[data-testid="device-return"]')!.textContent).toBe("Approving opens the page. Denying takes you back to localhost:7480.");
    await press(m, "Approve");
    expect(assign).toHaveBeenCalledWith(PAGE);
  });

  it("denying_still_returns_to_the_loopback_page", async () => {
    const m = await at(withNext(PAGE));
    await press(m, "Deny");
    expect(assign).toHaveBeenCalledWith(`${LOOP}&clax_signin=denied`);
  });

  it("ignores_a_next_that_is_not_a_path_on_this_origin", async () => {
    for (const next of ["https://evil.example/a/x", `${location.origin}/a/x`, "//evil.example/a/x", "javascript:alert(1)", "/\\evil.example/a", "\\evil.example", "a/x"]) {
      const m = await at(withNext(next));
      expect(m.root.querySelector('[data-testid="device-return"]')!.textContent, next).toBe("Approving or denying takes you back to localhost:7480.");
      await press(m, "Approve");
      expect(assign, next).toHaveBeenLastCalledWith(`${LOOP}&clax_signin=approved`);
      document.body.replaceChildren();
    }
  });

  it("ignores_next_without_a_way_back_to_the_machine", async () => {
    const m = await at(withNext(PAGE), { return_to: null });
    await press(m, "Approve");
    expect(m.root.textContent).toContain("You can close this tab.");
    expect(assign).not.toHaveBeenCalled();
  });

  it("ignores_next_when_the_request_came_from_another_address", async () => {
    const m = await at(withNext(PAGE), { same_address: false });
    expect(m.root.querySelector('[data-testid="other-address"]')).not.toBeNull();
    await press(m, "Approve");
    expect(assign).toHaveBeenLastCalledWith(`${LOOP}&clax_signin=approved`);
  });

  it("keeps_next_through_the_github_sign_in", async () => {
    history.replaceState(null, "", `/device${withNext(PAGE)}`);
    stubFetch({ "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: false, person: null, github: true } });
    const out = mount(SignIn, {});
    await settle();
    const href = out.root.querySelector<HTMLAnchorElement>("[data-testid=github-signin]")!.getAttribute("href")!;
    const back = new URLSearchParams(href.slice(href.indexOf("?"))).get("next")!;
    expect(back).toBe(`/device${withNext(PAGE)}`);
    document.body.replaceChildren();
    // GitHub's callback redirects to `back` as it is.
    const m = await at(back.slice("/device".length));
    await press(m, "Approve");
    expect(assign).toHaveBeenCalledWith(PAGE);
  });

  it("drops_a_next_too_long_to_carry_through_github_but_keeps_the_code", async () => {
    history.replaceState(null, "", `/device${withNext(`/${"a".repeat(2040)}`)}`);
    stubFetch({ "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: false, person: null, github: true } });
    const m = mount(SignIn, {});
    await settle();
    expect(m.root.querySelector("[data-testid=github-signin]")!.getAttribute("href")).toBe("/auth/github?next=%2Fdevice%3Fcode%3DWXYZ-4821");
  });
});

describe("the device page signed out", () => {
  const signedOut = async (github: boolean) => {
    history.replaceState(null, "", "/device?code=WXYZ-4821");
    stubFetch({ "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: false, person: null, github } });
    const m = mount(SignIn, {});
    await settle();
    return m;
  };

  it("offers_github_sign_in_that_returns_to_the_code", async () => {
    const m = await signedOut(true);
    const a = m.root.querySelector<HTMLAnchorElement>("[data-testid=github-signin]");
    expect(a?.getAttribute("href")).toBe("/auth/github?next=%2Fdevice%3Fcode%3DWXYZ-4821");
    expect(m.root.textContent).toContain("A Clax asks to work on your pages here as you. Sign in first");
  });

  it("asks_for_a_sign_in_link_without_github", async () => {
    const m = await signedOut(false);
    expect(m.root.querySelector("[data-testid=github-signin]")).toBeNull();
    expect(m.root.textContent).toContain("open a sign-in link from a device that is signed in");
  });
});

describe("the first render", () => {
  const signedOut = { origin: "https://clax.example", setup_open: false, signed_in: false, member: false, person: null, github: true, legal: { terms_url: "/terms", privacy_url: "/privacy", version: "1", agreed: null } };
  const block = (o: Partial<SignInBoot>): SignInBoot => ({ v: 1, kind: "signin", status: {}, hosted: null, public: null, invite: null, link: null, device: null, ...o });

  it("is the settled page from the daemon's block, asking nothing", () => {
    history.replaceState(null, "", "/signin");
    const calls = stubFetch({});
    const m = mount(SignIn, { boot: block({ status: { hosted: 200, public: 200 }, hosted: signedOut, public: { artifacts: [{ artifact_id: "a1", title: "Roadmap", url: "https://clax.example/a/a1" }] } }) });
    expect(m.root.querySelector("main.signin")!.hasAttribute("aria-busy")).toBe(false);
    expect(m.root.querySelector("[data-testid=github-signin]")).not.toBeNull();
    expect(m.root.querySelector("[data-testid=legal-notice]")).not.toBeNull();
    expect(m.root.querySelector(".pub li a")?.textContent).toBe("Roadmap");
    expect(m.root.querySelector(".silegal")?.textContent).toBe("Terms of Service · Privacy Policy · Source on GitHub");
    expect(calls).toEqual([]);
  });

  it("names an invite the block read, and says a code the block found spent", () => {
    history.replaceState(null, "", "/join/k9");
    stubFetch({});
    let m = mount(SignIn, { boot: block({ status: { hosted: 200, invite: 200 }, hosted: signedOut, invite: { name: "Mia", expires_at: "2026-11-14T00:00:00Z" } }) });
    expect([...m.root.querySelectorAll(".sicard button")].map(b => b.textContent)).toEqual(["Join as Mia"]);
    m.unmount();
    m = mount(SignIn, { boot: block({ status: { hosted: 200, invite: 404 }, hosted: signedOut }) });
    expect(m.root.textContent).toContain("This invite is not valid.");
  });

  it("shows the frame's skeleton until every answer is in, then the page once", async () => {
    history.replaceState(null, "", "/join/k9");
    let answer!: (r: Response) => void;
    vi.stubGlobal("fetch", vi.fn(async (url: string) => url === "/api/hosted/me" ? new Response(JSON.stringify(signedOut)) : new Promise<Response>(r => { answer = r; })));
    const m = mount(SignIn, {});
    await settle();
    expect(m.root.querySelector("main.signin")!.getAttribute("aria-busy")).toBe("true");
    expect(m.root.querySelector(".sicard")!.innerHTML).toContain(SIGNIN_SKELETON_HTML);
    expect(m.root.querySelector(".sicard > p, .silegal a")).toBeNull();
    answer(new Response(JSON.stringify({ name: "Mia", expires_at: "2026-11-14T00:00:00Z" })));
    await settle();
    expect(m.root.querySelector("main.signin")!.hasAttribute("aria-busy")).toBe(false);
    expect(m.root.querySelector(".sk")).toBeNull();
    expect(m.root.textContent).toContain("You have been invited as Mia.");
  });

  it("keeps a pressed control in place, busy, until its answer, and says so", async () => {
    history.replaceState(null, "", "/join/k9");
    let answer!: (r: Response) => void;
    vi.stubGlobal("fetch", vi.fn((url: string) => url.endsWith("/accept") ? new Promise<Response>(r => { answer = r; }) : Promise.resolve(new Response("{}"))));
    const m = mount(SignIn, { boot: block({ status: { hosted: 200, invite: 200 }, hosted: signedOut, invite: { name: "Mia", expires_at: "2026-11-14T00:00:00Z" } }) });
    const b = m.root.querySelector<HTMLButtonElement>("button.primary")!;
    b.click();
    await settle();
    expect(b.getAttribute("aria-busy")).toBe("true");
    expect(b.disabled).toBe(true);
    expect(b.textContent).toBe("Join as Mia");
    expect(m.root.querySelector(".vh[role=status]")?.textContent).toBe("Joining…");
    answer(new Response(JSON.stringify({ error: { code: "invite_spent", message: "That invite was used." } }), { status: 410 }));
    await settle();
    expect(b.getAttribute("aria-busy")).toBe("false");
    expect(b.disabled).toBe(false);
    expect(m.root.querySelector("[role=alert]")?.textContent).toBe("That invite was used.");
  });
});

describe("sign-in by the server's connections", () => {
  const GH = { id: "github", protocol: "github", label: "GitHub", needs_handle: false };
  const BSKY = { id: "bluesky", protocol: "atproto", label: "Bluesky", needs_handle: true };
  const signedOutAt = async (path: string, extra: Record<string, unknown>) => {
    history.replaceState(null, "", path);
    stubFetch({ "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: false, member: false, person: null, ...extra }, "GET /api/hosted/public": { artifacts: [] } });
    const m = mount(SignIn, {});
    await settle();
    return m;
  };
  const submitHint = (m: Awaited<ReturnType<typeof signedOutAt>>, typed: string) => {
    const form = m.root.querySelector<HTMLFormElement>("[data-testid=bluesky-signin-form]")!;
    const input = form.querySelector<HTMLInputElement>("input[type=text]")!;
    input.value = typed;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    flush();
    form.requestSubmit();
  };
  // What each submitted form the page let go sent: its method, its action and
  // its fields. Read past the page's own handlers, where jsdom submits nothing.
  const posted: [method: string, action: string | null, fields: Record<string, FormDataEntryValue>][] = [];
  const submitted = (e: Event) => {
    if (e.defaultPrevented) return;
    e.preventDefault();
    const f = e.target as HTMLFormElement;
    posted.push([f.method, f.getAttribute("action"), Object.fromEntries(new FormData(f))]);
  };
  beforeEach(() => { posted.length = 0; window.addEventListener("submit", submitted); });
  afterEach(() => window.removeEventListener("submit", submitted));

  it("offers_a_button_per_connection_in_the_servers_order", async () => {
    const m = await signedOutAt("/signin?next=%2Fa%2Fx", { github: true, connections: [GH, { id: "acme", protocol: "atproto", label: "Acme", needs_handle: false }] });
    const links = [...m.root.querySelectorAll<HTMLAnchorElement>("a.gh, a.conn")];
    expect(links.map(a => [a.textContent, a.getAttribute("href")])).toEqual([["Sign in with GitHub", "/auth/github?next=%2Fa%2Fx"], ["Sign in with Acme", "/auth/acme?next=%2Fa%2Fx"]]);
    expect(links[0].querySelector("svg"), "GitHub's glyph").not.toBeNull();
    expect(links[1].querySelector("svg")).toBeNull();
    expect(links[1].classList.contains("gh"), "not styled as GitHub's").toBe(false);
    expect(links[1].classList.contains("primary"), "a busy ring drawn for the card's background, not a filled button's").toBe(false);
    expect(m.root.textContent).toContain("Sign in with your GitHub or Acme account.");
  });

  it("falls_back_to_github_from_an_older_servers_flag", async () => {
    const m = await signedOutAt("/signin", { github: true });
    expect([...m.root.querySelectorAll<HTMLAnchorElement>("a.gh")].map(a => a.getAttribute("href"))).toEqual(["/auth/github"]);
    expect(m.root.textContent).toContain("Sign in with your GitHub account.");
  });

  it("offers_no_sign_in_when_the_list_is_empty", async () => {
    const m = await signedOutAt("/signin", { github: true, connections: [] });
    expect(m.root.querySelector(".gh, .conn")).toBeNull();
    expect(m.root.textContent).toContain("You are not signed in. Ask someone here for an invite");
  });

  it("bluesky_form_posts_the_handle_without_its_at_and_the_next", async () => {
    const m = await signedOutAt("/signin?next=%2Fa%2Fx%3Fy%3D1", { connections: [GH, BSKY] });
    const input = m.root.querySelector<HTMLInputElement>("[data-testid=bluesky-signin-form] input[type=text]")!;
    expect(input.placeholder).toBe("you.bsky.social");
    expect([input.autocomplete, input.getAttribute("autocapitalize"), input.getAttribute("spellcheck")]).toEqual(["username", "off", "false"]);
    expect(input.labels?.[0]?.textContent).toContain("Bluesky handle or DID");
    expect(document.getElementById(input.getAttribute("aria-describedby")!)!.textContent).toBe("Left empty, you choose your account at bsky.social.");
    expect(m.root.querySelector("[data-testid=bluesky-signin]")!.textContent).toBe("Continue with Bluesky");
    expect(document.activeElement, "the handle field is not focused first").not.toBe(input);
    submitHint(m, "  @Alice.bsky.social ");
    expect(posted).toEqual([["post", "/auth/bluesky", { hint: "Alice.bsky.social", next: "/a/x?y=1" }]]);
    m.unmount();
    submitHint(await signedOutAt("/signin?next=%2Fa%2Fx%3Fy%3D1", { connections: [GH, BSKY] }), "did:plc:a+b");
    expect(posted.at(-1)).toEqual(["post", "/auth/bluesky", { hint: "did:plc:a+b", next: "/a/x?y=1" }]);
  });

  /** The connections' controls that are busy, by test ID, and what the page says. */
  const pending = (m: Awaited<ReturnType<typeof signedOutAt>>) => {
    flush();
    return [[...m.root.querySelectorAll<HTMLElement>("[data-testid$=-signin][aria-busy=true]")].map(e => e.dataset.testid), m.root.querySelector("[role=status]")!.textContent];
  };
  /** The page shown again from the browser's history, as it was left. */
  const comeBack = () => { const e = new Event("pageshow"); Object.defineProperty(e, "persisted", { value: true }); window.dispatchEvent(e); };

  it("a_pressed_handle_form_is_busy_says_so_and_starts_one_sign_in", async () => {
    const m = await signedOutAt("/signin", { connections: [GH, BSKY] });
    expect(pending(m)).toEqual([[], ""]);
    submitHint(m, "alice.bsky.social");
    expect(pending(m)).toEqual([["bluesky-signin"], "Signing in with Bluesky…"]);
    expect(m.root.querySelector("[data-testid=bluesky-signin]")!.classList.contains("busy-able")).toBe(true);
    submitHint(m, "alice.bsky.social");
    expect(posted).toHaveLength(1);
    comeBack();
    expect(pending(m)).toEqual([[], ""]);
    submitHint(m, "alice.bsky.social");
    expect(posted).toHaveLength(2);
  });

  it("a_pressed_connection_link_alone_is_busy_until_the_page_comes_back_from_history", async () => {
    const m = await signedOutAt("/signin", { connections: [GH, { id: "acme", protocol: "atproto", label: "Acme", needs_handle: false }] });
    // Past the page's own handlers, so the press is as it would be, and jsdom follows no link.
    const prevented: boolean[] = [];
    const stay = (e: Event) => { prevented.push(e.defaultPrevented); e.preventDefault(); };
    window.addEventListener("click", stay);
    try {
      const press = (id: string, o: MouseEventInit = {}) => m.root.querySelector(`[data-testid=${id}-signin]`)!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0, ...o }));
      for (const key of ["metaKey", "ctrlKey", "shiftKey", "altKey"]) {
        press("github", { [key]: true });
        expect(pending(m), `${key}: it opens elsewhere, and this page stays`).toEqual([[], ""]);
      }
      press("github");
      expect(pending(m)).toEqual([["github-signin"], "Signing in with GitHub…"]);
      prevented.length = 0;
      press("github");
      expect(prevented, "a second press starts nothing").toEqual([true]);
      comeBack();
      expect(pending(m)).toEqual([[], ""]);
      press("acme");
      expect(pending(m)).toEqual([["acme-signin"], "Signing in with Acme…"]);
    } finally { window.removeEventListener("click", stay); }
  });

  it("another_atproto_connection_gets_no_bluesky_copy", async () => {
    const m = await signedOutAt("/signin", { connections: [{ id: "acme", protocol: "atproto", label: "Acme", needs_handle: true }] });
    const input = m.root.querySelector<HTMLInputElement>("[data-testid=acme-signin-form] input[type=text]")!;
    expect(input.placeholder).toBe("");
    expect(input.labels?.[0]?.textContent).toContain("Acme handle or DID");
    expect(m.root.textContent).not.toContain("bsky.social");
  });

  it("bluesky_form_omits_an_empty_hint", async () => {
    const m = await signedOutAt("/signin", { connections: [BSKY] });
    submitHint(m, "   ");
    expect(posted).toEqual([["post", "/auth/bluesky", {}]]);
    expect(m.root.textContent).toContain("Left empty, you choose your account at bsky.social.");
  });

  it("device_page_offers_each_connection_returning_to_the_code", async () => {
    const m = await signedOutAt("/device?code=WXYZ-4821", { connections: [GH, BSKY] });
    expect(m.root.querySelector("[data-testid=github-signin]")!.getAttribute("href")).toBe("/auth/github?next=%2Fdevice%3Fcode%3DWXYZ-4821");
    submitHint(m, "@alice.bsky.social");
    expect(posted).toEqual([["post", "/auth/bluesky", { hint: "alice.bsky.social", next: "/device?code=WXYZ-4821" }]]);
  });
});

describe("the join page", () => {
  it("joins only by the invite's own button, whatever connections the server lists", async () => {
    history.replaceState(null, "", "/join/AB%2012");
    stubFetch({
      "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: false, member: false, person: null, connections: [{ id: "github", protocol: "github", label: "GitHub", needs_handle: false }, { id: "bluesky", protocol: "atproto", label: "Bluesky", needs_handle: true }] },
      "GET /api/hosted/invites/AB%2012": { name: "Ada", expires_at: "2026-10-23T10:00:00Z" },
    });
    const m = mount(SignIn, {});
    await settle();
    expect([...m.root.querySelectorAll("button.primary")].map(b => b.textContent)).toEqual(["Join as Ada"]);
    expect(m.root.querySelector(".gh, form")).toBeNull();
  });
});
