// Where an agent's name, anywhere a thread card shows one (its owner chip,
// a reply's author, an @mention in a comment), opens what that agent is.
// The card calls its own `onagent` when its caller gives one, else
// `agentCard.open`, which a host sets once (the shell's agent card); until
// then a press on a name does nothing more.

/** Opens what agent `name` (its name, as typed after `@`) is, beside `anchor`. */
export type OpenAgent = (name: string, anchor: HTMLElement) => void;

export const agentCard: { open: OpenAgent } = { open: () => {} };
