//! What the instance owes each clax's shell object, and what it answers
//! one (the access design of 2026-12-17, "Access lives with the clax",
//! rules 6 to 9 and 13).
//!
//! - **Revision.** `viewers.access_revision` rises, by a trigger
//!   (migration 78), in the transaction of every change of what a site
//!   reads of a viewer: their being a person, their removal or
//!   reinstatement, their rights, their display name. What the instance
//!   says of a viewer at a revision is [`PersonRights`]: their rights as
//!   set, without their shares (`None` for a removed person and for a
//!   guest; the owner's are whole), and whether they have a display name.
//! - **First passes** (rule 6). [`Store::access_record_pass`] records that
//!   a browser session has a pass at a clax (`access_passes_at`), and
//!   refuses for a session that ended, expired, or is a removed person's.
//!   The record goes when the session ends.
//! - **Notices owed** (rules 7, 8, 9 and 13), each written by a trigger in
//!   the transaction of the change that owes it, to the claxen whose
//!   record moved or is moving to their shell object (`clax_access_moved`;
//!   one that moves later imports the instance's rows as they are):
//!   - a viewer's change: a `person` notice to each clax a live session of
//!     theirs was recorded at and each clax shared with them;
//!   - a person's removal or reinstatement: a `maker` notice to each clax
//!     they made, too;
//!   - a browser session ended, or deleted while live (a viewer folded
//!     into another): a `session` notice to each clax it was recorded at.
//!     A session that expires owes none.
//!
//!   A notice owed again replaces the one before, due at once. What a
//!   notice says is read when it is sent ([`Store::access_notices_due`]):
//!   the viewer as they are now, at their current revision, so a late or
//!   repeated one says nothing older than the shell object may hold, which
//!   ignores a revision no larger than its own. It is kept until its shell
//!   object took it ([`Store::access_notice_taken`], which keeps one owed
//!   again since at a larger revision), and tried again after a failure
//!   with a backoff ([`Store::access_notice_failed`]).
//! - **Tickets.** [`Store::access_ticket`] signs, with the instance's key
//!   ([`Store::access_ticket_key`]), what it says of a live session's
//!   viewer, so a shell object never owed a notice learns the same.
//!
//! A session is named to a shell object by its audit ID
//! ([`super::hosted::browser_session_id`]), never by its cookie's hash.

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;

use super::Store;
use super::hosted::browser_session_id;
use super::shell_access::Recorded;
use clax_core::access::{PersonRights, SignedTicket, TICKET_LIFE_S, TicketClaims};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};

/// The wait before a notice whose send failed is due again, after its
/// first failure; it doubles after each failure in a row, up to
/// [`NOTICE_RETRY_MAX`].
pub const NOTICE_RETRY_BASE: std::time::Duration = std::time::Duration::from_secs(15);
/// The longest wait before a notice whose send failed is due again.
pub const NOTICE_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(1800);

/// The wait after `failures` failures in a row (at least 1).
fn retry_in(failures: u32) -> std::time::Duration {
    let doublings = failures.saturating_sub(1).min(16);
    NOTICE_RETRY_BASE
        .saturating_mul(1 << doublings)
        .min(NOTICE_RETRY_MAX)
}

/// What a notice is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    /// Rule 8: what the instance says of a person.
    Person,
    /// Rule 13: the clax's maker was removed or reinstated.
    Maker,
    /// Rule 7: a session ended.
    Session,
}

impl NoticeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NoticeKind::Person => "person",
            NoticeKind::Maker => "maker",
            NoticeKind::Session => "session",
        }
    }

    fn parse(s: &str) -> Option<NoticeKind> {
        match s {
            "person" => Some(NoticeKind::Person),
            "maker" => Some(NoticeKind::Maker),
            "session" => Some(NoticeKind::Session),
            _ => None,
        }
    }
}

/// A notice owed: to clax `artifact`, of `kind`, about `subject` (a
/// viewer's public ID, or a session's audit ID), owed at `revision` (the
/// viewer's; 0 for a session).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owed {
    pub artifact: String,
    pub kind: NoticeKind,
    pub subject: String,
    pub revision: u64,
}

