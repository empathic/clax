import { describe, expect, it } from "vitest";
import type { Anchor } from "../../bridge/src/protocol";
import {
  MAX_OVERLAY_DRAFT_CHARS,
  MAX_OVERLAY_DRAFT_ENTRIES,
  OVERLAY_DRAFTS_KEY,
  OVERLAY_DRAFT_TTL_MS,
  clearOverlayDraft,
  forgetOverlayDrafts,
  loadOverlayDraft,
  reopenDraftKey,
  replyDraftKey,
  reportDraftKey,
  saveOverlayDraft,
} from "./drafts";

const elAnchor = (over: Partial<Anchor> = {}): Anchor => ({
  kind: "element",
  selector: "#total",
  quote: "Total: $12",
  prefix: null,
  suffix: null,
  html_hash: null,
  rect: null,
  custom_name: null,
  file: "",
  ...over,
});

function memoryStorage(alwaysThrow = false): Storage {
  const data = new Map<string, string>();
  return {
    get length() { return data.size; },
    clear() { data.clear(); },
    key(i) { return [...data.keys()][i] ?? null; },
    getItem(k) { if (alwaysThrow) throw new Error("SecurityError"); return data.get(k) ?? null; },
    setItem(k, v) { if (alwaysThrow) throw new Error("QuotaExceededError"); data.set(k, v); },
    removeItem(k) { if (alwaysThrow) throw new Error("SecurityError"); data.delete(k); },
  };
}

describe("overlay drafts", () => {
  it("keys reports (hash-stripped), replies, and reopen notes per queue", () => {
    expect(reportDraftKey("q1", "https://app.example/cart#a", null)).toBe(reportDraftKey("q1", "https://app.example/cart#b", null));
    expect(reportDraftKey("q1", "https://app.example/cart", elAnchor())).not.toBe(
      reportDraftKey("q1", "https://app.example/cart", elAnchor({ quote: "Subtotal" })),
    );
    expect(replyDraftKey("q1", "t1")).toBe("reply:q1:t1");
    expect(reopenDraftKey("q1", "t1")).toBe("reopen:q1:t1");
  });

  it("saves, loads, clears on blank, expires after 14 days, and bounds size and count", () => {
    const s = memoryStorage();
    const t0 = 50_000;
    const k = reportDraftKey("q1", "https://app.example/cart", elAnchor());
    saveOverlayDraft(k, "Tax missing", t0, s);
    expect(loadOverlayDraft(k, t0, s)).toBe("Tax missing");
    expect(loadOverlayDraft(k, t0 + OVERLAY_DRAFT_TTL_MS + 1, s)).toBe("");
    expect(s.getItem(OVERLAY_DRAFTS_KEY)).toBeNull();

    saveOverlayDraft(k, "   ", t0, s);
    expect(loadOverlayDraft(k, t0, s)).toBe("");

    for (let i = 0; i < MAX_OVERLAY_DRAFT_ENTRIES + 4; i++) {
      saveOverlayDraft(replyDraftKey("q1", `t${i}`), `r${i}`, t0 + i, s);
    }
    expect(Object.keys(JSON.parse(s.getItem(OVERLAY_DRAFTS_KEY)!))).toHaveLength(MAX_OVERLAY_DRAFT_ENTRIES);
    expect(loadOverlayDraft(replyDraftKey("q1", "t0"), t0 + 200, s)).toBe("");
    expect(loadOverlayDraft(replyDraftKey("q1", `t${MAX_OVERLAY_DRAFT_ENTRIES + 3}`), t0 + 200, s)).toBe(`r${MAX_OVERLAY_DRAFT_ENTRIES + 3}`);

    saveOverlayDraft(reopenDraftKey("q1", "t1"), "y".repeat(MAX_OVERLAY_DRAFT_CHARS + 100), t0 + 300, s);
    expect(loadOverlayDraft(reopenDraftKey("q1", "t1"), t0 + 300, s)).toHaveLength(MAX_OVERLAY_DRAFT_CHARS);
    clearOverlayDraft(reopenDraftKey("q1", "t1"), s);
    expect(loadOverlayDraft(reopenDraftKey("q1", "t1"), t0 + 301, s)).toBe("");
  });

  it("recovers from corrupt storage, falls back in memory, and forgets only the named queue", () => {
    const s = memoryStorage();
    s.setItem(OVERLAY_DRAFTS_KEY, "{broken");
    expect(loadOverlayDraft(replyDraftKey("q1", "t1"), 100, s)).toBe("");
    expect(s.getItem(OVERLAY_DRAFTS_KEY)).toBeNull();

    saveOverlayDraft(reportDraftKey("q1", "https://app.example/", null), "q1 report", 100, s);
    saveOverlayDraft(replyDraftKey("q1", "t1"), "q1 reply", 100, s);
    saveOverlayDraft(reopenDraftKey("q1", "t1"), "q1 reopen", 100, s);
    saveOverlayDraft(replyDraftKey("q2", "t2"), "q2 reply", 100, s);

    forgetOverlayDrafts("q1", s);
    expect(loadOverlayDraft(reportDraftKey("q1", "https://app.example/", null), 100, s)).toBe("");
    expect(loadOverlayDraft(replyDraftKey("q1", "t1"), 100, s)).toBe("");
    expect(loadOverlayDraft(reopenDraftKey("q1", "t1"), 100, s)).toBe("");
    expect(loadOverlayDraft(replyDraftKey("q2", "t2"), 100, s)).toBe("q2 reply");

    // In-memory fallback also honors queue-scoped forget.
    const denied = memoryStorage(true);
    saveOverlayDraft(replyDraftKey("q1", "m1"), "mem q1", 100, denied);
    saveOverlayDraft(replyDraftKey("q2", "m2"), "mem q2", 100, denied);
    forgetOverlayDrafts("q1", denied);
    expect(loadOverlayDraft(replyDraftKey("q1", "m1"), 100, denied)).toBe("");
    expect(loadOverlayDraft(replyDraftKey("q2", "m2"), 100, denied)).toBe("mem q2");
    forgetOverlayDrafts(undefined, denied);
    expect(loadOverlayDraft(replyDraftKey("q2", "m2"), 100, denied)).toBe("");
  });
});
