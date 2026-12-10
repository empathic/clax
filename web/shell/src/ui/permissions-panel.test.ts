import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import { writable } from "svelte/store";
import PermissionsPanel from "./PermissionsPanel.svelte";
import { permissionsOpen } from "./more-menu.svelte";
import type { PackApprovalsView } from "../caps/pack-approval";
import { HASH1, HASH2, approval, packView, packsAnswer } from "../test/packs";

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
type Policy = { content_security_policy?: "self" | "unrestricted"; may_tag?: boolean; patch?: (body: unknown) => Response; packs?: PackApprovalsView[] };
function setup(a: Record<string, unknown>, policy: Policy = {}) {
  let packReads = 0;
  const calls: { method: string; url: string; body?: unknown }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit = {}) => {
    const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    calls.push({ method: init.method ?? "GET", url, body });
    if (url.endsWith("/pack-approvals") && policy.packs) return new Response(JSON.stringify(policy.packs[Math.min(packReads++, policy.packs.length - 1)]));
    if (url.includes("/pack-approvals/")) return new Response(JSON.stringify(init.method === "DELETE" ? { withdrawn: [HASH1] } : { state: "in_force" }));
    if (init.method === "PATCH") return policy.patch?.(body) ?? new Response(JSON.stringify({ artifact: { content_security_policy: (body as { content_security_policy: string }).content_security_policy } }), { status: 200 });
    return new Response(JSON.stringify(init.method === "DELETE" ? { withdrawn: true } : a), { status: 200 });
  }));
  const files = policy.packs ? { "index.html": {}, "packs/board/pack.json": {} } : { "index.html": {} };
  const state = writable({ data: { artifact: { title: "Forecast", current_version: 4, may_approve: true, pending_capabilities: a.pending ?? null, content_security_policy: policy.content_security_policy, may_tag: policy.may_tag }, versions: [{ n: 4, files }] }, approving: false, policy: null as string | null, permissionsSeen: 0 });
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

  it("withdraw_sets_the_reopen_flag_and_the_panel_reopens_on_the_next_mount", async () => {
    const { calls } = setup(answer());
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-permission='approved:shell']")).not.toBeNull());
    (document.querySelector("[data-permission='approved:shell'] button") as HTMLButtonElement).click();
    await vi.waitFor(() => expect(calls.some(c => c.method === "DELETE" && c.url === `/api/artifacts/${ID}/capability-approval/shell`)).toBe(true));
    expect(sessionStorage.getItem(`clax.permissions.reopen:${ID}`)).toBe("1");
    for (const m of mounted.splice(0)) unmount(m);
    document.body.replaceChildren();
    setup(answer());
    await vi.waitFor(() => expect(document.querySelector("[role=dialog]")).not.toBeNull());
    expect(sessionStorage.getItem(`clax.permissions.reopen:${ID}`)).toBeNull();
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

  it("lists each pack the current version carries with its state in plain words, and the earlier hashes that still serve runs", async () => {
    const packs = packsAnswer([
      packView({ hash: HASH2, state: "in_force", in_force: HASH2, approvals: [approval({ hash: HASH1 }), approval({ hash: HASH2, version: 4 })] }),
      packView({ name: "notes", state: "withdrawn", approvals: [approval({ name: "notes", withdrawn_at: "2026-11-21T00:00:00Z" })] }),
      packView({ name: "tasks" }),
    ]);
    setup(answer(), { packs: [packs] });
    permissionsOpen.current!();
    const board = await vi.waitFor(() => { const r = document.querySelector("[data-permission='pack:board']"); expect(r).not.toBeNull(); return r!; });
    expect(board.textContent).toContain("ClaxBot pack “board”");
    expect(board.textContent).toContain("In force");
    expect(board.textContent).toContain(`An earlier hash (sha256:${"1".repeat(12)}, approved for v3) still serves runs that started on it, until they end; no new run uses it.`);
    expect([...board.querySelectorAll("button")].map(b => b.textContent)).toEqual(["Withdraw…"]);
    const notes = document.querySelector("[data-permission='pack:notes']")!;
    expect(notes.textContent).toContain("Withdrawn: its calls are refused");
    expect([...notes.querySelectorAll("button")].map(b => b.textContent)).toEqual(["Review"]);
    const tasks = document.querySelector("[data-permission='pack:tasks']")!;
    expect(tasks.textContent).toContain("Waiting for approval");
    expect([...tasks.querySelectorAll("button")].map(b => b.textContent)).toEqual(["Review"]);
  });

  it("withdraw asks first, says what it does to runs in flight, and withdraws only once confirmed", async () => {
    const inForce = packsAnswer([packView({ state: "in_force", in_force: HASH1, approvals: [approval()] })]);
    const after = packsAnswer([packView({ state: "withdrawn", approvals: [approval({ withdrawn_at: "2026-11-22T00:00:00Z" })] })]);
    const { calls } = setup(answer(), { packs: [inForce, after] });
    permissionsOpen.current!();
    const withdraw = await vi.waitFor(() => { const b = button("Withdraw…"); expect(b).toBeDefined(); return b!; });
    flushSync(() => withdraw.click());
    const ask = document.querySelector("[data-testid=pack-withdraw-confirm]")!;
    expect(ask.textContent).toContain("runs already started on it are refused at their next call to it");
    expect(document.activeElement).toBe(button("Cancel"));
    // Cancel withdraws nothing; Escape inside the question cancels it, not the panel.
    flushSync(() => button("Cancel")!.click());
    expect(document.querySelector("[data-testid=pack-withdraw-confirm]")).toBeNull();
    flushSync(() => button("Withdraw…")!.click());
    flushSync(() => document.querySelector("[role=dialog]")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(document.querySelector("[data-testid=pack-withdraw-confirm]")).toBeNull();
    expect(document.querySelector("[role=dialog]")).not.toBeNull();
    expect(calls.some(c => c.method === "DELETE")).toBe(false);
    flushSync(() => button("Withdraw…")!.click());
    flushSync(() => button("Withdraw")!.click());
    await vi.waitFor(() => expect(document.querySelector("[data-permission='pack:board']")!.textContent).toContain("Withdrawn: its calls are refused"));
    expect(calls.filter(c => c.method === "DELETE").map(c => c.url)).toEqual([`/api/artifacts/${ID}/pack-approvals/board`]);
  });

  it("Review opens the pack's dialog, whose Approve sends the version and hash shown", async () => {
    const { calls } = setup(answer(), { packs: [packsAnswer(), packsAnswer([packView({ state: "in_force", in_force: HASH1 })])] });
    permissionsOpen.current!();
    const review = await vi.waitFor(() => { const b = document.querySelector<HTMLButtonElement>("[data-permission='pack:board'] button"); expect(b?.textContent).toBe("Review"); return b!; });
    flushSync(() => review.click());
    const dialog = await vi.waitFor(() => { const d = document.querySelector("[data-pack=board]"); expect(d).not.toBeNull(); return d!; });
    flushSync(() => [...dialog.querySelectorAll("button")].find(b => b.textContent === "Approve")!.click());
    await vi.waitFor(() => expect(document.querySelector("[data-pack=board]")).toBeNull());
    expect(calls.filter(c => c.method === "PUT")).toEqual([{ method: "PUT", url: `/api/artifacts/${ID}/pack-approvals/board`, body: { version: 4, hash: HASH1, thread_ops: ["board.cards"] } }]);
  });

  it("reads no packs for a version that carries none", async () => {
    const { calls } = setup(answer());
    permissionsOpen.current!();
    await vi.waitFor(() => expect(document.querySelector("[data-permission=net]")).not.toBeNull());
    expect(calls.some(c => c.url.includes("pack-approvals"))).toBe(false);
  });
});
