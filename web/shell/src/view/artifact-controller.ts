// The artifact view's state and behaviour, framework-free. Components render
// `state` and call the intent methods; the frame is a FrameHost the mount
// gives it.
import { type Anchor, type AnchorResult, INDEX_FILE, type ShellToBridge } from "../../../bridge/src/protocol";
import { approveCapabilities } from "../caps/approval";
import { ApiError, type Artifact, type Attention, type ContentSecurityPolicy, type PendingCapabilities, type SampleStatus, type ListedAgent, type TagRef, type Version, getArtifact, getToken } from "../api";
import { getDrafts, getSampleStatus, putLooked, putSeen, reachableAgents } from "./view-api";
import { acceptByeFromFrame, acceptFromFrame, acceptSiteState, helloMatches, sendToFrame } from "../bridge-link";
import type { Declared } from "../caps/availability";
import { pageAnchor } from "../caps/comments";
import { HINT_MS, PICK_ATTEST_WAIT_MS, afterHostAttestation, frameGesture, hostArrival, onShieldPress, pickHintAllowed, setForwardedKeys } from "../caps/gesture";
import { CapabilityHost, type CommentsUi, type DbJournal } from "../caps/host";
import { REQUEST_STUCK, connKept, connTrouble } from "../conn-notice";
import { Lifecycle, onPageCache, retrying } from "../lifecycle";
import { readJson, unreached } from "../trouble";
import { loadWait, onBack } from "../reach";
import { APPROVE_FAILED, ARTIFACT_FAILED, COPY_FAILED, LOAD_FAILED, OPEN_FAILED, PART_FAILED, POST_FAILED, REOPEN_FAILED, RESOLVE_FAILED, SEND_FAILED, SHEET_FAILED, failureText, report, scopedNotice } from "../failure";
import { nav } from "../nav";
import { type SiteHosts, artifactOrigin, pageSrc, startSrc } from "../origin";
import { appQuery, inspectQuery, parseShellPath, shellPath, threadQuery } from "../route";
import { type Thread, type Viewer, addComment, createThread, currentViewer, fetchThread, getViewer, listThreads, onViewer, reopenThread, resolveThread, seedViewer, sendBatch, sendToAgent, upsert } from "../threads";
import { after } from "../clock";
import { afterPaint, nextFrame } from "./after-paint";
import { keepPins, pinsShown } from "./pins-model";
import { EMPTY_SELECTION, type Selection, prune, toggle, unsent } from "./batch-model";
import { AnchorHandles } from "./anchor-handles";
import { BlockedSites, type Refused } from "./blocked";
import type { Decided } from "./changelog-model";
import { rallyOnce } from "./rally";
import type { Boot } from "./boot";
import { CAPTURE_LATE, type Draft, MAX_CLIP_BYTES, captureWait, nextDraft, respaced, withClip } from "./composer-model";
import type { ArtifactStream } from "./artifact-stream";
import { FrameGate } from "./frame-gate";
import type { PresenceView } from "./presence-model";
import type { Presence, PresenceReporter } from "./presence-reporter";
import type { FrameHost } from "./frame-host";
import { reportKey } from "../feedback/slot.svelte";
import { type KeyAction, holdKeysAcrossLoad, keyAction, keysHeldAtLoad, pageKeyAction } from "./keys";
import { keyboardTrail } from "./trail";
import { type Ask, promptQueue } from "./prompt-queue";
import { defaultTarget, rememberTarget } from "./send-target";
import { Store } from "./store";
import { type ThreadChange, ThreadSync } from "./thread-sync";
import { setUrl, validHash } from "./url";
import type { SetNotice } from "./viewer-name-model";
import type { LiveUi, LiveView } from "./live-view";
import type { AgentView, Working } from "./working-model";
import { waitingSend } from "./route-model";
import type { DraftChanged, DraftView } from "./draft-model";
import type { Drafts } from "./drafts";
import { decideInbox, decided as known, draftsKnown, firstInbox, questionsDecided, setUnread } from "./deciders.svelte";

/** `file` is the page the frame opens on, from the shell URL (`index.html` when it names none). */
/** How long a reopen asked of an unnamed viewer waits for its name. */
export const REOPEN_NAME_MS = 120_000;

export type ArtifactProps = { id: string; pinnedVersion: number | null; file?: string };
/** `attention` is the viewer's, when the request carried the viewer cookie. */
export type Loaded = { artifact: Artifact; versions: Version[]; attention?: Attention; site?: SiteHosts };
export type ViewState = {
  /** The version the shell URL pins, null for the latest (a prop). */
  pinnedVersion: number | null;
  /** The page the frame opens on, from the shell URL (a prop). */
  startFile: string;
  data: Loaded | null;
  error: string | null;
  /** The digest of the pending declaration whose bar "Not now" hid for this view; a new declaration shows its bar again. */
  approvalHidden: string | null;
  /** An approval is in flight. */
  approving: boolean;
  /** The declaration in force gained something the frame cannot be told live since it was served: the top bar offers Reload. */
  declarationStale: boolean;
  /** The artifact's site origin, undefined until the artifact is known. */
  origin: string | undefined;
  /** The page's own address on its site, when the frame could not open it
   * (its handshake refused): the stage offers it in a tab. */
  openInTab: string | null;
  /** The shell is reached at another machine's address (a connected
   * person's browser on the LAN) while the sites are a local daemon's,
   * `<id>.localhost`, which resolve on its machine alone: no page opens
   * here. */
  elsewhere: boolean;
  newer: number | null;
  deleted: boolean;
  commenting: boolean;
  panel: boolean;
  /** The comment pins and the open threads' highlights show in the page:
   * on by default for every clax, switched for this tab's session only
   * (`pinsShown`), and on again once the viewer posts a comment. */
  pins: boolean;
  /** The thread this view's composer last posted while the drawer was
   * collapsed to its strip, which says so beside it (ShellRail.svelte); null
   * until then. */
  posted?: string | null;
  /** The thread this view's composer last posted while the drawer was open:
   * its timeline row and its card say New until the viewer acts on it (opens
   * or closes its row, selects or replies on a thread) or collapses the
   * drawer; null until then. */
  fresh?: string | null;
  narrow: boolean;
  threads: Thread[];
  resolved: Record<string, AnchorResult>;
  draft: Draft | null;
  selected: string | null;
  /** The thread whose card or pin the pointer is over; it, else the selected
   * thread, is the frame's focus (a drawn area is outlined dashed). */
  hovered: string | null;
  /** Posts and sends to the agent in flight (an area compose waits for none). */
  busy: number;
  notice: string | null;
  /** A brief hint when the viewer's press did not count as their gesture in
   * the page (a mouse press on the shield, always; a refused pick in comment
   * mode, only when it can be the viewer's own press, `pickHintAllowed`): the
   * shell could not see the pointer move there since their input to it. */
  hint: string | null;
  me: Viewer | null;
  ask: Ask | null;
  /** The published file of the page in the frame, from its latest matching
   * hello (the URL's file until then): pins, anchor resolution, and scroll-to
   * apply to its threads only, and the shell URL names it. Null while the
   * frame shows a document that did not greet: no pins are drawn over it. */
  file: string | null;
  /** The sheet over the view: the keys (spec §8), or none. */
  sheet: "keys" | null;
  /** Who is working on the artifact now, from its view and then its `working` events. */
  working: Working[];
  /** The viewer's attention on this artifact; null without a viewer. */
  attention: Attention | null;
  /** The changelog this load decided (spec §8): the Addressed group, the
   * version button's dot and the summary line; null until the view is ready. */
  decided: Decided | null;
  /** "Rally of 10" (spec §8, "Look"): this load is this browser's first view of the artifact's tenth version. */
  rally: boolean;
  /** Who has the artifact open (spec §10, "Presence"), from the daemon. */
  presence: PresenceView[];
  /** Whether this viewer shares where they look ("Share where I'm looking"; per browser, on by default). */
  shareWhere: boolean;
  /** The menu open from the top bar. */
  menu: "versions" | "people" | null;
  /** The thread a viewer with no name asked to reopen: the people menu is open asking for the name. */
  askName: string | null;
  /** This viewer's looked-at marks on this artifact's threads (thread ID to when). */
  looked: Record<string, string>;
  /** The artifact's agents, live first and most recently active first, as
   * the daemon lists them: from the load, then from each refetch. */
  agents: AgentView[];
  /** The live agents an `@name` written here reaches (`GET
   * /api/agents?artifact=`), those not on the artifact included: null until
   * a composer first asks (`wantReach`), then refetched with the agents. */
  reach: ListedAgent[] | null;
  /** The threads ticked for a batch send (spec §8), in the order ticked. */
  selection: Selection;
  /** The note the selection bar sends with the batch. */
  batchNote: string;
  /** A batch send is in flight. */
  batchBusy: boolean;
  /** The agent handle every Send goes to (`defaultTarget`, or the viewer's
   * pick); null when no agent is live, and a Send then goes without `to`. */
  sendTo: string | null;
  /** This artifact's calls to Claude today and the cap, once the owner's
   * browser has asked the daemon (null until then, and on a LAN view). */
  sampleCalls: { n: number; cap: number | null } | null;
  /** The daemon had no live seat for this viewer (spec
   * 2026-10-11-clax-dev-hosted-design §16.1): the view is read-only and
   * kept current by the snapshot. `code` is why (`no_live_seat`, or
   * `seat_idle` once a seat was released for want of input); `joinable`
   * once a snapshot says a seat this viewer may take is free. Null while
   * the view is live. */
  spectator: { code: string; joinable: boolean } | null;
  /** How many are viewing the artifact, spectators included (spec
   * 2026-10-11-clax-dev-hosted-design §16.3), as the latest presence report
   * or snapshot said; null until one did. */
  viewing: number | null;
  /** Agents' live drafts (hosted spec §16.4), oldest revision first, from
   * the daemon's listing and then the stream's `drafts` events. */
  drafts: DraftView[];
  /** The agent (handle) whose draft the frame shows in place of the
   * version, or null. */
  showDraft: string | null;
  /** How many elements the shown draft changed, once its page says. */
  draftChanged: DraftChanged | null;
  /** Other people's pointers, selections, typing and drafts (the live
   * layers); none until their code loads after the first paint. */
  live?: LiveUi;
  /** The overlays the Clax app's host draws itself (`claxHost.init`'s
   * `native`, `app/host.ts`): the stage draws no web version of these. */
  native?: readonly string[];
  /** The artifact's tags and whether the viewer may set them, as last
   * refetched or set (a `tags` event, the tag editor); null: as `data`
   * says (`view/title-tags.ts` `tagsOf`). Kept apart from `data`, whose
   * replacement starts a new capability host. */
  tags: { tags: TagRef[]; may: boolean } | null;
  /** The other sites Clax's lockdown blocked the greeted page from
   * (`clax:blocked`, `blocked.ts`), first reported first, each with whether
   * it was to be shown in a frame: text the page sent, for the notice to
   * name. Empty for a new document. */
  blocked: Refused[];
  /** The viewer dismissed the blocked notice for this document. */
  blockedDismissed: boolean;
  /** The artifact's Content Security Policy as the setting last set it here; null: as
   * `data` says (`policyOf`). Kept apart from `data`, as `tags` is. */
  policy: ContentSecurityPolicy | null;
};

/** The artifact's Content Security Policy: as the setting last set it in
 * this view, else as the daemon said (`self` where it says nothing). */
export function policyOf(s: ViewState): ContentSecurityPolicy {
  return s.policy ?? s.data?.artifact.content_security_policy ?? "self";
}

/** The artifact's Comments switch is off (spec 2026-10-21-app-push-pull
 * §5.6): nobody comments on it, whatever their access, so the view opens no
 * composer, as for a spectator. */
export function commentsOff(s: ViewState): boolean {
  return s.data?.artifact.comments === false;
}

/** The list at `d[name][key]` (`net.hosts`, `frame.sites`): the entries
 * approved one by one; none for anything else. */
export const listOf = (d: Declared, name: string, key: string): string[] => {
  const v = d[name]?.[key];
  return Array.isArray(v) ? (v as string[]) : [];
};

/** How the declaration in force `next` differs from `served`, the one a
 * frame was served: "removed" when a name, a `net` host or a `frame.sites`
 * entry it had is gone, "added" when it only gained, else "same". */
export function declarationMoved(served: Declared, next: Declared): "same" | "added" | "removed" {
  const gone = (name: string, key: string) => { const now = listOf(next, name, key); return listOf(served, name, key).some(x => !now.includes(x)); };
  if (Object.keys(served).some(k => !Object.hasOwn(next, k)) || gone("net", "hosts") || gone("frame", "sites")) return "removed";
  return JSON.stringify(served) === JSON.stringify(next) ? "same" : "added";
}

/** The capabilities whose declaration takes effect only once approved
 * (crates/clax-core/src/capabilities.rs `GATED`): an approval or a
 * withdrawal changes only these, and the entries of `frame.sites`. */
export const GATED: ReadonlySet<string> = new Set(["net", "sample", "account", "shell", "notify", "share", "file", "camera", "location"]);

/** `frame` without its `sites`, the part of it an approval never changes
 * (none read as `{}`: the active declaration drops a `frame` left with
 * nothing once its sites are cut). */
const frameRest = (d: Declared): string => {
  const rest: Record<string, unknown> = { ...(d.frame ?? {}) };
  delete rest.sites;
  return JSON.stringify(rest);
};

/** Whether `served` and `next` differ only in `GATED` names and in the
 * entries of `frame.sites` (an approval or a withdrawal). */
export function onlyGatedMoved(served: Declared, next: Declared): boolean {
  return [...new Set([...Object.keys(served), ...Object.keys(next)])].every(k =>
    GATED.has(k) || JSON.stringify(served[k]) === JSON.stringify(next[k]) || (k === "frame" && frameRest(served) === frameRest(next)));
}

/** Whether the approved `frame.sites` of `served` and `next` differ: the
 * claxen a page may frame are in its response's `frame-src`, so only a
 * reload serves the page the new list. */
export function framesMoved(served: Declared, next: Declared): boolean {
  return JSON.stringify(listOf(served, "frame", "sites")) !== JSON.stringify(listOf(next, "frame", "sites"));
}

/** The artifact and its site are known: the islands show. */
export function viewReady(s: ViewState): s is ViewState & { data: Loaded } {
  return !s.error && !!s.data && s.origin !== undefined;
}

/** How long a pick's start stays valid for its pick (longer than the
 * longest clip render, an area's 12 s). */
