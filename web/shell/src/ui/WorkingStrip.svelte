<svelte:options css="injected" />

<script lang="ts">
  // One working record at the top of the sidebar: who works on which threads,
  // or the agent's message, as text; then a haiku that holds still while the
  // record lives (never in comment mode, never animated). The agent's token
  // and name, when `who` (its name as the text starts with it) is given, are
  // one button that opens its card (`openAgentCard`).
  import { agentMark } from "../view/agent-display";
  import type { Working } from "../view/working-model";
  import HaikuLine from "./HaikuLine.svelte";
  import { openAgentCard } from "./agent-card.svelte";
  let { w, text, commenting, who }: { w: Working; text: string; commenting: boolean; who?: string } = $props();
  const named = $derived(!!who && text.startsWith(who));
  // The same token as the roster's (agentMark): its name's initials, else its harness's.
  const mark = $derived(agentMark(who?.replace(/^@/, ""), w.harness));
</script>

<div class="strip ag">
  {#if named}
    <button type="button" class="strip-agent" aria-haspopup="dialog" aria-label={`About ${who}`} onclick={e => openAgentCard(w.agent, e.currentTarget)}><span class="tok a work" aria-hidden="true">{mark}</span></button><b><button type="button" class="strip-name" aria-haspopup="dialog" onclick={e => openAgentCard(w.agent, e.currentTarget)}>{who}</button>{text.slice(who!.length)}</b>
  {:else}
    <span class="tok a work" aria-hidden="true">{mark}</span><b>{text}</b>
  {/if}
  {#if !commenting}<HaikuLine seed={w.key} />{/if}
</div>

<style>
  :global {
    .strip { margin: 0 0 4px; padding: 10px 12px; background: var(--card); border: 1px solid var(--border); border-radius: var(--radius); display: grid; grid-template-columns: auto 1fr; gap: 3px 10px; align-items: center; }
    .strip .strip-agent, .strip .strip-name { min-height: 0; padding: 0; border: 0; background: none; color: inherit; font: inherit; cursor: pointer; }
    .strip .strip-name { text-decoration: underline; text-decoration-color: color-mix(in srgb, currentColor 40%, transparent); text-underline-offset: 2px; }
    .strip .strip-agent:not(:disabled):hover, .strip .strip-name:not(:disabled):hover { background: none; } .strip .strip-name:hover { text-decoration-color: currentColor; }
    .strip.ag { background: var(--accent-tint); border-color: transparent; } .strip b { font: 600 14px/1.3 var(--font); color: var(--agent-ink); overflow-wrap: anywhere; } .strip .hk { grid-column: 2; }
  }
</style>
