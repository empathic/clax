// A version's line asked for in the timeline from outside it (a pin card's
// "✓ vN" pill): the timeline shows it once it is mounted, and takes the ask.

let asked: number | null = $state(null);

export const versionAsk = {
  /** The version asked for, until the timeline takes it. */
  get now(): number | null { return asked; },
  ask(v: number): void { asked = v; },
  /** The ask, taken: the timeline shows it, once. */
  take(): number | null { const v = asked; asked = null; return v; },
};
