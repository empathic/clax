import { describe, expect, it } from "vitest";
import type { Anchor } from "../../../bridge/src/protocol";
import {
  COMMENT_DRAFTS_KEY,
  DRAFT_TTL_MS,
  MAX_DRAFT_CHARS,
  MAX_DRAFT_ENTRIES,
  anchorDraftKey,
  clearCommentDraft,
  composerDraftKey,
  extComposerDraftKey,
  forgetCommentDrafts,
  loadCommentDraft,
  moveCommentDraft,
  replyDraftKey,
  saveCommentDraft,
  wholeDraftKey,
} from "./comment-drafts";

const anchor = (over: Partial<Anchor> = {}): Anchor => ({
  kind: "element",
  selector: "main > p",
  quote: "Revenue grew.",
  prefix: null,
  suffix: null,
  html_hash: null,
  rect: null,
  custom_name: null,
  file: "index.html",
  ...over,
});

function memoryStorage(opts: { quotaOnFirst?: boolean; alwaysThrow?: boolean } = {}): Storage {
  const data = new Map<string, string>();
  let failedOnce = false;
  return {
    get length() { return data.size; },
    clear() { data.clear(); },
    key(i) { return [...data.keys()][i] ?? null; },
    getItem(k) {
      if (opts.alwaysThrow) throw new Error("SecurityError");
      return data.get(k) ?? null;
    },
    setItem(k, v) {
      if (opts.alwaysThrow) throw new Error("QuotaExceededError");
      if (opts.quotaOnFirst && !failedOnce) {
        failedOnce = true;
        throw new Error("QuotaExceededError");
      }
      data.set(k, v);
    },
    removeItem(k) {
      if (opts.alwaysThrow) throw new Error("SecurityError");
      data.delete(k);
    },
  };
}

