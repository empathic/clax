<svelte:options css="injected" />

<script lang="ts">
  // The notice that Clax's lockdown blocked the page from other sites, or
  // from another clax it tried to show in a frame (`clax:blocked`; words and
  // which buttons in content-security-policy-model.ts), in the stage's foot
  // over the frame, so it moves nothing of the page. Its buttons only open
  // what the viewer could open anyway, or reload: the approval of a clax
  // that waits (`onReview`, null while the approval bar is on screen with
  // its own Review), the Permissions panel, which holds the Content Security
  // Policy setting (`onPermissions`, null where the panel cannot open), and
  // Reload. Dismiss hides it until another document greets.
  // The origins are the page's text, rendered as text; nothing here acts
  // on them.
  import type { Refused } from "../view/blocked";
  import { type BlockedView, blockedNotice } from "./content-security-policy-model";

  let { refused, view, onReview, onPermissions, onReload, onDismiss }: {
    refused: readonly Refused[]; view: BlockedView; onReview: (() => void) | null; onPermissions: (() => void) | null; onReload(): void; onDismiss(): void;
  } = $props();
  const words = $derived(blockedNotice(refused, view));
</script>

{#if words}
  <div class="banner blocked" role="status" data-blocked-notice>
    <div class="what">
      {#each words.lines as l (l.text)}
        <span class="line"><span>{l.text}</span>{#if l.sites}<span class="sites" data-testid="blocked-sites">{l.sites}</span>{/if}</span>
      {/each}
    </div>
    {#each words.actions as a (a)}
      {#if a === "review" && onReview}
        <button type="button" class="primary" onclick={onReview}>Review</button>
      {:else if a === "reload"}
        <button type="button" class="primary" onclick={onReload}>Reload</button>
      {:else if a === "permissions" && onPermissions}
        <button type="button" onclick={onPermissions}>Permissions…</button>
      {/if}
    {/each}
    <button type="button" class="ghost" aria-label="Dismiss" onclick={onDismiss}>Dismiss</button>
  </div>
{/if}

<style>
  /* In the stage's foot (StageIsland, theme.css .stage-foot). */
  .blocked { font-size: 13px; }
  .what { display: grid; gap: 8px; min-width: 0; }
  .line { display: grid; gap: 2px; min-width: 0; }
  .sites { color: var(--muted); font-size: 12.5px; overflow-wrap: anywhere; }
  @media (max-width: 480px) { .blocked { align-self: stretch; flex-wrap: wrap; } .what { flex-basis: 100%; } }
</style>
