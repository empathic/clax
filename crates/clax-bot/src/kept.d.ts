declare const kept: {
  /** The parts named of the run's long-lived state, as committed now, in the order named. @read @throws invalid_args @throws forbidden */
  read(parts: string[]): Promise<KeptRead[]>;
  /** Writes the parts named, each pinned to the version read (null: absent), all or none: a value for each, or a delete. @write @throws invalid_args @throws conflict @throws invalid @throws forbidden @throws quota_exceeded @throws resource_exhausted */
  commit(parts: string[], versions: unknown[], values: unknown[], deletes: boolean[]): Promise<unknown[]>;
};

/** One part as read: its version and value, or a version of null for a part that does not exist. */
interface KeptRead {
  part: string;
  version: Int | null;
  value?: unknown;
}
