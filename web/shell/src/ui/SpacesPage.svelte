<svelte:options css="injected" />

<script lang="ts">
  // Shared Spaces page (`/spaces` and `/spaces/<sid>`), loaded lazily as its
  // own chunk from `gallery-working.ts`. Lists the caller's spaces, creates
  // new spaces, and on `/spaces/<sid>` lets space admins rename, update
  // description, manage members, and remove artifacts (or delete the space
  // without deleting its artifacts).
  import { onMount } from "svelte";
  import type { ShareAccess } from "../hosted/api";
  import * as api from "../spaces/api";
  import type { EventStream } from "../stream";
  import { reasonText } from "../trouble";
  import { ACCESS_LABEL, ACCESSES, parseLogin } from "./share-model";

  const p: { stream: EventStream; onready?: () => void } = $props();

  const sidFromPath = (pathname: string): string | null => {
    const m = /^\/spaces\/([^/]+)\/?$/.exec(pathname);
    return m ? decodeURIComponent(m[1]) : null;
  };

  let sid = $state<string | null>(sidFromPath(location.pathname));
  let spaces = $state<api.SpaceSummary[] | null>(null);
  let detail = $state<api.SpaceDetail | null>(null);
  let loadError = $state<string | null>(null);
  let error = $state<string | null>(null);
  let status = $state("");
  let busy = $state(false);

  // Create form
  let creating = $state(false);
  let newName = $state("");
  let newDesc = $state("");

  // Edit space form
  let editing = $state(false);
  let editName = $state("");
  let editDesc = $state("");

  // Add member form
  let memberInput = $state("");
  let memberAccess = $state<ShareAccess>("editor");

  const isAdmin = $derived(detail?.role === "admin");

  function openSpace(next: string | null) {
    sid = next;
    detail = null;
    error = null;
    status = "";
    editing = false;
    const href = next ? `/spaces/${encodeURIComponent(next)}` : "/spaces";
    if (location.pathname !== href) history.pushState(history.state, "", href);
    void load();
  }

  async function load() {
    loadError = null;
    if (sid) {
      document.title = "Space · Clax";
      try {
        detail = await api.getSpace(sid);
        document.title = `${detail.space.name} · Spaces · Clax`;
      } catch (e) {
        detail = null;
        loadError = `Could not load space: ${reasonText(e)}`;
      }
    } else {
      document.title = "Spaces · Clax";
      try {
        spaces = (await api.listSpaces()).spaces;
      } catch (e) {
        loadError = `Could not load spaces: ${reasonText(e)}`;
      }
    }
  }

  async function run(fn: () => Promise<unknown>, okMsg?: string): Promise<boolean> {
    if (busy) return false;
    busy = true;
    error = null;
    status = "";
    try {
      await fn();
      if (okMsg) status = okMsg;
      await load();
      return true;
    } catch (e) {
      error = reasonText(e);
      return false;
    } finally {
      busy = false;
    }
  }

  async function onCreate(e: Event) {
    e.preventDefault();
    const name = newName.trim();
    if (!name) { error = "Space name cannot be blank."; return; }
    let created: api.Space | null = null;
    if (await run(async () => { created = (await api.createSpace(name, newDesc.trim())).space; }, `Created ${name}.`)) {
      newName = "";
      newDesc = "";
      creating = false;
      if (created) openSpace((created as api.Space).id);
    }
  }

  function startEdit() {
    if (!detail) return;
    editName = detail.space.name;
    editDesc = detail.space.description;
    editing = true;
    error = null;
  }

  async function onSaveEdit(e: Event) {
    e.preventDefault();
    if (!sid) return;
    const name = editName.trim();
    if (!name) { error = "Space name cannot be blank."; return; }
    if (await run(() => api.updateSpace(sid!, { name, description: editDesc.trim() }), "Saved space.")) {
      editing = false;
    }
  }

  async function onDeleteSpace() {
    if (!detail || !sid) return;
    const n = detail.artifact_ids.length;
    const note = n ? `It holds ${n} artifact${n === 1 ? "" : "s"}; deleting the space revokes space-based access without deleting the artifacts.` : "This cannot be undone.";
    if (!confirm(`Delete space "${detail.space.name}"? ${note}`)) return;
    const id = sid;
    if (busy) return;
    busy = true;
    error = null;
    try {
      await api.deleteSpace(id);
      openSpace(null);
    } catch (e) {
      error = reasonText(e);
    } finally {
      busy = false;
    }
  }

  function parseMemberTarget(raw: string): { person: string } | { github_login: string } | null {
    const trimmed = raw.trim();
    if (!trimmed) return null;
    if (trimmed === "owner" || trimmed.startsWith("u_")) return { person: trimmed };
    const login = parseLogin(trimmed);
    return login ? { github_login: login } : null;
  }

  async function onAddMember(e: Event) {
    e.preventDefault();
    if (!sid) return;
    const target = parseMemberTarget(memberInput);
    if (!target) { error = "Enter a GitHub login (such as @octocat) or a person ID (u_…)."; return; }
    if (await run(() => api.setSpaceMember(sid!, target, memberAccess), "Updated member.")) {
      memberInput = "";
    }
  }

  async function onChangeRole(m: api.SpaceMember, access: ShareAccess) {
    if (!sid) return;
    const target = m.is_owner ? { person: "owner" } : { person: m.person_id };
    await run(() => api.setSpaceMember(sid!, target, access), `Set ${memberLabel(m)} to ${ACCESS_LABEL[access]}.`);
  }

  async function onRemoveMember(m: api.SpaceMember) {
    if (!sid) return;
    const pid = m.is_owner ? "owner" : m.person_id;
    await run(() => api.removeSpaceMember(sid!, pid), `Removed ${memberLabel(m)}.`);
  }

  async function onRemoveArtifact(aid: string) {
    if (!sid) return;
    await run(() => api.removeSpaceArtifact(sid!, aid), `Removed ${aid} from space.`);
  }

  function memberLabel(m: api.SpaceMember): string {
    return m.display_name ?? (m.github_login ? `@${m.github_login}` : m.is_owner ? "Owner" : m.person_id);
  }

  const count = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

  onMount(() => {
    const onPop = () => {
      sid = sidFromPath(location.pathname);
      detail = null;
      editing = false;
      void load();
    };
    addEventListener("popstate", onPop);
    void load().then(() => p.onready?.());
    const unwatch = p.stream.watch(["gallery"], e => {
      if (e.type === "ready" || e.type === "resync") void load();
    });
    return () => {
      removeEventListener("popstate", onPop);
      unwatch();
    };
  });
