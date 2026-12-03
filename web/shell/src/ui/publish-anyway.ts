// "Publish anyway" for a publish this shell made (a fork) that was refused
// `tests_inconclusive`: loaded only then, it shows PublishAnywayDialog over
// the page for the packs the refusal names with an accept route, and on
// confirmation accepts them (AnywayOffer.accept) and publishes again. The
// caller offers it only to a viewer the daemon says may approve the clax;
// the accept route refuses anyone else.
import { mount, unmount } from "svelte";
import PublishAnywayDialog from "./PublishAnywayDialog.svelte";
import { AnywayOffer } from "./publish-anyway-offer.svelte";

/** Offers to publish anyway the packs `error` (a refusal's error object)
 * names; `retry` publishes again once they are accepted. Nothing is shown
 * when it names none. Answers the offer, for tests. */
export function offerAnyway(error: unknown, retry: () => Promise<void>): AnywayOffer | null {
  const offer = new AnywayOffer(error, retry);
  if (!offer.undecided) return null;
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
      get packs() { return offer.undecided ?? []; },
      get busy() { return offer.busy; },
      get notice() { return offer.notice; },
      onConfirm: () => { void offer.accept().then(done => { if (done) close(); }); },
      onCancel: () => { offer.decline(); close(); },
    },
  });
  return offer;
}
