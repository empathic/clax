// Pure version-tag filter and chip model for the lazy VersionPanel chunk,
// matching Changeling's label filter contract (`dashFilter.ts` + `LabelChip`):
// include and exclude values, `No tags` for untagged versions, live counts,
// removable filter chips, and deterministic theme-token chip colours.
// Pure: no DOM.

/** Clax's nine chromatic tag palette keys (theme.css `--tag-*-bg/fg/bd`). */
export const VERSION_TAG_COLOURS = [
  "red",
  "orange",
  "yellow",
  "green",
  "teal",
  "blue",
  "purple",
  "pink",
  "brown",
] as const;

export type VersionTagColour = (typeof VERSION_TAG_COLOURS)[number];

/** Virtual tag value representing a version with no tags (`No tags`). */
export const NO_TAG = "no:tag";
export const NO_TAG_LABEL = "No tags";

/** How a tag value stands in a filter: included, excluded, or neither. */
export type TagChoice = "in" | "out" | null;

/** Normalized version-tag filter: folded (trimmed, lowercased), deduplicated,
 * sorted, and mutually exclusive (`exclude` wins if a value appears in both). */
export type VersionTagFilter = {
  readonly include: readonly string[];
  readonly exclude: readonly string[];
};

export const NO_VERSION_TAG_FILTER: VersionTagFilter = Object.freeze({
  include: Object.freeze([]),
  exclude: Object.freeze([]),
});

/** One option offered in the Tag filter combobox/listbox. */
export type VersionTagOption = {
  /** Folded filter key (lowercased tag name, or `NO_TAG`). */
  value: string;
  /** Display spelling (as carried by the versions, or `No tags`). */
  label: string;
  /** How many versions carry this tag (or have no tags for `NO_TAG`). */
  count: number;
  /** Included in the active filter. */
  selected: boolean;
  /** Excluded from the active filter. */
  excluded: boolean;
  /** Deterministic palette token key (`null` for `NO_TAG`). */
  colour: VersionTagColour | null;
};

/** One active filter chip shown in the filter bar. */
export type VersionFilterChip = {
  value: string;
  excluded: boolean;
  /** Display name without `not `. */
  name: string;
  /** `name`, or `not <name>` when excluded. */
  label: string;
  /** Full spoken text, e.g. `Tag: release` or `Tag: not wip`. */
  text: string;
  colour: VersionTagColour | null;
};

/** Canonical fold matching `clax_core::version_tags::fold`. */
export const foldTag = (raw: string): string => raw.trim().toLowerCase();

/** Deterministic WCAG-AA theme palette token for a freeform version tag. */
export function versionTagColour(tag: string): VersionTagColour {
  const s = foldTag(tag);
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return VERSION_TAG_COLOURS[(h >>> 0) % VERSION_TAG_COLOURS.length];
}

/** Normalizes a partial filter: trims, lowercases, deduplicates, sorts, and
 * gives `exclude` precedence when a value appears in both lists. */
export function normalizeVersionTagFilter(
  values: Partial<{ include: readonly string[]; exclude: readonly string[] }>,
): VersionTagFilter {
  const excludeSet = new Set((values.exclude ?? []).map(foldTag).filter(Boolean));
  const includeSet = new Set(
    (values.include ?? []).map(foldTag).filter(v => v && !excludeSet.has(v)),
  );
  return {
    include: [...includeSet].sort((a, b) => a.localeCompare(b)),
    exclude: [...excludeSet].sort((a, b) => a.localeCompare(b)),
  };
}

/** Total active filter choices (included + excluded). */
export const activeTagCount = (f: VersionTagFilter): number =>
  f.include.length + f.exclude.length;

/** Whether any include or exclude choice is active. */
export const isTagFilterActive = (f: VersionTagFilter): boolean =>
  activeTagCount(f) > 0;

/** How `value` currently stands in `f`. */
export function tagChoiceOf(f: VersionTagFilter, value: string): TagChoice {
  const v = foldTag(value);
  if (f.include.includes(v)) return "in";
  if (f.exclude.includes(v)) return "out";
  return null;
}

/** Returns `f` with `value` included, excluded, or cleared (`null`). */
export function setTagChoice(
  f: VersionTagFilter,
  value: string,
  choice: TagChoice,
): VersionTagFilter {
  const v = foldTag(value);
  if (!v) return f;
  const include = f.include.filter(x => x !== v);
  const exclude = f.exclude.filter(x => x !== v);
  if (choice === "in") include.push(v);
  else if (choice === "out") exclude.push(v);
  return normalizeVersionTagFilter({ include, exclude });
}

