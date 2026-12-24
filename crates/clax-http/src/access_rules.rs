//! Who reads a clax: one test per rule of `clax_store::access`, asked of
//! every decider a request goes through ([`MemberRights::allows_at`],
//! [`holder_reads`], [`session_reads`]) on a store with real rows.
//!
//! The cast is by role ([`Who`]): the owner; three people ([`Person`]), a
//! `Maker` whose rights reach only the claxen they make, a
//! `Collaborator` with the collaborator preset, which reads every clax
//! within their reach, and a `Bare` person with no rights at all; a guest;
//! and someone who holds only a clax's link. Their public IDs stay inside
//! [`World`].

use crate::hosted::{MemberRights, session_reads};
use crate::site_access::holder_reads;
use clax_core::attribution::Attribution;
use clax_core::audit::AuditCtx;
use clax_core::rights::{RightType, Rights};
use clax_core::{ArtifactId, Home};
use clax_store::Store;
use clax_store::hosted::{LinkAccess, SessionViewer};
use clax_store::people::InvitePerson;
use clax_store::reach::Reach;
use clax_store::shares::{ShareAccess, ShareTo};
use clax_store::site_sessions::Holder;

const DAEMON: &AuditCtx = &AuditCtx::DAEMON;
const READ: (RightType, &str) = (RightType::Artifacts, "read");
const UPDATE: (RightType, &str) = (RightType::Artifacts, "update");
const COMMENT: (RightType, &str) = (RightType::Comments, "write");

/// A person of the cast.
#[derive(Clone, Copy, Debug)]
enum Person {
    /// Makes claxen of their own; their rights reach only those.
    Maker,
    /// Has the collaborator preset: reads every clax within their reach.
    Collaborator,
    /// Has no rights at all.
    Bare,
}
use Person::{Bare, Collaborator, Maker};

/// Someone a clax can name, as its maker or in a share.
#[derive(Clone, Copy, Debug)]
enum Named {
    Owner,
    Person(Person),
}

/// Who asks.
#[derive(Clone, Copy, Debug)]
enum Who {
    Owner,
    Person(Person),
    Guest,
    /// Someone with no session who opened the clax by its link.
    Link,
}

impl From<Person> for Named {
    fn from(p: Person) -> Named {
        Named::Person(p)
    }
}

impl From<Person> for Who {
    fn from(p: Person) -> Who {
        Who::Person(p)
    }
}

/// Everyone who could ask.
const EVERYONE: [Who; 6] = [
    Who::Owner,
    Who::Person(Maker),
    Who::Person(Collaborator),
    Who::Person(Bare),
    Who::Guest,
    Who::Link,
];

/// Those nothing admits to a clax a person made but its link, or a share
/// naming them.
const OUTSIDERS: [Who; 4] = [Who::Owner, Who::Person(Bare), Who::Guest, Who::Link];

/// A hosted store and its cast.
struct World {
    _dir: tempfile::TempDir,
    st: Store,
    /// A clax of the owner's that every other is forked from.
    base: ArtifactId,
    /// Public IDs, by role.
    owner: String,
    maker: String,
    collaborator: String,
    bare: String,
    guest: String,
}

