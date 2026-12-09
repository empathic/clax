import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import { writable } from "svelte/store";
import VersionPanel from "./VersionPanel.svelte";
import type { ArtifactController, ViewState } from "../view/artifact-controller";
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
      { artifact_id: ID, n: 3, label: "Draft", created_at: "2026-10-01T11:30:00Z", files: {}, tags: [] },
    ],
    latest: 3,
    shown: 3,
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
  const onVersionTags = opts.onVersionTags;
  const target = document.createElement("div");
  document.body.append(target);
  const inputProps: RowInput = {
    ...(opts.input ?? baseInput()),
    artifactId: opts.input?.ctl ? undefined : ID,
    mayEdit: opts.input?.ctl ? undefined : (opts.mayEdit ?? true),
    ...(onVersionTags ? { onVersionTags } : {}),
  };
  mounted.push(mount(VersionPanel, {
    target,
    props: {
      input: inputProps,
      hrefFor: (n: number) => `/a/${ID}/v/${n}`,
      onChoose,
      onClose,
    },
  }));
  flushSync();
  return { target, onChoose, onClose, onVersionTags };
}

function listedVersions(): number[] {
  return [...document.querySelectorAll<HTMLElement>(".vrow .g")].map(el => Number(el.textContent?.replace(/^v/, "")));
}

afterEach(() => {
  for (const m of mounted.splice(0)) unmount(m);
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  token = "tok";
});

