//! The open page as the answerer of a pack's page operations (the packs
//! design, section 3, "The open-page provider"; the Pack API reference,
//! 2.1): an operation the pack's manifest gives the page (`page`, and
//! every operation tagged `@waits`) is sent to an open page of the run's
//! clax, viewed by the run's person, that registered to answer it with
//! the pages' hub (`crate::bot_surfaces`, [`crate::bot_surfaces::HubLimits::pages`]).
//! [`crate::library::LibraryProvider`] hands such a call to
//! [`PageCalls::call`]; its library never runs for it.
//!
//! # Which page
//!
//! [`PageRoute::pick`]: among the page registrations the hub holds for
//! the run's owner key (the run's artifact and person, never another
//! viewer's or another clax's), in the hub's order (a `serve` open now,
//! then the one served latest, then the one made latest), the first that
//! is connected, whose definition is the run's pack surface (by hash),
//! and whose page registered at the run's pinned pack hash naming the
//! operation. A tab on an older or newer
//! pack, or one that did not offer a handler for the operation, is
//! passed over.
//!
//! # A call, step by step
//!
//! 1. A call whose place the journal holds is answered from it by the
//!    library's session: no page is asked again ([`crate::surface::recorded`]).
//! 2. A call an earlier attempt opened and that still waits in the run's
//!    store is that call: it is waited for, never refused, since its page
//!    may have been sent it and a refusal would deny what may have
//!    happened (the landed-write rule).
//! 3. Otherwise the gates: the run's person still reaches the clax and
//!    a version of the clax carries the pinned pack hash (the library's
//!    [`clax_pack_run::Gate`], `forbidden`), and a page may serve the run
//!    at all ([`PageRoute::allowed`]: its person is one a page is served
//!    to, and `bot` is declared and approved; `unavailable` at once, never
//!    a park, otherwise). A refusal is journaled by the core; nothing is
//!    sent.
//! 4. No page: a read, write or effect answers `unavailable`
//!    (retryable, nothing happened). An operation tagged `@waits` waits
//!    instead, unopened, until the step's start plus its wait limit
//!    ([`crate::policy::Delivery::wait_limit`]), and the run parks; a
//!    page of the viewer's that registers wakes it, and the step made
//!    again sends the call to that page. Past the limit with still no
//!    page it answers `unavailable`.
//! 5. A page: the call goes out through the pages' broker
//!    ([`CallBroker::send`]) under the call's key, opened in the run's
//!    store before it is sent, and its outcome is awaited as an outside
//!    host's is (`crate::outside`): until its deadline, and for an
//!    operation tagged `@waits` no longer than `park_after`, after which
//!    the run parks on it.
//!
//! # What the page's answer is held to
//!
//! A page is the clax author's code in a viewer's browser: what it sends
//! is untrusted. The hub settles a call only with an answer of the call's
//! own registration, once, before its deadline, judged by the definition
//! the call was made under (the run's pack surface): a result of the
//! operation's declared type within [`crate::bot_surfaces::HubLimits::result_bytes`],
//! or an error code the operation declares; anything else settles
//! `invalid_result`. A later or repeated answer, and one for another
//! registration's call, is ignored. The result reaches the script as a
//! value of the run's own surface, never as words for the model to obey.
//!
//! # A page that goes away
//!
//! A tab that closes stops serving; after
//! [`crate::bot_surfaces::HubLimits::connected_ms`] it takes no new call.
//! A call it had not accepted, never sent or a read, is offered to the
//! viewer's next page of the same pack and surface when that page serves
//! (`Store::reoffer_page_calls`). Otherwise it is settled as a host's
//! that went away is, at its deadline or when the registration is
//! dropped: `unavailable` when never sent, `expired` for a read that was,
//! `unknown_outcome` for a write or an effect that was. The store journals
//! that at the call's place (`Store::expire_calls`), so the step made
//! again is answered it and no page is asked again.

