// The shell end of the capability protocol: answers a frame's `clax:use`
// from the declaration and the view (availability.ts), runs `clax:call`s
// through one handler per capability, and relays SSE events to handlers that
// follow the stream. Every call is answered, with a value or `{code, message}`.
import type { Anchor, Box, BridgeToShell, ShellToBridge } from "../../../bridge/src/protocol";
import type { FileMeta, SampleStatus } from "../api";
import type { ArtifactEvent } from "../events";
import type { Thread } from "../threads";
import type { Working } from "../view/working-model";
import { type Declared, type Served, declaredConfig, isAvailable } from "./availability";
import { deviceLink } from "./device-link";
import { CapError } from "./errors";
import type { ArrivalGesture } from "./gesture";
import { Grants, type PermissionState, type Prompt, type PromptAnswer, grantsKey } from "./grants";
import { REGISTRY } from "./registry";
import { onHost } from "../transport";

/** The shell's comment UI as the `comments` capability drives it. */
export interface CommentsUi {
  /** Opens the composer for a pick; false when a composer holds typed text,
   * unless `opts.area` (a page's drawn area), which moves that composer to
   * the new anchor with its text. `label` is the page's words for the spot,
   * shown in the composer only. */
  openComposer(d: { anchor: Anchor; version: number; clip: Blob | null; clipError?: string; label?: string; capturing?: boolean; clipToken?: string }, opts?: { area?: boolean }): boolean;
  /** The clip for the composer opened with `clipToken` (dropped when that
   * composer is gone or was opened again for another pick). */
  attachClip?(clipToken: string, clip: Blob | null, clipError?: string): void;
  upsert(t: Thread): void;
  /** Drops a thread the page deleted. */
  remove(threadId: string): void;
  /** Custom anchoring turned on or off: pins then come from `place` only. */
  setCustom(live: boolean): void;
  /** Pin positions from the page, by thread ID, in frame viewport pixels. */
  place(rects: Record<string, Box>): void;
  select(threadId: string): void;
  /** Leaves comment mode unless a composer holds typed text. */
  exitMode(): void;
  /** `busy`: a post or a send to the agent is in flight. */
  state(): { mode: boolean; composing: boolean; threads: Thread[]; selected: string | null; busy?: boolean };
  /** The viewer's click over an open composer or thread card: closes an empty
   * composer or the card (a composer holding typed text stays); true when
   * something closed. */
  dismiss?(): boolean;
  /** Starts comment mode (the page's own compose did). */
  enterMode?(): void;
}

export type ViewerInfo = { publicId: string; name: string | null };

/** What handlers know about the view. `token` is non-null only in the owner shell. */
export interface CapEnv {
  aid: string;
  /** The version the frame shows. */
  version: number;
  /** The shell is pinned to `/a/<aid>/v/<n>`. */
  pinned: boolean;
  token: string | null;
  /** The viewer may edit the artifact (the daemon's `may_edit`): the owner
   * and editors. */
  mayEdit?: boolean;
  viewer(): Promise<ViewerInfo>;
  declared: Declared;
  prompt(p: Prompt): Promise<PromptAnswer>;
  post(m: ShellToBridge): void;
  /** Loads the latest version in the shell. */
  reload(): void;
  /** How many of this view's own `artifact.publish` calls are in flight (a
   * publish that ends in a reload keeps its count), so the SSE `version` event
   * one causes does not reload the view before the page hears the result.
   * `settled` runs when the count drops back to 0 without a reload, and when
   * a disposed host's release brings it to 0 (its pending reload is
   * cancelled with it). */
  ownPublish?: { active: number; settled?(): void };
  /** The files of the shown version, when known. */
  files?: Record<string, FileMeta>;
  /** Shows the viewer a notice in the shell (the top bar's), for a refusal
   * only they can act on. */
  notice?(text: string): void;
  /** The published file of the page in the frame, from its latest matching
   * hello (null while the frame shows no greeted page); `index.html` when absent. */
  page?(): string | null;
  /** The shell's comment UI, when this view has one. */
  comments?: CommentsUi;
  /** Enters (`on`) or leaves comment mode for the page, as the Comment
   * button does, and says whether comment mode is on afterwards; leaving
   * keeps it while the composer holds typed text. `null` where this view
   * cannot comment (nothing changes). */
  commentMode?(on: boolean): boolean | null;
  /** Who is working on the artifact now (the view's latest working list). */
  working?(): Working[];
  /** `GET /api/artifacts/<aid>/sample` with the token: set only for the owner
   * shell; called at most once per host, and only once the page names `sample`. */
  sampleStatus?(): Promise<SampleStatus | null>;
  /** The artifact's calls to Claude today, and the cap: the top bar's count. */
  onSampleCalls?(n: number, cap: number | null): void;
  /** Whether the view is a spectator now (no live seat, spec
   * 2026-10-11-clax-dev-hosted-design §16.1): the page's writes as the
   * viewer (db, comments, room) reject `unavailable` without a request. */
  spectating?(): boolean;
  /** Whether the artifact's Comments switch is off (spec
   * 2026-10-21-app-push-pull §5.6): the page's comment writes and composer
   * reject `unavailable` without a request, as a spectator's do. */
  commentsOff?(): boolean;
  /** Calls `fn` each time the frame's site pass is made again in the
   * background (view/site-refresh.ts): the shell's hand-off landed, and a
   * room socket refused on the pass before can connect once more (rule 10
   * of the access design of 2026-12-17); returns the unsubscriber. */
  onSitePass?(fn: () => void): () => void;
  /** The write journal of an app bundle's live migration (app/host.ts),
   * while one runs: `db` sends each document's value before the first write
   * to it, and writes only once the journal has it. */
  journal?(): DbJournal | null;
}

