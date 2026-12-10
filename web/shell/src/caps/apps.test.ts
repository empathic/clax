import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ShellToBridge } from "../../../bridge/src/protocol";
import { forgetBudgets } from "./budget";
import { type DeviceCall, deviceLink } from "./device-link";
import { CapError } from "./errors";
import { CapabilityHost, type CapEnv } from "./host";
import { REGISTRY } from "./registry";

let strictVerdict: "ok" | "no_gesture" | "shell_input_recent" = "ok";
let nowMs = 1_000_000;

vi.mock("./gesture", async orig => ({
  ...(await orig<typeof import("./gesture")>()),
  frameGestureStrict: () => strictVerdict,
}));

vi.mock("../clock", async orig => ({
  ...(await orig<typeof import("../clock")>()),
  wall: () => nowMs,
}));

function env(declared: CapEnv["declared"]) {
  const posted: ShellToBridge[] = [];
  const e: CapEnv = {
    aid: "7q3k9mzx2b4t",
    version: 1,
    pinned: false,
    token: "t",
    viewer: async () => ({ publicId: "u_00000000000000000000aa", name: "Alex" }),
    declared,
    prompt: vi.fn(async () => "allow" as const),
    post: m => posted.push(m),
    reload: vi.fn(),
  };
  return { e, posted };
}

function link() {
  const sent: (Omit<DeviceCall, "id"> & { resolve(v: unknown): void; reject(e: unknown): void })[] = [];
  deviceLink.call = (cap, method, args) => new Promise((resolve, reject) => {
    sent.push({ cap, method, args, resolve, reject });
  });
  return sent;
}

const granted = (m: ShellToBridge | undefined) => (m as { granted?: boolean } | undefined)?.granted;

