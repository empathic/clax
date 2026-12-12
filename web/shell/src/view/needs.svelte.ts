// How many of the shown artifact's threads wait on a person, for the
// Threads controls (the top bar's button and the phone's tab). The count is
// the timeline's (`timeline-model.ts`, `isWaiting`): a thread not yet sent
// to an agent, one an agent answered without a version, and one whose
// delivery stalled on a person. A thread with an agent, addressed by a
// version or resolved asks nothing and is not counted. The timeline's code
// comes with the sidebar's chunk, after the first paint, so the sidebar
// island counts once that is loaded and writes the count here; until then
// it is null and the controls show no count of them.

/** `count`: the threads that wait on a person now; null until counted. */
export const needs = $state<{ count: number | null }>({ count: null });

/** What follows the count of threads that wait: "needs you" for one, else "need you". */
export const needsYou = (n: number): string => (n === 1 ? "needs you" : "need you");
