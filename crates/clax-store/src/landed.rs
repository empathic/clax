//! The landed-write rule, in one place: a write made on behalf of a
//! script in an artifact's own store (ClaxBot's `db.*`, `kept.commit`, a
//! pack library's batch) is journaled in the instance's store, and the
//! two stores share no transaction. Once the write has landed, nothing
//! may answer or journal a refusal or a failure for its call, and no
//! retry may write it again.
//!
//! Every such write goes through [`app_write`], which takes its five
//! steps and runs them in the one order that keeps the rule:
//!
//! 1. the journal's answer for the call's place, when it holds one;
//! 2. the write the artifact's store holds under the call's operation ID
//!    (`AppData::applied`), when an earlier attempt landed it: answered
//!    as it landed, before anything could refuse it;
//! 3. the guard (the run's right, a pack's pinned hash): the only step that
//!    may refuse, and it runs before the write, never after;
//! 4. the write, under the call's operation ID, given what the guard
//!    produced;
//! 5. the journal row, with no guard (`Store::journal_app_write` takes
//!    none).
//!
//! Its failure says which side of the write it is on ([`WriteFailed`]):
//! [`WriteFailed::Refused`] left nothing written, and the call may be
//! answered it; [`WriteFailed::Unknown`] may have come after the write
//! landed, and the caller answers no one (a ClaxBot session's
//! `Answer::abandoned`): the step made again comes back through step 2.

use crate::bot_runs::Journaled;
use clax_core::CoreError;
use std::future::Future;

/// Why [`app_write`] gave no answer.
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
    /// other arguments (`key_reused`): the step made again took another
    /// path at a place where its earlier attempt's write landed. No answer
    /// of the write's may be given and nothing journaled at the place; the
    /// caller ends the replay there, as a call that differs from its row
    /// does (a ClaxBot session's `replay_diverged`).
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

/// What [`app_write`] answered: the call's row, and what the write made
/// (`None` when the journal already answered the call, step 1).
#[derive(Debug)]
pub struct Landed<T> {
    pub row: Journaled,
    pub written: Option<T>,
}

/// Whether `e`, a store's answer, is a refusal of its own: the store
/// decided and wrote nothing (a write is all or none). Any other failure
/// (the store unreachable, its task lost, a transient database error)
/// says nothing of whether a write landed.
#[must_use]
pub fn refused_by_the_store(e: &CoreError) -> bool {
    matches!(
        e,
        CoreError::NotFound
            | CoreError::Conflict { .. }
            | CoreError::StaleVersion { .. }
            | CoreError::DocConflict { .. }
            | CoreError::DocNotFound { .. }
            | CoreError::DocWithheld { .. }
            | CoreError::DocTooLarge { .. }
            | CoreError::DocPinRequired { .. }
            | CoreError::InBatch { .. }
            | CoreError::Invalid { .. }
            | CoreError::NotDeclared { .. }
    )
}

