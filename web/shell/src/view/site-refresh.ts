// A content frame's pass made again in the background, before the site
// would need its holder proved again (the access design of 2026-12-17,
// rule 5: a pass proved more than an hour ago renews only with a ticket).
// A hidden frame of the same site runs the frame's own handshake: the
// site's `/_clax/session/start` posts its state, the shell asks a code for
// it, and the hidden frame redeems the code at `/_clax/session`. Framed
// by the same shell, its cookie lands in the content frame's partitioned
// jar, so the page's next request (and its sockets' next connection)
// carries the fresh pass, and the page itself is left alone; the shell
// then tells the page's room script, which connects with it once more if
// its socket was refused (`onMade`).
//
// Timers do not run while the computer sleeps: a page back after being
// asleep or offline (its document visible again, or the browser online
// again) whose pass was last made more than `REFRESH_MS` ago by the wall
// clock makes it again at once, and the timer starts over from there.
import { acceptSiteState } from "../bridge-link";
import { after, wall } from "../clock";
import { onHostVisibility, visibility } from "../visibility";

/** How often a live content frame's pass is made again: inside the hour
 * after which a pass renews only with a ticket. */
export const REFRESH_MS = 50 * 60 * 1000;
/** How long a background handshake may take before it is given up. */
export const REFRESH_GIVE_UP_MS = 30 * 1000;
/** Where the hidden frame lands once its code is redeemed: a site path
 * that answers without the page. */
const LANDING = "/_clax/healthz";

export interface RefreshDeps {
  /** The site's origin. */
  origin: string;
  /** A code for this browser's pass bound to the site's `state` (the
   * shell's `POST /api/artifacts/<id>/pass`); anything but a string is
   * no code. */
  codeFor(state: string): Promise<unknown>;
  /** Where the hidden frame goes; `document.body` by default. */
  parent?: HTMLElement;
  /** Told each time a background handshake landed: the content frame's
   * cookie holds the new pass. */
  onMade?(): void;
}

/** The background handshakes of one content frame: every [`REFRESH_MS`]
 * while it is started, when its page wakes or comes back online with its
 * pass older than that ([`SiteRefresh.wake`]), and at
 * [`SiteRefresh.now`]. One runs at a time. */
export class SiteRefresh {
  private timer: (() => void) | null = null;
  private running: Promise<boolean> | null = null;
  private stopped = false;
  /** When the frame's pass was last made (the wall clock): its own
   * handshake, which landed as this was started, or a background one. */
  private madeAt = wall();
  /** When a wake last ran a handshake (the wall clock). */
  private wokeAt = -Infinity;
  private readonly onVisible = (): void => { if (!visibility.hidden(document)) this.wake(); };
  private readonly onOnline = (): void => this.wake();
  /** Removes the wake listeners, while they listen. */
  private unlisten: (() => void) | null = null;

  constructor(private readonly deps: RefreshDeps) {}

  /** The frame's own handshake landed: its pass was made now. Makes it
   * again every [`REFRESH_MS`] from now, and when the page wakes, until
   * stopped. */
  made(): void {
    this.madeAt = wall();
    this.start();
  }

  /** Makes the pass again every [`REFRESH_MS`] from now, and when the page
   * wakes, until stopped. */
  start(): void {
    if (this.stopped) return;
    this.timer?.();
    this.timer = after(REFRESH_MS, () => {
      this.timer = null;
      void this.now().finally(() => this.start());
    }, "site pass refresh");
    if (!this.unlisten) {
      // The document's visibility, or in the Clax app its host's word.
      document.addEventListener("visibilitychange", this.onVisible);
      addEventListener("online", this.onOnline);
      const host = onHostVisibility(this.onVisible);
      this.unlisten = () => {
        document.removeEventListener("visibilitychange", this.onVisible);
        removeEventListener("online", this.onOnline);
        host();
      };
    }
  }

  /** Stops the timer, the wake listeners and any handshake in flight. */
  stop(): void {
    this.stopped = true;
    this.timer?.();
    this.timer = null;
    this.unlisten?.();
    this.unlisten = null;
  }

  /** The page is back (visible again, or online): when its pass was made
   * more than [`REFRESH_MS`] ago (the timer did not run while it slept),
   * makes it again once and starts the timer over from it. A wake while a
   * handshake runs, or within [`REFRESH_GIVE_UP_MS`] of the last wake's,
   * makes none. */
  wake(): void {
    if (this.stopped || this.running) return;
    const t = wall();
    if (t - this.madeAt < REFRESH_MS || t - this.wokeAt < REFRESH_GIVE_UP_MS) return;
    this.wokeAt = t;
    void this.now().finally(() => this.start());
  }

  /** Runs a background handshake now (or joins the one running): whether
   * the hidden frame redeemed a code. */
  now(): Promise<boolean> {
    this.running ??= this.once().then(ok => {
      if (ok) {
        this.madeAt = wall();
        this.deps.onMade?.();
      }
      return ok;
    }).finally(() => { this.running = null; });
    return this.running;
  }

  private once(): Promise<boolean> {
    const { origin, codeFor } = this.deps;
    if (this.stopped) return Promise.resolve(false);
    const el = document.createElement("iframe");
    el.hidden = true;
    el.setAttribute("aria-hidden", "true");
    el.tabIndex = -1;
    el.className = "site-refresh";
    return new Promise<boolean>(resolve => {
      let phase: "start" | "asking" | "code" = "start";
      const done = (ok: boolean) => {
        removeEventListener("message", onMessage);
        el.removeEventListener("load", onLoad);
        giveUp();
        el.remove();
        resolve(ok);
      };
      const giveUp = after(REFRESH_GIVE_UP_MS, () => done(false), "site pass refresh give-up");
      const onMessage = (e: MessageEvent) => {
        if (phase !== "start") return;
        const st = acceptSiteState(e, el.contentWindow, origin);
        if (!st) return;
        phase = "asking";
        codeFor(st.state).then(code => {
          if (this.stopped || typeof code !== "string" || !code) { done(false); return; }
          phase = "code";
          const q = new URLSearchParams({ code, state: st.state, next: LANDING });
          el.src = `${origin}/_clax/session?${q}`;
        }, () => done(false));
      };
      // The redemption's answer set the cookie; whatever it lands on loads.
      const onLoad = () => { if (phase === "code") done(true); };
      addEventListener("message", onMessage);
      el.addEventListener("load", onLoad);
      el.src = `${origin}/_clax/session/start?next=${encodeURIComponent(LANDING)}`;
      (this.deps.parent ?? document.body).append(el);
    });
  }
}
