# Long-lived state

This run was started on a long-lived state of this clax: values that outlast the run, which later runs, and other runs at the same time, read and change. Your scripts have it as the global `kept`, beside `clax`:

```ts
declare const kept: {
  /** Each part of the state, as committed when this script began. Read-only. */
  readonly [part: string]: unknown;
  /** Replaces one part with what `fn` returns for its committed value; answers what was committed. */
  update<T>(part: string, fn: (value: unknown) => T): Promise<T>;
  /** Replaces several parts, all or none: `fn` returns one value for each, in order. */
  update<T extends unknown[]>(parts: string[], fn: (values: unknown[]) => T): Promise<T>;
};
```

- `kept` is a snapshot taken when the script began. It never changes while the script runs, not even after your own `kept.update`: use what `update` answers.
- Write only with `kept.update`. Assigning to `kept` or anything inside it throws. A part that does not exist reads as `undefined`; returning `undefined` for a part deletes it.
- `fn` must be synchronous and depend only on the values it is given: when another run committed one of the parts meanwhile, `fn` is called again with the fresh values. Name in `update` every part your new values depend on.
- An update commits at once and stands whatever the script does next. Each try is two of the script's calls; one whose next try the calls left cannot cover fails with `conflict`.
- A part's name is letters, digits and `_ - . ~ : @ +` (not `update` or `then`); a part holds plain JSON values of at most {part_bytes} bytes; one update names at most {max_parts} parts.
