<script lang="ts">
  // The pack approval dialog of a review (PackReview), while it shows a
  // pack: the stage island's (beside the bar) and the Permissions panel's.
  import PackApprovalDialog from "./PackApprovalDialog.svelte";
  import type { PackReview } from "./pack-review.svelte";

  let { review, title }: { review: PackReview; title: string } = $props();
</script>

{#if review.pack && review.view}
  {@const pack = review.pack}
  <PackApprovalDialog {pack} version={review.view.version} {title} busy={review.busy} notice={review.notice} environment={review.view.environment ?? null}
    onApprove={ops => { void review.approve(ops); }} onNotNow={() => review.notNow(pack)} onClose={() => review.close()} />
{/if}
