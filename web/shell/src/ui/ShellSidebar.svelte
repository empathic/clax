<script lang="ts" module>
  // The strip the sidebar leaves when it is closed (ShellRail.svelte) comes in this chunk (`loadSidebar`, sidebar-chunk.ts).
  export { default as ShellRail } from "./ShellRail.svelte";
  // So does what the sidebar island asks of it once it is in (sidebar-wait.ts).
  export { keepShape, listReady } from "./sidebar-wait";
</script>

<script lang="ts">
  // The artifact view's thread sidebar: the controller's state and intents
  // wired to the sidebar. It loads with the sidebar's chunk, after the first
  // paint (sidebar-chunk.ts), so none of this is in the artifact entry.
  // Above a sent thread with an open approval request of this viewer's
  // (the owner's or a connected person's browser), their approval card
  // (spec 2026-10-08-multi-agent-multi-person §9.5), whichever of the
  // thread's comments it holds, drawn with the list (which waits for the
  // requests: SidebarIsland.svelte).
  // With no target chosen, a Send goes to this viewer's own most recent
  // live agent (`ownTarget`), chosen for it as it sends; a LAN viewer's, to
  // the owner's (`sendsFor`). ClaxBot leads the Send menu where the
  // daemon lists it (`bot/send.svelte.ts`); a Send to it starts a run of
  // the threads sent and opens its panel. A thread sent to the agent that
  // no agent is running to take gets ClaxBot's offer above its card, which
  // asks before spending credits; "Always here" chooses ClaxBot, and then
  // this viewer's later such threads go to it without asking.
  // A thread's clip is fetched with the page's `fetch` and shown by object
  // URL (`api-image.ts`), never as an `<img src>` of its `/api/` path: in
  // the Clax app only the transport reaches the API, and a local owner's
  // browser sends its session's proof only with a fetch (`owner-proof.ts`).
  // While the artifact's Comments switch is off, the sidebar has no New
  // comment box and its cards no reply box (`noReply`, which its empty Open
  // list explains); Resolve and Reopen stay, and Send for a viewer who may
  // resolve its threads (`may_resolve`), as the daemon allows them.
  // A spectator's sidebar is read-only.
  // The sidebar shows the timeline or the thread list, as this browser last
  // chose (`sidebarView`), the timeline's band on the drawer's outer edge.
  // The drawer's controls (DrawerChrome) go around it; the extension's side
  // panel mounts Sidebar alone, without them or the views.
  import { COMMENTS_OFF } from "../failure";
  import type { Thread } from "../threads";
  import { ownTarget, sendsFor } from "../view/send-menu";
  import { unsent } from "../view/batch-model";
  import { BOT, botView, sendToBot, withBot } from "../bot/send.svelte";
  import { type ArtifactController, type Loaded, type ViewState, commentGate, commentsOff, signInForHere } from "../view/artifact-controller";
  import { emptyLayer, writersIn } from "../view/live-layers";
  import { attachedThreads, pinsSwitch } from "../view/pins-model";
  import AddressedGroup from "./AddressedGroup.svelte";
  import DrawerChrome from "./DrawerChrome.svelte";
  import { drawer } from "./drawer.svelte";
  import { sidebarView } from "./sidebar-view.svelte";
  import LiveWriters from "./LiveWriters.svelte";
  import NewComment from "./NewComment.svelte";
  import SelectionBar from "./SelectionBar.svelte";
  import Sidebar from "./Sidebar.svelte";
  import SidebarViews from "./SidebarViews.svelte";
  import ThreadApproval from "./ThreadApproval.svelte";
  import WorkingStrip from "./WorkingStrip.svelte";

  let { ctl, s }: { ctl: ArtifactController; s: ViewState & { data: Loaded } } = $props();
  // Who writes where now (the live layers), named as the view knows them.
  const live = { writers, onText: (tid: string | null, text: string) => ctl.liveView?.text(tid, text) };
  const agents = $derived(withBot(s.agents));
  const target = $derived(botView.chosen && botView.agent?.live ? BOT : s.sendTo ?? ownTarget(s.agents, sendsFor(s.agents, s.me)));
  // A Send of `ids` (`send` for any agent but ClaxBot).
  const go = (ids: () => string[], send: () => unknown) => {
    if (target === BOT) { void sendToBot(ctl, ids()).then(ok => { if (ok && s.selection.ids.length) ctl.clearSelection(); }); return; }
    if (target && target !== s.sendTo) ctl.chooseTarget(target);
    send();
  };
  // A card's Send to the destination its menu chose: that agent, or any (null), for this thread alone.
  const sendTo = (t: Thread, to: string | null) => { if (to === BOT) void sendToBot(ctl, [t.id]); else ctl.sendThread(t, to); };
  const choose = (h: string) => { botView.choose(ctl.id, h === BOT); if (h !== BOT) ctl.chooseTarget(h); };
  // A thread sent to the agent that no agent is running to take: ClaxBot
  // offers to, where it is available to this viewer (`BotOffer`).
  const stranded = (t: Thread) => t.status === "open" && t.sent_to_agent && t.feedback_state?.state === "agent_ended";
  const offered = (t: Thread) => !!botView.agent?.live && !s.spectator && stranded(t);
  const always = (t: Thread) => { botView.choose(ctl.id, true); void sendToBot(ctl, [t.id]); };
  // With ClaxBot chosen here ("Always here", or the Send menu), this
  // viewer's own threads written since the view opened that end up with
  // no agent to take them go to ClaxBot without asking, once each.
  const opened = new Date().toISOString();
  const tried = new Set<string>();
  $effect(() => {
    if (!botView.chosen || !botView.agent?.live || !s.me) return;
    for (const t of s.threads) {
      if (tried.has(t.id) || t.created_at < opened || !stranded(t) || t.comments[0]?.author_public_id !== s.me.public_id) continue;
      tried.add(t.id);
      void sendToBot(ctl, [t.id]);
    }
  });
  // Rendered with the rest of the sidebar, in its first render, not each a
  // chunk of its own (Sidebar.svelte imports them when it mounts without
  // them: the extension's panel).
  const parts = { NewComment, WorkingStrip, AddressedGroup, SidebarViews, SelectionBar };
  const clip = async (t: Thread) => (t.clip_url ? (await import("../api-image")).apiImageSrc(t.clip_url) : null);
  // The page the cards are laid out for: the frame's page, kept while the
  // frame is between documents (`file` null from a load until the page
  // greets, the handshake's included), so no card folds or relabels and
  // back again as a page loads.
  // svelte-ignore state_referenced_locally
  let lastFile = s.file ?? s.startFile;
  const pageFile = $derived((lastFile = s.file ?? lastFile));
  const gate = $derived(commentGate(s));
  const off = $derived(commentsOff(s));
  const canWrite = $derived(!s.spectator && !off && gate === "allowed");
  const noReply = $derived(
    off
      ? `${COMMENTS_OFF}.`
      : gate === "forbidden"
        ? "You have view-only access to this page."
        : gate === "sign_in_required" || gate === "guest_name_required"
          ? true
          : undefined,
  );
  const showGatePrompt = $derived(!s.spectator && !off && (gate === "sign_in_required" || gate === "guest_name_required"));
