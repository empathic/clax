//! Who reads a clax: one test per rule of `clax_store::access`, asked of
//! every decider a request goes through ([`MemberRights::allows_at`],
//! [`holder_reads`], [`session_reads`]) on a store with real rows.
//!
//! The cast is by role: the owner; a `maker`, a person with the default
//! rights who makes claxen of their own; a `member`, with the collaborator
//! preset, which reads every clax within their reach; a `bare` person, with
//! no rights at all; and a guest.

use crate::hosted::{MemberRights, session_reads};
use crate::site_access::holder_reads;
use clax_core::attribution::Attribution;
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
const READ: (RightType, &str) = (RightType::Artifacts, "read");
const UPDATE: (RightType, &str) = (RightType::Artifacts, "update");
const COMMENT: (RightType, &str) = (RightType::Comments, "write");

/// A hosted store and its cast, each by public ID.
struct World {
    _dir: tempfile::TempDir,
    st: Store,
    /// A clax of the owner's that every other is forked from.
    base: ArtifactId,
    owner: String,
    maker: String,
    member: String,
    bare: String,
    guest: String,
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

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let st = Store::open(&Home::at(dir.path().join("ax"))).unwrap();
    st.hosted_setup(DAEMON, "Owner").unwrap();
    let owner = st.owner_public_id().unwrap().unwrap();
    let maker = person(&st, 7, "maker");
    let member = person(&st, 8, "member");
    let bare = person(&st, 9, "bare");
    let guest = st
        .create_guest(DAEMON, "Guest")
        .unwrap()
        .who
        .viewer
        .public_id;
    let set = |pid: &str, rights: serde_json::Value| {
        st.set_person_rights(DAEMON, pid, Some(Rights::parse(&rights).unwrap()))
            .unwrap();
    };
    set(&member, serde_json::json!(["clax:collaborator"]));
    set(&bare, serde_json::json!([]));
    let p = clax_core::publish::validate(
        serde_json::from_value(serde_json::json!({
            "contract": "clax@1.0", "title": "Doc",
            "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
        }))
        .unwrap(),
    )
    .unwrap()
    .by(clax_core::attribution::Attribution::Owner);
    let (base, _) = st.create_artifact(DAEMON, p, None).unwrap();
    World {
        base: ArtifactId::parse(&base.id).unwrap(),
        _dir: dir,
        st,
        owner,
        maker,
        member,
        bare,
        guest,
    }
}

/// Who asks.
#[derive(Clone, Copy, Debug)]
enum Who<'a> {
    Owner,
    Person(&'a str),
    Guest,
    /// Someone with no session who opened the clax by its link.
    Link,
}

impl World {
    /// A new clax made by `by` (a person's public ID; `None` the owner).
    fn clax(&self, by: Option<&str>) -> ArtifactId {
        let author = by.map_or(Attribution::Owner, Attribution::of_token);
        let (a, _) = self
            .st
            .fork_artifact(DAEMON, &self.base, None, &author, None)
            .unwrap();
        ArtifactId::parse(&a.id).unwrap()
    }

    fn share(&self, aid: &ArtifactId, to: &str, access: ShareAccess) {
        self.st
            .share_artifact(
                DAEMON,
                aid.as_str(),
                &ShareTo::Person(to.to_string()),
                access,
                None,
            )
            .unwrap();
    }

    fn link(&self, aid: &ArtifactId, access: Option<LinkAccess>) {
        self.st
            .set_general_access(DAEMON, aid.as_str(), access, None)
            .unwrap();
    }

    fn session(&self, pid: &str) -> SessionViewer {
        SessionViewer {
            viewer: self.st.viewer_by_public_id(pid).unwrap().unwrap(),
            owner: pid == self.owner,
            guest: pid == self.guest,
        }
    }

    /// Whether `who` may do `right` at `aid`, by their scope
    /// ([`MemberRights::allows_at`]). A guest and a link holder have no
    /// scope; theirs is the link's rights.
    fn may(&self, who: Who<'_>, right: (RightType, &str), aid: &ArtifactId) -> bool {
        let st = &self.st;
        let aid = aid.as_str();
        match who {
            Who::Owner => MemberRights::owner(st)
                .unwrap()
                .allows_at(st, right, aid)
                .unwrap(),
            Who::Person(p) => MemberRights::of_person(st, p)
                .unwrap()
                .allows_at(st, right, aid)
                .unwrap(),
            Who::Guest | Who::Link => st.link_access(aid).unwrap().is_some_and(|l| {
                l.rights(aid)
                    .allows(right.0, right.1, Some(aid), &|_| false)
            }),
        }
    }

