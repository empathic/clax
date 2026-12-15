import { afterEach, describe, expect, it, vi } from "vitest";
import { mount } from "../test/svelte";
import { settle, stubFetch } from "../people/fixtures";
import { nav } from "../nav";
import SignIn from "./SignIn.svelte";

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

  it("says another machine's Clax gets an agent token and shares nothing", async () => {
    const text = (await approvalPage(null)).root.textContent ?? "";
    expect(text).toContain("It gets an agent token of yours: what it publishes is public as yours, within your rights.");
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
    expect(text).toContain("Clax on Pixel, from 203.0.113.9, asks to publish here as you, Sam.");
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
    expect(m.root.textContent).toContain("Approve, then go back to localhost:7480.");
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
    expect(m.root.textContent).not.toContain("go back to");
    await press(m, "Approve");
    expect(m.root.textContent).toContain("You can close this tab.");
    expect(assign).not.toHaveBeenCalled();
  });

  it("ignores_a_return_address_that_is_not_loopback", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await approvalPage(null, false, "http://evil.example/");
    await press(m, "Approve");
    expect(assign).not.toHaveBeenCalled();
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
    expect(m.root.textContent).toContain("Another Clax asks to publish here as you. Sign in first");
  });

  it("asks_for_a_sign_in_link_without_github", async () => {
    const m = await signedOut(false);
    expect(m.root.querySelector("[data-testid=github-signin]")).toBeNull();
    expect(m.root.textContent).toContain("open a sign-in link from a device that is signed in");
  });
});

describe("sign-in by the server's connections", () => {
  const GH = { id: "github", protocol: "github", label: "GitHub", needs_handle: false };
  const BSKY = { id: "bluesky", protocol: "atproto", label: "Bluesky", needs_handle: true };
  const signedOutAt = async (path: string, extra: Record<string, unknown>) => {
    history.replaceState(null, "", path);
    stubFetch({ "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: false, person: null, ...extra }, "GET /api/hosted/public": { artifacts: [] } });
    const m = mount(SignIn, {});
    await settle();
    return m;
  };
  const submitHint = (m: Awaited<ReturnType<typeof signedOutAt>>, typed: string) => {
    const form = m.root.querySelector<HTMLFormElement>("[data-testid=bluesky-signin-form]")!;
    const input = form.querySelector<HTMLInputElement>("input[name=hint]")!;
    input.value = typed;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    form.requestSubmit();
  };

  it("offers_a_button_per_connection_in_the_servers_order", async () => {
    const m = await signedOutAt("/signin?next=%2Fa%2Fx", { github: true, connections: [GH, { id: "acme", protocol: "atproto", label: "Acme", needs_handle: false }] });
    const links = [...m.root.querySelectorAll<HTMLAnchorElement>("a.gh, a.conn")];
    expect(links.map(a => [a.textContent, a.getAttribute("href")])).toEqual([["Sign in with GitHub", "/auth/github?next=%2Fa%2Fx"], ["Sign in with Acme", "/auth/acme?next=%2Fa%2Fx"]]);
    expect(links[0].querySelector("svg"), "GitHub's glyph").not.toBeNull();
    expect(links[1].querySelector("svg")).toBeNull();
    expect(links[1].classList.contains("gh"), "not styled as GitHub's").toBe(false);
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

  it("bluesky_form_carries_the_handle_without_its_at_and_the_next", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await signedOutAt("/signin?next=%2Fa%2Fx%3Fy%3D1", { connections: [GH, BSKY] });
    const input = m.root.querySelector<HTMLInputElement>("[data-testid=bluesky-signin-form] input[name=hint]")!;
    expect(input.placeholder).toBe("you.bsky.social");
    expect([input.autocomplete, input.getAttribute("autocapitalize"), input.getAttribute("spellcheck")]).toEqual(["username", "off", "false"]);
    expect(input.labels?.[0]?.textContent).toContain("Bluesky handle or DID");
    expect(document.getElementById(input.getAttribute("aria-describedby")!)!.textContent).toBe("Left empty, you choose your account at bsky.social.");
    expect(m.root.querySelector("[data-testid=bluesky-signin]")!.textContent).toBe("Continue with Bluesky");
    expect(document.activeElement, "the handle field is not focused first").not.toBe(input);
    submitHint(m, "  @Alice.bsky.social ");
    expect(assign).toHaveBeenLastCalledWith("/auth/bluesky?next=%2Fa%2Fx%3Fy%3D1&hint=Alice.bsky.social");
    submitHint(m, "did:plc:a+b");
    expect(assign).toHaveBeenLastCalledWith("/auth/bluesky?next=%2Fa%2Fx%3Fy%3D1&hint=did%3Aplc%3Aa%2Bb");
  });

  it("another_atproto_connection_gets_no_bluesky_copy", async () => {
    const m = await signedOutAt("/signin", { connections: [{ id: "acme", protocol: "atproto", label: "Acme", needs_handle: true }] });
    const input = m.root.querySelector<HTMLInputElement>("[data-testid=acme-signin-form] input[name=hint]")!;
    expect(input.placeholder).toBe("");
    expect(input.labels?.[0]?.textContent).toContain("Acme handle or DID");
    expect(m.root.textContent).not.toContain("bsky.social");
  });

  it("bluesky_form_omits_an_empty_hint", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await signedOutAt("/signin", { connections: [BSKY] });
    submitHint(m, "   ");
    expect(assign).toHaveBeenLastCalledWith("/auth/bluesky");
    expect(m.root.textContent).toContain("Left empty, you choose your account at bsky.social.");
  });

  it("device_page_offers_each_connection_returning_to_the_code", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await signedOutAt("/device?code=WXYZ-4821", { connections: [GH, BSKY] });
    expect(m.root.querySelector("[data-testid=github-signin]")!.getAttribute("href")).toBe("/auth/github?next=%2Fdevice%3Fcode%3DWXYZ-4821");
    submitHint(m, "@alice.bsky.social");
    expect(assign).toHaveBeenLastCalledWith("/auth/bluesky?next=%2Fdevice%3Fcode%3DWXYZ-4821&hint=alice.bsky.social");
  });
});

describe("the join page", () => {
  it("joins only by the invite's own button, whatever connections the server lists", async () => {
    history.replaceState(null, "", "/join/AB%2012");
    stubFetch({
      "GET /api/hosted/me": { origin: "https://clax.example", setup_open: false, signed_in: false, person: null, connections: [{ id: "github", protocol: "github", label: "GitHub", needs_handle: false }, { id: "bluesky", protocol: "atproto", label: "Bluesky", needs_handle: true }] },
      "GET /api/hosted/invites/AB%2012": { name: "Ada", expires_at: "2026-10-23T10:00:00Z" },
    });
    const m = mount(SignIn, {});
    await settle();
    expect([...m.root.querySelectorAll("button.primary")].map(b => b.textContent)).toEqual(["Join as Ada"]);
    expect(m.root.querySelector(".gh, form")).toBeNull();
  });
});
