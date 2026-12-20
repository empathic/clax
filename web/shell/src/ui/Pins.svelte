<script lang="ts">
  // Numbered pins over the frame at the top right of the resolved rectangle
  // (for an area thread, the drawn area) of each attached open thread on
  // `file`, the page the frame shows (the index by default; none when it is
  // null, a document that did not greet). `onHover` hears the thread whose pin
  // the pointer is over, and null when it leaves.
  // A pin's colour follows `tones` (view/pins-model.ts `pinTone`): the
  // people colour while its thread waits on a person, neutral while an agent
  // has it; until the tones are known, the people colour.
  // Hovering or focusing a pin shows its thread's card beside it (`card`,
  // the caller's PinCard), which a click, tap or Enter on the pin keeps
  // until its close control, Escape or a press outside it, in the shell or
  // in the page (view/pin-hover.ts). Once it stays, a pointer's click on
  // its pin lets it go again (a hover card, `onRelease`); a tap or Enter
  // on that pin closes it. The card
  // follows its pin as the page scrolls or the stage resizes, and closes
  // when its pin goes. It always fits the stage (`cardPlace`, from its
  // content's measured height): beside its pin, flipped above it near the
  // stage's bottom, capped to the room there; its head and reply row stay
  // in view while its messages scroll between them, kept at the newest
  // unless the viewer scrolls up (`sized`, PinCard.svelte).
  import type { Snippet } from "svelte";
  import { type AnchorResult, INDEX_FILE } from "../../../bridge/src/protocol";
  import { after } from "../clock";
  import type { Thread } from "../threads";
  import { PinHover, type PinOpen } from "../view/pin-hover";
  import { type PinTone, cardPlace, pinPlaces } from "../view/pins-model";
  import { ALLOW_DELAY_MS } from "../view/prompt-queue";

  type Props = {
    threads: Thread[];
    resolved: Record<string, AnchorResult>;
    onSelect(t: Thread): void;
    onHover?(t: Thread | null): void;
    /** A fixed stage width (tests); without it the stage is measured. */
    width?: number;
    file?: string | null;
    /** Threads an agent is working on: their pins are split, person and agent. */
    onit?: Set<string>;
    /** Threads the latest version addressed, by thread ID, with that version:
     * white pins with a green ring and a `vN` flag. */
    addressed?: Map<string, number>;
    /** Each thread's pin colour, by thread ID, once known. */
    tones?: Map<string, PinTone> | null;
    /** A pin's card: the thread, its pin's number, and the card's close (`back` false where focus goes elsewhere than the pin). Without it a pin opens no card. */
    card?: Snippet<[Thread, number, (back?: boolean) => void]>;
    /** A pointer's click on the pin of a card that stays: the thread's selection is undone. */
    onRelease?(t: Thread): void;
  };
  let { threads, resolved, onSelect, onHover, width, file = INDEX_FILE, onit, addressed, tones, card, onRelease }: Props = $props();
  // How the last press on a pin began: a mouse or pen, else a touch.
  let pressBy = "mouse";
  let measured = $state(0);
  let tall = $state(0);
  // A pin's title is its first comment as text, Markdown syntax taken
  // away (`view/markdown.ts`, loaded when the pointer first comes to a
  // pin; until then, as typed).
  let plain = $state<((s: string) => string) | null>(null);
  const titled = () => { if (!plain) void import("../view/markdown").then(m => { plain = m.plain; }, () => {}); };
  // The stage's width, followed while no fixed `width` is given.
  const measure = (el: HTMLElement) => {
    if (width !== undefined) return;
    const read = () => { measured = el.clientWidth; tall = el.clientHeight; };
    read();
    if (typeof ResizeObserver === "function") {
      const ro = new ResizeObserver(read);
      ro.observe(el);
      return () => ro.disconnect();
    }
    addEventListener("resize", read);
    return () => removeEventListener("resize", read);
  };
  // A region scrolled wholly above the frame gets no pin; one below it is
  // clipped by `.pins`.
  const places = $derived(pinPlaces(threads, resolved, file, width ?? measured));
  // A pin that appeared or moved less than ALLOW_DELAY_MS ago takes no press
  // (`.settling`): a page that places its pin under the resting pointer just
  // before the viewer's click cannot take that click, which reaches the page.
  const seen = new Map<string, { left: number; top: number; at: number }>();
  let tick = $state(0);
  const settling = $derived.by(() => {
    void tick;
    const now = performance.now();
    const out = new Set<string>();
    for (const p of places) {
      const was = seen.get(p.thread.id);
      if (!was || was.left !== p.left || was.top !== p.top) seen.set(p.thread.id, { left: p.left, top: p.top, at: now });
      if (now - seen.get(p.thread.id)!.at < ALLOW_DELAY_MS) out.add(p.thread.id);
    }
    // A pin that goes and comes back has appeared again.
    for (const id of seen.keys()) if (!places.some(p => p.thread.id === id)) seen.delete(id);
    return out;
  });
  $effect(() => {
    if (!settling.size) return;
    const t = setTimeout(() => { tick++; }, ALLOW_DELAY_MS);
    return () => clearTimeout(t);
  });
  // The card open, and whether it stays. A card shown by focus on its pin
  // (`byFocus`) is inert until it stays (Enter on the pin): Tab walks past
  // it as before, and Enter makes it the next stops after its pin.
  let open = $state<PinOpen>(null);
  let byFocus = $state(false);
  const hover = new PinHover(after, o => { open = o; });
  const openPlace = $derived(open && card ? places.find(p => p.thread.id === open!.tid) ?? null : null);
  // Its pin gone (resolved, scrolled above the frame, another page): the card goes too.
  $effect(() => { if (open && !openPlace) hover.close(); });
  $effect(() => () => hover.close());
  let cardEl: HTMLElement | undefined = $state();
  // The open card's content height, whatever its cap: followed as it grows
  // (a reply typed and the reply row wrapping, a message arriving) so its
  // place follows too. Capped, its messages scroll between its head and its
  // reply row: opened, and while the viewer keeps it at its end, it shows
  // its newest message whole above the reply row; `data-under` marks content
  // passing under that row, which only then fades out above it.
  let cardH = $state(0);
  const sized = (el: HTMLElement) => {
    let end = true;
    const under = () => el.toggleAttribute("data-under", el.scrollTop + el.clientHeight < el.scrollHeight - 1);
    const read = () => {
      cardH = el.scrollHeight + (el.offsetHeight - el.clientHeight);
      if (end) el.scrollTop = el.scrollHeight;
      under();
    };
    const scrolled = () => { end = el.scrollTop + el.clientHeight >= el.scrollHeight - 1; under(); };
    read();
    el.addEventListener("scroll", scrolled, { passive: true });
    if (typeof ResizeObserver !== "function") return () => { el.removeEventListener("scroll", scrolled); cardH = 0; };
    const ro = new ResizeObserver(read);
    ro.observe(el);
    const watch = () => { for (const k of el.querySelectorAll<HTMLElement>(":scope > *, :scope > .thread-card > *, :scope .thread-card .card-body > *, :scope .reply")) ro.observe(k); };
    watch();
    const mo = new MutationObserver(() => { watch(); read(); });
    mo.observe(el, { childList: true, subtree: true });
    return () => { ro.disconnect(); mo.disconnect(); el.removeEventListener("scroll", scrolled); cardH = 0; };
  };
  const pinOf = (tid: string) => [...(cardEl?.parentElement?.querySelectorAll<HTMLElement>(".thread-pin") ?? [])].find(b => b.dataset.pin === tid);
  /** Closes the card; focus left in it goes back to its pin, unless the
   * caller moves it elsewhere (`to` false: focus on the pin would open its
   * card again). */
  const close = (to = true) => {
    const tid = open?.tid;
    const back = to && !!tid && !!cardEl?.contains(document.activeElement);
    const pin = tid ? pinOf(tid) : undefined;
    hover.close();
    if (back) pin?.focus();
  };
  // A card that stays closes on a press outside it, its pin and the popovers
  // it opened, Escape, or a press in the page (focus goes into the frame).
  $effect(() => {
    if (!open?.sticky) return;
    const tid = open.tid;
    const down = (e: PointerEvent) => {
      const el = e.target as Element | null;
      // The shell's popovers the card opens over the page (an agent's card, the resolve's Undo toast) count as inside it.
      if (el?.closest?.(".pin-card, .agent-card, .toast-host") || (el?.closest?.(".thread-pin") as HTMLElement | null)?.dataset.pin === tid) return;
      hover.close();
    };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented) { e.preventDefault(); close(); } };
    const blur = () => { if (document.activeElement?.localName === "iframe") hover.close(); };
    document.addEventListener("pointerdown", down, true);
    document.addEventListener("keydown", key);
    addEventListener("blur", blur);
    return () => { document.removeEventListener("pointerdown", down, true); document.removeEventListener("keydown", key); removeEventListener("blur", blur); };
  });
  // A card just opened takes no press for ALLOW_DELAY_MS, nor while its pin
  // settles (it moves with it), as a pin that just appeared takes none.
  let fresh = $state(false);
  let lastTid: string | null = null;
  $effect(() => {
    const tid = open?.tid ?? null;
    if (tid === lastTid) return;
    lastTid = tid;
    if (!tid) { fresh = false; return; }
    fresh = true;
    const t = setTimeout(() => { fresh = false; }, ALLOW_DELAY_MS);
    return () => clearTimeout(t);
  });
  const toneClass = (id: string) => { const k = tones?.get(id); return k === "agent" ? "ag" : k === "done" ? "done" : undefined; };
