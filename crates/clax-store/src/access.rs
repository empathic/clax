//! Who reads a clax, and at what level: one clax's access record
//! ([`ClaxAccess`]), who is asking ([`Asker`]), and the one pure decision
//! between them ([`level`]). The store loads a record from its rows
//! ([`Store::clax_access`]); anything else that holds a clax's rows can
//! build one and ask the same question.
//!
//! The rule (the reach rule, `crate::reach`): no one reaches a clax that is
//! deleted or whose maker is revoked (taken down until reinstated). Within
//! an asker's reach (the owner made it, or the asker did) their granted
//! rights apply, and so does a share of it naming them; beyond it (another
//! person made it) only their share does. Then its link's rights apply to anyone, and a site open to the
//! world lets anyone read it.

use super::Store;
use super::hosted::LinkAccess;
use super::reach::Reach;
use super::shares::ShareAccess;
use clax_core::Result;
use clax_core::db::Level;
use clax_core::rights::{RightType, Rights};
use rusqlite::{Connection, OptionalExtension, params};

/// One share of a clax: the person it names (by public ID; `owner` when
/// that is the instance's owner) and what it lets them do there. A share
/// still waiting for a GitHub login names no one and is not one here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub public_id: String,
    pub owner: bool,
    pub access: ShareAccess,
}

/// One clax's access record: everything [`level`] decides by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaxAccess {
    /// The clax's ID.
    pub id: String,
    /// Its maker: `None` for the instance's owner, else a person's public
    /// ID.
    pub maker: Option<String>,
    /// Its maker is revoked: it is taken down until they are reinstated.
    pub taken_down: bool,
    pub deleted: bool,
    /// It has a version (`current_version` above 0). [`level`] does not
    /// ask; a holder's site session does ([`Store::get_artifact`]'s rule).
    pub has_version: bool,
    pub shares: Vec<Share>,
    /// What anyone with its link may do, when it is shared by link.
    pub link: Option<LinkAccess>,
    /// Its site is open to the world (`artifacts.site_access` `world`).
    pub world: bool,
}

/// Who asks to reach a clax.
#[derive(Clone, Copy, Debug)]
pub enum Asker<'a> {
    /// The instance's owner. On a hosted instance (`hosted`) every right at
    /// what the owner made, and elsewhere only the owner's share and the
    /// link; on a local daemon every clax that is not deleted.
    Owner { hosted: bool },
    /// A person, by public ID, with the rights granted to them
    /// ([`Store::person_rights`]), which apply only within their reach.
    Person {
        public_id: &'a str,
        rights: &'a Rights,
    },
    /// A guest: the link's rights alone.
    Guest,
    /// Someone with no session who opened the clax by its link: the link's
    /// rights alone.
    Link,
    /// An anonymous visitor to its site: reads it while the site is open
    /// to the world, and does nothing else.
    Visitor,
}

/// Why [`level`] refuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The clax is deleted, or taken down with its maker.
    Gone,
    /// Nothing the asker holds reaches it for that right.
    NotAdmitted,
}

impl ClaxAccess {
    /// Deleted, or taken down with its maker: no one reaches it.
    pub fn gone(&self) -> bool {
        self.deleted || self.taken_down
    }

    /// Where it lies relative to `person` (a public ID; `None` is the
    /// owner): within the owner's reach when the owner made it, within
    /// everyone's when the owner made it or they did.
    pub fn reach(&self, person: Option<&str>) -> Reach {
        match &self.maker {
            _ if self.gone() => Reach::Gone,
            None => Reach::Within,
            Some(m) if Some(m.as_str()) == person => Reach::Within,
            Some(_) => Reach::Beyond,
        }
    }

    /// Its link's access, while it is not gone.
    pub fn link(&self) -> Option<LinkAccess> {
        self.link.filter(|_| !self.gone())
    }

    /// Whether its site is open to the world, while it is not gone.
    pub fn open_to_world(&self) -> bool {
        self.world && !self.gone()
    }

    /// Whether its link allows `action` of `kind`.
    fn link_allows(&self, (kind, action): (RightType, &str)) -> bool {
        self.link().is_some_and(|l| {
            l.rights(&self.id)
                .allows(kind, action, Some(&self.id), &|_| false)
        })
    }

    /// Whether a share naming the asker (`owner`, else `public_id`) allows
    /// `action` of `kind`.
    fn share_allows(
        &self,
        owner: bool,
        public_id: &str,
        (kind, action): (RightType, &str),
    ) -> bool {
        self.shares
            .iter()
            .filter(|s| {
                if owner {
                    s.owner
                } else {
                    s.public_id == public_id
                }
            })
            .any(|s| {
                s.access
                    .rights(&self.id)
                    .is_ok_and(|r| r.allows(kind, action, Some(&self.id), &|_| false))
            })
    }
}

