//! Who reads a clax, pinned: every access decider's answer over the cross
//! product of callers, their rights, a clax's maker, its shares, its link,
//! whether its site is open to the world, its deletion and its maker's
//! takedown, against the table in `access_matrix.txt`.
//!
//! The deciders: [`clax_store::Store::reach`],
//! [`clax_store::Store::share_rights_of`], [`clax_store::Store::link_access`],
//! [`clax_store::Store::site_open_to_world`], [`MemberRights::allows_at`],
//! [`holder_reads`] and [`session_reads`]. A line of the table is one clax
//! in one phase: Mia's claxen live, then taken down (Mia revoked), then
//! back (Mia reinstated).
//!
//! After the clax's label, each column holds one character per question
//! (`1` yes, `0` no): `reach` for the owner, Mia and Sam (`W`ithin,
//! `B`eyond, `G`one); `link` (`-`, `v`iewer, `c`ommenter) and `world`;
//! `shares`, the share rights of the owner, Mia and Sam, and `allows`, the
//! scope of the owner, Mia, Sam, Nia, Ola and Rex, each over [`RIGHTS`];
//! `holder` on a hosted daemon and `local` on a local one for the owner,
//! the five people, Gus named as a person, Gus as a guest and a link
//! holder; `session` for the owner, the five people and Gus.

use crate::hosted::{MemberRights, session_reads};
use crate::site_access::holder_reads;
use clax_core::audit::AuditCtx;
use clax_core::rights::{RightType, Rights};
use clax_core::{ArtifactId, Home};
use clax_store::Store;
use clax_store::github::GitHubUser;
use clax_store::hosted::{LinkAccess, SessionViewer};
use clax_store::reach::Reach;
use clax_store::shares::{ShareAccess, ShareTo};
use clax_store::site_sessions::Holder;

const DAEMON: &AuditCtx = &AuditCtx::DAEMON;

/// The rights each decider is asked about.
const RIGHTS: &[(RightType, &str)] = &[
    (RightType::Artifacts, "read"),
    (RightType::Artifacts, "update"),
    (RightType::Artifacts, "delete"),
    (RightType::Comments, "write"),
    (RightType::Comments, "resolve"),
    (RightType::Db, "read"),
];

/// One clax of the matrix: its label and ID.
struct Clax {
    label: String,
    id: ArtifactId,
}

/// The people of the matrix, by public ID.
struct People {
    owner: String,
    /// The maker of the person-made claxen, with a signed-in person's
    /// default rights; revoked in the second phase.
    mia: String,
    /// The collaborator preset, which reads every clax in his reach; the
    /// claxen's sharee.
    sam: String,
    /// No rights at all.
    nia: String,
    /// Reads only what she made.
    ola: String,
    /// The collaborator preset, revoked from the start.
    rex: String,
    /// A guest.
    gus: String,
}

fn bit(b: bool) -> char {
    if b { '1' } else { '0' }
}

fn reach_char(r: Reach) -> char {
    match r {
        Reach::Gone => 'G',
        Reach::Within => 'W',
        Reach::Beyond => 'B',
    }
}

fn link_char(l: Option<LinkAccess>) -> char {
    match l {
        None => '-',
        Some(LinkAccess::Viewer) => 'v',
        Some(LinkAccess::Commenter) => 'c',
    }
}

fn share_char(s: Option<ShareAccess>) -> char {
    match s {
        None => '-',
        Some(ShareAccess::Viewer) => 'v',
        Some(ShareAccess::Commenter) => 'c',
        Some(ShareAccess::Editor) => 'e',
    }
}

fn person(st: &Store, n: i64, login: &str) -> String {
    let user = GitHubUser {
        id: n,
        login: login.into(),
        name: None,
        avatar_url: None,
    };
    st.github_sign_in(DAEMON, &user, false)
        .unwrap()
        .0
        .who
        .viewer
        .public_id
}

fn set_rights(st: &Store, pid: &str, rights: serde_json::Value) {
    st.set_person_rights(DAEMON, pid, Some(Rights::parse(&rights).unwrap()))
        .unwrap();
}