    /// Whether `who` reads `aid` on the hosted instance. Every decider is
    /// asked, and they agree: the scope, the holder of a site session, and
    /// (but for a link holder, who has none) the sign-in session.
    fn reads(&self, who: Who<'_>, aid: &ArtifactId) -> bool {
        let st = &self.st;
        let holder = match who {
            Who::Owner => Holder::Owner,
            Who::Person(p) => Holder::Person(p.to_string()),
            Who::Guest => Holder::Guest(self.guest.clone()),
            Who::Link => Holder::Link,
        };
        let by_holder = holder_reads(st, true, &holder, aid).unwrap();
        assert_eq!(by_holder, self.may(who, READ, aid), "{who:?}: scope");
        let session = match who {
            Who::Owner => Some(self.session(&self.owner)),
            Who::Person(p) => Some(self.session(p)),
            Who::Guest => Some(self.session(&self.guest)),
            Who::Link => None,
        };
        if let Some(s) = session {
            assert_eq!(
                by_holder,
                session_reads(st, &s, aid.as_str()).unwrap(),
                "{who:?}: session"
            );
        }
        by_holder
    }

    /// Everyone who could ask.
    fn everyone(&self) -> [Who<'_>; 6] {
        [
            Who::Owner,
            Who::Person(&self.maker),
            Who::Person(&self.member),
            Who::Person(&self.bare),
            Who::Guest,
            Who::Link,
        ]
    }
}

#[test]
fn the_owner_has_every_right_at_what_the_owner_made() {
    let w = world();
    let own = w.clax(None);
    assert_eq!(w.st.reach(own.as_str(), None).unwrap(), Reach::Within);
    assert!(w.reads(Who::Owner, &own));
    assert!(w.may(Who::Owner, UPDATE, &own));
    assert!(w.may(Who::Owner, (RightType::Artifacts, "delete"), &own));
}

#[test]
fn a_person_within_their_reach_has_the_rights_granted_to_them() {
    let w = world();
    // What the owner made is within everyone's reach: the member's preset
    // reads it; the maker's default rights and no rights do not.
    let own = w.clax(None);
    for p in [&w.maker, &w.member, &w.bare] {
        assert_eq!(w.st.reach(own.as_str(), Some(p)).unwrap(), Reach::Within);
    }
    assert!(w.reads(Who::Person(&w.member), &own));
    assert!(!w.may(Who::Person(&w.member), UPDATE, &own));
    assert!(!w.reads(Who::Person(&w.maker), &own));
    assert!(!w.reads(Who::Person(&w.bare), &own));
    // What a person made is within their own reach, and their default
    // rights hold everything there.
    let theirs = w.clax(Some(&w.maker));
    assert!(w.reads(Who::Person(&w.maker), &theirs));
    assert!(w.may(Who::Person(&w.maker), UPDATE, &theirs));
}

#[test]
fn what_another_person_made_is_beyond_reach_whatever_the_rights() {
    let w = world();
    let theirs = w.clax(Some(&w.maker));
    assert_eq!(w.st.reach(theirs.as_str(), None).unwrap(), Reach::Beyond);
    assert_eq!(
        w.st.reach(theirs.as_str(), Some(&w.member)).unwrap(),
        Reach::Beyond
    );
    // The owner's every right and the member's preset stop at their reach.
    assert!(!w.reads(Who::Owner, &theirs));
    assert!(!w.reads(Who::Person(&w.member), &theirs));
    // A local daemon has one person: its owner reads everything on it.
    assert!(holder_reads(&w.st, false, &Holder::Owner, &theirs).unwrap());
}

#[test]
fn a_share_admits_the_one_it_names_at_its_level_beyond_their_reach() {
    let w = world();
    let theirs = w.clax(Some(&w.maker));
    w.share(&theirs, &w.member, ShareAccess::Viewer);
    w.share(&theirs, &w.owner, ShareAccess::Editor);
    assert!(w.reads(Who::Person(&w.member), &theirs));
    assert!(!w.may(Who::Person(&w.member), COMMENT, &theirs));
    assert!(!w.may(Who::Person(&w.member), UPDATE, &theirs));
    assert!(w.reads(Who::Owner, &theirs));
    assert!(w.may(Who::Owner, UPDATE, &theirs));
    // It names no one else.
    assert!(!w.reads(Who::Person(&w.bare), &theirs));
    assert!(!w.reads(Who::Guest, &theirs));
}

#[test]
fn a_share_admits_a_person_within_reach_whose_rights_do_not() {
    let w = world();
    let own = w.clax(None);
    assert!(!w.reads(Who::Person(&w.bare), &own));
    w.share(&own, &w.bare, ShareAccess::Commenter);
    assert!(w.reads(Who::Person(&w.bare), &own));
    assert!(w.may(Who::Person(&w.bare), COMMENT, &own));
    assert!(!w.may(Who::Person(&w.bare), UPDATE, &own));
}

