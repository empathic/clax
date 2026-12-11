//! How a write made on behalf of a script in an artifact's own store (a
//! pack library's batch) failed, by which side of the write it is on: the
//! artifact's store and the journal that records the call share no
//! transaction, so once the write has landed nothing may answer or journal
//! a refusal or a failure for its call, and no retry may write it again.
//!
//! [`WriteFailed::Refused`] left nothing written, and the call may be
//! answered it; [`WriteFailed::Unknown`] may have come after the write
//! landed, and the caller answers no one: the call made again under its
//! operation ID is answered what landed (`AppData::applied`).

use clax_core::CoreError;

/// Why a write gave no answer.
#[derive(Debug)]
pub enum WriteFailed {
    /// Nothing was written: the guard refused, the store refused the
    /// write itself, or the journal answered a recorded failure. The
    /// call may be answered this error, and journaled with it.
    Refused(CoreError),
    /// The write may have landed: its outcome could not be recorded or
    /// read. No answer may be given and nothing journaled; the call made
    /// again under its operation ID is answered what landed.
    Unknown(CoreError),
    /// The store holds a write under the call's operation ID made with
    /// other arguments (`key_reused`): the call made again took another
    /// path at a place where its earlier attempt's write landed. No answer
    /// of the write's may be given and nothing journaled at the place; the
    /// caller ends the replay there, as a call that differs from its row
    /// does.
    Diverged(CoreError),
}

impl WriteFailed {
    /// The error, whichever side of the write it is on.
    #[must_use]
    pub fn error(&self) -> &CoreError {
        match self {
            WriteFailed::Refused(e) | WriteFailed::Unknown(e) | WriteFailed::Diverged(e) => e,
        }
    }
}
