//! Whose artifact is whose: the reach rule's one question. An artifact is
//! [`Reach::Within`] a person's reach when the owner made it (so everyone
//! reaches the owner's artifacts) or the person made it themselves,
//! [`Reach::Beyond`] it when another person made it (the owner, `person:
//! None`, reaches only what the owner made), and
//! [`Reach::Gone`] for anyone when it does not exist, is deleted, or was
//! made by a person who is revoked: a revoked maker's pages are taken down
//! until they are reinstated.

use super::Store;
use clax_core::attribution::rights_person;
use clax_core::rights::Rights;
use clax_core::{CoreError, Result};
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

/// Where an artifact lies relative to a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// No live artifact by that ID, or its maker is revoked.
    Gone,
    /// The owner's own, or the person's own.
    Within,
    /// Someone else's.
    Beyond,
}

/// Where an artifact lies relative to a person, and who made it, read
/// together ([`Store::places_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// [`Store::reach`] of it.
    pub reach: Reach,
    /// Whether the owner made it, a deleted one too
    /// ([`Store::artifact_created_by`] of `None`).
    pub owners: bool,
    /// Whether the person made it, a deleted one too
    /// ([`Store::artifact_created_by`] of them; the owner's for `None`).
    pub theirs: bool,
}

/// The artifacts the history names that are gone from the store, each
/// with its `artifact.create` step's actor and body (null when the history
/// holds none).
const PURGED_MAKERS: &str = "SELECT g.id, e.actor, e.body
       FROM (SELECT artifact_id AS id FROM audit_events WHERE artifact_id IS NOT NULL
             UNION SELECT artifact2_id FROM audit_events WHERE artifact2_id IS NOT NULL) g
       LEFT JOIN audit_events e ON e.artifact_id = g.id AND e.kind = 'artifact.create'
      WHERE NOT EXISTS (SELECT 1 FROM artifacts a WHERE a.id = g.id)
      GROUP BY g.id";

/// Where a live artifact's row (`None`: there is none) lies relative to
/// `person`: its maker as recorded, and whether they are revoked. `*owner`
/// (and NULL, from before authors were required) is the owner's.
fn reach_of(row: Option<(Option<String>, bool)>, person: Option<&str>) -> Reach {
    match row {
        None | Some((_, true)) => Reach::Gone,
        Some((maker, false)) => match rights_person(maker.as_deref()) {
            None => Reach::Within,
            Some(maker) if Some(maker) == person => Reach::Within,
            Some(_) => Reach::Beyond,
        },
    }
}

