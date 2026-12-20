// The Activity drawer's place and size for its controls (DrawerChrome.svelte,
// with the sidebar's lazy chunk): the prefs as this browser stored them
// (which the artifact page's head script applied before the first paint),
// checked and applied in place of what the head script applied, and each
// change applied to the page and remembered.
import { now } from "../clock";
import { type DrawerPrefs, DRAWER_KEY, applyPrefs, normal, readPrefs } from "../view/drawer-model";

const stored = normal(readPrefs());
applyPrefs(stored);
let prefs: DrawerPrefs = $state.raw(stored);

export const drawer = {
  get prefs(): DrawerPrefs { return prefs; },
  /** Shows `p`; `keep` also remembers it (a drag remembers where it ends). */
  set(p: DrawerPrefs, keep = true): void {
    prefs = p;
    applyPrefs(p);
    if (keep) try { localStorage.setItem(DRAWER_KEY, JSON.stringify(p)); } catch { /* this page only */ }
  },
};

/** How long a press of the strip's expand control waits for the drawer to
 * come: a later mount is not that press's. */
const MOTION_MS = 1000;
let pressed: number | null = null;

/** The expand motion: the strip's controls `mark` a press, and the drawer,
 * as it mounts, `take`s it once, to grow out of the strip
 * (DrawerChrome.svelte); a drawer that comes otherwise (a load, a pin, a
 * thread opened) does not move. */
export const motion = {
  mark(): void { pressed = now(); },
  take(): boolean { const m = pressed !== null && now() - pressed < MOTION_MS; pressed = null; return m; },
};
