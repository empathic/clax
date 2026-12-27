import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import { writable } from "svelte/store";
import PermissionsPanel from "./PermissionsPanel.svelte";
import { permissionsOpen } from "./more-menu.svelte";
import { settled } from "../test/settled";

let token: string | null = "tok";
vi.mock("../api", async orig => ({ ...(await orig<typeof import("../api")>()), getToken: () => Promise.resolve(token) }));

const ID = "7q3k9mzx2b4t";
const answer = (over: Record<string, unknown> = {}) => ({
  version: 3, declared: {}, in_force: { shell: {} },
  approved: { version: 3, capabilities: { shell: {} }, approved_at: "2026-10-01T00:00:00Z", by: "owner" },
  pending: null,
  net: { declared: ["api.example.com"], waiting: [], grants: [{ host: "api.example.com", granted_at: "2026-10-02T12:00:00Z" }], granted: true },
  sample: { granted: false, granted_at: null },
  db_read: [],
  ...over,
});

const mounted: object[] = [];
type Policy = { content_security_policy?: "self" | "unrestricted"; may_tag?: boolean; patch?: (body: unknown) => Response; titles?: Record<string, string>; shares?: Record<string, unknown> };
function setup(a: Record<string, unknown>, policy: Policy = {}) {
  const calls: { method: string; url: string; body?: unknown }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit = {}) => {
    const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    calls.push({ method: init.method ?? "GET", url, body });
    const listed = /^\/api\/artifacts\?artifact=(\w+)$/.exec(url);
    if (listed) return new Response(JSON.stringify({ artifacts: policy.titles?.[listed[1]] ? [{ id: listed[1], title: policy.titles[listed[1]] }] : [] }), { status: 200 });
    const read = /^\/api\/artifacts\/(\w+)$/.exec(url)?.[1];
    if (read && !init.method && read !== ID) {
      return policy.titles?.[read] ? new Response(JSON.stringify({ artifact: { title: policy.titles[read], capabilities_in_force: { frame: { share: policy.shares?.[read] ?? "*" } } }, versions: [] }))
        : new Response(JSON.stringify({ error: { code: "not_found", message: "no" } }), { status: 404 });
    }
    if (init.method === "PATCH") return policy.patch?.(body) ?? new Response(JSON.stringify({ artifact: { content_security_policy: (body as { content_security_policy: string }).content_security_policy } }), { status: 200 });
    return new Response(JSON.stringify(init.method === "DELETE" ? { withdrawn: true } : a), { status: 200 });
  }));
  const state = writable({ data: { artifact: { title: "Forecast", may_approve: true, pending_capabilities: a.pending ?? null, content_security_policy: policy.content_security_policy, may_tag: policy.may_tag } }, approving: false, policy: null as string | null });
  const ctl = {
    id: ID,
    state,
    host: { grantState: async () => null, revoke: async () => {} },
    approve: vi.fn(async () => {}), notNow: vi.fn(), showApproval: vi.fn(),
    policyChanged: vi.fn((p: string) => state.update(s => ({ ...s, policy: p }))),
  };
  const target = document.createElement("div");
  document.body.append(target);
  mounted.push(mount(PermissionsPanel, { target, props: { ctl: ctl as never } }));
  flushSync();
  return { ctl, calls };
}
afterEach(() => { for (const m of mounted.splice(0)) unmount(m); document.body.replaceChildren(); vi.unstubAllGlobals(); sessionStorage.clear(); token = "tok"; });
const button = (name: string) => [...document.querySelectorAll("button")].find(b => b.textContent === name);

