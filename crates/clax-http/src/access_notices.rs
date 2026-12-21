//! The instance's side of the notices each clax's shell object is owed,
//! and of a shell object's first pass (the access design of 2026-12-17,
//! rules 6 to 9 and 13; what is owed and when is
//! `clax_store::access_notices`).
//!
//! - **Sending.** [`send_due`] sends the notices due, each as an
//!   [`AccessOp`] to its clax's store through the deployment's
//!   [`AccessHost`] (which moves a clax's record first when it has not
//!   moved). A notice its store took, or whose clax is gone, is no longer
//!   owed; one whose send failed is tried again after a backoff. A notice
//!   that changed the record (a takedown, rights lowered) answers the
//!   record, which the instance's rows take and confirm, as a pass does.
//!   The Worker's instance sends from its alarm, which it sets for the
//!   next notice due after every request; the daemon from [`run`], woken
//!   by every event and when the next is due.
//! - **A first pass.** [`record_first_pass`] answers a shell object's
//!   request to record that a session has a pass at its clax (rule 6),
//!   as [`WireRecorded`].

use crate::access_host::{AccessHost, AccessOp, AccessReply, key_hex, key_of};
use crate::state::AppState;
use clax_core::access::{PersonRights, VerifyingKey};
use clax_core::content::ArtifactLocks;
use clax_core::{ArtifactId, CoreError, Result};
use clax_store::Store;
use clax_store::access_notices::{Due, Notice};
use clax_store::shell_access::{Recorded, Replica};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The notices one step of [`send_due`] sends at most.
pub const BATCH: usize = 64;

/// The operation that delivers `notice`, from the instance signing with
/// `key` (hex).
pub fn op_of(notice: &Notice, key: &str) -> AccessOp {
    let instance_key = key.to_string();
    match notice {
        Notice::Person { person, rights } => AccessOp::PersonNotice {
            person: person.clone(),
            revision: rights.revision,
            rights: rights.rights.as_ref().map(|r| r.to_json()),
            named: rights.named,
            instance_key,
        },
        Notice::Maker { revision, down } => AccessOp::MakerNotice {
            revision: *revision,
            down: *down,
            instance_key,
        },
        Notice::Session { session, at } => AccessOp::SessionEnded {
            session: session.clone(),
            at: *at,
            instance_key,
        },
    }
}

/// Delivers `op` to clax `aid`'s store; a record it answers is taken into
/// the instance's rows by its version (`Store::take_access_replica`: only
/// one larger than the rows hold), `on_rows` told when they took it, and
/// confirmed. The clax's lock (`AppState::access_changes`) is held from
/// the call to the write, as a route's change holds it
/// (`crate::access_host::change_access`), so this process writes a clax's
/// answers in the order its store gave them. A failure past the delivery
/// is logged: the store answers the record again until it is confirmed.
async fn deliver(
    locks: &ArtifactLocks,
    store: &Arc<Store>,
    host: &dyn AccessHost,
    aid: &ArtifactId,
    op: AccessOp,
    on_rows: &(dyn Fn(&ArtifactId) + Sync),
) -> Result<()> {
    let _held = locks.lock(aid).await;
    let AccessReply { replica, .. } = host.call(aid, op).await?;
    let Some(wire) = replica else { return Ok(()) };
    let taken = async {
        let r = Replica::try_from(&wire)?;
        let taken = store.call(move |st| st.take_access_replica(&r)).await?;
        if taken {
            on_rows(aid);
        }
        let version = wire.version;
        host.call(aid, AccessOp::Confirmed { version }).await
    };
    if let Err(e) = taken.await {
        tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's record answered to a notice was not taken");
    }
    Ok(())
}

/// Sends up to `limit` notices due through `host`, recording each taken
/// or failed in `store`: how many were due. Each holds its clax's lock in
/// `locks` while it is delivered.
pub async fn send_due_with(
    locks: &ArtifactLocks,
    store: &Arc<Store>,
    host: &dyn AccessHost,
    limit: usize,
    on_rows: &(dyn Fn(&ArtifactId) + Sync),
) -> usize {
    // The key is read (and made, at its first use) only when a notice is
    // due: an idle instance writes nothing here.
    let due = store
        .call(move |st| {
            let due = st.access_notices_due(limit)?;
            let key = match due.is_empty() {
                true => String::new(),
                false => key_hex(&st.access_ticket_key()?.verifying_key()),
            };
            Ok((key, due))
        })
        .await;
    let (key, due): (String, Vec<Due>) = match due {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "the notices owed to the claxen were not read");
            return 0;
        }
    };
    let n = due.len();
    for d in due {
        let sent = d.notice.as_ref().map_or(d.owed.revision, Notice::revision);
        let out = match (&d.notice, ArtifactId::parse(&d.owed.artifact)) {
            (Some(notice), Ok(aid)) => {
                deliver(locks, store, host, &aid, op_of(notice, &key), on_rows).await
            }
            // Nothing to say, or no clax to say it to.
            _ => Ok(()),
        };
        let owed = d.owed.clone();
        let kept = match out {
            Ok(()) | Err(CoreError::NotFound) => {
                store
                    .call(move |st| st.access_notice_taken(&owed, sent))
                    .await
            }
            Err(e) => {
                tracing::warn!(artifact = d.owed.artifact.as_str(), kind = d.owed.kind.as_str(), error = %e, "a notice did not reach its clax's shell");
                store.call(move |st| st.access_notice_failed(&owed)).await
            }
        };
        if let Err(e) = kept {
            tracing::warn!(error = %e, "a notice's send was not recorded");
        }
    }
    n
}