/** Toggles `value` as included (or removes it when already included; an
 * excluded value switches to included). */
export const toggleTagInclude = (
  f: VersionTagFilter,
  value: string,
): VersionTagFilter =>
  setTagChoice(f, value, tagChoiceOf(f, value) === "in" ? null : "in");

/** Toggles `value` as excluded (or removes it when already excluded; an
 * included value switches to excluded). */
export const toggleTagExclude = (
  f: VersionTagFilter,
  value: string,
): VersionTagFilter =>
  setTagChoice(f, value, tagChoiceOf(f, value) === "out" ? null : "out");

/** Whether a version carrying `tags` matches `f`: if any tags are included,
 * the version must carry at least one of them; and it must carry none of the
 * excluded values. Untagged versions carry `NO_TAG`. */
export function matchesVersionTags(
  f: VersionTagFilter,
  tags: readonly string[],
): boolean {
  if (!isTagFilterActive(f)) return true;
  const has = tags.length > 0 ? tags.map(foldTag) : [NO_TAG];
  if (f.include.length > 0 && !has.some(v => f.include.includes(v))) return false;
  return !has.some(v => f.exclude.includes(v));
}

/** Filters version rows under `f`, preserving their original order. */
export function filterVersionRows<R extends { readonly tags: readonly string[] }>(
  rows: readonly R[],
  f: VersionTagFilter,
): R[] {
  if (!isTagFilterActive(f)) return [...rows];
  return rows.filter(r => matchesVersionTags(f, r.tags));
}

/** Builds the Tag picker's options from `rows` and active filter `f`: every tag
 * carried by any version (plus `No tags` when any version is untagged), and any
 * active filter value whose count is now 0 so it can always be cleared. Sorted
 * by count descending, then alphabetically. */
export function versionTagOptions(
  rows: readonly { readonly tags: readonly string[] }[],
  f: VersionTagFilter,
): VersionTagOption[] {
  const found = new Map<string, { label: string; count: number }>();
  for (const row of rows) {
    const names = row.tags.length > 0 ? row.tags : [NO_TAG];
    const seen = new Set<string>();
    for (const raw of names) {
      const k = foldTag(raw);
      if (!k || seen.has(k)) continue;
      seen.add(k);
      const cur = found.get(k);
      if (cur) cur.count += 1;
      else found.set(k, { label: k === NO_TAG ? NO_TAG_LABEL : raw, count: 1 });
    }
  }
  const chosen = [...f.include, ...f.exclude];
  for (const v of chosen) {
    if (!found.has(v)) {
      found.set(v, { label: v === NO_TAG ? NO_TAG_LABEL : v, count: 0 });
    }
  }
  return [...found.entries()]
    .filter(([value, o]) => o.count > 0 || chosen.includes(value))
    .map(([value, o]) => ({
      value,
      label: value === NO_TAG ? NO_TAG_LABEL : o.label,
      count: o.count,
      selected: f.include.includes(value),
      excluded: f.exclude.includes(value),
      colour: value === NO_TAG ? null : versionTagColour(o.label),
    }))
    .sort((a, b) => b.count - a.count || a.value.localeCompare(b.value));
}

/** Active filter chips: included values first, then excluded values. */
export function versionFilterChips(
  f: VersionTagFilter,
  options: readonly VersionTagOption[],
): VersionFilterChip[] {
  const entries: readonly (readonly [string, boolean])[] = [
    ...f.include.map(v => [v, false] as const),
    ...f.exclude.map(v => [v, true] as const),
  ];
  return entries.map(([value, excluded]) => {
    const opt = options.find(o => o.value === value);
    const name = opt?.label ?? (value === NO_TAG ? NO_TAG_LABEL : value);
    const label = excluded ? `not ${name}` : name;
    const colour = value === NO_TAG ? null : (opt?.colour ?? versionTagColour(name));
    return { value, excluded, name, label, text: `Tag: ${label}`, colour };
  });
}

/** Accessible summary for the Tag picker button (`Tag` or `Tag: release, not wip`). */
export function tagFacetSummary(
  f: VersionTagFilter,
  options: readonly VersionTagOption[],
): string {
  const chips = versionFilterChips(f, options);
  return chips.length ? `Tag: ${chips.map(c => c.label).join(", ")}` : "Tag";
}

/** Live-region announcement when filtered (`Showing 2 of 5 versions`), empty when unfiltered. */
export function versionFilterSummary(
  shown: number,
  total: number,
  filtered: boolean,
  noun = "version",
): string {
  if (!filtered) return "";
  return `Showing ${shown} of ${total} ${noun}${total === 1 ? "" : "s"}`;
}