describe("comment-drafts", () => {
  it("builds stable, collision-free keys for anchors, replies, whole comments and extension pages", () => {
    expect(replyDraftKey("a1", "t1")).toBe("reply:a1:t1");
    expect(wholeDraftKey("a1")).toBe("whole:a1");
    expect(anchorDraftKey(anchor({ kind: "custom", custom_name: "shape-1", file: "board.html" }))).toBe("custom:board.html:shape-1");
    expect(anchorDraftKey(anchor({ kind: "area", selector: "#chart", file: "index.html" }))).toBe("area:index.html:#chart");
    expect(anchorDraftKey(anchor({ kind: "artifact", file: "" }))).toBe("whole:");
    // Same CSS path with distinct quotes does not collide.
    const k1 = composerDraftKey("a1", anchor({ selector: "ul > li", quote: "First item" }));
    const k2 = composerDraftKey("a1", anchor({ selector: "ul > li", quote: "Second item" }));
    expect(k1).not.toBe(k2);
    // Extension composer strips the URL fragment.
    expect(extComposerDraftKey("https://example.com/app?x=1#section-a", anchor())).toBe(
      extComposerDraftKey("https://example.com/app?x=1#section-b", anchor()),
    );
  });

  it("saves, loads, clears on whitespace, and moves drafts between keys", () => {
    const s = memoryStorage();
    const t0 = 1_000_000;
    const k = replyDraftKey("a1", "t1");
    saveCommentDraft(k, "Check the margin", t0, s);
    expect(loadCommentDraft(k, t0, s)).toBe("Check the margin");
    // Blank / whitespace-only clears the entry and removes the storage key when empty.
    saveCommentDraft(k, "   \n\t ", t0 + 1, s);
    expect(loadCommentDraft(k, t0 + 2, s)).toBe("");
    expect(s.getItem(COMMENT_DRAFTS_KEY)).toBeNull();

    const from = composerDraftKey("a1", anchor({ quote: "Old" }));
    const to = composerDraftKey("a1", anchor({ quote: "New" }));
    saveCommentDraft(from, "Move me", t0, s);
    moveCommentDraft(from, from, t0 + 1, s);
    expect(loadCommentDraft(from, t0 + 2, s)).toBe("Move me");
    moveCommentDraft(from, to, t0 + 3, s);
    expect(loadCommentDraft(from, t0 + 4, s)).toBe("");
    expect(loadCommentDraft(to, t0 + 4, s)).toBe("Move me");
    clearCommentDraft(to, s);
    expect(loadCommentDraft(to, t0 + 5, s)).toBe("");
  });

  it("expires entries after 14 days using the injected clock and prunes them", () => {
    const s = memoryStorage();
    const t0 = 10_000_000;
    saveCommentDraft("reply:a:old", "Stale", t0, s);
    saveCommentDraft("reply:a:fresh", "Fresh", t0 + DRAFT_TTL_MS - 10, s);
    // Just inside TTL: still readable.
    expect(loadCommentDraft("reply:a:old", t0 + DRAFT_TTL_MS, s)).toBe("Stale");
    // Past TTL: expired and pruned from storage.
    expect(loadCommentDraft("reply:a:old", t0 + DRAFT_TTL_MS + 1, s)).toBe("");
    expect(loadCommentDraft("reply:a:fresh", t0 + DRAFT_TTL_MS + 1, s)).toBe("Fresh");
    const raw = JSON.parse(s.getItem(COMMENT_DRAFTS_KEY)!);
    expect(Object.keys(raw)).toEqual(["reply:a:fresh"]);
  });

  it("caps entries at 100 (evicting oldest first) and truncates text at 16,000 chars", () => {
    const s = memoryStorage();
    const t0 = 1_000;
    for (let i = 0; i < MAX_DRAFT_ENTRIES + 5; i++) {
      saveCommentDraft(`reply:a:t${i}`, `msg ${i}`, t0 + i, s);
    }
    const raw = JSON.parse(s.getItem(COMMENT_DRAFTS_KEY)!);
    expect(Object.keys(raw)).toHaveLength(MAX_DRAFT_ENTRIES);
    expect(loadCommentDraft("reply:a:t0", t0 + 200, s)).toBe("");
    expect(loadCommentDraft("reply:a:t4", t0 + 200, s)).toBe("");
    expect(loadCommentDraft("reply:a:t5", t0 + 200, s)).toBe("msg 5");
    expect(loadCommentDraft(`reply:a:t${MAX_DRAFT_ENTRIES + 4}`, t0 + 200, s)).toBe(`msg ${MAX_DRAFT_ENTRIES + 4}`);

    saveCommentDraft("reply:a:long", "x".repeat(MAX_DRAFT_CHARS + 500), t0 + 300, s);
    expect(loadCommentDraft("reply:a:long", t0 + 300, s)).toHaveLength(MAX_DRAFT_CHARS);
  });

  it("recovers cleanly from corrupt JSON and non-object values in storage", () => {
    const s = memoryStorage();
    s.setItem(COMMENT_DRAFTS_KEY, "{not-json");
    expect(loadCommentDraft("reply:a:t1", 1000, s)).toBe("");
    expect(s.getItem(COMMENT_DRAFTS_KEY)).toBeNull();
    s.setItem(COMMENT_DRAFTS_KEY, "[1,2,3]");
    expect(loadCommentDraft("reply:a:t1", 1000, s)).toBe("");
    expect(s.getItem(COMMENT_DRAFTS_KEY)).toBeNull();
    saveCommentDraft("reply:a:t1", "Recovered", 2000, s);
    expect(loadCommentDraft("reply:a:t1", 2000, s)).toBe("Recovered");
  });

  it("evicts oldest half on QuotaExceededError and falls back to memory when storage is denied", () => {
    const flaky = memoryStorage({ quotaOnFirst: false });
    const t0 = 5_000;
    for (let i = 0; i < 6; i++) saveCommentDraft(`reply:a:t${i}`, `d${i}`, t0 + i, flaky);
    // Replace setItem so the next write throws once (simulating quota), then succeeds on the trimmed retry.
    const origSet = flaky.setItem.bind(flaky);
    let fail = true;
    flaky.setItem = (k, v) => {
      if (fail) { fail = false; throw new Error("QuotaExceededError"); }
      origSet(k, v);
    };
    saveCommentDraft("reply:a:latest", "Must keep", t0 + 100, flaky);
    expect(loadCommentDraft("reply:a:latest", t0 + 100, flaky)).toBe("Must keep");
    expect(loadCommentDraft("reply:a:t0", t0 + 100, flaky)).toBe("");

    // Completely denied storage falls back to in-memory map, and forgetCommentDrafts clears it.
    const denied = memoryStorage({ alwaysThrow: true });
    saveCommentDraft("reply:a:mem", "In memory", t0, denied);
    expect(loadCommentDraft("reply:a:mem", t0, denied)).toBe("In memory");
    expect(loadCommentDraft("reply:a:mem", t0 + DRAFT_TTL_MS + 1, denied)).toBe("");
    saveCommentDraft("reply:a:mem2", "Also memory", t0, null);
    expect(loadCommentDraft("reply:a:mem2", t0, null)).toBe("Also memory");
    forgetCommentDrafts(denied);
    expect(loadCommentDraft("reply:a:mem2", t0, null)).toBe("");
  });
});
