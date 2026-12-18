// Per-artifact version tag mutations for the lazy VersionPanel chunk.
// Sends the owner's bearer token when present and same-origin credentials.
import { getToken } from "../api";
import { ApiError, readJson, reasonText } from "../trouble";

type VersionTagsReply = { artifact_id: string; version: number; tags: string[]; changed: boolean };

async function call(path: string, method: "POST" | "DELETE", body?: unknown): Promise<string[]> {
  const headers: Record<string, string> = {};
  if (body !== undefined) headers["content-type"] = "application/json";
  const token = await getToken();
  if (token) headers.authorization = `Bearer ${token}`;
  const res = await readJson<VersionTagsReply>(await fetch(path, {
    method,
    credentials: "same-origin",
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  }));
  return res.tags;
}

/** Idempotently adds one tag to version `n` of artifact `aid`; returns the version's tags after. */
export function addVersionTag(aid: string, n: number, tag: string): Promise<string[]> {
  return call(`/api/artifacts/${encodeURIComponent(aid)}/versions/${n}/tags`, "POST", { tag });
}

/** Idempotently removes one tag from version `n` of artifact `aid`; returns the version's tags after. */
export function removeVersionTag(aid: string, n: number, tag: string): Promise<string[]> {
  return call(
    `/api/artifacts/${encodeURIComponent(aid)}/versions/${n}/tags/${encodeURIComponent(tag)}`,
    "DELETE",
  );
}

/** Clean user-facing copy for a refused version-tag mutation. */
export function versionTagError(err: unknown): string {
  if (err instanceof ApiError) {
    if (err.code === "invalid_tag") return "Tags must be 1–64 characters without slashes or control characters.";
    if (err.code === "too_many_tags") return "A version can hold at most 20 tags.";
    if (err.code === "not_permitted") return "You don’t have permission to edit tags on this page.";
  }
  return reasonText(err);
}
