<script lang="ts">
  // The stage island: the overlays over the frame (the empty states, the
  // gesture shield and hint, agents' drafts, the pins, the composer, the
  // spectator banner, the approval bar, the failure notice and the consent dialog). In the
  // Clax app the host may draw the drafts' banner, the notice and the
  // dialog itself (`s.native`), and then they are not drawn here. Nothing else goes over the page: a newer version
  // and an older one shown are said in the top bar (decided: Q12). Shown
  // once the artifact is loaded and the frame mode decided. A spectator (no
  // live seat free, spec 2026-10-11-clax-dev-hosted-design §16.1) sees a
  // banner saying so, with Join live once a seat is free. The drafts' banner
  // and the spectator's are lazy chunks (view/drafts.ts, view/spectator.ts),
  // loaded the first time there is a draft or the view is a spectator; so
  // is the notice that offers the page in a tab when the frame could not
  // open it (view/open-in-tab.svelte). The notice that Clax's lockdown
  // blocked the page from other sites, or from another clax it tried to
  // show in a frame (BlockedNotice), sits in the foot too, loaded the
  // first time a page reports one, for a clax still at `self`
  // (and, to whoever may approve, once it is `unrestricted`, to reload).
  // The pins show while the Pins switch is on (`s.pins`); their
  // colours and the card a pin opens (ui/pin-chunk.ts) load after the first
  // paint, once the artifact has a thread. In comment mode a pin opens no
  // card (a press there opens the drawer on its thread, as before).
  import type { Component } from "svelte";
  import { fromStore } from "svelte/store";
  import { INDEX_FILE } from "../../../bridge/src/protocol";
  import { getToken } from "../api";
  import { type FramedClaxen, framedReader } from "../caps/approval";
  import type { Declared } from "../caps/availability";
  import { partFailed } from "../conn-notice";
  import { registerShield } from "../caps/gesture";
  import { shellPath } from "../route";
  import { type ArtifactController, type Loaded, type ViewState, listOf, policyOf, viewReady } from "../view/artifact-controller";
  import { afterPaint } from "../view/after-paint";
  import type { Thread } from "../threads";
  import { permissionsOpen } from "./more-menu.svelte";
  import ApprovalBar from "./ApprovalBar.svelte";
  import ApprovalDialog from "./ApprovalDialog.svelte";
  import Composer from "./Composer.svelte";
  import { mentionables } from "../view/mention-model";
  import Pins from "./Pins.svelte";
  import PromptDialog from "./PromptDialog.svelte";

  // An island's controller is fixed for its lifetime: the mount passes it once.
  let { ctl }: { ctl: ArtifactController } = $props();
  // svelte-ignore state_referenced_locally
  const view = fromStore(ctl.state);
  const s = $derived(view.current);
  const shown = $derived(ctl.shown(s));
  const missing = $derived(ctl.missing(s));
  // What waits for this viewer's approval, once the daemon says they may approve it.
  const pending = $derived(ctl.pending(s));
  let reviewing = $state(false);
  $effect(() => { if (!pending) reviewing = false; });
  // The claxen the version waits to frame, for whoever may approve them: each
  // read once when the bar lists them and once at each opening of the dialog
  // (`opened`), as their makers may have changed them since; the last answer
  // stands until the next comes. Without one (or for a clax this viewer may
  // not read) a clax is named by its ID and nothing more is said of it.
  let framed = $state.raw<FramedClaxen | undefined>();
  let opened = $state(0);
  function review() { opened++; reviewing = true; }
  const framesKey = $derived((pending?.frames ?? []).join(","));
  $effect(() => {
    void opened;
    const ids = framesKey ? framesKey.split(",") : [];
    if (!ids.length) return;
    let gone = false;
    void framedReader(ctl.id)(ids).then(f => { if (!gone) framed = f; });
    return () => { gone = true; };
  });
  // Whether this viewer is the owner (holds the token): the owner's approval also lets the page reach its hosts and Claude.
  let owner = $state(false);
  $effect(() => { if (pending) getToken().then(t => { owner = t !== null; }); });
  // Agents' drafts (hosted spec §16.4): the list names one only once their
  // code (view/drafts.ts, with the banner) has loaded.
  const drafts = $derived(s.drafts.length ? ctl.drafts : null);
  // The group's threads, until this viewer looks at one after its version came out.
  const addressed = $derived.by(() => {
    const d = s.decided;
    if (!d?.ids.length) return undefined;
    const at = s.data?.versions.find(v => v.n === d.n)?.created_at ?? "";
    return new Map(d.ids.filter(id => !(s.looked[id] > at)).map(id => [id, d.n]));
  });
  // The keys sheet's code loads the first time it is asked for; if it cannot
  // load, the sheet closes with a notice rather than leaving the keys off.
  let KeysSheet: Component<{ onClose(): void }> | null = $state(null);
  let loading = false;
  $effect(() => {
    if (s.sheet !== "keys" || KeysSheet || loading) return;
    loading = true;
    import("./KeysSheet.svelte").then(m => { KeysSheet = m.default; }, () => ctl.sheetFailed()).finally(() => { loading = false; });
  });
  // The page in a tab, the first time the frame could not open it.
  let OpenInTab: Component<{ href: string | null }> | null = $state(null);
  $effect(() => { if ((s.openInTab || s.elsewhere) && !OpenInTab) import("../view/open-in-tab.svelte").then(m => { OpenInTab = m.default; }, partFailed); });
  // A spectator's banner loads with spectator mode, the first time the view is one.
  let SpectatorBanner: Component<{ code: string; joinable: boolean; onJoin(): void }> | null = $state(null);
  $effect(() => { if (s.spectator && !SpectatorBanner) import("../view/spectator").then(m => { SpectatorBanner = m.SpectatorBanner; }, partFailed); });
  // The blocked notice loads the first time the page reports something blocked.
  let Blocked: typeof import("./BlockedNotice.svelte").default | null = $state(null);
  const blockedShown = $derived(!!s.blocked?.length && !s.blockedDismissed && !s.deleted);
  $effect(() => { if (blockedShown && !Blocked) import("./BlockedNotice.svelte").then(m => { Blocked = m.default; }, partFailed); });
  // The pins' colours and cards, once their chunk is in.
  let pinChunk: typeof import("./pin-chunk") | null = $state(null);
  let pinAsked = false;
  let unpaint: (() => void) | undefined;
  $effect(() => {
    if (pinAsked || !viewReady(s) || !s.threads.length) return;
    pinAsked = true;
    unpaint = afterPaint(() => { import("./pin-chunk").then(m => { pinChunk = m; }, () => { pinAsked = false; }); });
  });
  $effect(() => () => unpaint?.());
  const pinStates = $derived.by(() => (pinChunk && viewReady(s) ? pinChunk.pinStates(s) : null));
  const tones = $derived.by(() => { const m = pinChunk, st = pinStates; return m && st ? new Map([...st].map(([id, x]) => [id, m.pinTone(x)])) : null; });
  // The shield is registered while it is shown, and unregistered as it goes.
  const shield = (el: HTMLElement) => {
    registerShield(el);
    return () => registerShield(null);
  };
