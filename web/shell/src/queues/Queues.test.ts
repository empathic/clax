import { afterEach, describe, expect, it, vi } from "vitest";
import { flush, mount } from "../test/svelte";
import { settle, stubFetch } from "../people/fixtures";
import { queueRequest } from "../q/fixtures";
import Queues from "./Queues.svelte";

// The shell's clock, with each timer it is asked for kept here, run only by a test.
const timers: { ms: number; fn: () => void }[] = [];
vi.mock("../clock", async orig => ({
  ...(await orig<typeof import("../clock")>()),
  after: (ms: number, fn: () => void) => { const t = { ms, fn }; timers.push(t); return () => { const i = timers.indexOf(t); if (i >= 0) timers.splice(i, 1); }; },
}));
const { VIEW_WAIT_MS } = await import("../view/view-wait");

const QUEUE = { id: "q1", name: "Bugs", origins: ["https://app.example"], reporters_see: "own", created_at: "2026-10-27T10:00:00Z", role: "admin" };
const routes = (o: Record<string, unknown> = {}) => ({
  "GET /api/queues": { queues: [QUEUE] },
  "GET /api/queues/q1/reports": { reports: [{ state: "open" }, { state: "open" }, { state: "claimed" }], next: null },
  "GET /api/queues/q1/members": { members: [{ public_id: "p1", name: "Alex", role: "admin", maker: true, owner: false }, { public_id: "p2", name: "Mia", role: "triage", maker: false, owner: false }] },
  "GET /api/queues/q1/service-grants": { grants: [] },
  "GET /api/queues/q1/consumers": { consumers: [] },
  ...o,
});
const click = (el: Element | null | undefined) => flush(() => (el as HTMLElement).click());
const type = (el: Element | null, v: string) => flush(() => { const i = el as HTMLInputElement; i.value = v; i.dispatchEvent(new Event("input", { bubbles: true })); });

afterEach(() => { vi.unstubAllGlobals(); document.body.replaceChildren(); });

