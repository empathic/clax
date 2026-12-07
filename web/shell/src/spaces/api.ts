// Shared Spaces REST API (`crates/clax-server/src/routes/spaces.rs`):
// imported only from lazy chunks (`SpacesPage.svelte`, `ShareDialog.svelte`)
// so eager gallery and artifact bundles pay zero bytes.
import type { ShareAccess } from "../hosted/api";
import { browserCall, Refused } from "../held";

export { Refused };

export type Space = {
  id: string;
  name: string;
  description: string;
  created_by: string | null;
  created_at: string;
  updated_at: string;
};

export type SpaceSummary = Space & {
  role: ShareAccess;
  member_count: number;
  artifact_count: number;
};

export type SpaceMember = {
  person_id: string;
  is_owner: boolean;
  display_name: string | null;
  github_login: string | null;
  access: ShareAccess;
  added_by: string | null;
  created_at: string;
};

export type SpaceDetail = {
  space: Space;
  role: ShareAccess;
  members: SpaceMember[];
  artifact_ids: string[];
};

const call = <T>(path: string, method = "GET", body?: unknown) =>
  browserCall<T>(path, method, method === "GET" || method === "DELETE" ? undefined : body ?? {});
const e = encodeURIComponent;

export const listSpaces = () => call<{ spaces: SpaceSummary[] }>("/api/spaces");

export const createSpace = (name: string, description = "") =>
  call<{ space: Space }>("/api/spaces", "POST", description ? { name, description } : { name });

export const getSpace = (sid: string) => call<SpaceDetail>(`/api/spaces/${e(sid)}`);

export const updateSpace = (sid: string, patch: { name?: string; description?: string }) =>
  call<{ space: Space }>(`/api/spaces/${e(sid)}`, "PATCH", patch);

export const deleteSpace = (sid: string) => call<unknown>(`/api/spaces/${e(sid)}`, "DELETE");

export const setSpaceMember = (
  sid: string,
  to: { person: string } | { github_login: string },
  access: ShareAccess,
) => call<{ member: SpaceMember }>(`/api/spaces/${e(sid)}/members`, "POST", { ...to, access });

export const removeSpaceMember = (sid: string, pid: string) =>
  call<unknown>(`/api/spaces/${e(sid)}/members/${e(pid)}`, "DELETE");

export const addSpaceArtifact = (sid: string, artifactId: string) =>
  call<{ space_id: string; artifact_id: string }>(`/api/spaces/${e(sid)}/artifacts`, "POST", {
    artifact_id: artifactId,
  });

export const removeSpaceArtifact = (sid: string, aid: string) =>
  call<unknown>(`/api/spaces/${e(sid)}/artifacts/${e(aid)}`, "DELETE");