/// A hosted store with its people and every clax of the matrix.
fn world() -> (tempfile::TempDir, Store, People, Vec<Clax>) {
    let dir = tempfile::tempdir().unwrap();
    let st = Store::open(&Home::at(dir.path().join("ax"))).unwrap();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let owner = st.owner_public_id().unwrap().unwrap();
    let mia = person(&st, 7, "mia-k");
    let sam = person(&st, 8, "sam-lee");
    let nia = person(&st, 9, "nia-o");
    let ola = person(&st, 10, "ola-b");
    let rex = person(&st, 11, "rex-t");
    let gus = st.create_guest(DAEMON, "Gus").unwrap().who.viewer.public_id;
    for p in [&sam, &rex] {
        set_rights(&st, p, serde_json::json!(["clax:collaborator"]));
    }
    set_rights(&st, &nia, serde_json::json!([]));
    set_rights(
        &st,
        &ola,
        serde_json::json!([{"type": "clax-artifacts", "actions": ["read"], "locations": ["own"]}]),
    );
    let p = clax_core::publish::validate(
        serde_json::from_value(serde_json::json!({
            "contract": "clax@1.0", "title": "Doc",
            "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
        }))
        .unwrap(),
    )
    .unwrap();
    let (base, _) = st.create_artifact(DAEMON, p, None).unwrap();
    let base = ArtifactId::parse(&base.id).unwrap();
    let mut claxen = Vec::new();
    let shares = [
        None,
        Some(ShareAccess::Viewer),
        Some(ShareAccess::Commenter),
        Some(ShareAccess::Editor),
    ];
    let links = [None, Some(LinkAccess::Viewer), Some(LinkAccess::Commenter)];
    for maker in [None, Some(mia.as_str())] {
        let to_owner: &[Option<ShareAccess>] = match maker {
            None => &[None],
            Some(_) => &[None, Some(ShareAccess::Viewer)],
        };
        for sam_share in shares {
            for &owner_share in to_owner {
                for link in links {
                    for world in [false, true] {
                        for deleted in [false, true] {
                            let (a, _) =
                                st.fork_artifact(DAEMON, &base, None, maker, None).unwrap();
                            let id = ArtifactId::parse(&a.id).unwrap();
                            for (to, access) in [(&sam, sam_share), (&owner, owner_share)] {
                                if let Some(access) = access {
                                    st.share_artifact_for_test(
                                        DAEMON,
                                        id.as_str(),
                                        &ShareTo::Person(to.clone()),
                                        access,
                                        None,
                                    )
                                    .unwrap();
                                }
                            }
                            st.set_general_access_for_test(DAEMON, id.as_str(), link, None)
                                .unwrap();
                            st.set_site_open_to_world_for_test(&id, world).unwrap();
                            if deleted {
                                st.delete_artifact(DAEMON, &id).unwrap();
                            }
                            let label = format!(
                                "maker={} sam={} owner={} link={} world={} deleted={}",
                                if maker.is_some() { "mia" } else { "own" },
                                share_char(sam_share),
                                share_char(owner_share),
                                link_char(link),
                                bit(world),
                                bit(deleted),
                            );
                            claxen.push(Clax { label, id });
                        }
                    }
                }
            }
        }
    }
    st.revoke_person(DAEMON, &rex).unwrap();
    let people = People {
        owner,
        mia,
        sam,
        nia,
        ola,
        rex,
        gus,
    };
    (dir, st, people, claxen)
}

/// The session viewer of `pid` as the store holds it now.
fn session_of(st: &Store, people: &People, pid: &str) -> SessionViewer {
    SessionViewer {
        viewer: st.viewer_by_public_id(pid).unwrap().unwrap(),
        owner: pid == people.owner,
        guest: pid == people.gus,
    }
}

/// Every decider's answers on every clax, one line each.
fn table(st: &Store, people: &People, claxen: &[Clax], phase: &str) -> Vec<String> {
    let persons = [
        &people.mia,
        &people.sam,
        &people.nia,
        &people.ola,
        &people.rex,
    ];
    let mut members = vec![MemberRights::owner(st).unwrap()];
    members.extend(
        persons
            .iter()
            .map(|p| MemberRights::of_person(st, p).unwrap()),
    );
    let mut holders = vec![Holder::Owner];
    holders.extend(persons.iter().map(|p| Holder::Person((*p).clone())));
    holders.extend([
        Holder::Person(people.gus.clone()),
        Holder::Guest(people.gus.clone()),
        Holder::Link,
    ]);
    let mut sessions = vec![session_of(st, people, &people.owner)];
    sessions.extend(persons.iter().map(|p| session_of(st, people, p)));
    sessions.push(session_of(st, people, &people.gus));
    let shares: Vec<Rights> = [&people.owner, &people.mia, &people.sam]
        .iter()
        .map(|p| st.share_rights_of(p).unwrap())
        .collect();
    let none = |_: &str| false;
    claxen
        .iter()
        .map(|c| {
            let aid = c.id.as_str();
            let reach: String = [None, Some(&people.mia), Some(&people.sam)]
                .iter()
                .map(|p| reach_char(st.reach(aid, p.map(|s| s.as_str())).unwrap()))
                .collect();
            let shared: String = shares
                .iter()
                .map(|r| {
                    RIGHTS
                        .iter()
                        .map(|&(k, a)| bit(r.allows(k, a, Some(aid), &none)))
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join(",");
            let allows: String = members
                .iter()
                .map(|m| {
                    RIGHTS
                        .iter()
                        .map(|&r| bit(m.allows_at(st, r, aid).unwrap()))
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join(",");
            let holder = |hosted: bool| -> String {
                holders
                    .iter()
                    .map(|h| bit(holder_reads(st, hosted, h, &c.id).unwrap()))
                    .collect()
            };
            let session: String = sessions
                .iter()
                .map(|s| bit(session_reads(st, s, aid).unwrap()))
                .collect();
            format!(
                "{phase} {} | reach={reach} link={} world={} shares={shared} allows={allows} \
                 holder={} local={} session={session}",
                c.label,
                link_char(st.link_access(aid).unwrap()),
                bit(st.site_open_to_world(&c.id).unwrap()),
                holder(true),
                holder(false),
            )
        })
        .collect()
}

#[test]
fn every_access_decider_answers_as_pinned() {
    let (_d, st, people, claxen) = world();
    let mut got = table(&st, &people, &claxen, "live");
    st.revoke_person(DAEMON, &people.mia).unwrap();
    got.extend(table(&st, &people, &claxen, "down"));
    st.reinstate_person(DAEMON, &people.mia).unwrap();
    got.extend(table(&st, &people, &claxen, "back"));
    let want: Vec<&str> = include_str!("access_matrix.txt").lines().collect();
    let differ: Vec<String> = got
        .iter()
        .zip(want.iter().chain(std::iter::repeat(&"")))
        .filter(|(g, w)| g.as_str() != **w)
        .take(10)
        .map(|(g, w)| format!("want {w}\n got {g}"))
        .collect();
    if !differ.is_empty() || got.len() != want.len() {
        println!("--- access matrix ---\n{}\n--- end ---", got.join("\n"));
        panic!(
            "{} lines, {} pinned; first differences:\n{}",
            got.len(),
            want.len(),
            differ.join("\n")
        );
    }
}