</script>

{#if viewReady(s)}
  {#if s.deleted}
    <p class="empty">This artifact was deleted.</p>
  {:else if missing}
    <p class="empty">v{shown} has no page {missing}. <a href={shellPath(ctl.id, s.pinnedVersion, INDEX_FILE)}>Open the index</a></p>
  {:else if (s.openInTab || s.elsewhere) && OpenInTab}
    <OpenInTab href={s.openInTab} />
  {/if}
  {#if !s.deleted && !missing && !s.openInTab && !s.elsewhere}
    <div class="frame-shield" aria-hidden="true" {@attach shield}><div></div><div></div><div></div><div></div></div>
  {/if}
  <!-- The stage's foot: what sits at the bottom of the stage stacks here,
       newest-kind last, so no two of them cover each other (theme.css .stage-foot). -->
  <div class="stage-foot">
    {#if s.hint}<p class="gesture-hint" role="status">{s.hint}</p>{/if}
    {#if drafts && !s.deleted && !s.native?.includes("draft")}
      <drafts.Banner {s} {shown} onShow={a => ctl.showDraftOf(a)} onBack={() => ctl.backFromDraft()} />
    {/if}
    {#if pending && !s.deleted}
      <ApprovalBar {pending} titles={framed?.titles} onReview={review} />
    {/if}
    {#if s.spectator && SpectatorBanner}
      <SpectatorBanner code={s.spectator.code} joinable={s.spectator.joinable} onJoin={() => ctl.joinLive()} />
    {/if}
    {#if blockedShown && Blocked}
      {@const open = permissionsOpen.current}
      {@const a = s.data.artifact}
      {@const admin = a.may_approve === true}
      <Blocked refused={s.blocked} view={{ admin, unrestricted: policyOf(s) === "unrestricted", id: ctl.id, site: s.origin ?? "", shell: location.origin,
        active: listOf((a.capabilities_in_force ?? {}) as Declared, "frame", "sites"), waiting: (admin && a.pending_capabilities?.frames) || [] }}
        onReview={pending ? null : () => { ctl.showApproval(); review(); }}
        onPermissions={open ? () => open("policy") : null} onReload={() => ctl.reloadHere()} onDismiss={() => ctl.dismissBlocked()} />
    {/if}
  </div>
  {#if !s.deleted && !missing && s.pins}
    <Pins threads={s.threads} resolved={s.resolved} file={s.file} onit={new Set(s.working.flatMap(w => w.thread_ids))} {addressed} {tones} card={pinChunk && !s.commenting ? pinCard : undefined}
      onSelect={t => (pinChunk && !s.commenting ? ctl.pressPin(t) : ctl.openPin(t))} onHover={t => ctl.hover(t)} onRelease={() => ctl.unselect()} />
  {/if}
  {#if s.draft}
    {@const draft = s.draft}
    {#key draft.pickId}
      <Composer {draft} movable onText={v => ctl.composerInput(v)} onFocused={() => ctl.composerFocused(draft.pickId)}
        onCancel={() => ctl.cancelDraft()} onSubmit={body => ctl.submitDraft(body, draft)} onDropped={() => ctl.app?.dropped()} send={!!ctl.app}
        who={mentionables(s.agents ?? [], s.data?.artifact.participants?.people, { me: s.me?.public_id, owner: !!s.me?.owner, reach: s.reach, working: new Set(s.working.map(w => w.agent)) })} onWant={() => ctl.wantReach()} />
    {/key}
  {/if}
  {#if s.notice && !s.native?.includes("notice")}
    <div class="banner notice" role="alert"><span>{s.notice}</span><button onclick={() => ctl.dismissNotice()}>Dismiss</button></div>
  {/if}
  {#if reviewing && pending}
    <ApprovalDialog {pending} id={ctl.id} title={s.data?.artifact.title ?? ""} {framed} busy={s.approving} {owner} onNotNow={() => ctl.notNow()} onApprove={shown => { void ctl.approve(shown); }} onClose={() => { reviewing = false; }} />
  {/if}
  {#if s.ask && !s.native?.includes("ask")}<PromptDialog ask={s.ask} />{/if}
  {#if s.sheet === "keys" && KeysSheet}<KeysSheet onClose={() => ctl.closeSheet()} />{/if}
{/if}

{#snippet pinCard(t: Thread, n: number, close: (back?: boolean) => void)}
  {#if pinChunk && viewReady(s)}
    <pinChunk.PinCard {ctl} s={s as ViewState & { data: Loaded }} {t} {n} threadState={pinStates?.get(t.id) ?? { kind: "unsent" }} onClose={close} />
  {/if}
{/snippet}

<style>
  /* The stage's static frame: the artifact page's alone, here rather than in
     theme.css, which the gallery carries too. */
  :global {
    /* The frame shows once it holds the artifact's page (`.shown`, set by the
       view): the site's handshake documents before it never show, so the stage
       keeps the theme's background, and says it is loading, until the page is
       in. The message shows after a moment, so a quick load shows none. */
    .stage > .frame:not(.shown) { visibility: hidden; }
    .stage-wait { position: absolute; inset: 0; margin: 0; display: grid; place-items: center; color: var(--muted); font-size: 14px; animation: stage-wait 0s .6s both; }
    .stage:has(> .frame.shown) > .stage-wait, .stage:has(.empty) > .stage-wait { display: none; }
  }
  @keyframes -global-stage-wait { from { visibility: hidden; } }
</style>
