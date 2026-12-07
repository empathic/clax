// The `home`, `apps`, and `edit_apps` namespaces (clax-extensions.d.ts
// `ClaxExtensions.Home`, `Apps`, `EditApps`), built whole in the caps part:
// each method is a plain shell call, and `home` / `apps` also expose
// `on(name, fn)` for the shell's pushes.
import type { Rpc } from "../rpc";

export const HOME_METHODS = ["apps", "makes", "unread", "needsKey", "open", "openMake", "newApp", "menu", "openInbox", "openSettings", "importApp", "getApps", "shown", "tiles", "chrome"] as const;
export const APPS_METHODS = ["list"] as const;
export const EDIT_APPS_METHODS = ["read", "publish", "request"] as const;

const METHODS = {
  home: HOME_METHODS,
  apps: APPS_METHODS,
  edit_apps: EDIT_APPS_METHODS,
} as const;

export type AppCapName = keyof typeof METHODS;

export function appNamespace(name: AppCapName, rpc: Pick<Rpc, "call" | "on">): Readonly<Record<string, unknown>> {
  const ns: Record<string, unknown> = name === "edit_apps" ? {} : { on: (e: string, fn: (v: unknown) => void) => rpc.on(name, e, fn) };
  for (const m of METHODS[name]) ns[m] = (...a: unknown[]) => rpc.call(name, m, a);
  return Object.freeze(ns);
}

export const homeNamespace = (rpc: Pick<Rpc, "call" | "on">): Readonly<Record<string, unknown>> => appNamespace("home", rpc);
