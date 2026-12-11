import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../../bridge/test/trusted";
import { nav } from "../nav";
import { settle, stubFetch } from "../people/fixtures";
import { flush, mount } from "../test/svelte";
import ConnectPage from "./ConnectPage.svelte";
import { item } from "./fixtures";
import { pageOnOrigin, toApproval } from "./remote-api";

const ID = "01J9Q0000000000000000000RR";
const LIST = "GET /api/inbox?kind=remote_request&read=all&limit=200";
const POLL = `GET /api/remotes/requests/${ID}?wait=50`;
const ANSWER = `POST /api/remotes/requests/${ID}/answer`;
const PAGE = "https://clax.example/a/7q3k9mzx2b4t";
const NO_PASSKEY = { available: true, require_passkey: false, required: false, passkeys: [] };

const click = (el: Element) => flush(() => { dispatchTrusted(el, new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 })); });
const button = (root: Element, text: string) => [...root.querySelectorAll<HTMLButtonElement>("button")].find(b => b.textContent!.trim() === text) ?? null;
const listed = (over: Partial<NonNullable<ReturnType<typeof item>["remote_request"]>> = {}) => {
  const base = item("remote_request");
  return { items: [{ ...base, remote_request: { ...base.remote_request!, ...over } }], next_cursor: null, unread: 1 };
};
const at = (search: string) => history.replaceState(null, "", `/inbox${search}`);

/** Waits for the count before the tab goes on, checks nothing has loaded yet, and returns the announcement. */
async function counting(): Promise<Element> {
  const el = await vi.waitFor(() => { flush(); const l = document.querySelector(".leaving"); expect(l).not.toBeNull(); return l!; });
  expect(assign).not.toHaveBeenCalled();
  return el;
}
/** Runs the count out. */
const countOut = () => flush(() => { vi.advanceTimersByTime(3000); });

let assign: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
});
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); document.body.replaceChildren(); history.replaceState(null, "", "/"); });

