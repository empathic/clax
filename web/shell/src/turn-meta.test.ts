// Turn metadata pills, lazy TurnTrace drawer, ShareDialog external context
// toggle, and resolved_turn delta clearing (GitHub issue #8).
import { afterEach, describe, expect, it, vi } from "vitest";
import { flush, mount } from "./test/svelte";
import type { Sharing } from "./hosted/api";
import type { Comment, Thread, TurnSnippet } from "./threads";
import ShareDialog from "./ui/ShareDialog.svelte";
import Sidebar from "./ui/Sidebar.svelte";
import { applyThread } from "./view/deltas";

const AID = "7q3k9mzx2b4t";
const TID = "01J9T0000000000000000000AA";
const CID = "01J9T0000000000000000000C1";
const SHA = "abcdef0123456789abcdef0123456789abcdef01";
const AT = "2026-12-07T10:00:00.000Z";

const comment = (id: string, o: Partial<Comment> = {}): Comment => ({
  id, thread_id: TID, author_kind: "agent", author_name: "claude", via_harness: "claude",
  body: `reply ${id}`, created_at: AT, ...o,
});

const thread = (o: Partial<Thread> = {}): Thread => ({
  id: TID, artifact_id: AID, version_n: 1, has_clip: false, clip_url: null,
  created_at: AT, resolved_at: null, resolved_by: null, feedback_state: null,
  anchor: { kind: "element", selector: "body > h2", quote: "Goals", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" },
  status: "open", sent_to_agent: true,
  comments: [
    comment("01J9T0000000000000000000C0", { author_kind: "viewer", author_name: "Ada", via_harness: null, body: "Fix this" }),
    comment(CID, {
      turn: {
        repo: "empathic/clax",
        branch: "fix/ws-11",
        commit: SHA,
        repo_url: "https://github.com/empathic/clax",
        commit_url: `https://github.com/empathic/clax/commit/${SHA}`,
        dirty: true,
        has_trace: true,
      },
    }),
  ],
  ...o,
});

const renderSidebar = (threads: Thread[], onSelect = vi.fn()) =>
  mount(Sidebar, {
    versions: [], shown: 1, agent: "claude", threads, resolved: {},
    now: new Date("2026-12-07T10:05:00.000Z"), selected: null,
    onSelect, onSend: vi.fn(), onResolve: vi.fn(), onReply: vi.fn(),
  });

const until = <T,>(f: () => T | null | undefined | false): Promise<T> =>
  vi.waitFor(() => {
    flush();
    const v = f();
    if (!v) throw new Error("not reached");
    return v;
  });

afterEach(() => { vi.unstubAllGlobals(); document.body.replaceChildren(); });

describe("turn metadata in ThreadCard", () => {
  it("renders GitHub links, dirty short SHA, and loads TurnTrace lazily on click", async () => {
    const snippet: TurnSnippet = {
      thread_id: TID,
      comment_id: CID,
      truncated: true,
      total: 4,
      steps: [
        {
          id: "e000000000010",
          kind: "comment.add",
          timestamp: AT,
          actor: { kind: "agent", label: "Claude Code", harness: "claude" },
          summary: "Posted agent reply",
          refs: [{ rel: "at-revision", href: `git:github:empathic/clax@${SHA}`, url: `https://github.com/empathic/clax/commit/${SHA}` }],
        },
      ],
    };
    const fetchMock = vi.fn(async (url: string) => {
      if (url === `/api/artifacts/${AID}/threads/${TID}/toolpath?comment_id=${CID}`) {
        return new Response(JSON.stringify(snippet), { status: 200, headers: { "content-type": "application/json" } });
      }
      return new Response("{}", { status: 404 });
    });
    vi.stubGlobal("fetch", fetchMock);

    const onSelect = vi.fn();
    const m = renderSidebar([thread()], onSelect);

    // No network request before clicking "Turn trace".
    expect(fetchMock).not.toHaveBeenCalled();

    const row = await until(() => m.root.querySelector<HTMLElement>("[data-testid=turn-meta]"));
    const links = Array.from(row.querySelectorAll("a"));
    expect(links.map(a => [a.textContent, a.getAttribute("href"), a.getAttribute("rel")])).toEqual([
      ["empathic/clax", "https://github.com/empathic/clax", "noopener noreferrer"],
      ["abcdef0*", `https://github.com/empathic/clax/commit/${SHA}`, "noopener noreferrer"],
    ]);
    expect(row.textContent).toContain("fix/ws-11");

    const btn = row.querySelector<HTMLButtonElement>("button.tt-btn")!;
    expect(btn.textContent).toBe("Turn trace");
    expect(btn.getAttribute("aria-expanded")).toBe("false");

    flush(() => btn.click());
    expect(onSelect).not.toHaveBeenCalled();
    expect(btn.getAttribute("aria-expanded")).toBe("true");
    expect(btn.textContent).toBe("Hide trace");

    const box = await until(() => m.root.querySelector<HTMLElement>("[data-testid=turn-trace] .tt-list"));
    expect(box.textContent).toContain("Posted agent reply");
    expect(box.textContent).toContain("Claude Code");
    expect(box.textContent).toContain("e000000000010");
    expect(m.root.querySelector("[data-testid=turn-trace]")!.textContent).toContain("Showing latest 1 of 4 steps.");
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // Clicking again hides the drawer.
    flush(() => btn.click());
    expect(m.root.querySelector("[data-testid=turn-trace]")).toBeNull();
    m.unmount();
  });

  it("refuses non-GitHub URLs as plain text and shows unavailable when trace returns 404", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "not_found", message: "hidden" } }), { status: 404, headers: { "content-type": "application/json" } })));

    const badThread = thread({
      comments: [
        comment(CID, {
          turn: {
            repo: "corp-repo",
            commit: SHA,
            repo_url: "javascript:alert(1)",
            commit_url: "https://evil.example/commit/abcdef0",
            has_trace: true,
          },
        }),
      ],
    });
    const m = renderSidebar([badThread]);
    const row = await until(() => m.root.querySelector<HTMLElement>("[data-testid=turn-meta]"));
    expect(row.querySelectorAll("a")).toHaveLength(0);
    expect(row.textContent).toContain("corp-repo");
    expect(row.textContent).toContain("abcdef0");

    flush(() => row.querySelector<HTMLButtonElement>("button.tt-btn")!.click());
    const err = await until(() => m.root.querySelector("[data-testid=turn-trace] .tt-err")?.textContent);
    expect(err).toBe("Turn trace unavailable.");
    m.unmount();
  });

  it("omits turn row completely when turn is absent", () => {
    const plain = thread({
      comments: [comment(CID, { turn: undefined })],
    });
    const m = renderSidebar([plain]);
    expect(m.root.querySelector("[data-testid=turn-meta]")).toBeNull();
    m.unmount();
  });
});

