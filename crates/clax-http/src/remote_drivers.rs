//! What a daemon holds in memory for connection requests'
//! (`clax_server::routes::remote_requests`) Connects: the requests whose
//! device sign-in a task of this daemon polls, at most one task each; the
//! Connect lock of each origin, so two Connects of one origin at once
//! start one sign-in, and two polls of one sign-in never spend its code
//! twice; and the sign-in started when an agent asked, which waits
//! unpolled for the request's Connect ([`Premade`]).

use clax_store::remotes::PendingSignIn;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// The requests driven by this daemon, the Connect locks, and the
/// requests' pre-made sign-ins.
#[derive(Default)]
pub struct RemoteDrivers {
    driven: Mutex<HashSet<String>>,
    /// Each origin's Connect lock ([`RemoteDrivers::connect_lock`]).
    connect: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Each open request's pre-made sign-in, by request ID.
    premade: Mutex<HashMap<String, Premade>>,
}

/// A device sign-in started when an agent asked for a connection, so the
/// agent can tell the person its code. Nothing polls it: the request's
/// Connect takes it ([`RemoteDrivers::take_premade`]) and only then is it
/// kept as a pending remote and polled. Lost when the daemon stops.
#[derive(Debug)]
pub struct Premade {
    pub sign_in: PendingSignIn,
    /// Whether the remote took the return address to the request's page.
    pub return_to_kept: bool,
    /// Until when it is used, by this daemon's clock (as the store writes
    /// times).
    pub until: String,
}

/// One driver's claim on its request: released when dropped.
pub struct Driving {
    drivers: Arc<RemoteDrivers>,
    id: String,
}

impl Drop for Driving {
    fn drop(&mut self) {
        self.drivers
            .driven
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

impl RemoteDrivers {
    /// The Connect lock of `origin`: held while a Connect of it reads its
    /// request and starts its sign-in, and while one of its sign-ins is
    /// polled. Each origin has its own, so a remote slow to answer (within
    /// its requests' deadline) holds up the Connects and polls of that
    /// origin alone.
    pub fn connect_lock(&self, origin: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.connect
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(origin.to_string())
            .or_default()
            .clone()
    }

    /// Claims request `id` for a new driver; `None` when one drives it.
    pub fn claim(self: &Arc<Self>, id: &str) -> Option<Driving> {
        let fresh = self
            .driven
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string());
        fresh.then(|| Driving {
            drivers: self.clone(),
            id: id.to_string(),
        })
    }

    /// Whether a driver of this daemon drives request `id`.
    pub fn drives(&self, id: &str) -> bool {
        self.driven
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(id)
    }

    /// How many requests are driven.
    pub fn count(&self) -> usize {
        self.driven.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Keeps `p` as request `id`'s pre-made sign-in, replacing any, and
    /// drops every one past its `until` at `now`.
    pub fn keep_premade(&self, id: &str, p: Premade, now: &str) {
        let mut m = self.premade.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, x| x.until.as_str() > now);
        m.insert(id.to_string(), p);
    }

    /// The user code of request `id`'s pre-made sign-in while it is used
    /// at `now`.
    pub fn premade_code(&self, id: &str, now: &str) -> Option<String> {
        self.premade
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .filter(|p| p.until.as_str() > now)
            .map(|p| p.sign_in.user_code.clone())
    }

    /// Takes request `id`'s pre-made sign-in: it is gone after, and given
    /// only while it is used at `now`.
    pub fn take_premade(&self, id: &str, now: &str) -> Option<Premade> {
        self.premade
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
            .filter(|p| p.until.as_str() > now)
    }

    /// Drops request `id`'s pre-made sign-in, if any.
    pub fn forget_premade(&self, id: &str) {
        self.premade
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }

    /// Forgets request `id`'s driver, as a restart would, though its task
    /// runs on (tests of a stranded Connect).
    pub fn forget(&self, id: &str) {
        self.driven
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::secret::Secret;

    fn premade(code: &str, until: &str) -> Premade {
        Premade {
            sign_in: PendingSignIn {
                device_code: Secret::new(format!("dc-{code}")),
                user_code: code.into(),
                verification_url: format!("https://clax.example/device?code={code}"),
                expires_at: "2026-10-29T10:10:00.000Z".into(),
                interval_s: 5,
            },
            return_to_kept: true,
            until: until.into(),
        }
    }

    #[test]
    fn a_premade_sign_in_is_used_until_its_time_and_taken_once() {
        let d = RemoteDrivers::default();
        let (before, after) = ("2026-10-29T10:09:59.000Z", "2026-10-29T10:10:00.000Z");
        d.keep_premade("r1", premade("AAAA-1111", after), before);
        assert_eq!(d.premade_code("r1", before).as_deref(), Some("AAAA-1111"));
        assert_eq!(d.premade_code("r1", after), None, "past its time");
        assert_eq!(d.premade_code("r2", before), None);
        let p = d.take_premade("r1", before).expect("taken while used");
        assert_eq!(p.sign_in.user_code, "AAAA-1111");
        assert!(d.take_premade("r1", before).is_none(), "taken once");
        // Past its time it is dropped, not given.
        d.keep_premade("r1", premade("BBBB-2222", after), before);
        assert!(d.take_premade("r1", after).is_none());
        assert_eq!(d.premade_code("r1", before), None);
        // Keeping one drops those past their time.
        d.keep_premade("r1", premade("CCCC-3333", after), before);
        d.keep_premade(
            "r2",
            premade("DDDD-4444", "2026-10-29T11:00:00.000Z"),
            after,
        );
        assert_eq!(d.premade_code("r1", before), None);
        d.forget_premade("r2");
        assert_eq!(d.premade_code("r2", after), None);
    }
}