/// The level at which `asker` may do `right` (`(kind, action)`) at the clax
/// of `record`, or why not. The level is the highest the asker's browser
/// holds on the clax's site, as the `db` capability counts levels: the
/// owner `admin` within the owner's reach (and everywhere on a local
/// daemon), `interact` elsewhere; a person `interact` (a person or owner
/// without a display name is lowered to `view` by who they are, not by
/// this record); a guest, a link holder and a visitor `public`.
///
/// # Errors
/// [`Refusal::Gone`] for a clax that is deleted or taken down (on a local
/// daemon, for the owner, deleted alone); [`Refusal::NotAdmitted`] when
/// nothing the asker holds allows `right` there.
pub fn level(
    record: &ClaxAccess,
    asker: Asker<'_>,
    right: (RightType, &str),
) -> std::result::Result<Level, Refusal> {
    let (kind, action) = right;
    match asker {
        Asker::Owner { hosted: false } if record.deleted => Err(Refusal::Gone),
        Asker::Owner { hosted: false } => Ok(Level::Admin),
        _ if record.gone() => Err(Refusal::Gone),
        Asker::Owner { hosted: true } => match record.reach(None) {
            Reach::Within => Ok(Level::Admin),
            _ if record.share_allows(true, "", right) || record.link_allows(right) => {
                Ok(Level::Interact)
            }
            _ => Err(Refusal::NotAdmitted),
        },
        Asker::Person { public_id, rights } => {
            let granted = match record.reach(Some(public_id)) {
                Reach::Within => {
                    let own = |_: &str| record.maker.as_deref() == Some(public_id);
                    rights.allows(kind, action, Some(&record.id), &own)
                        || record.share_allows(false, public_id, right)
                }
                _ => record.share_allows(false, public_id, right),
            };
            if granted || record.link_allows(right) {
                Ok(Level::Interact)
            } else {
                Err(Refusal::NotAdmitted)
            }
        }
        Asker::Guest | Asker::Link if record.link_allows(right) => Ok(Level::Public),
        Asker::Visitor if record.open_to_world() && right == (RightType::Artifacts, "read") => {
            Ok(Level::Public)
        }
        Asker::Guest | Asker::Link | Asker::Visitor => Err(Refusal::NotAdmitted),
    }
}

/// [`level`] for reading the clax itself (`clax-artifacts` `read`).
///
/// # Errors
/// [`level`]'s.
pub fn read_level(record: &ClaxAccess, asker: Asker<'_>) -> std::result::Result<Level, Refusal> {
    level(record, asker, (RightType::Artifacts, "read"))
}

/// The columns of a record, from `artifacts a` and its maker `m`.
const RECORD_COLUMNS: &str = "a.person, m.person_revoked_at IS NOT NULL, a.deleted_at IS NOT NULL,
     a.current_version > 0, a.link_access, a.site_access";

/// A record from a row whose first columns are [`RECORD_COLUMNS`], with
/// no share.
fn record_of(aid: &str, r: &rusqlite::Row<'_>) -> rusqlite::Result<ClaxAccess> {
    Ok(ClaxAccess {
        id: aid.to_string(),
        maker: r.get(0)?,
        taken_down: r.get(1)?,
        deleted: r.get(2)?,
        has_version: r.get(3)?,
        shares: Vec::new(),
        link: r
            .get::<_, Option<String>>(4)?
            .as_deref()
            .and_then(LinkAccess::parse),
        world: r.get::<_, Option<String>>(5)?.as_deref() == Some("world"),
    })
}

/// Clax `aid`'s record without its shares, in one read, for the questions
/// that need none ([`ClaxAccess::reach`], [`ClaxAccess::link`],
/// [`ClaxAccess::open_to_world`]); `None` when no artifact has that ID.
pub(crate) fn record_in(c: &Connection, aid: &str) -> Result<Option<ClaxAccess>> {
    Ok(c.prepare_cached(&format!(
        "SELECT {RECORD_COLUMNS}
           FROM artifacts a LEFT JOIN viewers m ON m.public_id = a.person
          WHERE a.id = ?1"
    ))?
    .query_row(params![aid], |r| record_of(aid, r))
    .optional()?)
}

