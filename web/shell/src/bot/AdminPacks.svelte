<svelte:options css="injected" />

<script lang="ts">
  // Settings, Pack catalog: the packs ClaxBot sells. Editing writes a draft
  // (one open at a time); publishing makes it current. A published version
  // is never changed, so history only grows. Draft and published start
  // empty until packs are added; the server falls back to `[bot.payments]`
  // packs while none has ever been published.
  import { onMount } from "svelte";
  import { refusal } from "../people/refusal";
  import {
    type Catalog, type CatalogPack, ConfirmLargeChange, adminPacks, discardPacksDraft, publishPacks, savePacksDraft,
  } from "./api";
  import { credits, packName, price } from "./model";
  import { holdReveal } from "../settings/first-data";

  let published = $state<Catalog | null>(null);
  let draft = $state<Catalog | null>(null);
  let history = $state<{ version: number; published_by: string | null; published_at: string | null; note: string }[]>([]);
  let packs = $state<CatalogPack[]>([]);
  let note = $state("");
  let draftVersion = $state<number | null>(null);
  let err = $state<string | null>(null);
  let saved = $state("");
  let busy = $state(false);
  let changes = $state<{ pack_id: string; reason: string }[] | null>(null);
  let seq = 0;
  const nextId = () => `pack-${Date.now().toString(36)}-${seq++}`;

  function take(x: { published: Catalog | null; draft: Catalog | null; history: typeof history }) {
    published = x.published; draft = x.draft; history = x.history;
    const base = x.draft ?? x.published;
    packs = base ? base.packs.map(p => ({ ...p })) : [];
    note = x.draft?.note ?? "";
    draftVersion = x.draft?.version ?? null;
  }
  async function load() {
    err = null;
    try { take(await adminPacks()); } catch (e) { err = refusal(e); }
  }
  function addPack() {
    packs = [...packs, { id: nextId(), credits_milli: 0, amount_minor: 0, currency: "usd", label: "", enabled: true }];
  }
  function removePack(i: number) { packs = packs.filter((_, j) => j !== i); }
  function moveUp(i: number) { if (i === 0) return; const c = [...packs]; [c[i - 1], c[i]] = [c[i], c[i - 1]]; packs = c; }
  function moveDown(i: number) { if (i === packs.length - 1) return; const c = [...packs]; [c[i], c[i + 1]] = [c[i + 1], c[i]]; packs = c; }
  async function saveDraft() {
    if (busy) return;
    busy = true; err = null; saved = ""; changes = null;
    try { take({ published, draft: await savePacksDraft(packs, note), history }); saved = "Draft saved."; } catch (e) { err = refusal(e); } finally { busy = false; }
  }
  async function discard() {
    if (busy || !draft) return;
    busy = true; err = null; saved = ""; changes = null;
    try { await discardPacksDraft(); await load(); saved = "Draft discarded."; } catch (e) { err = refusal(e); } finally { busy = false; }
  }
  async function publish(confirm_large: boolean) {
    if (busy || draftVersion == null) return;
    busy = true; err = null; saved = ""; if (!confirm_large) changes = null;
    try {
      await publishPacks(draftVersion, confirm_large);
      await load();
      saved = "Published.";
    } catch (e) {
      if (e instanceof ConfirmLargeChange) changes = e.changes; else err = refusal(e);
    } finally { busy = false; }
  }
  const release = holdReveal();
  onMount(() => { void load().finally(release); });
</script>

