//! The request an event was published because of: its id, the `cause`,
//! and the W3C `traceparent` of the span that served it, its trace.
//!
//! The HTTP layer runs each request's handler inside [`scope_traced`] with
//! the request's id and trace; [`crate::EventBus::publish`] reads
//! [`current`] and [`traceparent`] and stamps the event with them, so a
//! subscriber can tell which request caused what it sees, and a hand-off to
//! another process (a `chitin` run) can join the request's trace. A future
//! spawned from the handler (`tokio::spawn`) runs outside the scope: its
//! events carry no cause unless it is wrapped again with what [`carried`]
//! returned.
//!
//! No runtime is needed: the cause is set in a thread-local for the length
//! of each poll of the scoped future, and put back after, so it works on any
//! executor, the Worker's on wasm32 included.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

/// A cause and, when its request was traced, its `traceparent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    pub cause: Arc<str>,
    pub traceparent: Option<Arc<str>>,
}

impl Carried {
    /// Runs `f` under this cause and trace while it is polled.
    pub fn scope<F: Future>(self, f: F) -> Scoped<F> {
        Scoped {
            frame: self,
            inner: Box::pin(f),
        }
    }

    /// Runs `f` synchronously under this cause and trace.
    pub fn with<R>(self, f: impl FnOnce() -> R) -> R {
        let _guard = Swap::enter(Some(self));
        f()
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Carried>> = const { RefCell::new(None) };
}

/// The cause of the code running now: the id of the request whose
/// [`scope`] encloses it, if any.
pub fn current() -> Option<Arc<str>> {
    CURRENT.with(|c| c.borrow().as_ref().map(|f| f.cause.clone()))
}

/// The `traceparent` of the request whose scope encloses the code running
/// now, when that request was traced ([`scope_traced`]).
pub fn traceparent() -> Option<Arc<str>> {
    CURRENT.with(|c| c.borrow().as_ref().and_then(|f| f.traceparent.clone()))
}

/// The cause and trace of the code running now, to carry to code that runs
/// elsewhere (a store thread, a spawned task) with [`Carried::scope`] or
/// [`Carried::with`].
pub fn carried() -> Option<Carried> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Runs `f` with `cause` as [`current`] while it is polled, and no trace.
pub fn scope<F: Future>(cause: Arc<str>, f: F) -> Scoped<F> {
    scope_traced(cause, None, f)
}

/// Runs `f` with `cause` as [`current`] and `traceparent` as
/// [`traceparent`] while it is polled.
pub fn scope_traced<F: Future>(
    cause: Arc<str>,
    traceparent: Option<Arc<str>>,
    f: F,
) -> Scoped<F> {
    Carried { cause, traceparent }.scope(f)
}

/// Runs `f` synchronously with `cause` as [`current`], and no trace.
pub fn with<R>(cause: Arc<str>, f: impl FnOnce() -> R) -> R {
    Carried {
        cause,
        traceparent: None,
    }
    .with(f)
}

/// A future run under a cause ([`scope`]).
pub struct Scoped<F> {
    frame: Carried,
    inner: Pin<Box<F>>,
}

impl<F: Future> Future for Scoped<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = self.get_mut();
        let _guard = Swap::enter(Some(this.frame.clone()));
        this.inner.as_mut().poll(cx)
    }
}

/// Puts the previous cause back when dropped, a panic included.
struct Swap(Option<Carried>);

impl Swap {
    fn enter(frame: Option<Carried>) -> Self {
        Swap(CURRENT.with(|c| c.replace(frame)))
    }
}

impl Drop for Swap {
    fn drop(&mut self) {
        let prev = self.0.take();
        CURRENT.with(|c| *c.borrow_mut() = prev);
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn with_sets_and_restores() {
        assert_eq!(current(), None);
        with("a".into(), || {
            assert_eq!(current().as_deref(), Some("a"));
            with("b".into(), || assert_eq!(current().as_deref(), Some("b")));
            assert_eq!(current().as_deref(), Some("a"));
        });
        assert_eq!(current(), None);
    }

    #[tokio::test]
    async fn scope_holds_across_awaits_only_inside() {
        let seen = scope("r1".into(), async {
            tokio::task::yield_now().await;
            current()
        })
        .await;
        assert_eq!(seen.as_deref(), Some("r1"));
        assert_eq!(current(), None);
    }

    #[tokio::test]
    async fn a_traced_scope_carries_its_traceparent_to_where_it_is_carried() {
        let tp: Arc<str> = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into();
        let carried = scope_traced("r2".into(), Some(tp.clone()), async {
            tokio::task::yield_now().await;
            assert_eq!(traceparent(), Some(tp.clone()));
            carried()
        })
        .await
        .unwrap();
        assert_eq!(traceparent(), None);
        // A store thread runs what the request carried to it.
        let seen = std::thread::spawn(move || carried.with(|| (current(), traceparent())))
            .join()
            .unwrap();
        assert_eq!(seen, (Some("r2".into()), Some(tp)));
        with("plain".into(), || assert_eq!(traceparent(), None));
    }
}
