// Whether a version carries packs, as its file list says: the artifact
// view's own check, kept apart from the packs' approval (pack-approval.ts),
// which loads only once there is something to ask the daemon about.

/** Whether a version's files carry a `packs/` directory. */
export function carriesPacks(files: Record<string, unknown> | undefined): boolean {
  return !!files && Object.keys(files).some(p => p.startsWith("packs/"));
}

/** One pack of a publish refused `tests_inconclusive` that may be published
 * anyway: its name, its hash, and the route that accepts it. */
export type Undecided = { pack: string; hash: string; path: string };
