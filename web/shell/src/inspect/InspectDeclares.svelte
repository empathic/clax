<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Declares: the capabilities the version in force
  // declares, each in force or waiting for approval (as the Permissions
  // panel reads them, `GET …/permissions`), and
  // each pack it carries: its name, its hash, its approval state (waiting,
  // in force, serving or withdrawn, in words), the earlier hashes that
  // still serve, and its tests on this build (`GET …/pack-approvals`).
  // Both routes are for whoever approves the clax's capabilities: to anyone
  // else they answer a refusal, and the part shows nothing. Read-only:
  // approving and withdrawing stay in the Permissions panel.
  import { shownText } from "../caps/shown-text";
  import { packs, permissions } from "./api";
  import { capabilityLines, packLines } from "./model";

  let { id }: { id: string } = $props();
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let perms = $state<Awaited<ReturnType<typeof permissions>>>(null);
  let pv = $state<Awaited<ReturnType<typeof packs>>>(null);
  $effect(() => {
    let gone = false;
    void Promise.all([permissions(id), packs(id)]).then(([p, k]) => { if (gone) return; perms = p; pv = k; loaded = true; }, e => { if (!gone) { error = `This part could not load: ${e instanceof Error ? e.message : String(e)}`; loaded = true; } });
    return () => { gone = true; };
  });
  const caps = $derived(perms ? capabilityLines(perms) : []);
  const lines = $derived(packLines(pv));
</script>

{#if !loaded}
  <p class="inone">Loading…</p>
{:else if error}
  <p class="ierr" role="alert">{error}</p>
{:else if !caps.length && !lines.length}
  <p class="inone">Nothing to show here.</p>
{:else}
  {#if caps.length}
    <h3>Capabilities</h3>
    <ul class="ilist" aria-label="Capabilities">
      {#each caps as c (c.name)}<li><code>{c.name}</code><span>{c.state}</span></li>{/each}
    </ul>
  {/if}
  {#if lines.length}
    <h3>Packs</h3>
    <ul class="ipacks" aria-label="Packs">
      {#each lines as l (l.name)}
        <li data-pack={l.name}>
          <p class="ipn"><strong>{shownText(l.name)}</strong> <code title={l.full}>{l.hash}</code> <span class="ist" data-state>{l.state}</span></p>
          <p>{l.words}</p>
          {#if l.tests}<p class="imuted">{l.tests}</p>{/if}
          {#each l.serving as s (s)}<p class="imuted">{s}</p>{/each}
        </li>
      {/each}
    </ul>
  {/if}
{/if}

<style>
  .ilist { list-style: none; margin: 0; padding: 0; border-top: 1px solid var(--border); }
  .ilist li { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 4px 16px; padding: 8px 4px; border-bottom: 1px solid var(--border); font-size: 13.5px; }
  .ilist li > span:last-child { color: var(--muted); }
  .ilist code { font: 13px var(--mono); }
  .ipacks { list-style: none; margin: 0; padding: 0; display: grid; gap: 10px; }
  .ipacks li { border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); padding: 10px 12px; font-size: 13.5px; }
  .ipacks p { margin: 4px 0 0; overflow-wrap: anywhere; }
  .ipn { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 10px; margin: 0 !important; }
  .ipn code { font: 12.5px var(--mono); color: var(--muted); }
  .ist { margin-left: auto; font-weight: 600; font-size: 12.5px; }
  .imuted { color: var(--muted); font-size: 12.5px; }
</style>
