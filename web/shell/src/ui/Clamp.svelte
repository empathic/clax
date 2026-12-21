<svelte:options css="injected" />

<script lang="ts" module>
  import { SvelteSet } from "svelte/reactivity";
  /** The comments opened in full, by comment ID, for the page's life: a
   * card drawn again (a new reply, a switch of view) keeps them open. */
  export const shownWhole = new SvelteSet<string>();
</script>

<script lang="ts">
  // A comment's body, clamped to its first lines while it is taller than
  // them, with "Show more" and "Show less". Whether it is long is measured
  // (its height against the clamp's, again whenever its width or content
  // changes), never counted in characters, so a reply with lists or code
  // clamps as it reads.
  import type { Snippet } from "svelte";
  let { id, children }: { id: string; children: Snippet } = $props();
  let long = $state(false);
  const whole = $derived(shownWhole.has(id));
  const measure = (el: HTMLElement) => {
    const check = () => { if (!shownWhole.has(id)) long = el.scrollHeight > el.clientHeight + 1; };
    check();
    if (typeof ResizeObserver !== "function") return;
    const ro = new ResizeObserver(check);
    ro.observe(el);
    if (el.firstElementChild) ro.observe(el.firstElementChild);
    return () => ro.disconnect();
  };
  const toggle = (e: MouseEvent) => {
    e.stopPropagation();
    if (whole) shownWhole.delete(id); else { long = true; shownWhole.add(id); }
  };
  const uid = $derived(`clamp-${id}`);
</script>

<div class={["clamp", !whole && "clamped", !whole && long && "faded"]} id={uid} {@attach measure}><div class="clamp-in">{@render children()}</div></div>
{#if long || whole}<button type="button" class="ghost more" aria-expanded={whole} aria-controls={uid} onclick={toggle}>{whole ? "Show less" : "Show more"}</button>{/if}

<style>
  :global {
    /* About four lines of a comment (13.5px at 1.55). */
    .clamp { position: relative; }
    .clamp.clamped { max-height: 6.3em; overflow: hidden; }
    .clamp.faded::after { content: ""; position: absolute; left: 0; right: 0; bottom: 0; height: 2.2em; background: linear-gradient(transparent, var(--card)); pointer-events: none; }
    button.more { justify-self: start; min-height: 0; padding: 2px 6px; margin-left: -6px; border: 0; background: none; color: var(--muted); font: 500 12px/1.4 var(--font); }
    button.more:not(:disabled):hover { color: var(--fg); background: var(--hover); }
  }
</style>
