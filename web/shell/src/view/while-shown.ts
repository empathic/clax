// A limit that counts only while the viewer has the shell in view.
import { PART_TIMEOUT_MS, afterShowing } from "../../../bridge/src/part-loader";
import { after } from "../clock";

/** Runs `f` once the shell has shown for as long as a part of the page may
 * take to load, whole again each time it comes back into view. In the Clax
 * app (`app`), whose WebView may call itself hidden while the app shows it,
 * it always counts as showing. Returns its cancel. */
export const afterShown = (app: boolean, f: () => void): () => void => afterShowing(
  { setTimeout: (g, ms) => after(ms, g), clearTimeout: t => (t as (() => void) | undefined)?.() },
  {
    now: () => app || document.visibilityState !== "hidden",
    onChange: g => {
      document.addEventListener("visibilitychange", g);
      return () => document.removeEventListener("visibilitychange", g);
    },
  }, PART_TIMEOUT_MS, f);