use crate::bot_surfaces::{CallFailure, Millis, OwnerKey};
use crate::broker::{CallBroker, Outcome, Sending};
use crate::outside::{host_error, millis, unread, waiting_at};
use crate::policy::RunPolicy;
use crate::registry::CODE_UNAVAILABLE;
use crate::surface::{Answer, Call, StepCx};
use clax_bot_sandbox::{HostError, MaybeSendSync};
use clax_pack_run::Gate;
use clax_store::bot_runs::Run;
use std::sync::Arc;

/// Where a run's page calls go, and whether they may: what the daemon
/// implements over its pages' hub and its store.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait PageRoute: MaybeSendSync {
    /// The registration a call of `op` (`<pack>.<name>`) by a run of
    /// `owner` is sent to now (the module documentation, "Which page"):
    /// of `owner`'s registrations of the surface `pack` that the hub
    /// holds, in its order (a `serve` open now first, then the one served
    /// latest, then the one made latest), the first that is connected,
    /// whose definition hash is `definition`, and whose page registered at
    /// the pack hash `pack_hash` naming `op`. `None` when there is none.
    fn pick(
        &self,
        owner: &OwnerKey,
        pack: &str,
        pack_hash: &str,
        definition: &str,
        op: &str,
    ) -> Option<String>;

    /// Whether a page of `row`'s clax may answer its page operations at
    /// all: the run's person is one a page is served to (the owner, in
    /// this version), and the clax declares `bot` with its approval in
    /// force.
    ///
    /// # Errors
    /// `unavailable` (not retryable: nothing happened, and no page will
    /// answer) when no page may; a retryable error when it cannot be told.
    /// Never a wait: a run no page can serve does not park for one.
    async fn allowed(&self, row: &Run) -> Result<(), HostError>;
}

/// The page call broker: the pages' [`CallBroker`] (the daemon's pages'
/// hub over the run's store), the policy that says how long a call may
/// take, and the [`PageRoute`] that picks a page.
pub struct PageCalls {
    broker: Arc<dyn CallBroker>,
    policy: Arc<dyn RunPolicy>,
    route: Arc<dyn PageRoute>,
}

/// What [`PageCalls::call`] needs of the pack binding beside the call.
pub struct PageCall<'a> {
    /// The run's row: its artifact and person are the page's owner.
    pub row: &'a Run,
    /// The pack's name, its surface's.
    pub pack: &'a str,
    /// The hash the run is pinned to.
    pub pack_hash: &'a str,
    /// The SHA-256 of the pack surface's canonical manifest: the
    /// definition a page's registration has, and the one the call's
    /// answer is judged by.
    pub definition: &'a str,
    /// Whether the operation is tagged `@waits`.
    pub waits: bool,
    /// When the step began, in milliseconds since the epoch: the first
    /// attempt's, whatever attempt this is.
    pub step_started_ms: i64,
    /// The library's gate: the person reaches the clax, the hash is
    /// still approved.
    pub gate: &'a dyn Gate,
}

impl PageCalls {
    #[must_use]
    pub fn new(
        broker: Arc<dyn CallBroker>,
        policy: Arc<dyn RunPolicy>,
        route: Arc<dyn PageRoute>,
    ) -> PageCalls {
        PageCalls {
            broker,
            policy,
            route,
        }
    }

    /// The broker the calls go through, which a run's events and end are
    /// told to its starting page through.
    #[must_use]
    pub fn broker(&self) -> &Arc<dyn CallBroker> {
        &self.broker
    }

