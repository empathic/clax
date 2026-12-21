<script lang="ts">
  // The composer for `draft`; `onText` hears the typed text on every input,
  // and "" when it closes; `onFocused` hears that its textarea took focus as
  // it opened. `send`: the primary button is the app's Send (its `onSubmit`
  // posts and sends to the agent) rather than Post comment. `onDropped`
  // hears that a post queued behind the screenshot was cancelled (an edit,
  // or a move to another anchor), so an owner waiting on it can say so.
  // `movable` (the stage's composer): wider than a phone, it opens beside its
  // pick, covering none of it where it can (view/composer-model.ts
  // `composerPlace`), clear of a floating Activity window's side of the stage
  // (`--float-clear-*`); its grip moves it, by a drag (Escape puts it back)
  // or the arrow keys (Shift for further), and it stays where it was put for
  // as long as it is open. Without a pick it keeps the stage's corner.
  import { onDestroy, untrack } from "svelte";
  import { type Anchor, INDEX_FILE } from "../../../bridge/src/protocol";
  import { type Draft, composerPlace, composerQuote, isSubmitKey, submitKeysLabel } from "../view/composer-model";
  import { nextFrame } from "../view/after-paint";
  import { guardedAction } from "../view/trail";
  import { type Mentionable, findMentions } from "../view/mention-model";
  import { newComment } from "../view/route-model";
  import MentionBox from "./MentionBox.svelte";
  import RouteLine from "./RouteLine.svelte";

  // `inline`: a failed post says why in the composer's own status line, in
  // the words `inline` gives for its error. `who`: who an @ can name here
  // (view/mention-model.ts `mentionables`); mentions are highlighted as
  // typed, `@` opens a list of them, and the line beside the button says who
  // will hear of the comment, as the daemon routes a new thread.
  type Props = {
    draft: Draft;
    initialBody?: string;
    onCancel(): void;
    onSubmit(body: string): Promise<void>;
    onText?(text: string, reason?: "input" | "close", pickId?: string): void;
    onFocused?(): void;
    onDropped?(): void;
    placementStyle?: { left: number; top: number } | null;
    onFormEl?(el: HTMLElement | undefined): void;
    send?: boolean;
    inline?(e: unknown): string;
    who?: readonly Mentionable[];
    onWant?(): void;
    movable?: boolean;
  };
  let { draft, initialBody, onCancel, onSubmit, onText, onFocused, onDropped, placementStyle = null, onFormEl, send, inline, who = [], onWant, movable = false }: Props = $props();
  const uid = $props.id();
  const pickId = untrack(() => draft.pickId);
  let body = $state(untrack(() => initialBody ?? ""));
  let formEl = $state<HTMLElement | undefined>();
  $effect(() => { onFormEl?.(formEl); return () => onFormEl?.(undefined); });
  let busy = $state(false);
  // A composer the page opened posts only on a pointer's click
  // (`guardedAction`); `hint` says so when a key asked.
  let hint: string | null = $state(null);
  const guard = (e: Event, act: () => void) => { hint = guardedAction(e, "post", act, !!draft.byPage); return hint === null; };
  let clipUrl = $state<string | null>(null);
  $effect(() => {
    const clip = draft.clip;
    if (!clip) { clipUrl = null; return; }
    const u = URL.createObjectURL(clip);
    clipUrl = u;
    return () => URL.revokeObjectURL(u);
  });
  // The composer is keyed by its pick: closing it tells the owner the text is gone.
  onDestroy(() => onText?.("", "close", pickId));

  let textarea: HTMLTextAreaElement | undefined;
  // The viewer types at once: focus moves from the page to the textarea as
  // the composer is first rendered, before the next paint (a script focus,
  // not the viewer's input to the shell), so the hand-off from the page is as
  // short as it can be; then the owner hears it.
  const focus = (el: HTMLTextAreaElement) => {
    textarea = el;
    el.focus();
    untrack(() => {
      if (body.length > 0) el.setSelectionRange(body.length, body.length);
      onFocused?.();
    });
  };

  // Where the composer goes: the stage's size, the composer's own, the room a
  // floating window leaves, and the viewer's move.
  let stageW = $state(0), stageH = $state(0), boxW = $state(0), boxH = $state(0);
  let clearL = $state(0), clearR = $state(0);
  let phone = $state(false);
  let moved = $state({ x: 0, y: 0 });
  const room = $derived({ left: clearL, right: stageW - clearR, height: stageH });
  const pick = $derived(movable && !phone && stageW > 0 && boxW > 0 ? draft.anchor.rect : null);
  const placed = $derived(pick ? composerPlace(pick, room, boxW, boxH, moved) : null);
  const px = (v: string) => Number.parseFloat(v) || 0;
  const place = (el: HTMLFormElement) => {
    if (!movable) return;
    const stage = el.offsetParent as HTMLElement | null;
    const read = () => {
      if (stage) { stageW = stage.clientWidth; stageH = stage.clientHeight; }
      boxW = el.offsetWidth; boxH = el.offsetHeight;
      const css = getComputedStyle(document.documentElement);
      clearL = px(css.getPropertyValue("--float-clear-left"));
      clearR = px(css.getPropertyValue("--float-clear-right"));
      phone = typeof matchMedia === "function" && matchMedia("(max-width: 480px)").matches;
    };
    read();
    const ro = typeof ResizeObserver === "function" ? new ResizeObserver(read) : null;
    ro?.observe(el);
    if (stage) ro?.observe(stage);
    const mo = new MutationObserver(read);
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ["style", "data-drawer"] });
    addEventListener("resize", read);
    return () => { ro?.disconnect(); mo.disconnect(); removeEventListener("resize", read); };
  };
  /** Keeps the move as far as the room let it go, so a move back starts from where it shows. */
  const settleMove = () => {
    if (!pick || !placed) return;
    const at = composerPlace(pick, room, boxW, boxH);
    moved = { x: placed.left - at.left, y: placed.top - at.top };
  };
  function nudge(e: KeyboardEvent) {
    const step = e.shiftKey ? 40 : 8;
    const d = ({ ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] } as Record<string, [number, number]>)[e.key];
    if (!d || !placed) return;
    e.preventDefault();
    moved = { x: moved.x + d[0], y: moved.y + d[1] };
    settleMove();
  }
  let stopDrag: ((cancel: boolean) => void) | null = null;
  $effect(() => () => stopDrag?.(false));
  // A drag: while it lasts the page takes no pointer (`.composer-drag`), so
  // the frame cannot swallow its moves; it ends at the pointer's release,
  // cancel or lost capture, or at Escape, which puts the composer back.
  function drag(e: PointerEvent) {
    if (e.button !== 0 || !placed) return;
    e.preventDefault();
    const t = e.currentTarget as HTMLElement;
    try { t.setPointerCapture(e.pointerId); } catch { /* the pointer is gone */ }
    const viewer = t.closest(".viewer") ?? document.body;
    viewer.classList.add("composer-drag");
    const from = moved;
    const [x0, y0, id] = [e.clientX, e.clientY, e.pointerId];
    const move = (ev: PointerEvent) => { if (ev.pointerId === id) moved = { x: from.x + ev.clientX - x0, y: from.y + ev.clientY - y0 }; };
    const up = (ev: PointerEvent) => { if (ev.pointerId === id) end(false); };
    const esc = (ev: KeyboardEvent) => { if (ev.key !== "Escape") return; ev.preventDefault(); ev.stopPropagation(); end(true); };
    const on = (add: boolean) => {
      const f = add ? document.addEventListener.bind(document) : document.removeEventListener.bind(document);
      f("pointermove", move as EventListener, true);
      for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) f(type, up as EventListener, true);
      f("keydown", esc as EventListener, true);
    };
    const end = (cancel: boolean) => {
      if (stopDrag !== end) return;
      stopDrag = null;
      on(false);
      try { if (t.hasPointerCapture(id)) t.releasePointerCapture(id); } catch { /* the pointer is gone */ }
      viewer.classList.remove("composer-drag");
      if (cancel) moved = from; else settleMove();
    };
    stopDrag?.(false);
    stopDrag = end;
    on(true);
  }

  const said = $derived(newComment(body, findMentions(body, who)));
  const canPost = $derived(!busy && !!body.trim() && !draft.capturing);
  // Set before the first await, so a second Post or shortcut in the same
  // turn cannot post twice.
  let posting = false;
  // Why the last post failed, said in the status line with `inline`.
  let failed: string | null = $state(null);
  async function post() {
    if (!canPost || posting) return;
    posting = true;
    busy = true;
    failed = null;
    // `onSubmit` rethrows a failure, which the stage's notice banner shows
    // or, with `inline`, the composer's own status line; the draft stays so
    // the viewer can retry.
    try { await onSubmit(body); } catch (e) { posting = false; busy = false; if (inline) failed = inline(e); }
  }

  // Post (a click, Enter on it, or the shortcut) while the screenshot is
  // still being taken posts once it is in (or the wait for it ends): the
  // composer opens at the pick, so a viewer who types at once can post before
  // then. It posts the text the textarea showed when it was asked, on the
  // anchor shown then: an edit after it, or a move of the composer to
  // another anchor (a page's area), cancels it, and the viewer posts again.
  let queued = $state(false);
  let queuedFor: Anchor | null = null;
  $effect(() => {
    const { anchor, capturing } = draft;
    if (!queued) return;
    untrack(() => {
      // Only on the anchor shown when it was asked.
      if (queuedFor !== anchor) { drop(); return; }
      if (capturing) return;
      queued = false;
      // And only with the text shown then.
      if (textarea?.value === body) void post();
    });
  });
  /** Cancels the queued post, and says so. */
  function drop() {
    if (!queued) return;
    queued = false;
    onDropped?.();
  }
  /** Posts now, or once the screenshot is in. */
  function request() {
    if (!draft.capturing) { void post(); return; }
    if (busy || !body.trim()) return;
    queuedFor = draft.anchor;
    queued = true;
  }
  // The status line is a live region: one inserted with its text already in
  // it is not announced, so it opens blank (a no-break space keeps its line)
  // and takes its text once the frame after the composer's first paint has
  // run, when screen readers know the region; later changes are announced.
  let spoken = $state(false);
  $effect(() => {
    let second = () => {};
    const first = nextFrame(() => { second = nextFrame(() => { spoken = true; }); });
    return () => { first(); second(); };
  });
  const status = $derived(!spoken ? "\u00a0" : draft.capturing
    ? queued ? "Posting once the screenshot is taken…" : "Taking the screenshot…"
    : `No screenshot${draft.clipError ? `: ${draft.clipError}` : ""}`);