describe("PermissionsPanel", () => {
  it("opens on the press, its rows' places a busy skeleton hidden from assistive technology until they are read", async () => {
    setup(answer());
    let release!: () => void;
    const held = new Promise<void>(r => { release = r; });
    const real = globalThis.fetch;
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => { await held; return real(url, init); }));
    permissionsOpen.current!();
    flushSync();
    const panel = document.querySelector<HTMLElement>(".perm-panel")!;
    expect(panel).not.toBeNull();
    expect(panel.getAttribute("aria-busy")).toBe("true");
    expect(panel.querySelector(".perm-sk")!.getAttribute("aria-hidden")).toBe("true");
    expect(panel.textContent).not.toContain("Loading");
    release();
    await vi.waitFor(() => expect(document.querySelector("[data-permission=net]")).not.toBeNull());
    expect(panel.querySelector(".perm-sk")).toBeNull();
    expect(panel.hasAttribute("aria-busy")).toBe(false);
  });

  it("a_member_without_the_owner_token_sees_grant_rows_without_revoke", async () => {
    token = null;
    setup(answer());
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-permission=net]")).not.toBeNull());
    expect(document.querySelector("[data-permission=net]")!.textContent).not.toContain("Revoke");
    // The approval's withdraw needs no token.
    expect(document.querySelector("[data-permission='approved:shell']")!.textContent).toContain("Revoke");
  });

  it("the_waiting_row_opens_the_approval_dialog", async () => {
    const pending = { version: 3, capabilities: ["shell"], hosts: [], declaration_sha256: "a".repeat(64) };
    const { ctl } = setup(answer({ pending, approved: null, in_force: {} }));
    permissionsOpen.current!();
    await vi.waitFor(() => expect(button("Review")).toBeDefined());
    button("Review")!.click();
    await vi.waitFor(() => expect(document.body.textContent).toContain("Let “Forecast” use these?"));
    expect(ctl.showApproval).toHaveBeenCalled();
  });

  it("withdraw_keeps_the_panel_open_and_reads_the_answer_again_with_no_reopen_flag", async () => {
    const { calls } = setup(answer());
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-permission='approved:shell']")).not.toBeNull());
    (document.querySelector("[data-permission='approved:shell'] button") as HTMLButtonElement).click();
    await vi.waitFor(() => expect(calls.some(c => c.method === "DELETE" && c.url === `/api/artifacts/${ID}/capability-approval/shell`)).toBe(true));
    // The page hears the withdrawal without a reload, so the panel stays and reads the answer again.
    await vi.waitFor(() => expect(calls.filter(c => c.method === "GET" && c.url === `/api/artifacts/${ID}/permissions`)).toHaveLength(2));
    expect(document.querySelector("[role=dialog]")).not.toBeNull();
    expect(sessionStorage.length).toBe(0);
  });

  it("names the claxen the page frames, waits to frame, and lets frame it by title, else by ID, and withdraws the framed ones", async () => {
    const [B, C, D] = ["8r4m0nay3c5v", "2b4t7q3k9mzx", "9mzx2b4t7q3k"];
    const pending = { version: 3, capabilities: [], hosts: [], frames: [C], declaration_sha256: "a".repeat(64) };
    const { calls } = setup(answer({
      pending, in_force: { frame: { sites: [B], share: [D] } }, net: { declared: [], waiting: [], grants: [], granted: false },
      approved: { version: 2, capabilities: { frame: { sites: [B] } }, approved_at: "2026-10-01T00:00:00Z", by: "owner" },
    }), { titles: { [B]: "Budget", [D]: "Dashboard" } });
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-permission='approved:frame']")).not.toBeNull());
    expect(document.querySelector("[data-permission='pending:frame']")!.textContent).toContain(`Other claxen (${C})`);
    expect(document.querySelector("[data-permission='approved:frame']")!.textContent).toContain(`Other claxen (“Budget” (${B}))Approved for v2`);
    expect(document.querySelector("[data-testid=frame-share]")!.textContent).toBe(`This clax's declaration lets these claxen show it inside their pages: “Dashboard” (${D}).`);
    (document.querySelector("[data-permission='approved:frame'] button") as HTMLButtonElement).click();
    await vi.waitFor(() => expect(calls.some(c => c.method === "DELETE" && c.url === `/api/artifacts/${ID}/capability-approval/frame`)).toBe(true));
  });

  it("says which framed claxen do not let the page show them, reading each once per opening of the panel and of its dialog", async () => {
    const [B, C, X] = ["8r4m0nay3c5v", "2b4t7q3k9mzx", "9mzx2b4t7q3k"];
    const pending = { version: 3, capabilities: [], hosts: [], frames: [C], declaration_sha256: "a".repeat(64) };
    const { ctl, calls } = setup(answer({
      pending, in_force: { frame: { sites: [B, X] } }, net: { declared: [], waiting: [], grants: [], granted: false },
      approved: { version: 2, capabilities: { frame: { sites: [B, X] } }, approved_at: "2026-10-01T00:00:00Z", by: "owner" },
    }), { titles: { [B]: "Budget", [C]: "Calendar" }, shares: { [B]: [C], [C]: [] } });
    const words = (name: string) => `${name} does not yet let this clax show it, so its frame stays blocked. To change that, its maker or their agent must publish it with this clax's ID in frame.share: ${ID}`;
    const reads = () => calls.filter(c => c.url === `/api/artifacts/${B}`).length;
    permissionsOpen.current!();
    // One it may not read (X) is not spoken of.
    await vi.waitFor(() => expect(document.querySelector("[data-permission='approved:frame'] [data-testid=frame-closed]")?.textContent).toBe(words(`“Budget” (${B})`)));
    expect(document.querySelector("[data-permission='pending:frame'] [data-testid=frame-closed]")).toBeNull();
    button("Review")!.click();
    flushSync();
    expect(document.querySelector(".approval-panel [data-testid=frame-closed]")!.textContent).toBe(words(`“Calendar” (${C})`));
    // Review reads the answer and each clax again.
    const answers = () => calls.filter(c => c.url === `/api/artifacts/${ID}/permissions`).length;
    await vi.waitFor(() => expect([answers(), reads()]).toEqual([2, 2]));
    // The answer read again while the panel is open reads no clax again; opened again, it does.
    const before = answers();
    ctl.state.update(s => ({ ...s, data: { artifact: { ...s.data.artifact, pending_capabilities: { ...pending, version: 4 } } } }));
    await vi.waitFor(() => expect(answers()).toBe(before + 1));
    expect(reads()).toBe(2);
    button("Close")!.click();
    flushSync();
    permissionsOpen.current!();
    await vi.waitFor(() => expect(reads()).toBe(3));
  });

  it("approves the declaration its own dialog shows, never the controller's newer list", async () => {
    const [B, C] = ["8r4m0nay3c5v", "2b4t7q3k9mzx"];
    const shown = { version: 3, capabilities: [], hosts: [], frames: [C], declaration_sha256: "a".repeat(64) };
    const { ctl } = setup(answer({ pending: shown, approved: null, in_force: {} }));
    // The controller's artifact state has since been read with B waiting too.
    ctl.state.update(s => ({ ...s, data: { artifact: { ...s.data.artifact, pending_capabilities: { ...shown, frames: [B, C] } } } }));
    permissionsOpen.current!();
    await vi.waitFor(() => expect(button("Review")).toBeDefined());
    button("Review")!.click();
    await vi.waitFor(() => expect(button("Approve")).toBeDefined());
    expect(document.querySelector(".approval-panel")!.textContent).toContain(`other claxen (${C})`);
    button("Approve")!.click();
    expect(ctl.approve).toHaveBeenCalledWith(shown);
  });

  it("closes its dialog back to the rows when a new read lengthens the list waiting under it, and approves nothing", async () => {
    const [B, C] = ["8r4m0nay3c5v", "2b4t7q3k9mzx"];
    const shown = { version: 3, capabilities: [], hosts: [], frames: [C], declaration_sha256: "a".repeat(64) };
    const a: Record<string, unknown> = answer({ pending: shown, approved: null, in_force: {} });
    const { ctl } = setup(a);
    permissionsOpen.current!();
    await vi.waitFor(() => expect(button("Review")).toBeDefined());
    button("Review")!.click();
    await vi.waitFor(() => expect(button("Approve")).toBeDefined());
    // A withdrawal elsewhere: same version and digest, B waits too; the panel reads its answer again.
    const longer = { ...shown, frames: [B, C] };
    a.pending = longer;
    ctl.state.update(s => ({ ...s, data: { artifact: { ...s.data.artifact, pending_capabilities: longer } } }));
    await vi.waitFor(() => expect(document.querySelector(".approval-panel")).toBeNull());
    expect(document.querySelector("[data-permission='pending:frame']")!.textContent).toContain(`Other claxen (${B}, ${C})`);
    expect(ctl.approve).not.toHaveBeenCalled();
  });

  it("draws only its latest read: an older answer that lands last is dropped", async () => {
    const [B, C] = ["8r4m0nay3c5v", "2b4t7q3k9mzx"];
    const older = answer({ pending: { version: 3, capabilities: [], hosts: [], frames: [C], declaration_sha256: "a".repeat(64) }, approved: null, in_force: {} });
    const newer = answer({ pending: { version: 3, capabilities: [], hosts: [], frames: [B, C], declaration_sha256: "a".repeat(64) }, approved: null, in_force: {} });
    const { ctl } = setup(older);
    let release!: () => void;
    const held = new Promise<void>(r => { release = r; });
    let reads = 0;
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.startsWith("/api/artifacts?artifact=")) return new Response(JSON.stringify({ artifacts: [] }));
      // The first read of the permissions answers last, with the older list.
      if (reads++ === 0) { await held; return new Response(JSON.stringify(older)); }
      return new Response(JSON.stringify(newer));
    }));
    permissionsOpen.current!();
    await vi.waitFor(() => expect(reads).toBe(1));
    ctl.state.update(s => ({ ...s, data: { artifact: { ...s.data.artifact, pending_capabilities: newer.pending } } }));
    await vi.waitFor(() => expect(document.querySelector("[data-permission='pending:frame']")?.textContent).toContain(`Other claxen (${B}, ${C})`));
    release();
    // The older read lands; it must not replace the rows.
    await settled();
    expect(document.querySelector("[data-permission='pending:frame']")!.textContent).toContain(`Other claxen (${B}, ${C})`);
  });

  it("says nothing of framing for a page that declares none", async () => {
    const { calls } = setup(answer());
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-permission=net]")).not.toBeNull());
    expect(document.querySelector("[data-testid=frame-share]")).toBeNull();
    expect(calls.some(c => c.url.includes("?artifact="))).toBe(false);
  });

  it("gives whoever administers it the Content Security Policy setting, which explains itself before it sends unrestricted, and returns to self at once", async () => {
    const { ctl, calls } = setup(answer(), { content_security_policy: "self", may_tag: true });
    permissionsOpen.current!("policy");
    const box = await vi.waitFor(() => { const b = document.querySelector<HTMLButtonElement>("button[name=content_security_policy]"); expect(b).not.toBeNull(); return b!; });
    // Opened from the blocked notice, the setting has focus.
    await vi.waitFor(() => expect(document.activeElement).toBe(box));
    expect(document.querySelector("button[name=content_security_policy]")!.textContent).toBe("Serve without Clax's Content Security Policy…");
    expect(document.querySelector(".policy")!.textContent).toContain("Held to its own site: its pages load and connect to it alone.");
    const patches = () => calls.filter(c => c.method === "PATCH");
    flushSync(() => box.click());
    const ask = await vi.waitFor(() => { const a = document.querySelector("[data-testid=csp-confirm]"); expect(a).not.toBeNull(); return a!; });
    expect(ask.textContent).toContain("Clax then sends no Content-Security-Policy holding its pages to their own site: they may load code from, and send anything they can read to, any site.");
    expect(document.querySelector("button[name=content_security_policy]")!.textContent).toBe("Serve without Clax's Content Security Policy…");
    expect(patches()).toEqual([]);
    flushSync(() => button("Confirm")!.click());
    await vi.waitFor(() => expect(ctl.policyChanged).toHaveBeenCalledWith("unrestricted"));
    expect(patches()).toEqual([{ method: "PATCH", url: `/api/artifacts/${ID}`, body: { content_security_policy: "unrestricted" } }]);
    await vi.waitFor(() => expect(document.querySelector("[data-testid=csp-note]")?.textContent).toBe("Served without Clax's Content Security Policy: its pages load and send where they choose."));
    expect(document.querySelector("button[name=content_security_policy]")!.textContent).toBe("Restore Clax's Content Security Policy");
    flushSync(() => box.click());
    await vi.waitFor(() => expect(ctl.policyChanged).toHaveBeenCalledWith("self"));
    expect(document.querySelector("[data-testid=csp-confirm]")).toBeNull();
    expect(patches()[1]).toEqual({ method: "PATCH", url: `/api/artifacts/${ID}`, body: { content_security_policy: "self" } });
  });

  it("says why a change of the Content Security Policy did not take, and leaves the setting as the daemon holds it", async () => {
    const refused = () => new Response(JSON.stringify({ error: { code: "admin_only", message: "only the page's maker sets its site's Content Security Policy" } }), { status: 403 });
    const { ctl } = setup(answer(), { content_security_policy: "self", may_tag: true, patch: refused });
    permissionsOpen.current!();
    const box = await vi.waitFor(() => { const b = document.querySelector<HTMLButtonElement>("button[name=content_security_policy]"); expect(b).not.toBeNull(); return b!; });
    flushSync(() => box.click());
    await vi.waitFor(() => expect(button("Confirm")).toBeDefined());
    flushSync(() => button("Confirm")!.click());
    await vi.waitFor(() => expect(document.querySelector("[role=alert]")?.textContent).toBe("Could not change the Content Security Policy: only the page's maker sets its site's Content Security Policy"));
    expect(document.querySelector("button[name=content_security_policy]")!.textContent).toBe("Serve without Clax's Content Security Policy…");
    expect(ctl.policyChanged).not.toHaveBeenCalled();
  });

  it("shows anyone who does not administer it no control: a line while it is unrestricted, nothing while it is self", async () => {
    setup(answer(), { content_security_policy: "unrestricted", may_tag: false });
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-testid=csp-note]")?.textContent).toBe("Served without Clax's Content Security Policy: its pages load and send where they choose."));
    expect(document.querySelector("button[name=content_security_policy]")).toBeNull();
    for (const m of mounted.splice(0)) unmount(m);
    document.body.replaceChildren();
    setup(answer(), { content_security_policy: "self", may_tag: false });
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-permission=net]")).not.toBeNull());
    expect(document.querySelector(".policy")).toBeNull();
    // A daemon that says nothing of it shows nothing of it.
    for (const m of mounted.splice(0)) unmount(m);
    document.body.replaceChildren();
    setup(answer(), { may_tag: true });
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-permission=net]")).not.toBeNull());
    expect(document.querySelector(".policy")).toBeNull();
  });
});