</script>

{#snippet gatePrompt()}
  {#if gate === "sign_in_required"}
    <div class="gate-prompt" data-testid="comment-gate-signin">
      <p>Sign in to comment on this page</p>
      <a class="primary gate-signin" href={signInForHere()}>Sign in</a>
    </div>
  {:else if gate === "guest_name_required"}
    <div class="gate-prompt" data-testid="comment-gate-name">
      <p>Add your name to comment or reply</p>
      {#await import("./ViewerName.svelte") then { default: ViewerName }}
        <ViewerName setNotice={ctl.setNotice} onViewer={v => ctl.setMe(v)} />
      {/await}
    </div>
  {/if}
{/snippet}

{#snippet writers(tid: string | null)}
  <LiveWriters writers={writersIn(s.live?.layer ?? emptyLayer(), tid, s.live?.now ?? 0).map(w => ({ ...w, name: ctl.liveView?.nameOf(w.person_id) ?? "Viewer" }))} />
{/snippet}

{#snippet above(t: Thread, now: Date)}
  {#if offered(t)}
    {#await import("../bot/BotOffer.svelte") then { default: BotOffer }}<BotOffer onSend={() => void sendToBot(ctl, [t.id])} onAlways={() => always(t)} />{/await}
  {/if}
  {#if t.status === "open" && t.sent_to_agent && (s.me?.owner || s.me?.person)}<ThreadApproval {t} {now} />{/if}
{/snippet}

<DrawerChrome onClose={() => ctl.togglePanel()}>
<Sidebar threads={s.threads} resolved={s.resolved} selected={s.selected} fresh={s.fresh ?? null} onFresh={() => ctl.freshSeen()} file={pageFile} holds={f => ctl.holds(f, s)} me={s.me}
  versions={s.data.versions} shown={ctl.shown(s)} agent={s.data.artifact.owner_name || s.data.artifact.owner_harness || "agent"}
  working={s.working} commenting={s.commenting} {agents} people={s.data.artifact.participants?.people} reach={s.reach} onWant={() => ctl.wantReach()} mine={s.attention?.open_in ?? []}
  decided={s.decided} onSeen={t => ctl.look(t)} {clip}
  onSelect={t => ctl.selectThread(t)} onHover={t => ctl.hover(t)} onSend={(t, to) => (to === undefined ? go(() => [t.id], () => ctl.sendThread(t)) : sendTo(t, to))}
  onResolve={t => ctl.resolveThread(t)} onUndo={t => void ctl.undoResolve(t)} onReply={(t, body) => ctl.reply(t, body)}
  selection={s.selection} batchNote={s.batchNote} batchBusy={s.batchBusy} sendTo={target}
  onToggle={(t, shift, order) => ctl.toggleSelect(t, shift, order)} onClear={() => ctl.clearSelection()} onNote={v => ctl.setBatchNote(v)}
  compose={canWrite ? { version: ctl.shown(s), host: ctl } : undefined} gatePrompt={showGatePrompt ? gatePrompt : undefined}
  readOnly={!!s.spectator} {noReply} noResolve={gate !== "allowed" && s.data.artifact.may_resolve === false}
  noSend={(off || !canWrite) && s.data.artifact.may_resolve === false} live={s.spectator ? undefined : live}
  onSendSelection={() => go(() => s.selection.ids, () => ctl.sendSelection())} onSendUnsent={() => go(() => unsent(s.threads).map(t => t.id), () => ctl.sendUnsent())} onChoose={choose} {above} {parts}
  view={{ now: sidebarView.now, onChange: v => sidebarView.set(v), side: drawer.prefs.layout === "left" ? "left" : "right", pins: s.deleted ? null : pinsSwitch(s.pins, attachedThreads(s.threads, s.resolved, s.file).length, () => ctl.togglePins()) }} />
</DrawerChrome>