#[test]
fn a_link_admits_anyone_at_its_level_and_no_further() {
    let w = world();
    let theirs = w.clax(Some(&w.maker));
    w.link(&theirs, Some(LinkAccess::Viewer));
    for who in w.everyone() {
        assert!(w.reads(who, &theirs), "{who:?}");
    }
    for who in [Who::Owner, Who::Person(&w.bare), Who::Guest, Who::Link] {
        assert!(!w.may(who, COMMENT, &theirs), "{who:?}");
    }
    w.link(&theirs, Some(LinkAccess::Commenter));
    for who in [Who::Owner, Who::Person(&w.bare), Who::Guest, Who::Link] {
        assert!(w.may(who, COMMENT, &theirs), "{who:?}");
        assert!(!w.may(who, UPDATE, &theirs), "{who:?}");
    }
    // Turned off, it admits no one it alone admitted.
    w.link(&theirs, None);
    for who in [Who::Owner, Who::Person(&w.bare), Who::Guest, Who::Link] {
        assert!(!w.reads(who, &theirs), "{who:?}");
    }
    assert!(w.reads(Who::Person(&w.maker), &theirs));
}

#[test]
fn a_site_open_to_the_world_admits_no_session_that_nothing_else_admits() {
    let w = world();
    let theirs = w.clax(Some(&w.maker));
    w.st.set_site_open_to_world(&theirs, true).unwrap();
    assert!(w.st.site_open_to_world(&theirs).unwrap());
    for who in [Who::Owner, Who::Person(&w.member), Who::Guest, Who::Link] {
        assert!(!w.reads(who, &theirs), "{who:?}");
    }
}

#[test]
fn no_one_reaches_a_deleted_clax() {
    let w = world();
    for by in [None, Some(w.maker.as_str())] {
        let c = w.clax(by);
        w.share(&c, &w.member, ShareAccess::Editor);
        w.link(&c, Some(LinkAccess::Commenter));
        w.st.set_site_open_to_world(&c, true).unwrap();
        w.st.delete_artifact(DAEMON, &c).unwrap();
        for who in w.everyone() {
            assert!(!w.reads(who, &c), "{who:?}");
        }
        assert!(!holder_reads(&w.st, false, &Holder::Owner, &c).unwrap());
        assert_eq!(w.st.reach(c.as_str(), by).unwrap(), Reach::Gone);
        assert_eq!(w.st.link_access(c.as_str()).unwrap(), None);
        assert!(!w.st.site_open_to_world(&c).unwrap());
    }
}

#[test]
fn a_revoked_makers_claxen_are_gone_until_the_maker_is_reinstated() {
    let w = world();
    let theirs = w.clax(Some(&w.maker));
    let own = w.clax(None);
    w.share(&theirs, &w.member, ShareAccess::Viewer);
    w.share(&theirs, &w.owner, ShareAccess::Viewer);
    w.link(&theirs, Some(LinkAccess::Viewer));
    w.st.set_site_open_to_world(&theirs, true).unwrap();

    w.st.revoke_person(DAEMON, &w.maker).unwrap();
    for who in [
        Who::Owner,
        Who::Person(&w.member),
        Who::Person(&w.bare),
        Who::Guest,
        Who::Link,
    ] {
        assert!(!w.reads(who, &theirs), "{who:?}");
    }
    assert_eq!(
        w.st.reach(theirs.as_str(), Some(&w.maker)).unwrap(),
        Reach::Gone
    );
    assert_eq!(w.st.link_access(theirs.as_str()).unwrap(), None);
    assert!(!w.st.site_open_to_world(&theirs).unwrap());
    // The owner of a local daemon still reads it.
    assert!(holder_reads(&w.st, false, &Holder::Owner, &theirs).unwrap());
    // What the owner made is untouched.
    assert!(w.reads(Who::Owner, &own));
    assert!(w.reads(Who::Person(&w.member), &own));

    w.st.reinstate_person(DAEMON, &w.maker).unwrap();
    for who in w.everyone() {
        assert!(w.reads(who, &theirs), "{who:?}");
    }
    assert!(w.st.site_open_to_world(&theirs).unwrap());
}

#[test]
fn a_revoked_persons_session_reads_only_by_the_link() {
    let w = world();
    let own = w.clax(None);
    assert!(w.reads(Who::Person(&w.member), &own));
    w.st.revoke_person(DAEMON, &w.member).unwrap();
    let session = w.session(&w.member);
    assert!(!session_reads(&w.st, &session, own.as_str()).unwrap());
    w.link(&own, Some(LinkAccess::Viewer));
    assert!(session_reads(&w.st, &session, own.as_str()).unwrap());
}
