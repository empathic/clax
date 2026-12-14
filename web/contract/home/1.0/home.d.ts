/**
 * The `home` capability, version 1.0 — the home screen's, served by the
 * Clax app to one app only: the one it shows as its home screen. Declare
 * it (`{"home": {}}`); declaring grants nothing. The namespace is
 * `clax.home`, and `await clax.home.available` is `false` in a browser,
 * in the draft preview and in every other app, so render a plain page
 * that says to open it in the Clax app first. The home app itself is
 * never in `apps()`.
 *
 * Calls that open something (`open`, `openMake`, `newApp`, `menu`,
 * `openInbox`, `openSettings`, `importApp`, `getApps`) must come from
 * the person's tap or key press in the page, or they reject
 * `no_gesture`; the reads, `chrome`, `shown` and `tiles` need none.
 *
 * Clax keeps its own home screen over the page until the page calls
 * `shown()`, and shows its own, with Undo last change and Reset, when
 * no `shown()` comes within 10 s of the page loading. Rejection codes are
 * `refused` (not the home app), `bad_request` (an ID not on the home
 * screen, a malformed rect, bad menu items), `no_gesture` or
 * `unavailable`.
 */
declare namespace ClaxHome {
  /** An app's icon: its own (`url`, an image URL to show in an `<img>`),
   * an emoji, an icon word (`chart`, `calendar`, `recipe`, …), or one or
   * two letters on a hue (0 to 359) of the app's own. */
  type Icon = { url: string } | { emoji: string } | { word: string } | { monogram: string; hue: number };

  interface Progress {
    done: number;
    total: number;
  }

  interface App {
    id: string;
    title: string;
    /** ISO 8601. */
    updatedAt: string;
    icon: Icon;
    /** How far its build is, while one goes. */
    build: Progress | null;
    /**
     * How a published app stands against its public copy, for its tile's
     * badge: live (☁), ahead (↑, newer here), update (↓, an update
     * waiting; the only warm badge), diverged (⑂, changed in both
     * places) or fork (⑂, a copy installed from someone else and changed
     * here); null when it is not published or the person kept their
     * changes. Absent from a Clax app older than this field: read it as
     * null.
     */
    sync?: "live" | "ahead" | "update" | "diverged" | "fork" | null;
  }

  interface Make {
    id: string;
    /** What the person asked for. */
    request: string;
    state: "making" | "offline" | "waiting" | "interrupted" | "failed";
    /** The features its plan has done, once the plan has any. */
    progress: Progress | null;
  }

  /** A tile's place on the page, in CSS pixels from the viewport's top left. */
  interface Rect {
    x: number;
    y: number;
    w: number;
    h: number;
  }

  /** The window the home screen is in, as `chrome()` answers it. */
  interface Chrome {
    /** The system Clax runs on. */
    platform: "android" | "macos" | "ios";
    /** `phone` on a narrow window (below 600 dp), `wide` on a tablet,
     * a foldable opened, a Chromebook or a desktop window. */
    form: "phone" | "wide";
    /** Whether the window's own toolbar carries the top bar, search and
     * New app, so the page draws none of them. */
    toolbar: boolean;
    /** The pointer in use: say "Click" for `mouse` (a mouse or a
     * trackpad), "Tap" for `touch`. */
    pointer: "touch" | "mouse";
    /** With `toolbar`, the text in the toolbar's search field (`""`
     * while it is empty): search the apps for it as for the page's own
     * field; each change comes as a `chrome` event. Missing where the
     * window has no toolbar search. */
    query?: string;
    /** `true` where `getApps()` shows Get my apps; offer it only then.
     * Missing where this Clax offers no Get my apps. */
    getApps?: boolean;
  }

  /** What `on(name)` hears: each topic's whole latest value. */
  interface Events {
    apps: App[];
    makes: Make[];
    unread: number;
    key: boolean;
    chrome: Chrome;
  }

  /** An item a home app adds to an app's menu. */
  interface MenuItem {
    /** What `menu` resolves with when the person picks it: 1 to 64 characters, each item its own. */
    id: string;
    /** What the menu shows: plain text, 1 to 32 characters. */
    label: string;
  }

  interface Home {
    /** The person's apps, newest first. */
    apps(): Promise<App[]>;
    /** The makes going on, waiting, interrupted or failed, newest first. */
    makes(): Promise<Make[]>;
    /** The inbox's unread count. */
    unread(): Promise<number>;
    /** Whether the Claude API key is missing (no app can be made). */
    needsKey(): Promise<boolean>;
    /** Opens app `id`, as a tap on its tile. */
    open(id: string): Promise<void>;
    /** Shows make `id`'s build view, or asks to make an interrupted one again. */
    openMake(id: string): Promise<void>;
    /** Shows the New app sheet; the make then appears in `makes()`. */
    newApp(): Promise<void>;
    /** Shows app `id`'s menu anchored at `rect`: the page's `items` (at
     * most 4) first, above a divider, then Clax's own (Open, Inspect,
     * Share app, Resume build). Resolves with the picked item's `id`, or
     * `null` when the person picked one of Clax's own or dismissed it.
     * Bad items reject `bad_request`. */
    menu(id: string, rect: Rect, options?: { items?: MenuItem[] }): Promise<string | null>;
    openInbox(): Promise<void>;
    openSettings(): Promise<void>;
    /** Opens the system picker to import a `.clax` app. */
    importApp(): Promise<void>;
    /** Shows Get my apps: the apps of the account the Clax app is signed
     * in to on a hosted Clax, to bring down, signing in there first
     * when it is not. Offer it only where
     * `chrome().getApps` is `true`. */
    getApps(): Promise<void>;
    /** Says the page has drawn the home screen: the grid with its apps,
     * the empty state or the load error. Call it once per load, after
     * the first such render (from an effect, not a tap). Resolves
     * `{opened: id}` when Clax opened app `id` from a tap on the image of
     * the home screen it showed until then (an open from the home screen,
     * as a tap on the tile), else `null`. */
    shown(): Promise<{ opened: string } | null>;
    /** Says where each app's tile is now, after each render that moves
     * them (and on scroll and resize): Clax keeps the last ones with an
     * image of the page, which it shows at once on its next start, and
     * opens the app under a tap on that image once the page is shown. At
     * most 512 tiles. */
    tiles(tiles: { id: string; rect: Rect }[]): Promise<void>;
    /** The window the page is in, and the pointer in use; `on("chrome")`
     * hears each change. An older Clax rejects it (`unavailable`, or it
     * is missing): treat that as `{form: "phone", toolbar: false,
     * pointer: "touch"}`. */
    chrome(): Promise<Chrome>;
    /** Calls `fn` with each change of topic `name`, after the page's
     * first `home` call; returns `stop`. A page that was covered hears
     * only the latest value. */
    on<K extends keyof Events>(name: K, fn: (value: Events[K]) => void): () => void;
  }
}

interface ClaxCapabilityMap {
  home: ClaxHome.Home & Capability;
}