describe("ConnectPage", () => {
  it("asks the one question, with the reason, the page and one primary answer", async () => {
    at(`?connect=${ID}`);
    stubFetch({ [LIST]: listed() });
    const m = mount(ConnectPage, {});
    await settle();
    expect(m.root.querySelector("h2")!.textContent).toBe("Let Claude Code work on Acme Clax?");
    expect(m.root.querySelector(".reason")!.textContent).toBe("“to read the launch plan”");
    expect(m.root.querySelector(".for")!.textContent).toBe(`Page: ${PAGE}`);
    expect(m.root.querySelector(".muted")!.textContent).toBe("Acme Clax is at https://clax.example. You approve on Acme Clax as yourself. Approving opens the page there.");
    expect([...m.root.querySelectorAll("button.primary")].map(b => b.textContent)).toEqual(["Continue to Acme Clax"]);
    expect([...m.root.querySelectorAll(".others button")].map(b => b.textContent)).toEqual(["Not now", "Never for this Clax"]);
    expect(m.root.querySelector(".gbar")).not.toBeNull();
    expect(m.root.querySelector(".dlist, .rcard")).toBeNull();
  });

  it("shows the code the agent named next to Continue, which goes straight to the approval page, with the page to open there as its next", async () => {
    at(`?connect=${ID}`);
    const calls = stubFetch({ [LIST]: listed({ user_code: "ABCD-1234" }), [ANSWER]: { request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", user_code: "ABCD-1234", return_to_kept: true } });
    const m = mount(ConnectPage, {});
    await settle();
    expect(m.root.querySelector('[data-testid="connect-code"]')!.textContent).toBe("Acme Clax will show the code ABCD-1234. Check that it matches before you approve.");
    click(button(m.root, "Continue to Acme Clax")!);
    await settle();
    expect(calls.at(-1)).toEqual({ url: `/api/remotes/requests/${ID}/answer`, method: "POST", body: { answer: "connect" } });
    expect(assign).toHaveBeenCalledWith("https://clax.example/device?code=ABCD-1234&next=%2Fa%2F7q3k9mzx2b4t");
    expect(document.querySelector(".leaving")).toBeNull();
  });

  it("a new sign-in's code, where another or none was shown, is shown before the count takes the tab there", async () => {
    for (const shown of [null, "WXYZ-9999"]) {
      assign.mockClear();
      at(`?connect=${ID}`);
      stubFetch({ [LIST]: listed({ user_code: shown }), [ANSWER]: { request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", user_code: "ABCD-1234", return_to_kept: true } });
      const m = mount(ConnectPage, {});
      await settle();
      click(button(m.root, "Continue to Acme Clax")!);
      await settle();
      const l = await counting();
      expect(m.root.querySelector('[data-testid="connect-code"]')!.textContent, String(shown)).toBe("Acme Clax will show the code ABCD-1234. Check that it matches before you approve.");
      expect(l.querySelector("p")!.textContent).toBe("Opening Acme Clax in 3…");
      countOut();
      expect(assign).toHaveBeenCalledWith("https://clax.example/device?code=ABCD-1234&next=%2Fa%2F7q3k9mzx2b4t");
      document.body.replaceChildren();
    }
  });

  it("sends the page's path, query and fragment as next", async () => {
    at(`?connect=${ID}`);
    stubFetch({ [LIST]: listed({ url: "https://clax.example/a/7q3k9mzx2b4t?thread=t1#c2" }), [ANSWER]: { request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: true } });
    const m = mount(ConnectPage, {});
    await settle();
    click(button(m.root, "Continue to Acme Clax")!);
    await counting();
    countOut();
    const sent = new URL(assign.mock.calls[0]![0] as string);
    expect(sent.searchParams.get("code")).toBe("ABCD-1234");
    expect(sent.searchParams.get("next")).toBe("/a/7q3k9mzx2b4t?thread=t1#c2");
  });

  it("sends no next without a page on the origin connected, and says the person comes back", async () => {
    for (const url of [null, "https://elsewhere.example/a/7q3k9mzx2b4t"]) {
      at(`?connect=${ID}`);
      stubFetch({ [LIST]: listed({ url }), [ANSWER]: { request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: true } });
      const m = mount(ConnectPage, {});
      await settle();
      expect(m.root.querySelector(".muted")!.textContent).toBe("Acme Clax is at https://clax.example. You approve on Acme Clax as yourself, then come back here.");
      click(button(m.root, "Continue to Acme Clax")!);
      await vi.waitFor(() => { flush(); expect(document.querySelector(".leaving")).not.toBeNull(); });
      countOut();
      expect(assign, String(url)).toHaveBeenLastCalledWith("https://clax.example/device?code=ABCD-1234");
      document.body.replaceChildren();
    }
  });

  it("without a way back, links the approval page and goes on once it is approved", async () => {
    at(`?connect=${ID}`);
    let approve!: () => void;
    const approved = new Promise<void>(ok => { approve = ok; });
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.startsWith("/api/inbox")) return new Response(JSON.stringify(listed()));
      if (url.startsWith(`/api/remotes/requests/${ID}?wait=`)) { await approved; return new Response(JSON.stringify({ status: "connected" })); }
      return new Response(JSON.stringify({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: false }));
    }));
    const m = mount(ConnectPage, {});
    await settle();
    click(button(m.root, "Continue to Acme Clax")!);
    await settle();
    expect(m.root.querySelector<HTMLAnchorElement>(".outcome a[target=_blank]")!.href).toBe("https://clax.example/device?code=ABCD-1234");
    expect(assign).not.toHaveBeenCalled();
    approve();
    await counting();
    countOut();
    expect(assign).toHaveBeenCalledWith(PAGE);
    expect(assign).toHaveBeenCalledTimes(1);
  });

  it("back from an approval, waits for the connection, counts down and goes on to the page", async () => {
    at(`?connect=${ID}&clax_signin=approved`);
    const calls = stubFetch({ [LIST]: listed(), [POLL]: { status: "connected" } });
    mount(ConnectPage, {});
    const l = await counting();
    expect(l.querySelector("p")!.textContent).toBe("Connected. Opening the page on Acme Clax in 3…");
    expect(l.querySelector<HTMLAnchorElement>("a.go")!.href).toBe(PAGE);
    flush(() => { vi.advanceTimersByTime(1000); });
    expect(l.querySelector("p")!.textContent).toBe("Connected. Opening the page on Acme Clax in 2…");
    expect(assign).not.toHaveBeenCalled();
    countOut();
    expect(assign).toHaveBeenCalledWith(PAGE);
    expect(calls.map(c => c.url)).toContain(`/api/remotes/requests/${ID}?wait=50`);
    expect(location.search).toBe(`?connect=${ID}`);
  });

  it("Stay here stops the count and leaves the page linked", async () => {
    at(`?connect=${ID}&clax_signin=approved`);
    stubFetch({ [LIST]: listed(), [POLL]: { status: "connected" } });
    const m = mount(ConnectPage, {});
    click(button(await counting(), "Stay here")!);
    countOut();
    expect(assign).not.toHaveBeenCalled();
    expect(m.root.querySelector(".outcome")!.textContent).toBe("Connected: the agent can work on it now.");
    expect(m.root.querySelector<HTMLAnchorElement>("a.go")!.href).toBe(PAGE);
  });

  it("asks again when every wait on the request is taken", async () => {
    at(`?connect=${ID}&clax_signin=approved`);
    let n = 0;
    stubFetch({ [LIST]: listed(), [POLL]: () => (++n === 1 ? { status: "open", retry_after_s: 0 } : { status: "connected" }) });
    mount(ConnectPage, {});
    await counting();
    countOut();
    expect(assign).toHaveBeenCalledWith(PAGE);
    expect(n).toBe(2);
  });

  it("follows no page off the origin just connected: it says Connected and links it", async () => {
    at(`?connect=${ID}&clax_signin=approved`);
    stubFetch({ [LIST]: listed({ url: "https://elsewhere.example/a/7q3k9mzx2b4t", status: "connected" }) });
    const m = mount(ConnectPage, {});
    await settle();
    expect(assign).not.toHaveBeenCalled();
    expect(m.root.querySelector(".outcome")!.textContent).toBe("Connected: the agent can work on it now.");
    expect(m.root.querySelector<HTMLAnchorElement>("a.go")!.href).toBe("https://elsewhere.example/a/7q3k9mzx2b4t");
  });

  it("goes nowhere when the person comes to an already connected request", async () => {
    at(`?connect=${ID}`);
    stubFetch({ [LIST]: listed({ status: "connected" }) });
    const m = mount(ConnectPage, {});
    await settle();
    expect(assign).not.toHaveBeenCalled();
    expect(m.root.querySelector<HTMLAnchorElement>("a.go")!.href).toBe(PAGE);
  });

  it("a denial there comes back to the question saying so", async () => {
    at(`?connect=${ID}&clax_signin=denied`);
    stubFetch({ [LIST]: listed(), [POLL]: { status: "dismissed" } });
    const m = mount(ConnectPage, {});
    await vi.waitFor(() => { flush(); expect(m.root.querySelector(".cncard")!.getAttribute("data-status")).toBe("dismissed"); });
    expect(m.root.querySelector("h2")!.textContent).toBe("Let Claude Code work on Acme Clax?");
    expect(m.root.querySelector(".outcome")!.textContent).toContain("You denied it on Acme Clax.");
    expect(assign).not.toHaveBeenCalled();
  });

  it("Not now and Never answer and say how it went", async () => {
    for (const [label, answer, status, says] of [["Not now", "not_now", "dismissed", "Not connected"], ["Never for this Clax", "never", "muted", "unmute it in Settings"]] as const) {
      at(`?connect=${ID}`);
      const calls = stubFetch({ [LIST]: listed(), [ANSWER]: { request: { status } } });
      const m = mount(ConnectPage, {});
      await settle();
      click(button(m.root, label)!);
      await settle();
      expect(calls.at(-1)!.body).toEqual({ answer });
      expect(m.root.querySelector(".outcome")!.textContent).toContain(says);
      expect(m.root.querySelector(".acts")).toBeNull();
      document.body.replaceChildren();
    }
  });

  it("a held answer says where to confirm, and the same answer again presents it", async () => {
    at(`?connect=${ID}`);
    const CONFIRM_URL = "http://localhost:7480/inbox?confirm=cf_01";
    const sent: (string | null)[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url === "/api/passkeys") return new Response(JSON.stringify(NO_PASSKEY));
      if (url.startsWith("/api/inbox")) return new Response(JSON.stringify(listed()));
      const confirm = new Headers(init?.headers).get("x-clax-confirmation");
      sent.push(confirm);
      return confirm === "cf_01"
        ? new Response(JSON.stringify({ request: { status: "open" }, verification_url: "https://clax.example/device?code=ABCD-1234", return_to_kept: true }))
        : new Response(JSON.stringify({ status: "confirmation_pending", confirmation_id: "cf_01", confirm_url: CONFIRM_URL }), { status: 202 });
    }));
    const m = mount(ConnectPage, {});
    await settle();
    click(button(m.root, "Continue to Acme Clax")!);
    await vi.waitFor(() => { flush(); expect(m.root.querySelector(".held")?.textContent).toContain(`Confirm in your browser: ${CONFIRM_URL}`); });
    expect(assign).not.toHaveBeenCalled();
    click(button(m.root, "Continue to Acme Clax")!);
    await counting();
    expect(sent).toEqual([null, "cf_01"]);
    countOut();
    expect(assign).toHaveBeenCalledWith("https://clax.example/device?code=ABCD-1234&next=%2Fa%2F7q3k9mzx2b4t");
  });

  it("says a request that is not listed is gone", async () => {
    at(`?connect=${ID}`);
    stubFetch({ [LIST]: { items: [], next_cursor: null, unread: 0 } });
    const m = mount(ConnectPage, {});
    await settle();
    expect(m.root.querySelector("h2")!.textContent).toBe("This request is gone");
    expect(m.root.querySelector("button")?.textContent).not.toBe("Continue to Acme Clax");
  });

  it("shows names, reasons and URLs as text", async () => {
    at(`?connect=${ID}`);
    const HOSTILE = `<img src=x onerror="window.pwned=1">`;
    stubFetch({ [LIST]: listed({ name: HOSTILE, reason: HOSTILE, url: HOSTILE }) });
    const m = mount(ConnectPage, {});
    await settle();
    expect(m.root.querySelector("img")).toBeNull();
    expect(m.root.querySelector("h2")!.textContent).toContain(HOSTILE);
  });
});