describe("Queues", () => {
  it("lists each queue with its origins and its reports counted by state", async () => {
    stubFetch(routes());
    const m = mount(Queues, {});
    await settle();
    const card = m.root.querySelector('[data-id="q1"]')!;
    expect(card.querySelector("h3")!.textContent).toBe("Bugs");
    expect(card.querySelector(".counts")!.textContent).toBe("2 open · 1 claimed · 0 fix proposed · 0 verified · 0 resolved");
    expect(card.querySelector(".origins")!.textContent).toContain("https://app.example");
    expect(document.title).toBe("Queues · Clax");
  });

  it("is ready once the queues are counted, and keeps the list shown until a queue's view has its reports", async () => {
    history.replaceState(null, "", "/queues");
    let answer: (() => void) | undefined;
    const held = new Promise<void>(r => { answer = r; });
    let views = 0;
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url === "/api/queues") return new Response(JSON.stringify({ queues: [QUEUE] }));
      // The list's count, then the queue's view's first page, held.
      if (url.startsWith("/api/queues/q1/reports")) { if (url.includes("order=newest") && views++ === 0) await held; return new Response(JSON.stringify({ reports: [], next: null })); }
      return new Response("{}", { status: 404 });
    }));
    const ready = vi.fn();
    const m = mount(Queues, { onready: ready });
    await settle();
    expect(ready).toHaveBeenCalledTimes(1);
    expect(m.root.querySelector(".qcard .counts")!.textContent).not.toContain("Counting");
    click(m.root.querySelector('.qcard h3 a'));
    await settle();
    expect(location.pathname).toBe("/queues/q1");
    // The list stays in view; the queue's view is laid out unseen until its reports are in.
    expect(m.root.querySelector(".qpane:not(.held) .queues")).not.toBeNull();
    expect(m.root.querySelector(".qpane.held .qview")).not.toBeNull();
    answer!();
    await vi.waitFor(() => expect(m.root.querySelector(".qpane:not(.held) .qview .qnone")).not.toBeNull());
    expect(m.root.querySelector(".queues")).toBeNull();
    expect(ready).toHaveBeenCalledTimes(2);
    history.replaceState(null, "", "/");
  });

  it("shows a queue's view whose reports do not come VIEW_WAIT_MS after the move, saying it reads them, and a list whose counts do not come", async () => {
    history.replaceState(null, "", "/queues");
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url === "/api/queues") return new Response(JSON.stringify({ queues: [QUEUE] }));
      // Neither the list's count nor the queue's view's reports ever answer.
      if (url.startsWith("/api/queues/q1/reports")) return new Promise<Response>(() => {});
      return new Response("{}", { status: 404 });
    }));
    const ready = vi.fn();
    const m = mount(Queues, { onready: ready });
    await settle();
    expect(ready).not.toHaveBeenCalled();
    flush(() => timers.find(t => t.ms === VIEW_WAIT_MS)!.fn());
    await settle();
    expect(ready).toHaveBeenCalledTimes(1);
    expect(m.root.querySelector(".qpane:not(.held) .qcard .counts")!.textContent).toBe("Counting reports…");
    click(m.root.querySelector(".qcard h3 a"));
    await settle();
    expect(m.root.querySelector(".qpane.held .qview")).not.toBeNull();
    flush(() => timers.find(t => t.ms === VIEW_WAIT_MS)!.fn());
    await settle();
    expect(m.root.querySelector(".qpane:not(.held) .qview")).not.toBeNull();
    expect(m.root.querySelector(".queues")).toBeNull();
    expect(ready).toHaveBeenCalledTimes(2);
    history.replaceState(null, "", "/");
  });

  it("makes a queue from the form, its origins one per line, and refuses a line that is not an origin", async () => {
    const calls = stubFetch(routes({ "POST /api/queues": { queue: { ...QUEUE, id: "q2" } } }));
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "New queue"));
    type(m.root.querySelector('form.qform input[name="name"]'), "Feedback");
    type(m.root.querySelector("form.qform textarea"), "https://a.example\nnot an origin");
    click(m.root.querySelector('form.qform input[value="all"]'));
    click(m.root.querySelector('form.qform button[type="submit"]'));
    await settle();
    expect(m.root.querySelector("form.qform .err")!.textContent).toContain("not an origin");
    expect(calls.some(c => c.method === "POST")).toBe(false);
    type(m.root.querySelector("form.qform textarea"), "https://a.example\nhttps://b.example/");
    click(m.root.querySelector('form.qform button[type="submit"]'));
    await settle();
    expect(calls.find(c => c.method === "POST")!.body).toEqual({ name: "Feedback", origins: ["https://a.example", "https://b.example"], reporters_see: "all" });
    expect(m.root.querySelector(".qstat")!.textContent).toBe("Made Feedback.");
  });

  it("shows a new service grant's token and key once, with the warning, and forgets them on Done", async () => {
    const made = { grant: { id: "sg1", name: "backend", created_at: "2026-10-27T11:00:00Z" }, token: "cxq_secret", private_key: "MC4CAQAw" };
    const calls = stubFetch(routes({ "POST /api/queues/q1/service-grants": made }));
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    expect(m.root.querySelector('[data-member="p2"]')!.textContent).toContain("Mia");
    type(m.root.querySelector('input[name="grant_name"]'), "backend");
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Create service grant"));
    await settle();
    expect(calls.find(c => c.method === "POST")).toMatchObject({ url: "/api/queues/q1/service-grants", body: { name: "backend" } });
    const secret = m.root.querySelector(".secret")!;
    expect(secret.textContent).toContain("not shown again");
    expect([...secret.querySelectorAll("code")].map(c => c.textContent)).toEqual(["cxq_secret", "MC4CAQAw"]);
    click([...secret.querySelectorAll("button")].find(b => b.textContent === "Done"));
    expect(m.root.querySelector(".secret")).toBeNull();
    expect(m.root.textContent).not.toContain("cxq_secret");
  });

  it("lists the queue's consumers, adds one with its token shown once, changes a mode and deletes one", async () => {
    const ci = { id: "k1", queue_id: "q1", name: "ci-fixer", mode: "manual", created_at: "2026-12-01T10:00:00Z" };
    const made = { id: "k2", queue_id: "q1", name: "triager", mode: "auto", created_at: "2026-12-02T10:00:00Z" };
    let consumers: unknown[] = [ci];
    const calls = stubFetch(routes({
      "GET /api/queues/q1/consumers": () => ({ consumers }),
      "POST /api/queues/q1/consumers": () => { consumers = [ci, made]; return [201, { consumer: made, token: "cxk_secret" }]; },
      "PATCH /api/queues/q1/consumers/k1": () => { consumers = [{ ...ci, mode: "auto" }, made]; return { consumer: consumers[0] }; },
      "DELETE /api/queues/q1/consumers/k2": () => { consumers = [{ ...ci, mode: "auto" }]; return {}; },
    }));
    vi.stubGlobal("confirm", () => true);
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    const row = (id: string) => m.root.querySelector(`[data-consumer="${id}"]`)!;
    expect(row("k1").querySelector(".who")!.textContent).toContain("ci-fixer");
    expect(row("k1").querySelector("select")!.value).toBe("manual");
    type(m.root.querySelector('input[name="consumer_name"]'), "triager");
    click(m.root.querySelector('input[name="consumer_auto"]'));
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Add consumer"));
    await settle();
    expect(calls.find(c => c.method === "POST")).toMatchObject({ url: "/api/queues/q1/consumers", body: { name: "triager", mode: "auto" } });
    const secret = m.root.querySelector('[aria-label="New consumer"]')!;
    expect(secret.textContent).toContain("not shown again");
    expect(secret.querySelector("code")!.textContent).toBe("cxk_secret");
    expect(row("k2").querySelector("select")!.value).toBe("auto");
    click([...secret.querySelectorAll("button")].find(b => b.textContent === "Done"));
    expect(m.root.textContent).not.toContain("cxk_secret");
    await flush(() => { const s = row("k1").querySelector("select")!; s.value = "auto"; s.dispatchEvent(new Event("change", { bubbles: true })); });
    await settle();
    expect(calls.find(c => c.method === "PATCH")).toMatchObject({ url: "/api/queues/q1/consumers/k1", body: { mode: "auto" } });
    click([...row("k2").querySelectorAll("button")].find(b => b.textContent === "Delete"));
    await settle();
    expect(calls.some(c => c.method === "DELETE" && c.url === "/api/queues/q1/consumers/k2")).toBe(true);
    expect(m.root.querySelector('[data-consumer="k2"]')).toBeNull();
  });

  it("says why a consumer's name is refused", async () => {
    stubFetch(routes({ "POST /api/queues/q1/consumers": [409, { error: { code: "name_taken", message: "a consumer of this queue is named ci-fixer" } }] }));
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    expect(m.root.textContent).toContain("No consumers.");
    type(m.root.querySelector('input[name="consumer_name"]'), "ci-fixer");
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Add consumer"));
    await settle();
    expect(m.root.querySelector('[aria-label="Consumers of Bugs"] .err')!.textContent).toBe("A consumer of this queue is named ci-fixer.");
    expect(m.root.querySelector('[aria-label="New consumer"]')).toBeNull();
  });

  it("limits a new service grant to the queue's preview patterns, and names a limited grant's origins", async () => {
    const PREVIEW = "https://app-pr-*.fly.dev";
    const queue = { ...QUEUE, origins: ["https://app.example", PREVIEW] };
    const made = { grant: { id: "sg2", name: "previews", origins: [PREVIEW], created_at: "2026-10-27T11:00:00Z" }, token: "cxq_p", private_key: "MC4p" };
    const calls = stubFetch(routes({
      "GET /api/queues": { queues: [queue] },
      "GET /api/queues/q1/service-grants": { grants: [{ id: "sg1", name: "prod", origins: null, created_at: "2026-10-26T11:00:00Z" }, made.grant] },
      "POST /api/queues/q1/service-grants": made,
    }));
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    expect(m.root.querySelector('[data-grant="sg1"]')!.textContent).not.toContain("previews:");
    expect(m.root.querySelector('[data-grant="sg2"] .limit')!.textContent).toBe(`previews: ${PREVIEW}`);
    const only = m.root.querySelector<HTMLInputElement>('input[name="previews_only"]')!;
    expect(only.closest("label")!.textContent).toContain(`Previews only: mint only for ${PREVIEW}`);
    type(m.root.querySelector('input[name="grant_name"]'), "previews");
    click(only);
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Create service grant"));
    await settle();
    expect(calls.find(c => c.method === "POST")).toMatchObject({ url: "/api/queues/q1/service-grants", body: { name: "previews", origins: [PREVIEW] } });
  });

  it("offers no previews-only grant on a queue without an origin pattern", async () => {
    stubFetch(routes());
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    expect(m.root.querySelector('input[name="previews_only"]')).toBeNull();
  });

  it("adds a member found by name at a role, and removes one after confirming", async () => {
    const calls = stubFetch(routes({
      "GET /api/queues/q1/people?q=sa": { people: [{ public_id: "p3", name: "Sam", avatar_url: null, owner: false }, { public_id: "p2", name: "Mia Sato", avatar_url: null, owner: false }] },
      "PUT /api/queues/q1/members/p3": {},
      "DELETE /api/queues/q1/members/p2": {},
    }));
    vi.stubGlobal("confirm", () => true);
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    const add = () => [...m.root.querySelectorAll("button")].find(b => b.textContent === "Add member") as HTMLButtonElement;
    expect(add().disabled).toBe(true);
    type(m.root.querySelector('input[name="person"]'), "sa");
    await settle();
    // Someone already a member is listed but cannot be chosen again.
    expect((m.root.querySelector('[data-found="p2"] button') as HTMLButtonElement).disabled).toBe(true);
    click(m.root.querySelector('[data-found="p3"] button'));
    expect((m.root.querySelector('input[name="person"]') as HTMLInputElement).value).toBe("Sam");
    click(add());
    await settle();
    expect(calls.find(c => c.method === "PUT")).toMatchObject({ url: "/api/queues/q1/members/p3", body: { role: "triage" } });
    click(m.root.querySelector('[data-member="p2"] button'));
    await settle();
    expect(calls.some(c => c.method === "DELETE" && c.url === "/api/queues/q1/members/p2")).toBe(true);
  });

  it("shows no Requests section without pending requests, or when the daemon has no such route", async () => {
    for (const extra of [{ "GET /api/queue-requests?status=pending": { requests: [] } }, {}]) {
      const calls = stubFetch(routes(extra));
      const m = mount(Queues, {});
      await settle();
      expect(calls.some(c => c.url === "/api/queue-requests?status=pending")).toBe(true);
      expect(m.root.querySelector(".qreqs")).toBeNull();
      expect(m.root.querySelector(".qerr")).toBeNull();
      expect(m.root.querySelector('[data-id="q1"]')).not.toBeNull();
      document.body.replaceChildren();
    }
  });

  it("lists pending requests above the queues, and an approval lists the queues again with the new one", async () => {
    const made = { ...QUEUE, id: "q9", name: "Site feedback" };
    let approvedYet = false;
    const calls = stubFetch(routes({
      "GET /api/queues": () => ({ queues: approvedYet ? [QUEUE, made] : [QUEUE] }),
      "GET /api/queues/q9/reports": { reports: [], next: null },
      "GET /api/queue-requests?status=pending": { requests: [queueRequest()] },
      [`POST /api/queue-requests/${queueRequest().id}/approve`]: () => { approvedYet = true; return { request: queueRequest({ status: "approved", queue_id: "q9" }), queue: made }; },
    }));
    const m = mount(Queues, {});
    await settle();
    const sec = m.root.querySelector(".qreqs")!;
    expect(sec.querySelector("h3")!.textContent).toBe("Requests");
    expect(sec.compareDocumentPosition(m.root.querySelector(".qlist")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(sec.querySelector(".qrcard .chead > span")!.textContent).toBe("Claude Code asks for a report queue “Site feedback”");
    const lists = () => calls.filter(c => c.url === "/api/queues").length;
    const before = lists();
    click([...sec.querySelectorAll("button")].find(b => b.textContent === "Approve"));
    await settle();
    expect(lists()).toBe(before + 1);
    expect(sec.querySelector(".outcome")!.textContent).toContain("Approved: the queue is made");
    expect(m.root.querySelector('[data-id="q9"] h3')!.textContent).toBe("Site feedback");
  });

  it("lists the maker first as the queue's admin, with nothing to change or remove", async () => {
    stubFetch(routes());
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    const rows = [...m.root.querySelectorAll("[data-member]")];
    expect(rows.map(r => r.getAttribute("data-member"))).toEqual(["p1", "p2"]);
    expect(rows[0].textContent).toContain("made this queue");
    expect(rows[0].querySelector("select, button")).toBeNull();
    expect(rows[1].querySelector("select")).not.toBeNull();
  });

  it("says when no one connected goes by a name, and drops a search answered after a later one", async () => {
    let answer: (v: unknown) => void = () => {};
    const slow = new Promise(r => { answer = r; });
    stubFetch(routes({ "GET /api/queues/q1/people?q=zz": { people: [] } }));
    const base = globalThis.fetch;
    vi.stubGlobal("fetch", (url: string, init?: RequestInit) =>
      url === "/api/queues/q1/people?q=m" ? slow.then(b => new Response(JSON.stringify(b))) : base(url, init));
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    type(m.root.querySelector('input[name="person"]'), "m");
    type(m.root.querySelector('input[name="person"]'), "zz");
    await settle();
    expect(m.root.querySelector(".pick [role=status]")!.textContent).toContain("Only the owner and connected people can be added");
    // A local Clax has no GitHub sign-in: nothing is offered by login.
    expect([...m.root.querySelectorAll("button")].some(b => b.textContent?.startsWith("Add @"))).toBe(false);
    answer({ people: [{ public_id: "p9", name: "Mo" }] });
    await settle();
    expect(m.root.querySelector('[data-found="p9"]')).toBeNull();
  });

  it("offers a login the search finds no one by, where people sign in with GitHub", async () => {
    stubFetch(routes({
      "GET /api/queues/q1/members": { members: [], pending: [], github_logins: true },
      "GET /api/queues/q1/people?q=zz": { people: [] },
    }));
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    type(m.root.querySelector('input[name="person"]'), "zz");
    await settle();
    expect(m.root.querySelector(".pick [role=status]")!.textContent).toContain("No one connected to this Clax goes by that name. Add @zz by their GitHub login");
    expect([...m.root.querySelectorAll("button")].some(b => b.textContent === "Add @zz")).toBe(true);
  });

  it("adds a teammate by @github-login, lists one waiting for their GitHub sign-in, and removes it after confirming, the focus back in the field and the outcome announced", async () => {
    let pending: unknown[] = [];
    const members = [{ public_id: "p1", name: "Alex", role: "admin", maker: true, owner: false }];
    const calls = stubFetch(routes({
      "GET /api/queues/q1/members": () => ({ members, pending, github_logins: true }),
      "PUT /api/queues/q1/members": (b: { github_login: string; role: string }) => {
        pending = [{ id: "i1", github_login: b.github_login, role: b.role, created_at: "2026-11-25T10:00:00Z" }];
        return [201, { invite: pending[0] }];
      },
      "DELETE /api/queues/q1/members/pending/i1": () => { pending = []; return {}; },
    }));
    vi.stubGlobal("confirm", () => true);
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    type(m.root.querySelector('input[name="person"]'), "@Octo-Cat");
    await settle();
    // An `@login` searches no one by name.
    expect(calls.some(c => c.url.includes("/people?q="))).toBe(false);
    expect(m.root.querySelector(".pick [role=status]")!.textContent).toContain("Add @octo-cat by their GitHub login");
    await flush(() => { const s = m.root.querySelector<HTMLSelectElement>(".add .field select")!; s.value = "admin"; s.dispatchEvent(new Event("change", { bubbles: true })); });
    const add = [...m.root.querySelectorAll("button")].find(b => b.textContent === "Add @octo-cat") as HTMLButtonElement;
    expect(add.disabled).toBe(false);
    click(add);
    await settle();
    expect(calls.find(c => c.method === "PUT")).toMatchObject({ url: "/api/queues/q1/members", body: { github_login: "octo-cat", role: "admin" } });
    const row = m.root.querySelector('[data-pending="octo-cat"]')!;
    expect(row.querySelector(".who")!.textContent).toBe("@octo-cat · waiting for their GitHub sign-in");
    expect(row.querySelector(".fixed")!.textContent).toBe("Admin");
    expect(m.root.querySelector(".part [role=status].hint")!.textContent).toBe("@octo-cat becomes a member when they first sign in here with GitHub.");
    const field = m.root.querySelector('input[name="person"]') as HTMLInputElement;
    expect(field.value).toBe("");
    // The add disabled the focused button: the keyboard is back in the field.
    expect(document.activeElement).toBe(field);
    const remove = row.querySelector<HTMLButtonElement>('[aria-label="Remove @octo-cat"]')!;
    remove.focus();
    click(remove);
    await settle();
    expect(calls.some(c => c.method === "DELETE" && c.url === "/api/queues/q1/members/pending/i1")).toBe(true);
    expect(m.root.querySelector("[data-pending]")).toBeNull();
    // The removed row took its button away: the field has the focus, and the
    // panel's one status line says what happened, replacing the add's.
    expect(document.activeElement).toBe(field);
    expect(m.root.querySelectorAll(".part [role=status].hint")).toHaveLength(1);
    expect(m.root.querySelector(".part [role=status].hint")!.textContent).toBe("Removed @octo-cat.");
  });

  it("offers no add for text that is no GitHub login, and adds one signed in here as a member at once", async () => {
    const calls = stubFetch(routes({
      "GET /api/queues/q1/members": { members: [], pending: [], github_logins: true },
      "PUT /api/queues/q1/members": [201, { member: { public_id: "p7", name: "Sam", role: "triage", maker: false, owner: false } }],
    }));
    const m = mount(Queues, {});
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Manage"));
    await settle();
    type(m.root.querySelector('input[name="person"]'), "@-nope");
    await settle();
    expect(([...m.root.querySelectorAll("button")].find(b => b.textContent === "Add member") as HTMLButtonElement).disabled).toBe(true);
    type(m.root.querySelector('input[name="person"]'), "@sam-lee");
    await settle();
    click([...m.root.querySelectorAll("button")].find(b => b.textContent === "Add @sam-lee"));
    await settle();
    expect(calls.find(c => c.method === "PUT")?.body).toEqual({ github_login: "sam-lee", role: "triage" });
    expect(m.root.querySelector(".part [role=status].hint")!.textContent).toBe("Added Sam (@sam-lee).");
    expect(document.activeElement).toBe(m.root.querySelector('input[name="person"]'));
  });

  it("offers New queue only where this browser may make one, and marks a queue it oversees without being a member", async () => {
    stubFetch(routes({
      "GET /api/viewers/me": { viewer: { public_id: "p5" }, queues: { member: 1, may_make: false } },
      "GET /api/queues": { queues: [{ ...QUEUE, member: false }] },
    }));
    const m = mount(Queues, {});
    await settle();
    expect([...m.root.querySelectorAll("button")].some(b => b.textContent === "New queue")).toBe(false);
    expect(m.root.querySelector(".qpolicy")!.textContent).toContain("An administrator makes new queues");
    expect(m.root.querySelector('[data-id="q1"] .qrow')!.textContent).toContain("Not a member");
  });
});
