<script lang="ts">
  // The top bar island: the artifact view's controls (in the owner's browser,
  // this artifact's count of calls to Claude today, first; the roster and the
  // working summary, loaded after the first paint, which opens the people
  // panel (its own lazy chunk, holding the viewer's name); Reload when what
  // the page uses changed under it; Comment, Threads, the version control
  // (`Latest ▾`, or a split button whose main part reads `Reload for latest`
  // once a newer version is out, or `v12 of 46` on an older version, and
  // goes to the latest, beside the ▾ that opens its changelog menu), Share
  // (an icon) on a hosted Clax where the viewer may share the artifact
  // (loaded after the first paint; at phone width the more menu lists it),
  // and the more menu with open raw and copy link, Clone with git where the
  // viewer may clone the artifact (the bar has no Clone button; the Clone
  // dialog's host loads after the first paint), Usage with the week's
  // ClaxBot credits while ClaxBot is on for the viewer, and the theme switch,
  // once the artifact is loaded and the frame mode decided. At phone width the
  // bar keeps the mark, the title, Comment, the feedback menu and the more
  // menu, whose Versions item opens the version menu as a sheet and whose
  // People and agents and ClaxBot items stand in for the roster and the
  // ClaxBot button. On a live page, whose versions
  // are snapshots, Comment is off (comments on it come from Chrome with the
  // Clax extension) and Open page, the page itself, comes with the roster (on a
  // phone, in the more menu). For a spectator (no live seat free), Comment is off,
  // and so it is while the artifact's Comments switch is off. On an app
  // (an artifact a version of which carries an app bundle), Get in Clax, its
  // own lazy chunk, links to the app's get page (on a phone, a more menu item),
  // drawn as a ghost for the owner's shell and whoever may share the app.
  // Fork (an icon, its own lazy chunk: the shown version, into an artifact of the viewer's) comes with the
  // more menu, for the owner's shell and a viewer who may fork (`may_fork`); on a phone it is a more
  // menu item. Neither shows on a live page or a deleted one; a spectator,
  // who reads, forks too. Publish (to a public Clax this Clax is signed in
  // to) comes with the more menu too, in the owner's shell of a local daemon
  // only; on a phone it is a more menu item. The more menu's Permissions…
  // (the Permissions panel) comes for a viewer who may approve what the page uses,
  // and its Analytics… (the Analytics panel, its own lazy chunk, which this
  // island mounts) where the artifact carries `analytics`: on a hosted Clax,
  // for whoever administers it, never on a draft.
  // For a person who may report problems with Clax, the feedback menu
  // (`feedback/`) comes before the more menu.
  import { fromStore } from "svelte/store";
  import { getToken } from "../api";
  import { COMMENTS_OFF } from "../failure";
  import { type ArtifactController, commentGate, commentsOff, signInForHere, viewReady } from "../view/artifact-controller";
  import { analyticsOpen, botOpen, clone, cloneOpen, forkButton, legal, moreMenu, permissions, permissionsOpen, publish, publishOpen, share, shareOpen, usage, who } from "./more-menu.svelte";
  import SampleCount from "./SampleCount.svelte";
  import { feedbackMenu } from "../feedback/slot.svelte";
  import ThemeSwitch from "./ThemeSwitch.svelte";
  import VersionMenu from "./VersionMenu.svelte";

  // An island's controller is fixed for its lifetime: the mount passes it once.
  let { ctl }: { ctl: ArtifactController } = $props();
  // svelte-ignore state_referenced_locally
  const view = fromStore(ctl.state);
  const s = $derived(view.current);
  const MoreMenu = $derived(moreMenu.current);
  const Who = $derived(who.current);
  const Clone = $derived(clone.current);
  const Fork = $derived(forkButton.current);
  const Share = $derived(share.current);
  const Publish = $derived(publish.current);
  const Permissions = $derived(permissions.current);
  let forking = $state(false);
  // The owner's shell (it holds the token) may always fork; anyone else as
  // the daemon says (`may_fork`).
  let ownerShell = $state(false);
  void getToken().then(t => { ownerShell = !!t; });
  /** Forks version `n` into an artifact of the viewer's and opens it. */
  function fork(n: number) {
    forking = true;
    void import("../view/fork").then(m => m.forkVersion(ctl.id, n, ctl.setNotice)).finally(() => { forking = false; });
  }
</script>