impl Store {
    /// Clax `aid`'s access record, its shares included, in one read;
    /// `None` when no artifact has that ID.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_access(&self, aid: &str) -> Result<Option<ClaxAccess>> {
        self.with_read(|c| {
            let mut q = c.prepare_cached(&format!(
                "SELECT {RECORD_COLUMNS}, v.public_id, v.owner, s.access
                   FROM artifacts a LEFT JOIN viewers m ON m.public_id = a.person
                   LEFT JOIN artifact_shares s ON s.artifact_id = a.id
                   LEFT JOIN viewers v ON v.id = s.viewer_id
                  WHERE a.id = ?1"
            ))?;
            let mut rows = q.query(params![aid])?;
            let mut record: Option<ClaxAccess> = None;
            while let Some(r) = rows.next()? {
                let rec = match &mut record {
                    Some(rec) => rec,
                    None => record.insert(record_of(aid, r)?),
                };
                let share: (Option<String>, Option<bool>, Option<String>) =
                    (r.get(6)?, r.get(7)?, r.get(8)?);
                if let (Some(public_id), Some(owner), Some(access)) = share
                    && let Some(access) = ShareAccess::parse(&access)
                {
                    rec.shares.push(Share {
                        public_id,
                        owner,
                        access,
                    });
                }
            }
            Ok(record)
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const AID: &str = "7q3k9mzx2b4t";

    fn record(maker: Option<&str>) -> ClaxAccess {
        ClaxAccess {
            id: AID.into(),
            maker: maker.map(str::to_string),
            taken_down: false,
            deleted: false,
            has_version: true,
            shares: Vec::new(),
            link: None,
            world: false,
        }
    }

    fn read(r: &ClaxAccess, asker: Asker<'_>) -> std::result::Result<Level, Refusal> {
        read_level(r, asker)
    }

    #[test]
    fn each_asker_reads_at_its_level_or_is_refused() {
        let reader = Rights::preset(clax_core::rights::PRESET_READER).unwrap();
        let none = Rights::parse(&serde_json::json!([])).unwrap();
        let sam = |rights| Asker::Person {
            public_id: "sam",
            rights,
        };
        let hosted = Asker::Owner { hosted: true };

        let owners = record(None);
        assert_eq!(read(&owners, hosted), Ok(Level::Admin));
        assert_eq!(read(&owners, sam(&reader)), Ok(Level::Interact));
        assert_eq!(read(&owners, sam(&none)), Err(Refusal::NotAdmitted));
        let mut shared = owners.clone();
        shared.shares.push(Share {
            public_id: "sam".into(),
            owner: false,
            access: ShareAccess::Viewer,
        });
        assert_eq!(read(&shared, sam(&none)), Ok(Level::Interact));
        assert_eq!(
            level(&shared, sam(&none), (RightType::Artifacts, "delete")),
            Err(Refusal::NotAdmitted)
        );
        for asker in [Asker::Guest, Asker::Link, Asker::Visitor] {
            assert_eq!(read(&owners, asker), Err(Refusal::NotAdmitted));
        }

        let mut mias = record(Some("mia"));
        assert_eq!(read(&mias, hosted), Err(Refusal::NotAdmitted));
        assert_eq!(read(&mias, sam(&reader)), Err(Refusal::NotAdmitted));
        assert_eq!(
            read(&mias, Asker::Owner { hosted: false }),
            Ok(Level::Admin)
        );
        mias.shares.push(Share {
            public_id: "sam".into(),
            owner: false,
            access: ShareAccess::Viewer,
        });
        assert_eq!(read(&mias, sam(&none)), Ok(Level::Interact));
        mias.world = true;
        assert_eq!(read(&mias, Asker::Visitor), Ok(Level::Public));
        assert_eq!(
            level(&mias, Asker::Visitor, (RightType::Comments, "read")),
            Err(Refusal::NotAdmitted)
        );
        mias.link = Some(LinkAccess::Viewer);
        assert_eq!(read(&mias, hosted), Ok(Level::Interact));
        assert_eq!(read(&mias, Asker::Guest), Ok(Level::Public));
        assert_eq!(
            level(&mias, Asker::Link, (RightType::Comments, "write")),
            Err(Refusal::NotAdmitted)
        );

        mias.taken_down = true;
        for asker in [hosted, sam(&none), Asker::Guest, Asker::Visitor] {
            assert_eq!(read(&mias, asker), Err(Refusal::Gone));
        }
        assert_eq!(
            read(&mias, Asker::Owner { hosted: false }),
            Ok(Level::Admin)
        );
        mias.deleted = true;
        assert_eq!(
            read(&mias, Asker::Owner { hosted: false }),
            Err(Refusal::Gone)
        );
    }
}
