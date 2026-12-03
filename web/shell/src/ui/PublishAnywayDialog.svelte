<svelte:options css="injected" />
<script lang="ts">
  // "Publish anyway" (the Pack API reference, 9.2): a publish this shell
  // made was refused `tests_inconclusive`, and the viewer may approve the
  // clax. It says plainly what accepting means (the tests could not be
  // decided on this machine; the version is published; ClaxBot runs leave
  // a pack published this way out until its tests pass) and asks to
  // confirm. Pack names are their author's text, shown as text. A modal as
  // ApprovalDialog is: Cancel focused first, Escape or a click outside
  // closes, Tab kept inside.
  import { shortHash } from "../caps/shown-text";
  import { type Undecided, anywayWords } from "./publish-anyway-offer.svelte";
  import { inertOutside, trapTab } from "./modal";

  let { packs, busy, notice = null, onConfirm, onCancel }: {
    packs: Undecided[]; busy: boolean; notice?: string | null; onConfirm(): void; onCancel(): void;
  } = $props();
  const back = document.activeElement as HTMLElement | null;
  let panel: HTMLElement | undefined = $state();
  const focus = (el: HTMLElement) => { el.focus(); };
  const modal = (el: HTMLElement) => {
    const undo = inertOutside(el);
    return () => { undo(); if (back?.isConnected) back.focus?.(); };
  };
  function keydown(e: KeyboardEvent) {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onCancel(); return; }
    if (panel) trapTab(e, panel);
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="anyway-backdrop" {@attach modal} onclick={e => { if (e.target === e.currentTarget) onCancel(); }}>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="anyway-panel" role="alertdialog" aria-modal="true" aria-labelledby="anyway-title" aria-describedby="anyway-words" tabindex="-1" bind:this={panel} onkeydown={keydown} data-publish-anyway>
    <h2 id="anyway-title">Tests could not be decided: publish anyway?</h2>
    <p id="anyway-words">{anywayWords(packs)}</p>
    <ul>{#each packs as p (p.path)}<li data-undecided={p.pack}><code>{p.pack}</code> <span class="muted">at {shortHash(p.hash)}</span></li>{/each}</ul>
    {#if notice}<p class="notice" role="alert">{notice}</p>{/if}
    <div class="foot">
      <button type="button" {@attach focus} onclick={onCancel}>Cancel</button>
      <button type="button" class="primary" disabled={busy} onclick={onConfirm}>Publish anyway</button>
    </div>
  </div>
</div>

<style>
  .anyway-backdrop { position: fixed; inset: 0; z-index: 41; background: var(--scrim); display: grid; place-items: center; padding: var(--gutter); }
  .anyway-panel { background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); width: min(520px, 100%); max-height: calc(100dvh - 32px); overflow: auto; padding: 18px 20px 20px; font-size: 13px; }
  .anyway-panel h2 { margin: 0 0 8px; font-size: 17px; }
  .anyway-panel p { margin: 0 0 8px; overflow-wrap: anywhere; }
  .anyway-panel ul { list-style: none; margin: 0 0 8px; padding: 0; display: grid; gap: 4px; }
  .anyway-panel code { font-family: var(--mono); font-size: 12px; overflow-wrap: anywhere; }
  .anyway-panel .muted { color: var(--muted); }
  .anyway-panel .notice { background: var(--danger-tint); border: 1px solid var(--danger); border-radius: var(--radius-sm); padding: 8px 10px; }
  .anyway-panel .foot { margin-top: 12px; display: flex; gap: 8px; justify-content: flex-end; }
</style>