{#if viewReady(s)}
  {@const shown = ctl.shown(s)}
  {@const latest = ctl.latest(s)}
  {@const live = s.data.artifact.live}
  {@const off = commentsOff(s)}
  {@const gate = commentGate(s)}
  {@const noComment = s.deleted || !!live || !!s.spectator || off || s.showDraft !== null}
  <SampleCount {ctl} />
  {#if Who}<Who {ctl} {s} open={ctl.openCount(s)} />{/if}
  {#if s.declarationStale && !s.newer && !s.deleted}<button class="primary reload" onclick={() => ctl.reloadHere()}>Reload</button>{/if}
  {#if !noComment && gate === "sign_in_required"}
    <a class="comment signin-comment" data-shell-control="comment" href={signInForHere()}>Sign in to comment</a>
  {:else}
    <button class="comment" data-shell-control="comment" aria-pressed={s.commenting} disabled={noComment || gate === "forbidden"}
      title={live ? "Comment on the live page with the Clax extension" : s.spectator ? "Commenting is paused while you're viewing" : off ? COMMENTS_OFF : s.showDraft !== null ? "Comments go on published versions" : gate === "forbidden" ? "You have view-only access to this page" : gate === "guest_name_required" ? "Add your name to comment on this page" : undefined}
      onclick={() => ctl.toggleComment()}>Comment <span class="kc" aria-hidden="true">C</span></button>
  {/if}
  <button class="threads hide-sm" data-shell-control="threads" aria-pressed={s.panel} onclick={() => ctl.togglePanel()}>Threads <span class="cnt">{ctl.openCount(s)}</span></button>
  <VersionMenu {shown} {latest} newer={s.deleted ? null : s.newer} onLatest={s.deleted ? undefined : () => ctl.reloadLatest()} live={!!live} dot={s.decided?.dot ?? false} open={s.menu === "versions"} onToggle={() => ctl.openMenu("versions")}
    input={() => ({ versions: s.data.versions, latest, shown, now: new Date(), threads: s.threads, numbers: ctl.numbers(s), me: s.me?.public_id ?? null, live: !!live })}
    hrefFor={n => ctl.here(n === latest ? null : n, s)} onChoose={n => { ctl.closeMenu(); ctl.chooseVersion(n); }} />
  {@const forkable = !!MoreMenu && (ownerShell || !!s.data.artifact.may_fork) && !live && !s.deleted}
  {#if forkable && Fork}<Fork {shown} disabled={forking} onFork={() => fork(shown)} />{/if}
  {#if s.data.artifact.app && !s.deleted}
    {#await import("./GetInClax.svelte") then { default: GetInClax }}<GetInClax id={ctl.id} ghost={ownerShell || !!shareOpen.current} />{/await}
  {/if}
  {#if Share && !s.deleted}<Share id={ctl.id} title={s.data.artifact.title} onComments={on => ctl.noteComments(on)} />{/if}
  {#if Clone && !live && !s.deleted}<Clone id={ctl.id} />{/if}
  {#if Publish && ownerShell && !live && !s.deleted}<Publish id={ctl.id} title={s.data.artifact.title} {latest} />{/if}
  {@const mayApprove = s.data.artifact.may_approve === true && !s.deleted}
  {#if Permissions && mayApprove}<Permissions {ctl} />{/if}
  {#if s.data.artifact.analytics && !s.deleted}{#await import("./AnalyticsPanel.svelte") then { default: AnalyticsPanel }}<AnalyticsPanel {ctl} />{/await}{/if}
  {#if feedbackMenu.current}<feedbackMenu.current />{/if}
  {#if MoreMenu}
    <MoreMenu rawHref={s.deleted ? null : ctl.rawHref(s)} canCopy={!!navigator.clipboard && !s.deleted} onCopy={() => ctl.copyLink()} getHref={s.data.artifact.app && !s.deleted ? `/a/${encodeURIComponent(ctl.id)}/get` : null} onVersions={() => ctl.openMenu("versions")} pageHref={live?.page_url} onFork={forkable && !forking ? () => fork(shown) : undefined} onClone={live || s.deleted ? null : cloneOpen.current} onShare={s.deleted ? null : shareOpen.current} onPublish={live || s.deleted ? null : publishOpen.current} onPermissions={mayApprove ? permissionsOpen.current : null} onAnalytics={analyticsOpen.current} onPeople={Who ? () => ctl.openMenu("people") : null} onBot={botOpen.current} usage={usage.current} legal={legal.current} />
  {:else}
    <span class="more-slot"></span>
  {/if}
  <span class="hide-sm"><ThemeSwitch /></span>
{/if}

<style>
  :global(.topbar a.signin-comment) { display: inline-flex; align-items: center; padding: 6px 10px; min-height: 32px; border-radius: var(--radius-sm); font: 500 14px/1.15 var(--font); white-space: nowrap; }
  :global(.topbar a.signin-comment:hover) { background: var(--hover); }
</style>
