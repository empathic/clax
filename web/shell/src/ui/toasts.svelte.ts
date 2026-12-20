// The shell's one toast: a short line at the foot of the window with at
// most one action ("✓ Thread 3 resolved · Undo"). Any caller shows one
// (`showToast`), a thread card's resolve in the drawer or in a pin's card
// alike; a new one replaces the last. It leaves after `ms` (7 s by
// default) on the shell's clock (`after`, which the browser tests' clock
// advances), or when its action or × is pressed; while the pointer or the
// focus is in it, it stays, and its time starts again when they leave.
// The host component mounts itself on `document.body` the first time a
// toast shows, so no view has to place it.
import { mount } from "svelte";
import { after } from "../clock";

export type ToastAction = { label: string; run(): void };
export type ToastSpec = { text: string; action?: ToastAction; ms?: number };
export type Shown = ToastSpec & { id: number; ms: number };
/** Starts a timer; answers its cancel (the clock's `after` by default). */
export type Timer = (ms: number, fn: () => void, label?: string) => () => void;

export const TOAST_MS = 7000;

export const toast: { current: Shown | null } = $state({ current: null });
let seq = 0;
let cancel = () => {};
let timer: Timer = after;
let host: Promise<unknown> | null = null;

/** Starts the shown toast's time again (`hold` false) or stops it while the viewer is in it. */
export function holdToast(hold: boolean): void {
  cancel();
  cancel = () => {};
  const t = toast.current;
  if (!hold && t) cancel = timer(t.ms, () => dismissToast(t.id), "toast");
}

/** Shows `spec`, replacing any toast shown; answers its ID. `opts.timer`
 * injects the clock (tests); `opts.host: false` leaves the host unmounted
 * (a caller that renders `Toast` itself). */
export function showToast(spec: ToastSpec, opts: { timer?: Timer; host?: boolean } = {}): number {
  timer = opts.timer ?? after;
  const id = ++seq;
  toast.current = { ...spec, id, ms: spec.ms ?? TOAST_MS };
  holdToast(false);
  if (opts.host !== false && typeof document !== "undefined") host ??= import("./Toast.svelte").then(m => mount(m.default, { target: document.body }), () => { host = null; });
  return id;
}

/** Takes toast `id` away (any toast, without `id`). */
export function dismissToast(id?: number): void {
  if (!toast.current || (id !== undefined && toast.current.id !== id)) return;
  cancel();
  cancel = () => {};
  toast.current = null;
}

/** Runs the shown toast's action, then takes it away. */
export function actToast(): void {
  const t = toast.current;
  if (!t) return;
  dismissToast(t.id);
  t.action?.run();
}
