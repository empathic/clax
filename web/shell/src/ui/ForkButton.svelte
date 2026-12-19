<svelte:options css="injected" />

<script lang="ts">
  // The top bar's Fork button, an icon named Fork whose hover text says
  // which version it forks (`shown`). A press opens the Fork dialog (its
  // own lazy chunk), which asks before forking that version of artifact
  // `id` (`title`); at phone width the button is hidden and the more menu's
  // Fork… opens the same dialog (`setForkOpener`). Loaded after the first
  // paint (`more-menu.svelte.ts`); the bar shows it where the viewer may fork.
  import type { Component } from "svelte";
  import { partFailed } from "../conn-notice";
  import { setForkOpener } from "./more-menu.svelte";

  let { id, shown, title }: { id: string; shown: number; title: string } = $props();
  let Dialog: Component<{ id: string; n: number; title: string; onClose(): void }> | null = $state(null);
  // The version the open dialog asks to fork, else null.
  let ask: number | null = $state(null);
  function show() {
    if (ask !== null) return;
    const n = shown;
    import("./ForkDialog.svelte").then(m => { Dialog = m.default; ask = n; }, partFailed);
  }
  $effect(() => {
    setForkOpener(show);
    return () => setForkOpener(null);
  });
</script>

<button type="button" class="icon fork hide-sm" data-shell-control="fork" aria-label="Fork" aria-haspopup="dialog" title={`Fork v${shown} into an artifact of your own`} onclick={show}>
  <svg viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><circle cx="4" cy="3.5" r="1.5"/><circle cx="12" cy="3.5" r="1.5"/><circle cx="8" cy="12.5" r="1.5"/><path d="M4 5v1.5a2 2 0 0 0 2 2h4a2 2 0 0 0 2-2V5M8 8.5V11"/></svg>
</button>
{#if Dialog && ask !== null}<Dialog {id} n={ask} {title} onClose={() => { ask = null; }} />{/if}
