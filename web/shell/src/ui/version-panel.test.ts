import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import VersionPanel from "./VersionPanel.svelte";
import type { RowInput } from "../view/version-rows";

let token: string | null = "tok";
vi.mock("../api", async orig => ({ ...(await orig<typeof import("../api")>()), getToken: () => Promise.resolve(token) }));

const ID = "7q3k9mzx2b4t";
const mounted: object[] = [];

function baseInput(over: Partial<RowInput> = {}): RowInput {
  return {
    versions: [
      { artifact_id: ID, n: 1, label: null, created_at: "2026-10-01T10:00:00Z", files: {}, tags: ["v1.0"] },
      { artifact_id: ID, n: 2, label: "Polish", created_at: "2026-10-01T11:00:00Z", files: {}, tags: ["demo", "rc1"] },
    ],
    latest: 2,
    shown: 2,
    now: new Date("2026-10-01T12:00:00Z"),
    threads: [],
    numbers: new Map(),
    me: null,
    ...over,
  };
}

function render(opts: { input?: RowInput; mayEdit?: boolean; onClose?: () => void; onVersionTags?: (n: number, tags: string[]) => void } = {}) {
  const onChoose = vi.fn();
  const onClose = opts.onClose ?? vi.fn();
  const onVersionTags = opts.onVersionTags ?? vi.fn();
  const target = document.createElement("div");
  document.body.append(target);
  mounted.push(mount(VersionPanel, {
    target,
    props: {
      input: {
        ...(opts.input ?? baseInput()),
        artifactId: ID,
        mayEdit: opts.mayEdit ?? true,
        onVersionTags,
      },
      hrefFor: (n: number) => `/a/${ID}/v/${n}`,
      onChoose,
      onClose,
    },
  }));
  flushSync();
  return { target, onChoose, onClose, onVersionTags };
}

afterEach(() => {
  for (const m of mounted.splice(0)) unmount(m);
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  token = "tok";
});

describe("VersionPanel version tags", () => {
  it("renders tag chips without edit controls for read-only callers", () => {
    render({ mayEdit: false });
    const v2 = document.querySelector("[data-version-tags='2']")!;
    expect(v2.textContent).toContain("demo");
    expect(v2.textContent).toContain("rc1");
    expect(v2.querySelector(".vtag-add")).toBeNull();
    expect(v2.querySelector(".vtag-x")).toBeNull();
  });

  it("adds and removes tags inline via the version tags API and reports errors", async () => {
    const calls: { method: string; url: string; body?: unknown; auth?: string | null }[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit = {}) => {
      const headers = new Headers(init.headers);
      const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
      calls.push({ method: init.method ?? "GET", url, body, auth: headers.get("authorization") });
      if (init.method === "POST") {
        if (body?.tag === "bad\u200b") {
          return new Response(JSON.stringify({ error: { code: "invalid_tag", message: "invalid version tag" } }), { status: 400 });
        }
        return new Response(JSON.stringify({ artifact_id: ID, version: 2, tags: ["demo", "rc1", body.tag], changed: true }), { status: 200 });
      }
      if (init.method === "DELETE") {
        return new Response(JSON.stringify({ artifact_id: ID, version: 2, tags: ["rc1"], changed: true }), { status: 200 });
      }
      return new Response("{}", { status: 404 });
    }));

    const { onVersionTags } = render({ mayEdit: true });
    // Add tag on v2.
    const addBtn = document.querySelector<HTMLButtonElement>("button[aria-label='Add tag to v2']")!;
    flushSync(() => addBtn.click());
    const input = document.querySelector<HTMLInputElement>("input[aria-label='Add tag to v2']")!;
    expect(input).not.toBeNull();
    input.value = "ready for review";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync(() => input.form!.dispatchEvent(new SubmitEvent("submit", { cancelable: true })));
    await vi.waitFor(() => expect(onVersionTags).toHaveBeenCalledWith(2, ["demo", "rc1", "ready for review"]));
    expect(calls[0]).toEqual({
      method: "POST",
      url: `/api/artifacts/${ID}/versions/2/tags`,
      body: { tag: "ready for review" },
      auth: "Bearer tok",
    });

    // Remove tag on v2.
    const removeBtn = document.querySelector<HTMLButtonElement>("button[aria-label='Remove tag demo from v2']")!;
    flushSync(() => removeBtn.click());
    await vi.waitFor(() => expect(onVersionTags).toHaveBeenCalledWith(2, ["rc1"]));
    expect(calls[1]).toEqual({
      method: "DELETE",
      url: `/api/artifacts/${ID}/versions/2/tags/demo`,
      body: undefined,
      auth: "Bearer tok",
    });

    // Error surfaces in role=alert without throwing.
    flushSync(() => document.querySelector<HTMLButtonElement>("button[aria-label='Add tag to v2']")!.click());
    const errInput = document.querySelector<HTMLInputElement>("input[aria-label='Add tag to v2']")!;
    errInput.value = "bad\u200b";
    errInput.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync(() => errInput.form!.dispatchEvent(new SubmitEvent("submit", { cancelable: true })));
    await vi.waitFor(() => expect(document.querySelector("[role=alert]")?.textContent).toBe("Tags must be 1–64 characters without slashes or control characters."));
  });

  it("closes the inline tag input on Escape before closing the panel", () => {
    const onClose = vi.fn();
    render({ mayEdit: true, onClose });
    flushSync(() => document.querySelector<HTMLButtonElement>("button[aria-label='Add tag to v2']")!.click());
    const input = document.querySelector<HTMLInputElement>("input[aria-label='Add tag to v2']")!;
    expect(input).not.toBeNull();
    // First Escape cancels inline edit without closing the dialog.
    flushSync(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(document.querySelector("input[aria-label='Add tag to v2']")).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    // Second Escape on the panel closes the dialog.
    const dialog = document.querySelector<HTMLElement>("[role=dialog]")!;
    flushSync(() => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(onClose).toHaveBeenCalledOnce();
  });
});
