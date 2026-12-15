//! Who was admitted to an artifact's site served by a store of its own
//! (migration 74): each site code the instance handed to that store, by
//! its artifact, its holder and the browser session it was bound to (the
//! cookie's SHA-256, never the cookie), with when. The instance re-sends
//! these holders' rows ([`Store::export_holder`]) to that store whenever
//! who may read changes, so a revocation reaches the copy; the rows outlive
//! a restart of the instance.

use super::Store;
use crate::site_sessions::Holder;
use clax_core::{ArtifactId, Result};
use rusqlite::params;

/// One admission: a holder let into artifact `artifact_id`'s own site,
/// bound to browser session `browser_session` (when made from one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    pub artifact_id: String,
    pub holder: Holder,
    pub browser_session: Option<String>,
    pub admitted_at: String,
}

fn admission(r: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Admission>> {
    let (artifact_id, kind, who, browser, at): (String, String, String, String, String) =
        (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
    let who = Some(who).filter(|w| !w.is_empty());
    Ok(Holder::from_parts(&kind, who).map(|holder| Admission {
        artifact_id,
        holder,
        browser_session: Some(browser).filter(|b| !b.is_empty()),
        admitted_at: at,
    }))
}

const SELECT: &str =
    "SELECT artifact_id, holder_kind, holder, browser_session, admitted_at FROM clax_admissions";

impl Store {
    /// Records that `holder`, bound to `browser_session` (its cookie's
    /// SHA-256) when made from one, was admitted to artifact `aid`'s own
    /// site now; a second admission of the same updates its time.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_admit(
        &self,
        aid: &ArtifactId,
        holder: &Holder,
        browser_session: Option<&str>,
    ) -> Result<()> {
        let (kind, who) = holder.parts();
        let now = self.now();
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO clax_admissions
                    (artifact_id, holder_kind, holder, browser_session, admitted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (artifact_id, holder_kind, holder, browser_session)
                 DO UPDATE SET admitted_at = excluded.admitted_at",
                params![
                    aid.as_str(),
                    kind,
                    who.unwrap_or(""),
                    browser_session.unwrap_or(""),
                    now
                ],
            )?;
            Ok(())
        })
    }

    /// The admissions of the artifacts `aids`, or of every artifact with
    /// `None`, by artifact.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_admissions(&self, aids: Option<&[String]>) -> Result<Vec<Admission>> {
        self.with_read(|c| {
            let mut out = Vec::new();
            match aids {
                None => {
                    let mut stmt = c.prepare(&format!("{SELECT} ORDER BY artifact_id"))?;
                    for a in stmt.query_map([], admission)? {
                        out.extend(a?);
                    }
                }
                Some(aids) => {
                    let mut stmt = c.prepare_cached(&format!("{SELECT} WHERE artifact_id = ?1"))?;
                    for aid in aids {
                        for a in stmt.query_map(params![aid], admission)? {
                            out.extend(a?);
                        }
                    }
                }
            }
            Ok(out)
        })
    }

    /// Forgets admission `a` (its browser session ended: nothing it let in
    /// can read again).
    ///
    /// # Errors
    /// The database's.
    pub fn clax_forget_admission(&self, a: &Admission) -> Result<()> {
        let (kind, who) = a.holder.parts();
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM clax_admissions WHERE artifact_id = ?1 AND holder_kind = ?2
                    AND holder = ?3 AND browser_session = ?4",
                params![
                    a.artifact_id,
                    kind,
                    who.unwrap_or(""),
                    a.browser_session.as_deref().unwrap_or("")
                ],
            )?;
            Ok(())
        })
    }

    /// Forgets every admission of artifact `aid` (it was deleted, and its
    /// own store erased).
    ///
    /// # Errors
    /// The database's.
    pub fn clax_forget(&self, aid: &str) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM clax_admissions WHERE artifact_id = ?1",
                params![aid],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::test_util::{artifact, store};

    #[test]
    fn an_admission_is_kept_once_per_holder_and_browser_and_forgotten() {
        let (_d, st) = store();
        let a = artifact(&st, None);
        let b = artifact(&st, None);
        let sam = Holder::Person("u_sam".into());
        st.clax_admit(&a, &sam, Some("sha-1")).unwrap();
        st.clax_admit(&a, &sam, Some("sha-1")).unwrap();
        st.clax_admit(&a, &Holder::Link, None).unwrap();
        st.clax_admit(&b, &Holder::Owner, None).unwrap();
        let of_a = st.clax_admissions(Some(&[a.as_str().to_string()])).unwrap();
        assert_eq!(of_a.len(), 2, "{of_a:?}");
        assert!(
            of_a.iter()
                .any(|x| x.holder == Holder::Link && x.browser_session.is_none())
        );
        assert!(
            of_a.iter()
                .any(|x| x.holder == sam && x.browser_session.as_deref() == Some("sha-1"))
        );
        assert_eq!(st.clax_admissions(None).unwrap().len(), 3);
        let sams = of_a.iter().find(|x| x.holder == sam).unwrap();
        st.clax_forget_admission(sams).unwrap();
        assert_eq!(
            st.clax_admissions(Some(&[a.as_str().to_string()]))
                .unwrap()
                .len(),
            1
        );
        st.clax_forget(a.as_str()).unwrap();
        assert_eq!(st.clax_admissions(None).unwrap().len(), 1, "b's stays");
    }
}