describe("VersionPanel version tags & Changeling-style filter UI", () => {
  it("renders clickable coloured label chips without edit controls for read-only callers", () => {
    render({ mayEdit: false });
    const v2 = document.querySelector("[data-version-tags='2']")!;
    expect(v2.textContent).toContain("demo");
    expect(v2.textContent).toContain("rc1");
    expect(v2.querySelector(".vtag-add")).toBeNull();
    expect(v2.querySelector(".vchip-x")).toBeNull();
    const chip = v2.querySelector<HTMLElement>(".vchip")!;
    expect(chip.getAttribute("data-c")).toBeTruthy();
  });

  it("filters versions by clicking a row tag chip (include, toggle off, Shift-click exclude)", () => {
    const { onChoose } = render({ mayEdit: false });
    expect(listedVersions()).toEqual([3, 2, 1]);

    // Click 'demo' chip on v2 -> filters to v2 only without choosing the version link.
    const demoBtn = document.querySelector<HTMLButtonElement>("button[aria-label='Filter by tag demo']")!;
    flushSync(() => demoBtn.click());
    expect(onChoose).not.toHaveBeenCalled();
    expect(listedVersions()).toEqual([2]);
    expect(document.querySelector(".vf-tally")?.textContent).toBe("1 of 3");
    expect(document.querySelector("[role='status']")?.textContent).toBe("Showing 1 of 3 versions");
    expect(document.querySelector("button[aria-label='Remove filter Tag: demo']")).not.toBeNull();

    // Clicking the active chip again removes the filter.
    flushSync(() => document.querySelector<HTMLButtonElement>("button[aria-label='Filter by tag demo']")!.click());
    expect(listedVersions()).toEqual([3, 2, 1]);

    // Shift-click on 'demo' excludes v2 -> shows v3 and v1.
    const demoBtn2 = document.querySelector<HTMLButtonElement>("button[aria-label='Filter by tag demo']")!;
    flushSync(() => demoBtn2.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, shiftKey: true })));
    expect(listedVersions()).toEqual([3, 1]);
    expect(document.querySelector("button[aria-label='Remove filter Tag: not demo']")).not.toBeNull();
  });

  it("supports searchable combobox/listbox filtering, include/exclude, No tags, chip removal, and Clear", async () => {
    render({ mayEdit: false });
    const pickerBtn = document.querySelector<HTMLButtonElement>("button.vf-facet")!;
    expect(pickerBtn.getAttribute("aria-label")).toBe("Tag");
    flushSync(() => pickerBtn.click());

    const combo = document.querySelector<HTMLInputElement>("input[role='combobox']")!;
    expect(combo).not.toBeNull();
    const options = () => [...document.querySelectorAll<HTMLLIElement>("li[role='option']")];
    expect(options().length).toBe(4); // demo, no:tag, rc1, v1.0

    // Filter the combobox options by typing.
    combo.value = "no tags";
    flushSync(() => combo.dispatchEvent(new Event("input", { bubbles: true })));
    expect(options().length).toBe(1);
    expect(options()[0].textContent).toContain("No tags");

    // Shift+Enter excludes 'No tags' -> shows only tagged versions (v2, v1).
    flushSync(() => combo.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", shiftKey: true, bubbles: true, cancelable: true })));
    expect(listedVersions()).toEqual([2, 1]);
    expect(pickerBtn.getAttribute("aria-label")).toBe("Tag: not No tags");

    // Clear search and include 'v1.0' via clicking its option, then exclude 'v1.0' via its `not` button -> empty state.
    combo.value = "";
    flushSync(() => combo.dispatchEvent(new Event("input", { bubbles: true })));
    const v1Opt = options().find(o => o.textContent?.includes("v1.0"))!;
    flushSync(() => v1Opt.click());
    expect(listedVersions()).toEqual([1]);

    // Exclude 'v1.0' as well -> switches from include to exclude; combined with not No tags leaves v2.
    const notBtn = v1Opt.querySelector<HTMLButtonElement>(".vf-exclude")!;
    flushSync(() => notBtn.click());
    expect(listedVersions()).toEqual([2]);

    // Remove the 'not v1.0' filter chip -> focus moves cleanly to remaining chip.
    const removeV1Chip = document.querySelector<HTMLButtonElement>("button[aria-label='Remove filter Tag: not v1.0']")!;
    flushSync(() => removeV1Chip.click());
    expect(listedVersions()).toEqual([2, 1]);
    await vi.waitFor(() => expect(document.activeElement).toBe(document.querySelector("button[aria-label='Remove filter Tag: not No tags']")));

    // Clear all filters -> shows all 3 versions and returns focus to the Tag picker button.
    const clearBtn = document.querySelector<HTMLButtonElement>("button[aria-label='Clear all tag filters']")!;
    flushSync(() => clearBtn.click());
    expect(listedVersions()).toEqual([3, 2, 1]);
    await vi.waitFor(() => expect(document.activeElement).toBe(pickerBtn));
  });

  it("shows an empty state with Clear filter when no version matches and expands +N tag overflow", () => {
    render({
      mayEdit: false,
      input: baseInput({
        versions: [
          { artifact_id: ID, n: 1, label: null, created_at: "2026-10-01T10:00:00Z", files: {}, tags: ["t1", "t2", "t3", "t4", "t5", "t6"] },
        ],
        latest: 1,
        shown: 1,
      }),
    });
    // Only first 4 chips show initially, with a +2 overflow toggle.
    expect(document.querySelectorAll("[data-version-tags='1'] .vchip").length).toBe(4);
    const more = document.querySelector<HTMLButtonElement>(".vtag-more")!;
    expect(more.textContent).toBe("+2");
    expect(more.title).toBe("t5, t6");
    flushSync(() => more.click());
    expect(document.querySelectorAll("[data-version-tags='1'] .vchip").length).toBe(6);

    // Shift-click t1 to exclude the only version -> empty state shows with Clear filter.
    flushSync(() => document.querySelector<HTMLButtonElement>("button[aria-label='Filter by tag t1']")!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, shiftKey: true })));
    expect(listedVersions()).toEqual([]);
    expect(document.querySelector(".vempty")?.textContent).toContain("No versions match");
    flushSync(() => document.querySelector<HTMLButtonElement>(".vempty-clear")!.click());
    expect(listedVersions()).toEqual([1]);
  });

  it("adds and removes tags inline via the version tags API, keeps focus inside the panel, and reports errors", async () => {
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

    const onVersionTags = vi.fn();
    render({ mayEdit: true, onVersionTags });
    const panel = document.querySelector<HTMLElement>(".vmenu")!;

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
    // Focus stays inside the panel after adding a tag.
    await vi.waitFor(() => expect(panel.contains(document.activeElement)).toBe(true));

    // Remove tag on v2 -> does not toggle the filter, keeps focus in the panel.
    const removeBtn = document.querySelector<HTMLButtonElement>("button[aria-label='Remove tag demo from v2']")!;
    flushSync(() => removeBtn.click());
    await vi.waitFor(() => expect(onVersionTags).toHaveBeenCalledWith(2, ["rc1"]));
    expect(calls[1]).toEqual({
      method: "DELETE",
      url: `/api/artifacts/${ID}/versions/2/tags/demo`,
      body: undefined,
      auth: "Bearer tok",
    });
    expect(document.querySelector(".vf-chips")).toBeNull();
    await vi.waitFor(() => expect(panel.contains(document.activeElement)).toBe(true));

    // Error surfaces in role=alert and keeps focus on the input for correction.
    flushSync(() => document.querySelector<HTMLButtonElement>("button[aria-label='Add tag to v2']")!.click());
    const errInput = document.querySelector<HTMLInputElement>("input[aria-label='Add tag to v2']")!;
    errInput.value = "bad\u200b";
    errInput.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync(() => errInput.form!.dispatchEvent(new SubmitEvent("submit", { cancelable: true })));
    await vi.waitFor(() => expect(document.querySelector("[role=alert]")?.textContent).toBe("Tags must be 1–64 characters without slashes or control characters."));
    await vi.waitFor(() => expect(document.activeElement).toBe(errInput));
  });

  it("layers Escape: inline editor first, then Tag filter picker, then panel close", async () => {
    const onClose = vi.fn();
    render({ mayEdit: true, onClose });

    // Open Tag filter picker AND inline tag editor.
    const pickerBtn = document.querySelector<HTMLButtonElement>("button.vf-facet")!;
    flushSync(() => pickerBtn.click());
    expect(document.querySelector("input[role='combobox']")).not.toBeNull();

    flushSync(() => document.querySelector<HTMLButtonElement>("button[aria-label='Add tag to v2']")!.click());
    const input = document.querySelector<HTMLInputElement>("input[aria-label='Add tag to v2']")!;

    // 1st Escape cancels inline edit only.
    flushSync(() => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(document.querySelector("input[aria-label='Add tag to v2']")).toBeNull();
    expect(document.querySelector("input[role='combobox']")).not.toBeNull();
    expect(onClose).not.toHaveBeenCalled();

    // 2nd Escape closes the Tag filter picker without closing the dialog.
    const dialog = document.querySelector<HTMLElement>("[role=dialog]")!;
    flushSync(() => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(document.querySelector("input[role='combobox']")).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(pickerBtn);

    // 3rd Escape closes the panel.
    flushSync(() => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("reads live versionTags overrides via ctl while preserving newly loaded versions and taking tagTicket before POST", async () => {
    let tickets = 0;
    let resolvePost!: (res: Response) => void;
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(r => { resolvePost = r; })));

    const versions = [
      { artifact_id: ID, n: 1, label: null, created_at: "2026-10-01T10:00:00Z", files: {}, tags: ["v1.0"] },
      { artifact_id: ID, n: 2, label: "Polish", created_at: "2026-10-01T11:00:00Z", files: {}, tags: ["demo"] },
    ];
    let currentState = {
      data: {
        artifact: { id: ID, title: "T", description: null, icon: null, updated_at: "x", current_version: 2, pinned: false, may_edit: true, may_tag: true, tags: [] },
        versions,
      },
      tags: { tags: [], may: true, versionTags: { 1: ["v1.0"], 2: ["demo"] } },
      deleted: false,
    } as unknown as ViewState;
    const store = writable(currentState);
    const setTagsCalls: Array<{ t: number; v: unknown }> = [];
    const fakeCtl = {
      id: ID,
      disposed: false,
      state: { subscribe: store.subscribe, get: () => currentState },
      tagTicket: () => ++tickets,
      setTags: (t: number, v: ViewState["tags"]) => {
        setTagsCalls.push({ t, v });
        currentState = { ...currentState, tags: v };
        store.set(currentState);
      },
    } as unknown as ArtifactController;

    // Even when s.tags.versionTags only has entries for v1 and v2, a newly loaded v3 in input.versions still appears.
    const withV3 = [
      ...versions,
      { artifact_id: ID, n: 3, label: "New", created_at: "2026-10-01T12:00:00Z", files: {}, tags: ["fresh"] },
    ];
    render({ input: baseInput({ versions: withV3, latest: 3, shown: 3, ctl: fakeCtl }) });
    expect(listedVersions()).toEqual([3, 2, 1]);
    expect(document.querySelector("[data-version-tags='3']")?.textContent).toContain("fresh");

    // Start adding a tag on v2: tagTicket() is taken immediately BEFORE the POST resolves.
    flushSync(() => document.querySelector<HTMLButtonElement>("button[aria-label='Add tag to v2']")!.click());
    const input = document.querySelector<HTMLInputElement>("input[aria-label='Add tag to v2']")!;
    input.value = "shipped";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync(() => input.form!.dispatchEvent(new SubmitEvent("submit", { cancelable: true })));
    expect(tickets).toBe(1);
    await vi.waitFor(() => expect(resolvePost).toBeTypeOf("function"));
    resolvePost(new Response(JSON.stringify({ artifact_id: ID, version: 2, tags: ["demo", "shipped"], changed: true }), { status: 200 }));
    await vi.waitFor(() => expect(setTagsCalls.length).toBe(1));
    expect(setTagsCalls[0].t).toBe(1);
    expect(document.querySelector("[data-version-tags='2']")?.textContent).toContain("shipped");
  });
});