/// What a notice says, read when it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Rule 8.
    Person {
        person: String,
        rights: PersonRights,
    },
    /// Rule 13: at the maker's revision, `down` while they are removed.
    Maker { revision: u64, down: bool },
    /// Rule 7, sent at `at` (Unix seconds).
    Session { session: String, at: i64 },
}

impl Notice {
    /// The revision a delivery of it settles: a notice owed at this
    /// revision or a smaller one is taken by it.
    pub fn revision(&self) -> u64 {
        match self {
            Notice::Person { rights, .. } => rights.revision,
            Notice::Maker { revision, .. } => *revision,
            Notice::Session { .. } => 0,
        }
    }
}

/// A notice due now, and what it says: `None` when it has nothing to say
/// (its viewer is gone), and is taken as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    pub owed: Owed,
    pub notice: Option<Notice>,
}

/// What the instance says of a viewer, and whether they are a removed
/// person.
struct Facts {
    viewer_id: String,
    public_id: String,
    rights: PersonRights,
    removed: bool,
}

/// [`Facts`] of the viewer whose `column` (`id` or `public_id`) is `key`.
fn facts(c: &Connection, column: &str, key: &str) -> Result<Option<Facts>> {
    let row: Option<(String, String, u64, bool, bool, bool, bool)> = c
        .prepare_cached(&format!(
            "SELECT id, public_id, access_revision, owner, person,
                    person_revoked_at IS NOT NULL, display_name IS NOT NULL
               FROM viewers WHERE {column} = ?1"
        ))?
        .query_row(params![key], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .optional()?;
    let Some((viewer_id, public_id, revision, owner, person, removed, named)) = row else {
        return Ok(None);
    };
    let rights = if owner || (person && !removed) {
        Some(super::people::stored_rights_of_row(c, &viewer_id)?)
    } else {
        None
    };
    Ok(Some(Facts {
        viewer_id,
        public_id,
        rights: PersonRights {
            revision,
            rights,
            named,
        },
        removed: person && removed && !owner,
    }))
}

/// A browser session's row: its cookie's SHA-256, its viewer, whether it
/// ended, and its expiry (RFC 3339).
struct SessionRow {
    sha256: String,
    viewer_id: String,
    ended: bool,
    expires_at: String,
}

fn session_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        sha256: r.get(0)?,
        viewer_id: r.get(1)?,
        ended: r.get(2)?,
        expires_at: r.get(3)?,
    })
}

const SESSION_COLUMNS: &str = "sha256, viewer_id, ended_at IS NOT NULL, expires_at";

/// [`SESSION_COLUMNS`] of a local daemon's owner browser session
/// (`owner_browser_sessions`), its viewer the owner's.
const OWNER_SESSION_COLUMNS: &str =
    "sha256, COALESCE((SELECT id FROM viewers WHERE owner = 1 LIMIT 1), ''),
     ended_at IS NOT NULL, expires_at";

/// The audit ID of the daemon's own session: the owner, asking with the
/// daemon's token rather than a browser session of theirs (the access
/// design of 2026-12-17, "Callers and routes outside the rules"). It never
/// ends; its passes' re-proof keeps them fresh.
pub const DAEMON_SESSION: &str = "daemon";

/// The daemon's own session's row ([`DAEMON_SESSION`]): the owner's.
const DAEMON_SESSION_COLUMNS: &str =
    "'daemon', COALESCE((SELECT id FROM viewers WHERE owner = 1 LIMIT 1), ''),
     0, '9999-12-31T00:00:00Z'";

/// The audit ID of a local daemon's owner browser session whose cookie's
/// SHA-256 is `sha256`: `owner-` and its first 20 hex digits.
pub fn owner_session_id(sha256: &str) -> String {
    format!("owner-{}", &sha256[..sha256.len().min(20)])
}