const PICK_WAIT_MS = 20_000;
/** The longest the stream waits for the page's load before opening (on the
 * shell's clock, `../clock` `after`): it opens after the page has painted,
 * so neither it nor the lists read at its first `ready` compete with it. */
export const STREAM_WAIT_MS = 1500;
/** The same while the frame's site handshake is under way: a daemon that
 * answers one request at a time would answer the stream's requests before
 * the handshake's, and the page would show that much later. */
export const STREAM_HANDSHAKE_WAIT_MS = 4000;

/** The notice kind for a thread the daemon kept without its screenshot. */
const CLIP_DROPPED = "Posted without its screenshot";

/** How long a page the shell sent the frame to may take to greet before the
 * jump is given up (settable for tests). */
export const pageWait = { ms: 5000 };
/** The shortest time between two of this viewer's look marks on an artifact. */
export const LOOK_EVERY_MS = 1000;

export const MOVE_TO_PICK = "Move the pointer to pick";
export const MOVE_TO_CLICK = "Move the pointer, then click again";

/** The site hosts of a daemon that names none: this host's port under
 * `localhost`. */
function localSite(): SiteHosts {
  return { domain: "localhost", scheme: location.protocol === "https:" ? "https" : "http", port: location.port ? Number(location.port) : null };
}

const media = (q: string) => typeof matchMedia === "function" && matchMedia(q).matches;
const SHARE_WHERE_KEY = "clax.shareWhere";
/** The stored "Share where I'm looking" choice; on unless turned off. */
function readShareWhere(): boolean {
  try { return localStorage.getItem(SHARE_WHERE_KEY) !== "0"; } catch { return true; }
}
const threadIds = (ts: Thread[]) => ts.map(t => t.id).join(",");

/** How long a thread the address names waits for its card to render. */
const REVEAL_MS = 5000;

/** The room kept above an element brought to the top of its scroll area. */
const TOP_ROOM = 8;
/** Scrolls `el`'s nearest scrolling ancestor, and only it, so that `el`'s
 * top sits `TOP_ROOM` below that area's top (as near as its scroll range
 * allows). */
function toTop(el: HTMLElement): void {
  for (let sc = el.parentElement; sc; sc = sc.parentElement) {
    const o = getComputedStyle(sc).overflowY;
    if (o !== "auto" && o !== "scroll") continue;
    sc.scrollTop += el.getBoundingClientRect().top - sc.getBoundingClientRect().top - TOP_ROOM;
    return;
  }
}

export class ArtifactController {
  readonly state: Store<ViewState>;
  readonly id: string;
  /** The URL fragment the frame opens at (app mode's auto-follow moves it to
   * the frame's latest, `app/host.ts`). */
  startHash: string;
  /** The content frame; the mount sets it before `start`. */
  frame: FrameHost | null = null;
  readonly commentsUi: CommentsUi;
  /** App mode's hooks (`app/host.ts` sets them; null in a browser): what the
   * welcome adds for a page that greeted with `file` (`app`, and the scroll
   * position to restore after a newer version loaded in place), and what
   * follows a post from the composer (its Send also sends the thread to the
   * agent), and that the composer cancelled a post it queued behind the
   * screenshot (`dropped`: its text changed, or it moved to another anchor;
   * the app's Send waits on that post), and the anchors besides the
   * threads' the page resolves for it (`anchors`: an open pick's, by an ID
   * of the app's own, its place then in `resolved` under that ID). */
  /** @internal */
  app: { welcome(file: string, again: boolean): { app: true; restoreScroll?: number }; posted(t: Thread): void; dropped(): void; anchors(): { id: string; anchor: Anchor; sameVersion?: boolean }[] } | null = null;
  /** The write journal of a live migration in the app's migration view
   * (app/host.ts), while one runs: every `db` write of the page waits for it. */
  dbJournal: DbJournal | null = null;
  /** The thread the app's own thread view shows (`focusThread`), outlined
   * while it is open; null when none is. */
  private appFocus: string | null = null;

  /** @internal (read by the stream module) */
  disposed = false;
  /** The event stream may (re)open: from `start` until `dispose`. */
  private live = false;
  /** @internal */
  latestKnown = 0;
  /** The last ticket taken for the artifact's tags, and the one whose answer is shown. */
  private tagsAsked = 0;
  private approvalAsked = 0;
  /** This view's approve landed and no answer read since has been taken
   * (`takeApproval`): that answer carries the approval made here. */
  private approvedHere = false;
  private servedFor: string | null = null;
  /** The declaration in force the capability host of the shown frame judges by. */
  private served: Declared = {};
  private tagsShown = 0;
  /** A ticket for a request whose answer carries the artifact's tags (a
   * refetch, the tag editor's change), taken as it starts. */
  tagTicket(): number { return ++this.tagsAsked; }
  /** Shows `v`, the tags answered to ticket `t`'s request, unless the answer
   * to a request started later is shown already. */
  setTags(t: number, v: { tags: TagRef[]; may: boolean }): void {
    if (t < this.tagsShown) return;
    this.tagsShown = t;
    this.set({ tags: v });
  }
  /** The artifact, version and origin the gate was last reset for. */
  private gateFor = "";
  /** The view (artifact, version, origin and data) the capability host was made for. */
  private hostFor: { key: string; data: Loaded } | null = null;
  // Whether the frame's latest hello named the shown artifact and version
  // (see FrameGate).
  /** @internal */
  readonly gate = new FrameGate();
  private readonly anchorIds = new AnchorHandles();
  /** @internal */
  readonly threadLoad: ThreadSync;
  // The pick whose start arrived with the viewer's gesture in the frame and
  // opened the composer, while its screenshot is still to come, with when
  // the start arrived.
  private pendingPick: { pickId: string; at: number } | null = null;
  /** A pick start waiting for the app host's release attestation: its cancel. */
  private pickWait: (() => void) | null = null;
  /** The bridge's lazy parts the greeted page reported it could not load
   * (`clax:degraded`); forgotten whenever the gate closes (another page,
   * version or origin, or a document that loaded without greeting) and at
   * the next greeting. */
  private failedParts = new Set<keyof typeof PART_FAILED>();
  /** What the lockdown blocked the greeted page from (`clax:blocked`);
   * forgotten with the document, as `failedParts` is. */
  private blockedSites = new BlockedSites();
  // The pick ID of the open composer when a pick made in comment mode opened
  // it: comment mode, off while that composer is open, comes back on when it
  // closes.
  private resumeAfter: string | null = null;
  /** The resolves in flight, by thread ID, until their answer is saved (`undoResolve` waits for one). */
  private resolving = new Map<string, Promise<void>>();
  // What the open composer holds, so a page's open never replaces typed text.
  /** @internal (read by app mode's host) */
  composerText = "";
  /** The thread a viewer asked to reopen before naming itself, reopened if it
   * names itself within REOPEN_NAME_MS, unless it closed the prompt with no name. */
  private reopenAfterName: { id: string; until: number } | null = null;
  // A page anchors threads itself (comments.customAnchors): pins come from
  // its placements only, and the frame is not asked to resolve anchors.
  private customLive = false;
  /** @internal */
  host: CapabilityHost | null = null;
  // How many of this view's own page publishes are in flight (the `artifact`
  // handler counts them; one that ends in a reload keeps its count). A page
  // publish by another view that arrives meanwhile is remembered in
  // `deferredPublish` (its version) and applied once the count drops to 0
  // without a reload: a reload to the latest, or Reload in the top bar when pinned.
  /** @internal */
  readonly ownPublish: { active: number; settled?(): void } = { active: 0 };
  /** @internal */
  deferredPublish: number | null = null;
  // A thread on another page the viewer opened: the frame was sent to that
  // page, and it is scrolled to once that page greets, or given up after
  // `pageWait.ms` with a notice.
  private pendingScroll: { thread: Thread; cancel: () => void } | null = null;
  /** The thread the address the view opened at names (`?thread=<id>`, the
   * inbox's and an `ask` result's links, and the view's own address for the
   * thread selected, `writeThread`): opened, as a pin's click opens one,
   * once its page has greeted and the thread is loaded, and its card brought
   * to the top of the drawer's list (`reveal`), focus left where it is; an
   * ID the loaded threads do not hold is dropped from the address. */
  private wantThread: string | null = new URLSearchParams(location.search).get("thread");
  /** The thread a pin's press selected (its card open over the page), which
   * the address does not name. */
  private pinPressed: string | null = null;
  // The frame's latest known fragment.
  /** @internal (read by app mode's host) */
  frameHash: string;
  /** A fragment for the frame's page to move to once it greets: an adopted
   * frame's (`FrameHost.takeFragment`), or one the address bar moved to
   * while no page had greeted. */
  private pendingFragment: string | null = null;
  // Cancels the pending frame that copies `frameHash` into the address bar.
  private hashFrame: (() => void) | null = null;
  private hintTimer: (() => void) | undefined;
  private captureTimer: (() => void) | undefined;
  private stream: ArtifactStream | null = null;
  /** Owns every listener, timer and stream this view starts. */
  private readonly life = new Lifecycle();
  /** The snapshot before this turn's first change, until the turn renders. */
  private turnFrom: ViewState | null = null;
  /** Rendered changes (from, to, the host at that render) whose reactions
   * have not run yet. */
  private readonly reactions: [ViewState, ViewState, CapabilityHost | null][] = [];
  private flushScheduled = false;
  /** The host the latest reaction pass told of the UI. */
  private toldHost: CapabilityHost | null = null;
  private cancelFlush: () => void = () => {};
  /** Whether this load was one the page caused (`holdKeysAcrossLoad`), read once. */
  private readonly heldAtLoad = keysHeldAtLoad();
  /** Whether the viewer's keys are meant for the shell, so the shell's keys
   * (C and ?) may act.
   *
   * It starts set on a fresh load, and clear on a load the page caused (its
   * publish reloading the shell, `holdKeysAcrossLoad`), since the viewer may
   * still be typing for the page. It is cleared when the shell window loses
   * focus (to the page's frame or anywhere else), and when a prompt or
   * composer the page raised opens or closes, so focus that falls to the body
   * while the viewer is still typing for the page never makes their keys the
   * shell's.
   *
   * It is set again on a trusted press in the shell, or on focus landing on a
   * specific shell control: not the body, the frame, a dialog or the
   * composer. The page cannot put focus on such a control by script: its
   * `parent.focus()` reaches only the body, and the shell hands that focus
   * back to the frame (below). The shell's own
   * script focus lands on the prompt and the composer, which do not count;
   * on the keys sheet's Close, inside its dialog; and, when the sheet
   * closes, back where focus was before it opened, which may be a shell
   * control. The sheet also closes when a page's prompt opens, and that
   * give-back sets it while the prompt is open, but the prompt's close
   * clears it again.
   *
   * Focus the page pushes out of its frame to the shell's body goes back to
   * the frame (`listen`): on the viewer's next key, which is swallowed, or a
   * task later. Their next Tab, typed for the page, does not land on a shell
   * control: it neither sets this nor reaches the shell's buttons, where a
   * Space would press them natively. */
  private keysOwned = !this.heldAtLoad;
  /** Whether C pressed in the page (`clax:shortcut`) is held: the viewer may
   * still be typing for the page, and focus the shell gave back to the frame
   * (`listen`) took their keys there. It starts set on a load the page caused
   * (`holdKeysAcrossLoad`), is set when a prompt the page raised opens or
   * closes, and is cleared where `keysOwned` is set again: a trusted press in
   * the shell, or focus landing on a specific shell control. */
  private pageKeysHeld = this.heldAtLoad;
  // A prompt closes the keys sheet, so nothing covers or disables the prompt.
  private readonly prompt = promptQueue(ask => this.set(ask ? { ask, sheet: null } : { ask }));
  /** The frame's handshake with its site (`showFrame`): `el` opened on the
   * site's `/_clax/session/start`, which posts a state (`start`); the shell
   * asks a code for it (`asking`) and sends the frame to the code
   * (`code`), whose redemption lands on the page, which greets (`done`). A
   * frame whose document the site has no session from reports
   * `clax:no-cookie` (the site's document for a framed navigation without
   * one, or the bridge on a 401 `whoami`): the shell asks that document for
   * storage access (`storage`, until it answers), then starts the
   * handshake once more; a second report offers the page in a tab. `page`
   * is false for a draft, which never greets. */
  private hs: { el: HTMLIFrameElement; phase: "start" | "asking" | "code" | "done"; tries: number; page: boolean; storage?: boolean } | null = null;

  /** `init.boot`: the daemon's first-load data for this artifact, read in
   * place of the first requests (the artifact, its threads, the viewer). */
  constructor({ id, pinnedVersion, file: startFile = INDEX_FILE }: ArtifactProps, private readonly init: { boot?: Boot | null } = {}) {
    this.id = id;
    this.startHash = location.hash;
    this.frameHash = this.startHash;
    this.state = new Store<ViewState>({
      pinnedVersion, startFile,
      data: null, error: null, approvalHidden: null, approving: false, declarationStale: false, origin: undefined, openInTab: null, elsewhere: false, newer: null, deleted: false, commenting: false,
      // The threads open docked 900 px wide and wider; the Clax app's view (`?app=1`) shows none.
      panel: media("(min-width: 900px)") && !appQuery(location.search), narrow: media("(max-width: 480px)"),
      pins: pinsShown(id),
      threads: [], resolved: {}, draft: null, selected: null, hovered: null, busy: 0,
      notice: null, hint: null, me: null, ask: null, file: startFile, sheet: null, working: [], attention: null,
      decided: null, rally: false, menu: null, askName: null, looked: {}, presence: [], shareWhere: readShareWhere(),
      agents: [], reach: null, selection: EMPTY_SELECTION, batchNote: "", batchBusy: false, sendTo: null, sampleCalls: null,
      spectator: null, viewing: null,
      drafts: [], showDraft: null, draftChanged: null, tags: null, blocked: [], blockedDismissed: false, policy: null,
    });
    this.threadLoad = new ThreadSync(f => this.set(s => ({ threads: f(s.threads) })));
    this.ownPublish.settled = () => {
      const n = this.deferredPublish;
      this.deferredPublish = null;
      if (n === null) return;
      if (this.pinnedVersion === null) { holdKeysAcrossLoad(); nav.assign(this.here(null)); }
      else if (n > this.latestKnown) { this.latestKnown = n; this.set({ newer: n }); }
    };
    // The comment UI as the `comments` capability drives it; it reads the
    // controller's current state, so the host always sees the latest.
    this.commentsUi = {
      openComposer: (d, opts) => {
        const next = nextDraft(this.s.draft, this.composerText, d, opts);
        if (!next) return false;
        this.set({ draft: { ...next, byPage: true } });
        return true;
      },
      attachClip: (token, clip, clipError) => this.set(s => ({ draft: withClip(s.draft, token, clip, clipError) })),
      upsert: t => this.changeThreads(ts => upsert(ts, t)),
      remove: tid => { this.changeThreads(ts => ts.filter(t => t.id !== tid)); this.set(s => ({ selected: s.selected === tid ? null : s.selected })); },
      setCustom: live => {
        this.customLive = live;
        if (live) this.set({ resolved: {} });
        else this.resolveAll();
      },
      place: rects => this.set({ resolved: Object.fromEntries(Object.entries(rects).map(([tid, rect]) => [tid, { id: tid, found: true, method: "custom" as const, rect }])) }),
      select: tid => this.set({ panel: true, selected: tid }),
      exitMode: () => { if (!this.composerText.trim()) this.set({ commenting: false }); },
      dismiss: () => {
        if (this.s.draft) {
          if (this.composerText.trim()) return false;
          this.set({ draft: null });
          return true;
        }
        if (this.s.selected === null) return false;
        this.set({ selected: null });
        return true;
      },
      enterMode: () => this.set({ commenting: true }),
      state: () => ({ mode: this.s.commenting, composing: this.s.draft !== null, threads: this.s.threads, selected: this.s.selected, busy: this.s.busy > 0 }),
    };
  }

