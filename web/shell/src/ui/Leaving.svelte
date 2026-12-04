<svelte:options css="injected" />

<script lang="ts">
  // A navigation the person did not press for, announced before it
  // happens: `what` says where the tab is going, three seconds count
  // down, and then the tab loads `to`. **Go now** loads it at once; with
  // `stay`, **Stay here** stops it.
  import { onMount } from "svelte";
  import { nav } from "../nav";

  let { to, what, stay }: { to: string; what: string; stay?: () => void } = $props();

  let left = $state(3);

  onMount(() => {
    const t = setInterval(() => {
      left -= 1;
      if (left <= 0) { clearInterval(t); nav.assign(to); }
    }, 1000);
    return () => clearInterval(t);
  });
</script>

<div class="leaving">
  <p role="status">{what}<span aria-hidden="true">{left > 0 ? ` in ${left}…` : "…"}</span></p>
  <span class="lacts"><a class="go" href={to}>Go now</a>{#if stay}<button type="button" class="ghost" onclick={stay}>Stay here</button>{/if}</span>
</div>

<style>
  :global {
    .leaving { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px; }
    .leaving p { margin: 0; font-weight: 600; font-variant-numeric: tabular-nums; }
    .leaving .lacts { display: inline-flex; align-items: center; gap: 10px; }
    .leaving .lacts button { font-size: 13px; color: var(--muted); }
  }
</style>
