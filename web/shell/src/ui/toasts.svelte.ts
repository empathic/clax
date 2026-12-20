// The shell's one toast: a short line at the foot of the window with at
// most one action ("✓ Thread 3 resolved · Undo"). Any caller shows one
// (`showToast`), a thread card's resolve in the drawer or in a pin's card
// alike; a new one replaces the last. It leaves after `ms` (7 s by
// default) on the shell's clock (`after`, which the browser tests' clock
// advances), or when its action or × is pressed; while the pointer or the
// focus is in it, it stays, and its time starts again when they leave.
// The host component mounts itself on `document.body` the first time a
// toast shows, so no view has to place it; that first toast shows once the
// host's empty status region has painted, so it is announced.
import { mount, tick } from "svelte";
import { after } from "../clock";
import { afterPaint } from "../view/after-paint";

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
/** How many hosts are in the document (`Toast.svelte` counts itself): with one, a toast shows at once. */
let hosts = 0;
export function toastHost(on: boolean): void { hosts += on ? 1 : -1; }
/** A toast waiting for the host's first mount, and whether its action takes focus once shown. */
let pending: Shown | null = null;
let wantFocus = false;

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
  const shown = { ...spec, id, ms: spec.ms ?? TOAST_MS };
  if (opts.host === false || hosts > 0 || typeof document === "undefined") { put(shown); return id; }
  // The host's first mount: its status region goes in empty and the toast
  // once it has painted, as a region inserted with its text already in it
  // is not announced.
  pending = shown;
  host ??= import("./Toast.svelte").then(m => mount(m.default, { target: document.body }), () => { host = null; });
  void host.then(() => {
    afterPaint(() => { if (pending?.id === id) { pending = null; put(shown); } });
  });
  return id;
}

function put(shown: Shown): void {
  toast.current = shown;
  holdToast(false);
  if (wantFocus) { wantFocus = false; void focusAct(); }
}
const focusAct = async () => { await tick(); document.querySelector<HTMLElement>(".toast-host .toast-act")?.focus(); };

/** Takes toast `id` away (any toast, without `id`). */
export function dismissToast(id?: number): void {
  if (pending && (id === undefined || pending.id === id)) { pending = null; wantFocus = false; }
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

/** The toast every resolve shows: "✓ Thread `n` resolved", its Undo `undo`
 * (which puts the thread back as it was), from the drawer's cards and a
 * pin's card alike. */
export function resolvedToast(n: number | undefined, undo: () => void): number {
  return showToast({ text: `✓ Thread${n !== undefined ? ` ${n}` : ""} resolved`, action: { label: "Undo", run: undo } });
}

/** Moves focus to the shown toast's action (once it shows, the host's
 * first mount being on its way), for a keyboard viewer whose control went
 * away with what the toast is about (a pin's card closed by its Resolve);
 * the toast stays while focus is in it. */
export function focusToastAction(): void {
  if (pending) wantFocus = true;
  else if (toast.current) void focusAct();
}
