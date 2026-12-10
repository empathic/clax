import type { Anchor } from "../../../bridge/src/protocol";

export const COMMENT_DRAFTS_KEY = "clax.commentDrafts.v1";
export const MAX_DRAFT_ENTRIES = 100;
export const MAX_DRAFT_CHARS = 16_000;
export const DRAFT_TTL_MS = 14 * 86_400_000;

type Entry = { t: string; at: number };
type StoreMap = Record<string, Entry>;

const fallback = new Map<string, Entry>();

function defaultStorage(): Storage | null {
  try { return typeof localStorage === "undefined" ? null : localStorage; } catch { return null; }
}

function stripHash(url: string): string {
  const i = url.indexOf("#");
  return i < 0 ? url : url.slice(0, i);
}

/** Stable, collision-free key for an anchor. Includes quote for element/range
 * so distinct elements sharing a CSS path do not collide. */
export function anchorDraftKey(anchor: Anchor | null | undefined): string {
  if (!anchor) return "none";
  if (anchor.kind === "custom") return `custom:${anchor.file}:${anchor.custom_name ?? ""}`;
  if (anchor.kind === "area") return `area:${anchor.file}:${anchor.selector ?? ""}`;
  if (anchor.kind === "artifact") return `whole:${anchor.file}`;
  return `${anchor.kind}:${anchor.file}:${anchor.selector ?? ""}:${(anchor.quote ?? "").slice(0, 120)}`;
}

export const replyDraftKey = (artifactId: string, threadId: string): string => `reply:${artifactId}:${threadId}`;
export const wholeDraftKey = (artifactId: string): string => `whole:${artifactId}`;
export const composerDraftKey = (artifactId: string, anchor: Anchor): string => `composer:${artifactId}:${anchorDraftKey(anchor)}`;
export const extComposerDraftKey = (pageUrl: string, anchor: Anchor): string => `composer:ext:${stripHash(pageUrl)}:${anchorDraftKey(anchor)}`;

function readAll(storage: Storage | null, now?: number): { map: StoreMap; pruned: boolean } | null {
  if (!storage) return null;
  let raw: string | null;
  try { raw = storage.getItem(COMMENT_DRAFTS_KEY); } catch { return null; }
  if (!raw) return { map: {}, pruned: false };
  let parsed: unknown;
  try { parsed = JSON.parse(raw); } catch { return { map: {}, pruned: true }; }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return { map: {}, pruned: true };
  const map: StoreMap = {};
  let pruned = false;
  for (const [k, v] of Object.entries(parsed)) {
    const e = v as Partial<Entry> | null;
    if (e && typeof e.t === "string" && e.t.trim() && typeof e.at === "number" && Number.isFinite(e.at) && (now === undefined || now - e.at <= DRAFT_TTL_MS)) {
      map[k] = { t: e.t, at: e.at };
    } else {
      pruned = true;
    }
  }
  return { map, pruned };
}

function capEntries(map: StoreMap, max: number, keep?: string): StoreMap {
  const entries = Object.entries(map);
  if (entries.length <= max) return map;
  entries.sort((a, b) => (a[1].at - b[1].at) || (a[0] === keep ? 1 : b[0] === keep ? -1 : 0));
  return Object.fromEntries(entries.slice(entries.length - max));
}

function writeAll(storage: Storage, map: StoreMap, keep?: string): boolean {
  const keys = Object.keys(map);
  try {
    if (!keys.length) storage.removeItem(COMMENT_DRAFTS_KEY);
    else storage.setItem(COMMENT_DRAFTS_KEY, JSON.stringify(map));
    return true;
  } catch {
    if (keys.length <= 1) return false;
    const trimmed = capEntries(map, Math.floor(keys.length / 2), keep);
    try {
      storage.setItem(COMMENT_DRAFTS_KEY, JSON.stringify(trimmed));
      return true;
    } catch {
      return false;
    }
  }
}

function saveFallback(key: string, entry: Entry, now: number): void {
  for (const [k, v] of fallback) if (now - v.at > DRAFT_TTL_MS) fallback.delete(k);
  fallback.set(key, entry);
  if (fallback.size > MAX_DRAFT_ENTRIES) {
    const sorted = [...fallback.entries()].sort((a, b) => (a[1].at - b[1].at) || (a[0] === key ? 1 : b[0] === key ? -1 : 0));
    for (const [k] of sorted.slice(0, fallback.size - MAX_DRAFT_ENTRIES)) fallback.delete(k);
  }
}

export function loadCommentDraft(key: string, now = Date.now(), storage: Storage | null | undefined = undefined): string {
  const fb = fallback.get(key);
  if (fb) {
    if (now - fb.at <= DRAFT_TTL_MS) return fb.t;
    fallback.delete(key);
  }
  const s = storage === undefined ? defaultStorage() : storage;
  const res = readAll(s, now);
  if (!res) return "";
  if (res.pruned && s) writeAll(s, res.map);
  return res.map[key]?.t ?? "";
}

export function saveCommentDraft(key: string, text: string, now = Date.now(), storage: Storage | null | undefined = undefined): void {
  if (!text.trim()) { clearCommentDraft(key, storage); return; }
  const entry: Entry = { t: text.length > MAX_DRAFT_CHARS ? text.slice(0, MAX_DRAFT_CHARS) : text, at: now };
  const s = storage === undefined ? defaultStorage() : storage;
  const res = readAll(s, now);
  if (res && s) {
    res.map[key] = entry;
    const capped = capEntries(res.map, MAX_DRAFT_ENTRIES, key);
    if (writeAll(s, capped, key)) { fallback.delete(key); return; }
  }
  saveFallback(key, entry, now);
}

export function clearCommentDraft(key: string, storage: Storage | null | undefined = undefined): void {
  fallback.delete(key);
  const s = storage === undefined ? defaultStorage() : storage;
  const res = readAll(s);
  if (!res || !s || !Object.hasOwn(res.map, key)) return;
  delete res.map[key];
  writeAll(s, res.map);
}

export function moveCommentDraft(fromKey: string, toKey: string, now = Date.now(), storage: Storage | null | undefined = undefined): void {
  if (fromKey === toKey) return;
  const saved = loadCommentDraft(fromKey, now, storage);
  clearCommentDraft(fromKey, storage);
  if (saved.trim()) saveCommentDraft(toKey, saved, now, storage);
}

export function forgetCommentDrafts(storage: Storage | null | undefined = undefined): void {
  fallback.clear();
  const s = storage === undefined ? defaultStorage() : storage;
  try { s?.removeItem(COMMENT_DRAFTS_KEY); } catch { /* ignore */ }
}
