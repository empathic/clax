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

describe("a machine asking to keep its new artifacts here", () => {
  const asking = async (ask_home: boolean | undefined, discovery: unknown = { name: "Studio Clax" }) => {
    history.replaceState(null, "", "/device?code=WXYZ-4821");
    const calls = stubFetch({
      "GET /api/hosted/me": me,
      "GET /api/hosted/device/WXYZ-4821": { ...waiting(null), ask_home },
      "GET /.well-known/clax": discovery,
      "POST /api/hosted/device/WXYZ-4821/approve": { token: { id: "t1" } },
    });
    const m = mount(SignIn, {});
    await settle();
    const approve = async () => {
      [...m.root.querySelectorAll("button")].find(b => b.textContent === "Approve")!.click();
      await settle();
      return calls.find(c => c.url.endsWith("/approve"))!.body;
    };
    return { calls, approve, box: m.root.querySelector<HTMLInputElement>('input[type="checkbox"]') };
  };

  it("shows one ticked checkbox naming this Clax, and approving sends it", async () => {
    const { box, approve } = await asking(true);
    expect(box!.checked).toBe(true);
    expect(box!.closest("label")!.textContent!.trim()).toBe("Keep new artifacts from this machine on Studio Clax");
    expect(await approve()).toEqual({ home: true });
  });

  it("sends the box unticked", async () => {
    const { box, approve } = await asking(true);
    box!.click();
    await settle();
    expect(await approve()).toEqual({ home: false });
  });

  it("names this Clax by its host when it gives no name", async () => {
    const { box } = await asking(true, [404, {}]);
    expect(box!.closest("label")!.textContent!.trim()).toBe(`Keep new artifacts from this machine on ${location.host}`);
  });

  it.each([false, undefined])("shows no checkbox and sends no choice for a machine that did not ask (ask_home %s)", async ask => {
    const { box, calls, approve } = await asking(ask);
    expect(box).toBeNull();
    expect(await approve()).toEqual({});
    expect(calls.some(c => c.url === "/.well-known/clax")).toBe(false);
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
