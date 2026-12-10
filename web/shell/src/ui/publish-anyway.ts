// "Publish anyway" for a publish this shell made (a fork) that was refused
// `tests_inconclusive`: loaded only then, it shows PublishAnywayDialog over
// the page for the packs the refusal names with an accept route, and on
// confirmation accepts them (PackReview.publishAnyway) and publishes again.
// The caller offers it only to a viewer the daemon says may approve the
// clax's packs; the accept route refuses anyone else.
import { mount, unmount } from "svelte";
import PublishAnywayDialog from "./PublishAnywayDialog.svelte";
import { PackReview } from "./pack-review.svelte";

/** Offers to publish anyway the packs `error` (a refusal's error object)
 * names; `retry` publishes again once they are accepted. Nothing is shown
 * when it names none. Answers the review, for tests. */
export function offerAnyway(id: string, error: unknown, retry: () => Promise<void>): PackReview | null {
  const review = new PackReview(id);
  review.offer(error, retry);
  if (!review.undecided) return null;
  const target = document.createElement("div");
  document.body.append(target);
  let shown: ReturnType<typeof mount> | null = null;
  const close = () => {
    if (shown) void unmount(shown);
    shown = null;
    target.remove();
  };
  shown = mount(PublishAnywayDialog, {
    target,
    props: {
      get packs() { return review.undecided ?? []; },
      get busy() { return review.busy; },
      get notice() { return review.anywayNotice; },
      onConfirm: () => { void review.publishAnyway().then(done => { if (done) close(); }); },
      onCancel: () => { review.decline(); close(); },
    },
  });
  return review;
}
