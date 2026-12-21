// The pins' lazy part: the card a pin opens over the frame (PinCard.svelte,
// with the thread card it reuses) and the pins' colours, which come from the
// timeline's state of each thread (`view/timeline-model.ts`). Neither is in
// the artifact entry: the stage island loads this after the first paint,
// once the artifact has a thread; Vite shares the thread card and the
// timeline's model with the sidebar's chunk.
import type { ViewState } from "../view/artifact-controller";
import { type ThreadState, timeline } from "../view/timeline-model";
import { botView } from "../bot/send.svelte";

export { default as PinCard } from "./PinCard.svelte";
export { pinTone } from "../view/pins-model";

/** Each thread's state, by thread ID, as the drawer's timeline reads it: the pins' colours (`pinTone`) and their cards' state. */
export function pinStates(s: Pick<ViewState, "threads" | "working" | "me" | "data">): Map<string, ThreadState> {
  return timeline({ threads: s.threads, versions: s.data?.versions ?? [], working: s.working, claimed: botView.claimed, me: s.me }).stateOf;
}