/** Keeps `before`, the data of the document at `path` (null when there is
 * none), before a write to it; rejects when it could not. */
export type DbJournal = (e: { path: string; before: Record<string, unknown> | null }) => Promise<void>;

export interface Handler {
  /** `gesture`: the viewer's gesture as judged when the call arrived, given
   * by a lazy handler (`lazy.ts`) whose chunk loaded after it; without it a
   * handler judges the gesture itself, now. */
  call(method: string, args: unknown[], gesture?: ArrivalGesture): Promise<unknown>;
  onEvent?(e: ArtifactEvent): void;
  /** The frame loaded a new document: drop per-document state. */
  reset?(): void;
  /** The frame's document left (a `bye`, a load without a hello, a hello the
   * shell does not welcome, or a navigation the shell started): close what
   * serves that document live (a socket, a stream). State the next hello
   * resets with `reset` may stay until then. */
  leave?(): void;
  /** The host is gone: drop all state and never post, fetch, or schedule again. */
  dispose?(): void;
  /** Comment mode, the composer, the selection, the threads, or the page changed. */
  uiChanged?(): void;
  /** Lets a custom-anchors page bring thread `threadId` into view; false when it anchors nothing. */
  reveal?(threadId: string): boolean;
}

export type HandlerFactory = (env: CapEnv, grants: Grants) => Handler;

function localStore(): Storage | null {
  try {
    return localStorage;
  } catch {
    return null;
  }
}

export class CapabilityHost {
  private readonly handlers = new Map<string, Handler>();
  private readonly ready: Promise<{ env: CapEnv; grants: Grants }>;
  private dead = false;
  /** What the daemon serves beyond the declaration; filled by `checkServed`. */
  private readonly served: Served = {};
  private servedChecked: Promise<void> | null = null;

  constructor(env: Promise<CapEnv>, private readonly factories: Record<string, HandlerFactory> = REGISTRY, storage: Storage | null = localStore()) {
    // Without a viewer (its lookup failed) grants are kept for this page load
    // only, so every request is still answered.
    this.ready = env.then(async given => {
      // After dispose nothing reaches the frame, whatever resolves late.
      const e: CapEnv = { ...given, post: m => { if (!this.dead) given.post(m); } };
      const viewer = await e.viewer().then(v => v.publicId, () => null);
      const grants = new Grants(grantsKey(e.aid, viewer ?? ""), viewer === null ? null : storage, e.declared, e.token !== null, e.prompt, this.served);
      return { env: e, grants };
    });
  }

  async handle(m: BridgeToShell): Promise<void> {
    if (this.dead || (m.type !== "clax:use" && m.type !== "clax:call")) return;
    const { env, grants } = await this.ready;
    if (this.dead) return;
    const named = m.type === "clax:use" ? m.name : m.ns;
    this.refreshServed(env);
    // Only a request about sample (or permissions, which lists it) waits for the daemon's answer.
    if (named === "sample" || named === "permissions") await this.checkServed(env);
    if (named === "home") this.served.home = await deviceLink.home?.();
    if (this.dead) return;
    const owner = env.token !== null;
    if (m.type === "clax:use") {
      const granted = typeof m.name === "string" && isAvailable(m.name, env.declared, owner, this.served);
      env.post({ type: "clax:use-result", id: m.id, granted, config: granted ? declaredConfig(m.name, env.declared) : null });
      return;
    }
    try {
      if (!isAvailable(m.ns, env.declared, owner, this.served)) throw new CapError("not_granted", `${m.ns} is not available to this view`);
      const value = await this.handler(m.ns, env, grants).call(m.method, Array.isArray(m.args) ? m.args : []);
      env.post({ type: "clax:call-result", id: m.id, ok: true, value });
    } catch (e) {
      const error = e instanceof CapError
        ? { ...e.extra, code: e.code, message: e.message }
        : { code: "upstream_error", message: e instanceof Error ? e.message : String(e) };
      env.post({ type: "clax:call-result", id: m.id, ok: false, error });
    }
  }

