<svelte:options css="injected" />
<script lang="ts">
  // The packs' approval bar: the ClaxBot packs the current version carries
  // at a hash that waits for the viewer's approval, shown only to a viewer
  // the daemon says may approve (StageIsland). Review opens the pack
  // approval dialog on the first of them. After a 409 whose pack the
  // current version no longer carries, the bar says nothing was approved.
  import { packBarText } from "../caps/pack-approval";
  import type { PackReview } from "./pack-review.svelte";

  let { review }: { review: PackReview } = $props();
  const waiting = $derived(review.barPacks);
</script>

{#if review.gone}
  <div class="banner approval" role="alert" data-pack-gone>
    <span>{review.gone}</span>
    <button type="button" onclick={() => { review.gone = null; }}>Dismiss</button>
  </div>
{/if}
{#if waiting.length && review.view}
  <div class="banner approval" role="status" data-pack-bar>
    <span>{packBarText(review.view.version, waiting)}</span>
    <button type="button" onclick={() => review.review(waiting[0].name)}>Review</button>
  </div>
{/if}

<style>
  /* In the stage's foot (StageIsland, theme.css .stage-foot), as ApprovalBar. */
  .approval { font-size: 13px; }
  .approval span { min-width: 0; overflow-wrap: anywhere; }
  @media (max-width: 480px) { .approval { align-self: stretch; flex-wrap: wrap; } }
</style>