</script>

<form class="composer" class:anchored={!!placementStyle} class:placed={!placementStyle && !!placed} class:movable={!placementStyle && movable && !phone} {@attach place} bind:this={formEl}
  style={placementStyle ? `left: ${placementStyle.left}px; top: ${placementStyle.top}px;` : placed ? `left: ${Math.round(placed.left)}px; top: ${Math.round(placed.top)}px; right: auto; bottom: auto;` : undefined}
  onsubmit={e => { e.preventDefault(); request(); }}>
  <p class="composer-quote">{composerQuote(draft)}</p>
  {#if draft.anchor.file !== INDEX_FILE}<p class="file-label muted small">on {draft.anchor.file}</p>{/if}
  {#if clipUrl}
    <img class="clip" src={clipUrl} alt="Screenshot of the selected region" />
  {:else}
    <p class="muted small" id={`${uid}-status`} role="status">{status}</p>
  {/if}
  <MentionBox bind:value={body} {who} onwant={onWant} label="Comment" rows={3} placeholder="Comment… @agent sends it to an agent" attach={focus}
    oninput={e => { const v = (e.target as HTMLTextAreaElement).value; drop(); body = v; onText?.(v, "input", pickId); }}
    onkeydown={e => {
      if (e.key === "Escape") onCancel();
      else if (isSubmitKey(e)) {
        e.preventDefault();
        guard(e, request);
      }
    }} />
  <div class="actions">
    <RouteLine r={said.route} id={`${uid}-route`} />
    <span class="btns">
    <button type="button" onclick={onCancel}>Cancel</button>
    <!-- While the screenshot is taken, Post stays focusable (Tab order does
         not change) and waits: pressing it queues the post, which the status
         line it is described by announces. -->
    <button type="submit" class="primary" onclick={e => { if (!guard(e, () => {})) e.preventDefault(); }} title={draft.capturing ? "Posts once the screenshot is taken" : `${send ? "Send" : said.label} (${submitKeysLabel()})`} disabled={busy || !body.trim()}
      aria-disabled={draft.capturing ? "true" : undefined} aria-describedby={draft.capturing && !clipUrl ? `${uid}-status ${uid}-route` : `${uid}-route`}>{send ? "Send" : said.label}</button>
    </span>
  </div>
  <p class="act-hint" class:act-failed={!hint && !!failed} role="status">{hint ?? failed ?? ""}</p>
  {#if placed}
    <button type="button" class="ghost composer-grip" aria-label="Move the comment box" title="Drag to move it, or use the arrow keys; Escape during a drag puts it back"
      onpointerdown={drag} onkeydown={nudge}><svg viewBox="0 0 12 12" aria-hidden="true"><circle cx="4" cy="3" r="1" /><circle cx="8" cy="3" r="1" /><circle cx="4" cy="6" r="1" /><circle cx="8" cy="6" r="1" /><circle cx="4" cy="9" r="1" /><circle cx="8" cy="9" r="1" /></svg></button>
  {/if}
</form>

<style>
  :global {
    .composer .ta { margin: 0; border: 1px solid var(--border-hover); border-radius: var(--radius-sm); background: var(--card); }
    .composer .ta:focus-within { border-color: var(--you); }
    .composer .ta textarea, .composer .ta .ta-bk { margin: 0; padding: 8px 10px; font: 400 13.5px/1.5 var(--font); white-space: pre-wrap; overflow-wrap: anywhere; border: 0; width: 100%; box-sizing: border-box; letter-spacing: normal; }
    .composer .ta textarea { position: relative; display: block; resize: none; background: transparent; color: var(--fg); min-height: calc(3 * 1.5em + 16px); outline: none; box-shadow: none; }
    .composer .mm { margin-top: 4px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--raised); }
    /* Who hears of it, then Cancel and the button. When they do not fit whole on one line, the buttons wrap under the route line (flex-wrap breaks on each item's whole width) and keep their labels; only a label wider than the box ends in an ellipsis, its whole text in its title. */
    .composer .actions { flex-wrap: wrap; align-items: center; }
    .composer .actions > span.route { flex: 1 1 auto; min-width: 0; }
    .composer .actions .btns { display: flex; gap: 6px; flex: 0 1 auto; min-width: 0; max-width: 100%; margin-left: auto; }
    .composer .actions .btns > button { flex: none; }
    /* A block, so its text ends in an ellipsis (a centred flex button clips both ends). */
    /* The grip sits in the top right corner; the quote keeps clear of it. */
    .composer.placed .composer-quote { margin-right: 26px; }
    .composer .composer-grip { position: absolute; top: 8px; right: 8px; width: 24px; height: 24px; min-height: 0; padding: 0; display: grid; place-items: center; cursor: grab; touch-action: none; color: var(--muted); border-radius: var(--radius-xs); }
    .composer .composer-grip:hover { color: var(--fg); background: var(--hover); }
    .composer .composer-grip svg { width: 12px; height: 12px; fill: currentColor; }
    .composer-drag, .composer-drag * { cursor: grabbing !important; user-select: none; -webkit-user-select: none; }
    .composer-drag .stage > :not(.composer) { pointer-events: none !important; }
    .composer .actions .btns > button.primary { display: block; flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  }
</style>