/// The session whose audit ID is `session` (`browser-` and the first 20
/// hex digits of its cookie's SHA-256); `None` for no such session, or
/// for two (the ID names neither).
fn session_by_id(c: &Connection, session: &str) -> Result<Option<SessionRow>> {
    if session == DAEMON_SESSION {
        return Ok(c
            .query_row(&format!("SELECT {DAEMON_SESSION_COLUMNS}"), [], session_row)
            .optional()?
            .filter(|r| !r.viewer_id.is_empty()));
    }
    let (prefix, table, columns) = match session.split_once('-') {
        Some(("browser", p)) => (p, "browser_sessions", SESSION_COLUMNS),
        Some(("owner", p)) => (p, "owner_browser_sessions", OWNER_SESSION_COLUMNS),
        _ => return Ok(None),
    };
    if prefix.len() != 20
        || !prefix
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Ok(None);
    }
    // Every digit is below 'g': the range is the prefix's.
    let mut q = c.prepare_cached(&format!(
        "SELECT {columns} FROM {table}
          WHERE sha256 >= ?1 AND sha256 < ?1 || 'g' LIMIT 2"
    ))?;
    let mut rows: Vec<SessionRow> = q
        .query_map(params![prefix], session_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(if rows.len() == 1 { rows.pop() } else { None })
}

/// Unix seconds of an RFC 3339 time; `None` for one that does not parse.
fn unix(t: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(t)
        .ok()
        .map(|t| t.timestamp())
}

impl Store {
    /// Whether `row` is live at `now` (Unix seconds) for `who`: not ended,
    /// not expired, and not a removed person's.
    fn session_live(row: &SessionRow, who: &Facts, now: i64) -> bool {
        !row.ended && unix(&row.expires_at).is_some_and(|e| e > now) && !who.removed
    }

    /// What the instance says of the viewer of public ID `person`
    /// ([`PersonRights`]); `None` for no such viewer.
    ///
    /// # Errors
    /// The database's.
    pub fn access_person(&self, person: &str) -> Result<Option<PersonRights>> {
        self.with_read(|c| Ok(facts(c, "public_id", person)?.map(|f| f.rights)))
    }

    /// The cookie SHA-256 of the hosted browser session whose audit ID is
    /// `session` (`browser-` and 20 hex digits); `None` for any other ID,
    /// or one that names no session or two.
    ///
    /// # Errors
    /// The database's.
    pub fn access_browser_session_sha(&self, session: &str) -> Result<Option<String>> {
        if !session.starts_with("browser-") {
            return Ok(None);
        }
        self.with_read(|c| Ok(session_by_id(c, session)?.map(|r| r.sha256)))
    }

