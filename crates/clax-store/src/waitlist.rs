//! General sign-up waitlist for hosted instances with GitHub login:
//! captures email addresses of visitors who want notification when
//! non-GitHub sign-up opens, with a bounded row cap for Durable Object
//! SQLite storage.

use super::Store;
use clax_core::{CoreError, Result};
use rusqlite::params;
use serde::Serialize;

/// Maximum distinct addresses retained in `signup_waitlist` (bounds Durable
/// Object SQLite usage).
pub const MAX_WAITLIST_ENTRIES: i64 = 50_000;

/// One row of `signup_waitlist`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WaitlistEntry {
    pub email: String,
    pub created_at: String,
    pub updated_at: String,
}

/// One page of [`Store::list_waitlist`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WaitlistPage {
    pub total: i64,
    pub entries: Vec<WaitlistEntry>,
    pub next_offset: Option<i64>,
}

fn is_atext(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'/'
                | b'='
                | b'?'
                | b'^'
                | b'_'
                | b'`'
                | b'{'
                | b'|'
                | b'}'
                | b'~'
        )
}

fn invalid_email() -> CoreError {
    CoreError::invalid("invalid_email", "enter a valid email address")
}

/// Validates and canonicalizes a waitlist email address: trimmed, lowercased,
/// ASCII within RFC 5321/5322 bounds, single `@`, no control characters or
/// whitespace, valid local part and domain labels.
///
/// # Errors
/// `invalid_email` when `raw` is not a valid email address.
pub fn validate_waitlist_email(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 254 {
        return Err(invalid_email());
    }
    if trimmed
        .chars()
        .any(|c| !c.is_ascii() || c.is_control() || c.is_whitespace())
    {
        return Err(invalid_email());
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return Err(invalid_email());
    };
    if domain.contains('@') {
        return Err(invalid_email());
    }
    if local.is_empty() || local.len() > 64 {
        return Err(invalid_email());
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return Err(invalid_email());
    }
    if !local.bytes().all(|b| b == b'.' || is_atext(b)) {
        return Err(invalid_email());
    }
    if domain.len() < 3 || domain.len() > 253 {
        return Err(invalid_email());
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return Err(invalid_email());
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return Err(invalid_email());
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(invalid_email());
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(invalid_email());
        }
    }
    let tld = labels.last().expect("labels has at least two elements");
    let tld_lower = tld.to_ascii_lowercase();
    let tld_ok = tld.len() >= 2
        && (tld.bytes().all(|b| b.is_ascii_alphabetic())
            || (tld_lower.starts_with("xn--") && tld_lower.len() >= 6));
    if !tld_ok {
        return Err(invalid_email());
    }
    Ok(format!(
        "{}@{}",
        local.to_ascii_lowercase(),
        domain.to_ascii_lowercase()
    ))
}

impl Store {
    /// Records `raw_email` on the general sign-up waitlist. Idempotent on
    /// canonicalized email (updates `updated_at`, preserves `created_at`).
    ///
    /// # Errors
    /// `invalid_email` for a malformed address; `waitlist_full` when the
    /// waitlist has reached [`MAX_WAITLIST_ENTRIES`] distinct entries.
    pub fn add_waitlist_email(&self, raw_email: &str) -> Result<()> {
        self.add_waitlist_email_capped(raw_email, MAX_WAITLIST_ENTRIES)
    }

    fn add_waitlist_email_capped(&self, raw_email: &str, cap: i64) -> Result<()> {
        let email = validate_waitlist_email(raw_email)?;
        self.with_tx(|tx| {
            let now = self.now();
            let updated = tx.execute(
                "UPDATE signup_waitlist SET updated_at = ?2 WHERE email = ?1",
                params![email, now],
            )?;
            if updated > 0 {
                return Ok(());
            }
            let count: i64 =
                tx.query_row("SELECT COUNT(*) FROM signup_waitlist", [], |r| r.get(0))?;
            if count >= cap {
                return Err(CoreError::invalid(
                    "waitlist_full",
                    "the waitlist is temporarily full",
                ));
            }
            tx.execute(
                "INSERT INTO signup_waitlist (email, created_at, updated_at)
                 VALUES (?1, ?2, ?2)",
                params![email, now],
            )?;
            Ok(())
        })
    }

