import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount } from "../test/svelte";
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
    expect(text).toContain("Clax on Pixel, from 203.0.113.9, asks to request a report queue on clax.example from Sam (u_sam). Check that it shows the code WXYZ-4821.");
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
    expect(text).toContain("Clax on Pixel, from 203.0.113.9, asks to publish to clax.example as Sam (u_sam).");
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
  const signedOut = { origin: "https://clax.example", setup_open: false, signed_in: false, person: null, github: true, legal: { terms_url: "/terms", privacy_url: "/privacy", version: "1", agreed: null } };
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

describe("device account specificity and switching", () => {
  it("names GitHub login and host on /device and lets Switch account keep the code", async () => {
    history.replaceState(null, "", "/device?code=WXYZ-4821");
    let signedOut = false;
    const calls: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      const key = `${init?.method ?? "GET"} ${url}`;
      calls.push(key);
      if (key === "GET /api/hosted/me") {
        return new Response(JSON.stringify(signedOut
          ? { origin: "https://clax.example", setup_open: false, signed_in: false, person: null, github: true }
          : { origin: "https://clax.example", setup_open: false, signed_in: true, github: true, person: { public_id: "u_bryan", display_name: "Bryan", github_login: "bryank", owner: true, guest: false } }));
      }
      if (key === "GET /api/hosted/device/WXYZ-4821") return new Response(JSON.stringify(waiting(null)));
      if (key === "POST /api/hosted/signout") { signedOut = true; return new Response("{}"); }
      return new Response("{}", { status: 404 });
    }));
    const m = mount(SignIn, {});
    await settle();
    expect(m.root.textContent).toContain("asks to publish to clax.example as Bryan (@bryank) (the owner).");
    m.root.querySelector<HTMLButtonElement>("[data-testid=device-switch-account]")!.click();
    await settle();
    expect(calls).toContain("POST /api/hosted/signout");
    const gh = m.root.querySelector<HTMLAnchorElement>("[data-testid=github-signin]");
    expect(gh?.getAttribute("href")).toBe("/auth/github?next=%2Fdevice%3Fcode%3DWXYZ-4821");
  });
});

describe("guest sign-in upgrade and waitlist", () => {
  it("does not redirect a guest on /signin?next= and offers GitHub sign-in with next", async () => {
    history.replaceState(null, "", "/signin?next=%2Fa%2Fabc");
    stubFetch({
      "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: true, github: true, person: { public_id: "u_g", display_name: "Mia", owner: false, guest: true } },
    });
    const m = mount(SignIn, {});
    await settle();
    expect(m.root.textContent).toContain("You are a guest named Mia.");
    const gh = m.root.querySelector<HTMLAnchorElement>("[data-testid=github-signin]");
    expect(gh?.getAttribute("href")).toBe("/auth/github?next=%2Fa%2Fabc");
  });

  it("shows the waitlist form on signed-out /signin only when GitHub login is configured", async () => {
    history.replaceState(null, "", "/signin");
    const posted: unknown[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url === "/api/hosted/me") return new Response(JSON.stringify({ origin: "https://clax.example", setup_open: false, signed_in: false, person: null, github: true }));
      if (url === "/api/hosted/public") return new Response(JSON.stringify({ artifacts: [] }));
      if (url === "/api/hosted/waitlist" && init?.method === "POST") {
        posted.push(JSON.parse(String(init.body)));
        return new Response(JSON.stringify({ ok: true }));
      }
      return new Response("{}", { status: 404 });
    }));
    const m = mount(SignIn, {});
    await settle();
    const wl = m.root.querySelector<HTMLDetailsElement>("[data-testid=waitlist]")!;
    expect(wl).not.toBeNull();
    const input = wl.querySelector<HTMLInputElement>("input[name=waitlist_email]")!;
    input.value = "reader@example.com";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
    wl.querySelector<HTMLFormElement>("form")!.requestSubmit();
    await settle();
    expect(posted).toEqual([{ email: "reader@example.com" }]);
    expect(m.root.querySelector("[data-testid=waitlist-done]")?.textContent).toContain("You are on the list");
    m.unmount();

    stubFetch({
      "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: false, person: null, github: false },
      "GET /api/hosted/public": { artifacts: [] },
    });
    const noGh = mount(SignIn, {});
    await settle();
    expect(noGh.root.querySelector("[data-testid=waitlist]")).toBeNull();
    noGh.unmount();
  });
});
