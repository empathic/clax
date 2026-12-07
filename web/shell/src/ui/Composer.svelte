<script lang="ts">
  // The composer for `draft`; `onText` hears the typed text on every input,
  // and "" when it closes; `onFocused` hears that its textarea took focus as
  // it opened. `send`: the primary button is the app's Send (its `onSubmit`
  // posts and sends to the agent) rather than Post comment. `onDropped`
  // hears that a post queued behind the screenshot was cancelled (an edit,
  // or a move to another anchor), so an owner waiting on it can say so.
  import { onDestroy, untrack } from "svelte";
  import { type Anchor, INDEX_FILE } from "../../../bridge/src/protocol";
  import { type Draft, composerQuote, isSubmitKey, submitKeysLabel } from "../view/composer-model";
  import { nextFrame } from "../view/after-paint";
  import { guardedAction } from "../view/trail";

  // `inline`: a failed post says why in the composer's own status line, in
  // the words `inline` gives for its error.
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
  };
  let { draft, initialBody, onCancel, onSubmit, onText, onFocused, onDropped, placementStyle = null, onFormEl, send, inline }: Props = $props();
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

<form class="composer" class:anchored={!!placementStyle} style:left={placementStyle ? `${placementStyle.left}px` : undefined} style:top={placementStyle ? `${placementStyle.top}px` : undefined} bind:this={formEl} onsubmit={e => { e.preventDefault(); request(); }}>
  <p class="composer-quote">{composerQuote(draft)}</p>
  {#if draft.anchor.file !== INDEX_FILE}<p class="file-label muted small">on {draft.anchor.file}</p>{/if}
  {#if clipUrl}
    <img class="clip" src={clipUrl} alt="Screenshot of the selected region" />
  {:else}
    <p class="muted small" id={`${uid}-status`} role="status">{status}</p>
  {/if}
  <textarea {@attach focus} rows={3} placeholder="Comment… (@agent sends it to the agent)" value={body}
    oninput={e => { const v = e.currentTarget.value; drop(); body = v; onText?.(v, "input", pickId); }}
    onkeydown={e => {
      if (e.key === "Escape") onCancel();
      else if (isSubmitKey(e)) {
        e.preventDefault();
        guard(e, request);
      }
    }}></textarea>
  <div class="actions">
    <span class="muted small" style="margin-right: auto; align-self: center">Markdown supported</span>
    <button type="button" onclick={onCancel}>Cancel</button>
    <!-- While the screenshot is taken, Post stays focusable (Tab order does
         not change) and waits: pressing it queues the post, which the status
         line it is described by announces. -->
    <button type="submit" class="primary" onclick={e => { if (!guard(e, () => {})) e.preventDefault(); }} title={draft.capturing ? "Posts once the screenshot is taken" : `${send ? "Send" : "Post comment"} (${submitKeysLabel()})`} disabled={busy || !body.trim()}
      aria-disabled={draft.capturing ? "true" : undefined} aria-describedby={draft.capturing && !clipUrl ? `${uid}-status` : undefined}>{send ? "Send" : "Post comment"}</button>
  </div>
  <p class="act-hint" class:act-failed={!hint && !!failed} role="status">{hint ?? failed ?? ""}</p>
</form>
