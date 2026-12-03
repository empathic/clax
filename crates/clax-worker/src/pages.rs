//! The pages' hub on the Worker (`clax_http::bot_surfaces`, the
//! `AppState::bot_pages` broker): the registrations clax pages make to
//! answer their packs' page operations, and the calls runs send them.
//!
//! The hub is in the instance object's memory, as a daemon's is in its
//! process: a page's `serve` (a long-poll the object holds as it holds any
//! request) and a run the alarm ticks reach the same hub, so a run's call
//! is offered to the page's held `serve` and the page's answer settles the
//! call the run waits on. An evicted object forgets every registration, as
//! a daemon's restart does: the page's next `serve` is answered
//! `unknown_registration`, its bridge registers again, and the new
//! registration takes over the calls the old one held
//! (`clax_server::routes::bot_pages`).
//!
//! A daemon runs the hub's timer as a task
//! (`clax_http::bot_surfaces::run_timer_on`); the object keeps no timer
//! between events, so the timer's work is the alarm's: [`work`] makes the
//! timer's pass ([`clax_http::bot_surfaces::pass_on`]: calls whose
//! deadline came settled, their runs woken) when the hub's next wake has
//! come, and [`due`] is when the alarm is wanted for it, which the object
//! merges with its other timed work, unfloored, as a run's wake is.

use clax_bot::bot_surfaces::Millis;
use clax_http::bot_surfaces::{STALE_WAKE, Which, pass_on};
use clax_http::state::AppState;

/// When the hub next has something to do, by the store's clock, and the
/// instant it is; `None` when the store could not be read.
async fn next_wake(app: &AppState) -> Option<(Option<Millis>, Millis)> {
    let pages = app.bot_pages.clone();
    match app.store.call(move |_| Ok(pages.next_wake())).await {
        Ok(Ok(planned)) => Some(planned),
        Ok(Err(e)) => {
            tracing::warn!("the pages' hub could not plan: {e}");
            None
        }
        Err(e) => {
            tracing::warn!("the pages' hub could not plan: {e}");
            None
        }
    }
}

/// Makes the hub's timer pass now when its next wake has come (or could
/// not be read).
pub async fn work(app: &AppState) {
    let come = match next_wake(app).await {
        Some((next, at)) => has_come(next, at),
        None => true,
    };
    if come {
        pass_on(app, Which::Pages).await;
    }
}

/// When the alarm is wanted for the hub (ms by the object's clock, read
/// as `now_ms`); `None` when nothing in it is timed.
pub async fn due(app: &AppState, now_ms: f64) -> Option<f64> {
    match next_wake(app).await {
        Some((next, at)) => wanted(next, at, now_ms),
        // Unknown: looked at again as the daemon's timer would.
        None => Some(now_ms + STALE_WAKE.as_millis() as f64),
    }
}

/// Whether the hub's next wake `next` has come at `at`.
fn has_come(next: Option<Millis>, at: Millis) -> bool {
    next.is_some_and(|next| next <= at)
}

/// When the alarm is wanted for the hub's next wake `next`, read at the
/// hub's instant `at`, the object's clock reading `now_ms`: that wake,
/// by its distance from `at`; for a wake that has come already, which the
/// last pass could not settle (the store failed) or no pass has made yet,
/// [`STALE_WAKE`] on, as the daemon's timer looks again, so a failing
/// store does not fire the alarm without pause.
fn wanted(next: Option<Millis>, at: Millis, now_ms: f64) -> Option<f64> {
    let next = next?;
    let left = if next > at {
        next.since(at)
    } else {
        u64::try_from(STALE_WAKE.as_millis()).unwrap_or(u64::MAX)
    };
    Some(now_ms + left as f64)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn the_alarm_is_wanted_at_the_hubs_next_wake_by_its_distance() {
        assert_eq!(wanted(None, Millis(1_000), 50.0), None);
        // A deadline 30 s on by the hub's clock is 30 s on by the object's.
        assert_eq!(
            wanted(Some(Millis(31_000)), Millis(1_000), 50.0),
            Some(30_050.0)
        );
        assert!(!has_come(Some(Millis(31_000)), Millis(1_000)));
        assert!(!has_come(None, Millis(1_000)));
    }

    #[test]
    fn a_wake_that_has_come_is_passed_and_looked_at_again_a_stale_wake_on() {
        let stale = STALE_WAKE.as_millis() as f64;
        for next in [Millis(1_000), Millis(500)] {
            assert!(has_come(Some(next), Millis(1_000)));
            assert_eq!(wanted(Some(next), Millis(1_000), 50.0), Some(50.0 + stale));
        }
    }
}