    /// Lists waitlist entries newest-first, paginated by `limit` (`1..=1000`)
    /// and `offset` (`>= 0`).
    pub fn list_waitlist(&self, limit: i64, offset: i64) -> Result<WaitlistPage> {
        let limit = limit.clamp(1, 1000);
        let offset = offset.max(0);
        self.with_read(|c| {
            let total: i64 =
                c.query_row("SELECT COUNT(*) FROM signup_waitlist", [], |r| r.get(0))?;
            let mut stmt = c.prepare(
                "SELECT email, created_at, updated_at FROM signup_waitlist
                  ORDER BY created_at DESC, email ASC
                  LIMIT ?1 OFFSET ?2",
            )?;
            let entries = stmt
                .query_map(params![limit, offset], |r| {
                    Ok(WaitlistEntry {
                        email: r.get(0)?,
                        created_at: r.get(1)?,
                        updated_at: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let shown = offset.saturating_add(entries.len() as i64);
            let next_offset = (shown < total).then_some(shown);
            Ok(WaitlistPage {
                total,
                entries,
                next_offset,
            })
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::Home;
    use clax_core::working::ManualClock;
    use std::sync::Arc;

    fn store() -> (tempfile::TempDir, Store, Arc<ManualClock>) {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at("2026-10-12T10:00:00Z"));
        let st = Store::open_with_clock(&Home::at(dir.path().join("ax")), clock.clone()).unwrap();
        (dir, st, clock)
    }

    fn code_of(err: CoreError) -> String {
        match err {
            CoreError::Invalid { code, .. } => code.to_string(),
            e => format!("{e:?}"),
        }
    }

    #[test]
    fn validates_and_canonicalizes_waitlist_emails() {
        assert_eq!(
            validate_waitlist_email("  Alice.Smith+tag@Example.COM \n").unwrap(),
            "alice.smith+tag@example.com"
        );
        assert_eq!(
            validate_waitlist_email("user@sub.domain.co.uk").unwrap(),
            "user@sub.domain.co.uk"
        );
        assert_eq!(
            validate_waitlist_email("user@example.xn--p1ai").unwrap(),
            "user@example.xn--p1ai"
        );
        let too_long_local = format!("{}@example.com", "a".repeat(65));
        let too_long_total = format!("{}@{}.com", "a".repeat(64), "b".repeat(190));
        for bad in [
            "",
            "   ",
            "no-at-sign.example.com",
            "a@b@example.com",
            "@example.com",
            "alice@",
            ".alice@example.com",
            "alice.@example.com",
            "al..ice@example.com",
            "alice@localhost",
            "alice@-example.com",
            "alice@example-.com",
            "alice@example.c",
            "alice@example.123",
            "al ice@example.com",
            "alice\r\n@example.com",
            "alice\0@example.com",
            "al\u{00e9}@example.com",
            &too_long_local,
            &too_long_total,
        ] {
            assert_eq!(
                code_of(validate_waitlist_email(bad).unwrap_err()),
                "invalid_email",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn waitlist_upserts_idempotently_paginates_newest_first_and_enforces_cap() {
        let (_dir, st, clock) = store();
        st.add_waitlist_email_capped("Alice@Example.com", 2)
            .unwrap();
        clock.advance(60);
        st.add_waitlist_email_capped("bob@example.com", 2).unwrap();
        clock.advance(60);
        // Re-submitting an existing email succeeds even at cap, updating only updated_at.
        st.add_waitlist_email_capped("  alice@example.com  ", 2)
            .unwrap();
        // A third distinct address is refused when at cap.
        assert_eq!(
            code_of(
                st.add_waitlist_email_capped("carol@example.com", 2)
                    .unwrap_err()
            ),
            "waitlist_full"
        );

        let page1 = st.list_waitlist(1, 0).unwrap();
        assert_eq!(page1.total, 2);
        assert_eq!(page1.next_offset, Some(1));
        assert_eq!(page1.entries.len(), 1);
        assert_eq!(page1.entries[0].email, "bob@example.com");
        assert_eq!(page1.entries[0].created_at, "2026-10-12T10:01:00.000Z");

        let page2 = st.list_waitlist(1, 1).unwrap();
        assert_eq!(page2.total, 2);
        assert_eq!(page2.next_offset, None);
        assert_eq!(page2.entries.len(), 1);
        assert_eq!(page2.entries[0].email, "alice@example.com");
        assert_eq!(page2.entries[0].created_at, "2026-10-12T10:00:00.000Z");
        assert_eq!(page2.entries[0].updated_at, "2026-10-12T10:02:00.000Z");
    }
}
