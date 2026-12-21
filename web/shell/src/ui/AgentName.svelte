<svelte:options css="injected" />

<script lang="ts">
  // An agent's name as a thread card writes it: its handle (`@claude`), a
  // button that opens what the agent is (`onagent`, else the host's
  // `agentCard.open`). A press on it is its own, not the card's.
  import { type OpenAgent, agentCard } from "../view/agent-card";
  import { agentLabel } from "../view/mention-model";
  /** `mention`: drawn as an @mention in a comment, as `text` (what was typed). */
  let { name, onagent, mention = false, text, title }: { name: string; onagent?: OpenAgent; mention?: boolean; text?: string; title?: string } = $props();
</script>

<button type="button" class={["agent-name", mention && "mention ag"]} data-agent={name} {title}
  onclick={e => { e.stopPropagation(); (onagent ?? agentCard.open)(name, e.currentTarget); }}>{text ?? agentLabel(name)}</button>

<style>
  :global {
    button.agent-name { display: inline; min-height: 0; padding: 0 3px; margin: 0 -3px; border: 0; border-radius: var(--radius-xs, 4px); background: none; color: var(--agent-ink); font: inherit; font-weight: 600; line-height: inherit; vertical-align: baseline; cursor: pointer; }
    button.agent-name:not(:disabled):hover { background: var(--accent-tint); }
    button.agent-name.mention { margin: 0; background: var(--accent-tint); }
  }
</style>
