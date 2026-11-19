<svelte:options css="injected" />

<script lang="ts">
  // Settings' parts on a hosted daemon (crates/clax-server/src/hosted.rs), for
  // a member (the owner or a person): this browser (who it is signed in
  // as, a one-use sign-in link for another device, sign out), the person's
  // devices (the Clax app signed in as them, which may manage the sharing
  // of their apps; listed and revoked), agent tokens for remote agents (made with the `claude mcp add` command and Codex's
  // config, shown this once; listed and revoked; each with its Queues control, the report queue access granted on
  // it, none until granted, set in the Create token form too), and pages shared by link
  // (anyone with the link may view, or comment once they give a name), each
  // marked Public when the public gallery lists it. Only the owner and a
  // page's maker share it; the daemon says so otherwise. Changing a link's
  // access here keeps its listing (the artifact's Share dialog sets it).
  // `parts` names the ones shown: Account shows this browser and the
  // devices, Agents & machines the agent tokens, Shared links the links.
  import { onMount } from "svelte";
  import { listArtifacts } from "../api";
  import * as api from "./api";
  import { holdReveal } from "../settings/first-data";
  import { forgetThenSignOut } from "./signout";
  import { refusal } from "../people/refusal";
  import QueueAccess from "./QueueAccess.svelte";
  import { fromAccess, NO_ACCESS, sameChoice, summary, toAccess, type QueueChoice } from "./queue-access";

  type Shown = "me" | "devices" | "tokens" | "links";
  let { me, parts = ["me", "devices", "tokens", "links"] }: { me: api.HostedMe; parts?: Shown[] } = $props();
  const has = (p: Shown) => parts.includes(p);
  const person = $derived(me.person);
  // A refusal shows in the part whose action it answers; a failed load at the end.
  type Part = "me" | "devices" | "tokens" | "links" | "load";
  let err = $state<{ at: Part; text: string } | null>(null);
  let link = $state<{ url: string; expires_at: string } | null>(null);
  let label = $state("");
  let minted = $state<api.NewAgentToken | null>(null);
  let tokens = $state<api.AgentToken[]>([]);
  let queues = $state<api.QueueChoiceRow[]>([]);
  let draft = $state<QueueChoice>(NO_ACCESS);
  let shared = $state<api.SharedLink[]>([]);
  let pages = $state<{ id: string; title: string }[]>([]);
  let pick = $state("");
  let pickAccess = $state<api.LinkAccess>("commenter");
  let copied = $state<string | null>(null);
  const msg = refusal;
  const ACCESS: Record<api.LinkAccess, string> = { viewer: "Can view", commenter: "Can comment" };
  // Listed by key, not by destructured entries: a destructuring `#each`
  // pulls a runtime helper into the chunk both entries load.
  const LEVELS = Object.keys(ACCESS) as api.LinkAccess[];

  async function load() {
    // The queues a token may be granted; without them the control says there is nothing to grant.
    if (has("tokens")) void api.myQueues().then(q => { queues = q.queues.map(x => ({ id: x.id, name: x.name })); }, () => { queues = []; });
    try {
      const [t, l, a] = await Promise.all([api.tokens(), api.links(), listArtifacts()]);
      tokens = t.tokens; shared = l.links; pages = a.map(x => ({ id: x.id, title: x.title }));
      if (!pick || shared.some(s => s.artifact_id === pick)) pick = pages.find(p => !shared.some(s => s.artifact_id === p.id))?.id ?? "";
    } catch (x) { err = { at: "load", text: msg(x) }; }
  }
  async function act(at: Part, fn: () => Promise<unknown>) {
    err = null;
    try { await fn(); await load(); } catch (x) { err = { at, text: msg(x) }; }
  }
  const copy = (what: string, text: string) => { void navigator.clipboard?.writeText(text).then(() => { copied = what; }, () => {}); };
  const makeLink = () => act("me", async () => { link = await api.signinLink(); });
  // Signed out, the browser goes to the sign-in page: nothing here is asked
  // again (it would be refused), and Sign out stays busy until the page is left.
  let leaving = $state(false);
  async function signOut() {
    if (leaving) return;
    leaving = true; err = null;
    try { await forgetThenSignOut(api.signOut); location.assign("/signin"); } catch (x) { err = { at: "me", text: msg(x) }; leaving = false; }
  }
  const mint = (e: Event) => {
    e.preventDefault();
    void act("tokens", async () => {
      minted = await api.mintToken(label.trim());
      label = "";
      const access = toAccess(draft);
      draft = NO_ACCESS;
      if (access) await api.grantQueues(minted.id, access);
    });
  };
  // The signed-in person's own grant on a token, and every other granter's.
  const mine = (g: api.Granter) => (person?.owner ? g.owner : g.public_id === person?.public_id);
  const ownChoice = (t: api.AgentToken) => fromAccess(t.grants?.raises.find(r => mine(r.granter))?.access ?? null);
  const others = (t: api.AgentToken) => (t.grants?.raises ?? []).filter(r => !mine(r.granter));
  const queueNames = $derived(Object.fromEntries(queues.map(q => [q.id, q.name])));
  // A change applies at once: the new grant, or none when nothing is chosen.
  const setQueues = (t: api.AgentToken, c: QueueChoice) => {
    const before = ownChoice(t);
    if (sameChoice(before, c)) return;
    const access = toAccess(c);
    void act("tokens", () => (access ? api.grantQueues(t.id, access) : api.ungrantQueues(t.id)));
  };
  const share = (e: Event) => { e.preventDefault(); if (pick) void act("links", () => api.setLink(pick, pickAccess)); };
  const minutes = (iso: string) => Math.max(0, Math.round((Date.parse(iso) - Date.now()) / 60000));
  const day = (iso: string | null) => (iso ? iso.slice(0, 10) : "never");
  const devices = $derived(tokens.filter(t => t.kind === "device"));
  const agentTokens = $derived(tokens.filter(t => t.kind !== "device"));
  const unshared = $derived(pages.filter(p => !shared.some(s => s.artifact_id === p.id)));
  // In Settings, the screen is shown once the panel's lists are in.
  const release = holdReveal();
  onMount(() => { void load().finally(release); });