  /** The declaration in force changed while the frame is open (an approval
   * landed, or one was withdrawn): every later request is judged against
   * `next`, and the frame hears `clax:available` for each capability whose
   * answer to `clax:use` changed (granted or not, or the config it carries),
   * so the page sees the change without a reload. Calls already in flight
   * finish or fail on their own. */
  redeclare(next: Declared): Promise<void> {
    // One after another: each judges its change against the one before it.
    const run = () => this.takeDeclaration(next);
    return (this.declaring = this.declaring.then(run, run));
  }

  private declaring: Promise<void> = Promise.resolve();

  private async takeDeclaration(next: Declared): Promise<void> {
    const { env, grants } = await this.ready;
    if (this.dead) return;
    const owner = env.token !== null;
    const answer = (name: string) => (isAvailable(name, env.declared, owner, this.served) ? JSON.stringify(declaredConfig(name, env.declared)) : null);
    const names = [...new Set([...Object.keys(env.declared), ...Object.keys(next)].map(n => (n === "self" ? "artifact" : n)))];
    const before = names.map(answer);
    env.declared = next;
    grants.redeclare(next);
    this.refreshServed(env);
    if (Object.hasOwn(next, "sample")) await this.checkServed(env);
    if (this.dead) return;
    names.forEach((name, i) => {
      const now = answer(name);
      if (now !== before[i]) env.post({ type: "clax:available", name, available: now !== null });
    });
  }

  /** This viewer's state of capability `name` (`comments`), or null when the page cannot use it. */
  async grantState(name: string): Promise<PermissionState | null> {
    const { grants } = await this.ready;
    const st = grants.state(name);
    return st === "unavailable" ? null : st;
  }

  /** Takes back this viewer's grant of `name`, so the page's next use asks again. */
  async revoke(name: string): Promise<void> {
    const { grants } = await this.ready;
    grants.revoke(name);
  }

  /** What the view serves now beyond the declaration, as each request reads it. */
  private refreshServed(env: CapEnv): void {
    this.served.device = deviceLink.call !== null;
    this.served.site = onHost();
    this.served.edits = env.mayEdit === true;
  }

  /** Asks the daemon once whether it samples for this view, only for the
   * owner shell of an artifact that declares `sample`. */
  private checkServed(env: CapEnv): Promise<void> {
    if (env.token === null || !env.sampleStatus || !Object.hasOwn(env.declared, "sample")) return Promise.resolve();
    return this.servedChecked ??= env.sampleStatus().then(s => {
      this.served.sample = s?.available === true;
      if (s?.available) env.onSampleCalls?.(s.calls_today, s.daily_call_cap);
    }, () => {});
  }

  private handler(ns: string, env: CapEnv, grants: Grants): Handler {
    let h = this.handlers.get(ns);
    if (!h) {
      const make = this.factories[ns];
      if (!make) throw new CapError("capability_removed", `${ns} is not part of this runtime`);
      h = make(env, grants);
      this.handlers.set(ns, h);
    }
    return h;
  }

  onEvent(e: ArtifactEvent): void {
    if (this.dead) return;
    for (const h of this.handlers.values()) h.onEvent?.(e);
  }

  reset(): void {
    for (const h of this.handlers.values()) h.reset?.();
  }

  /** The frame's document left; see `Handler.leave`. */
  leave(): void {
    if (this.dead) return;
    for (const h of this.handlers.values()) h.leave?.();
  }

  /** Comment mode, the composer, the selection, the threads, or the page changed. */
  uiChanged(): void {
    if (this.dead) return;
    for (const h of this.handlers.values()) h.uiChanged?.();
  }

  /** Lets a custom-anchors page bring thread `threadId` into view; false when none is registered. */
  reveal(threadId: string): boolean {
    if (this.dead) return false;
    for (const h of this.handlers.values()) if (h.reveal?.(threadId)) return true;
    return false;
  }

  /** Ends this host (its artifact, version, or view was replaced, or the
   * shell unmounted): every handler is disposed (or reset), and nothing it
   * later answers, pushes, or fetches reaches any frame. */
  dispose(): void {
    if (this.dead) return;
    this.dead = true;
    for (const h of this.handlers.values()) {
      if (h.dispose) h.dispose();
      else h.reset?.();
    }
    this.handlers.clear();
  }
}
