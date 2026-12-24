import { describe, expect, it, vi } from "vitest";
import { connKept, onTextKept, textKept } from "./conn-notice";
import { flush, mount } from "./test/svelte";
import type { Thread } from "./threads";
import Sidebar from "./ui/Sidebar.svelte";

const at = "2026-09-29T10:00:00.000Z";
const thread: Thread = {
  id: "unsent", artifact_id: "7q3k9mzx2b4t", version_n: 1, status: "open", sent_to_agent: false, has_clip: false, clip_url: null, created_at: at, resolved_at: null, resolved_by: null, feedback_state: null,
  anchor: { kind: "element", selector: "body > h2", quote: "Goals", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" },
  comments: [{ id: "1", thread_id: "unsent", author_kind: "viewer", author_name: "Alex", via_harness: null, body: "two columns", created_at: at }],
};

describe("unsent text", () => {
  it("is told of now and as the first box gains it and the last loses it, until let go", () => {
    const heard: boolean[] = [];
    const stop = onTextKept(on => heard.push(on));
    connKept("a", true);
    connKept("b", true);
    connKept("a", false);
    expect(textKept()).toBe(true);
    connKept("b", false);
    expect(heard).toEqual([false, true, false]);
    stop();
    connKept("a", true);
    connKept("a", false);
    expect(heard).toHaveLength(3);
  });

  it("counts a reply draft kept after its sidebar closed, until the viewer empties it", async () => {
    const props = { versions: [], shown: 1, agent: "claude", threads: [thread], resolved: { unsent: { id: "unsent", found: true, method: "exact" as const, rect: null } }, now: new Date(at), selected: null,
      onSelect: vi.fn(), onSend: vi.fn(), onResolve: vi.fn(), onReply: vi.fn(), view: { now: "threads" as const, onChange: vi.fn() } };
    const box = (root: HTMLElement) => vi.waitFor(() => {
      const input = root.querySelector<HTMLInputElement>('input[aria-label="Reply"]');
      expect(input).not.toBeNull();
      return input!;
    });
    const type = (input: HTMLInputElement, text: string) => flush(() => { input.value = text; input.dispatchEvent(new Event("input", { bubbles: true })); });
    const first = mount(Sidebar, props);
    type(await box(first.root), "half a thought");
    expect(textKept()).toBe(true);
    first.unmount();
    expect(textKept()).toBe(true);
    const second = mount(Sidebar, props);
    const input = await box(second.root);
    expect(input.value).toBe("half a thought");
    type(input, "");
    expect(textKept()).toBe(false);
    second.unmount();
  });
});
