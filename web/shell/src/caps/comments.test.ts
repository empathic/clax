import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ShellToBridge } from "../../../bridge/src/protocol";
import type { Thread } from "../threads";
import type { Working } from "../view/working-model";
import { forgetBudgets } from "./budget";
import { REFUSED_RATE, REFUSED_REPORT_MIN_MS, WRITE_RATE, cleanLabel, commentsHandler, pageAnchor, textProblem } from "./comments";
import { forgetGestures, noteShellInput, notePointerAt, notePointerOver } from "./gesture";
import { Grants } from "./grants";
import type { CapEnv, CommentsUi } from "./host";

const T = (id: string, anchor: Partial<Thread["anchor"]> = {}, more: Partial<Thread> = {}): Thread => ({
  id, artifact_id: "7q3k9mzx2b4t", version_n: 1, status: "open", sent_to_agent: false, has_clip: false, clip_url: null,
  created_at: "x", resolved_at: null, resolved_by: null, feedback_state: null,
  comments: [{ id: `${id}c`, thread_id: id, author_kind: "viewer", author_name: "Alex", via_harness: null, body: "b", created_at: "x" }],
  anchor: { kind: "element", selector: "body > h2", quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html", ...anchor },
  ...more,
});

/** A viewer gesture in the content frame (activation, the pointer moved onto
 * `iframe.frame` and focus into it), or none: activation given to a shell
 * control under the pointer. */
const frame = document.createElement("iframe");
frame.className = "frame";
const control = document.createElement("button");
document.body.append(frame, control);
/** The shell's clock (`performance.now`, spied in `beforeEach`): a gesture
 * comes `quiet` enough after any shell input for the strict tier unless told
 * otherwise. */
let clock = 0;
const gesture = (on: boolean, quiet = true) => {
  Object.defineProperty(navigator, "userActivation", { value: { isActive: true }, configurable: true });
  if (on && quiet) clock += 10_000;
  // The pointer really moves from the shell onto the frame (from (900, 10) to (100, 100)).
  if (on) { control.focus(); notePointerOver(control, 900, 10); notePointerAt(900, 10); notePointerOver(frame, 100, 100); frame.focus(); } else { notePointerOver(control, 900, 10); notePointerAt(900, 10); control.focus(); noteShellInput(); }
};

let workingList: Working[] = [];

function setup(declared: Record<string, unknown>, answer: "allow" | "deny" | "dismiss" = "allow", extra: Partial<CapEnv> = {}) {
  const posted: ShellToBridge[] = [];
  const state = { mode: false, composing: false, threads: [T("01J9A"), T("01J9B", { kind: "custom", selector: null, custom_name: "shape-1" }), T("01J9D", { file: "notes.html" })], selected: null as string | null, busy: false };
  const ui: Required<CommentsUi> = {
    openComposer: vi.fn(() => true), upsert: vi.fn(), remove: vi.fn(), setCustom: vi.fn(), place: vi.fn(), select: vi.fn(), exitMode: vi.fn(),
    state: () => state, dismiss: vi.fn(() => true), attachClip: vi.fn(), enterMode: vi.fn(() => { state.mode = true; }),
  };
  const prompt = vi.fn(async () => answer);
  const env = { aid: "7q3k9mzx2b4t", version: 1, token: "t", declared, prompt, post: (m: ShellToBridge) => posted.push(m), comments: ui, page: () => "index.html", working: () => workingList, ...extra } as unknown as CapEnv;
  const grants = new Grants("k", null, declared as never, true, prompt);
  return { h: commentsHandler(env, grants), ui, posted, prompt, state };
}

type Fetch = ReturnType<typeof vi.fn>;
/** A daemon answering every request with thread `t` (created or changed). */
function daemon(t: Thread = T("01J9C")) {
  const f = vi.fn(async (_url: string, _init?: RequestInit) => new Response(JSON.stringify({ thread: t, comment: { id: "cm" } }), { status: 201 }));
  vi.stubGlobal("fetch", f);
  return f;
}
const lastUrl = () => (fetch as unknown as Fetch).mock.calls.at(-1)![0] as string;
const threadsPushed = (posted: ShellToBridge[]) => posted.filter(m => m.type === "clax:event" && m.topic === "threads") as unknown as { data: { list: { id: string; anchor: string }[] } }[];

describe("comments in the shell", () => {
  beforeEach(() => { vi.spyOn(performance, "now").mockImplementation(() => clock); gesture(true); workingList = []; });
  afterEach(() => {
    vi.unstubAllGlobals();
    sessionStorage.clear();
    forgetBudgets();
    delete (navigator as unknown as { userActivation?: unknown }).userActivation;
    forgetGestures();
  });

  const rec = (over: Partial<Working> = {}): Working => ({ key: "k", agent: "a_x", harness: "codex", message: "Chart", thread_ids: [], started_at: "2026-09-30T10:00:00.000Z", last_heartbeat: "2026-09-30T10:00:00.000Z", ...over });

  it("working() names only this document's own threads, by handle", async () => {
    const { h, posted } = setup({ comments: {} });
    daemon(T("01J9C"));
    const created = await h.call("create", [{ anchor: T("x").anchor, text: "hi", version: 1 }]) as { threadId: string };
    workingList = [rec({ thread_ids: ["01J9C", "01J9Z"] })];
    const s = await h.call("working", []);
    expect(s).toEqual({ working: true, agents: [{ harness: "codex", label: "Codex", message: "Chart", since: "2026-09-30T10:00:00.000Z", threads: [created.threadId], otherThreads: 1 }] });
    expect(JSON.stringify(s)).not.toContain("01J9C");
    expect(JSON.stringify(s)).not.toContain("\"k\"");
    expect(posted.filter(m => m.type === "clax:event" && m.topic === "working")).toEqual([]);
  });

  it("pushes working state to a watching page on every working event, until it stops watching", async () => {
    const { h, posted } = setup({ comments: {} });
    const pushes = () => posted.filter(m => m.type === "clax:event" && m.topic === "working") as unknown as { data: { working: boolean } }[];
    await h.call("watchWorking", []);
    expect(pushes().at(-1)!.data).toEqual({ working: false, agents: [] });
    workingList = [rec({ harness: "pi", message: null })];
    h.onEvent!({ type: "working", artifact_id: "7q3k9mzx2b4t", working: workingList });
    expect(pushes().at(-1)!.data.working).toBe(true);
    await h.call("unwatchWorking", []);
    const n = pushes().length;
    h.onEvent!({ type: "working", artifact_id: "7q3k9mzx2b4t", working: [] });
    expect(pushes().length).toBe(n);
  });

  it("answers working() under the composer-only form, without consent or gesture", async () => {
    const { h, prompt } = setup({ comments: { composer_only: true } });
    gesture(false);
    expect(await h.call("working", [])).toEqual({ working: false, agents: [] });
    expect(prompt).not.toHaveBeenCalled();
  });

  it("text rule", () => {
    expect(textProblem("ok\n\tfine")).toBeNull();
    for (const bad of ["", "   ", "a\u0000", "é".repeat(2049), 5]) expect(textProblem(bad), String(bad)).not.toBeNull();
  });

  it("openComposer needs no consent, only the viewer's gesture, and is rate limited", async () => {
    const { h, ui, prompt } = setup({ comments: { composer_only: true } });
    const d = { anchor: T("x").anchor, version: 1 };
    gesture(false);
    expect(await h.call("openComposer", [d])).toEqual({ opened: false });
    gesture(true);
    for (let i = 0; i < 5; i++) expect(await h.call("openComposer", [d])).toEqual({ opened: true });
    await expect(h.call("openComposer", [d])).rejects.toMatchObject({ code: "rate_limited" });
    expect(prompt).not.toHaveBeenCalled();
    expect(ui.openComposer).toHaveBeenCalledTimes(5);
  });

  it("a spectator's page opens no composer and writes nothing: unavailable, without a request", async () => {
    // Beyond the live seats (spec 2026-10-11-clax-dev-hosted-design §16.1).
    let spectating = true;
    const f = daemon();
    const { h, ui } = setup({ comments: {} }, "allow", { spectating: () => spectating });
    gesture(true);
    const d = { anchor: T("x").anchor, version: 1 };
    await expect(h.call("openComposer", [d])).rejects.toMatchObject({ code: "unavailable", message: expect.stringContaining("join live") });
    await expect(h.call("create", [{ anchor: T("x").anchor, text: "hi" }])).rejects.toMatchObject({ code: "unavailable" });
    expect(ui.openComposer).not.toHaveBeenCalled();
    expect(f).not.toHaveBeenCalled();
    spectating = false;
    expect(await h.call("openComposer", [d])).toEqual({ opened: true });
  });

  it("a write the daemon refuses a spectator is unavailable, not forbidden", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "spectator", message: "Lots of people are here" } }), { status: 403 })));
    const { h } = setup({ comments: {} });
    gesture(true);
    await expect(h.call("create", [{ anchor: T("x").anchor, text: "hi" }])).rejects.toMatchObject({ code: "unavailable", message: expect.stringContaining("Lots of people are here") });
  });

  it("a reply the daemon refuses a spectator is unavailable, not forbidden", async () => {
    daemon();
    const { h } = setup({ comments: {} });
    const { threadId } = (await h.call("create", [{ anchor: T("x").anchor, text: "hi" }])) as { threadId: string };
    // The seat is lost between the create and the reply.
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "spectator", message: "Lots of people are here" } }), { status: 403 })));
    gesture(true);
    await expect(h.call("reply", [threadId, "more"])).rejects.toMatchObject({ code: "unavailable", message: expect.stringContaining("Lots of people are here") });
  });

  it("while comments are off the page opens no composer and posts nothing, and still resolves", async () => {
    // The artifact's Comments switch (spec 2026-10-21-app-push-pull §5.6).
    daemon();
    let off = false;
    const { h, ui } = setup({ comments: {} }, "allow", { commentsOff: () => off });
    const { threadId } = (await h.call("create", [{ anchor: T("x").anchor, text: "hi" }])) as { threadId: string };
    const f = daemon();
    off = true;
    gesture(true);
    const d = { anchor: T("x").anchor, version: 1 };
    await expect(h.call("openComposer", [d])).rejects.toMatchObject({ code: "unavailable", message: "Comments are off for this page" });
    await expect(h.call("create", [{ anchor: T("x").anchor, text: "hi" }])).rejects.toMatchObject({ code: "unavailable", message: "Comments are off for this page" });
    await expect(h.call("reply", [threadId, "more"])).rejects.toMatchObject({ code: "unavailable", message: "Comments are off for this page" });
    expect(ui.openComposer).not.toHaveBeenCalled();
    expect(f).not.toHaveBeenCalled();
    await h.call("resolve", [threadId, true]);
    expect(f).toHaveBeenCalled();
  });

  it("a comment the daemon refuses comments_off is unavailable, not forbidden", async () => {
    daemon();
    const { h } = setup({ comments: {} });
    const { threadId } = (await h.call("create", [{ anchor: T("x").anchor, text: "hi" }])) as { threadId: string };
    // The owner turns comments off between the create and the next writes.
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "comments_off", message: "comments are off on this artifact" } }), { status: 403 })));
    gesture(true);
    await expect(h.call("create", [{ anchor: T("x").anchor, text: "hi" }])).rejects.toMatchObject({ code: "unavailable", message: "Comments are off for this page" });
    await expect(h.call("reply", [threadId, "more"])).rejects.toMatchObject({ code: "unavailable", message: "Comments are off for this page" });
  });

  it("activation the viewer gave the shell is no gesture, and polling without one is cut off", async () => {
    const { h, ui, prompt } = setup({ comments: {} });
    const d = { anchor: T("x").anchor, version: 1 };
    // The viewer is typing in the shell (a reply, the consent dialog).
    gesture(false);
    expect(await h.call("openComposer", [d])).toEqual({ opened: false });
    // Focus in the frame, but the latest input went to the shell.
    frame.focus();
    noteShellInput();
    expect(await h.call("openComposer", [d])).toEqual({ opened: false });
    for (let i = 2; i < REFUSED_RATE.n; i++) await h.call("sendToClaude", [{ anchor: T("x").anchor, text: "x" }]).catch(() => {});
    await expect(h.call("openComposer", [d])).rejects.toMatchObject({ code: "rate_limited" });
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "x" }])).rejects.toMatchObject({ code: "rate_limited" });
    expect(ui.openComposer).not.toHaveBeenCalled();
    expect(prompt).not.toHaveBeenCalled();
    // A click in the frame is a gesture again.
    gesture(true);
    expect(await h.call("openComposer", [d])).toEqual({ opened: true });
  });

  it("write verbs ask once, post as written by the page, and answer opaque handles", async () => {
    const f = daemon();
    const { h, prompt, ui } = setup({ comments: {} });
    const r = (await h.call("create", [{ anchor: T("x").anchor, text: "hi @agent", version: 1 }])) as { threadId: string; commentId: string };
    expect(r.threadId).toMatch(/^t_[0-9a-f]{24}$/);
    expect(r.commentId).toMatch(/^c_[0-9a-f]{24}$/);
    const form = f.mock.calls[0][1]!.body as FormData;
    expect([form.get("via_page"), form.get("body")]).toEqual(["true", "hi @agent"]);
    const again = (await h.call("create", [{ anchor: T("x").anchor, text: "again", version: 1 }])) as { threadId: string };
    expect(again.threadId).not.toBe(r.threadId);
    expect(prompt).toHaveBeenCalledTimes(1);
    expect(ui.upsert).toHaveBeenCalledTimes(2);
    expect(await h.call("reply", [r.threadId, "more"])).toMatchObject({ commentId: expect.stringMatching(/^c_/) });
    expect(lastUrl()).toBe("/api/artifacts/7q3k9mzx2b4t/threads/01J9C/comments");
    expect(JSON.parse(f.mock.calls.at(-1)![1]!.body as string)).toEqual({ body: "more", via_page: true });
    expect(await h.call("resolve", [r.threadId, false])).toBeUndefined();
    expect(lastUrl()).toBe("/api/artifacts/7q3k9mzx2b4t/threads/01J9C/reopen");
    expect(await h.call("delete", [r.threadId])).toBeUndefined();
    expect(f.mock.calls.at(-1)![1]).toMatchObject({ method: "DELETE" });
    expect(ui.remove).toHaveBeenCalledWith("01J9C");
    await expect(h.call("delete", [r.threadId])).rejects.toMatchObject({ code: "not_found" });
    expect(prompt).toHaveBeenCalledTimes(1);
    const only = setup({ comments: { composer_only: true } });
    await expect(only.h.call("create", [{ anchor: T("x").anchor, text: "hi", version: 1 }])).rejects.toMatchObject({ code: "not_granted" });
    expect(await only.h.call("canSendToClaude", [])).toBe("off");
  });

  it("write verbs act only on threads this page created in this document", async () => {
    const f = daemon();
    const { h, posted, state } = setup({ comments: { customAnchors: true } });
    await h.call("register", []);
    state.mode = true;
    h.uiChanged!();
    const pushed = threadsPushed(posted).at(-1)!.data.list[0].id;
    // Store IDs (what a page could glean from anywhere), list handles, and guesses.
    for (const id of ["01J9A", "01J9B", pushed, "t_000000000000000000000000"]) {
      await expect(h.call("reply", [id, "hi"]), id).rejects.toMatchObject({ code: "not_found" });
      await expect(h.call("resolve", [id, true]), id).rejects.toMatchObject({ code: "not_found" });
      await expect(h.call("delete", [id]), id).rejects.toMatchObject({ code: "not_found" });
      await expect(h.call("sendToClaude", [{ threadId: id, text: "hi" }]), id).rejects.toMatchObject({ code: "not_found" });
    }
    expect(f).not.toHaveBeenCalled();
    const { threadId } = (await h.call("create", [{ anchor: T("x").anchor, text: "mine" }])) as { threadId: string };
    await h.call("resolve", [threadId, true]);
    expect(lastUrl()).toBe("/api/artifacts/7q3k9mzx2b4t/threads/01J9C/resolve");
    // A new document in the frame starts with no threads of its own.
    h.reset!();
    const calls = f.mock.calls.length;
    await expect(h.call("delete", [threadId])).rejects.toMatchObject({ code: "not_found" });
    expect(f.mock.calls).toHaveLength(calls);
  });

  it("every write as the viewer needs the strict gesture: create, reply, resolve and delete", async () => {
    const f = daemon(T("01J9C", {}, { sent_to_agent: true }));
    const { h, state } = setup({ comments: {} });
    const { threadId } = (await h.call("create", [{ anchor: T("x").anchor, text: "hi" }])) as { threadId: string };
    state.threads = [T("01J9C", {}, { sent_to_agent: true })];
    gesture(false);
    const calls = f.mock.calls.length;
    await expect(h.call("create", [{ anchor: T("x").anchor, text: "again" }])).rejects.toMatchObject({ code: "unavailable" });
    await expect(h.call("reply", [threadId, "more"])).rejects.toMatchObject({ code: "unavailable" });
    await expect(h.call("resolve", [threadId, true])).rejects.toMatchObject({ code: "unavailable" });
    await expect(h.call("delete", [threadId])).rejects.toMatchObject({ code: "unavailable" });
    state.threads = [T("01J9C")];
    await expect(h.call("reply", [threadId, "plain"])).rejects.toMatchObject({ code: "unavailable" });
    expect(f.mock.calls).toHaveLength(calls);
    gesture(true, false);
    await expect(h.call("create", [{ anchor: T("x").anchor, text: "soon" }])).rejects.toMatchObject({ code: "shell_input_recent" });
    await expect(h.call("resolve", [threadId, true])).rejects.toMatchObject({ code: "shell_input_recent" });
    expect(f.mock.calls).toHaveLength(calls);
    gesture(true);
    expect(await h.call("reply", [threadId, "plain"])).toMatchObject({ commentId: expect.any(String) });
    state.threads = [T("01J9C", {}, { sent_to_agent: true })];
    // Within the quiet time after shell input: the viewer can click again.
    gesture(false);
    gesture(true, false);
    await expect(h.call("reply", [threadId, "soon"])).rejects.toMatchObject({ code: "shell_input_recent" });
    gesture(true);
    expect(await h.call("reply", [threadId, "now"])).toMatchObject({ commentId: expect.any(String) });
  });

  it("a denial is forbidden and a dismissal consent_required, without asking again", async () => {
    const denied = setup({ comments: {} }, "deny");
    await expect(denied.h.call("create", [{ anchor: T("x").anchor, text: "hi", version: 1 }])).rejects.toMatchObject({ code: "forbidden" });
    await expect(denied.h.call("create", [{ anchor: T("x").anchor, text: "again", version: 1 }])).rejects.toMatchObject({ code: "forbidden" });
    expect(denied.prompt).toHaveBeenCalledTimes(1);
    const dismissed = setup({ comments: {} }, "dismiss");
    await expect(dismissed.h.call("create", [{ anchor: T("x").anchor, text: "hi", version: 1 }])).rejects.toMatchObject({ code: "consent_required" });
  });

  it("canSendToClaude is cached until an event may mean the sessions changed; sendToClaude needs a gesture and posts then sends", async () => {
    const urls: string[] = [];
    const sent: (Record<string, string> | undefined)[] = [];
    let live = false;
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      urls.push(url);
      if (url.endsWith("/send")) sent.push(init?.headers as Record<string, string> | undefined);
      if (url === "/api/artifacts/7q3k9mzx2b4t") return new Response(JSON.stringify({ artifact: { id: "7q3k9mzx2b4t", owner_live: live }, versions: [] }));
      return new Response(JSON.stringify({ thread: T("01J9C") }), { status: 201 });
    }));
    const { h } = setup({ comments: {} });
    const lookups = () => urls.filter(u => u === "/api/artifacts/7q3k9mzx2b4t").length;
    expect(await h.call("canSendToClaude", [])).toBe("no_session");
    live = true;
    expect(await h.call("canSendToClaude", [])).toBe("no_session");
    expect(lookups()).toBe(1);
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "please" }])).rejects.toMatchObject({ code: "claude_unavailable" });
    expect(urls.some(u => u.endsWith("/threads"))).toBe(false);
    h.onEvent!({ type: "feedback_state", artifact_id: "7q3k9mzx2b4t", thread_id: "x", state: "agent_ended", tier: null, since: "s", resends: 0, exhausted: false });
    expect(await h.call("canSendToClaude", [])).toBe("available");
    expect(lookups()).toBe(2);
    gesture(false);
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "please" }])).rejects.toMatchObject({ code: "claude_unavailable" });
    expect(urls.some(u => u.endsWith("/threads"))).toBe(false);
    gesture(true, false);
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "please" }])).rejects.toMatchObject({ code: "shell_input_recent" });
    expect(urls.some(u => u.endsWith("/threads"))).toBe(false);
    gesture(true);
    const r = (await h.call("sendToClaude", [{ anchor: T("x").anchor, text: "please" }])) as { threadId: string };
    expect(r.threadId).toMatch(/^t_/);
    expect(urls.at(-1)).toBe("/api/artifacts/7q3k9mzx2b4t/threads/01J9C/send");
    // The send is the page's: its approval request names the page.
    expect(sent.at(-1)?.["x-clax-via"]).toBe("page");
  });

  it("canSendToClaude reads can_send_to_agent with fallback to owner_live and refreshes on agents event", async () => {
    let artifact: Record<string, unknown> = { id: "7q3k9mzx2b4t", owner_live: false, can_send_to_agent: true };
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url === "/api/artifacts/7q3k9mzx2b4t") return new Response(JSON.stringify({ artifact, versions: [] }));
      return new Response(JSON.stringify({ thread: T("01J9C") }), { status: 201 });
    }));
    const { h } = setup({ comments: {} });
    // Watching session armed while owner is dead -> available.
    expect(await h.call("canSendToClaude", [])).toBe("available");
    // Owner live but replies disarmed -> no_session once agents event invalidates cache.
    artifact = { id: "7q3k9mzx2b4t", owner_live: true, can_send_to_agent: false };
    h.onEvent!({ type: "agents" });
    expect(await h.call("canSendToClaude", [])).toBe("no_session");
    // Older server omitting can_send_to_agent falls back to owner_live.
    artifact = { id: "7q3k9mzx2b4t", owner_live: true };
    h.onEvent!({ type: "version", artifact_id: "7q3k9mzx2b4t", n: 2 });
    expect(await h.call("canSendToClaude", [])).toBe("available");
  });

  it("gestured sendToClaude refusals report reason-only notices, throttled and never without a gesture", async () => {
    const reports: { url: string; body: string }[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/page-send-refused")) {
        reports.push({ url, body: String(init?.body ?? "") });
        return new Response(null, { status: 204 });
      }
      if (url === "/api/artifacts/7q3k9mzx2b4t") {
        return new Response(JSON.stringify({ artifact: { id: "7q3k9mzx2b4t", owner_live: false, can_send_to_agent: false }, versions: [] }));
      }
      return new Response(JSON.stringify({ thread: T("01J9C") }), { status: 201 });
    }));
    let commentsOff = false;
    const { h } = setup({ comments: {} }, "allow", { commentsOff: () => commentsOff });
    // Without a gesture: refused before checking canSend and never reported.
    gesture(false);
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "secret comment body" }])).rejects.toMatchObject({ code: "claude_unavailable" });
    expect(reports).toHaveLength(0);
    // With a viewer gesture: reports reason-only no_session (no text).
    gesture(true);
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "secret comment body" }])).rejects.toMatchObject({ code: "claude_unavailable" });
    expect(reports).toEqual([{ url: "/api/artifacts/7q3k9mzx2b4t/page-send-refused", body: JSON.stringify({ reason: "no_session" }) }]);
    expect(reports[0].body).not.toContain("secret");
    // Immediate repeat within throttle window is suppressed.
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "second" }])).rejects.toMatchObject({ code: "claude_unavailable" });
    expect(reports).toHaveLength(1);
    // Past the throttle window, a new gestured attempt reports again.
    clock += REFUSED_REPORT_MIN_MS;
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "third" }])).rejects.toMatchObject({ code: "claude_unavailable" });
    expect(reports).toHaveLength(2);
    // Distinct reason (comments_off) is not blocked by no_session's throttle.
    commentsOff = true;
    await expect(h.call("sendToClaude", [{ anchor: T("x").anchor, text: "off" }])).rejects.toMatchObject({ code: "unavailable" });
    expect(reports.at(-1)).toEqual({ url: "/api/artifacts/7q3k9mzx2b4t/page-send-refused", body: JSON.stringify({ reason: "comments_off" }) });
  });

  it("custom anchoring: register, thread handles, placement, reveal, release", async () => {
    const { h, ui, posted, state } = setup({ comments: { customAnchors: true } });
    await expect(setup({ comments: {} }).h.call("register", [])).rejects.toMatchObject({ code: "not_granted" });
    await h.call("register", []);
    expect(ui.setCustom).toHaveBeenCalledWith(true);
    state.mode = true;
    h.uiChanged!();
    const threads = threadsPushed(posted).at(-1)!;
    expect(threads.data.list.map(t => t.anchor)).toEqual(["body > h2", "shape-1"]);
    const handle = threads.data.list[1].id;
    expect(handle).not.toBe("01J9B");
    await h.call("placed", [{ [handle]: { x: 5, y: 6 } }]);
    expect(ui.place).toHaveBeenCalledWith({ "01J9B": { x: 5, y: 6, w: 0, h: 0 } });
    expect(h.reveal!("01J9B")).toBe(true);
    expect(posted.at(-1)).toMatchObject({ topic: "reveal", data: { id: handle } });
    await h.call("openThread", [handle]);
    expect(ui.select).toHaveBeenCalledWith("01J9B");
    await expect(h.call("register", [])).rejects.toMatchObject({ code: "invalid" });
    // Comment mode ends: the pins keep following the page's placements.
    state.mode = false;
    h.uiChanged!();
    await h.call("placed", [{ [handle]: { x: 5, y: 60 } }]);
    expect(ui.place).toHaveBeenLastCalledWith({ "01J9B": { x: 5, y: 60, w: 0, h: 0 } });
    await h.call("release", []);
    expect(ui.setCustom).toHaveBeenLastCalledWith(false);
    expect(h.reveal!("01J9B")).toBe(false);
  });

  it("compose is the viewer's click: it closes an open composer or card, starts the mode, and never stores the label", async () => {
    const { h, ui, posted, state } = setup({ comments: { customAnchors: true } });
    await h.call("register", []);
    gesture(false);
    expect(await h.call("compose", [{ anchor: "shape-2", dom: false, label: "Blue", version: 1 }])).toEqual({ opened: false });
    gesture(true);
    state.selected = "01J9A";
    expect(await h.call("compose", [{ anchor: "shape-2", dom: false, label: "Blue", version: 1 }])).toEqual({ opened: false });
    expect(ui.dismiss).toHaveBeenCalledTimes(1);
    expect(ui.openComposer).not.toHaveBeenCalled();
    state.selected = null;
    expect(await h.call("compose", [{ anchor: "shape-2", dom: false, label: "  Blue\n square ", version: 1 }])).toEqual({ opened: true });
    expect(ui.enterMode).toHaveBeenCalledTimes(1);
    const opened = (ui.openComposer as Fetch).mock.calls.at(-1)![0];
    expect(opened.anchor).toMatchObject({ kind: "custom", custom_name: "shape-2", quote: null, selector: null, file: "index.html" });
    expect(opened.label).toBe("Blue square");
    // A session the page started gets the mode, but no thread list.
    h.uiChanged!();
    expect(posted.filter(m => m.type === "clax:event" && m.topic === "mode").at(-1)).toMatchObject({ data: { on: true } });
    expect(threadsPushed(posted)).toHaveLength(0);
    state.composing = false;
    expect(await h.call("compose", [{ anchor: "body > h2", dom: true, label: "Title", version: 1 }])).toEqual({ opened: true });
    expect((ui.openComposer as Fetch).mock.calls.at(-1)![0].anchor).toMatchObject({ kind: "element", selector: "body > h2", quote: null });
  });

  it("compose with an area is gesture-checked before any clip, anchors the element, and takes its clip once by nonce", async () => {
    const { h, ui, state, posted } = setup({ comments: { customAnchors: true } });
    await h.call("register", []);
    state.mode = true;
    const areaCall = () => h.call("compose", [{ anchor: "body > main > h2", dom: true, area: true, clipPending: true, version: 1 }]) as Promise<{ opened: boolean; clipNonce?: string }>;
    gesture(false);
    expect(await areaCall()).toEqual({ opened: false });
    expect(ui.openComposer).not.toHaveBeenCalled();
    gesture(true);
    // Over an open composer or card an area opens (or moves) the composer instead of dismissing.
    state.composing = true;
    state.selected = "01J9A";
    const r = await areaCall();
    expect(r.opened).toBe(true);
    expect(r.clipNonce).toMatch(/^[0-9a-f]{24}$/);
    expect(ui.dismiss).not.toHaveBeenCalled();
    const [d, opts] = (ui.openComposer as Fetch).mock.calls.at(-1)!;
    // The page's geometry is unknown: the element, not an area, is stored.
    expect(d.anchor).toMatchObject({ kind: "element", selector: "body > main > h2", quote: null, file: "index.html" });
    expect(d.anchor.area).toBeUndefined();
    expect(d).toMatchObject({ clip: null, capturing: true, clipToken: r.clipNonce });
    expect(opts).toEqual({ area: true });
    // The clip arrives once under the nonce; a replay or an unknown nonce does nothing.
    await h.call("composeClip", [{ nonce: r.clipNonce, clipPng: new Uint8Array([137, 80, 78, 71]).buffer }]);
    expect(ui.attachClip).toHaveBeenCalledTimes(1);
    const [token, blob, err] = (ui.attachClip as Fetch).mock.calls[0];
    expect(token).toBe(r.clipNonce);
    expect(blob).toBeInstanceOf(Blob);
    expect(err).toBeUndefined();
    await h.call("composeClip", [{ nonce: r.clipNonce, clipPng: new Uint8Array([1]).buffer }]);
    await h.call("composeClip", [{ nonce: "forged", clipPng: new Uint8Array([1]).buffer }]);
    expect(ui.attachClip).toHaveBeenCalledTimes(1);
    // An oversized clip is refused with openComposer's wording.
    const r2 = await areaCall();
    await h.call("composeClip", [{ nonce: r2.clipNonce, clipPng: new ArrayBuffer(5 * 1024 * 1024 + 1) }]);
    expect((ui.attachClip as Fetch).mock.calls.at(-1)!.slice(1)).toEqual([null, "the screenshot was too large"]);
    // While a post or send is in flight the page is told areas are off, and the flag is ignored.
    state.busy = true;
    h.uiChanged!();
    expect(posted.filter(m => m.type === "clax:event" && m.topic === "mode").at(-1)).toMatchObject({ data: { on: true, canArea: false } });
    expect(await areaCall()).toEqual({ opened: false });
    expect(ui.dismiss).toHaveBeenCalledTimes(1);
    state.busy = false;
    h.uiChanged!();
    expect(posted.filter(m => m.type === "clax:event" && m.topic === "mode").at(-1)).toMatchObject({ data: { on: true, canArea: true } });
    // Outside comment mode the flag is ignored: the usual element anchor, no nonce.
    state.mode = false;
    state.composing = false;
    state.selected = null;
    const r3 = await areaCall();
    expect(r3.clipNonce).toBeUndefined();
    expect((ui.openComposer as Fetch).mock.calls.at(-1)![0]).toMatchObject({ anchor: { kind: "element" }, clipError: "anchored by the page" });
  });

  it("hostile arguments are refused before any request", async () => {
    const fetchMock = vi.fn(async () => new Response("{}"));
    vi.stubGlobal("fetch", fetchMock);
    const { h, prompt, ui } = setup({ comments: {} });
    const bad: [string, unknown[]][] = [
      ["create", [{ anchor: { ...T("x").anchor, kind: "custom" }, text: "hi" }]],
      ["create", [{ anchor: { ...T("x").anchor, selector: "a\u0000b" }, text: "hi" }]],
      ["create", [{ anchor: { ...T("x").anchor, html_hash: "md5:1" }, text: "hi" }]],
      ["create", [{ anchor: { ...T("x").anchor, rect: { x: "1" } }, text: "hi" }]],
      ["create", [{ anchor: T("x").anchor, text: "x".repeat(4097) }]],
      ["reply", [{ id: "01J9A" }, "hi"]],
      ["resolve", [5, true]],
      ["delete", [null]],
      ["sendToClaude", [{ anchor: T("x").anchor, threadId: "01J9A", text: "hi" }]],
      ["openComposer", [{ anchor: { kind: "element", selector: 5 } }]],
      ["compose", [{ anchor: "x", dom: false }]],
    ];
    for (const [m, args] of bad) await expect(h.call(m, args), m).rejects.toMatchObject({ code: "invalid" });
    expect(fetchMock).not.toHaveBeenCalled();
    expect(prompt).not.toHaveBeenCalled();
    expect(ui.openComposer).not.toHaveBeenCalled();
  });

  it("anchors name the page in the frame and the version of the view", async () => {
    const f = daemon();
    const { h, ui } = setup({ comments: {} });
    await h.call("create", [{ anchor: { ...T("x").anchor, file: "../../etc/passwd", extra: "x" }, text: "hi", version: 9 }]);
    const form = f.mock.calls[0][1]!.body as FormData;
    expect(JSON.parse(form.get("anchor") as string)).toEqual({ ...T("x").anchor, file: "index.html" });
    expect(form.get("version")).toBe("1");
    await h.call("openComposer", [{ anchor: { ...T("x").anchor, file: "x.html" }, version: 7 }]);
    expect((ui.openComposer as Fetch).mock.calls[0][0]).toMatchObject({ anchor: { file: "index.html" }, version: 1 });
  });

  it("an area anchor is rebuilt only where the viewer's own pick may make one", () => {
    const area = { ...T("x").anchor, kind: "area", area: { x: 0.1, y: 0.2, w: 0.3, h: 0.4, tag: "div", text: "Goals", children: 2, extra: 1 } };
    expect(() => pageAnchor(area, "index.html")).toThrow(/element or range/);
    expect(pageAnchor(area, "index.html", { area: true })).toEqual({ ...T("x").anchor, kind: "area", area: { x: 0.1, y: 0.2, w: 0.3, h: 0.4, tag: "div", text: "Goals", children: 2 } });
    expect(pageAnchor({ ...T("x").anchor, area: area.area }, "index.html", { area: true })).not.toHaveProperty("area");
    for (const bad of [undefined, { x: 0, y: 0, w: "1", h: 1 }, { x: 0, y: 0, w: 1, h: 1, children: -1 }, { x: 0, y: 0, w: 1, h: 1, tag: "x".repeat(65) }]) {
      expect(() => pageAnchor({ ...area, area: bad }, "index.html", { area: true })).toThrow();
    }
    for (const kind of ["custom", "artifact"]) expect(() => pageAnchor({ ...area, kind }, "index.html", { area: true })).toThrow();
  });

  it("page writes are budgeted per tab", async () => {
    const f = daemon();
    const { h } = setup({ comments: {} });
    const { threadId } = (await h.call("create", [{ anchor: T("x").anchor, text: "hi" }])) as { threadId: string };
    for (let i = 1; i < WRITE_RATE.n; i++) await h.call("resolve", [threadId, true]);
    await expect(h.call("create", [{ anchor: T("x").anchor, text: "hi" }])).rejects.toMatchObject({ code: "rate_limited" });
    expect(f.mock.calls).toHaveLength(WRITE_RATE.n);
  });

  it("nothing reaches the UI or the frame after dispose", async () => {
    let answer!: (r: Response) => void;
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(r => { answer = r; })));
    const { h, ui, posted } = setup({ comments: { customAnchors: true } });
    await h.call("register", []);
    const pending = h.call("create", [{ anchor: T("x").anchor, text: "hi" }]);
    await vi.waitFor(() => expect(answer).toBeDefined());
    const before = posted.length;
    h.dispose!();
    answer(new Response(JSON.stringify({ thread: T("01J9C") }), { status: 201 }));
    await expect(pending).rejects.toMatchObject({ code: "unavailable" });
    expect(ui.upsert).not.toHaveBeenCalled();
    expect(ui.setCustom).toHaveBeenLastCalledWith(false);
    h.uiChanged!();
    expect(h.reveal!("01J9B")).toBe(false);
    expect(posted).toHaveLength(before);
    await expect(h.call("openComposer", [{ anchor: T("x").anchor }])).rejects.toMatchObject({ code: "unavailable" });
  });

  it("labels follow the contract's rule", () => {
    expect(cleanLabel("  Red\n\tsquare​ ")).toBe("Red square");
    expect(cleanLabel("---")).toBeNull();
    expect(new TextEncoder().encode(cleanLabel("é".repeat(100))!).length).toBeLessThanOrEqual(128);
  });
});