</script>

{#if has("me")}
<section class="pcard hosted-me" aria-labelledby="hm-h">
  <h3 id="hm-h">This browser</h3>
  <div class="line"><span>Signed in as <strong>{person?.display_name ?? "an unnamed person"}</strong>{person?.owner ? " (the owner)" : ""}</span><span class="sp"></span>
    <button type="button" onclick={makeLink}>Sign in another device</button>
    <button type="button" class="ghost" onclick={signOut} disabled={leaving}>{leaving ? "Signing out…" : "Sign out"}</button></div>
  {#if link}
    <p class="lead">Open this link on the other device:</p>
    <div class="cmd"><code>{link.url}</code><button type="button" onclick={() => copy("link", link!.url)}>{copied === "link" ? "Copied" : "Copy"}</button></div>
    <p class="meta">One use; it works for {minutes(link.expires_at)} more minutes. Anyone holding it signs in as you, so send it only to yourself.</p>
  {/if}
  {#if err?.at === "me"}<p class="err" role="alert">{err.text}</p>{/if}
</section>
{/if}

{#snippet tokenLine(t: api.AgentToken, at: Part)}
  <div class="line tok"><span class="mname">{t.label}</span><span class="meta">made {day(t.created_at)} · last used {day(t.last_used_at)}{t.status !== "approved" ? ` · ${t.status}` : ""}</span><span class="sp"></span>
    {#if t.status === "approved"}<button type="button" class="ghost danger" aria-label="Revoke the token for {t.label}" onclick={() => act(at, () => api.revokeToken(t.id))}>Revoke</button>{/if}</div>
  {#if at === "tokens" && t.status === "approved"}
    <div class="tok-queues">
      <QueueAccess label={t.label} {queues} choice={ownChoice(t)} onchange={c => setQueues(t, c)} />
      {#each others(t) as r (r.version)}
        <div class="granted"><span class="meta">{r.granter.name} grants {summary(fromAccess(r.access), queueNames)}</span>
          <button type="button" class="ghost" aria-label="Remove {r.granter.name}'s queue access on {t.label}" onclick={() => act("tokens", () => api.ungrantQueues(t.id, r.granter.public_id ?? "owner"))}>Remove</button></div>
      {/each}
    </div>
  {/if}
{/snippet}

{#if has("devices") && devices.length}
  <section class="pcard hosted-devices" aria-labelledby="hd-h">
    <h3 id="hd-h">Devices</h3>
    <p class="note">The Clax app on your devices, signed in as you. Each holds an agent token of yours, with your rights, and may also change who can see or edit the pages you made{person?.owner ? " and, as the owner, any page on this site" : ""}, and whether anyone may comment on them.</p>
    {#each devices as t (t.id)}{@render tokenLine(t, "devices")}{/each}
    {#if err?.at === "devices"}<p class="err" role="alert">{err.text}</p>{/if}
  </section>
{/if}

{#if has("tokens")}
<section class="pcard hosted-tokens" aria-labelledby="ht-h">
  <h3 id="ht-h">Agent tokens</h3>
  <p class="note">An agent on any machine connects to this Clax as you, with your rights, by its token. Make one per machine. A token has no access to your report queues until you grant it under Queues; a change applies at its next call.</p>
  <form class="mint" onsubmit={mint}>
    <label class="field">Machine <input name="label" autocomplete="off" maxlength="64" placeholder="laptop" value={label} oninput={e => { label = e.currentTarget.value; }} /></label>
    <button class="primary" type="submit">Create token</button>
    <div class="mint-queues"><QueueAccess label="the new token" {queues} choice={draft} onchange={c => { draft = c; }} /></div>
  </form>
  {#if minted}
    <div class="minted" role="status">
      <p class="lead">Add it to Claude Code:</p>
      <div class="cmd"><code>{minted.claude_command}</code><button type="button" onclick={() => copy("claude", minted!.claude_command)}>{copied === "claude" ? "Copied" : "Copy"}</button></div>
      <p class="lead">Or to Codex, in <code>~/.codex/config.toml</code>:</p>
      <div class="cmd"><pre>{minted.codex_config}</pre><button type="button" onclick={() => copy("codex", minted!.codex_config)}>{copied === "codex" ? "Copied" : "Copy"}</button></div>
      {#if minted.grok_command}
        <p class="lead">Or to Grok Build:</p>
        <div class="cmd"><code>{minted.grok_command}</code><button type="button" onclick={() => copy("grok", minted!.grok_command!)}>{copied === "grok" ? "Copied" : "Copy"}</button></div>
      {/if}
      <p class="meta">The token is shown this once.</p>
    </div>
  {/if}
  {#each agentTokens as t (t.id)}{@render tokenLine(t, "tokens")}{/each}
  {#if err?.at === "tokens"}<p class="err" role="alert">{err.text}</p>{/if}
</section>
{/if}

{#if has("links")}
<section class="pcard hosted-links" aria-labelledby="hl-h">
  <h3 id="hl-h">Shared by link</h3>
  <p class="note">Anyone with a shared page's link sees it. To comment there they give a name and become a guest, whose comments reach your agents only once you approve them.</p>
  {#each shared as s (s.artifact_id)}
    <div class="line"><a class="mname" href={s.url}>{s.title}</a>{#if s.listed}<span class="meta pub">Public</span>{/if}<span class="sp"></span>
      <select aria-label="Who may do what on {s.title}" onchange={e => { const v = e.currentTarget.value; void act("links", () => api.setLink(s.artifact_id, v === "none" ? null : (v as api.LinkAccess))); }}>
        {#each LEVELS as v (v)}<option value={v} selected={v === s.access}>{ACCESS[v]}</option>{/each}
        <option value="none">Stop sharing</option>
      </select>
      <button type="button" class="ghost" onclick={() => copy(s.artifact_id, s.url)}>{copied === s.artifact_id ? "Copied" : "Copy link"}</button></div>
  {:else}
    <p class="none">No page is shared by link.</p>
  {/each}
  {#if unshared.length}
    <form class="share" onsubmit={share}>
      <select aria-label="Page to share" onchange={e => { pick = e.currentTarget.value; }}>
        {#each unshared as p (p.id)}<option value={p.id} selected={p.id === pick}>{p.title}</option>{/each}
      </select>
      <select aria-label="What its link allows" onchange={e => { pickAccess = e.currentTarget.value as api.LinkAccess; }}>
        {#each LEVELS as v (v)}<option value={v} selected={v === pickAccess}>{ACCESS[v]}</option>{/each}
      </select>
      <button type="submit">Share by link</button>
    </form>
  {/if}
  {#if err?.at === "links"}<p class="err" role="alert">{err.text}</p>{/if}
</section>
{/if}
{#if err?.at === "load"}<p class="err" role="alert">{err.text}</p>{/if}

<style>
  :global {
    .ppl .hosted-me .lead, .ppl .hosted-tokens .lead { margin: 10px 0 6px; font-size: 13.5px; }
    .ppl .hosted-devices .note, .ppl .hosted-tokens .note, .ppl .hosted-links .note { margin: 0 0 10px; }
    .ppl .cmd { display: flex; gap: 8px; align-items: stretch; min-width: 0; }
    .ppl .cmd code, .ppl .cmd pre { flex: 1; min-width: 0; margin: 0; padding: 8px 10px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg); font: 13px/1.4 var(--mono); overflow-wrap: anywhere; white-space: pre-wrap; user-select: all; }
    .ppl .hosted-me .meta, .ppl .minted .meta { display: block; margin: 8px 0 0; }
    .ppl .mint, .ppl .share { display: flex; flex-wrap: wrap; align-items: end; gap: 10px 12px; margin: 0 0 6px; }
    .ppl .mint .field { display: flex; flex-direction: column; gap: 4px; font-size: 12.5px; color: var(--muted); }
    .ppl .mint input { width: 220px; max-width: 100%; }
    .ppl .share { margin-top: 10px; padding-top: 10px; border-top: 1px dashed var(--border); }
    .ppl .tok + .tok, .ppl .tok-queues + .tok { border-top: 1px dashed var(--border); }
    .ppl .tok-queues { padding: 0 0 8px; }
    .ppl .tok-queues .granted { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-top: 4px; }
    .ppl .mint-queues { flex: 1 1 100%; }
    .ppl .hosted-links a.mname { color: var(--fg); }
    @media (max-width: 520px) {
      .ppl .cmd { flex-direction: column; }
      .ppl .cmd button { align-self: flex-start; }
      .ppl .share select { flex: 1 1 100%; }
    }
  }
</style>