/// The one path of a script's write to an artifact's own store (see the
/// module documentation): `journaled` (the journal's answer), `applied`
/// (the write the store holds under the call's operation ID), `guard`
/// (the right, producing what the write needs), `write` (the write under
/// the operation ID) and `journal` (the row of what was written, with no
/// guard). Each step is a future or makes one, so nothing runs before
/// this function reaches it.
///
/// # Errors
/// [`WriteFailed::Refused`] when nothing was written;
/// [`WriteFailed::Diverged`] when the store holds another write under the
/// operation ID; else [`WriteFailed::Unknown`].
pub async fn app_write<T, P, J, A, G, W, R>(
    journaled: J,
    applied: A,
    guard: G,
    write: impl FnOnce(P) -> W,
    journal: impl FnOnce(&T) -> R,
) -> Result<Landed<T>, WriteFailed>
where
    J: Future<Output = clax_core::Result<Option<Journaled>>>,
    A: Future<Output = clax_core::Result<Option<T>>>,
    G: Future<Output = clax_core::Result<P>>,
    W: Future<Output = clax_core::Result<T>>,
    R: Future<Output = clax_core::Result<Journaled>>,
{
    let unknown = |e: CoreError| {
        if refused_by_the_store(&e) {
            WriteFailed::Refused(e)
        } else {
            WriteFailed::Unknown(e)
        }
    };
    if let Some(row) = journaled.await.map_err(unknown)? {
        return Ok(Landed { row, written: None });
    }
    let written = match applied.await {
        Ok(Some(written)) => written,
        Err(
            e @ CoreError::Invalid {
                code: "key_reused", ..
            },
        ) => return Err(WriteFailed::Diverged(e)),
        Err(e) => return Err(unknown(e)),
        Ok(None) => {
            let allowed = guard.await.map_err(WriteFailed::Refused)?;
            write(allowed).await.map_err(unknown)?
        }
    };
    // From here the write has landed: only its row, never a refusal.
    let row = journal(&written).await.map_err(WriteFailed::Unknown)?;
    Ok(Landed {
        row,
        written: Some(written),
    })
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;
    use std::future::ready;

    fn row(v: serde_json::Value) -> Journaled {
        Journaled(v)
    }

    /// A write the store holds under the operation ID is answered and
    /// journaled though the guard would refuse; nothing writes again.
    #[tokio::test]
    async fn an_applied_write_is_answered_before_the_guard() {
        let wrote = RefCell::new(0);
        let out = app_write(
            ready(Ok(None)),
            ready(Ok(Some(7))),
            ready(Err::<(), _>(CoreError::invalid("forbidden", "revoked"))),
            |()| {
                *wrote.borrow_mut() += 1;
                ready(Ok(8))
            },
            |w: &i32| ready(Ok(row(json!(w)))),
        )
        .await
        .unwrap();
        assert_eq!((out.written, out.row.into_value()), (Some(7), json!(7)));
        assert_eq!(*wrote.borrow(), 0);
    }

    /// The guard refuses before the write: nothing written, refused.
    #[tokio::test]
    async fn the_guard_refuses_before_the_write() {
        let out = app_write(
            ready(Ok(None)),
            ready(Ok(None::<i32>)),
            ready(Err::<(), _>(CoreError::invalid("forbidden", "no"))),
            |()| ready(Ok(1)),
            |w: &i32| ready(Ok(row(json!(w)))),
        )
        .await;
        assert!(matches!(out, Err(WriteFailed::Refused(_))), "{out:?}");
    }

    /// After the write, a failure of the row is unknown, never refused,
    /// and so is a failure of the store that is not its own refusal.
    #[tokio::test]
    async fn a_failure_after_the_write_is_unknown() {
        let out = app_write(
            ready(Ok(None)),
            ready(Ok(None::<i32>)),
            ready(Ok(())),
            |()| ready(Ok(1)),
            |_: &i32| ready(Err(CoreError::invalid("forbidden", "revoked"))),
        )
        .await;
        assert!(matches!(out, Err(WriteFailed::Unknown(_))), "{out:?}");
        let out = app_write(
            ready(Ok(None)),
            ready(Ok(None::<i32>)),
            ready(Ok(())),
            |()| ready(Err(CoreError::TaskFailed)),
            |w: &i32| ready(Ok(row(json!(w)))),
        )
        .await;
        assert!(matches!(out, Err(WriteFailed::Unknown(_))), "{out:?}");
        let out = app_write(
            ready(Ok(None)),
            ready(Ok(None::<i32>)),
            ready(Ok(())),
            |()| {
                ready(Err(CoreError::DocConflict {
                    path: "a/b".into(),
                    current: Some(2),
                }))
            },
            |w: &i32| ready(Ok(row(json!(w)))),
        )
        .await;
        assert!(matches!(out, Err(WriteFailed::Refused(_))), "{out:?}");
    }

    /// A write under the operation ID made with other arguments is a
    /// divergence, never a refusal to journal nor an unknown outcome to
    /// make again: the guard and the write are not reached.
    #[tokio::test]
    async fn another_write_under_the_id_is_a_divergence() {
        let out = app_write(
            ready(Ok(None)),
            ready(Err::<Option<i32>, _>(CoreError::invalid(
                "key_reused",
                "other",
            ))),
            ready(Ok(())),
            |()| ready(Ok(1)),
            |w: &i32| ready(Ok(row(json!(w)))),
        )
        .await;
        assert!(matches!(out, Err(WriteFailed::Diverged(_))), "{out:?}");
    }
}
