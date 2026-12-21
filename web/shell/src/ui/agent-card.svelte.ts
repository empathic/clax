import { agentCard } from "../view/agent-card";

// Which agent's card is open, and what opened it: one card for the whole
// shell, opened from any place that names an agent (the top bar's roster,
// the drawer's working strip, the closed strip's working dot, a thread's
// owner chip, a reply's author, an @mention). The card itself
// (AgentCard.svelte) loads with the top bar's people part (Who.svelte) and
// reads this state; while a card is open, or the people panel is open on
// an agent's row, the roster is lit and that agent's token ringed.

/** `key`: the handle or name the opener gave; `anchor`: the element it was
 * opened from, which the card follows and gives focus back to. `focus`: the
 * agent whose row the people panel opens on ("here now ↑"). */
export const agentCardState: { key: string | null; anchor: Element | null; focus: string | null } = $state({ key: null, anchor: null, focus: null });

/** Opens the card of the agent `name` names (its handle, its shown name or
 * its agent name, with or without an `@`) at `anchor`. Opening it again
 * from the same anchor closes it. */
export function openAgentCard(name: string, anchor: Element): void {
  if (agentCardState.key === name && agentCardState.anchor === anchor) return closeAgentCard();
  agentCardState.anchor = anchor;
  agentCardState.key = name;
}

/** Closes the card; focus goes back to what opened it when `refocus` (or,
 * for an opener that takes no focus, such as a roster token, the control
 * around it). */
export function closeAgentCard(refocus = false): void {
  const back = agentCardState.anchor;
  agentCardState.key = null;
  agentCardState.anchor = null;
  if (refocus && back?.isConnected) back.closest<HTMLElement>("button, a[href], [tabindex]")?.focus({ preventScroll: true });
}

/** Asks the people panel to open on agent `handle`'s row. */
export function focusPeopleRow(handle: string | null): void {
  agentCardState.focus = handle;
}

// A thread card's agent names (owner chip, a reply's author, an @mention in
// a comment) open this card: the shell is the host `view/agent-card.ts`
// waits for, and this module loads with the shell's strip, before any card.
agentCard.open = openAgentCard;