/// A new connected person named `name` with `rights`, by public ID: the
/// owner invites them, and they redeem the invite in a browser.
fn person(st: &Store, name: &str, rights: serde_json::Value) -> String {
    let rights = Rights::parse(&rights).unwrap();
    let (_, code) = st
        .create_invite(DAEMON, InvitePerson::New(name.into()), Some(rights))
        .unwrap();
    st.redeem_invite_in_browser(DAEMON, code.expose())
        .unwrap()
        .who
        .viewer
        .public_id
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let st = Store::open(&Home::at(dir.path().join("ax"))).unwrap();
    st.hosted_setup(DAEMON, "Owner").unwrap();
    let owner = st.owner_public_id().unwrap().unwrap();
    let maker = person(
        &st,
        "Maker",
        serde_json::json!([
            {"type": "clax-artifacts", "actions": ["create"], "locations": ["*"]},
            {"type": "clax-artifacts", "actions": ["read", "update", "delete"], "locations": ["own"]},
        ]),
    );
    let collaborator = person(
        &st,
        "Collaborator",
        serde_json::json!(["clax:collaborator"]),
    );
    let bare = person(&st, "Bare", serde_json::json!([]));
    let guest = st
        .create_guest(DAEMON, "Guest")
        .unwrap()
        .who
        .viewer
        .public_id;
    let p = clax_core::publish::validate(
        serde_json::from_value(serde_json::json!({
            "contract": "clax@1.0", "title": "Doc",
            "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
        }))
        .unwrap(),
    )
    .unwrap()
    .by(Attribution::Owner);
    let (base, _) = st.create_artifact(DAEMON, p, None).unwrap();
    World {
        base: ArtifactId::parse(&base.id).unwrap(),
        _dir: dir,
        st,
        owner,
        maker,
        collaborator,
        bare,
        guest,
    }
}

impl World {
    fn id(&self, p: Person) -> &str {
        match p {
            Maker => &self.maker,
            Collaborator => &self.collaborator,
            Bare => &self.bare,
        }
    }

    fn attribution(&self, named: Named) -> Attribution {
        match named {
            Named::Owner => Attribution::Owner,
            Named::Person(p) => Attribution::Person(self.id(p).to_string()),
        }
    }

    /// A new clax made by `by`.
    fn clax(&self, by: impl Into<Named>) -> ArtifactId {
        let author = self.attribution(by.into());
        let (a, _) = self
            .st
            .fork_artifact(DAEMON, &self.base, None, &author, None)
            .unwrap();
        ArtifactId::parse(&a.id).unwrap()
    }

