import { describe, expect, it } from "vitest";
import { loadOverlayDraft, reopenDraftKey, replyDraftKey, reportDraftKey, saveOverlayDraft } from "./drafts";
import { forgetReporter } from "./main";

describe("Clax.forgetReporter", () => {
  it("needs the instance, queue and user it forgets", async () => {
    for (const r of [{ queue: "q1", user: "u1" }, { instance: "https://clax.example", user: "u1" }, { instance: "https://clax.example", queue: "q1", user: "" }]) {
      await expect(forgetReporter(r as never)).rejects.toThrow(TypeError);
    }
    await expect(forgetReporter({ instance: "https://apps.example.com/clax", queue: "q1", user: "u1" })).rejects.toThrow(/^Clax\.forgetReporter: instance must be an origin/);
  });

  it("forgets nothing, and fails nothing, where there is no IndexedDB, while clearing overlay drafts for that queue only", async () => {
    expect(globalThis.indexedDB).toBeUndefined();
    saveOverlayDraft(reportDraftKey("q1", "https://app.example/", null), "q1 report");
    saveOverlayDraft(replyDraftKey("q1", "t1"), "q1 reply");
    saveOverlayDraft(reopenDraftKey("q1", "t1"), "q1 reopen");
    saveOverlayDraft(replyDraftKey("q2", "t2"), "q2 reply");
    await expect(forgetReporter({ instance: "https://clax.example/", queue: "q1", user: "u1" })).resolves.toBeUndefined();
    expect(loadOverlayDraft(reportDraftKey("q1", "https://app.example/", null))).toBe("");
    expect(loadOverlayDraft(replyDraftKey("q1", "t1"))).toBe("");
    expect(loadOverlayDraft(reopenDraftKey("q1", "t1"))).toBe("");
    expect(loadOverlayDraft(replyDraftKey("q2", "t2"))).toBe("q2 reply");
  });
});
