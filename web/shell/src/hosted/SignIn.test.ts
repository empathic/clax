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