describe("ShareDialog external context switch", () => {
  it("toggles external_info via PATCH /api/artifacts/{id} and notifies onExternalInfo", async () => {
    type Open = Extract<Sharing, { can_share: true }>;
    let held = false;
    const sent: { method: string; url: string; body: unknown }[] = [];
    const make = (ext: boolean): Open => ({
      artifact_id: AID, can_share: true, comments: true, external_info: ext,
      general: "restricted", link_access: null, url: `https://clax.test/a/${AID}`,
      public_gallery: false, people: [], suggestions: [],
    });

    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? "GET";
      if (url === `/api/hosted/artifacts/${AID}/sharing` && method === "GET") {
        return new Response(JSON.stringify(make(held)));
      }
      if (url === `/api/artifacts/${AID}` && method === "PATCH") {
        const body = JSON.parse(String(init!.body)) as { external_info: boolean };
        sent.push({ method, url, body });
        held = body.external_info;
        return new Response(JSON.stringify({ artifact: { id: AID, external_info: held } }));
      }
      return new Response("{}", { status: 404 });
    }));

    const onExternalInfo = vi.fn();
    const m = mount(ShareDialog, {
      id: AID, title: "Plan", initial: make(false), onClose: vi.fn(), onExternalInfo,
    });
    const switches = Array.from(m.root.querySelectorAll<HTMLInputElement>("input[role=switch]"));
    expect(switches).toHaveLength(2);
    const extSw = switches[1];
    expect(extSw.labels?.[0]?.textContent?.trim()).toBe("External context");
    expect(extSw.checked).toBe(false);
    expect(m.root.querySelector("[data-testid=external-info-note]")!.textContent).toContain("Hidden");

    flush(() => extSw.click());
    await until(() => sent.length === 1);
    expect(sent[0]).toEqual({ method: "PATCH", url: `/api/artifacts/${AID}`, body: { external_info: true } });
    await until(() => m.root.querySelector("[data-testid=external-info-note]")!.textContent?.startsWith("Git repository"));
    expect(extSw.checked).toBe(true);
    expect(onExternalInfo).toHaveBeenLastCalledWith(true);
    m.unmount();
  });
});

describe("applyThread delta for resolved_turn", () => {
  it("clears stale resolved_turn when a thread delta sets it to null on reopen", () => {
    const resolved = thread({
      status: "resolved",
      resolved_at: AT,
      resolved_by: "agent:claude",
      resolved_turn: { repo: "empathic/clax", branch: "main", commit: SHA, has_trace: true },
    });
    const { comments, ...base } = resolved;
    const reopened = applyThread([resolved], {
      ...base,
      status: "open",
      resolved_at: null,
      resolved_by: null,
      resolved_turn: null,
      comment_count: comments.length,
      last_comment: null,
    });
    expect(reopened.thread.resolved_turn).toBeNull();
  });
});