</script>

<div class="pins" {@attach measure}>
  {#each places as p (p.thread.id)}
    {@const isOpen = open?.tid === p.thread.id}
    <button class={["thread-pin", toneClass(p.thread.id), isOpen && "open"]} data-pin={p.thread.id} aria-expanded={card ? isOpen && !!openPlace : undefined} class:settling={settling.has(p.thread.id)} class:onit={onit?.has(p.thread.id)} class:addressed={addressed?.has(p.thread.id)} data-v={addressed?.has(p.thread.id) ? `v${addressed.get(p.thread.id)}` : undefined} title={(b => (plain ? plain(b) : b))(p.thread.comments[0]?.body ?? "")} aria-label={`Thread ${p.n}`} style:left={`${p.left}px`} style:top={`${p.top}px`}
      onpointerdown={e => { pressBy = e.pointerType; }}
      onclick={e => {
        const stays = !!card && open?.tid === p.thread.id && open.sticky;
        // Enter (no pointer: detail 0) or a tap on the pin of a card that stays closes it; a pointer's click lets it go.
        if (stays && (e.detail === 0 || pressBy === "touch")) { close(); return; }
        if (stays) { hover.release(); onRelease?.(p.thread); return; }
        if (card) hover.press(p.thread.id);
        onSelect(p.thread);
      }}
      onmouseenter={() => { titled(); onHover?.(p.thread); if (card) { byFocus = false; hover.enter(p.thread.id); } }} onmouseleave={() => { onHover?.(null); hover.leave(); }}
      onfocus={() => { if (card && !open) { byFocus = true; hover.enter(p.thread.id); } }}
      onblur={e => { if (!(e.relatedTarget as Element | null)?.closest?.(".pin-card")) hover.leave(); }}>{p.n}</button>
    {#if isOpen && openPlace && card}
      {@const at = cardPlace(openPlace, width ?? measured, tall, cardH)}
      <div class={["pin-card", (fresh || settling.has(p.thread.id)) && "settling"]} role="dialog" tabindex="-1" inert={byFocus && !open?.sticky} aria-label={`Thread ${p.n}`} bind:this={cardEl} {@attach sized} style:left={`${at.left}px`} style:top={`${at.top}px`} style:width={`${at.width}px`} style:max-height={`${at.maxHeight}px`}
        onmouseenter={() => hover.stay()} onmouseleave={() => hover.leave()} onfocusin={() => hover.keep()} oninput={() => hover.keep()}
        onfocusout={e => { const to = e.relatedTarget as Element | null; if (!to?.closest?.(".pin-card") && (to?.closest?.(".thread-pin") as HTMLElement | null)?.dataset.pin !== p.thread.id && !open?.sticky) hover.leave(); }}
        onkeydown={e => { if (e.key === "Escape" && !e.defaultPrevented) { e.preventDefault(); e.stopPropagation(); close(); } }}>
        {@render card(p.thread, p.n, close)}
      </div>
    {/if}
  {/each}
</div>
