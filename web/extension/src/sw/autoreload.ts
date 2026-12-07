// Automatic reload of live pages when an agent addresses or resolves a thread:
// debounces rapid consecutive updates into one `chrome.tabs.reload(tabId)`,
// enforces a minimum cooldown between automatic reloads, defers while the
// person is busy (open pick/composer, active text selection, or unsent panel
// draft), suppresses quiet snapshots until the reloaded document's overlay
// boots, and persists per-origin on/off preferences in `chrome.storage.local`.
import type { Thread } from "../../../shell/src/threads";
import type { PageView, ReloadState } from "../messages";

/** Debounce window that coalesces rapid agent updates into one reload. */
export const RELOAD_DEBOUNCE_MS = 350;
/** Minimum interval between consecutive automatic reloads of the same tab. */
export const RELOAD_COOLDOWN_MS = 1500;
/** Fallback timeout clearing `"reloading"` if Chrome never finishes booting the fresh overlay. */
export const RELOAD_SETTLE_MS = 10_000;
/** Key in `chrome.storage.local` storing per-origin auto-reload preferences (`Record<string, boolean>`). */
export const AUTO_RELOAD_KEY = "autoReload";
/** Most origins kept in the persisted auto-reload preference map (LRU-evicted). */
export const MAX_ORIGINS = 200;