    fn share(&self, aid: &ArtifactId, to: impl Into<Named>, access: ShareAccess) {
        let to = match to.into() {
            Named::Owner => &self.owner,
            Named::Person(p) => self.id(p),
        };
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

    fn revoke(&self, p: Person) {
        self.st.revoke_person(DAEMON, self.id(p)).unwrap();
    }

    fn reinstate(&self, p: Person) {
        self.st.reinstate_person(DAEMON, self.id(p)).unwrap();
    }

    /// Where `aid` lies relative to `named`.
    fn reach(&self, named: impl Into<Named>, aid: &ArtifactId) -> Reach {
        let person = match named.into() {
            Named::Owner => None,
            Named::Person(p) => Some(self.id(p)),
        };
        self.st.reach(aid.as_str(), person).unwrap()
    }

    /// The sign-in session of `who` as the store holds them now; a link
    /// holder has none.
    fn session(&self, who: Who) -> Option<SessionViewer> {
        let pid = match who {
            Who::Owner => &self.owner,
            Who::Person(p) => self.id(p),
            Who::Guest => &self.guest,
            Who::Link => return None,
        };
        Some(SessionViewer {
            viewer: self.st.viewer_by_public_id(pid).unwrap().unwrap(),
            owner: matches!(who, Who::Owner),
            guest: matches!(who, Who::Guest),
        })
    }

    /// Whether the sign-in session of `p` reads `aid`.
    fn session_reads(&self, p: Person, aid: &ArtifactId) -> bool {
        let session = self.session(p.into()).unwrap();
        session_reads(&self.st, &session, aid.as_str()).unwrap()
    }

    /// Whether the owner of a local daemon reads `aid`.
    fn local_owner_reads(&self, aid: &ArtifactId) -> bool {
        holder_reads(&self.st, false, &Holder::Owner, aid).unwrap()
    }

    /// Whether `who` may do `right` at `aid`, by their scope
    /// ([`MemberRights::allows_at`]). A guest and a link holder have no
    /// scope; theirs is the link's rights.
    fn may(&self, who: impl Into<Who>, right: (RightType, &str), aid: &ArtifactId) -> bool {
        let st = &self.st;
        let aid = aid.as_str();
        match who.into() {
            Who::Owner => MemberRights::owner(st)
                .unwrap()
                .allows_at(st, right, aid)
                .unwrap(),
            Who::Person(p) => MemberRights::of_person(st, self.id(p))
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
    fn reads(&self, who: impl Into<Who>, aid: &ArtifactId) -> bool {
        let who = who.into();
        let st = &self.st;
        let holder = match who {
            Who::Owner => Holder::Owner,
            Who::Person(p) => Holder::Person(self.id(p).to_string()),
            Who::Guest => Holder::Guest(self.guest.clone()),
            Who::Link => Holder::Link,
        };
        let by_holder = holder_reads(st, true, &holder, aid).unwrap();
        assert_eq!(by_holder, self.may(who, READ, aid), "{who:?}: scope");
        if let Some(s) = self.session(who) {
            assert_eq!(
                by_holder,
                session_reads(st, &s, aid.as_str()).unwrap(),
                "{who:?}: session"
            );
        }
        by_holder
    }
}

#[test]
fn the_owner_has_every_right_at_what_the_owner_made() {
    let w = world();
    let own = w.clax(Named::Owner);
    assert_eq!(w.reach(Named::Owner, &own), Reach::Within);
    assert!(w.reads(Who::Owner, &own));
    assert!(w.may(Who::Owner, UPDATE, &own));
    assert!(w.may(Who::Owner, (RightType::Artifacts, "delete"), &own));
}

#[test]
fn a_person_within_their_reach_has_the_rights_granted_to_them() {
    let w = world();
    // What the owner made is within everyone's reach: the member's preset
    // reads it; the maker's rights at their own, and no rights, do not.
    let own = w.clax(Named::Owner);
    for p in [Maker, Collaborator, Bare] {
        assert_eq!(w.reach(p, &own), Reach::Within);
    }
    assert!(w.reads(Collaborator, &own));
    assert!(!w.may(Collaborator, UPDATE, &own));
    assert!(!w.reads(Maker, &own));
    assert!(!w.reads(Bare, &own));
    // What a person made is within their own reach, and the maker's
    // rights hold there.
    let theirs = w.clax(Maker);
    assert!(w.reads(Maker, &theirs));
    assert!(w.may(Maker, UPDATE, &theirs));
}

#[test]
fn what_another_person_made_is_beyond_reach_whatever_the_rights() {
    let w = world();
    let theirs = w.clax(Maker);
    assert_eq!(w.reach(Named::Owner, &theirs), Reach::Beyond);
    assert_eq!(w.reach(Collaborator, &theirs), Reach::Beyond);
    // The owner's every right and the member's preset stop at their reach.
    assert!(!w.reads(Who::Owner, &theirs));
    assert!(!w.reads(Collaborator, &theirs));
    // A local daemon has one person: its owner reads everything on it.
    assert!(w.local_owner_reads(&theirs));
}

#[test]
fn a_share_admits_the_one_it_names_at_its_level_beyond_their_reach() {
    let w = world();
    let theirs = w.clax(Maker);
    w.share(&theirs, Collaborator, ShareAccess::Viewer);
    w.share(&theirs, Named::Owner, ShareAccess::Editor);
    assert!(w.reads(Collaborator, &theirs));
    assert!(!w.may(Collaborator, COMMENT, &theirs));
    assert!(!w.may(Collaborator, UPDATE, &theirs));
    assert!(w.reads(Who::Owner, &theirs));
    assert!(w.may(Who::Owner, UPDATE, &theirs));
    // It names no one else.
    assert!(!w.reads(Bare, &theirs));
    assert!(!w.reads(Who::Guest, &theirs));
}

#[test]
fn a_share_admits_a_person_within_reach_whose_rights_do_not() {
    let w = world();
    let own = w.clax(Named::Owner);
    assert!(!w.reads(Bare, &own));
    w.share(&own, Bare, ShareAccess::Commenter);
    assert!(w.reads(Bare, &own));
    assert!(w.may(Bare, COMMENT, &own));
    assert!(!w.may(Bare, UPDATE, &own));
}

#[test]
fn a_link_admits_anyone_at_its_level_and_no_further() {
    let w = world();
    let theirs = w.clax(Maker);
    w.link(&theirs, Some(LinkAccess::Viewer));
    for who in EVERYONE {
        assert!(w.reads(who, &theirs), "{who:?}");
    }
    for who in OUTSIDERS {
        assert!(!w.may(who, COMMENT, &theirs), "{who:?}");
    }
    w.link(&theirs, Some(LinkAccess::Commenter));
    for who in OUTSIDERS {
        assert!(w.may(who, COMMENT, &theirs), "{who:?}");
        assert!(!w.may(who, UPDATE, &theirs), "{who:?}");
    }
    // Turned off, it admits no one it alone admitted.
    w.link(&theirs, None);
    for who in OUTSIDERS {
        assert!(!w.reads(who, &theirs), "{who:?}");
    }
    assert!(w.reads(Maker, &theirs));
}

#[test]
fn a_site_open_to_the_world_admits_no_session_that_nothing_else_admits() {
    let w = world();
    let theirs = w.clax(Maker);
    w.st.set_site_open_to_world(&theirs, true).unwrap();
    assert!(w.st.site_open_to_world(&theirs).unwrap());
    for who in [Who::Owner, Collaborator.into(), Who::Guest, Who::Link] {
        assert!(!w.reads(who, &theirs), "{who:?}");
    }
}

#[test]
fn no_one_reaches_a_deleted_clax() {
    let w = world();
    for by in [Named::Owner, Named::Person(Maker)] {
        let c = w.clax(by);
        w.share(&c, Collaborator, ShareAccess::Editor);
        w.link(&c, Some(LinkAccess::Commenter));
        w.st.set_site_open_to_world(&c, true).unwrap();
        w.st.delete_artifact(DAEMON, &c).unwrap();
        for who in EVERYONE {
            assert!(!w.reads(who, &c), "{who:?}");
        }
        assert!(!w.local_owner_reads(&c));
        assert_eq!(w.reach(by, &c), Reach::Gone);
        assert_eq!(w.st.link_access(c.as_str()).unwrap(), None);
        assert!(!w.st.site_open_to_world(&c).unwrap());
    }
}

#[test]
fn a_revoked_makers_claxen_are_gone_until_the_maker_is_reinstated() {
    let w = world();
    let theirs = w.clax(Maker);
    let own = w.clax(Named::Owner);
    w.share(&theirs, Collaborator, ShareAccess::Viewer);
    w.share(&theirs, Named::Owner, ShareAccess::Viewer);
    w.link(&theirs, Some(LinkAccess::Viewer));
    w.st.set_site_open_to_world(&theirs, true).unwrap();

    w.revoke(Maker);
    for who in [
        Who::Owner,
        Collaborator.into(),
        Bare.into(),
        Who::Guest,
        Who::Link,
    ] {
        assert!(!w.reads(who, &theirs), "{who:?}");
    }
    assert_eq!(w.reach(Maker, &theirs), Reach::Gone);
    assert_eq!(w.st.link_access(theirs.as_str()).unwrap(), None);
    assert!(!w.st.site_open_to_world(&theirs).unwrap());
    // The owner of a local daemon still reads it.
    assert!(w.local_owner_reads(&theirs));
    // What the owner made is untouched.
    assert!(w.reads(Who::Owner, &own));
    assert!(w.reads(Collaborator, &own));

    w.reinstate(Maker);
    for who in EVERYONE {
        assert!(w.reads(who, &theirs), "{who:?}");
    }
    assert!(w.st.site_open_to_world(&theirs).unwrap());
}

#[test]
fn a_revoked_persons_session_reads_only_by_the_link() {
    let w = world();
    let own = w.clax(Named::Owner);
    assert!(w.reads(Collaborator, &own));
    w.revoke(Collaborator);
    assert!(!w.session_reads(Collaborator, &own));
    w.link(&own, Some(LinkAccess::Viewer));
    assert!(w.session_reads(Collaborator, &own));
}
