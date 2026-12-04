// The top bar's more menu, roster and working summary, the Clone dialog's
// opener, and its Fork, Share and Publish buttons, are not needed for the first
// paint: the artifact entry loads their code (and their styles) once the
// page has painted. Until then the bar keeps a slot of the menu's size and
// shows no roster, and the menu has no Clone item.
import type { Component } from "svelte";
import type WhoT from "./Who.svelte";
import { getToken } from "../api";
import { onHost } from "../transport";
import type { ArtifactController } from "../view/artifact-controller";

/** What the more menu's Publish item says and opens. */
export type PublishOpener = { label: string; open(): void };
/** The more menu's Usage item: this week's ClaxBot credits, linking to the
 * page that details them. `text` is shown, `label` is its accessible name
 * and `title` its hover text. */
export type UsageItem = { href: string; text: string; label: string; title: string; warn: boolean; out: boolean };
/** A hosted Clax's Terms of Service and Privacy Policy, which the more menu links. */
export type LegalLinks = { terms_url: string; privacy_url: string };
type More = Component<{ rawHref: string | null; canCopy: boolean; onCopy(): void; onVersions?(): void; pageHref?: string | null; getHref?: string | null; onFork?(): void; onClone?: (() => void) | null; onShare?: (() => void) | null; onPublish?: PublishOpener | null; onPermissions?: (() => void) | null; onAnalytics?: (() => void) | null; onPeople?: (() => void) | null; onBot?: PublishOpener | null; usage?: UsageItem | null; legal?: LegalLinks | null; inspectHref?: string | null }>;
type CloneT = Component<{ id: string }>;
type ForkT = Component<{ shown: number; disabled: boolean; onFork(): void }>;
type ShareT = Component<{ id: string; title: string; onComments?(on: boolean): void }>;
type PermissionsT = Component<{ ctl: ArtifactController }>;
type PublishT = Component<{ id: string; title: string; latest: number }>;

let loaded: More | null = $state(null);
let whoLoaded: typeof WhoT | null = $state(null);
let cloneLoaded: CloneT | null = $state(null);
let forkLoaded: ForkT | null = $state(null);
let cloneOpener: (() => void) | null = $state(null);
let shareLoaded: ShareT | null = $state(null);
let shareOpener: (() => void) | null = $state(null);
let publishLoaded: PublishT | null = $state(null);
let publishOpener: PublishOpener | null = $state(null);
let permissionsLoaded: PermissionsT | null = $state(null);
let permissionsOpener: PermissionsOpener | null = $state(null);
let legalLinks: LegalLinks | null = $state(null);
let usageItem: UsageItem | null = $state(null);
let botOpener: PublishOpener | null = $state(null);
let inspectOk = $state(false);

/** The more menu's component once `loadMoreMenu` has loaded it, else null. */
export const moreMenu = { get current(): More | null { return loaded; } };
/** The roster and summary component once `loadMoreMenu` has loaded it, else null. */
export const who = { get current(): typeof WhoT | null { return whoLoaded; } };
/** The Fork button's component once `loadMoreMenu` has loaded it, else null. */
export const forkButton = { get current(): ForkT | null { return forkLoaded; } };
/** The Clone dialog's host (no button of its own) once `loadMoreMenu` has loaded it, else null. */
export const clone = { get current(): CloneT | null { return cloneLoaded; } };
/** What opens the Clone dialog while the viewer may clone (the more menu's
 * Clone with git item), else null. */
export const cloneOpen = { get current(): (() => void) | null { return cloneOpener; } };

/** Sets what opens the Clone dialog (the Clone host sets it once it knows
 * the viewer may clone; null clears it). */
export function setCloneOpener(f: (() => void) | null): void { cloneOpener = f; }

/** The Share button's component once `loadMoreMenu` has loaded it, else null. */
export const share = { get current(): ShareT | null { return shareLoaded; } };
/** What opens the Share dialog while the viewer may share (the more menu's
 * Share item at phone width), else null. */
export const shareOpen = { get current(): (() => void) | null { return shareOpener; } };
/** Sets what opens the Share dialog (the Share button sets it; null clears it). */
export function setShareOpener(f: (() => void) | null): void { shareOpener = f; }

