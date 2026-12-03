export type CommentPart = typeof import("./comment");
export type ClipPart = typeof import("./clip");
export type CapsPart = typeof import("./caps");
export type OriginPart = typeof import("./origin");
export type RoomPart = typeof import("./room");
export type SamplePart = typeof import("./sample");
export type BotPart = typeof import("./bot");
export type LivePart = typeof import("./live");
export type TestPart = typeof import("./test");
export type PackPart = typeof import("./pack");
/** The parts' loaders. `attempt` (0 first) numbers a retry after a failure,
 * which a loader by URL loads afresh. */
export type Parts = {
  comment(attempt?: number): Promise<CommentPart>;
  clip(attempt?: number): Promise<ClipPart>;
  caps(attempt?: number): Promise<CapsPart>;
  origin(attempt?: number): Promise<OriginPart>;
  room(attempt?: number): Promise<RoomPart>;
  sample(attempt?: number): Promise<SamplePart>;
  bot(attempt?: number): Promise<BotPart>;
  live(attempt?: number): Promise<LivePart>;
  test(attempt?: number): Promise<TestPart>;
  pack(attempt?: number): Promise<PackPart>;
};
