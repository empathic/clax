// The way from the device capabilities (`notify`, `share`, `file`,
// `camera`, `location`; caps/device.ts), `home` (caps/home.ts), and
// `apps` / `edit_apps` (caps/apps.ts) to the Clax app that hosts the view.
// The app host (`app/host.ts`) sets `call` in app mode, outside the inspect
// view, and clears it when it is uninstalled; anywhere else it stays null
// and the capabilities are not available (`use()` resolves null). Kept apart
// from caps/device.ts so the artifact entry carries only this.

export type DeviceCap = "notify" | "share" | "file" | "camera" | "location";

/** A capability the app answers on this way: the device ones, `home`, `apps`, and `edit_apps`. */
export type LinkedCap = DeviceCap | "home" | "apps" | "edit_apps";

/** One call the app is asked to make. */
export type DeviceCall = { id: string; cap: LinkedCap; method: string; args: unknown[] };

/** `home` asks the app, once per view, whether this view is its home app
 * (`home.available`); a failed answer is no. Set with `call`.
 *
 * `call` asks the app to make `cap.method(...args)`: it resolves the app's
 * value or rejects with its coded error (a `CapError`). `events` hears what
 * the app pushes, as the app sent it (the host calls each; the handlers
 * check the shape): for a running `location.watch` `{watch, kind:
 * "update", value}` or `{watch, kind: "end", error: {code, message}}`,
 * for `home` `{cap: "home", name, data}`, and for `apps`
 * `{cap: "apps", name: "change", data}`. */
export const deviceLink: {
  call: ((cap: LinkedCap, method: string, args: unknown[]) => Promise<unknown>) | null;
  home?: (() => Promise<boolean>) | undefined;
  events: Set<(e: unknown) => void>;
  platform: Platform | null;
  hidden: Set<() => void>;
} = { call: null, events: new Set(), platform: null, hidden: new Set() };

/** The app's platform, as its `init` names it; set with `call`, null when
 * the app names none. On `"ios"` the shell makes `camera`, `file`, `share`
 * and `location` calls through WebKit itself (caps/webkit.ts), asking the
 * app only for the grant. */
export type Platform = "ios" | "android" | "macos";
export const PLATFORMS: readonly Platform[] = ["ios", "android", "macos"];

/** The app's answer to `call(cap, "grant", [])` (a device capability but
 * `notify`): whether the person allows app `cap`, asking them the first
 * time as any call would (a dismissed question rejects `dismissed`). For
 * `location`, `precise` says Precise or Approximate, and `shift` is the
 * install's grid shift (`[lat, lon]`, fractions of a cell) that an
 * approximate fix is snapped on (caps/coarsen.ts). `hidden` hears the app
 * stop showing the view (`setVisible(false)`). */
export type Grant = { allowed: boolean; precise?: boolean; shift?: [number, number] };
