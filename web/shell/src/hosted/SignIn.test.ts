import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flush, mount } from "../test/svelte";
import { settle, stubFetch } from "../people/fixtures";
import { nav } from "../nav";
import SignIn from "./SignIn.svelte";

afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.replaceChildren(); history.replaceState(null, "", "/"); });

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

  it("approving_counts_down_then_returns_to_the_loopback_page", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await approvalPage(null, false, to);
    expect(m.root.textContent).toContain("Approving or denying takes you back to localhost:7480.");
    // Sent here by the person's own Clax: plain words, no code to compare, no address.
    expect(m.root.textContent).toContain("Clax on Pixel wants to work on your pages here as you, Sam.");
    expect(m.root.querySelector('[data-testid="device-own"]')!.textContent).toContain("What it publishes stays private until you share it.");
    expect(m.root.textContent).not.toContain("WXYZ-4821");
    expect(m.root.textContent).not.toContain("203.0.113.9");
    await press(m, "Approve");
    const back = "http://localhost:7480/a/x?publish=1&clax_signin=approved";
    expect(m.root.querySelector(".leaving p")!.textContent).toBe("Taking you back to localhost:7480 in 3…");
    expect(m.root.querySelector<HTMLAnchorElement>(".leaving a.go")!.href).toBe(back);
    expect(assign).not.toHaveBeenCalled();
    flush(() => { vi.advanceTimersByTime(3000); });
    expect(assign).toHaveBeenCalledWith(back);
  });

  it("denying_returns_too", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await approvalPage(null, false, to);
    await press(m, "Deny");
    expect(assign).not.toHaveBeenCalled();
    flush(() => { vi.advanceTimersByTime(3000); });
    expect(assign).toHaveBeenCalledWith("http://localhost:7480/a/x?publish=1&clax_signin=denied");
  });

  it("keeps_close_this_tab_without_a_return_address", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = await approvalPage(null, false, null);
    expect(m.root.textContent).toContain("Check that the code you were given is WXYZ-4821.");
    expect(m.root.textContent).not.toContain("takes you back to");
    await press(m, "Approve");
    expect(m.root.textContent).toContain("You can close this tab.");
    expect(m.root.querySelector(".leaving")).toBeNull();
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
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
  });

  it("approving_counts_down_then_opens_the_page_on_this_origin", async () => {
    const m = await at(withNext(PAGE));
    expect(location.pathname + location.search).toBe("/device");
    expect(m.root.querySelector('[data-testid="device-return"]')!.textContent).toBe("Approving opens the page. Denying takes you back to localhost:7480.");
    await press(m, "Approve");
    expect(m.root.querySelector(".leaving p")!.textContent).toBe("Approved. Opening the page in 3…");
    expect(m.root.querySelector<HTMLAnchorElement>(".leaving a.go")!.getAttribute("href")).toBe(PAGE);
    expect(assign).not.toHaveBeenCalled();
    flush(() => { vi.advanceTimersByTime(3000); });
    expect(assign).toHaveBeenCalledWith(PAGE);
  });

  it("denying_still_returns_to_the_loopback_page", async () => {
    const m = await at(withNext(PAGE));
    await press(m, "Deny");
    expect(m.root.querySelector(".leaving p")!.textContent).toBe("Taking you back to localhost:7480 in 3…");
    flush(() => { vi.advanceTimersByTime(3000); });
    expect(assign).toHaveBeenCalledWith(`${LOOP}&clax_signin=denied`);
  });

  it("ignores_a_next_that_is_not_a_path_on_this_origin", async () => {
    for (const next of ["https://evil.example/a/x", `${location.origin}/a/x`, "//evil.example/a/x", "javascript:alert(1)", "/\\evil.example/a", "\\evil.example", "a/x"]) {
      const m = await at(withNext(next));
      expect(m.root.querySelector('[data-testid="device-return"]')!.textContent, next).toBe("Approving or denying takes you back to localhost:7480.");
      await press(m, "Approve");
      flush(() => { vi.advanceTimersByTime(3000); });
      expect(assign, next).toHaveBeenLastCalledWith(`${LOOP}&clax_signin=approved`);
      document.body.replaceChildren();
    }
  });

  it("ignores_next_without_a_way_back_to_the_machine", async () => {
    const m = await at(withNext(PAGE), { return_to: null });
    await press(m, "Approve");
    expect(m.root.textContent).toContain("You can close this tab.");
    expect(m.root.querySelector(".leaving")).toBeNull();
    expect(assign).not.toHaveBeenCalled();
  });

  it("ignores_next_when_the_request_came_from_another_address", async () => {
    const m = await at(withNext(PAGE), { same_address: false });
    expect(m.root.querySelector('[data-testid="other-address"]')).not.toBeNull();
    await press(m, "Approve");
    flush(() => { vi.advanceTimersByTime(3000); });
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
    flush(() => { vi.advanceTimersByTime(3000); });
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
    expect(m.root.textContent).toContain("Another Clax asks to publish here as you. Sign in first");
  });

  it("asks_for_a_sign_in_link_without_github", async () => {
    const m = await signedOut(false);
    expect(m.root.querySelector("[data-testid=github-signin]")).toBeNull();
    expect(m.root.textContent).toContain("open a sign-in link from a device that is signed in");
  });
});