</script>

<section class="spacesp" aria-labelledby="spaces-h">
  {#if sid}
    <p class="crumb"><a href="/spaces" onclick={e => { e.preventDefault(); openSpace(null); }}>← All spaces</a></p>
    {#if detail}
      <header class="sh">
        <h2 id="spaces-h">{detail.space.name}</h2>
        <span class="role-badge">{ACCESS_LABEL[detail.role]}</span>
        <span class="sp"></span>
        <a class="ghost btn-link" href={`/?space=${encodeURIComponent(detail.space.id)}`}>View in gallery</a>
        {#if isAdmin && !editing}
          <button type="button" class="ghost" onclick={startEdit}>Edit</button>
          <button type="button" class="ghost danger" disabled={busy} onclick={() => void onDeleteSpace()}>Delete</button>
        {/if}
      </header>
      {#if detail.space.description && !editing}<p class="sdesc">{detail.space.description}</p>{/if}
      {#if editing}
        <form class="sform" onsubmit={onSaveEdit}>
          <label>Name <input name="name" maxlength="80" bind:value={editName} required /></label>
          <label>Description <input name="description" maxlength="300" bind:value={editDesc} /></label>
          <div class="factions">
            <button type="submit" class="primary" disabled={busy}>Save</button>
            <button type="button" class="ghost" onclick={() => { editing = false; }}>Cancel</button>
          </div>
        </form>
      {/if}
      {#if error}<p class="serr" role="alert">{error}</p>{/if}
      {#if status}<p class="sstat" role="status">{status}</p>{/if}

      <h3>Members <span class="sc">{detail.members.length}</span></h3>
      {#if isAdmin}
        <form class="madd" onsubmit={onAddMember} aria-label="Add space member">
          <input name="member" autocomplete="off" spellcheck="false" placeholder="@github-login or person ID" bind:value={memberInput} />
          <select aria-label="Role for new member" bind:value={memberAccess}>
            {#each ACCESSES as a (a)}<option value={a}>{ACCESS_LABEL[a]}</option>{/each}
          </select>
          <button type="submit" class="primary" disabled={busy || !memberInput.trim()}>Add</button>
        </form>
      {/if}
      <ul class="slist">
        {#each detail.members as m (m.person_id)}
          <li class="srow">
            <span class="who">
              <span class="nm">{memberLabel(m)}</span>
              {#if m.github_login}<span class="lg">@{m.github_login}</span>{/if}
              {#if m.is_owner}<span class="lg">Owner</span>{/if}
            </span>
            {#if isAdmin}
              <select aria-label={`Role for ${memberLabel(m)}`} disabled={busy} onchange={e => { void onChangeRole(m, e.currentTarget.value as ShareAccess); }}>
                {#each ACCESSES as a (a)}<option value={a} selected={a === m.access}>{ACCESS_LABEL[a]}</option>{/each}
              </select>
              <button type="button" class="ghost small" disabled={busy} onclick={() => void onRemoveMember(m)}>Remove</button>
            {:else}
              <span class="smeta">{ACCESS_LABEL[m.access]}</span>
            {/if}
          </li>
        {/each}
      </ul>

      <h3>Artifacts <span class="sc">{detail.artifact_ids.length}</span></h3>
      {#if detail.artifact_ids.length}
        <ul class="slist">
          {#each detail.artifact_ids as aid (aid)}
            <li class="srow">
              <a class="aid" href={`/a/${encodeURIComponent(aid)}`}>{aid}</a>
              {#if detail.role === "admin" || detail.role === "editor"}
                <button type="button" class="ghost small" disabled={busy} onclick={() => void onRemoveArtifact(aid)}>Remove</button>
              {/if}
            </li>
          {/each}
        </ul>
      {:else}
        <p class="snone">No artifacts in this space yet. Add one from its Share dialog or publish with <code>space_id</code>.</p>
      {/if}
    {:else if loadError}
      <p class="serr" role="alert">{loadError}</p>
    {:else}
      <p class="snone">Loading…</p>
    {/if}
  {:else}
    <header class="sh">
      <h2 id="spaces-h">Spaces</h2>
      {#if spaces}<span class="sc">{spaces.length}</span>{/if}
      <span class="sp"></span>
      {#if !creating}<button type="button" class="primary" onclick={() => { creating = true; error = null; }}>New space</button>{/if}
    </header>
    <p class="ssub">Artifacts placed in a space are shared automatically with every member and their agents at their space role.</p>
    {#if loadError || error}<p class="serr" role="alert">{error ?? loadError}</p>{/if}
    {#if status}<p class="sstat" role="status">{status}</p>{/if}
    {#if creating}
      <form class="sform" onsubmit={onCreate} aria-label="Create space">
        <label>Name <input name="name" maxlength="80" placeholder="Design Team" bind:value={newName} required /></label>
        <label>Description <input name="description" maxlength="300" placeholder="Optional description" bind:value={newDesc} /></label>
        <div class="factions">
          <button type="submit" class="primary" disabled={busy || !newName.trim()}>Create</button>
          <button type="button" class="ghost" onclick={() => { creating = false; }}>Cancel</button>
        </div>
      </form>
    {/if}
    {#if spaces && spaces.length}
      <ul class="slist">
        {#each spaces as sp (sp.id)}
          <li class="srow">
            <span class="who">
              <a class="nm" href={`/spaces/${encodeURIComponent(sp.id)}`} onclick={e => { e.preventDefault(); openSpace(sp.id); }}>{sp.name}</a>
              {#if sp.description}<span class="lg">{sp.description}</span>{/if}
            </span>
            <span class="smeta">{ACCESS_LABEL[sp.role]} · {count(sp.member_count, "member")} · <a href={`/?space=${encodeURIComponent(sp.id)}`}>{count(sp.artifact_count, "artifact")}</a></span>
          </li>
        {/each}
      </ul>
    {:else if spaces}
      <p class="snone">No spaces yet. Create one with New space.</p>
    {:else if !loadError}
      <p class="snone">Loading…</p>
    {/if}
  {/if}
</section>

<style>
  .spacesp { max-width: 880px; margin: 0 auto; min-width: 0; }
  .crumb { margin: 0 0 8px; font-size: 13px; }
  .crumb a { color: var(--muted); text-decoration: none; }
  .crumb a:hover { color: var(--fg); text-decoration: underline; }
  .sh { display: flex; align-items: center; gap: 8px 12px; flex-wrap: wrap; padding-bottom: 12px; border-bottom: 1px solid var(--border); }
  .sh h2 { margin: 0; font-size: 22px; line-height: 1.2; }
  .sc { color: var(--muted); font: 400 13px var(--mono); }
  .role-badge { font-size: 12px; color: var(--muted); border: 1px solid var(--border); border-radius: 999px; padding: 2px 8px; }
  .sp { flex: 1; }
  .btn-link { text-decoration: none; padding: 5px 10px; border-radius: var(--radius-sm); font-size: 13px; color: var(--fg); }
  .btn-link:hover { background: var(--hover); }
  .ssub, .sdesc { margin: 10px 0 0; color: var(--muted); font-size: 13.5px; }
  .serr { margin: 12px 0 0; color: var(--danger); font-size: 13px; }
  .sstat { margin: 8px 0; color: var(--muted); font-size: 13px; }
  h3 { margin: 22px 0 8px; font-size: 14px; font-weight: 600; display: flex; align-items: center; gap: 8px; }
  .sform { margin: 12px 0; padding: 12px 14px; border: 1px solid var(--border); border-radius: var(--radius-sm); display: grid; gap: 10px; }
  .sform label { display: grid; gap: 4px; font-size: 13px; color: var(--muted); }
  .sform input { width: 100%; box-sizing: border-box; }
  .factions { display: flex; gap: 8px; }
  .madd { display: flex; gap: 8px; flex-wrap: wrap; margin-bottom: 10px; }
  .madd input { flex: 1 1 220px; min-width: 0; }
  .slist { list-style: none; margin: 10px 0 0; padding: 0; border-top: 1px solid var(--border); }
  .srow { display: flex; align-items: center; gap: 10px 14px; padding: 10px 4px; border-bottom: 1px solid var(--border); flex-wrap: wrap; }
  .who { flex: 1 1 200px; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .nm { font-weight: 500; font-size: 14px; color: var(--fg); text-decoration: none; overflow-wrap: anywhere; }
  a.nm:hover { text-decoration: underline; }
  .lg { font-size: 12.5px; color: var(--muted); overflow-wrap: anywhere; }
  .smeta { color: var(--muted); font-size: 12.5px; white-space: nowrap; }
  .smeta a { color: inherit; text-decoration: underline; }
  .aid { flex: 1; font: 400 13px var(--mono); color: var(--fg); text-decoration: none; }
  .aid:hover { text-decoration: underline; }
  .small { min-height: 28px; padding: 2px 10px; font-size: 12.5px; }
  .danger:hover, .danger:focus-visible { color: var(--danger); }
  .snone { color: var(--muted); text-align: center; padding: 36px 0; font-size: 13.5px; }
</style>
