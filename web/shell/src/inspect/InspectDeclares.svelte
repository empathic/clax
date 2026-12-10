<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Declares: the capabilities the version in force
  // declares, each in force or waiting for approval (as the Permissions
  // panel reads them, `GET …/permissions`). The route is for whoever
  // approves the clax's capabilities: to anyone else it answers a refusal,
  // and the part shows nothing. Read-only: approving and withdrawing stay
  // in the Permissions panel.
  import { permissions } from "./api";
  import { capabilityLines } from "./model";

  let { id }: { id: string } = $props();
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let perms = $state<Awaited<ReturnType<typeof permissions>>>(null);
  $effect(() => {
    let gone = false;
    void permissions(id).then(p => { if (gone) return; perms = p; loaded = true; }, e => { if (!gone) { error = `This part could not load: ${e instanceof Error ? e.message : String(e)}`; loaded = true; } });
    return () => { gone = true; };
  });
  const caps = $derived(perms ? capabilityLines(perms) : []);
</script>

{#if !loaded}
  <p class="inone">Loading…</p>
{:else if error}
  <p class="ierr" role="alert">{error}</p>
{:else if !caps.length}
  <p class="inone">Nothing to show here.</p>
{:else}
  <h3>Capabilities</h3>
  <ul class="ilist" aria-label="Capabilities">
    {#each caps as c (c.name)}<li><code>{c.name}</code><span>{c.state}</span></li>{/each}
  </ul>
{/if}

<style>
  .ilist { list-style: none; margin: 0; padding: 0; border-top: 1px solid var(--border); }
  .ilist li { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 4px 16px; padding: 8px 4px; border-bottom: 1px solid var(--border); font-size: 13.5px; }
  .ilist li > span:last-child { color: var(--muted); }
  .ilist code { font: 13px var(--mono); }
</style>