describe("pageOnOrigin", () => {
  it("is the page only when it is on the origin connected", () => {
    const o = "https://clax.example";
    expect(pageOnOrigin({ origin: o, url: `${o}/a/7q3k9mzx2b4t` })).toBe(`${o}/a/7q3k9mzx2b4t`);
    expect(pageOnOrigin({ origin: "http://localhost:8788", url: "http://localhost:8788/a/x?thread=y" })).toBe("http://localhost:8788/a/x?thread=y");
    for (const url of [null, "https://evil.example/a/x", "https://clax.example.evil.example/a/x", "https://clax.example:8443/a/x", "http://clax.example/a/x", "javascript:alert(1)", "//clax.example/a/x", "not a url"]) {
      expect(pageOnOrigin({ origin: o, url })).toBeNull();
    }
  });
});

describe("toApproval", () => {
  const answered = (verification_url: string, return_to_kept = true) => ({ request: { status: "open" as const }, verification_url, return_to_kept });

  it("adds next only for a page on the approval page's own origin, and goes nowhere itself", () => {
    expect(toApproval({ ...answered("https://clax.example/device?code=A"), user_code: "A" }, "https://clax.example/a/x?t=1"))
      .toEqual({ url: "https://clax.example/device?code=A&next=%2Fa%2Fx%3Ft%3D1", code: "A", comes_back: true });
    expect(toApproval(answered("https://clax.example/device?code=A"), "https://elsewhere.example/a/x")!.url).toBe("https://clax.example/device?code=A");
    expect(toApproval(answered("https://clax.example/device?code=A"), null)).toEqual({ url: "https://clax.example/device?code=A", code: null, comes_back: true });
    expect(toApproval({ request: { status: "open" } })).toBeNull();
    expect(assign).not.toHaveBeenCalled();
  });

  it("gives the approval page as it is when it would not come back", () => {
    expect(toApproval(answered("https://clax.example/device?code=A", false), "https://clax.example/a/x")).toEqual({ url: "https://clax.example/device?code=A", code: null, comes_back: false });
  });
});
