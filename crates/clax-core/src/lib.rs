//! The vocabulary and the rules of Clax that need no database: IDs, the
//! records the store returns and the API serves (`model`), the event bus,
//! configuration and the home directory, signing, the visibility
//! vocabulary, audit records, and the daemon's discovery files. The SQLite
//! store is `clax-store`'s; the one query run here is the latency
//! calibration's, on its own in-memory database (`perf`).

pub mod access;
pub mod analytics;
pub mod anchor;
pub mod antigravity;
pub mod attribution;
pub mod audit;
pub mod brief;
pub mod capabilities;
pub mod changelog;
pub mod clips;
pub mod config;
pub mod confirm;
pub mod content;
pub mod contract;
/// The daemon's discovery files and start lock: a native process's, never a
/// Worker's.
#[cfg(not(target_arch = "wasm32"))]
pub mod daemon;
pub mod db;
pub mod digest;
pub mod discovery;
pub mod draft_diff;
pub mod drafts;
pub mod embedded;
pub mod error;
pub mod events;
pub mod exit;
pub mod extension;
pub mod feedback;
pub mod frame;
pub mod framing;
pub mod gitctx;
pub mod grants;
pub mod home;
pub mod icon;
pub mod ids;
pub mod live;
pub mod live_layers;
pub mod manifest;
pub mod media;
pub mod mentions;
pub mod model;
pub mod names;
pub mod origin;
pub mod perf;
pub mod presence;
pub mod publish;
pub mod questions;
pub mod queue;
pub mod quickstart;
pub mod remote;
pub mod report;
pub mod rights;
pub mod room;
pub mod scrub;
pub mod seats;
pub mod secret;
pub mod sig;
pub mod surface;
pub mod tags;
pub mod text;
pub mod time;
pub mod visibility;
pub mod wake;
pub mod webauthn;
pub mod working;
pub mod wrap;

/// The commit the running binary was built from, as the binary sets it at
/// startup ([`set_build_commit`]); `unknown` until then (a library build,
/// a test) or when the build had none.
pub fn build_commit() -> &'static str {
    BUILD_COMMIT.get().copied().unwrap_or("unknown")
}

/// Records the commit the running binary was built from: full lowercase
/// hex, or `unknown`. Embedded by the `clax` binary's build rather than this
/// crate's, so a new commit relinks one crate instead of the workspace. The
/// first call wins.
pub fn set_build_commit(commit: &'static str) {
    let _ = BUILD_COMMIT.set(commit);
}

/// [`build_commit`] shortened to its first seven characters (`unknown` is
/// seven letters).
pub fn build_commit_short() -> &'static str {
    let c = build_commit();
    c.get(..7).unwrap_or(c)
}

static BUILD_COMMIT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

pub use anchor::{Anchor, AnchorKind};
pub use error::{CoreError, Result};
pub use events::{EVENT_BUS_CAPACITY, Event, EventBus, Resume, Stamped};
pub use feedback::{
    FeedbackBatch, FeedbackItem, FeedbackPhase, FeedbackState, ItemWithheld, Notice, Placeholder,
    Tier, Touched,
};
pub use home::Home;
pub use ids::{
    ArtifactId, is_agent_handle, is_public_id, is_ulid, new_agent_handle, new_public_id, new_ulid,
};
pub use model::RegisterSession;
pub use publish::html_title;
pub use secret::Secret;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
pub(crate) mod test_util {
    /// How long a test's wait on something that will happen may take
    /// before the test calls it a hang and fails, naming what it waited
    /// for: `clax_testkit::HANG`, which this crate's own tests cannot
    /// reach. A hang guard only: it never decides whether a test passes.
    pub const HANG: std::time::Duration = std::time::Duration::from_secs(120);

    /// The next value on `rx`, bounded by the [`HANG`] guard.
    ///
    /// # Panics
    /// Past the [`HANG`] guard, or when every sender is gone first, naming
    /// `what`.
    #[expect(
        clippy::disallowed_methods,
        reason = "recv_within is the HANG guard on a wait"
    )]
    pub fn recv_within<T>(what: &str, rx: &std::sync::mpsc::Receiver<T>) -> T {
        rx.recv_timeout(HANG)
            .unwrap_or_else(|e| panic!("{what}: {e} (hang guard {HANG:?})"))
    }
}
