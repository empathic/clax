import { afterEach, describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../../bridge/test/trusted";
import { settle, stubFetch } from "../people/fixtures";
import { flush, mount } from "../test/svelte";
import RemoteMutes from "../bot/RemoteMutes.svelte";
import { item } from "./fixtures";
import RemoteRequestCard from "./RemoteRequestCard.svelte";

/** Passkeys not required: a held answer is confirmed on its card. */
const NO_PASSKEY = { available: true, require_passkey: false, required: false, passkeys: [] };

const click = (el: Element) => flush(() => { dispatchTrusted(el, new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 })); });
const button = (root: Element, text: string) => [...root.querySelectorAll<HTMLButtonElement>("button")].find(b => b.textContent!.trim() === text) ?? null;
const now = new Date("2026-10-07T09:17:03.120Z");
const ID = "01J9Q0000000000000000000RR";
const HOSTILE = `<img src=x onerror="window.pwned=1">`;

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); document.body.replaceChildren(); sessionStorage.clear(); });

describe("RemoteRequestCard", () => {
  it("says which agent wants to connect which instance to read what, why, with the three answers", () => {
    const m = mount(RemoteRequestCard, { item: item("remote_request"), now });
    const card = m.root.querySelector(".rcard")!;
    expect(card.getAttribute("data-request")).toBe(ID);
    expect(card.querySelector(".chead > span")!.textContent).toBe("claude wants to connect to Acme Clax (https://clax.example) to read https://clax.example/a/7q3k9mzx2b4t");
    expect(card.querySelector(".reason")!.textContent).toBe("“to read the launch plan”");
    expect([...card.querySelectorAll(".acts button")].map(b => b.textContent!.trim())).toEqual(["Connect", "Not now", "Never for this instance"]);
  });

  it("Connect starts the sign-in and goes to the instance's approval page in this tab, opening none", async () => {
    const calls = stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: () => ({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", user_code: "ABCD-1234", return_to_kept: true }) });
    const open = vi.spyOn(window, "open");
    const go = vi.fn();
    const m = mount(RemoteRequestCard, { item: item("remote_request"), now, go });
    click(button(m.root, "Connect")!);
    await settle();
    expect(calls).toEqual([{ url: `/api/remotes/requests/${ID}/answer`, method: "POST", body: { answer: "connect" } }]);
    expect(go).toHaveBeenCalledExactlyOnceWith("https://clax.example/device?code=ABCD-1234");
    expect(open).not.toHaveBeenCalled();
    expect(m.root.querySelector(".outcome")!.textContent).toContain("Approve on Acme Clax;");
    expect(m.root.querySelector(".acts")).toBeNull();
  });

  it("the tab Connect sent to the approval page goes on to the request's page once it is connected", async () => {
    stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: () => ({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: true }) });
    const there = mount(RemoteRequestCard, { item: item("remote_request"), now, go: vi.fn() });
    click(button(there.root, "Connect")!);
    await settle();
    there.unmount();
    // Back from the approval page: the inbox loads with the request still open, then it connects.
    const base = item("remote_request").remote_request!;
    const go = vi.fn();
    const back = mount(RemoteRequestCard, { item: item("remote_request"), now, go });
    expect(go).not.toHaveBeenCalled();
    back.update({ item: item("remote_request", { remote_request: { ...base, status: "connected" } }), now, go });
    expect(go).toHaveBeenCalledExactlyOnceWith("https://clax.example/a/7q3k9mzx2b4t");
    // Once: the inbox opened again in this tab stays.
    const again = vi.fn();
    mount(RemoteRequestCard, { item: item("remote_request", { remote_request: { ...base, status: "connected" } }), now, go: again });
    expect(again).not.toHaveBeenCalled();
  });

  it("the tab stays on the inbox for a request not connected, one naming no page on its instance, or one this tab did not send", () => {
    const base = item("remote_request").remote_request!;
    for (const [sent, r] of [
      [ID, { ...base, status: "dismissed" }],
      [ID, { ...base, status: "connected", url: null }],
      [ID, { ...base, status: "connected", url: "https://elsewhere.example/a/7q3k9mzx2b4t" }],
      [ID, { ...base, status: "connected", url: "not a url" }],
      ["01J9Q0000000000000000000ZZ", { ...base, status: "connected" }],
      [null, { ...base, status: "connected" }],
    ] as const) {
      if (sent) sessionStorage.setItem("clax.remote-request.sent", sent); else sessionStorage.clear();
      const go = vi.fn();
      mount(RemoteRequestCard, { item: item("remote_request", { remote_request: r }), now, go });
      expect(go, JSON.stringify([sent, r])).not.toHaveBeenCalled();
      // A request that ended clears its mark; another request's is kept.
      expect(sessionStorage.getItem("clax.remote-request.sent")).toBe(sent === ID ? null : sent);
      document.body.replaceChildren();
    }
  });

  it("links the approval page of an instance that sends no one back, and stays here", async () => {
    stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: () => ({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: false }) });
    const open = vi.spyOn(window, "open");
    const go = vi.fn();
    const m = mount(RemoteRequestCard, { item: item("remote_request"), now, go });
    click(button(m.root, "Connect")!);
    await settle();
    expect(m.root.querySelector<HTMLAnchorElement>(".rcard a[target=_blank]")!.href).toBe("https://clax.example/device?code=ABCD-1234");
    expect(go).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
  });

  it("Not now and Never answer, and say how it went", async () => {
    for (const [label, answer, status, says] of [["Not now", "not_now", "dismissed", "Not connected"], ["Never for this instance", "never", "muted", "unmute it in Settings"]] as const) {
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
    expect(button(m.root, "Connect")).not.toBeNull();
  });

  it("a held answer says where to confirm, moves the person nowhere, and answering again presents the confirmation", async () => {
    const URL = "http://localhost:7480/inbox?confirm=cf_01";
    for (const [label, answer, done] of [["Connect", "connect", { request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234" }], ["Not now", "not_now", { request: { status: "dismissed" } }], ["Never for this instance", "never", { request: { status: "muted" } }]] as const) {
      const sent: { body: unknown; confirm: string | null }[] = [];
      vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
        if (url === "/api/passkeys") return new Response(JSON.stringify(NO_PASSKEY));
        const confirm = new Headers(init?.headers).get("x-clax-confirmation");
        sent.push({ body: JSON.parse(String(init?.body)), confirm });
        return confirm === "cf_01"
          ? new Response(JSON.stringify(done))
          : new Response(JSON.stringify({ status: "confirmation_pending", confirmation_id: "cf_01", confirm_url: URL }), { status: 202 });
      }));
      const open = vi.spyOn(window, "open");
      const go = vi.fn();
      const m = mount(RemoteRequestCard, { item: item("remote_request"), now, go });
      click(button(m.root, label)!);
      // A held answer first asks whether a passkey confirms it here.
      await vi.waitFor(() => { flush(); expect(m.root.querySelector(".held")?.textContent).toContain(`Confirm in your browser: ${URL}`); });
      expect(m.root.querySelector('[role="alert"]')).toBeNull();
      expect(m.root.querySelector(".rcard")!.getAttribute("data-status")).toBe("open");
      // The person is still here, where the answer is made again.
      expect(go).not.toHaveBeenCalled();
      click(button(m.root, label)!);
      await settle();
      expect(sent).toEqual([{ body: { answer }, confirm: null }, { body: { answer }, confirm: "cf_01" }]);
      expect(m.root.querySelector(".acts")).toBeNull();
      expect(m.root.querySelector(".held")).toBeNull();
      if (answer === "connect") expect(m.root.querySelector<HTMLAnchorElement>(".rcard a[target=_blank]")!.href).toBe("https://clax.example/device?code=ABCD-1234");
      expect(go).not.toHaveBeenCalled();
      expect(open).not.toHaveBeenCalled();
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

  it("a request whose sign-in is waiting says so, and Connect continues it", async () => {
    const base = item("remote_request").remote_request!;
    stubFetch({ [`POST /api/remotes/requests/${ID}/answer`]: () => ({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: false }) });
    const m = mount(RemoteRequestCard, { item: item("remote_request", { remote_request: { ...base, remote_id: "r_1" } }), now, go: vi.fn() });
    expect(m.root.querySelector(".pending")!.textContent).toContain("Waiting for you to approve on Acme Clax.");
    expect(button(m.root, "Connect")).toBeNull();
    click(button(m.root, "Continue on Acme Clax")!);
    await settle();
    expect(m.root.querySelector<HTMLAnchorElement>(".rcard a[target=_blank]")!.href).toBe("https://clax.example/device?code=ABCD-1234");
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
