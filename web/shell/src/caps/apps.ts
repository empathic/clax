// The `apps` and `edit_apps` capabilities in the Clax app (contract:
// clax-extensions.d.ts, `ClaxExtensions.Apps` and `ClaxExtensions.EditApps`),
// loaded lazily on a page's first call off the artifact entry.
//
// Calls travel over `deviceLink` (`device` / `deviceResult` / `deviceEvent`
// in app/host.ts). `apps.list()` and `edit_apps.read(id)` need no gesture;
// `edit_apps.publish` and `edit_apps.request` enforce the strict gesture
// tier (`frameGestureStrict`, judged at call arrival) and per-tab rate
// budgets (`takeSlot`). `apps.on("change", fn)` hears `{cap: "apps",
// name: "change", data}` events pushed by the Clax app while the caller
// holds an active allow grant.
import { seconds, takeSlot } from "./budget";
import { deviceLink } from "./device-link";
import { CapError } from "./errors";
import { type ArrivalGesture, SHELL_QUIET_MS, frameGestureStrict } from "./gesture";
import type { HandlerFactory } from "./host";

/** Shortest time between two cross-app publishes to one target from one tab. */
export const PUBLISH_GAP_MS = 2_000;
/** Most cross-app publishes to one target from one tab in any minute. */
export const PUBLISH_PER_MINUTE = 10;
/** Shortest time between two cross-app AI requests from one tab. */
export const REQUEST_GAP_MS = 5_000;
/** Most cross-app AI requests from one tab in any minute. */
export const REQUEST_PER_MINUTE = 5;
/** Longest prompt accepted by `edit_apps.request`, in Unicode code points. */
export const MAX_PROMPT_CHARS = 4_000;

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === "object" && !Array.isArray(v) && Object.getPrototypeOf(v) === Object.prototype;
}

function checkId(method: string, v: unknown): string {
  if (typeof v !== "string" || v.length === 0 || v.length > 64) {
    throw new CapError("bad_request", `edit_apps.${method} takes a target app ID`);
  }
  return v;
}

function checkStrict(method: string, gesture?: ArrivalGesture): void {
  const g = gesture?.strict ?? frameGestureStrict();
  if (g === "no_gesture") {
    throw new CapError("no_gesture", `edit_apps.${method} needs the person's tap or key press in the page; call it from a click handler`);
  }
  if (g === "shell_input_recent") {
    throw new CapError(
      "shell_input_recent",
      `edit_apps.${method} cannot run within ${SHELL_QUIET_MS / 1000} s of input to the Clax window; ask the person to tap again`,
    );
  }
}

function checkPublishOptions(raw: unknown): Record<string, unknown> {
  if (!isPlainObject(raw)) {
    throw new CapError("bad_request", "edit_apps.publish takes an options object with ifVersion");
  }
  const { ifVersion, files, title, description, icon, label, note } = raw;
  if (typeof ifVersion !== "number" || !Number.isInteger(ifVersion) || ifVersion < 1) {
    throw new CapError("bad_request", "edit_apps.publish requires a positive integer ifVersion");
  }
  const out: Record<string, unknown> = { ifVersion };
  if (files !== undefined) {
    if (!isPlainObject(files)) {
      throw new CapError("bad_request", "edit_apps.publish files must be a map of path to string or null");
    }
    const cleanFiles: Record<string, string | null> = {};
    for (const [path, value] of Object.entries(files)) {
      if (value !== null && typeof value !== "string") {
        throw new CapError("bad_request", `edit_apps.publish files[${JSON.stringify(path)}] must be a string or null`);
      }
      cleanFiles[path] = value;
    }
    out.files = cleanFiles;
  }
  for (const [k, v] of [["title", title], ["description", description], ["icon", icon], ["label", label], ["note", note]] as const) {
    if (v !== undefined) {
      if (typeof v !== "string") {
        throw new CapError("bad_request", `edit_apps.publish ${k} must be a string`);
      }
      out[k] = v;
    }
  }
  return out;
}

function checkRequestOptions(raw: unknown): { prompt: string } {
  if (!isPlainObject(raw) || typeof raw.prompt !== "string") {
    throw new CapError("bad_request", "edit_apps.request takes {prompt: string}");
  }
  const prompt = raw.prompt.trim();
  const len = [...prompt].length;
  if (len === 0 || len > MAX_PROMPT_CHARS) {
    throw new CapError("bad_request", `edit_apps.request prompt must be 1 to ${MAX_PROMPT_CHARS} characters`);
  }
  return { prompt };
}

export const appsHandler: HandlerFactory = env => {
  const onEvent = (a: unknown) => {
    const e = (a && typeof a === "object" ? a : {}) as { cap?: unknown; name?: unknown; data?: unknown };
    if (e.cap !== "apps" || e.name !== "change" || !Array.isArray(e.data)) return;
    env.post({ type: "clax:event", ns: "apps", topic: "change", data: e.data });
  };
  deviceLink.events.add(onEvent);
  return {
    call(method, args) {
      if (method !== "list") {
        return Promise.reject(new CapError("capability_removed", `apps.${String(method)} is not part of this runtime`));
      }
      if (args.length > 0) {
        return Promise.reject(new CapError("bad_request", "apps.list takes no arguments"));
      }
      const call = deviceLink.call;
      if (!call) {
        return Promise.reject(new CapError("unavailable", "apps is available only in the Clax app"));
      }
      return call("apps", "list", []);
    },
    dispose() {
      deviceLink.events.delete(onEvent);
    },
  };
};

export const editAppsHandler: HandlerFactory = env => ({
  async call(method, args, gesture) {
    switch (method) {
      case "read": {
        const id = checkId("read", args[0]);
        const call = deviceLink.call;
        if (!call) throw new CapError("unavailable", "edit_apps is available only in the Clax app");
        return call("edit_apps", "read", [id]);
      }
      case "publish": {
        checkStrict("publish", gesture);
        const id = checkId("publish", args[0]);
        const options = checkPublishOptions(args[1]);
        const call = deviceLink.call;
        if (!call) throw new CapError("unavailable", "edit_apps is available only in the Clax app");
        const wait = takeSlot(`clax.edit-apps-publish.v1:${env.aid}:${id}`, {
          gapMs: PUBLISH_GAP_MS,
          perWindow: { n: PUBLISH_PER_MINUTE, ms: 60_000 },
        });
        if (wait > 0) {
          throw new CapError("rate_limited", `publishing to this app too often; wait ${seconds(wait)} s`);
        }
        try {
          return await call("edit_apps", "publish", [id, options]);
        } catch (e) {
          if (e instanceof CapError && e.code === "conflict" && e.extra.current === undefined) {
            const m = /version (\d+)/.exec(e.message);
            if (m) throw new CapError("conflict", e.message, { current: Number(m[1]) });
          }
          throw e;
        }
      }
      case "request": {
        checkStrict("request", gesture);
        const id = checkId("request", args[0]);
        const options = checkRequestOptions(args[1]);
        const call = deviceLink.call;
        if (!call) throw new CapError("unavailable", "edit_apps is available only in the Clax app");
        const wait = takeSlot(`clax.edit-apps-request.v1:${env.aid}`, {
          gapMs: REQUEST_GAP_MS,
          perWindow: { n: REQUEST_PER_MINUTE, ms: 60_000 },
        });
        if (wait > 0) {
          throw new CapError("rate_limited", `requesting changes too often; wait ${seconds(wait)} s`);
        }
        return call("edit_apps", "request", [id, options]);
      }
      default:
        throw new CapError("capability_removed", `edit_apps.${String(method)} is not part of this runtime`);
    }
  },
});
