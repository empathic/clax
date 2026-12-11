import { afterEach, describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../../bridge/test/trusted";
import { settle, stubFetch } from "../people/fixtures";
import { flush, mount } from "../test/svelte";
import RemoteMutes from "../bot/RemoteMutes.svelte";
import { nav } from "../nav";
import { item } from "./fixtures";
import RemoteRequestCard from "./RemoteRequestCard.svelte";

/** Passkeys not required: a held answer is confirmed on its card. */
const NO_PASSKEY = { available: true, require_passkey: false, required: false, passkeys: [] };

const click = (el: Element) => flush(() => { dispatchTrusted(el, new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 })); });
const button = (root: Element, text: string) => [...root.querySelectorAll<HTMLButtonElement>("button")].find(b => b.textContent!.trim() === text) ?? null;
const now = new Date("2026-10-07T09:17:03.120Z");
const ID = "01J9Q0000000000000000000RR";
const HOSTILE = `<img src=x onerror="window.pwned=1">`;

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); document.body.replaceChildren(); });

describe("RemoteRequestCard", () => {
  it("says which agent wants to connect which instance to work on what, why, with the three answers", () => {
    const m = mount(RemoteRequestCard, { item: item("remote_request"), now });
    const card = m.root.querySelector(".rcard")!;
    expect(card.getAttribute("data-request")).toBe(ID);
    expect(card.querySelector(".chead > span")!.textContent).toBe("Claude Code wants to work on Acme Clax (https://clax.example)");
    expect(card.querySelector(".meta")!.textContent).toBe("Page: https://clax.example/a/7q3k9mzx2b4t");
    expect(card.querySelector(".reason")!.textContent).toBe("“to read the launch plan”");
    expect([...card.querySelectorAll(".acts button")].map(b => b.textContent!.trim())).toEqual(["Continue to Acme Clax", "Not now", "Never for this Clax"]);
  });

  it("shows the code the agent named, and Continue takes this tab straight to the approval page", async () => {
    const base = item("remote_request");
    const withCode = { ...base, remote_request: { ...base.remote_request!, user_code: "ABCD-1234" } };
    stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: () => ({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", user_code: "ABCD-1234", return_to_kept: true }) });
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = mount(RemoteRequestCard, { item: withCode, now });
    expect(m.root.querySelector('[data-testid="connect-code"]')!.textContent).toBe("Acme Clax will show the code ABCD-1234. Check that it matches before you approve.");
    click(button(m.root, "Continue to Acme Clax")!);
    await settle();
    expect(assign).toHaveBeenCalledWith("https://clax.example/device?code=ABCD-1234&next=%2Fa%2F7q3k9mzx2b4t");
    expect(m.root.querySelector(".leaving")).toBeNull();
    expect(m.root.querySelector(".outcome")!.textContent).toBe("Opening Acme Clax to approve…");
  });

  it("Continue to a new sign-in shows its code, then takes this tab to the instance's approval page", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    const calls = stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: () => ({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", user_code: "ABCD-1234", return_to_kept: true }) });
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const open = vi.spyOn(window, "open");
    const m = mount(RemoteRequestCard, { item: item("remote_request"), now });
    click(button(m.root, "Continue to Acme Clax")!);
    await settle();
    expect(calls).toEqual([{ url: `/api/remotes/requests/${ID}/answer`, method: "POST", body: { answer: "connect" } }]);
    // The person is told the code first; the tab goes after the count.
    expect(assign).not.toHaveBeenCalled();
    expect(m.root.querySelector('[data-testid="connect-code"]')!.textContent).toBe("Acme Clax will show the code ABCD-1234. Check that it matches before you approve.");
    expect(m.root.querySelector(".leaving p")!.textContent).toBe("Opening Acme Clax in 3…");
    expect(m.root.querySelector(".acts")).toBeNull();
    flush(() => { vi.advanceTimersByTime(3000); });
    // Approving there opens the page the agent asked for.
    expect(assign).toHaveBeenCalledWith("https://clax.example/device?code=ABCD-1234&next=%2Fa%2F7q3k9mzx2b4t");
    expect(open).not.toHaveBeenCalled();
  });

  it("links the approval page when it would not send this tab back", async () => {
    stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: () => ({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: false }) });
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const m = mount(RemoteRequestCard, { item: item("remote_request"), now });
    click(button(m.root, "Continue to Acme Clax")!);
    await settle();
    expect(assign).not.toHaveBeenCalled();
    expect(m.root.querySelector<HTMLAnchorElement>(".rcard a[target=_blank]")!.href).toBe("https://clax.example/device?code=ABCD-1234");
    expect(m.root.querySelector(".outcome")!.textContent).toContain("Approve on Acme Clax");
  });

  it("Not now and Never answer, and say how it went", async () => {
    for (const [label, answer, status, says] of [["Not now", "not_now", "dismissed", "Not connected"], ["Never for this Clax", "never", "muted", "unmute it in Settings"]] as const) {
      const calls = stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: () => ({ request: { status } }) });
      const open = vi.spyOn(window, "open");
      const m = mount(RemoteRequestCard, { item: item("remote_request"), now });
      click(button(m.root, label)!);
      await settle();
      expect(calls.map(c => c.body)).toEqual([{ answer }]);
      expect(open).not.toHaveBeenCalled();
      expect(m.root.querySelector(".rcard")!.getAttribute("data-status")).toBe(status);
      expect(m.root.querySelector(".outcome")!.textContent).toContain(says);
      document.body.replaceChildren();
    }
  });

  it("shows the daemon's refusal and keeps the answers", async () => {
    stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: [403, { error: { code: "browser_required", message: "answering a connection request needs the owner's browser" } }] });
    const m = mount(RemoteRequestCard, { item: item("remote_request"), now });
    click(button(m.root, "Not now")!);
    await settle();
    expect(m.root.querySelector('[role="alert"]')!.textContent).toContain("Answering a connection request needs the owner's browser.");
    expect(button(m.root, "Continue to Acme Clax")).not.toBeNull();
  });

  it("a held answer says where to confirm, and answering again presents the confirmation", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    const URL = "http://localhost:7480/inbox?confirm=cf_01";
    for (const [label, answer, done] of [["Continue to Acme Clax", "connect", { request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: true }], ["Not now", "not_now", { request: { status: "dismissed" } }], ["Never for this Clax", "never", { request: { status: "muted" } }]] as const) {
      const sent: { body: unknown; confirm: string | null }[] = [];
      vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
        if (url === "/api/passkeys") return new Response(JSON.stringify(NO_PASSKEY));
        const confirm = new Headers(init?.headers).get("x-clax-confirmation");
        sent.push({ body: JSON.parse(String(init?.body)), confirm });
        return confirm === "cf_01"
          ? new Response(JSON.stringify(done))
          : new Response(JSON.stringify({ status: "confirmation_pending", confirmation_id: "cf_01", confirm_url: URL }), { status: 202 });
      }));
      const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
      const m = mount(RemoteRequestCard, { item: item("remote_request"), now });
      click(button(m.root, label)!);
      // A held answer first asks whether a passkey confirms it here.
      await vi.waitFor(() => { flush(); expect(m.root.querySelector(".held")?.textContent).toContain(`Confirm in your browser: ${URL}`); });
      expect(m.root.querySelector('[role="alert"]')).toBeNull();
      expect(m.root.querySelector(".rcard")!.getAttribute("data-status")).toBe("open");
      expect(assign).not.toHaveBeenCalled();
      click(button(m.root, label)!);
      await settle();
      expect(sent).toEqual([{ body: { answer }, confirm: null }, { body: { answer }, confirm: "cf_01" }]);
      expect(m.root.querySelector(".acts")).toBeNull();
      expect(m.root.querySelector(".held")).toBeNull();
      if (answer === "connect") {
        expect(m.root.querySelector(".leaving")).not.toBeNull();
        flush(() => { vi.advanceTimersByTime(3000); });
        expect(assign).toHaveBeenCalledWith("https://clax.example/device?code=ABCD-1234&next=%2Fa%2F7q3k9mzx2b4t");
      }
      document.body.replaceChildren();
      vi.restoreAllMocks();
    }
  });

  it("a held answer whose confirmation was declined says so, and the next press asks afresh", async () => {
    const URL = "http://localhost:7480/inbox?confirm=cf_01";
    const sent: (string | null)[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url === "/api/passkeys") return new Response(JSON.stringify(NO_PASSKEY));
      const confirm = new Headers(init?.headers).get("x-clax-confirmation");
      sent.push(confirm);
      if (confirm) return new Response(JSON.stringify({ error: { code: "declined", message: "the owner declined this decision" } }), { status: 403 });
      return new Response(JSON.stringify({ status: "confirmation_pending", confirmation_id: `cf_0${sent.length}`, confirm_url: URL }), { status: 202 });
    }));
    const m = mount(RemoteRequestCard, { item: item("remote_request"), now });
    click(button(m.root, "Not now")!);
    await settle();
    click(button(m.root, "Not now")!);
    await settle();
    expect(m.root.querySelector('[role="alert"]')!.textContent).toContain("The owner declined this decision.");
    expect(m.root.querySelector(".held")).toBeNull();
    click(button(m.root, "Not now")!);
    await settle();
    expect(sent).toEqual([null, "cf_01", null]);
    expect(m.root.querySelector(".held")!.textContent).toContain(`Confirm in your browser: ${URL}`);
  });

  it("an answered or expired request says so, without the answers", () => {
    const base = item("remote_request").remote_request!;
    for (const [status, says] of [["connected", "Connected"], ["expired", "Expired"]] as const) {
      const m = mount(RemoteRequestCard, { item: item("remote_request", { remote_request: { ...base, status } }), now });
      expect(m.root.querySelector(".outcome")!.textContent).toContain(says);
      expect(m.root.querySelector(".acts")).toBeNull();
      document.body.replaceChildren();
    }
  });

  it("shows names, reasons and URLs as text", () => {
    const base = item("remote_request").remote_request!;
    const m = mount(RemoteRequestCard, { item: item("remote_request", { remote_request: { ...base, name: HOSTILE, reason: HOSTILE, url: HOSTILE } }), now });
    expect(m.root.querySelector("img")).toBeNull();
    expect(m.root.querySelector(".chead")!.textContent).toContain(HOSTILE);
  });
});

describe("Settings, Remotes", () => {
  it("lists the muted instances and unmutes one", async () => {
    const calls = stubFetch({
      "GET /api/remotes/mutes": { mutes: [{ origin: "https://clax.example", muted_at: "2026-10-07T09:00:00.000Z" }, { origin: "https://b.example", muted_at: "2026-10-06T09:00:00.000Z" }] },
      [`DELETE /api/remotes/mutes/${encodeURIComponent("https://clax.example")}`]: { origin: "https://clax.example", unmuted: true },
    });
    const m = mount(RemoteMutes, {});
    await settle();
    expect([...m.root.querySelectorAll(".rmutes .origin")].map(e => e.textContent)).toEqual(["https://clax.example", "https://b.example"]);
    click(m.root.querySelectorAll<HTMLButtonElement>(".rmutes li button")[0]);
    await settle();
    expect(calls.at(-1)).toEqual({ url: "/api/remotes/mutes/https%3A%2F%2Fclax.example", method: "DELETE", body: undefined });
    expect([...m.root.querySelectorAll(".rmutes .origin")].map(e => e.textContent)).toEqual(["https://b.example"]);
  });
});