{#if err}<p class="err" role="alert">{err}</p>{/if}
{#if changes}
  <div class="err" role="alert">
    <p>This changes prices or drops a pack with open orders by a lot:</p>
    <ul>{#each changes as c (c.pack_id)}<li>{c.pack_id}: {c.reason}</li>{/each}</ul>
    <button type="button" aria-disabled={busy} onclick={() => publish(true)}>Publish anyway</button>
  </div>
{/if}
{#if draft || published || history.length || packs.length}
  <section class="bcard" aria-labelledby="ap-d">
    <h3 id="ap-d">Draft</h3>
    {#if !draft}<p class="note">No open draft. Editing below starts one.</p>{/if}
    <div class="fields">
      {#each packs as p, i (p.id)}
        <div class="field ap-pack">
          <label for="ap-label-{i}">Label</label>
          <input id="ap-label-{i}" type="text" bind:value={p.label} />
          <label for="ap-credits-{i}">Credits</label>
          <input id="ap-credits-{i}" type="number" min="0" step="1" inputmode="numeric" bind:value={p.credits_milli} />
          <label for="ap-price-{i}">Price ({p.currency}, minor units)</label>
          <input id="ap-price-{i}" type="number" min="0" step="1" inputmode="numeric" bind:value={p.amount_minor} />
          <label><input type="checkbox" bind:checked={p.enabled} /> On sale</label>
          <span class="acts">
            <button type="button" aria-label="Move {p.label || p.id} up" aria-disabled={i === 0} onclick={() => moveUp(i)}>Move up</button>
            <button type="button" aria-label="Move {p.label || p.id} down" aria-disabled={i === packs.length - 1} onclick={() => moveDown(i)}>Move down</button>
            <button type="button" aria-label="Remove {p.label || p.id}" onclick={() => removePack(i)}>Remove</button>
          </span>
        </div>
      {:else}<p class="note">No packs yet.</p>{/each}
    </div>
    <div class="acts">
      <button type="button" onclick={addPack}>Add pack</button>
    </div>
    <div class="field">
      <label for="ap-note">Note</label>
      <input id="ap-note" type="text" bind:value={note} />
    </div>
    <div class="acts">
      <button type="button" class="primary" aria-disabled={busy} onclick={saveDraft}>Save draft</button>
      <button type="button" aria-disabled={busy || draftVersion == null} onclick={() => publish(false)}>Publish</button>
      <button type="button" aria-disabled={busy || !draft} onclick={discard}>Discard draft</button>
      <span role="status">{#if saved}<span class="ok">{saved}</span>{/if}</span>
    </div>
  </section>
  <section class="bcard" aria-labelledby="ap-p">
    <h3 id="ap-p">Preview: what the buy page would show</h3>
    {#if packs.filter(p => p.enabled).length}
      <fieldset class="ap-preview">
        <legend>Choose a pack</legend>
        {#each packs.filter(p => p.enabled) as k (k.id)}<p>{packName(k)}</p>{/each}
      </fieldset>
    {:else}<p class="note">No pack on sale in the draft.</p>{/if}
  </section>
  <section class="bcard" aria-labelledby="ap-pub">
    <h3 id="ap-pub">Published</h3>
    {#if published}
      <p class="note">Version {published.version}, published by {published.published_by} at {published.published_at}.</p>
      <ul>{#each published.packs as p (p.id)}<li>{packName(p)}{p.enabled ? "" : " (off)"}</li>{/each}</ul>
    {:else}<p class="note">Nothing published yet. ClaxBot sells the <code>[bot.payments]</code> packs.</p>{/if}
  </section>
  <section class="bcard" aria-labelledby="ap-h">
    <h3 id="ap-h">History</h3>
    <div class="scroll"><table>
      <caption>Past publishes</caption>
      <thead><tr><th scope="col">Version</th><th scope="col">Published by</th><th scope="col">When</th><th scope="col">Note</th></tr></thead>
      <tbody>{#each history as m (m.version)}
        <tr><td class="num">{m.version}</td><td>{m.published_by}</td><td>{m.published_at}</td><td>{m.note}</td></tr>
      {:else}<tr><td colspan="4" class="note">No publishes yet.</td></tr>{/each}</tbody>
    </table></div>
  </section>
{:else if !err}
  <p class="note" role="status">Loading the pack catalog…</p>
{/if}

<style>
  :global {
    .ap-pack { display: grid; gap: 4px; padding: 8px 0; border-bottom: 1px solid var(--border); }
    .ap-preview { display: grid; gap: 4px; margin: 0; padding: 0; border: 0; }
    .ap-preview > legend { padding: 0; margin-bottom: 4px; color: var(--fg); font-weight: 600; }
  }
</style>