  private get s(): ViewState {
    return this.state.get();
  }

  /** The version the shell URL pins, null for the latest. */
  get pinnedVersion(): number | null {
    return this.s.pinnedVersion;
  }

  /** The page the frame opens on, from the shell URL. */
  get startFile(): string {
    return this.s.startFile;
  }

  // ---- derived values (pure over a snapshot, so components can derive them) ----

  shown(s: ViewState = this.s): number {
    return s.pinnedVersion ?? s.data?.artifact.current_version ?? 0;
  }

  latest(s: ViewState = this.s): number {
    return s.data?.artifact.current_version ?? 0;
  }

  private version(s: ViewState = this.s): Version | undefined {
    return s.data?.versions.find(v => v.n === this.shown(s));
  }

  /** A page the URL names that the shown version does not hold (the index is
   * always there): it gets a message instead of the daemon's 404 in the frame. */
  missing(s: ViewState = this.s): string | null {
    const version = this.version(s);
    return s.startFile !== INDEX_FILE && version !== undefined && !Object.hasOwn(version.files, s.startFile) ? s.startFile : null;
  }

  /** Whether the shown version holds `f` (the index always; any file while the
   * versions are unknown). */
  holds(f: string, s: ViewState = this.s): boolean {
    const v = this.version(s);
    return f === INDEX_FILE || !v || Object.hasOwn(v.files, f);
  }

  /** Whether `f` is an HTML page of the shown version. */
  private isPage(f: string): boolean {
    const v = this.version();
    if (f === INDEX_FILE || !v) return true;
    return Object.hasOwn(v.files, f) && v.files[f].content_type.split(";")[0].trim().toLowerCase() === "text/html";
  }

  /** The page the frame shows, else the one the shell URL names. */
  private pageNow(s: ViewState): string {
    const r = parseShellPath(location.pathname);
    return s.file ?? (r.kind === "artifact" ? r.file : INDEX_FILE);
  }

  /** The shell URL of the current page in `version` (null: the latest), with
   * app mode's `?app=1` (`appQuery`) and no other query: the thread the
   * view's own address names (`writeThread`) does not ride along. */
  here(version: number | null, s: ViewState = this.s): string {
    return shellPath(this.id, version, this.pageNow(s), this.shown(s)) + appQuery(location.search);
  }

  /** The "open raw" link: the current page in the shown version. */
  rawHref(s: ViewState = this.s): string {
    return this.pageAt(this.pageNow(s), s);
  }

  /** Where the frame shows `file` of the shown version. */
  private pageAt(file: string, s: ViewState = this.s): string {
    return pageSrc(this.shown(s), this.site(s), file);
  }

  /** The artifact's site origin, the frame's (empty until it is known). */
  site(s: ViewState = this.s): string {
    return s.origin ?? "";
  }

  openCount(s: ViewState = this.s): number {
    return s.threads.filter(t => t.status === "open").length;
  }

  /** The pin numbering the sidebar uses (`sidebarSections(...).numbers`,
   * `pinPlaces`), by thread ID: the open threads found on the page shown. */
  numbers(s: ViewState = this.s): Map<string, number> {
    const attached = s.threads.filter(t => t.status === "open" && t.anchor.file === s.file && !(s.resolved[t.id] && !s.resolved[t.id].found));
    return new Map(attached.map((t, i) => [t.id, i + 1]));
  }

  // ---- state and reactions ----

  /** @internal */
  set(patch: Partial<ViewState> | ((s: ViewState) => Partial<ViewState>)): void {
    if (this.disposed) return;
    const prev = this.s;
    this.state.set(patch);
    // A prompt or composer comes from the page (a capability, or the bridge's
    // pick). Its opening and its closing, however it closed (a key, a press
    // on its buttons or backdrop), give the keys up: a press that closed it
    // came before the close, so the viewer's next keys may still be meant for
    // the page (`keysOwned`).
    if (!!prev.ask !== !!this.s.ask || !!prev.draft !== !!this.s.draft) this.keysOwned = false;
    if (!!prev.ask !== !!this.s.ask) this.pageKeysHeld = true;
    // Comment mode cannot come on in a page whose comment part did not load,
    // however it was asked for: the viewer is told again instead.
    if (this.s.commenting && this.failedParts.has("comment")) this.state.set({ commenting: false, notice: `${PART_FAILED.comment}.` });
    // A ticked thread that was deleted or resolved, or whose artifact went, leaves the selection.
    if (prev.threads !== this.s.threads || prev.deleted !== this.s.deleted) {
      const sel = prune(this.s.selection, this.s.threads, this.s.deleted);
      if (sel !== this.s.selection) this.state.set({ selection: sel });
    }
    if (this.turnFrom === null && this.s !== prev) {
      this.turnFrom = prev;
      queueMicrotask(() => this.rendered());
    }
  }

  /** The end of a turn's changes: a render. The reactions to the previous
   * render still pending run first, and this render's run after the next
   * paint, with the pass already scheduled, if any (one is scheduled when the
   * queue of reactions stops being empty, and kept until it ran). */
  private rendered(): void {
    const from = this.turnFrom;
    this.turnFrom = null;
    if (!from || this.disposed) return;
    const to = this.s;
    this.runReactions(false);
    // Render-time work, as the frame unmounted in the render that showed the
    // deletion: a deleted artifact's frame goes before anything paints, so
    // its gate never stays open beside the message.
    if (from.deleted !== to.deleted) this.showFrame();
    this.reactions.push([from, to, this.host]);
    this.schedulePass();
  }

  private schedulePass(): void {
    if (this.flushScheduled) return;
    this.flushScheduled = true;
    this.cancelFlush = afterPaint(() => { this.flushScheduled = false; this.runReactions(true); });
  }

  /** Runs the pending reactions; `painted` is false for the run at the
   * start of a render, which only flushes the previous renders' reactions. */
  private runReactions(painted: boolean): void {
    for (const [prev, next, host] of this.reactions.splice(0)) if (!this.disposed) this.react(prev, next, host);
    // A host made since the last pass, by no rendered change, hears of the UI
    // once, in the pass after the paint.
    if (painted && !this.disposed && this.host && this.host !== this.toldHost) {
      this.toldHost = this.host;
      this.host.uiChanged();
    }
  }

  /** The reactions after the render that went from `prev` to `next`: values
   * taken from that render come from `next`, others from the current state,
   * and `host` is the one that render made or kept. */
  private react(prev: ViewState, next: ViewState, host: CapabilityHost | null): void {
    if (this.wantThread && (this.gate.open || next.elsewhere)) {
      const t = next.threads.find(x => x.id === this.wantThread);
      if (t) { this.wantThread = null; this.openPin(t); this.reveal(t.id); }
    }
    if (prev.selected !== next.selected) this.writeThread(next.selected === this.pinPressed ? null : next.selected);
    if (threadIds(prev.threads) !== threadIds(next.threads) || this.shown(prev) !== this.shown(next) || prev.origin !== next.origin || prev.pins !== next.pins) this.resolveAll();
    if (prev.commenting !== next.commenting) this.send({ type: "clax:comment-mode", on: next.commenting });
    // The app's thread view does not outlast comment mode's end.
    if (prev.commenting && !next.commenting && this.appFocus !== null) { this.appFocus = null; this.sendFocus(); }
    if (prev.draft !== next.draft) this.draftChanged(next.draft, next.deleted);
    if (prev.hovered !== next.hovered || prev.selected !== next.selected || prev.threads !== next.threads || prev.pins !== next.pins) this.sendFocus();
    this.liveView?.react(prev, next);
    if (prev.draft?.clipToken !== next.draft?.clipToken || prev.draft?.capturing !== next.draft?.capturing) this.armCapture(next.draft);
    if (prev.data !== next.data || prev.origin !== next.origin) this.decideChangelog();
    if (prev.me !== next.me || prev.data !== next.data || prev.origin !== next.origin) this.writeSeen();
    if (prev.me !== next.me || prev.deleted !== next.deleted) this.reporter?.report(true);
    else if (prev.selected !== next.selected || prev.draft?.anchor !== next.draft?.anchor) this.reporter?.report();
    if (prev.commenting !== next.commenting || prev.draft !== next.draft || prev.selected !== next.selected || prev.threads !== next.threads || prev.file !== next.file || prev.busy !== next.busy || host !== this.toldHost) {
      this.toldHost = host;
      host?.uiChanged();
    }
  }

  // The pick's composer closed (posted, cancelled, or dismissed): comment mode
  // comes back on, so the viewer can pick the next target at once. One
  // replaced by another composer, or closed after the viewer pressed Comment
  // or the artifact was deleted, does not.
  private draftChanged(draft: Draft | null, deleted: boolean): void {
    const pick = this.resumeAfter;
    if (pick === null || draft?.pickId === pick) return;
    this.resumeAfter = null;
    if (!draft && !deleted) this.set({ commenting: true });
  }

  // A screenshot still being taken that never arrives: the composer says so,
  // and a post it queued goes ahead without one.
  private armCapture(draft: Draft | null): void {
    this.captureTimer?.();
    this.captureTimer = undefined;
    const token = draft?.capturing ? draft.clipToken : undefined;
    if (!token) return;
    this.captureTimer = after(captureWait.ms, () => this.set(s => ({ draft: withClip(s.draft, token, null, CAPTURE_LATE) })));
  }

  /** @internal */
  changeThreads(f: ThreadChange): void {
    this.threadLoad.change(f);
  }

  readonly setNotice: SetNotice = u => this.set(s => ({ notice: typeof u === "function" ? u(s.notice) : u }));

  // A success clears only a notice its own kind of call raised, so the viewer
  // lookup finishing after a failed thread load cannot hide that failure.
  private noticeFor(prefix: string): (text: string | null) => void {
    return scopedNotice(this.setNotice, prefix);
  }

  /** The notice for a part the greeted page could not load. Comment mode's
   * outranks the others: without it no pick, so no clip, can happen. */
  private showPartFailed(part: keyof typeof PART_FAILED): void {
    if (part !== "comment" && this.failedParts.has("comment")) return;
    const text = PART_FAILED[part];
    this.noticeFor(text)(`${text}.`);
  }

  private showHint(text: string): void {
    this.set({ hint: text });
    this.hintTimer?.();
    this.hintTimer = after(HINT_MS, () => this.set({ hint: null }));
  }

  /** @internal */
  whileBusy<T>(p: Promise<T>): Promise<T> {
    this.set(s => ({ busy: s.busy + 1 }));
    return p.finally(() => this.set(s => ({ busy: s.busy - 1 })));
  }

  // ---- the frame ----

  private frameWin(): Window | null {
    return this.frame?.el?.contentWindow ?? null;
  }

  /** Posts `m` to the frame, at the site origin only, and only once the
   * frame's page greeted (the gate is open): before then the frame holds
   * its first `about:blank` or the site's handshake, and the hello sends
   * again what was held back (the welcome with comment mode, a pending
   * fragment, the anchors, the focus, a pending scroll, the live layers).
   * The handshake's own `clax:storage-access`, and `clax:greet`, which asks
   * a page to greet again, go at once.
   * @internal */
  send(m: ShellToBridge): void {
    if (!this.gate.open && m.type !== "clax:storage-access" && m.type !== "clax:greet") return;
    if (this.s.origin) sendToFrame(this.frameWin(), this.s.origin, m);
  }

  /** Runs when the artifact and its site become known, before the frame
   * for them exists: the gate is reset and the capability host made first, so
   * a hello or a request that arrives as soon as the frame is inserted is
   * judged against the shown artifact and version. */
  private viewChanged(): void {
    const s = this.s;
    if (!s.data || s.origin === undefined) return;
    const shown = this.shown();
    // Reset before the frame for a new artifact, version, or origin is
    // inserted: its hello can arrive as soon as it is.
    const key = `${this.id}/${shown}/${s.origin}`;
    if (this.gateFor !== key) {
      this.gateFor = key;
      this.gate.reset();
      this.failedParts.clear();
      this.forgetBlocked();
      if (s.openInTab) this.set({ openInTab: null });
    }
    // Made before the frame it serves is inserted: a hello and a capability
    // request can arrive as soon as it is.
    if (this.hostFor?.key !== key || this.hostFor.data !== s.data) {
      this.hostFor = { key, data: s.data };
      // A replaced host (another artifact, version, or view) and the host at
      // dispose are disposed, so their timers and late results never reach a
      // frame, and the prompts its page asked are dismissed.
      if (this.host) this.prompt.cancel();
      this.host?.dispose();
      const data = s.data;
      // The declaration the frame is served, kept across hosts made for the
      // same frame: a change of it reaches the open page (`takeApproval`).
      if (this.servedFor !== key) { this.servedFor = key; this.served = (data.artifact.capabilities_in_force ?? {}) as Declared; }
      const declared = this.served;
      this.host = new CapabilityHost(getToken().then(token => {
        let status: Promise<SampleStatus | null> | null = null;
        return {
          aid: this.id,
          version: shown,
          pinned: this.pinnedVersion !== null,
          token,
          mayEdit: data.artifact.may_edit === true,
          viewer: currentViewer,
          declared,
          prompt: this.prompt,
          post: m => { if (this.gate.open) this.send(m); },
          reload: () => { holdKeysAcrossLoad(); nav.assign(this.here(null)); },
          ownPublish: this.ownPublish,
          page: () => this.s.file,
          comments: this.commentsUi,
          commentMode: (on: boolean) => this.pageCommenting(on),
          working: () => this.s.working,
          files: data.versions.find(v => v.n === shown)?.files,
          notice: (text: string) => this.setNotice(`${text}.`),
          sampleStatus: token === null ? undefined : () => status ??= getSampleStatus(this.id, token),
          onSampleCalls: (n: number, cap: number | null) => this.set({ sampleCalls: { n, cap } }),
          spectating: () => this.s.spectator !== null,
          commentsOff: () => commentsOff(this.s),
          journal: () => this.dbJournal,
        };
      }));
      // It hears of the UI in the next reaction pass, as the effect that
      // depended on the host did after the render that made it.
      this.schedulePass();
    }
    this.showFrame();
  }

