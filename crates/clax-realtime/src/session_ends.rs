//! The hosted browser sessions a server's open streams and live sockets
//! were opened with, and their end: a clax's server (on the Worker, its
//! shell object) learns that a session stopped reading its artifact when
//! the instance sends it that holder's rows (a sign-out, a removed share, a
//! change of the person's rights, their revocation), and ends at once what
//! each such session holds open there ([`SessionEnds::end`]), rather than
//! when the socket is next reopened.
//!
//! Each stream or socket holds a [`SessionWatch`] of its session while it
//! is open; [`SessionEnds::held`] lists the sessions some watch holds, and
//! [`SessionEnds::end`] marks theirs ended and wakes them.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use tokio::sync::Notify;

/// What [`SessionEnds::on_end`] calls.
pub type EndListener = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Mark {
    ended: AtomicBool,
    notify: Notify,
}

/// The sessions open streams and sockets were opened with (see the module
/// docs).
#[derive(Default)]
pub struct SessionEnds {
    held: Mutex<HashMap<String, Vec<Weak<Mark>>>>,
    on_end: Mutex<Option<EndListener>>,
}

impl SessionEnds {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<Weak<Mark>>>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A watch of `session` (a browser session's row key), held by one
    /// stream or socket while it is open.
    pub fn watch(&self, session: &str) -> SessionWatch {
        let mark = Arc::new(Mark::default());
        let mut held = self.lock();
        let list = held.entry(session.to_string()).or_default();
        list.retain(|w| w.strong_count() > 0);
        list.push(Arc::downgrade(&mark));
        SessionWatch { mark }
    }

    /// The sessions some open stream or socket holds a watch of.
    pub fn held(&self) -> Vec<String> {
        let mut held = self.lock();
        held.retain(|_, list| {
            list.retain(|w| w.strong_count() > 0);
            !list.is_empty()
        });
        held.keys().cloned().collect()
    }

    /// Marks every watch of the sessions `gone` ended, wakes each, and then
    /// calls the [`SessionEnds::on_end`] listener when there was one.
    pub fn end(&self, gone: &HashSet<String>) {
        if gone.is_empty() {
            return;
        }
        let marks: Vec<Arc<Mark>> = {
            let mut held = self.lock();
            gone.iter()
                .filter_map(|s| held.remove(s))
                .flatten()
                .filter_map(|w| w.upgrade())
                .collect()
        };
        if marks.is_empty() {
            return;
        }
        for m in &marks {
            m.ended.store(true, Ordering::Release);
            m.notify.notify_one();
        }
        let f = self
            .on_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(f) = f {
            f();
        }
    }

    /// Calls `f` after each [`SessionEnds::end`] that ended a watch: a host
    /// that drains its sockets itself wakes its drain from it. Replaces
    /// any earlier `f`.
    pub fn on_end(&self, f: EndListener) {
        *self.on_end.lock().unwrap_or_else(PoisonError::into_inner) = Some(f);
    }
}

/// One stream's or socket's watch of its session ([`SessionEnds::watch`]).
pub struct SessionWatch {
    mark: Arc<Mark>,
}

impl SessionWatch {
    /// Whether its session was ended.
    pub fn ended(&self) -> bool {
        self.mark.ended.load(Ordering::Acquire)
    }

    /// Resolves once its session is ended (at once when it was).
    pub async fn wait(&self) {
        loop {
            let notified = self.mark.notify.notified();
            if self.ended() {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_session_ended_ends_its_watches_alone_and_is_held_no_more() {
        let ends = SessionEnds::default();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = calls.clone();
        ends.on_end(Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        let (a1, a2, b) = (ends.watch("a"), ends.watch("a"), ends.watch("b"));
        let dropped = ends.watch("c");
        drop(dropped);
        let mut held = ends.held();
        held.sort();
        assert_eq!(held, ["a", "b"], "a dropped watch is held no more");
        ends.end(&HashSet::from(["a".to_string(), "c".to_string()]));
        assert!(a1.ended() && a2.ended() && !b.ended());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(ends.held(), ["b"]);
        ends.end(&HashSet::from(["a".to_string()]));
        assert_eq!(calls.load(Ordering::SeqCst), 1, "nothing left to end");
    }

    #[tokio::test]
    async fn a_watch_waits_for_its_end() {
        let ends = SessionEnds::default();
        let w = ends.watch("a");
        let wait = w.wait();
        ends.end(&HashSet::from(["a".to_string()]));
        wait.await;
        w.wait().await;
    }
}