const ORIGIN_RE = /^https?:\/\/[^/?#]+$/;
type Area = { get(k: string): Promise<Record<string, unknown>>; set(v: Record<string, unknown>): Promise<void> };

export type AutoReloadDeps = {
  /** Where per-origin preferences are persisted (`chrome.storage.local`). */
  local?: Area;
  /** Whether tab `tabId` is busy with user input (open pick, selection, or unsent panel draft). */
  isBusy(tabId: number): boolean;
  /** Reloads tab `tabId` (`chrome.tabs.reload`). When omitted, no automatic reload runs. */
  reloadTab?(tabId: number): Promise<void>;
  /** Called whenever a tab's `ReloadState` changes. */
  onStateChange?(tabId: number): void;
  now?(): number;
  after?(ms: number, fn: () => void): unknown;
  cancel?(handle: unknown): void;
};

type Entry = {
  state: ReloadState; origin: string | null; timer: unknown; lastAt: number | null;
  sawReset: boolean; dirty: boolean; run: number;
};

/** Whether a thread-list transition on an already-loaded live page signals an
 * agent change that warrants reloading the tab: an existing thread gained or
 * updated `addressed_pending.at`, or transitioned `open -> resolved` by an
 * agent (`resolved_by` starting with `"agent:"`). On merged pages, only
 * threads matching the tab's current pathname count. */
export function hasReloadChange(prev: Thread[], next: Thread[], page: PageView | null, tabUrl: string): boolean {
  if (!page || prev.length === 0) return false;
  let tabPath: string | null = null;
  if (page.merged) {
    try { tabPath = new URL(tabUrl).pathname; } catch { return false; }
  }
  const byId = new Map(prev.map(t => [t.id, t]));
  for (const t of next) {
    const old = byId.get(t.id);
    if (!old || (tabPath !== null && t.page_path !== tabPath)) continue;
    const at = t.addressed_pending?.at;
    if ((at && at !== old.addressed_pending?.at) || (old.status === "open" && t.status === "resolved" && !!t.resolved_by?.startsWith("agent:"))) return true;
  }
  return false;
}

export class AutoReload {
  private prefs = new Map<string, boolean>();
  private tabs = new Map<number, Entry>();
  private readonly now: () => number;
  private readonly after: (ms: number, fn: () => void) => unknown;
  private readonly clear: (handle: unknown) => void;

  constructor(private readonly d: AutoReloadDeps) {
    this.now = d.now ?? (() => Date.now());
    this.after = d.after ?? ((ms, fn) => setTimeout(fn, ms));
    this.clear = d.cancel ?? (h => clearTimeout(h as ReturnType<typeof setTimeout>));
  }

  /** Loads persisted per-origin preferences from `local`; invalid or missing data falls back to defaults. */
  async load(): Promise<void> {
    if (!this.d.local) return;
    try {
      const raw = (await this.d.local.get(AUTO_RELOAD_KEY))[AUTO_RELOAD_KEY];
      if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return;
      const merged = new Map<string, boolean>();
      for (const [k, v] of Object.entries(raw)) {
        if (ORIGIN_RE.test(k) && typeof v === "boolean" && !this.prefs.has(k)) merged.set(k, v);
      }
      for (const [k, v] of this.prefs) merged.set(k, v);
      while (merged.size > MAX_ORIGINS) merged.delete(merged.keys().next().value!);
      this.prefs = merged;
    } catch { /* storage unavailable: default ON */ }
  }

  /** Whether auto-reload is enabled for `origin` (default true). */
  isEnabled(origin: string): boolean { return this.prefs.get(origin) ?? true; }

  /** Persists the auto-reload preference for `origin` and cancels any pending or deferred reloads when turned off. */
  setEnabled(origin: string, on: boolean): void {
    if (!ORIGIN_RE.test(origin)) return;
    this.prefs.delete(origin);
    this.prefs.set(origin, on);
    while (this.prefs.size > MAX_ORIGINS) this.prefs.delete(this.prefs.keys().next().value!);
    if (this.d.local) void this.d.local.set({ [AUTO_RELOAD_KEY]: Object.fromEntries(this.prefs) }).catch(() => {});
    if (on) return;
    for (const [tabId, e] of this.tabs) {
      if (e.origin !== origin) continue;
      e.dirty = false;
      if (e.state === "scheduled" || e.state === "deferred") this.toIdle(tabId, e);
    }
  }

  /** The tab's current auto-reload state. */
  state(tabId: number): ReloadState { return this.tabs.get(tabId)?.state ?? "idle"; }
  /** Whether the tab is currently reloading due to auto-reload. */
  isReloading(tabId: number): boolean { return this.state(tabId) === "reloading"; }
  /** True while a reload is scheduled, deferred, or running, so the overlay does not snapshot the stale pre-reload DOM. */
  suppressSnapshot(tabId: number): boolean { return this.state(tabId) !== "idle"; }

  /** Signals a qualifying agent change on tab `tabId` (enabled for `origin`). */
  trigger(tabId: number, origin: string | null): void {
    if (!this.d.reloadTab || !origin || !this.isEnabled(origin)) return;
    const e = this.entryFor(tabId, origin);
    if (e.state === "reloading") { e.dirty = true; return; }
    if (e.state === "deferred" && this.d.isBusy(tabId)) return;
    this.schedule(tabId, e, RELOAD_DEBOUNCE_MS);
  }

  /** Re-checks busy state for a deferred tab and runs (or schedules after cooldown) the reload once idle. */
  checkBusy(tabId: number): void {
    const e = this.tabs.get(tabId);
    if (!e || e.state !== "deferred") return;
    if (e.origin && !this.isEnabled(e.origin)) { this.toIdle(tabId, e); return; }
    if (this.d.isBusy(tabId)) return;
    const rem = this.cooldown(e);
    if (rem <= 0) this.startReload(tabId, e);
    else this.schedule(tabId, e, rem);
  }

  /** Reloads tab `tabId` immediately, overriding busy deferral and cooldown. */
  reloadNow(tabId: number): void {
    if (!this.d.reloadTab) return;
    const e = this.entryFor(tabId, this.tabs.get(tabId)?.origin ?? null);
    if (e.state !== "reloading") this.startReload(tabId, e);
  }

  /** Cancels a scheduled or deferred reload on tab `tabId`. */
  cancel(tabId: number): void {
    const e = this.tabs.get(tabId);
    if (e && (e.state === "scheduled" || e.state === "deferred")) this.toIdle(tabId, e);
  }

  /** Marks `"reloading"` as having observed the new document, or cancels a pending/deferred reload (manual reload). */
  documentReset(tabId: number): void {
    const e = this.tabs.get(tabId);
    if (!e) return;
    if (e.state === "reloading") e.sawReset = true;
    else this.cancel(tabId);
  }

  /** Completes `"reloading"` after `documentReset`, ignoring stray routes from the unloading document. */
  overlayRoute(tabId: number): void {
    const e = this.tabs.get(tabId);
    if (!e || e.state !== "reloading" || !e.sawReset) return;
    this.stopTimer(e);
    e.lastAt = this.now();
    e.sawReset = false;
    const dirty = e.dirty;
    e.dirty = false;
    if (dirty && e.origin && this.isEnabled(e.origin)) this.schedule(tabId, e, RELOAD_DEBOUNCE_MS);
    else { e.state = "idle"; this.notify(tabId); }
  }

  /** Clears all reload state and timers for a closed or disabled tab. */
  close(tabId: number): void {
    const e = this.tabs.get(tabId);
    if (!e) return;
    this.stopTimer(e);
    this.tabs.delete(tabId);
  }

  private notify(tabId: number): void { if (this.d.onStateChange) this.d.onStateChange(tabId); }

  private toIdle(tabId: number, e: Entry): void {
    this.stopTimer(e);
    e.state = "idle";
    e.sawReset = false;
    e.dirty = false;
    this.notify(tabId);
  }

  private entryFor(tabId: number, origin: string | null): Entry {
    let e = this.tabs.get(tabId);
    if (!e) { e = { state: "idle", origin, timer: null, lastAt: null, sawReset: false, dirty: false, run: 0 }; this.tabs.set(tabId, e); }
    else if (origin !== null) e.origin = origin;
    return e;
  }

  private cooldown(e: Entry): number {
    return e.lastAt === null ? 0 : Math.max(0, RELOAD_COOLDOWN_MS - (this.now() - e.lastAt));
  }

  private stopTimer(e: Entry): void {
    if (e.timer === null) return;
    this.clear(e.timer);
    e.timer = null;
  }

  private schedule(tabId: number, e: Entry, minDelay: number): void {
    this.stopTimer(e);
    const prev = e.state;
    e.state = "scheduled";
    const run = ++e.run;
    e.timer = this.after(Math.max(minDelay, this.cooldown(e)), () => {
      if (this.tabs.get(tabId) !== e || e.run !== run || e.state !== "scheduled") return;
      e.timer = null;
      if (e.origin && !this.isEnabled(e.origin)) { this.toIdle(tabId, e); return; }
      if (this.d.isBusy(tabId)) { e.state = "deferred"; this.notify(tabId); return; }
      this.startReload(tabId, e);
    });
    if (prev !== "scheduled") this.notify(tabId);
  }

  private startReload(tabId: number, e: Entry): void {
    this.stopTimer(e);
    e.state = "reloading";
    e.sawReset = false;
    e.dirty = false;
    const run = ++e.run;
    const abort = () => { if (this.tabs.get(tabId) === e && e.run === run && e.state === "reloading") this.toIdle(tabId, e); };
    e.timer = this.after(RELOAD_SETTLE_MS, abort);
    this.notify(tabId);
    let p: Promise<void>;
    try { p = Promise.resolve(this.d.reloadTab!(tabId)); } catch (err) { p = Promise.reject(err); }
    void p.catch(abort);
  }
}