    /// Rule 6: records that `session` (an audit ID) has a pass at clax
    /// `aid`, for `person` (a public ID), while the session is live and
    /// theirs; the answer says whether it recorded it, with what the
    /// instance says of `person` either way.
    ///
    /// # Errors
    /// `NotFound` for a missing or deleted clax, or no such person; the
    /// database's.
    pub fn access_record_pass(
        &self,
        aid: &ArtifactId,
        session: &str,
        person: &str,
    ) -> Result<Recorded> {
        let (now, at) = (self.now_utc().timestamp(), self.now());
        self.with_tx(|tx| {
            let live: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1 AND deleted_at IS NULL)",
                params![aid.as_str()],
                |r| r.get(0),
            )?;
            if !live {
                return Err(CoreError::NotFound);
            }
            let who = facts(tx, "public_id", person)?.ok_or(CoreError::NotFound)?;
            let row = session_by_id(tx, session)?
                .filter(|r| r.viewer_id == who.viewer_id && Store::session_live(r, &who, now));
            if let Some(row) = &row {
                tx.execute(
                    "INSERT OR IGNORE INTO access_passes_at (sha256, artifact_id, recorded_at)
                     VALUES (?1, ?2, ?3)",
                    params![row.sha256, aid.as_str(), at],
                )?;
            }
            Ok(Recorded {
                session: session.to_string(),
                person: who.public_id,
                recorded: row.is_some(),
                rights: who.rights,
            })
        })
    }

    /// A ticket for the live browser session whose cookie's SHA-256 is
    /// `sha256`, signed by the instance's key, and what it says; `None`
    /// for a session that ended or expired, or a removed person's. It
    /// lives [`TICKET_LIFE_S`], never past its session's expiry.
    ///
    /// # Errors
    /// The database's; `invalid_claims` for a viewer a ticket cannot carry.
    pub fn access_ticket(&self, sha256: &str) -> Result<Option<(SignedTicket, TicketClaims)>> {
        self.ticket_of(sha256, Some(false))
    }

    /// [`Store::access_ticket`] for a local daemon's owner browser session
    /// (`owner_browser_sessions`), whose cookie's SHA-256 is `sha256`: the
    /// session is named [`owner_session_id`], its person the owner.
    ///
    /// # Errors
    /// As [`Store::access_ticket`]'s.
    pub fn access_owner_ticket(
        &self,
        sha256: &str,
    ) -> Result<Option<(SignedTicket, TicketClaims)>> {
        self.owner_viewer(false)?;
        self.ticket_of(sha256, Some(true))
    }

    /// [`Store::access_ticket`] for the daemon's own session
    /// ([`DAEMON_SESSION`]): the owner asking with the daemon's token. Its
    /// session expires with the ticket's re-proof, a day on.
    ///
    /// # Errors
    /// As [`Store::access_ticket`]'s.
    pub fn access_daemon_ticket(&self) -> Result<Option<(SignedTicket, TicketClaims)>> {
        self.owner_viewer(false)?;
        self.ticket_of(DAEMON_SESSION, None)
    }

    /// The ticket of a browser session (`Some(false)`), a local daemon's
    /// owner browser session (`Some(true)`) or the daemon's own (`None`).
    fn ticket_of(
        &self,
        sha256: &str,
        owner: Option<bool>,
    ) -> Result<Option<(SignedTicket, TicketClaims)>> {
        let key = self.access_ticket_key()?;
        let now = self.now_utc().timestamp();
        let (table, columns) = match owner {
            Some(true) => ("owner_browser_sessions", OWNER_SESSION_COLUMNS),
            Some(false) => ("browser_sessions", SESSION_COLUMNS),
            None => ("", DAEMON_SESSION_COLUMNS),
        };
        let claims = self.with_read(|c| {
            let row = match owner {
                None => session_by_id(c, DAEMON_SESSION)?,
                Some(_) => c
                    .prepare_cached(&format!("SELECT {columns} FROM {table} WHERE sha256 = ?1"))?
                    .query_row(params![sha256], session_row)
                    .optional()?,
            };
            let Some(row) = row else { return Ok(None) };
            let Some(who) = facts(c, "id", &row.viewer_id)? else {
                return Ok(None);
            };
            if !Store::session_live(&row, &who, now) {
                return Ok(None);
            }
            Ok(Some(TicketClaims {
                session: match owner {
                    Some(true) => owner_session_id(&row.sha256),
                    Some(false) => browser_session_id(&row.sha256),
                    None => DAEMON_SESSION.to_string(),
                },
                person: who.public_id,
                person_rights: who.rights,
                issued: now,
                session_expires: match owner {
                    None => now + 24 * 3600,
                    Some(_) => unix(&row.expires_at).unwrap_or(now),
                },
            }))
        })?;
        let Some(claims) = claims else {
            return Ok(None);
        };
        let signed = key
            .sign_ticket(&claims)
            .map_err(|e| CoreError::invalid("invalid_claims", e.to_string()))?;
        Ok(Some((signed, claims)))
    }

    /// At most `limit` notices due now by the store's clock, soonest
    /// first, each with what it says now (see the module docs).
    ///
    /// # Errors
    /// The database's.
    pub fn access_notices_due(&self, limit: usize) -> Result<Vec<Due>> {
        let (now, at) = (self.now(), self.now_utc().timestamp());
        self.with_read(|c| {
            let mut q = c.prepare_cached(
                "SELECT artifact_id, kind, subject, revision FROM access_notices_owed
                  WHERE next_try <= ?1
                  ORDER BY next_try, artifact_id, kind, subject LIMIT ?2",
            )?;
            let owed: Vec<(String, String, String, u64)> = q
                .query_map(params![now, limit as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = Vec::with_capacity(owed.len());
            for (artifact, kind, subject, revision) in owed {
                let Some(kind) = NoticeKind::parse(&kind) else {
                    continue;
                };
                let notice = match kind {
                    NoticeKind::Session => Some(Notice::Session {
                        session: subject.clone(),
                        at,
                    }),
                    NoticeKind::Person => {
                        facts(c, "public_id", &subject)?.map(|f| Notice::Person {
                            person: f.public_id,
                            rights: f.rights,
                        })
                    }
                    NoticeKind::Maker => facts(c, "public_id", &subject)?.map(|f| Notice::Maker {
                        revision: f.rights.revision,
                        down: f.removed,
                    }),
                };
                out.push(Due {
                    owed: Owed {
                        artifact,
                        kind,
                        subject,
                        revision,
                    },
                    notice,
                });
            }
            Ok(out)
        })
    }

    /// Records that `owed`'s shell object took it, sent at `revision`
    /// ([`Notice::revision`]): it is no longer owed, unless it was owed
    /// again since at a larger revision.
    ///
    /// # Errors
    /// The database's.
    pub fn access_notice_taken(&self, owed: &Owed, revision: u64) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM access_notices_owed
                  WHERE artifact_id = ?1 AND kind = ?2 AND subject = ?3 AND revision <= ?4",
                params![owed.artifact, owed.kind.as_str(), owed.subject, revision],
            )?;
            Ok(())
        })
    }

    /// Records that sending `owed` failed now: it is not due again before
    /// a wait of [`NOTICE_RETRY_BASE`], doubled after each failure in a
    /// row, at most [`NOTICE_RETRY_MAX`].
    ///
    /// # Errors
    /// The database's.
    pub fn access_notice_failed(&self, owed: &Owed) -> Result<()> {
        let now = self.now_utc();
        self.with_tx(|tx| {
            let key = params![owed.artifact, owed.kind.as_str(), owed.subject];
            let failures: Option<u32> = tx
                .query_row(
                    "SELECT attempts FROM access_notices_owed
                      WHERE artifact_id = ?1 AND kind = ?2 AND subject = ?3",
                    key,
                    |r| r.get(0),
                )
                .optional()?;
            let Some(failures) = failures.map(|n| n.saturating_add(1)) else {
                return Ok(());
            };
            let wait =
                chrono::Duration::from_std(retry_in(failures)).unwrap_or(chrono::Duration::MAX);
            let next = clax_core::time::stamp(now.checked_add_signed(wait).unwrap_or(now));
            tx.execute(
                "UPDATE access_notices_owed SET attempts = ?4, next_try = ?5
                  WHERE artifact_id = ?1 AND kind = ?2 AND subject = ?3",
                params![
                    owed.artifact,
                    owed.kind.as_str(),
                    owed.subject,
                    failures,
                    next
                ],
            )?;
            Ok(())
        })
    }

    /// When the next owed notice is due: now, by the store's clock, when
    /// one is due already; `None` when none is owed.
    ///
    /// # Errors
    /// The database's.
    pub fn access_notice_next_try(&self) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
        let first: Option<String> = self.with_read(|c| {
            Ok(
                c.query_row("SELECT MIN(next_try) FROM access_notices_owed", [], |r| {
                    r.get(0)
                })?,
            )
        })?;
        let now = self.now_utc();
        Ok(first.map(|t| {
            chrono::DateTime::parse_from_rfc3339(&t)
                .map(|t| t.to_utc())
                .unwrap_or(now)
                .max(now)
        }))
    }
}

/// The end of a ticket's life issued under `claims`: [`TICKET_LIFE_S`]
/// after its issue, never past its session's expiry.
pub fn ticket_expires(claims: &TicketClaims) -> i64 {
    (claims.issued + TICKET_LIFE_S).min(claims.session_expires)
}