    /// One page call of a script (the module documentation). The core
    /// answered a replayed call already: `call.replay` is `None`.
    pub async fn call(&self, cx: &StepCx<'_>, page: &PageCall<'_>, call: &Call<'_>) -> Answer {
        let broker = &*self.broker;
        // 2. A call an earlier attempt opened, still waiting.
        let kept = match cx.claim.pending_call(call.place) {
            Ok(kept) => kept.filter(|k| k.answered_at.is_none()),
            Err(e) => return unread(call.op, &e),
        };
        let delivery = self.policy.delivery(cx.run, call.op);
        let now = broker.now();
        let (id, deadline) = if let Some(kept) = kept {
            let deadline = kept
                .expires_at
                .as_deref()
                .map(crate::broker::stored::millis);
            (kept.id, deadline)
        } else {
            // 3. The gates, before anything is opened.
            let gates = match page.gate.check(false).await {
                Ok(()) => self.route.allowed(page.row).await,
                Err(e) => Err(e),
            };
            if let Err(e) = gates {
                return if e.retryable {
                    Answer::unwritten(e)
                } else {
                    Answer::refused(e)
                };
            }
            let owner = OwnerKey {
                artifact_id: page.row.artifact_id.clone(),
                viewer: page.row.person.clone(),
            };
            let limit = delivery.limit(page.waits);
            let Some(registration) =
                self.route
                    .pick(&owner, page.pack, page.pack_hash, page.definition, call.op)
            else {
                // 4. No page of the viewer's is open.
                return no_page(
                    call.op,
                    page.waits,
                    page.step_started_ms,
                    limit.map(millis),
                    now,
                );
            };
            let deadline = limit.map(|d| now.after(millis(d)));
            let sent = broker.send(
                &cx.claim,
                &Sending {
                    registration: &registration,
                    definition: page.definition,
                    run: &cx.run.id,
                    op: call.op,
                    args: call.args,
                    raw: call.raw,
                    place: call.place,
                    waits: page.waits,
                    deadline,
                    retry: delivery.retry,
                    joined: None,
                },
            );
            match sent {
                Ok(id) => (id, deadline),
                // Nothing was opened, and no page was sent the call.
                Err(failure) => return Answer::refused(host_error(failure)),
            }
        };
        // 5. Its outcome, by the broker's clock.
        let park = delivery
            .park_after
            .filter(|_| page.waits)
            .map(|d| now.after(millis(d)));
        let until = match (park, deadline) {
            (Some(park), Some(deadline)) => park.min(deadline),
            (Some(at), None) | (None, Some(at)) => at,
            (None, None) => Millis(u64::MAX),
        };
        match broker.outcome(&id, until).await {
            Outcome::Settled(outcome) => Answer::of(outcome.map_err(host_error)),
            Outcome::NotYet if page.waits => waiting_at(&cx.claim, call.place, deadline),
            // The broker settles a call at its deadline, so this is a
            // broker that could not read the outcome: nothing is known
            // of the call, and nothing is journaled.
            Outcome::NotYet => Answer::unwritten(
                HostError::new(
                    CODE_UNAVAILABLE,
                    format!("clax.{}: its answer could not be read", call.op),
                )
                .retryable(),
            ),
        }
    }
}

/// What a call of `op` is answered when no page of the viewer's is open
/// to take it (the module documentation, 4): `unavailable` for one that
/// does not wait, and for one that waits past its limit counted from the
/// step's start; otherwise waiting until then, with nothing opened.
fn no_page(
    op: &str,
    waits: bool,
    step_started_ms: i64,
    limit_ms: Option<u64>,
    now: Millis,
) -> Answer {
    let nobody = || {
        Answer::refused(host_error(CallFailure {
            code: CODE_UNAVAILABLE.to_string(),
            message: format!(
                "clax.{op}: no open page of this clax answers it for this run's person now. \
                 Nothing happened"
            ),
            retryable: true,
        }))
    };
    if !waits {
        return nobody();
    }
    let started = Millis(u64::try_from(step_started_ms).unwrap_or(0));
    let until = limit_ms.map(|l| started.after(l));
    match until {
        Some(until) if now >= until => nobody(),
        until => Answer::waiting_until(until.map(crate::broker::stored::at)),
    }
}

#[warn(clippy::disallowed_methods)]
#[cfg(test)]
mod tests;