/** The Publish button's component once `loadMoreMenu` has loaded it, else null. */
export const publish = { get current(): PublishT | null { return publishLoaded; } };
/** What the more menu's Publish item opens while there is something to
 * publish (at phone width), else null. */
export const publishOpen = { get current(): PublishOpener | null { return publishOpener; } };
/** Sets the Publish item (the Publish button sets it; null clears it). */
export function setPublishOpener(o: PublishOpener | null): void { publishOpener = o; }

/** The Permissions panel's component once `loadMoreMenu` has loaded it, else null. */
export const permissions = { get current(): PermissionsT | null { return permissionsLoaded; } };
/** Opens the Permissions panel; `"policy"` focuses its Content Security Policy setting (the blocked notice's Permissions…). */
export type PermissionsOpener = (at?: "policy") => void;
/** What opens the Permissions panel while it is mounted (the more menu's Permissions… item, the blocked notice's), else null. */
export const permissionsOpen = { get current(): PermissionsOpener | null { return permissionsOpener; } };
/** Sets what opens the Permissions panel (the panel sets it on mount; null clears it). */
export function setPermissionsOpener(f: PermissionsOpener | null): void { permissionsOpener = f; }

/** The more menu's Usage item while ClaxBot is on for this person, else null. */
export const usage = { get current(): UsageItem | null { return usageItem; } };
/** Sets the Usage item (the artifact view's ClaxBot part sets it from the
 * week's meter; null clears it). */
export function setUsage(u: UsageItem | null): void { usageItem = u; }

/** The more menu's ClaxBot item at phone width (the bar's ClaxBot button
 * is hidden there) while the artifact has runs, else null. */
export const botOpen = { get current(): PublishOpener | null { return botOpener; } };
/** Sets the ClaxBot item (the artifact view's ClaxBot part sets it; null clears it). */
export function setBotOpener(o: PublishOpener | null): void { botOpener = o; }

let analyticsOpener: (() => void) | null = $state(null);
/** What opens the Analytics panel while it is mounted (the top bar mounts
 * it, its own lazy chunk, for whoever administers a hosted clax), else null. */
export const analyticsOpen = { get current(): (() => void) | null { return analyticsOpener; } };
/** Sets what opens the Analytics panel (the panel sets it on mount; null clears it). */
export function setAnalyticsOpener(f: (() => void) | null): void { analyticsOpener = f; }

/** Whether this browser may open a clax's Inspect page (`/inspect/<id>`,
 * one of the gallery's pages), and so whether anything links to it (the
 * more menu's Inspect, the version menu's proposed versions): on a local
 * daemon every browser may; on a hosted one a signed-in member, never a
 * guest or a visitor with no session, whom the hosted gate sends to sign
 * in; never in the Clax app, whose addresses are its own. False until
 * `loadMoreMenu` has asked. */
export const inspectable = { get current(): boolean { return inspectOk && !onHost(); } };

/** The hosted Clax's documents once `loadMoreMenu` has asked for them, else null. */
export const legal = { get current(): LegalLinks | null { return legalLinks; } };

/** Loads the more menu's, the roster's, the Clone dialog host's and the Fork, Share and Publish buttons' code. A failed load leaves its part out. */
export function loadMoreMenu(): void {
  import("./MoreMenu.svelte").then(m => { loaded = m.default; }, () => {});
  import("./Who.svelte").then(m => { whoLoaded = m.default; }, () => {});
  import("./Clone.svelte").then(m => { cloneLoaded = m.default; }, () => {});
  import("./ForkButton.svelte").then(m => { forkLoaded = m.default; }, () => {});
  import("./Share.svelte").then(m => { shareLoaded = m.default; }, () => {});
  import("./PermissionsPanel.svelte").then(m => { permissionsLoaded = m.default; }, () => {});
  import("./Publish.svelte").then(m => { publishLoaded = m.default; }, () => {});
  // A hosted Clax's documents, and its prompt for a person who has not
  // agreed to them. The owner's shell on a local daemon holds a token that
  // is not a hosted owner's (`cxo_`), and asks nothing.
  // The same answer says whether this browser is a hosted member, who may open Inspect.
  void getToken().then(t => (!t || t.startsWith("cxo_") ? import("../hosted/legal").then(m => m.hostedMe()) : null)).then(me => { legalLinks = me?.legal ?? null; inspectOk = !me || (!!me.person && !me.person.guest); }, () => {});
}