  /** The content frame for the shown version, opened through its site's
   * handshake (`hs`) on the URL's page, which moves to the URL's fragment
   * once it greets; none once the artifact is deleted, when the version
   * lacks that page, or once the stage offers the page in a tab. */
  /** @internal */
  showFrame(): void {
    const s = this.s;
    if (!this.frame || !s.data || s.origin === undefined) return;
    if (s.deleted || this.missing() || s.openInTab || s.elsewhere) { this.frame.remove(); return; }
    const before = this.frame.el;
    const draft = !!this.drafts?.showIn(this.frame, s);
    if (!draft) this.frame.show(startSrc(s.origin, this.pageAt(this.startFile)), `${this.shown()}`);
    const el = this.frame.el;
    if (!el || el === before) return;
    this.hs = { el, phase: "start", tries: 0, page: !draft };
    if (!draft && this.startHash) this.pendingFragment = this.startHash;
  }

  /** The frame's site handed over its state: the shell asks its own API
   * for a code bound to it (`POST /api/artifacts/<id>/site-code`) and sends
   * the frame to it. The code is for whoever this browser's session names,
   * which every request of the shell's carries, so it is asked at once,
   * without waiting for the shell's token; a code Clax refused offers the page in a tab. When
   * Clax was not reached (no answer, an answer that is not Clax's), the
   * frame stays as it is and the connection notice says why, and the
   * handshake starts again at Clax's next answer (`reach.ts` `onBack`). */
  private async redeem(hs: NonNullable<ArtifactController["hs"]>, st: { state: string; next: string }): Promise<void> {
    hs.phase = "asking";
    let src: unknown = null;
    let away = false;
    try {
      const r = await fetch(`/api/artifacts/${encodeURIComponent(this.id)}/site-code`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ next: st.next, partitioned: true, state: st.state }),
      });
      src = (await readJson<{ src?: unknown }>(r)).src;
    } catch (e) { away = unreached(e); }
    if (this.disposed || this.hs !== hs || this.frame?.el !== hs.el) return;
    if (away) {
      // Clax was not reached: at its next answer the frame's site starts
      // over, and posts its state again.
      const off = onBack(() => {
        off();
        if (this.disposed || this.hs !== hs || this.frame?.el !== hs.el || hs.phase !== "asking") return;
        hs.phase = "start";
        this.frame.again();
      });
      this.life.defer(off);
      return;
    }
    if (typeof src !== "string" || !src.startsWith(`${this.s.origin}/`)) { this.offerInTab(); return; }
    hs.phase = "code";
    this.frame.go(src);
  }

  /** The frame's document reported `clax:no-cookie` (the site has no
   * session from it: the browser kept the frame's cookie, or its session
   * ended): the shell asks it for storage access, once per report. The
   * page's own script can post the report too, which costs it only a fresh
   * handshake or the frame. */
  private noCookie(): void {
    const hs = this.hs;
    if (!hs || hs.el !== this.frame?.el || hs.storage) return;
    hs.storage = true;
    this.send({ type: "clax:storage-access" });
  }

  /** The frame answered the storage-access request (`granted` or not, the
   * browser's grant is what a new handshake can use): the handshake starts
   * once more, and a second report offers the page in a tab, so a frame
   * whose cookies stay refused, granted or not, never loops. */
  private storageAnswered(): void {
    const hs = this.hs;
    if (!hs || hs.el !== this.frame?.el || !hs.storage) return;
    hs.storage = false;
    if (++hs.tries >= 2) { this.offerInTab(); return; }
    hs.phase = "start";
    this.frame.again();
  }

  /** Whether the frame's site handshake has yet to send the frame to its
   * page (a page that greeted is there, however it came). */
  private shakingHands(): boolean {
    const hs = this.hs;
    return !!hs && !this.gate.open && hs.el === this.frame?.el && (hs.phase === "start" || hs.phase === "asking");
  }

  /** The frame's handshake did not land: the stage offers the page in a tab. */
  private offerInTab(): void {
    this.hs = null;
    this.set({ openInTab: this.rawHref() });
    this.frame?.remove();
  }

  /** The frame loaded a document; one that never greeted since the previous
   * load closes the gate and loses its page and pins. When the gate was open,
   * the frame is asked to greet again (`clax:greet`, with nothing in it): in
   * Chromium, Back or Forward across a page's own fragment entries fires a
   * load at a cross-origin or sandboxed frame with no new document, and that
   * page answers with its hello, which reopens the gate through the usual
   * checks. A document without the bridge does not answer. */
  frameLoaded(): void {
    if (this.disposed) return;
    // The handshake's own document loads first: the stream waits for the page's.
    if (!this.shakingHands()) this.openStream();
    // A draft never greets: its redemption's load ends the handshake.
    const hs = this.hs;
    if (hs?.phase === "code" && !hs.page && hs.el === this.frame?.el) hs.phase = "done";
    // The handshake's last step loaded the page (or a draft): the frame shows.
    if ((hs?.phase === "code" || hs?.phase === "done") && hs.el === this.frame?.el) this.frame.reveal();
    const wasOpen = this.gate.open;
    if (this.gate.load()) {
      this.leaveDocument();
      this.failedParts.clear();
      this.forgetBlocked();
      this.set({ file: null, resolved: {} });
      if (wasOpen) this.send({ type: "clax:greet" });
    }
  }

  /** @internal (app mode's host asks again for a new pick) */
  resolveAll(): void {
    if (this.customLive) return;
    const file = this.s.file;
    this.send({ type: "clax:resolve-anchors", requestId: `r${Date.now()}`, anchors: [...this.s.threads.filter(t => t.anchor.file === file).map(t => ({ id: t.id, anchor: t.anchor, sameVersion: t.version_n === this.shown(), highlight: t.status === "open" && this.s.pins })), ...this.app?.anchors() ?? []].map(a => ({ ...a, id: this.anchorIds.handle(a.id) })) });
  }

  /** Tells the frame which thread's drawn area to outline dashed: the
   * hovered, else the selected thread, by the handle the frame knows it by
   * (none when it was not sent to this page). In the Clax app (`app`) no
   * shell panel shows or clears the selection: the hovered thread is
   * outlined, else the one the app's thread view shows (`focusThread`); a
   * thread brought into view flashes its outline (`clax:scroll-to`). While
   * the Pins switch is off (`pins`), none is outlined. */
  private sendFocus(): void {
    const tid = !this.s.pins ? null : this.s.hovered ?? (this.app ? this.appFocus : this.s.selected);
    this.send({ type: "clax:focus", id: tid === null ? null : this.anchorIds.known(tid) });
  }

  private clearPending(): void {
    this.pendingScroll?.cancel();
    this.pendingScroll = null;
  }

  /** Sends the frame to the page published at `target` (at `hash`, a fragment
   * with its `#`); `replace` keeps the frame's history entry (the shell URL
   * made or moved it). The outgoing document is done: the gate closes and
   * its page and pins are forgotten until the next page greets. */
  private navigateFrame(target: string, replace: boolean, hash = ""): void {
    const frame = this.frame?.el;
    if (!frame) return;
    this.frameHash = hash;
    this.pendingFragment = null;
    this.gate.close();
    this.leaveDocument();
    this.failedParts.clear();
    this.forgetBlocked();
    this.set({ file: null, resolved: {} });
    const url = this.pageAt(target) + hash;
    if (replace && frame.contentWindow) {
      try { frame.contentWindow.location.replace(url); return; } catch { /* fall back to src */ }
    }
    frame.src = url;
  }

  /** Moves the frame's page to the fragment `hash` in place. The page moves
   * itself (`clax:hash`): in Chromium a fragment navigation of a
   * cross-origin or sandboxed frame that the shell starts fires a load
   * event at the frame element with no new document, which would close the
   * gate on a page that greeted. A page that has not greeted gets the
   * fragment when it does. */
  private moveFragment(hash: string): void {
    this.frameHash = hash;
    if (this.gate.open) this.send({ type: "clax:hash", hash });
    else this.pendingFragment = hash;
  }

  /** Shows `target`, an HTML page of this version, as one history entry: the
   * shell URL is pushed and the frame is moved without an entry of its own, so
   * back and forward (through `popstate`) move between pages, also after the
   * shell document was reloaded. When the browser refuses the push, the frame
   * still moves, with an entry of its own (the page's greeting then updates
   * the address bar in place). */
  private openPage(target: string, hash = ""): void {
    const pushed = setUrl(shellPath(this.id, this.pinnedVersion, target, this.shown()) + appQuery(location.search) + hash, true);
    this.navigateFrame(target, pushed, hash);
  }

  // ---- lifecycle ----

  start(): void {
    if (this.live || this.disposed) return;
    this.live = true;
    const boot = this.init.boot ?? null;
    // This viewer, once known (the bootstrap, a lookup, or a rename).
    this.life.defer(onViewer(v => this.set({ me: v })));
    if (boot) {
      seedViewer(boot.viewer);
      this.set({ threads: boot.threads });
      this.loaded(boot.artifact, boot.attention ?? null);
    } else {
      // The artifact, its threads and the viewer are asked at once, and the
      // view takes them together, so its counts, its thread list and its
      // pins are drawn once, with the artifact. Whether this browser has an
      // inbox is asked beside them; it and what decides the top bar's other
      // optional controls hold the bar's controls a moment
      // (TopbarIsland.svelte, `BAR_WAIT_MS`), never the frame. A daemon
      // that does not answer is retried (with a notice); an answer, even an
      // error, is shown.
      const me = getViewer().catch(() => null);
      void decideInbox(me);
      const together = Promise.all([this.loadThreads(), me]);
      retrying(this.life, signal => getArtifact(this.id, { signal }), { retry: unreached, wait: loadWait, trouble: on => connTrouble("artifact", on, REQUEST_STUCK) })
        .then(d => together.then(() => this.loaded(d)), e => { if (!this.disposed) this.set({ error: e instanceof ApiError && e.status === 404 ? "Artifact not found" : failureText(ARTIFACT_FAILED, e) }); });
    }
    // Leaving the page ends the view: nothing it started outlives it, also
    // into the back/forward cache (`artifact-main` reloads a restored page).
    onPageCache(this.life, () => { this.reporter?.leave(); this.dispose(); }, () => {});
    this.life.defer(onShieldPress(() => this.showHint(this.s.commenting ? MOVE_TO_PICK : MOVE_TO_CLICK)));
    this.listen();
    // The stream's first `ready` reloads the threads either way; it opens
    // once the frame's page has loaded (or after `STREAM_WAIT_MS`, or
    // `STREAM_HANDSHAKE_WAIT_MS` where the handshake is still under way
    // then), so its worker and requests come after the page's first paint.
    this.life.defer(after(STREAM_WAIT_MS, () => { if (!this.shakingHands()) this.openStream(); }));
    this.life.defer(after(STREAM_HANDSHAKE_WAIT_MS, () => this.openStream()));
    this.life.defer(() => this.streamOpen());
  }

  /** @internal (also app mode's auto-follow: a newer version loaded in place) */
  loaded(d: Loaded, attention: Attention | null = d.attention ?? null): void {
    if (this.disposed) return;
    // The site hosts, as the daemon names them; a daemon that names none
    // serves them on this host's name under `localhost`.
    if (this.s.origin === undefined) {
      const site = d.site ?? this.init.boot?.site ?? localSite();
      this.set({ origin: artifactOrigin(this.id, site), elsewhere: site.domain === "localhost" && !/^(localhost|127\.0\.0\.1)$/.test(location.hostname) });
    }
    this.latestKnown = Math.max(this.latestKnown, d.artifact.current_version);
    // The stream opens after the load starts: a working delta already heard is newer.
    this.set(s => ({ data: d, working: this.workingAt ? s.working : d.artifact.working ?? [], attention, looked: { ...s.looked, ...attention?.looked }, newer: s.newer !== null && s.newer <= d.artifact.current_version ? null : s.newer }));
    this.agentsChanged(d.artifact.participants?.agents ?? []);
    this.viewChanged();
    this.decideChangelog();
    this.writeSeen();
    this.watchDocs();
    this.firstDrafts();
    // The question surfaces (Inbox's count, the thread list's questions),
    // in a browser with an inbox, asked as the view becomes ready: the
    // thread list shows once they are drawn (`deciders.svelte.ts`).
    if (!this.questionsAsked) {
      this.questionsAsked = true;
      void decideInbox().then(() => {
        if (this.disposed || !known.inbox) { questionsDecided(); return; }
        void import("./artifact-questions").then(m => { if (!this.disposed) this.life.defer(m.artifactQuestions(this.id, firstInbox(), setUnread, questionsDecided, this.streamOpened)); else questionsDecided(); }, questionsDecided);
      });
    }
    if (!this.presenceAsked) {
      this.presenceAsked = true;
      this.life.defer(afterPaint(() => void import("./presence-live").then(m => {
        if (this.disposed) return;
        this.startPresence(m);
        this.startLive(m);
      }, () => {})));
    }
  }

  // ---- the live layers (spec 2026-10-11-clax-dev-hosted-design §16.3) ----

  /** The live layers, once their code loaded after the first paint. */
  /** @internal */
  liveView: LiveView | null = null;
  private startLive(m: typeof import("./presence-live")): void {
    {
      const v = new m.LiveView(this, () => this.s, msg => { if (this.gate.open) this.send(msg); });
      this.liveView = v;
      this.life.defer(() => v.dispose());
      if (!this.s.spectator) v.start();
      if (this.gate.open) v.hello();
    }
  }


  // ---- presence (spec §10, "Presence") ----

  private presenceAsked = false;
  private questionsAsked = false;
  /** The ticket of the latest `presence` event (see `clock`). */
  /** @internal */
  presenceAt = 0;
  /** The artifact's presence a request with ticket `t` answered. A
   * `presence` event heard since the request started may be newer than the
   * answer, and the events are changes to the list held: the list is
   * fetched again rather than taken. */
  private presenceFetched(t: number, p: Presence): void {
    if (p.viewing !== null) this.set({ viewing: p.viewing });
    if (this.presenceAt > t) { this.reporter?.fetch(); return; }
    this.set({ presence: p.people });
  }
  /** The reporter, once its code loaded after the first paint. */
  /** @internal */
  reporter: PresenceReporter | null = null;
  private startPresence(m: typeof import("./presence-live")): void {
    {
      const r = new m.PresenceReporter(this.id, () => this.s, s => !!s.me && viewReady(s) && !s.deleted, (p, t) => this.presenceFetched(t, p), () => ++this.clock);
      this.reporter = r;
      this.life.defer(() => r.dispose());
      r.start();
    }
  }

  /** The "Share where I'm looking" switch: stored per browser, then reported
   * at once (turning it off withdraws the location without waiting). */
  setShareWhere(on: boolean): void {
    try { localStorage.setItem(SHARE_WHERE_KEY, on ? "1" : "0"); } catch { /* kept for this view only */ }
    this.set({ shareWhere: on });
    this.reporter?.reset();
    this.reporter?.report(true);
  }

  /** The changelog for this load (spec §8): decided once the view is ready,
   * and again when a newer latest version loads; never on the path to first
   * paint. The decision stays frozen until then (decided: Q4). */
  private decideFor = 0;
  private decideChangelog(): void {
    const s = this.s;
    if (!viewReady(s)) return;
    const latest = s.data.artifact.current_version;
    if (this.decideFor === latest) return;
    this.decideFor = latest;
    const pinned = this.pinnedVersion !== null || this.shown(s) !== latest;
    this.set({ rally: rallyOnce(this.id, this.shown(s)) });
    // Its code loads here, off the artifact entry.
    void import("./changelog-model").then(m => {
      if (this.decideFor === latest) this.set({ decided: m.decide(s.data.versions, latest, s.attention, pinned) });
    }, () => {});
  }

  /** Writes the version seen once this viewer is known and views the
   * unpinned latest. Separate from the decision: on a first visit there is
   * no cookie yet, so `me` arrives after the decision, from `getViewer()`. */
  private seenFor = 0;
  private writeSeen(): void {
    const s = this.s;
    if (!viewReady(s) || !s.me || s.deleted) return;
    const latest = s.data.artifact.current_version;
    if (this.pinnedVersion !== null || this.shown(s) !== latest || this.seenFor === latest) return;
    this.seenFor = latest;
    void putSeen(this.id, latest);
  }

  /** What the page's inline listener kept before the shell listened (see
   * `takeEarly`), in order: a message goes through the same checks as one
   * heard now; a load counts only when it is the adopted frame's. */
  replay(e: Event): void {
    if (this.disposed) return;
    if (e.type === "message") this.hear(e as MessageEvent);
    else if (e.type === "load" && this.frame?.el && e.target === this.frame.el) this.frameLoaded();
  }

  /** A message to the shell. */
  private hear(e: MessageEvent): void {
    this.onMessage(e);
  }

  /** Shows other props for the same artifact as a re-render of the view with
   * them did: the state is kept, and another version or page is shown
   * through `viewChanged` (for another version: the gate reset, a new
   * capability host, the replaced one disposed, and a new frame). */
  update({ id, pinnedVersion, file = INDEX_FILE }: ArtifactProps): void {
    if (id !== this.id) throw new Error("ArtifactController.update: another artifact needs another controller");
    if (this.disposed) return;
    this.set({ pinnedVersion, startFile: file });
    this.viewChanged();
  }

  /** Stops every listener, timer and stream, and disposes the capability
   * host; the state no longer changes. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.pickWait?.();
    this.pickWait = null;
    this.live = false;
    this.life.dispose();
    this.cancelFlush();
    this.stopSpectating();
    this.stream?.stop();
    this.stream = null;
    // A deferred publish belongs to this artifact: dropped before the host is
    // disposed, so the dispose's `settled` applies nothing.
    this.deferredPublish = null;
    this.host?.dispose();
    this.host = null;
    this.clearPending();
    this.lookTimer?.();
    this.hintTimer?.();
    this.captureTimer?.();
    this.hashFrame?.();
    this.hashFrame = null;
  }

  private listen(): void {
    const onMessage = (e: MessageEvent) => this.hear(e);
    addEventListener("message", onMessage);
    // Whether the pointer is over the content frame (the shell sees a
    // mouseover on the iframe element as it enters, and on another element
    // as it leaves).
    let overFrame = false;
    const onOver = (e: MouseEvent) => { overFrame = e.target === this.frame?.el; };
    // Option widening works with focus in the shell: while comment mode is
    // on and the pointer is over the frame, Option and, with it held, Up and
    // Down are forwarded to the page (not from a text field), and so is
    // Escape, which drops a drag in progress or else answers clax:cancel
    // (ending comment mode). They are the page's keys, not input to the shell
    // (`setForwardedKeys`).
    const forwards = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      const typing = !!t && (t.localName === "input" || t.localName === "textarea" || t.isContentEditable);
      if (!this.s.commenting || !overFrame || typing) return false;
      return e.key === "Alt" || e.key === "Escape" || ((e.key === "ArrowUp" || e.key === "ArrowDown") && e.altKey);
    };
    const onKey = (e: KeyboardEvent) => {
      if (forwards(e)) {
        this.send({ type: "clax:key", key: e.key as "Alt" | "ArrowUp" | "ArrowDown" | "Escape", down: e.type === "keydown" });
        if (e.key === "ArrowUp" || e.key === "ArrowDown") e.preventDefault();
      } else if (e.type === "keydown" && e.key !== "Escape") {
        const a = keyAction(e);
        if (a && this.shortcut(a)) e.preventDefault();
      } else if (e.key === "Escape" && e.type === "keydown") {
        // Escape anywhere else closes the menu, else the sheet, or else ends comment mode here.
        if (this.s.menu) this.closeMenu(); else if (this.s.sheet) this.set({ sheet: null }); else this.set({ commenting: false });
      }
    };
    // Who the keys belong to (`keysOwned`).
    // The page pushing focus out of its frame (`parent.focus()`): the window's
    // blur saw the frame active, and focus is now on <body>. A give-back to
    // that frame is then pending until the viewer acts in the shell: a
    // trusted press, focus landing on a shell control, or their own keys in
    // the composer. While it is pending and focus is on <body>, a trusted key
    // is the viewer's typing for the page: it is swallowed (a Tab moves
    // nothing, a Space presses nothing) and focus goes back to the frame at
    // once. A page that keeps the main thread busy after `parent.focus()` so
    // the viewer's keys arrive first gains nothing. With no key, focus goes
    // back a task after the window's focus, once the focus move has settled
    // and only if it is still on <body>. A frame removed or replaced since
    // ends the give-back: with no frame to return to, keys pass. After a load
    // the page caused, a give-back to the new frame starts pending.
    let giveBackTo: HTMLIFrameElement | "any" | null = this.heldAtLoad ? "any" : null;
    const giveBackFrame = (): HTMLIFrameElement | null => {
      const el = this.frame?.el;
      if (!el || !el.isConnected || this.disposed) return null;
      return giveBackTo === "any" || giveBackTo === el ? el : null;
    };
    const handBack = () => {
      if (document.activeElement !== document.body) return;
      const el = giveBackFrame();
      if (el) el.focus(); else giveBackTo = null;
    };
    // The keyboard trail (`keyboardTrail`): focus that enters the shell from
    // the frame or from <body>, with no press of the viewer's, taints it, so
    // consequential actions take only a pointer's click. Only a trusted press
    // that puts focus on the shell control it targets clears it: not a press
    // on the gesture shield's bands or the prompt's backdrop, and not one that
    // leaves focus where it was (a band keeps it). No key clears it. Focus the
    // browser puts back where it was when the window regains focus changes
    // nothing. Every load starts tainted: the shell cannot tell a load the
    // page caused (a top navigation, or `window.open` of the shell's URL)
    // from any other.
    keyboardTrail.taint();
    let pressing = false;
    let restoreTo: Element | null = null;
    const isControl = (t: EventTarget | null): t is Element => t instanceof Element && t !== document.body && t.localName !== "iframe";
    const onPress = (e: PointerEvent) => {
      if (!e.isTrusted) return;
      this.keysOwned = true;
      this.pageKeysHeld = false;
      giveBackTo = null;
      restoreTo = null;
      const target = e.target instanceof Element ? e.target : null;
      const before = document.activeElement;
      const counts = !!target && !target.closest(".frame-shield, .prompt-backdrop");
      // The focus this press gives a control comes in the same task.
      pressing = true;
      setTimeout(() => {
        pressing = false;
        const now = document.activeElement;
        if (counts && now !== before && isControl(now) && now.contains(target)) keyboardTrail.clear();
      }, 0);
    };
    const onFocusIn = (e: FocusEvent) => {
      const t = e.target;
      if (!e.isTrusted) return;
      const restored = t === restoreTo;
      restoreTo = null;
      if (!isControl(t)) return;
      if (!restored && !pressing && (e.relatedTarget === null || (e.relatedTarget instanceof Element && e.relatedTarget.localName === "iframe"))) keyboardTrail.taint();
      if (!t.closest("[role=dialog], [aria-modal=true], .composer")) {
        this.keysOwned = true;
        this.pageKeysHeld = false;
        giveBackTo = null;
      }
    };
    // Only the window's own blur and focus reach these listeners: an element's do not bubble.
    const onBlur = () => {
      this.keysOwned = false;
      const a = document.activeElement;
      const el = this.frame?.el;
      giveBackTo = el && a === el ? el : null;
      restoreTo = isControl(a) ? a : null;
    };
    const onFocus = (e: FocusEvent) => {
      if (!e.isTrusted) return;
      if (giveBackTo) setTimeout(handBack, 0);
      // The browser's restore of focus comes with the window's focus; after
      // it, focus on <body> or the frame leaves nothing to restore.
      setTimeout(() => { if (!isControl(document.activeElement)) restoreTo = null; }, 0);
    };
    const onShellKey = (e: KeyboardEvent) => {
      if (!e.isTrusted) return;
      const a = document.activeElement;
      // The viewer's own keys in the composer: their typing is the shell's.
      if (a instanceof Element && a.closest(".composer")) giveBackTo = null;
      if (!giveBackTo || a !== document.body) return;
      const el = giveBackFrame();
      if (!el) { giveBackTo = null; return; }
      e.preventDefault();
      e.stopImmediatePropagation();
      el.focus();
    };
    addEventListener("pointerdown", onPress, true);
    addEventListener("keydown", onShellKey, true);
    addEventListener("focusin", onFocusIn, true);
    addEventListener("blur", onBlur);
    addEventListener("focus", onFocus);
    const unforward = setForwardedKeys(forwards);
    addEventListener("mouseover", onOver);
    addEventListener("keydown", onKey);
    addEventListener("keyup", onKey);
    // Back and forward move the shell URL between pages; the frame follows when
    // it shows another page.
    const onPop = () => {
      this.clearPending();
      const r = parseShellPath(location.pathname);
      if (r.kind !== "artifact" || r.id !== this.id) return;
      if (r.file !== this.s.file) this.navigateFrame(r.file, true, location.hash);
      else if (location.hash !== this.frameHash) this.moveFragment(location.hash);
    };
    addEventListener("popstate", onPop);
    const mq = typeof matchMedia === "function" ? matchMedia("(max-width: 480px)") : null;
    const onNarrow = () => this.set({ narrow: !!mq?.matches });
    mq?.addEventListener?.("change", onNarrow);
    this.life.defer(() => {
      unforward();
      removeEventListener("message", onMessage);
      removeEventListener("mouseover", onOver);
      removeEventListener("keydown", onKey);
      removeEventListener("keyup", onKey);
      removeEventListener("pointerdown", onPress, true);
      removeEventListener("keydown", onShellKey, true);
      removeEventListener("focusin", onFocusIn, true);
      removeEventListener("blur", onBlur);
      removeEventListener("focus", onFocus);
      removeEventListener("popstate", onPop);
      mq?.removeEventListener?.("change", onNarrow);
    });
  }

  /** The frame's document said `clax:bye`: it is going away, perhaps to
   * another site's document. Nothing more is sent in sandbox mode, nothing
   * the frame asks is answered, and the page and its pins are forgotten,
   * until the next document greets. A page that posts this itself only cuts
   * itself off, as `clax:cancel` only turns its own comment mode off. */
  private frameLeft(): void {
    this.gate.bye();
    this.leaveDocument();
    this.failedParts.clear();
    this.forgetBlocked();
    this.set({ file: null, resolved: {} });
  }

  /** The frame's document is gone, or is not the page: what serves it live
   * (the room socket, sample streams) ends now, not at the next hello. */
  private leaveDocument(): void {
    this.host?.leave();
    this.liveView?.left();
  }

  /** `waited`: a pick start judged again after waiting for the app host's
   * release attestation (see `clax:pick-start`). */
  private onMessage(e: MessageEvent, waited = false): void {
    if (this.disposed) return;
    const origin = this.s.origin ?? "";
    const hs = this.hs;
    if (hs?.phase === "start" && hs.el === this.frame?.el) {
      const st = acceptSiteState(e, this.frameWin(), origin);
      if (st) { void this.redeem(hs, st); return; }
    }
    if (acceptByeFromFrame(e, this.frameWin(), origin)) { this.frameLeft(); return; }
    const m = acceptFromFrame(e, this.frameWin(), origin);
    if (!m) return;
    switch (m.type) {
      case "clax:no-cookie": this.noCookie(); break;
      case "clax:storage-access": this.storageAnswered(); break;
      case "clax:hello": {
        // A stale or foreign document in the frame, or one naming a page
        // this version does not hold, gets no welcome, no anchors, and no pins;
        // nor does a draft page, which is never the version's page (its
        // agent's script may greet as one: it gets no capability).
        const greeted = typeof m.file === "string" && m.file ? m.file : INDEX_FILE;
        this.gate.hello(this.s.showDraft === null && helloMatches(m, this.id, this.shown()) && this.holds(greeted));
        if (this.hs?.phase === "code") { this.hs.phase = "done"; if (this.hs.el === this.frame?.el) this.frame.reveal(); }
        this.pendingPick = null;
        this.failedParts.clear();
        // Another document's reports go with it; the same document greeting
        // again (`again`) tells them again after its welcome.
        if (m.again !== true || !this.gate.open) this.forgetBlocked();
        this.set({ resolved: {} });
        this.anchorIds.forget();
        if (!this.gate.open) { this.leaveDocument(); this.set({ file: null }); break; }
        this.host?.reset();
        this.set({ file: greeted });
        // The address bar follows the frame to another page. A link the page
        // handed over already pushed its URL; any other navigation (a script,
        // a form) made the frame's own history entry, so the URL is replaced.
        const r = parseShellPath(location.pathname);
        if (r.kind !== "artifact" || r.file !== greeted) setUrl(this.here(this.pinnedVersion) + location.hash);
        // A fragment the page was not sent to (an adopted frame's, or one
        // the address bar moved to before it greeted) goes first, so the
        // page reports it after the welcome rather than its own.
        if (this.pendingFragment !== null) {
          this.send({ type: "clax:hash", hash: this.pendingFragment });
          this.pendingFragment = null;
        }
        this.send({ type: "clax:welcome", mode: this.s.commenting ? "comment" : "view", ...this.app?.welcome(greeted, m.again === true) });
        this.resolveAll();
        this.sendFocus();
        this.liveView?.hello();
        const p = this.pendingScroll;
        if (p) {
          // The jump's page greeted: scroll there. Another page greeted: the
          // viewer moved on, so the jump is dropped without a notice.
          this.clearPending();
          if (p.thread.anchor.file === greeted) this.send({ type: "clax:scroll-to", anchor: p.thread.anchor, sameVersion: p.thread.version_n === this.shown() });
        }
        break;
      }
      case "clax:pick-start": {
        // The viewer's pick itself: taken only in comment mode and while the
        // viewer's latest input went to the frame (`frameGesture`, the
        // composer tier). A refused start shows the viewer the hint only when
        // it can be their own press (`pickHintAllowed`), so a page posting
        // starts cannot show it while the viewer uses the shell. So a page can
        // post a pick of its own only while no pick of the bridge's is pending
        // and within the user-activation window (about five seconds) after
        // the viewer's latest input, once the viewer has clicked or pressed a
        // key in the page, moved the pointer onto or over it (by a real move,
        // not a layout change), turned the wheel or touched it there since
        // their latest input to the shell, or Tabbed into it. The page can
        // move focus into itself, so after a click on the shell's Comment
        // button, or on Cancel or Post in a composer that brings comment mode
        // back, it can forge a pick once the pointer moves, never while it
        // rests where that input left it. The composer then shows the pick's
        // quote or area label and screenshot, not where it anchors, and
        // nothing is posted without the viewer.
        //
        // A taken start opens the composer at once, focused, with its
        // screenshot to come (`clax:pick`), and turns comment mode off. The
        // bridge never has two picks in flight, so a start arriving with the
        // viewer's gesture while comment mode is still off for a taken one
        // whose screenshot is pending means one was forged: both are refused,
        // and the first one's composer closes and comment mode comes back,
        // unless the viewer has typed in it (then it stays, with its pick).
        // Once the viewer turns comment mode back on, a pending pick no longer
        // stands in the way of their next one.
        //
        // Every start refused is answered `clax:pick-refused`, so the bridge
        // renders no clip for it; a taken one's composer, once its textarea
        // has focus, sends `clax:composer-ready`, and only then does the
        // bridge render the clip, so its work never delays that focus.
        if (!this.gate.open || typeof m.pickId !== "string" || m.pickId.length > 64) break;
        const refuse = () => this.send({ type: "clax:pick-refused", pickId: m.pickId });
        const pending = this.pendingPick;
        if (pending && !this.s.commenting && Date.now() - pending.at <= PICK_WAIT_MS) {
          refuse();
          if (!frameGesture()) break;
          if (this.s.draft?.pickId === pending.pickId && this.composerText.trim()) break;
          this.pendingPick = null;
          this.send({ type: "clax:pick-refused", pickId: pending.pickId });
          this.set(s => ({ draft: s.draft?.pickId === pending.pickId ? null : s.draft }));
          if (this.resumeAfter === pending.pickId) {
            this.resumeAfter = null;
            if (!this.s.deleted) this.set({ commenting: true });
          }
          break;
        }
        if (!this.s.commenting) { refuse(); break; }
        this.pendingPick = null;
        if (!frameGesture()) {
          // In app mode the host's release attestation may still be on its
          // way: the start is judged again once it lands, or after the wait.
          if (!waited && hostArrival.pending()) {
            this.pickWait?.();
            this.pickWait = afterHostAttestation(PICK_ATTEST_WAIT_MS, () => { this.pickWait = null; this.onMessage(e, true); });
            break;
          }
          refuse(); if (pickHintAllowed()) this.showHint(MOVE_TO_PICK); break;
        }
        // The page's script can post a start too: the thread goes on the page
        // the frame greeted as and the version the view shows, with an anchor
        // rebuilt field by field, of a kind a pick makes.
        const file = this.s.file;
        if (m.version !== this.shown() || !file) { refuse(); break; }
        let anchor: Anchor;
        try { anchor = pageAnchor(m.anchor, file, { area: true }); } catch { refuse(); break; }
        const pickId = m.pickId;
        this.pendingPick = { pickId, at: Date.now() };
        this.set({ commenting: false });
        this.resumeAfter = pickId;
        const shown = respaced(anchor.quote, m.desc?.text) ?? undefined;
        this.set({ draft: { pickId, anchor, version: this.shown(), clip: null, capturing: true, clipToken: pickId, ...(shown ? { shown } : {}) } });
        break;
      }
      case "clax:pick": {
        // The screenshot for the composer the pick's start opened, taken once;
        // a clip the daemon would not keep is dropped here, with the reason
        // shown. The anchor is the start's.
        if (typeof m.pickId !== "string" || this.pendingPick?.pickId !== m.pickId) break;
        this.pendingPick = null;
        const png = m.clipPng instanceof ArrayBuffer && m.clipPng.byteLength > 0 ? m.clipPng : null;
        const tooBig = !!png && png.byteLength > MAX_CLIP_BYTES;
        const clipError = tooBig ? "the screenshot was too large to keep" : typeof m.clipError === "string" ? m.clipError : undefined;
        this.set(s => ({ draft: withClip(s.draft, m.pickId, png && !tooBig ? new Blob([png], { type: "image/png" }) : null, clipError) }));
        break;
      }
      case "clax:anchors": {
        if (this.customLive) break;
        // Mapped back now, through the handles of the page that is greeted
        // at this message: a later greeting forgets them.
        const found: AnchorResult[] = [];
        for (const r of m.results) {
          const tid = this.anchorIds.thread(r.id);
          if (tid) found.push({ ...r, id: tid });
        }
        this.set(s => {
          const next = m.requestId ? {} as Record<string, AnchorResult> : { ...s.resolved };
          for (const r of found) next[r.id] = r;
          return { resolved: next };
        });
        break;
      }
      case "clax:cancel": this.set({ commenting: false }); break;
      // C pressed in the page: the shell's own C, from the frame.
      case "clax:shortcut": {
        const a = pageKeyAction(m.key);
        if (a && this.gate.open) this.shortcut(a, "page");
        break;
      }
      case "clax:hash":
        // The page's fragment moved (a link, a script): the address bar
        // follows in place, once per animation frame (or `nextFrame`'s
        // timer, where frames do not come) with the latest fragment; the
        // frame's own history entry carries the move.
        if (!this.gate.open || !validHash(m.hash)) break;
        this.frameHash = m.hash;
        if (!this.hashFrame) {
          this.hashFrame = nextFrame(() => {
            this.hashFrame = null;
            if (location.hash !== this.frameHash) setUrl(location.pathname + location.search + this.frameHash);
          });
        }
        break;
      case "clax:navigate": {
        // A link the page handed over, from a document that greeted and is
        // not already leaving (one entry per greeting page). An HTML page of
        // this version is one history entry; another file of the version
        // loads in the frame as a plain link would; anything else is ignored.
        if (!this.gate.open || typeof m.file !== "string" || !this.holds(m.file)) break;
        const hash = validHash(m.hash) ? m.hash : "";
        this.clearPending();
        if (this.isPage(m.file)) this.openPage(m.file, hash);
        else this.navigateFrame(m.file, false, hash);
        break;
      }
      case "clax:degraded": {
        // A lazy part of the bridge did not load in the greeted page (its
        // CSP, say): the viewer is told, and comment mode goes off if it was
        // the comment part. The page could post this itself, so the notice
        // is the shell's own words only, never the message's text.
        // A part without words of the shell's (the live layers') shows nothing.
        if (!this.gate.open || typeof m.part !== "string" || !Object.hasOwn(PART_FAILED, m.part)) break;
        this.failedParts.add(m.part as keyof typeof PART_FAILED);
        this.showPartFailed(m.part as keyof typeof PART_FAILED);
        if (m.part === "comment") this.set({ commenting: false });
        break;
      }
      case "clax:blocked": {
        // The lockdown blocked the greeted page from another site: the
        // notice names it (StageIsland). The page could post this itself,
        // so it is checked and kept as text, at most BLOCKED_MAX, and
        // nothing is done because of it.
        if (this.gate.open && this.blockedSites.add(m, this.s.origin ?? "")) this.set({ blocked: this.blockedSites.sites });
        break;
      }
      case "clax:hover": break;
      // The live layers: this viewer's pointer and selection in the greeted
      // page, and where it drew the others' pointers. The daemon checks the
      // shapes it relays; the tags take only keys the shell gave the frame.
      case "clax:cursor": case "clax:peer-at": if (this.gate.open) this.liveView?.fromFrame(m); break;
      case "clax:use": case "clax:call": if (this.gate.open) void this.host?.handle(m); break;
    }
  }

  /** Loads the threads; the result settles once their answer (or its
   * failure, said in a notice) is taken.
   * @internal */
  loadThreads(): Promise<void> {
    const done = this.threadLoad.begin();
    return report(listThreads(this.id), LOAD_FAILED, this.noticeFor(LOAD_FAILED)).then(r => {
      done(r);
      // A thread the address names that is not here (deleted, or never was) is dropped from it, quietly.
      const want = this.wantThread;
      if (r !== undefined && want !== null && !this.s.threads.some(t => t.id === want)) {
        this.wantThread = null;
        if (new URLSearchParams(location.search).get("thread") === want) this.writeThread(null);
      }
    });
  }

  private streamAsked = false;
  /** Settles once the view's topics are watched, or the view ended first:
   * the page's stream takes the question feeds' topics with them. */
  private streamOpen: () => void = () => {};
  private readonly streamOpened = new Promise<void>(r => { this.streamOpen = r; });
  /** Opens the stream, once. */
  private openStream(): void {
    if (this.streamAsked || !this.live || this.disposed) return;
    this.streamAsked = true;
    const open = async (viewerChanged: boolean) => {
      // The owner shell's token request sets the events cookie first, so the
      // daemon counts its stream as the owner shell's (a LAN view gets none).
      // The stream's code loads here, off the artifact entry.
      const [m] = await Promise.all([import("./artifact-stream"), getToken()]);
      if (!this.live) return;
      // A new viewer is another caller: every tab's stream reopens, and each
      // view hears `ready` and refetches at the new level.
      if (viewerChanged) m.reconnect();
      this.stream ??= new m.ArtifactStream(this.id, {
        threads: () => this.s.threads,
        presence: () => this.s.presence,
        changeThreads: f => this.changeThreads(f),
        beginThread: tid => this.threadLoad.beginThread(tid),
        event: e => m.onArtifactEvent(this, e),
        page: e => this.host?.onEvent(e),
        spectate: code => this.spectate(code),
        seated: () => this.seated(),
        disposed: () => this.disposed,
      });
      this.watchDocs();
    };
    // The daemon reads the viewer cookie when the stream opens (its level for
    // `doc` events is fixed then), so open it once the lookup has set the
    // cookie, and reopen when a later lookup or a rename changes the viewer.
    const first = () => { if (this.live && !this.stream) void open(false).finally(() => this.streamOpen()); };
    void getViewer().then(first, first);
    this.life.defer(onViewer(() => { if (this.live && this.stream) void open(true); }));
  }

  // ---- spectator mode (spec 2026-10-11-clax-dev-hosted-design §16.1, §16.2) ----

  /** Stops the snapshot poll, while one runs. */
  private stopSpectating: () => void = () => {};
  private spectating = false;

  /** @internal The daemon refused this viewer a live seat, or released it
   * (`code`): the view turns read-only and polls the snapshot. */
  spectate(code: string): void {
    if (this.disposed) return;
    this.set(s => ({ spectator: { code, joinable: s.spectator?.joinable ?? false }, commenting: false, selection: EMPTY_SELECTION, draft: null }));
    // A spectator holds no live socket: it sends and hears no live layers.
    this.liveView?.pause();
    if (this.spectating) return;
    this.spectating = true;
    let stop: (() => void) | null = null;
    let gone = false;
    this.stopSpectating = () => { gone = true; stop?.(); this.spectating = false; this.stopSpectating = () => {}; };
    void import("./spectator").then(m => { if (!gone && !this.disposed) stop = m.spectate(this); }, () => {});
  }

  /** @internal The live topics are live: the view holds a seat again. */
  seated(): void {
    if (!this.s.spectator) return;
    this.stopSpectating();
    this.set({ spectator: null });
    this.liveView?.resume();
  }

  /** Join live: asks the daemon for a live seat again. */
  joinLive(): void {
    if (!this.s.spectator) return;
    this.set(s => ({ spectator: s.spectator && { ...s.spectator, joinable: false } }));
    this.stream?.rejoin();
  }

  /** The `docs` topic, once the stream is open, for a page that declares `db`. */
  private watchDocs(): void {
    if (this.s.data?.artifact.capabilities_in_force?.db) this.stream?.watchDocs();
  }

  /** Takes the artifact's agents as listed now: the Send target stays while
   * it names a live agent, else becomes the default (`defaultTarget`). */
  private agentsChanged(agents: AgentView[]): void {
    this.set(s => ({ agents, sendTo: s.sendTo !== null && agents.some(a => a.live && a.handle === s.sendTo) ? s.sendTo : defaultTarget(this.id, agents) }));
  }

  /** Orders the artifact's refetches against the stream's working deltas:
   * each takes a ticket, and an answer never replaces what a later one, or
   * a delta heard after it started, already set. */
  /** @internal */
  clock = 0;
  /** @internal */
  workingAt = 0;
  private agentsAt = 0;

  /** The agents a refetch with ticket `t` answered, unless a later refetch's answer is in. */
  /** @internal */
  agentsFetched(t: number, agents: AgentView[]): void {
    // Who an `@name` reaches follows the agents, once a composer asked.
    if (this.reachWanted) this.refreshReach();
    if (t < this.agentsAt) return;
    this.agentsAt = t;
    this.agentsChanged(agents);
  }

  private agentsFetch = false;
  /** Refetches the artifact's agents; one request at a time, and again
   * after it when asked meanwhile, so the last answer is from after the
   * last change. */
  private agentsAgain = false;
  /** @internal */
  refreshAgents(): void {
    if (this.disposed) return;
    if (this.agentsFetch) { this.agentsAgain = true; return; }
    this.agentsFetch = true;
    const t = ++this.clock;
    getArtifact(this.id).then(d => this.agentsFetched(t, d.artifact.participants?.agents ?? []), () => {}).finally(() => {
      this.agentsFetch = false;
      if (this.agentsAgain) { this.agentsAgain = false; this.refreshAgents(); }
    });
  }

  private reachWanted = false;
  private reachFetch = false;
  private reachAgain = false;
  /** A composer opened or an `@` was typed: the agents an `@name` reaches
   * are fetched the first time, and from then on with each refetch of the
   * artifact's agents, one request at a time. Not on first paint. */
  wantReach(): void {
    if (this.reachWanted || this.disposed) return;
    this.reachWanted = true;
    this.refreshReach();
  }
  private refreshReach(): void {
    if (this.disposed) return;
    if (this.reachFetch) { this.reachAgain = true; return; }
    this.reachFetch = true;
    reachableAgents(this.id).then(reach => { if (!this.disposed) this.set({ reach }); }, () => {}).finally(() => {
      this.reachFetch = false;
      if (this.reachAgain) { this.reachAgain = false; this.refreshReach(); }
    });
  }

  /** A send to `to` (or without one): remembered as this viewer's target on
   * success. A target that ended since the last refetch (`unknown_agent`)
   * refetches the agents, so the next Send names a live one; the failure
   * shows and the send is never retried without `to`. */
  /** @internal */
  sendTracked<T>(p: Promise<T>, to: string | null): Promise<T> {
    return p.then(v => { if (to !== null) rememberTarget(this.id, to); return v; }, (e: unknown) => {
      if (e instanceof ApiError && e.code === "unknown_agent") this.refreshAgents();
      throw e;
    });
  }

  /** Sends `ids` as one batch with the selection bar's note to `sendTo`;
   * on success the selection and note clear. One batch at a time. */
  private async sendIds(ids: string[]): Promise<void> {
    if (!ids.length || this.s.batchBusy) return;
    const to = this.s.sendTo;
    this.set({ batchBusy: true });
    const r = await report(this.whileBusy(this.sendTracked(sendBatch(this.id, ids, this.s.batchNote.trim() || null, to), to).catch(e => this.refused(e))), SEND_FAILED, this.noticeFor(SEND_FAILED));
    if (r) {
      this.changeThreads(ts => r.threads.reduce((all, t) => upsert(all, t), ts));
      this.set({ selection: EMPTY_SELECTION, batchNote: "" });
    }
    this.set({ batchBusy: false });
  }

  /** The artifact's Comments switch is now `on` (the Share dialog changed
   * it, or the daemon refused a comment `comments_off`): off, comment mode
   * ends and the open composer closes. */
  noteComments(on: boolean): void {
    this.set(s => s.data ? { data: { ...s.data, artifact: { ...s.data.artifact, comments: on } }, ...!on && { commenting: false, draft: null } } : {});
  }
  /** Takes a `comments_off` refusal as the switch turned off, and rethrows `e`. */
  refused(e: unknown): never {
    if (e instanceof ApiError && e.code === "comments_off") this.noteComments(false);
    throw e;
  }

  private saveThread(p: Promise<Thread>, prefix: string): void { void this.saving(p, prefix); }
  /** Saves `p`'s thread into the view once it answers; settles once it has (or failed, said in the notice). */
  private saving(p: Promise<Thread>, prefix: string): Promise<void> {
    return report(this.whileBusy(p.catch(e => this.refused(e))), prefix, this.noticeFor(prefix)).then(t => { if (t) this.saved(t); });
  }

  /** A write's answer, `t`, joins the view. */
  private saved(t: Thread): void {
    this.changeThreads(ts => upsert(ts, t));
    // A linked thread's write is queued to go up beside this answer; the
    // event saying so may have come first, so the thread is read again. The
    // read is a load of that thread (`ThreadSync.beginThread`): the event
    // may also land while it is in flight, after the daemon read the thread
    // and before its answer arrives, and is then replayed on the answer
    // rather than undone by it.
    if (t.linked && !t.linked.unlinked) {
      const done = this.threadLoad.beginThread(t.id);
      void fetchThread(this.id, t.id).then(done, () => done(undefined));
    }
  }

  // ---- intents ----

  /** Whether the view can enter comment mode: not on a live page (its
   * comments come from Chrome with the Clax extension), for a spectator,
   * with Comments off, or while an agent's draft is shown. */
  mayComment(s: ViewState = this.s): boolean { return !s.data?.artifact.live && !s.spectator && !commentsOff(s) && s.showDraft === null; }

  /** The Comment button and C; nothing where `mayComment` is false. */
  toggleComment(): void { if (this.mayComment()) { this.resumeAfter = null; this.set(s => ({ commenting: !s.commenting })); } }

  /** A page's `shell.commentMode(on)`: enters comment mode, or leaves it
   * unless the composer holds typed text, and says whether comment mode is
   * on afterwards; `null`, changing nothing, where `mayComment` is false and
   * in the app's inspect view. */
  pageCommenting(on: boolean): boolean | null {
    if (!this.mayComment() || inspectQuery(location.search)) return null;
    if (on !== this.s.commenting && (on || !this.composerText.trim())) { this.resumeAfter = null; this.set({ commenting: on }); }
    return this.s.commenting;
  }

  // ---- agents' drafts (hosted spec §16.4) ----

  /** The ticket of the latest `drafts` event (see `clock`). */
  /** @internal */
  draftsAt = 0;
  /** The drafts' code (view/drafts.ts), once a listing or event named a draft. */
  /** @internal */
  drafts: Drafts | null = null;
  private draftsLoad: Promise<void> | null = null;
  /** The latest list heard while the drafts' code loads. */
  private draftsHeld: DraftView[] = [];

  /** Shows `agent`'s draft in the frame in place of the version. */
  showDraftOf(agent: string): void { this.drafts?.show(agent); }
  /** Shows the version again. */
  backFromDraft(): void { this.drafts?.back(); }

  /** The live drafts are `list` now. Their code loads at the first list
   * that names one; until then, and while it loads, the latest list waits. */
  draftsChanged(list: DraftView[]): void {
    if (this.drafts) return this.drafts.changed(list);
    if (!list.length && !this.draftsLoad) return;
    this.draftsHeld = list;
    this.draftsLoad ??= import("./drafts").then(m => {
      if (this.disposed) return;
      const d = this.drafts = new m.Drafts(this);
      this.life.defer(() => d.dispose());
      d.changed(this.draftsHeld);
    }, () => { this.draftsLoad = null; });
  }

  /** The live drafts as the view loads: the bootstrap block's, else fetched.
   * The block's are taken once; a later load of the artifact fetches them. */
  private firstDrafts(): void {
    const list = this.draftsBooted ? undefined : draftsKnown();
    this.draftsBooted = true;
    if (!list) this.loadDrafts();
    else if (!this.draftsAt) this.draftsChanged(list);
  }
  private draftsBooted = false;

  /** Fetches the live drafts; an answer never replaces a later event's list. */
  loadDrafts(): void {
    const t = ++this.clock;
    getDrafts(this.id).then(list => { if (!this.disposed && this.draftsAt < t) this.draftsChanged(list); }, () => {});
  }
  togglePanel(): void { this.set(s => ({ panel: !s.panel, fresh: null })); }
  /** The viewer acted on the thread marked New (`fresh`): the mark goes. */
  freshSeen(): void { if (this.s.fresh) this.set({ fresh: null }); }
  /** Whether the collapsed drawer's strip shows now (the sidebar island's
   * `railShows`): a comment posted while it does leaves the drawer collapsed. */
  private strip = false;
  setStrip(on: boolean): void { this.strip = on; }

  closeSheet(): void { this.set({ sheet: null }); }

  /** The sheet's code did not load: close it, so the keys act again, and say so. */
  sheetFailed(): void { this.set({ sheet: null, notice: `${SHEET_FAILED}.` }); }

  /** A shell key (spec §8, "Keys"); `keyAction` decided it applies, or, for
   * one pressed in the `page`, `pageKeyAction`. Returns whether it acted, so
   * a key that does nothing is left to the browser. Nothing acts while the
   * sheet, a page's prompt or the composer is open, or while the keys are
   * held: a shell key while they are not the shell's (`keysOwned`), Escape
   * (handled in `listen`) being their only shell key; a page's while they
   * are held for it (`pageKeysHeld`), or while the frame does not hold the
   * viewer's gesture (`frameGesture`: the page can post `clax:shortcut`
   * itself, so it counts only as a pick's start does). */
  shortcut(a: KeyAction, from: "shell" | "page" = "shell"): boolean {
    const s = this.s;
    const owned = from === "shell" ? this.keysOwned : !this.pageKeysHeld && frameGesture();
    if (!viewReady(s) || s.deleted || s.sheet || s.ask || s.draft || !owned) return false;
    if (a === "report") {
      // Only where the feedback integration runs (`feedback/slot.svelte.ts`).
      const r = reportKey.current;
      if (!r) return false;
      r();
    } else if (a === "help") this.set({ sheet: "keys" }); else this.toggleComment();
    return true;
  }
  private readonly pendingLook = new Set<string>();
  private lookTimer: (() => void) | undefined;
  /** This viewer looked at `t` (spec §10, "Participants and attention";
   * decided: Q4); marks go out at most once per `LOOK_EVERY_MS`. */
  look(t: Thread): void {
    const mark = this.s.looked[t.id];
    if (mark && mark >= (t.comments.at(-1)?.created_at ?? "")) return;
    this.pendingLook.add(t.id);
    this.lookTimer ??= after(LOOK_EVERY_MS, () => {
      this.lookTimer = undefined;
      const ids = [...this.pendingLook];
      this.pendingLook.clear();
      // A batch that failed goes back, for the next look's batch to carry.
      void putLooked(this.id, ids).then(m => {
        if (!m) for (const id of ids) this.pendingLook.add(id);
        else if (!this.disposed) this.set(s => ({ looked: { ...s.looked, ...m } }));
      });
    });
  }

  /** Opens menu `m` from the top bar, or closes it when open. */
  openMenu(m: "versions" | "people"): void { this.set(s => ({ menu: s.menu === m ? null : m, askName: null })); }
  closeMenu(): void { this.set({ menu: null, askName: null }); }
  /** The name prompt closed with no name given: the reopen it was for is forgotten. */
  forgetReopen(): void { this.reopenAfterName = null; }

  /** The version menu: the latest is the unpinned URL. */
  chooseVersion(n: number): void { nav.assign(this.here(n === this.latest() ? null : n)); }
  /** Copies the view's link; a copy the browser refused says so. */
  copyLink(): void { navigator.clipboard.writeText(location.origin + this.here(this.pinnedVersion) + location.hash).catch(() => this.noticeFor(COPY_FAILED)(`${COPY_FAILED}.`)); }
  reloadLatest(): void { nav.assign(this.here(null)); }
  dismissNotice(): void { this.set({ notice: null }); }
  /** Hides the blocked notice until another document greets. */
  dismissBlocked(): void { this.set({ blockedDismissed: true }); }
  private forgetBlocked(): void {
    this.blockedSites.clear();
    if (this.s.blocked.length || this.s.blockedDismissed) this.set({ blocked: [], blockedDismissed: false });
  }
  /** The artifact's site now holds `policy` (the Content Security Policy setting's
   * answer): the view says so from now on. */
  policyChanged(policy: ContentSecurityPolicy): void { this.set({ policy }); }

  /** The declaration the approval bar shows: what the current version asks
   * for, once the daemon says this viewer may approve it and "Not now" has
   * not hidden this declaration. */
  pending(s: ViewState = this.s): PendingCapabilities | null {
    const a = s.data?.artifact;
    const p = a?.may_approve === true ? a.pending_capabilities ?? null : null;
    return p && p.declaration_sha256 !== s.approvalHidden ? p : null;
  }
  /** Hides the bar for the declaration it shows, for this view only. */
  notNow(): void {
    const p = this.pending();
    if (p) this.set({ approvalHidden: p.declaration_sha256 });
  }
  /** Shows the bar again for a declaration "Not now" hid, so Approve acts on it (the Permissions panel's Review). */
  showApproval(): void { this.set({ approvalHidden: null }); }
  /** Approves `p`, the declaration the person was shown (the bar's, or the
   * Permissions panel's own read): its version, its digest and its waiting
   * frame sites, never a list read since. Then refetches the artifact,
   * so what is now in force reaches the open page without a reload
   * (`takeApproval`): the frame stays on its document and its version. A
   * 409 means the declaration changed under the bar: the artifact is
   * refetched and the bar shows the new one, with no retry. */
  async approve(p: PendingCapabilities): Promise<void> {
    if (this.s.approving) return;
    this.set({ approving: true });
    try {
      await approveCapabilities(this.id, p.version, p.declaration_sha256, p.frames ?? []);
    } catch (e) {
      if (this.disposed) return;
      if (e instanceof ApiError && e.status === 409) await this.refetchArtifact();
      else this.setNotice(failureText(APPROVE_FAILED, e));
      this.set({ approving: false });
      return;
    }
    if (this.disposed) return;
    this.approvedHere = true;
    await this.refetchArtifact();
    this.set({ approving: false });
  }
  /** Another view, or an agent's publish, changed what is approved: refetch
   * the artifact and judge the declaration in force against the one the
   * frame was served (`takeApproval`). */
  permissionsChanged(): void { void this.refetchArtifact(); }
  /** Reloads the shown version, so the page is served the declaration now in force. */
  reloadHere(): void { holdKeysAcrossLoad(); nav.assign(this.here(this.pinnedVersion)); }
  /** A ticket for one fetch of the artifact's approval fields; an answer older than the latest ticket is dropped (`takeApproval`). */
  approvalTicket(): number { return ++this.approvalAsked; }
  /** Takes the fields about approval from a fresh answer `a` for the artifact
   * (ticket `t`): who may approve depends on the caller, and the owner's
   * browser is the owner only once its token request has set the owner
   * cookie, after the document that carried the first answer. Then the
   * declaration in force is judged against the one the frame is served.
   * When the frame shows the current version and only `GATED` names
   * moved (an approval landed, or one was withdrawn), it goes to the
   * capability host (`CapabilityHost.redeclare`), which tells the page what
   * it gained or lost (`clax:available`, the page's `onAvailable`), with no
   * reload; but what the page may frame is its response's `frame-src`, so
   * when they moved and anything approved is gone (an approved
   * `frame.sites` entry among it), or this view's own approve moved them
   * (the first answer taken since it landed, whichever read asked for
   * it), the page is reloaded at once, and when another view's approval
   * only added to them, the top bar shows Reload. Any
   * other change (a name that needs no approval, or a frame on an older
   * version, which the current version's declaration does not describe)
   * reloads at once when something is gone, and shows Reload in the top
   * bar when something was only gained. */
  takeApproval(t: number, a: Artifact): void {
    const fields = (x: Artifact) => JSON.stringify([x.capabilities, x.capabilities_in_force ?? null, x.may_approve === true, x.pending_capabilities ?? null]);
    const cur = this.s.data?.artifact;
    if (this.disposed || t !== this.approvalAsked || !cur) return;
    const own = this.approvedHere;
    this.approvedHere = false;
    if (fields(cur) !== fields(a)) {
      this.set(s => s.data ? { data: { ...s.data, artifact: { ...s.data.artifact, capabilities: a.capabilities, capabilities_in_force: a.capabilities_in_force, may_approve: a.may_approve, pending_capabilities: a.pending_capabilities } } } : {});
    }
    const next = (a.capabilities_in_force ?? {}) as Declared;
    const moved = declarationMoved(this.served, next);
    if (moved === "same") {
      if (this.s.declarationStale) this.set({ declarationStale: false });
      return;
    }
    // Live only what an approval or a withdrawal changes, and only for the
    // version the declaration in force is the current version's.
    if (this.shown() === a.current_version && onlyGatedMoved(this.served, next)) {
      // A framed clax approved or withdrawn is in the page's `frame-src`,
      // which only a new response carries: a withdrawal, or an approval
      // this view made, reloads the page at once; a site only gained
      // elsewhere waits for the person's Reload, as any other gain does.
      if (framesMoved(this.served, next)) {
        if (own || moved === "removed") this.reloadHere();
        else if (!this.s.declarationStale) this.set({ declarationStale: true });
        return;
      }
      this.served = next;
      void this.host?.redeclare(next);
      return;
    }
    if (moved === "removed") this.reloadHere();
    else if (!this.s.declarationStale) this.set({ declarationStale: true });
  }
  /** Refetches the artifact and takes the fields about approval from the answer. */
  private async refetchArtifact(): Promise<void> {
    const t = this.approvalTicket();
    try { this.takeApproval(t, (await getArtifact(this.id)).artifact); } catch { /* the next event or reload shows it */ }
  }
  setMe(v: Viewer): void {
    this.set({ me: v });
    const r = this.reopenAfterName;
    if (!r || !v.display_name) return;
    this.reopenAfterName = null;
    // Only the thread as it is now, still resolved, and only soon after the ask.
    const t = this.s.threads.find(x => x.id === r.id);
    if (t?.status === "resolved" && Date.now() <= r.until) this.resolveThread(t);
  }
  hover(t: Thread | null): void { this.set({ hovered: t?.id ?? null }); }
  /** Brings thread `tid`'s card in the drawer to the top of the drawer's
   * scroll area once it renders (the thread list loads after the first
   * paint; in the timeline its row opens on the selection), within
   * `REVEAL_MS`; dropped when the selection moves on. In the timeline its
   * row's head goes there, above the open card. Only the drawer's card
   * counts: a pin's card shows the same thread over the frame, before the
   * drawer in the document, and may not have gone yet. With `focus`, its
   * head takes focus, and takes it again (brought to the top again) should
   * the drawer, still settling within `REVEAL_MS`, render the card anew and
   * focus fall to the page's body; once focus is elsewhere, it is left. */
  private reveal(tid: string, focus = false): void {
    let placed = false;
    const shown = (): boolean => {
      if (this.s.selected !== tid) return true;
      const card = [...document.querySelectorAll<HTMLElement>("aside.sidebar .thread-card")].find(c => c.dataset.thread === tid);
      if (!card) return false;
      const head = card.querySelector<HTMLElement>("button.card-head");
      const active = document.activeElement;
      if (placed && (!focus || (active && active !== document.body && active !== head))) return true;
      if (!placed || active !== head) {
        toTop(card.closest<HTMLElement>(".tl-thread") ?? card);
        if (focus) head?.focus({ preventScroll: true });
      }
      placed = true;
      return !focus;
    };
    if (shown()) return;
    const watch = new MutationObserver(() => { if (shown()) done(); });
    const cancel = after(REVEAL_MS, () => done());
    const done = () => { watch.disconnect(); cancel(); };
    watch.observe(document.body, { childList: true, subtree: true });
    this.life.defer(done);
  }
  /** The app's thread view opened on thread `id` (outlined while it is
   * open), or closed (null). */
  focusThread(id: string | null): void {
    if (id === this.appFocus) return;
    this.appFocus = id;
    this.sendFocus();
  }
  /** A pin's click: the sidebar opens on its thread. */
  openPin(t: Thread): void {
    this.pinPressed = null;
    this.set({ panel: true });
    this.selectThread(t);
    this.writeThread(t.id);
  }
  /** A pin's click, tap or Enter: its thread is selected (outlined in the
   * page) and its card opens over the frame (Pins.svelte); the drawer stays
   * as it is, and so does the address. */
  pressPin(t: Thread): void { this.pinPressed = t.id; this.selectThread(t); }
  /** A pin's card let go (a pointer's click on its pin): no thread is selected. */
  unselect(): void { this.pinPressed = null; this.set({ selected: null }); }
  /** Names thread `tid` (none: null) in this view's address, replacing its
   * history entry: a reload opens on it. Only the view's own address: no
   * other URL it makes carries it (`here`, `appQuery`). */
  private writeThread(tid: string | null): void {
    if (parseShellPath(location.pathname).kind !== "artifact") return;
    if (new URLSearchParams(location.search).get("thread") === tid) return;
    setUrl(location.pathname + threadQuery(location.search, tid) + location.hash);
  }
  /** "Activity →" on a pin's card: the drawer opens on the thread, brought into view, and focus goes to the thread's head there. */
  showInDrawer(t: Thread): void { this.openPin(t); this.reveal(t.id, true); }
  /** The Pins switch (the Activity drawer's tab row, the more menu): hides or shows every pin and highlight in the page, for this tab's session. */
  togglePins(): void { this.setPins(!this.s.pins); }
  private setPins(on: boolean): void {
    if (on === this.s.pins) return;
    keepPins(this.id, on);
    this.set({ pins: on });
  }

  /** A thread's anchor label pressed (a pin card's): its part of the page is
   * scrolled into view and flashes; on another page, that page opens on it
   * (`selectThread`). The selection and the drawer stay as they are. */
  showAnchor(t: Thread): void {
    if (t.anchor.file !== this.s.file) { this.selectThread(t); return; }
    if (!this.host?.reveal(t.id)) this.send({ type: "clax:scroll-to", anchor: t.anchor, sameVersion: t.version_n === this.shown() });
  }
  /** Selects `t` and brings it into view: in this page, or on the page it is on
   * (given up with a notice when that page does not greet in `pageWait.ms`). */
  selectThread(t: Thread): void {
    this.set({ selected: t.id, fresh: null });
    this.look(t);
    this.clearPending();
    if (t.anchor.file === this.s.file) {
      // A custom-anchors page brings its own threads into view; the shell
      // never scrolls it.
      if (!this.host?.reveal(t.id)) this.send({ type: "clax:scroll-to", anchor: t.anchor, sameVersion: t.version_n === this.shown() });
      return;
    }
    // A thread on a page this version does not hold is detached: nothing to open.
    if (!this.holds(t.anchor.file)) return;
    const cancel = after(pageWait.ms, () => {
      if (this.pendingScroll?.thread !== t) return;
      this.pendingScroll = null;
      this.noticeFor(OPEN_FAILED)(`${OPEN_FAILED} ${t.anchor.file}: the page did not load`);
    });
    this.pendingScroll = { thread: t, cancel };
    this.openPage(t.anchor.file);
  }

  /** Sends `t` to the agent `to` names (the chosen target by default; null: any agent, no target). */
  sendThread(t: Thread, to: string | null = this.s.sendTo): void { this.saveThread(this.sendTracked(sendToAgent(this.id, t.id, to), to), SEND_FAILED); }
  /** Ticks or unticks `t`; with `shift`, every card between the last one
   * ticked and `t` in `order`, the sidebar's order of its cards (the
   * threads' order without it). */
  toggleSelect(t: Thread, shift: boolean, order: string[] = this.s.threads.map(x => x.id)): void { this.set(s => ({ selection: toggle(s.selection, t.id, shift, order) })); }
  clearSelection(): void { this.set({ selection: EMPTY_SELECTION }); }
  setBatchNote(v: string): void { this.set({ batchNote: v }); }
  /** Sends the ticked threads as one batch. */
  sendSelection(): Promise<void> { return this.sendIds(this.s.selection.ids); }
  /** Sends every open thread not yet sent as one batch. */
  sendUnsent(): Promise<void> { return this.sendIds(unsent(this.s.threads).map(t => t.id)); }
  /** The agent picker: every Send goes to `handle` from now on, remembered for this artifact. */
  chooseTarget(handle: string): void { rememberTarget(this.id, handle); this.set({ sendTo: handle }); }
  /** Resolves an open thread; reopens a resolved one, as the daemon lets
   * the owner shell (its token) or a named viewer. A viewer with neither is
   * asked for its name (the people menu, `askName`), and the thread reopens
   * once it has one. */
  resolveThread(t: Thread): void {
    if (t.status === "open") {
      // An Undo pressed while this is in flight waits for it (`undoResolve`), so its late answer cannot resolve the thread again.
      const done = this.saving(resolveThread(this.id, t.id), RESOLVE_FAILED).finally(() => { if (this.resolving.get(t.id) === done) this.resolving.delete(t.id); });
      this.resolving.set(t.id, done);
      return;
    }
    void getToken().then(k => {
      if (k || this.s.me?.display_name) { this.saveThread(reopenThread(this.id, t.id, k), REOPEN_FAILED); return; }
      this.reopenAfterName = { id: t.id, until: Date.now() + REOPEN_NAME_MS };
      this.set({ menu: "people", askName: t.id });
    });
  }
  /** Undoes this viewer's resolve of a thread, `before` as it was then:
   * reopens it and, when the resolve dropped a send still waiting to be
   * taken (the daemon deletes a resolved thread's undelivered rows), sends
   * it again to the agent it was for, so it reads as it did. Reopening is
   * the daemon's reopen, which lets the owner shell (its token) or a named
   * viewer; a viewer with neither is told why it failed. Pressed while the
   * resolve is still in flight, it waits for that first. */
  async undoResolve(before: Thread): Promise<void> {
    await this.resolving.get(before.id);
    const k = await getToken();
    const t = await report(this.whileBusy(reopenThread(this.id, before.id, k).catch(e => this.refused(e))), REOPEN_FAILED, this.noticeFor(REOPEN_FAILED));
    if (!t) return;
    this.saved(t);
    // Sent again where it was going: to no agent in particular when it had
    // no owner, else to its owner by handle; an owner this view cannot name
    // is not guessed at (a send with no target would reach every agent).
    if (waitingSend(before) && (!before.owner || before.owner.handle)) this.sendThread(t, before.owner?.handle ?? null);
  }
  /** Posts `body` as a reply on `t`. A failure rejects, for the reply box
   * to say why beside it and keep the text; the stage says nothing, but
   * for a `comments_off` refusal, which takes the reply box away. */
  async reply(t: Thread, body: string): Promise<void> {
    this.freshSeen();
    this.saved(await this.whileBusy(addComment(this.id, t.id, body).catch(e => {
      if (e instanceof ApiError && e.code === "comments_off") this.noticeFor(POST_FAILED)(failureText(POST_FAILED, e));
      return this.refused(e);
    })));
  }
  /** The open composer's text: told to the live layers, and while it holds
   * any, the connection notice says what was written is kept. */
  composerInput(text: string): void { this.composerText = text; this.liveView?.text(null, text); connKept("composer", !!text.trim()); }
  /** The composer for `pickId` has focus: the bridge may render its clip now. */
  composerFocused(pickId: string): void { if (this.pendingPick?.pickId === pickId) this.send({ type: "clax:composer-ready", pickId }); }
  cancelDraft(): void { this.set({ draft: null }); }

  /** Posts `draft`'s comment (the open composer's), and in app mode hands
   * the thread to `app.posted` to send; a failure to post shows in the notice
   * and is rethrown so the composer stays. */
  async submitDraft(body: string, draft: Draft | null = this.s.draft): Promise<void> {
    if (!draft) return;
    try {
      const { thread, clip_error: clipError } = await this.whileBusy(createThread(this.id, { anchor: draft.anchor, body, version: draft.version, clip: draft.clip }));
      this.noticeFor(POST_FAILED)(null);
      this.noticeFor(CLIP_DROPPED)(clipError ? `${CLIP_DROPPED}: ${clipError}` : null);
      this.changeThreads(ts => upsert(ts, thread));
      // The viewer sees what they just made: the pins come back on.
      this.setPins(true);
      // Collapsed to its strip, the drawer stays so, and the strip says what
      // was posted (`posted`); else the drawer opens on the new thread, its
      // row and card marked New (`fresh`).
      this.set(this.strip && !this.s.panel ? { selected: thread.id, draft: null, posted: thread.id, fresh: null } : { selected: thread.id, draft: null, panel: true, fresh: thread.id });
      this.app?.posted(thread);
    } catch (e) {
      void report(Promise.reject(e), POST_FAILED, this.noticeFor(POST_FAILED));
      // A hosted daemon's visitor comments once named (a guest): the people
      // menu holds the name field.
      if (e instanceof ApiError && e.code === "guest_name_required") this.set({ menu: "people" });
      this.refused(e);
    }
  }
}
