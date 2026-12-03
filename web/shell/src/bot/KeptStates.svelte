<svelte:options css="injected" />

<script lang="ts">
  // The clax's long-lived states in the run panel (the Pack API reference,
  // section 13), loaded with the panel: each state's name, size and last
  // change, and on demand its parts by name, version and size, never a
  // value. Nothing is shown for a clax that keeps none (until the viewer
  // deletes its last one here, which is then said). Shown only to whoever
  // `GET /api/artifacts/<id>/kept` answers:
  // its refusal (401, 403, 404) means the viewer may not use them, and no
  // control is shown; any other failure is said as it is. Delete… asks in
  // place first, saying that runs on the state are not stopped and will
  // find its parts gone (Cancel focused first; Escape cancels and gives the
  // focus back to Delete…); a refused delete is said as it is, never
  // retried. Every name is shown as text, its hiding and reordering
  // characters by their code points.
  import { onMount } from "svelte";
  import { shownText } from "../caps/shown-text";
  import { refusal } from "../people/refusal";
  import { bytesText, deleteKeptWords } from "./agent-run";
  import { type KeptState, Refused, deleteKept, keptStates } from "./api";

  let { aid }: { aid: string } = $props();
  let states = $state<KeptState[] | null>(null);
  let err = $state<string | null>(null);
  let confirming = $state<string | null>(null);
  let busy = $state(false);
  let said = $state("");
  let head: HTMLElement | undefined = $state();
  let list: HTMLElement | undefined = $state();
  // The Delete… button of state `name`, which takes the focus back.
  const opener = (name: string) => [...(list?.querySelectorAll<HTMLButtonElement>("button.del") ?? [])].find(b => b.dataset.name === name);
  const focus = (el: HTMLElement) => { el.focus(); };
  const when = (iso: string) => (Number.isNaN(Date.parse(iso)) ? iso : new Date(iso).toLocaleString("en-US", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }));

  onMount(() => {
    let gone = false;
    keptStates(aid).then(r => { if (!gone) states = Array.isArray(r?.states) ? r.states : []; }, x => {
      if (gone) return;
      if (x instanceof Refused && [401, 403, 404].includes(x.status)) return;
      err = refusal(x);
    });
    return () => { gone = true; };
  });

  function cancel(name: string) { confirming = null; opener(name)?.focus(); }
  async function remove(name: string) {
    if (busy) return;
    busy = true; err = null;
    try {
      await deleteKept(aid, name);
      states = (states ?? []).filter(s => s.name !== name);
      confirming = null;
      said = `Deleted the state “${shownText(name)}”.`;
      head?.focus();
    } catch (x) {
      err = refusal(x);
      confirming = null;
      opener(name)?.focus();
    } finally {
      busy = false;
    }
  }
  const key = (e: KeyboardEvent, name: string) => { if (e.key === "Escape") { e.stopPropagation(); cancel(name); } };
</script>

{#if states?.length || said || err}
  <section class="kept" aria-labelledby="kept-h">
    <h3 id="kept-h" tabindex="-1" bind:this={head}>Long-lived state</h3>
    <p class="bot-sr" aria-live="polite">{said}</p>
    {#if err}<p class="err" role="alert">{err}</p>{/if}
    {#if states && !states.length}<p class="muted">This clax keeps no long-lived state.</p>{/if}
    {#if states?.length}
      <ul class="states" bind:this={list}>
        {#each states as s, i (s.name)}
          <li data-kept={s.name}>
            <div class="row">
              <strong>“{shownText(s.name)}”</strong>
              <button type="button" class="ghost del" aria-expanded={confirming === s.name} aria-label={`Delete the state “${shownText(s.name)}”…`} disabled={busy || (confirming !== null && confirming !== s.name)} data-name={s.name} onclick={() => { confirming = s.name; }}>Delete…</button>
            </div>
            <details>
              <summary><span>{s.parts.length} {s.parts.length === 1 ? "part" : "parts"} · {bytesText(s.bytes)}</span><span class="meta">changed {when(s.updated_at)}</span></summary>
              <ul class="parts" aria-label={`Parts of “${shownText(s.name)}”`}>
                {#each s.parts as p (p.part)}<li><code>{shownText(p.part)}</code><span>v{p.version} · {bytesText(p.bytes)}</span></li>{/each}
              </ul>
            </details>
            {#if confirming === s.name}
              <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
              <div class="confirm" role="group" aria-labelledby={`kept-del-${i}`} onkeydown={e => key(e, s.name)}>
                <p id={`kept-del-${i}`}>{deleteKeptWords(s.name, s.parts.length)}</p>
                <div class="acts">
                  <button type="button" {@attach focus} onclick={() => cancel(s.name)}>Cancel</button>
                  <button type="button" class="danger" disabled={busy} onclick={() => { void remove(s.name); }}>{busy ? "Deleting…" : "Delete"}</button>
                </div>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<style>
  :global {
    .runp .kept { display: grid; gap: 6px; padding-top: 8px; border-top: 1px solid var(--border); }
    .runp .kept h3 { margin: 0; font-size: 13px; }
    .runp .kept h3:focus { outline: none; }
    .runp .kept .muted { margin: 0; color: var(--muted); font-size: 12.5px; }
    .runp .kept .states, .runp .kept .parts { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
    .runp .kept .row { display: flex; align-items: center; gap: 8px; }
    .runp .kept .row strong { flex: 1; min-width: 0; overflow-wrap: anywhere; font-size: 13px; }
    .runp .kept .del { color: var(--danger); }
    .runp .kept summary { padding: 6px 8px; font-size: 12.5px; }
    .runp .kept .parts { margin: 0 8px 8px; gap: 2px; font-size: 12.5px; }
    .runp .kept .parts li { display: flex; flex-wrap: wrap; gap: 0 8px; align-items: baseline; }
    .runp .kept .parts code { font: 12px var(--mono); overflow-wrap: anywhere; min-width: 0; }
    .runp .kept .parts span { margin-left: auto; color: var(--muted); font-variant-numeric: tabular-nums; }
    .runp .kept .confirm { display: grid; gap: 6px; padding: 8px 10px; border: 1px solid var(--danger); border-radius: var(--radius-sm); background: var(--danger-tint); }
    .runp .kept .confirm p { margin: 0; overflow-wrap: anywhere; }
    .runp .kept .acts { display: flex; gap: 8px; justify-content: flex-end; }
    .runp .kept .danger { color: var(--danger); }
  }
</style>
