<svelte:options css="injected" />

<script lang="ts">
  // The quiet line beside a composer's button: who will hear of what is
  // typed (view/card-model.ts `route`, `newComment`), as the daemon routes it.
  // Not a live region (it changes on every key): `id` names it for the
  // button's aria-describedby, so it is read with the button.
  import type { Route } from "../view/route-model";
  let { r, id }: { r: Route; id?: string } = $props();
</script>

<span class={["route", r.state]} title={r.title} {id}><span class="rdot" aria-hidden="true"></span><span class="rt"
  >{#if r.state === "idle"}<b>@</b> sends it to someone{:else if r.state === "none"}No one notified · <b>@</b> sends it{:else}To {#each r.to as p, i (i)}{#if i}{", "}{/if}<b class={p.kind === "agent" ? "ag" : "ps"}>{p.text}</b>{/each}{/if}</span></span>

<style>
  :global {
    /* A quiet line: muted, with an empty ring, until an @ names someone; only "To …" takes the live dot. */
    span.route { flex: 1; min-width: 0; display: flex; align-items: center; gap: 6px; padding-left: 4px; font-size: 12px; color: var(--muted); white-space: nowrap; overflow: hidden; }
    span.route .rt { overflow: hidden; text-overflow: ellipsis; }
    span.route b { font-weight: 600; }
    span.route .rdot { flex: none; width: 7px; height: 7px; border-radius: 50%; box-shadow: inset 0 0 0 1.5px var(--border-strong); }
    span.route.to b.ag { color: var(--agent-ink); }
    span.route.to b.ps { color: var(--fg); }
    span.route.to .rdot { background: var(--agent); box-shadow: none; }
  }
</style>
