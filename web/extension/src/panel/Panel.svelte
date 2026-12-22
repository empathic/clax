<script lang="ts">
  // The side panel (spec 2026-10-05 §6.4): the active tab's live page and
  // its threads in the shell's own sidebar, who is on the page beside its
  // agents (the shell's roster), the Comment switch, the owner's name (asked
  // for only while the owner has none; spec L6, §3.1), whether the worker's
  // stream is up, and the way to turn Clax off in the tab. Below the page's
  // threads, the threads of the site's other pages (each opened in place to
  // read and answer it there, the tab staying put), a status filter and a
  // search over both (remembered per site), moving a thread to another page,
  // and merging pages (spec §7.1, owner decision 2026-10-06). Every action
  // goes to the worker, which alone talks to the daemon. Everything shown
  // from the page or the daemon (titles, URLs, comments) is text, never
  // markup; a comment's body is read as Markdown (`shell/src/view/markdown.ts`)
  // into a closed set of elements whose strings are still text: its raw
  // HTML shows as text, an image as a link, and a link only to an absolute
  // http(s) or mailto address.
  // For the owner (the daemon takes the extension as the owner), three tabs
  // (spec 2026-10-06-agent-questions-and-inbox §9.6): **Page**, with the open
  // questions about the live page above its threads, **Inbox** with the
  // unread count, and **Sites**, every site's addresses to join and split,
  // whichever page the tab shows.
  import Sidebar from "../../../shell/src/ui/Sidebar.svelte";
  import type { Thread } from "../../../shell/src/threads";
  import { agentName } from "../../../shell/src/view/history-model";
  import { presenceMap, roster } from "../../../shell/src/view/presence-model";
  import { unsent } from "../../../shell/src/view/batch-model";
  import { type AskFirsts, firstsVia, ownTarget } from "../../../shell/src/view/send-menu";
  import { ownerOf } from "./adapt";
  import { sidebarSections } from "../../../shell/src/view/sidebar-model";
  import { type FarPage, type PanelState, type PanelToWorker, RETRYABLE, type SiteChoice, type SiteView, type Suggestion } from "../messages";
  import { asPages, pageOfRoute } from "./adapt";
  import Elsewhere from "./Elsewhere.svelte";
  import type { PanelLink } from "./link.svelte";
  import SiteTools from "./SiteTools.svelte";
  import MoveTo from "./MoveTo.svelte";
  import { type Shortcut, offHint, panelHint, readShortcut } from "../shortcut";
  import { DEFAULT_PREFS, type Prefs, loadPrefs, savePrefs } from "./prefs";
  import { FILTERS, type Filter, groups, matches, pageLabel } from "./site-model";

  type Step = { moved: number; remaining: number };
  type Ask = { t: "rule"; origin: string; pattern: string } | { t: "unrule"; origin: string; ruleId: string }
    | { t: "join"; origin: string; with: string } | { t: "split"; origin: string }
    | { t: "site-join"; origin: string; with: string } | { t: "site-split"; origin: string };
  type Link = {
    state: PanelState | null; up?: boolean; site?: SiteView | null; failures?: number; post(m: PanelToWorker): void; request?(m: Ask): Promise<Step>;
    clip?(threadId: string): Promise<string | null>;
    farPage?(threadId: string): Promise<FarPage | null>;
    firsts?(threadIds: string[]): Promise<(string | null)[] | null>;
    suggestion?: { origin: string; suggestion: Suggestion | null } | null; sites?: SiteChoice[] | null; sitesFailed?: { code: string; message: string } | null;
  } & Partial<Pick<PanelLink, "inbox" | "questions" | "ask" | "onItem" | "setBusy">>;
  type Area = Parameters<typeof loadPrefs>[0];
  const local = (): Area => { try { return chrome.storage.local; } catch { return undefined; } };
  /** Asks Chrome for the origins' permission, as the panel's click allows (none to ask for in tests). */
  const chromePermit = (origins: string[]): Promise<boolean> => {
    try { return chrome.permissions.request({ origins: origins.map(o => `${o}/*`) }).catch(() => false); } catch { return Promise.resolve(true); }
  };
  /** `shortcut`: the keyboard command's shortcut, which the panel names when Comment needs a grant. */
  let { link, now, store = local(), permit = chromePermit, shortcut = readShortcut() }: { link: Link; now?: Date; store?: Area; permit?(origins: string[]): Promise<boolean>; shortcut?: Promise<Shortcut> } = $props();
  let keys = $state<Shortcut>(null);
  $effect(() => { void shortcut.then(k => { keys = k; }); });
  const s = $derived(link.state);
  const site = $derived(link.site ?? null);
  let name = $state("");
  /** The agent the person picked in a Send button's menu, while it stays on the page. */
  let chosen = $state<string | null>(null);
  const agents = $derived(s?.participants?.agents ?? []);
  /** The owner (the extension is the owner's browser, unless the daemon said otherwise), as the shell's cards and menus take it. */
  const me = $derived(s?.viewer ? { ...s.viewer, created_at: "", owner: link.inbox?.owner !== false } : null);
  // Send goes to the agent picked while it is live, else the owner's own
  // most recent live agent (the owner's agents are the panel's own, its
  // viewer known or not); with only other people's live, Send opens the
  // menu (spec 2026-10-08 §10).
  const sendTo = $derived(agents.some(a => a.live && a.handle === chosen) ? chosen : ownTarget(agents, ownerOf(agents, me)));
  // The Send menu asks who approves first through the worker (the panel's
  // own origin is not the daemon's), while this panel is mounted.
  $effect(() => {
    const ask: AskFirsts = (_aid, ids) => link.firsts?.(ids) ?? Promise.resolve(null);
    firstsVia.ask = ask;
    return () => { if (firstsVia.ask === ask) firstsVia.ask = null; };
  });
  const sendHarness = $derived(agents.find(a => a.handle === sendTo)?.harness ?? null);
  const threads = $derived(s ? asPages(s.threads) : []);
  /** The tab's site, whose filter and collapsed groups are remembered. */
  const origin = $derived(site?.origin ?? s?.page?.origin ?? (s?.url ? new URL(s.url).origin : null));
  let prefs = $state<Prefs>({ ...DEFAULT_PREFS });
  let prefsFor: string | null = null;
  /** How often the person changed the prefs, so a late read of the kept ones does not undo a change. */
  let changes = 0;
  $effect(() => {
    const o = origin;
    if (!o || o === prefsFor) return;
    prefsFor = o;
    prefs = { ...DEFAULT_PREFS };
    const at = ++changes;
    // What the person changed meanwhile wins over what was kept.
    void loadPrefs(store, o).then(p => { if (prefsFor === o && changes === at) prefs = p; });
  });
  const setPrefs = (p: Prefs) => { changes++; prefs = p; if (origin) savePrefs(store, origin, p); };
  const setFilter = (filter: Filter) => setPrefs({ ...prefs, filter });
  const toggleGroup = (label: string, open: boolean) =>
    setPrefs({ ...prefs, collapsed: open ? prefs.collapsed.filter(c => c !== label) : [...prefs.collapsed.filter(c => c !== label), label] });
  let search = $state("");
  const here = $derived(s?.page?.artifact_id ?? null);
  /** The page's threads that pass the filter and the search, numbered as the pins are over all of them. */
  const shown = $derived(threads.filter(t => matches(t, prefs.filter, search, t.page_path ?? s?.page?.path)));
  const numbers = $derived(sidebarSections(threads, s?.resolved ?? {}, pageOfRoute(s?.route ?? null)).numbers);
  const far = $derived(groups(site, here, prefs.filter, search));
  const anyFar = $derived((site?.pages ?? []).some(p => p.page.artifact_id !== here && p.threads.length));
  const filtering = $derived(prefs.filter !== "all" || !!search.trim());
  /** Where a thread can be moved: the tab's page (unless it is there), and the site's other pages. */
  function targets(t: Thread): { url: string; label: string }[] {
    const out: { url: string; label: string }[] = [];
    if (s?.url && t.artifact_id !== here) out.push({ url: s.url, label: `This page (${new URL(s.url).pathname})` });
    for (const p of site?.pages ?? []) if (p.page.artifact_id !== t.artifact_id && p.page.artifact_id !== here) out.push({ url: p.page.page_url, label: pageLabel(p.page) });
    return out;
  }
  const move = (t: Thread, url: string) => link.post({ t: "move", threadId: t.id, pageUrl: url });
  /** The page's thread selected (on its pin or its card), which can be moved from here. */
  const picked = $derived(s?.threads.find(t => t.id === s.selected) ?? null);
  let movingPicked = $state(false);
  $effect(() => { if (!picked) movingPicked = false; });
  const ask = (m: Ask): Promise<Step> => link.request?.(m) ?? Promise.reject(new Error("Clax cannot do that here."));
  /** The origin Clax is on for in the tab, which the site's tools act for. */
  const tabOrigin = $derived(s?.enabled && s.url ? new URL(s.url).origin : null);
  /** Asked once per origin whose site is loaded and joins nothing: whether it may be the same app as another (spec §7.2). */
  let askedFor: string | null = null;
  $effect(() => {
    const o = tabOrigin;
    if (!o || !site || site.origin !== o || site.site?.joined || askedFor === o) return;
    askedFor = o;
    link.post({ t: "suggest" });
  });
  /** A thread of the site opens on any of its addresses: Chrome is asked for
   * the others under the click (no prompt for those it allows already). */
  function openThread(t: Thread): void {
    const others = (site?.site?.origins ?? []).map(o => o.origin).filter(o => o !== tabOrigin);
    const asked = others.length ? permit(others) : Promise.resolve(true);
    void asked.then(() => link.post({ t: "open-thread", threadId: t.id }));
  }
  /** A card's link to its thread (a daemon path): the worker opens it, bringing the tab that shows it to the front. */
  const daemonLink = (e: MouseEvent) => {
    const h = (e.target as Element).closest("a")?.getAttribute("href");
    if (h?.[0] === "/" && h[1] !== "/") { e.preventDefault(); link.post({ t: "open-url", url: h, pageUrl: s?.page?.page_url ?? null }); }
  };
  /** The clips last shown (at most CLIPS), asked of the worker once each while kept (the panel cannot fetch them). */
  const CLIPS = 20;
  const clips = new Map<string, Promise<string | null>>();
  function clip(t: Thread): Promise<string | null> {
    const key = `${t.id} ${t.clip_url}`;
    let p = clips.get(key);
    if (p) clips.delete(key);
    else {
      p = link.clip?.(t.id) ?? Promise.resolve(null);
      // A clip that did not come is asked for again next time.
      void p.then(u => { if (u === null && clips.get(key) === p) clips.delete(key); });
    }
    clips.set(key, p);
    for (const k of clips.keys()) { if (clips.size <= CLIPS) break; clips.delete(k); }
    return p;
  }
  /** The site's other pages whose threads are open in place, by artifact ID: their live agents and versions. */
  let farPages = $state<Record<string, FarPage>>({});
  /** When each page in `farPages` was read, and the pages whose read failed (Send says so, with Retry). */
  const farAt = new Map<string, number>();
  let farFailed = $state<Record<string, boolean>>({});
  /** How old a page's agents may be before hovering or focusing its open card reads them again. */
  const FAR_FRESH_MS = 30_000;
  /** The site's threads open in place, by ID, for the panel's life. */
  let unfolded = $state<string[]>([]);
  const unfold = (t: Thread) => {
    const aid = t.artifact_id;
    farAt.set(aid, Date.now());
    void (link.farPage?.(t.id) ?? Promise.resolve(null)).then(p => {
      if (p) { farPages = { ...farPages, [aid]: p }; farFailed = { ...farFailed, [aid]: false }; }
      else { farAt.delete(aid); farFailed = { ...farFailed, [aid]: true }; }
    });
  };
  /** An open card is about to be used (hovered or focused): its page's agents are read again when older than FAR_FRESH_MS. */
  const freshen = (t: Thread) => { if (Date.now() - (farAt.get(t.artifact_id) ?? 0) > FAR_FRESH_MS) unfold(t); };
  const toggleResolved = (t: Thread) => link.post({ t: t.status === "open" ? "resolve" : "reopen", threadId: t.id });
  const DRAFT_FIELDS = 'input[aria-label="Reply"], textarea, .name input, .qcard input[type="text"]';
  let rootEl = $state<HTMLElement | undefined>(undefined);
  const syncBusy = () => {
    const els = rootEl?.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>(DRAFT_FIELDS);
    link.setBusy?.(!!els && [...els].some(el => el.value.trim().length > 0));
  };
  const reply = (t: Thread, body: string) => { link.post({ t: "reply", threadId: t.id, body }); setTimeout(syncBusy, 0); };
  const suggestion = $derived(link.suggestion && link.suggestion.origin === tabOrigin ? link.suggestion.suggestion : null);
  const people = $derived(roster(s?.participants?.people ?? [], s?.presence ?? []));
  const viewUrl = $derived(s?.page && /^https?:\/\//.test(s.page.url) ? s.page.url : null);
  /** "Open in Clax": the worker opens the page's view through a login link, so the tab is the owner's browser there.
   * A button, not a link: a link's middle-click, modifier click or "Open in new tab" would follow its plain
   * address past the login link. */
  const openInClax = () => {
    if (!viewUrl) return;
    const u = new URL(viewUrl);
    link.post({ t: "open-clax", path: u.pathname + u.search });
  };
  /** The batch send's bound (spec §8). */
  const BATCH = 20;
  /** How the panel words a failure code: text, and a command to run with its copy button. */
  type Help = { before: string; command?: string; after?: string };
  const help = $derived(new Map<string, Help>([
    ["host_missing", { before: "Clax is not set up for Chrome yet. Run", command: "clax init", after: "(or /clax:extension in Claude Code), then click Retry." }],
    ["daemon_unavailable", { before: "Clax could not start. See ~/.clax/logs/daemon.log, then click Retry." }],
    ["pairing_declined", { before: "Pairing was declined in your browser. Click Retry to ask again." }],
    ["pairing_expired", { before: "The pairing confirmation expired. Click Retry to try again." }],    ["no_capture_permission", { before: panelHint(keys) }],
  ]));
  const shownHelp = $derived(s?.error ? (help.get(s.error.code) ?? { before: s.error.message }) : null);
  /** The failure the person dismissed, by code, message and how many
   * actions had failed: hidden until another comes, or an action fails again. */
  let dismissed = $state<string | null>(null);
  const errorKey = $derived(s?.error ? `${s.error.code}\n${s.error.message}\n${link.failures ?? 0}` : null);
  let copied = $state(false);
  function copy(text: string): void {
    void navigator.clipboard?.writeText(text).then(() => { copied = true; }, () => {});
  }
  const routeOf = (t: Thread) => t.anchor.route ?? null;
  function select(t: Thread): void {
    // A card on another route: the tab goes there first, and the overlay pins it once it re-resolves.
    if (s?.page && routeOf(t) !== s.route) link.post({ t: "navigate", route: routeOf(t), artifactId: s.page.artifact_id });
    link.post({ t: "select", threadId: t.id });
  }
  /** The name last sent, so leaving the field after Enter does not send it again. */
  let saved = "";
  function saveName(): void {
    const v = name.trim();
    if (v && v !== saved) { saved = v; link.post({ t: "set-name", name: v }); }
    setTimeout(syncBusy, 0);
  }
  // A failure after a save lets the same name be sent again.
  $effect(() => { if (s?.error) saved = ""; });
  /** The owner's tabs: shown once the daemon took the extension as the owner. */
  const owner = $derived(!!link.inbox?.owner && !!link.questions);
  // The Page view's question block loads with the first question about the
  // tab's page (the panel's first paint carries none of it), and stays, so
  // a card leaving with focus can hand it on.
  let asked = $state(false);
  $effect(() => { if (!asked && s?.page && link.questions?.byArtifact(s.page.artifact_id).length) asked = true; });
  const TABS = ["page", "inbox", "sites"] as const;
  let tab = $state<(typeof TABS)[number]>("page");
  $effect(() => () => link.setBusy?.(false));
  $effect(() => {
    void s?.threads;
    void s?.viewer?.display_name;
    void tab;
    syncBusy();
  });
  const inboxTab = $derived(owner && tab === "inbox");
  const sitesTab = $derived(owner && tab === "sites");
  const pageTab = $derived(!inboxTab && !sitesTab);
  const unreadCount = $derived(link.inbox?.unread ?? 0);
  /** The tab's own site's origins: the Sites tab lists the sites again when they change. */
  const siteOrigins = $derived((site?.site?.origins ?? []).map(o => o.origin).join(" "));
  // Arrows move between the tabs, as a tab list's do.
  function tabKey(e: KeyboardEvent): void {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight" && e.key !== "Home" && e.key !== "End") return;
    e.preventDefault();
    const i = TABS.indexOf(tab);
    tab = TABS[e.key === "Home" ? 0 : e.key === "End" ? TABS.length - 1 : (i + (e.key === "ArrowRight" ? 1 : TABS.length - 1)) % TABS.length];
    queueMicrotask(() => document.getElementById(`ptab-${tab}`)?.focus());
  }
</script>

<main class="panel" bind:this={rootEl} oninput={syncBusy} onchange={syncBusy}>
  {#if !s}
    <p class="hint">Connecting to Clax…</p>
  {:else}
    <header class="head">
      <div class="title">
        <h1>{s.page?.title || "Clax"}</h1>
        {#if s.page}{@const address = s.page.page_url + (s.route ?? "")}<p class="url" title={address}>{address}</p>{/if}
      </div>
      {#if s.enabled}
        <button type="button" class="comment" class:on={s.commentMode} aria-pressed={s.commentMode}
          onclick={() => link.post({ t: "comment-mode", on: !s.commentMode })}>Comment</button>
      {/if}
    </header>
    {#if s.page && (people.length || agents.length)}
      <div class="who">{#await import("../../../shell/src/ui/Roster.svelte") then { default: Roster }}<Roster {people} {agents} working={s.working} me={s.viewer?.public_id ?? null} max={5} presence={presenceMap(s.presence ?? [])} />{/await}</div>
    {/if}
    {#if owner}
      <div class="tabs" role="tablist" aria-label="Side panel">
        <button type="button" role="tab" id="ptab-page" aria-selected={pageTab} aria-controls="ptab-page-panel" tabindex={pageTab ? 0 : -1}
          onclick={() => (tab = "page")} onkeydown={tabKey}>Page</button>
        <button type="button" role="tab" id="ptab-inbox" aria-selected={inboxTab} aria-controls="ptab-inbox-panel" tabindex={inboxTab ? 0 : -1}
          aria-label={unreadCount ? `Inbox, ${unreadCount} unread` : "Inbox"} onclick={() => (tab = "inbox")} onkeydown={tabKey}>Inbox{#if unreadCount}<span class="count" aria-hidden="true">{unreadCount}</span>{/if}</button>
        <button type="button" role="tab" id="ptab-sites" aria-selected={sitesTab} aria-controls="ptab-sites-panel" tabindex={sitesTab ? 0 : -1}
          onclick={() => (tab = "sites")} onkeydown={tabKey}>Sites</button>
      </div>
    {/if}
    {#if link.up === false}
      <p class="notice quiet" role="status">Reconnecting to Clax. What this shows may be out of date.</p>
    {/if}
    {#if s.reloadState === "reloading"}
      <p class="notice quiet" role="status">Reloading page…</p>
    {:else if s.reloadState === "deferred"}
      <div class="notice quiet" role="status">
        <p>Page updated. Waiting until you finish.</p>
        <button type="button" class="ghost" onclick={() => link.post({ t: "reload-now" })}>Reload now</button>
      </div>
    {/if}
    {#if s.error && shownHelp && errorKey !== dismissed}
      <div class="notice" role="alert">
        <p>{shownHelp.before}{#if shownHelp.command}{" "}<code>{shownHelp.command}</code>{" "}{shownHelp.after ?? ""}{/if}</p>
        {#if shownHelp.command}
          {@const command = shownHelp.command}
          <button type="button" class="ghost" onclick={() => copy(command)}>{copied ? "Copied" : "Copy"}</button>
        {/if}
        {#if s.error.code === "confirm_pairing"}
          <button type="button" onclick={() => link.post({ t: "confirm-pairing" })}>Confirm in Clax</button>
        {:else if RETRYABLE.has(s.error.code)}
          <button type="button" onclick={() => link.post({ t: "retry" })}>Retry</button>
        {:else}
          <button type="button" class="ghost" onclick={() => (dismissed = errorKey)}>Dismiss</button>
        {/if}
      </div>
    {/if}
    {#if inboxTab && link.questions && link.ask && link.onItem && link.inbox}
      <div class="tabpanel" role="tabpanel" id="ptab-inbox-panel" aria-labelledby="ptab-inbox">
        <!-- Loaded when first opened: the panel's first paint carries none of it. -->
        {#await import("./InboxTab.svelte") then { default: InboxTab }}
          <InboxTab link={{ inbox: link.inbox, questions: link.questions, ask: m => link.ask!(m), post: m => link.post(m), onItem: f => link.onItem!(f) }} {now} />
        {/await}
      </div>
    {:else if sitesTab}
      <div class="tabpanel" role="tabpanel" id="ptab-sites-panel" aria-labelledby="ptab-sites">
        <!-- Whichever page the tab shows; loaded when first opened. -->
        {#await import("./SitesTab.svelte") then { default: SitesTab }}
          <SitesTab sites={link.sites ?? null} failed={link.sitesFailed ?? null} {siteOrigins} request={ask} {permit} list={() => link.post({ t: "list-sites" })} />
        {/await}
      </div>
    {:else}
    <!-- The Page view: for the owner, the open questions about the live page come first. -->
    <div class="tabpanel" role={owner ? "tabpanel" : undefined} id="ptab-page-panel" aria-labelledby={owner ? "ptab-page" : undefined}>
    {#if s.enabled && s.page && owner && link.questions && asked}
      <!-- No thread card here shows its questions: a question in a thread is a card, whose thread link the worker opens. -->
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div class="questions" onclick={daemonLink}>{#await import("./PageQuestions.svelte") then { default: PageQuestions }}<PageQuestions aid={s.page.artifact_id} feed={link.questions} {now} />{/await}</div>
    {/if}
    {#if s.viewer && !s.viewer.display_name}
      <label class="name"><span>Your name</span>
        <input aria-label="Your name" maxlength="60" autocomplete="name" placeholder="How others see you" value={name}
          oninput={e => (name = e.currentTarget.value)} onkeydown={e => { if (e.key === "Enter") saveName(); }} onblur={saveName} />
      </label>
    {/if}
    {#if tabOrigin && site && suggestion}
      {#key tabOrigin}
        <SiteTools {site} origin={tabOrigin} {suggestion} sites={null} request={ask} {permit} banner
          answer={(w, a) => link.post({ t: "answer", with: w, answer: a })} list={() => {}} />
      {/key}
    {/if}
    {#if !s.enabled}
      <p class="hint">{offHint(keys)}</p>
    {:else}
      {#if s.page || anyFar}
        <div class="tools">
          <div class="seg" role="group" aria-label="Show threads">
            {#each FILTERS as f (f.value)}
              <button type="button" aria-pressed={prefs.filter === f.value} onclick={() => setFilter(f.value)}>{f.label}</button>
            {/each}
          </div>
          <input type="search" aria-label="Search comments" placeholder="Search text, people or paths" value={search} oninput={e => (search = e.currentTarget.value)} />
        </div>
      {/if}
      {#if anyFar}<h2 class="sect">This page</h2>{/if}
    {/if}
    {#if !s.enabled}
      <!-- told above -->
    {:else if s.page}
      {#if picked}
        <div class="picked">
          {#if movingPicked}
            <MoveTo targets={targets(picked)} onMove={url => { movingPicked = false; move(picked, url); }} onCancel={() => (movingPicked = false)} />
          {:else}
            <button type="button" class="ghost" onclick={() => (movingPicked = true)}>Move the selected thread to another page…</button>
          {/if}
        </div>
      {/if}
      {#if filtering && !shown.length}<p class="hint">Nothing on this page matches.</p>{:else}
      <div class="threads">
        <Sidebar
          threads={shown} {numbers} resolved={s.resolved} selected={s.selected} file={pageOfRoute(s.route)} {now}
          versions={s.versions} shown={s.page.current_version} agent={agentName(sendHarness)} {me}
          working={s.working} {agents} {sendTo} commenting={s.commentMode}
          onSelect={select}
          onSend={(t, to) => link.post({ t: "send", threadId: t.id, to: to === undefined ? sendTo : to })}
          onSendUnsent={() => link.post({ t: "send-batch", threadIds: unsent(s.threads).slice(0, BATCH).map(t => t.id), note: null, to: sendTo })}
          onChoose={h => (chosen = h)}
          onResolve={toggleResolved} onReply={reply} {clip}
          onSeen={t => link.post({ t: "looked", threadIds: [t.id] })} />
      </div>
      {/if}
    {:else}
      <p class="hint">No comments on this page yet. Press Comment, then click what you want to comment on.</p>
    {/if}
    {#if s.enabled && anyFar}
      <Elsewhere groups={far} resolved={s.resolved} selected={s.selected} collapsed={prefs.collapsed} {now} {targets}
        {me} {clip} pages={farPages} failed={farFailed} {chosen} {unfolded} onFreshen={freshen}
        onFold={(id, o) => (unfolded = o ? [...unfolded, id] : unfolded.filter(x => x !== id))}
        onToggle={toggleGroup} onOpen={openThread} onUnfold={unfold} onMove={move} onReply={reply} onResolve={toggleResolved}
        onSend={(t, to) => link.post({ t: "send", threadId: t.id, to })} onChoose={h => (chosen = h)}
        onSeen={t => link.post({ t: "looked", threadIds: [t.id] })} />
    {/if}
    {#if s.enabled && site}
      <!-- A run belongs to its site: another site's panel starts afresh, and the run stops.
           Merging is rare and folded away, so its code is a chunk of its own. -->
      {#key site.origin}{#await import("./Merge.svelte") then { default: Merge }}<Merge {site} request={ask} />{/await}{/key}
    {/if}
    {#if tabOrigin && site}
      {#key tabOrigin}
        <SiteTools {site} origin={tabOrigin} suggestion={null} sites={link.sites ?? null} request={ask} {permit}
          answer={(w, a) => link.post({ t: "answer", with: w, answer: a })} list={() => link.post({ t: "list-sites" })} />
      {/key}
    {/if}
    {#if s.enabled}
      <footer class="foot">
        <label class="auto-reload">
          <input type="checkbox" checked={s.autoReload ?? true}
            onchange={e => link.post({ t: "auto-reload", on: e.currentTarget.checked })} />
          Auto-reload on changes
        </label>
        {#if viewUrl}<button type="button" class="open" onclick={openInClax}>Open in Clax</button>{/if}
        {#if s.tabId !== null}
          {@const tabId = s.tabId}
          <button type="button" class="ghost" onclick={() => link.post({ t: "turn-off", tabId })}>Turn off in this tab</button>
        {/if}
      </footer>
    {/if}
    </div>
    {/if}
  {/if}
</main>

<style>
  :global(body) { margin: 0; background: var(--bg); color: var(--fg); }
  .panel { display: flex; flex-direction: column; min-height: 100vh; background: var(--bg); color: var(--fg); font: 14px/1.45 var(--font); }
  .head { display: flex; gap: 10px; align-items: flex-start; padding: 12px var(--gutter); border-bottom: 1px solid var(--border); background: var(--card); }
  .title { flex: 1; min-width: 0; }
  h1 { margin: 0; font-size: 15px; font-weight: 600; overflow-wrap: anywhere; }
  .url { margin: 2px 0 0; color: var(--muted); font: 12px/1.4 var(--mono); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .comment.on { background: var(--you); border-color: var(--you); color: var(--on-you); }
  .who { padding: 8px var(--gutter); border-bottom: 1px solid var(--border); }
  .notice, .hint, .name { margin: 12px var(--gutter) 0; }
  .notice { display: flex; gap: 10px; align-items: center; padding: 10px 12px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--danger-tint); color: var(--fg); }
  .notice p { flex: 1; margin: 0; overflow-wrap: anywhere; }
  .notice code { font: 12.5px var(--mono); padding: 1px 5px; border-radius: var(--radius-xs); background: var(--card); border: 1px solid var(--border); white-space: nowrap; }
  .notice.quiet { background: var(--hover); color: var(--muted); font-size: 13px; }
  .hint { color: var(--muted); }
  .name { display: grid; gap: 4px; font-size: 13px; color: var(--muted); }
  .name input { width: 100%; box-sizing: border-box; }
  /* The shell's sidebar box is a fixed-width column beside the stage, and
     covers the stage on a narrow screen; in the panel it is the page's flow. */
  .threads :global(.sidebar) { position: static; width: auto; overflow: visible; border-left: 0; z-index: auto; padding: 12px var(--gutter) 18px; }
  .tools { display: grid; gap: 8px; padding: 12px var(--gutter) 0; }
  .seg { display: flex; border: 1px solid var(--border-strong); border-radius: var(--radius-sm); overflow: hidden; }
  .seg button { flex: 1; min-width: 0; min-height: 28px; padding: 4px 6px; border: 0; border-radius: 0; background: var(--card); color: var(--muted); font-size: 12.5px; }
  .seg button + button { border-left: 1px solid var(--border); }
  .seg button[aria-pressed="true"] { background: var(--fg); color: var(--bg); }
  .seg button[aria-pressed="true"]:not(:disabled):hover { background: var(--primary-hover); }
  .tools input { width: 100%; min-width: 0; font-size: 13px; }
  .sect { margin: 14px var(--gutter) 0; font: 600 12px/1.2 var(--font); color: var(--muted); text-transform: uppercase; letter-spacing: .04em; }
  .picked { margin: 10px var(--gutter) 0; }
  .picked > button { width: 100%; min-height: 28px; font-size: 12.5px; color: var(--muted); border: 1px dashed var(--border-hover); }
  .foot { margin-top: auto; display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: 8px; padding: 10px var(--gutter); border-top: 1px solid var(--border); font-size: 13px; }
  .auto-reload { flex: 1 0 100%; display: flex; align-items: center; gap: 6px; color: var(--muted); cursor: pointer; }
  .auto-reload input { margin: 0; }
  .foot button { margin-left: auto; }
  .foot .open { margin-left: 0; padding: 0; color: var(--agent-ink); border: 0; background: none; font: inherit; text-decoration: underline; cursor: pointer; }
  .tabs { display: flex; gap: 2px; padding: 0 var(--gutter); border-bottom: 1px solid var(--border); background: var(--card); }
  .tabs button { flex: none; min-height: 34px; padding: 0 10px; gap: 6px; border: 0; border-bottom: 2px solid transparent; border-radius: 0; background: none; color: var(--muted); font-weight: 500; }
  .tabs button[aria-selected="true"] { color: var(--fg); border-bottom-color: var(--fg); }
  .tabs button:not(:disabled):hover { background: var(--hover); }
  .tabs .count { min-width: 18px; padding: 0 5px; border-radius: 999px; background: var(--you); color: var(--on-you); font: 600 11px/18px var(--font); text-align: center; font-variant-numeric: tabular-nums; }
  .tabpanel { flex: 1; display: flex; flex-direction: column; min-width: 0; }
  .questions { padding: 12px var(--gutter) 0; }
  .questions :global(.side-q) { margin-bottom: 0; }
  .questions:has(> :global(.side-q[hidden])), .questions:empty { display: none; }
</style>