describe("the apps and edit_apps capabilities", () => {
  beforeEach(() => {
    sessionStorage.clear();
    forgetBudgets();
    strictVerdict = "ok";
    nowMs = 1_000_000;
  });

  afterEach(() => {
    deviceLink.call = null;
    deviceLink.events.clear();
  });

  it("are available only when declared and in app mode", async () => {
    const outside = env({ apps: {}, edit_apps: {} });
    const outsideHost = new CapabilityHost(Promise.resolve(outside.e), REGISTRY, null);
    await outsideHost.handle({ type: "clax:use", id: "u1", name: "apps" });
    await outsideHost.handle({ type: "clax:use", id: "u2", name: "edit_apps" });
    expect(granted(outside.posted[0])).toBe(false);
    expect(granted(outside.posted[1])).toBe(false);

    link();
    const undeclared = env({ db: {} });
    const undeclaredHost = new CapabilityHost(Promise.resolve(undeclared.e), REGISTRY, null);
    await undeclaredHost.handle({ type: "clax:use", id: "u3", name: "apps" });
    await undeclaredHost.handle({ type: "clax:use", id: "u4", name: "edit_apps" });
    expect(granted(undeclared.posted[0])).toBe(false);
    expect(granted(undeclared.posted[1])).toBe(false);

    const declared = env({ apps: {}, edit_apps: {} });
    const declaredHost = new CapabilityHost(Promise.resolve(declared.e), REGISTRY, null);
    await declaredHost.handle({ type: "clax:use", id: "u5", name: "apps" });
    await declaredHost.handle({ type: "clax:use", id: "u6", name: "edit_apps" });
    expect(granted(declared.posted[0])).toBe(true);
    expect(granted(declared.posted[1])).toBe(true);
  });

  it("apps.list forwards without a gesture and rejects unexpected arguments", async () => {
    strictVerdict = "no_gesture";
    const sent = link();
    const { e, posted } = env({ apps: {} });
    const host = new CapabilityHost(Promise.resolve(e), REGISTRY, null);

    await host.handle({ type: "clax:call", id: "b1", ns: "apps", method: "list", args: ["extra"] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "bad_request" } });
    expect(sent).toHaveLength(0);

    const pending = host.handle({ type: "clax:call", id: "c1", ns: "apps", method: "list", args: [] });
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ cap: "apps", method: "list", args: [] });
    sent[0].resolve([{ id: "7q3k9mzx2b4t", title: "Hub", self: true }]);
    await pending;
    expect(posted.at(-1)).toEqual({
      type: "clax:call-result",
      id: "c1",
      ok: true,
      value: [{ id: "7q3k9mzx2b4t", title: "Hub", self: true }],
    });
  });

  it("relays apps/change events from deviceLink.events and stops on dispose", async () => {
    const sent = link();
    const { e, posted } = env({ apps: {} });
    const host = new CapabilityHost(Promise.resolve(e), REGISTRY, null);
    const pending = host.handle({ type: "clax:call", id: "c1", ns: "apps", method: "list", args: [] });
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    sent[0].resolve([]);
    await pending;

    for (const f of [...deviceLink.events]) {
      f({ cap: "apps", name: "change", data: [{ id: "8r4m0nay3c5v" }] });
      f({ cap: "apps", name: "other", data: [] });
      f({ cap: "home", name: "apps", data: [] });
      f({ cap: "apps", name: "change", data: "not-an-array" });
    }
    expect(posted.filter(m => m.type === "clax:event")).toEqual([
      { type: "clax:event", ns: "apps", topic: "change", data: [{ id: "8r4m0nay3c5v" }] },
    ]);

    host.dispose();
    expect(deviceLink.events.size).toBe(0);
  });

  it("edit_apps.read validates target ID and forwards without a gesture", async () => {
    strictVerdict = "no_gesture";
    const sent = link();
    const { e, posted } = env({ edit_apps: {} });
    const host = new CapabilityHost(Promise.resolve(e), REGISTRY, null);

    await host.handle({ type: "clax:call", id: "b1", ns: "edit_apps", method: "read", args: [123] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "bad_request" } });
    expect(sent).toHaveLength(0);

    const pending = host.handle({ type: "clax:call", id: "c1", ns: "edit_apps", method: "read", args: ["8r4m0nay3c5v"] });
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ cap: "edit_apps", method: "read", args: ["8r4m0nay3c5v"] });
    sent[0].resolve({ id: "8r4m0nay3c5v", version: 2, files: { "index.html": "<h1>Hi</h1>" }, allFiles: ["index.html"] });
    await pending;
    expect(posted.at(-1)).toMatchObject({ ok: true, value: { id: "8r4m0nay3c5v", version: 2 } });
  });

  it("edit_apps.publish enforces strict gesture, validates options, enforces rate limit, and preserves conflict current", async () => {
    const sent = link();
    const { e, posted } = env({ edit_apps: {} });
    const host = new CapabilityHost(Promise.resolve(e), REGISTRY, null);

    strictVerdict = "no_gesture";
    await host.handle({ type: "clax:call", id: "g1", ns: "edit_apps", method: "publish", args: ["8r4m0nay3c5v", { ifVersion: 1 }] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "no_gesture" } });

    strictVerdict = "shell_input_recent";
    await host.handle({ type: "clax:call", id: "g2", ns: "edit_apps", method: "publish", args: ["8r4m0nay3c5v", { ifVersion: 1 }] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "shell_input_recent" } });

    strictVerdict = "ok";
    for (const badOpts of [
      null,
      {},
      { ifVersion: 0 },
      { ifVersion: 1.5 },
      { ifVersion: 1, files: "bad" },
      { ifVersion: 1, files: { "a.js": 42 } },
      { ifVersion: 1, title: 99 },
    ]) {
      await host.handle({ type: "clax:call", id: "bad", ns: "edit_apps", method: "publish", args: ["8r4m0nay3c5v", badOpts] });
      expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "bad_request" } });
    }
    expect(sent).toHaveLength(0);

    // First publish succeeds and forwards cleaned payload.
    const first = host.handle({
      type: "clax:call",
      id: "p1",
      ns: "edit_apps",
      method: "publish",
      args: ["8r4m0nay3c5v", { ifVersion: 2, files: { "style.css": "body{}", "old.js": null }, title: "Updated", extraIgnored: true }],
    });
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({
      cap: "edit_apps",
      method: "publish",
      args: ["8r4m0nay3c5v", { ifVersion: 2, files: { "style.css": "body{}", "old.js": null }, title: "Updated" }],
    });
    sent[0].resolve({ id: "8r4m0nay3c5v", version: 3 });
    await first;
    expect(posted.at(-1)).toEqual({ type: "clax:call-result", id: "p1", ok: true, value: { id: "8r4m0nay3c5v", version: 3 } });

    // Within 2 s gap for the same target -> rate_limited.
    nowMs += 1_000;
    await host.handle({ type: "clax:call", id: "p2", ns: "edit_apps", method: "publish", args: ["8r4m0nay3c5v", { ifVersion: 3 }] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "rate_limited" } });

    // Another target has its own bucket.
    const otherTarget = host.handle({ type: "clax:call", id: "p3", ns: "edit_apps", method: "publish", args: ["9s5n1pbz4d6w", { ifVersion: 1 }] });
    await vi.waitFor(() => expect(sent).toHaveLength(2));
    sent[1].reject(new CapError("conflict", "App is now at version 5 (expected 1)."));
    await otherTarget;
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "conflict", current: 5 } });

    // After 2 s gap passes, the first target can publish again up to 10/min.
    for (let i = 1; i < 10; i++) {
      nowMs += 2_000;
      const p = host.handle({ type: "clax:call", id: `b${i}`, ns: "edit_apps", method: "publish", args: ["8r4m0nay3c5v", { ifVersion: i + 2 }] });
      await vi.waitFor(() => expect(sent).toHaveLength(i + 2));
      sent.at(-1)!.resolve({ id: "8r4m0nay3c5v", version: i + 3 });
      await p;
    }
    nowMs += 2_000;
    await host.handle({ type: "clax:call", id: "p11", ns: "edit_apps", method: "publish", args: ["8r4m0nay3c5v", { ifVersion: 12 }] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "rate_limited" } });
  });

  it("edit_apps.request enforces strict gesture, validates prompt, and enforces per-tab rate limit", async () => {
    const sent = link();
    const { e, posted } = env({ edit_apps: {} });
    const host = new CapabilityHost(Promise.resolve(e), REGISTRY, null);

    strictVerdict = "no_gesture";
    await host.handle({ type: "clax:call", id: "r0", ns: "edit_apps", method: "request", args: ["8r4m0nay3c5v", { prompt: "Add dark mode" }] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "no_gesture" } });

    strictVerdict = "shell_input_recent";
    await host.handle({ type: "clax:call", id: "r1", ns: "edit_apps", method: "request", args: ["8r4m0nay3c5v", { prompt: "Add dark mode" }] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "shell_input_recent" } });

    strictVerdict = "ok";
    for (const bad of [null, {}, { prompt: "" }, { prompt: "   " }, { prompt: 7 }, { prompt: "a".repeat(4001) }]) {
      await host.handle({ type: "clax:call", id: "rb", ns: "edit_apps", method: "request", args: ["8r4m0nay3c5v", bad] });
      expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "bad_request" } });
    }
    expect(sent).toHaveLength(0);

    const req = host.handle({ type: "clax:call", id: "r2", ns: "edit_apps", method: "request", args: ["8r4m0nay3c5v", { prompt: "  Add dark mode  " }] });
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ cap: "edit_apps", method: "request", args: ["8r4m0nay3c5v", { prompt: "Add dark mode" }] });
    sent[0].resolve({ id: "8r4m0nay3c5v", threadId: "t1", queued: true });
    await req;
    expect(posted.at(-1)).toEqual({ type: "clax:call-result", id: "r2", ok: true, value: { id: "8r4m0nay3c5v", threadId: "t1", queued: true } });

    // Within 5 s gap -> rate_limited.
    nowMs += 4_000;
    await host.handle({ type: "clax:call", id: "r3", ns: "edit_apps", method: "request", args: ["9s5n1pbz4d6w", { prompt: "Hi" }] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "rate_limited" } });

    // 4 more at 5 s spacing succeed, then 6th within the minute is rate_limited.
    for (let i = 1; i < 5; i++) {
      nowMs += 5_000;
      const p = host.handle({ type: "clax:call", id: `rq${i}`, ns: "edit_apps", method: "request", args: ["8r4m0nay3c5v", { prompt: `Change ${i}` }] });
      await vi.waitFor(() => expect(sent).toHaveLength(i + 1));
      sent.at(-1)!.resolve({ id: "8r4m0nay3c5v", threadId: `t${i}`, queued: true });
      await p;
    }
    nowMs += 5_000;
    await host.handle({ type: "clax:call", id: "r6", ns: "edit_apps", method: "request", args: ["8r4m0nay3c5v", { prompt: "Too many" }] });
    expect(posted.at(-1)).toMatchObject({ ok: false, error: { code: "rate_limited" } });
  });
});