/// [`send_due_with`] through the deployment's host, telling each clax
/// whose rows took a record to its site's copy (`Event::SiteRows`).
pub async fn send_due(s: &AppState, limit: usize) -> usize {
    let events = s.events.clone();
    let on_rows = move |aid: &ArtifactId| {
        events.publish(clax_core::Event::SiteRows {
            artifact_id: aid.as_str().to_string(),
        })
    };
    send_due_with(&s.access_changes, &s.store, &*s.access, limit, &on_rows).await
}

/// The daemon's sender: sends what is due, then waits for the next event
/// (a change that owes a notice publishes one) or the next notice due,
/// at most [`IDLE`]; for as long as the daemon runs.
#[cfg(not(target_arch = "wasm32"))]
pub async fn run(s: AppState) {
    let mut events = s.events.subscribe();
    loop {
        while send_due(&s, BATCH).await == BATCH {}
        let next = s.store.call(|st| st.access_notice_next_try()).await;
        let now = s.store.now_utc();
        let wait = match next {
            Ok(Some(t)) => (t - now).to_std().unwrap_or_default().min(IDLE),
            _ => IDLE,
        };
        tokio::select! {
            r = events.recv() => {
                if matches!(r, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                    return;
                }
            }
            () = tokio::time::sleep(wait) => {}
        }
    }
}

/// The longest the daemon's sender waits between two looks.
#[cfg(not(target_arch = "wasm32"))]
pub const IDLE: std::time::Duration = std::time::Duration::from_secs(15);

/// A shell object's request to record a first pass (rule 6).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FirstPass {
    pub artifact: String,
    /// The session's audit ID.
    pub session: String,
    /// The person's public ID.
    pub person: String,
}

/// The instance's answer to a [`FirstPass`]: whether it recorded it, what
/// it says of the person, and the key it signs tickets with (hex).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireRecorded {
    pub session: String,
    pub person: String,
    pub recorded: bool,
    pub revision: u64,
    pub rights: Option<serde_json::Value>,
    pub named: bool,
    pub instance_key: String,
}

impl WireRecorded {
    pub fn new(r: &Recorded, key: &VerifyingKey) -> WireRecorded {
        WireRecorded {
            session: r.session.clone(),
            person: r.person.clone(),
            recorded: r.recorded,
            revision: r.rights.revision,
            rights: r.rights.rights.as_ref().map(|r| r.to_json()),
            named: r.rights.named,
            instance_key: key_hex(key),
        }
    }

    /// The answer as a shell object takes it, and the instance's key.
    ///
    /// # Errors
    /// `invalid_rights` or `invalid_record` for one that does not parse.
    pub fn parse(&self) -> Result<(Recorded, VerifyingKey)> {
        let rights = (self.rights.as_ref())
            .map(clax_core::rights::Rights::parse_internal)
            .transpose()?;
        Ok((
            Recorded {
                session: self.session.clone(),
                person: self.person.clone(),
                recorded: self.recorded,
                rights: PersonRights {
                    revision: self.revision,
                    rights,
                    named: self.named,
                },
            },
            key_of(&self.instance_key)?,
        ))
    }
}

/// Rule 6: records that `call.session` has a pass at `call.artifact` for
/// `call.person`, unless the session ended, expired or is a removed
/// person's (see `Store::access_record_pass`).
///
/// # Errors
/// `invalid_record` for no artifact ID; `NotFound` for a missing or
/// deleted clax, or no such person; the store's.
pub async fn record_first_pass(s: &AppState, call: FirstPass) -> Result<WireRecorded> {
    let aid = ArtifactId::parse(&call.artifact)
        .map_err(|_| CoreError::invalid("invalid_record", "not an artifact ID"))?;
    s.store
        .call(move |st| {
            let r = st.access_record_pass(&aid, &call.session, &call.person)?;
            Ok(WireRecorded::new(
                &r,
                &st.access_ticket_key()?.verifying_key(),
            ))
        })
        .await
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