impl Store {
    /// Where artifact `aid` lies relative to `person` (a viewer's public
    /// ID; `None` is the owner).
    pub fn reach(&self, aid: &str, person: Option<&str>) -> Result<Reach> {
        self.with_read(|c| {
            let row: Option<(Option<String>, bool)> = c
                .prepare_cached(
                    "SELECT a.person, m.person_revoked_at IS NOT NULL FROM artifacts a
                       LEFT JOIN viewers m ON m.public_id = a.person
                      WHERE a.id = ?1 AND a.deleted_at IS NULL",
                )?
                .query_row(params![aid], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            Ok(reach_of(row, person))
        })
    }

    /// The [`Place`] of each of `aids` relative to `person`, by ID, in one
    /// read: what [`Store::reach`] and [`Store::artifact_created_by`] say
    /// of each, for a caller that asks of many.
    ///
    /// # Errors
    /// The store's.
    pub fn places_of(
        &self,
        aids: &[String],
        person: Option<&str>,
    ) -> Result<HashMap<String, Place>> {
        self.with_read(|c| {
            let mut st = c.prepare_cached(
                "SELECT j.value, a.id IS NOT NULL, a.deleted_at IS NOT NULL, a.person,
                        m.person_revoked_at IS NOT NULL
                   FROM json_each(?1) j
                   LEFT JOIN artifacts a ON a.id = j.value
                   LEFT JOIN viewers m ON m.public_id = a.person",
            )?;
            let mut rows = st.query(params![super::feedback::id_array(aids)])?;
            let mut out = HashMap::with_capacity(aids.len());
            while let Some(r) = rows.next()? {
                let (held, deleted): (bool, bool) = (r.get(1)?, r.get(2)?);
                let maker: Option<String> = r.get(3)?;
                let owners = held && rights_person(maker.as_deref()).is_none();
                let place = Place {
                    owners,
                    theirs: match person {
                        Some(p) => held && maker.as_deref() == Some(p),
                        None => owners,
                    },
                    reach: match (held && !deleted, r.get(4)?) {
                        (true, gone) => reach_of(Some((maker, gone)), person),
                        (false, _) => Reach::Gone,
                    },
                };
                out.insert(r.get(0)?, place);
            }
            Ok(out)
        })
    }

    /// Whether artifact `aid` is taken down: its maker is revoked. A
    /// missing one is not (its routes answer it as missing).
    pub fn taken_down(&self, aid: &str) -> Result<bool> {
        self.taken_down_where("a.id = ?1", aid)
    }

    /// Whether the artifact asset `asset_id` belongs to is taken down
    /// ([`Store::taken_down`]).
    pub fn asset_taken_down(&self, asset_id: &str) -> Result<bool> {
        self.taken_down_where(
            "a.id = (SELECT s.artifact_id FROM assets s WHERE s.id = ?1)",
            asset_id,
        )
    }

    fn taken_down_where(&self, which: &str, id: &str) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.prepare_cached(&format!(
                "SELECT EXISTS (SELECT 1 FROM artifacts a JOIN viewers m ON m.public_id = a.person
                                 WHERE m.person_revoked_at IS NOT NULL AND {which})"
            ))?
            .query_row(params![id], |r| r.get(0))?)
        })
    }

    /// Every artifact that may lie beyond the owner's reach: each one a
    /// person made, deleted ones included, and each one the history names
    /// that is gone from the store (purged), unless its `artifact.create`
    /// step was the owner's or an owner's agent's. A purged page whose
    /// maker the history does not tell is counted too.
    pub fn artifacts_made_by_people(&self) -> Result<Vec<String>> {
        use clax_core::audit::Actor;
        self.with_read(|c| {
            let mut st = c.prepare_cached(
                "SELECT id FROM artifacts WHERE person IS NOT NULL AND person <> '*owner'",
            )?;
            let mut out = st
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            let mut gone = c.prepare_cached(PURGED_MAKERS)?;
            let rows = gone
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, actor, body) in rows {
                let maker = match (actor, body) {
                    (Some(a), Some(b)) => super::toolpath::project::effective_actor_of(&a, &b),
                    _ => None,
                };
                let owners = matches!(
                    maker,
                    Some(Actor::Owner { .. })
                        | Some(Actor::Agent(clax_core::audit::AgentActor {
                            person: None,
                            ..
                        }))
                );
                if !owners {
                    out.push(id);
                }
            }
            Ok(out)
        })
    }

    /// Every artifact ID the store holds (deleted ones included) or the
    /// history names (purged ones too), each once.
    pub fn artifact_ids_known(&self) -> Result<Vec<String>> {
        self.with_read(|c| {
            let mut st = c.prepare_cached(
                "SELECT id FROM artifacts
                 UNION SELECT artifact_id FROM audit_events WHERE artifact_id IS NOT NULL
                 UNION SELECT artifact2_id FROM audit_events WHERE artifact2_id IS NOT NULL",
            )?;
            Ok(st
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?)
        })
    }

    /// The rights the shares of viewer `public_id` alone hold (the owner's
    /// public ID included), at live artifacts whose maker is not revoked;
    /// none when it has none. Not the stored rights [`Store::person_rights`]
    /// adds.
    ///
    /// # Errors
    /// `NotFound` for an unknown public ID.
    pub fn share_rights_of(&self, public_id: &str) -> Result<Rights> {
        self.with_read(|c| {
            let id: String = c
                .query_row(
                    "SELECT id FROM viewers WHERE public_id = ?1",
                    params![public_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(CoreError::NotFound)?;
            Ok(super::shares::share_rights(c, &id)?.unwrap_or_default())
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::hosted::LinkAccess;
    use crate::identities::GitHubUser;
    use crate::shares::{ShareAccess, ShareTo};
    use crate::test_util::{DAEMON, artifact, store};
    use clax_core::rights::RightType;

    fn gh(id: i64, login: &str) -> GitHubUser {
        GitHubUser {
            id,
            login: login.into(),
            name: None,
            avatar_url: None,
        }
    }

    /// A hosted store with Mia and Sam, an artifact of the owner's and one
    /// of Mia's: `(dir, store, mia, sam, owners, mias)`.
    fn world() -> (tempfile::TempDir, Store, String, String, String, String) {
        let (d, st) = store();
        st.hosted_setup(DAEMON, "Ada").unwrap();
        let mia = crate::test_util::github_sign_in(&st, DAEMON, &gh(7, "mia-k"), false)
            .unwrap()
            .0
            .who
            .viewer
            .public_id;
        let sam = crate::test_util::github_sign_in(&st, DAEMON, &gh(8, "sam-lee"), false)
            .unwrap()
            .0
            .who
            .viewer
            .public_id;
        let owners = artifact(&st, None);
        let (made, _) = st
            .fork_artifact(
                DAEMON,
                &owners,
                None,
                &clax_core::attribution::Attribution::of_token(&mia),
                None,
            )
            .unwrap();
        (d, st, mia, sam, owners.to_string(), made.id)
    }

    fn reads(st: &Store, pid: &str, aid: &str) -> bool {
        st.share_rights_of(pid)
            .unwrap()
            .allows(RightType::Artifacts, "read", Some(aid), &|_| false)
    }

    #[test]
    fn reach_is_within_for_the_owners_and_ones_own_and_beyond_for_others() {
        let (_d, st, mia, sam, owners, mias) = world();
        assert_eq!(st.reach(&owners, None).unwrap(), Reach::Within);
        assert_eq!(st.reach(&owners, Some(&mia)).unwrap(), Reach::Within);
        assert_eq!(st.reach(&mias, Some(&mia)).unwrap(), Reach::Within);
        assert_eq!(st.reach(&mias, None).unwrap(), Reach::Beyond);
        assert_eq!(st.reach(&mias, Some(&sam)).unwrap(), Reach::Beyond);
        assert_eq!(st.reach("nope", None).unwrap(), Reach::Gone);
    }

    #[test]
    fn a_revoked_makers_artifacts_are_gone_to_everyone_until_reinstated() {
        let (_d, st, mia, sam, owners, mias) = world();
        st.set_general_access(DAEMON, &mias, Some(LinkAccess::Viewer), Some(true))
            .unwrap();
        st.share_artifact(
            DAEMON,
            &mias,
            &ShareTo::Person(sam.clone()),
            ShareAccess::Viewer,
            None,
        )
        .unwrap();
        assert!(reads(&st, &sam, &mias));
        assert!(st.link_access(&mias).unwrap().is_some());
        assert!(
            st.public_artifacts()
                .unwrap()
                .iter()
                .any(|(i, _)| *i == mias)
        );

        assert!(!st.taken_down(&mias).unwrap());
        st.revoke_person(DAEMON, &mia).unwrap();
        assert!(st.taken_down(&mias).unwrap());
        assert!(!st.taken_down(&owners).unwrap());
        assert_eq!(st.reach(&mias, Some(&mia)).unwrap(), Reach::Gone);
        assert_eq!(st.reach(&mias, None).unwrap(), Reach::Gone);
        assert_eq!(st.link_access(&mias).unwrap(), None);
        assert!(!reads(&st, &sam, &mias));
        assert!(
            st.public_artifacts()
                .unwrap()
                .iter()
                .all(|(i, _)| *i != mias)
        );

        st.reinstate_person(DAEMON, &mia).unwrap();
        assert!(!st.taken_down(&mias).unwrap());
        assert_eq!(st.reach(&mias, Some(&mia)).unwrap(), Reach::Within);
        assert_eq!(st.reach(&mias, None).unwrap(), Reach::Beyond);
        assert!(st.link_access(&mias).unwrap().is_some());
        assert!(reads(&st, &sam, &mias));
        assert!(
            st.public_artifacts()
                .unwrap()
                .iter()
                .any(|(i, _)| *i == mias)
        );
    }

    #[test]
    fn the_places_of_many_are_what_each_is_asked_alone() {
        let (_d, st, mia, sam, owners, mias) = world();
        let copy = |of: &str, by: &clax_core::attribution::Attribution| {
            let of = clax_core::ArtifactId::parse(of).unwrap();
            st.fork_artifact(DAEMON, &of, None, by, None).unwrap().0.id
        };
        let hers = clax_core::attribution::Attribution::of_token(&mia);
        let gone = [
            copy(&owners, &hers),
            copy(&owners, &clax_core::attribution::Attribution::Owner),
        ];
        for id in &gone {
            let id = clax_core::ArtifactId::parse(id).unwrap();
            st.delete_artifact(DAEMON, &id).unwrap();
        }
        let ids: Vec<String> = [owners, mias, "nope".into()]
            .into_iter()
            .chain(gone)
            .collect();
        let check = || {
            for person in [None, Some(mia.as_str()), Some(sam.as_str())] {
                let many = st.places_of(&ids, person).unwrap();
                assert_eq!(many.len(), ids.len());
                for id in &ids {
                    let alone = Place {
                        reach: st.reach(id, person).unwrap(),
                        owners: st.artifact_created_by(id, None).unwrap(),
                        theirs: st.artifact_created_by(id, person).unwrap(),
                    };
                    assert_eq!(many[id], alone, "{id} of {person:?}");
                }
            }
        };
        check();
        st.revoke_person(DAEMON, &mia).unwrap();
        check();
    }

    #[test]
    fn a_purged_persons_page_stays_out_of_the_owners_export() {
        use crate::toolpath::project;
        use clax_core::audit::{Actor, AuditCtx};
        let (_d, st, mia, _sam, owners, mias) = world();
        let owner = st.owner_public_id().unwrap().unwrap();
        let by = |actor: Actor| AuditCtx {
            actor,
            ..AuditCtx::DAEMON
        };
        let src = clax_core::ArtifactId::parse(&owners).unwrap();
        let (hers, _) = st
            .fork_artifact(
                &by(Actor::Viewer {
                    public_id: mia.clone(),
                    display_name: None,
                    person: true,
                }),
                &src,
                None,
                &clax_core::attribution::Attribution::of_token(&mia),
                None,
            )
            .unwrap();
        let (ours, _) = st
            .fork_artifact(
                &by(Actor::Owner { public_id: owner }),
                &src,
                None,
                &clax_core::attribution::Attribution::Owner,
                None,
            )
            .unwrap();
        // Both purged: their rows go, their history stays.
        for id in [&hers.id, &ours.id] {
            st.with_tx(|c| {
                c.execute("DELETE FROM versions WHERE artifact_id = ?1", params![id])?;
                Ok(c.execute("DELETE FROM artifacts WHERE id = ?1", params![id])?)
            })
            .unwrap();
        }
        let out: std::collections::BTreeSet<String> =
            st.artifacts_made_by_people().unwrap().into_iter().collect();
        assert!(out.contains(&mias) && out.contains(&hers.id), "{out:?}");
        assert!(!out.contains(&ours.id) && !out.contains(&owners), "{out:?}");
        let env = project::ExportEnv {
            render: crate::toolpath::RenderEnv::export(st.install_id().unwrap(), "http://x"),
            clax_version: "0".into(),
            clax_commit: "0".into(),
        };
        let export = |artifacts: Vec<String>| {
            let mut w = Vec::new();
            let req = project::Export {
                selection: project::Selection {
                    artifacts,
                    out_of_reach: out.clone(),
                    ..Default::default()
                },
                shape: project::Shape::Journal,
                ..Default::default()
            };
            st.export(&req, &env, &mut w)
                .map(|()| String::from_utf8(w).unwrap())
        };
        let doc = export(Vec::new()).unwrap();
        assert!(!doc.contains(&hers.id) && !doc.contains(&mias), "{doc}");
        assert!(doc.contains(&ours.id), "{doc}");
        assert!(matches!(
            export(vec![hers.id.clone()]),
            Err(CoreError::Invalid {
                code: "unknown_artifact",
                ..
            })
        ));
    }

    #[test]
    fn share_rights_of_holds_shares_alone() {
        let (_d, st, _mia, sam, owners, mias) = world();
        assert!(!reads(&st, &sam, &mias));
        st.share_artifact(
            DAEMON,
            &mias,
            &ShareTo::Person(sam.clone()),
            ShareAccess::Viewer,
            None,
        )
        .unwrap();
        assert!(reads(&st, &sam, &mias));
        assert!(!reads(&st, &sam, &owners));
    }
}
