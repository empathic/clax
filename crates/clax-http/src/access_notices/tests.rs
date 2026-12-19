use super::*;
use crate::access_host::{LocalAccess, MovingAccess};
use clax_core::audit::AuditCtx;
use clax_core::rights::Rights;
use clax_core::working::{Clock, ManualClock};
use clax_store::access_notices::NoticeKind;
use clax_store::github::GitHubUser;
use clax_store::hosted::{SignedIn, browser_session_id};
use clax_store::shares::{ShareAccess, ShareTo};
use clax_store::shell_access::ShellAccess;
use serde_json::json;
use std::sync::Mutex;

const DAEMON: &AuditCtx = &AuditCtx::DAEMON;

struct World {
    _dir: tempfile::TempDir,
    clock: Arc<ManualClock>,
    st: Arc<Store>,
    mia: SignedIn,
    locks: ArtifactLocks,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at("2026-12-17T12:00:00Z"));
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Arc::new(Store::open_with_clock(&home, clock.clone()).unwrap());
        st.hosted_setup(DAEMON, "Ada").unwrap();
        let mia = World::sign_in(&st);
        World {
            _dir: dir,
            clock,
            st,
            mia,
            locks: ArtifactLocks::default(),
        }
    }

    fn sign_in(st: &Store) -> SignedIn {
        let user = GitHubUser {
            id: 7,
            login: "mia-k".into(),
            name: None,
            avatar_url: None,
        };
        st.github_sign_in(DAEMON, &user, false).unwrap().0
    }

    fn mia(&self) -> String {
        self.mia.who.viewer.public_id.clone()
    }

    fn host(&self) -> MovingAccess<LocalAccess> {
        MovingAccess::new(
            LocalAccess::new(self.st.home().clone()),
            self.st.clone(),
            true,
        )
    }

    /// A clax of the owner's, moved to its store by `host`.
    async fn clax(&self, host: &dyn AccessHost) -> ArtifactId {
        self.clax_of(host, None, false).await
    }

    /// A clax of the owner's shared with Mia, moved to its store by `host`.
    async fn shared(&self, host: &dyn AccessHost) -> ArtifactId {
        self.clax_of(host, None, true).await
    }

    /// A clax made by `person` (the owner's for `None`), shared with Mia
    /// when `shared`, moved to its store by `host`.
    async fn clax_of(
        &self,
        host: &dyn AccessHost,
        person: Option<String>,
        shared: bool,
    ) -> ArtifactId {
        let aid = self.made_by(person);
        if shared {
            self.st
                .share_artifact_for_test(
                    DAEMON,
                    aid.as_str(),
                    &ShareTo::Person(self.mia()),
                    ShareAccess::Viewer,
                    None,
                )
                .unwrap();
        }
        host.call(&aid, AccessOp::Owed).await.unwrap();
        aid
    }

    /// A clax made by `person` (the owner's for `None`), not moved.
    fn made_by(&self, person: Option<String>) -> ArtifactId {
        let req = serde_json::from_value(json!({"contract": "clax@1.0", "title": "Plan",
            "files": {"index.html": {"content": "<main></main>", "encoding": "utf8"}}}))
        .unwrap();
        let mut p = clax_core::publish::validate(req).unwrap();
        p.person = person;
        let (a, _) = self.st.create_artifact(DAEMON, p, None).unwrap();
        ArtifactId::parse(&a.id).unwrap()
    }

    /// The clax's own store, opened beside its host.
    fn shell(&self, aid: &ArtifactId) -> ShellAccess {
        ShellAccess::open(&self.st.home().access_path(aid)).unwrap()
    }

    fn now(&self) -> i64 {
        self.clock.now().timestamp()
    }

    /// The operation of each notice due now, by clax and kind.
    fn ops(&self) -> Vec<(String, NoticeKind, AccessOp)> {
        let key = key_hex(&self.st.access_ticket_key().unwrap().verifying_key());
        (self.st.access_notices_due(100).unwrap().into_iter())
            .filter_map(|d| {
                Some((
                    d.owed.artifact,
                    d.owed.kind,
                    op_of(d.notice.as_ref()?, &key),
                ))
            })
            .collect()
    }

    fn op(&self, aid: &ArtifactId, kind: NoticeKind) -> AccessOp {
        (self.ops().into_iter())
            .find(|(a, k, _)| a == aid.as_str() && *k == kind)
            .map(|(_, _, op)| op)
            .unwrap()
    }
}

fn narrow() -> Rights {
    Rights::preset(clax_core::rights::PRESET_READER).unwrap()
}

fn nothing(_: &ArtifactId) {}

/// A host that fails the next `drops` notices it is sent, as a network
/// that loses them would.
struct Dropping<H> {
    inner: H,
    drops: Mutex<usize>,
}

#[async_trait::async_trait]
impl<H: AccessHost> AccessHost for Dropping<H> {
    async fn call(&self, aid: &ArtifactId, op: AccessOp) -> Result<AccessReply> {
        let notice = matches!(
            op,
            AccessOp::PersonNotice { .. }
                | AccessOp::MakerNotice { .. }
                | AccessOp::SessionEnded { .. }
        );
        if notice {
            let mut drops = self.drops.lock().unwrap();
            if *drops > 0 {
                *drops -= 1;
                return Err(CoreError::Io(std::io::Error::other("dropped")));
            }
        }
        self.inner.call(aid, op).await
    }

    async fn erase(&self, aid: &ArtifactId) -> Result<()> {
        self.inner.erase(aid).await
    }
}

#[tokio::test]
async fn a_notice_owed_before_a_crash_is_delivered_by_the_next_send() {
    let w = World::new();
    let host = w.host();
    let x = w.shared(&host).await;
    assert_eq!(w.shell(&x).person(&w.mia()).unwrap(), None);
    w.st.set_person_rights(DAEMON, &w.mia(), Some(narrow()))
        .unwrap();
    // The process stops here: nothing was sent. A new one sends it.
    drop(host);
    let host = w.host();
    assert_eq!(
        send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await,
        1
    );
    let held = w.shell(&x).person(&w.mia()).unwrap().unwrap();
    assert_eq!(held, w.st.access_person(&w.mia()).unwrap().unwrap());
    assert_eq!(held.rights, Some(narrow()));
    assert_eq!(w.st.access_notices_due(100).unwrap(), vec![], "taken");
}

#[tokio::test]
async fn a_removal_takes_down_what_the_person_made_and_a_reinstatement_brings_it_back() {
    let w = World::new();
    let host = w.host();
    let made = w.clax_of(&host, Some(w.mia()), false).await;
    let shared = w.shared(&host).await;

    w.st.revoke_person(DAEMON, &w.mia()).unwrap();
    send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await;
    let r = w.shell(&made).replica().unwrap();
    assert!(r.record.taken_down);
    assert_eq!(
        w.st.access_state(&made).unwrap().version,
        r.version,
        "the instance's rows took the record the notice changed"
    );
    assert_eq!(
        w.shell(&shared).person(&w.mia()).unwrap().unwrap().rights,
        None
    );

    w.st.reinstate_person(DAEMON, &w.mia()).unwrap();
    send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await;
    assert!(!w.shell(&made).replica().unwrap().record.taken_down);
    assert!((w.shell(&shared).person(&w.mia()).unwrap().unwrap().rights).is_some());
    assert_eq!(w.st.access_notices_due(100).unwrap(), vec![]);
}

#[tokio::test]
async fn a_sign_out_reaches_the_claxen_of_its_own_session_alone() {
    let w = World::new();
    let host = w.host();
    let laptop = World::sign_in(&w.st);
    let (x, y) = (w.clax(&host).await, w.clax(&host).await);
    let s1 = browser_session_id(&w.mia.session.sha256_hex());
    let s2 = browser_session_id(&laptop.session.sha256_hex());
    for (aid, session) in [(&x, &s1), (&y, &s2)] {
        let r = w.st.access_record_pass(aid, session, &w.mia()).unwrap();
        assert!(r.recorded);
    }
    w.st.end_browser_session(DAEMON, w.mia.session.expose(), "sign_out")
        .unwrap();
    assert_eq!(
        send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await,
        1
    );
    let ended = |aid: &ArtifactId| -> Vec<String> {
        (w.shell(aid).app_asks(w.now()).unwrap().ended.into_iter())
            .map(|e| e.session)
            .collect()
    };
    assert_eq!(ended(&x), vec![s1.clone()]);
    assert_eq!(
        ended(&y),
        Vec::<String>::new(),
        "the laptop's session goes on"
    );
}

#[tokio::test]
async fn a_dropped_notice_is_sent_again_and_a_repeated_or_late_one_changes_nothing() {
    let w = World::new();
    let host = Dropping {
        inner: w.host(),
        drops: Mutex::new(1),
    };
    let x = w.shared(&host).await;
    w.st.set_person_rights(DAEMON, &w.mia(), Some(narrow()))
        .unwrap();
    let narrowed = w.op(&x, NoticeKind::Person);

    // Dropped: still owed, not due again before its backoff.
    assert_eq!(
        send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await,
        1
    );
    assert_eq!(w.shell(&x).person(&w.mia()).unwrap(), None);
    assert_eq!(
        send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await,
        0
    );
    w.clock
        .advance(clax_store::access_notices::NOTICE_RETRY_BASE.as_secs() as i64);
    assert_eq!(
        send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await,
        1
    );
    let held = w.shell(&x).person(&w.mia()).unwrap().unwrap();
    assert_eq!(held.rights, Some(narrow()));

    // Delivered twice: the second changes nothing, not even the generation.
    let before = w.shell(&x).replica().unwrap();
    let again = host.call(&x, narrowed.clone()).await.unwrap();
    assert_eq!(again.unconfirmed, None);
    assert_eq!(w.shell(&x).replica().unwrap(), before);
    assert_eq!(w.shell(&x).person(&w.mia()).unwrap().unwrap(), held);

    // Late, after a newer one: ignored.
    w.st.set_person_rights(DAEMON, &w.mia(), None).unwrap();
    send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await;
    let newest = w.shell(&x).person(&w.mia()).unwrap().unwrap();
    assert!(newest.revision > held.revision);
    host.call(&x, narrowed).await.unwrap();
    assert_eq!(w.shell(&x).person(&w.mia()).unwrap().unwrap(), newest);
}

#[tokio::test]
async fn a_removal_and_a_reinstatement_racing_a_rights_change_end_at_the_newest() {
    let w = World::new();
    let host = w.host();
    let made = w.clax_of(&host, Some(w.mia()), true).await;
    // Each change's notices, as each would be sent the moment after it.
    w.st.revoke_person(DAEMON, &w.mia()).unwrap();
    let removal = (
        w.op(&made, NoticeKind::Person),
        w.op(&made, NoticeKind::Maker),
    );
    w.st.reinstate_person(DAEMON, &w.mia()).unwrap();
    let back = (
        w.op(&made, NoticeKind::Person),
        w.op(&made, NoticeKind::Maker),
    );
    w.st.set_person_rights(DAEMON, &w.mia(), Some(narrow()))
        .unwrap();
    let rights = w.op(&made, NoticeKind::Person);
    let newest = w.st.access_person(&w.mia()).unwrap().unwrap();

    // Arriving in the worst order: the rights change, then the
    // reinstatement, then the removal.
    for op in [rights, back.0, back.1, removal.0, removal.1] {
        host.call(&made, op).await.unwrap();
    }
    let shell = w.shell(&made);
    assert_eq!(shell.person(&w.mia()).unwrap().unwrap(), newest);
    assert!(!shell.replica().unwrap().record.taken_down, "reinstated");

    // What the instance itself sends: only the newest, once.
    assert_eq!(
        send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await,
        2
    );
    assert_eq!(shell.person(&w.mia()).unwrap().unwrap(), newest);
    assert!(!shell.replica().unwrap().record.taken_down);
}

#[tokio::test]
async fn a_first_pass_answer_crosses_and_parses_back() {
    let w = World::new();
    let host = w.host();
    let x = w.clax(&host).await;
    let session = browser_session_id(&w.mia.session.sha256_hex());
    let r = w.st.access_record_pass(&x, &session, &w.mia()).unwrap();
    let key = w.st.access_ticket_key().unwrap().verifying_key();
    let wire = WireRecorded::new(&r, &key);
    let back: WireRecorded = serde_json::from_str(&serde_json::to_string(&wire).unwrap()).unwrap();
    let (parsed, k) = back.parse().unwrap();
    assert_eq!(parsed, r);
    assert_eq!(k.to_bytes(), key.to_bytes());
}

/// A maker notice sent before a clax's move and delivered after it, once
/// the maker was reinstated, leaves the clax up: the import holds the
/// maker's revision as its takedown revision.
#[tokio::test]
async fn a_maker_notice_older_than_the_moved_record_changes_nothing() {
    let w = World::new();
    let host = w.host();
    let made = w.made_by(Some(w.mia()));
    w.st.access_moving(&made).unwrap();
    w.st.revoke_person(DAEMON, &w.mia()).unwrap();
    let removal = w.op(&made, NoticeKind::Maker);
    w.st.reinstate_person(DAEMON, &w.mia()).unwrap();
    host.call(&made, AccessOp::Owed).await.unwrap();
    let moved = w.shell(&made).replica().unwrap();
    assert!(!moved.record.taken_down);

    // The removal, in flight across the move, lands late.
    host.call(&made, removal).await.unwrap();
    assert_eq!(w.shell(&made).replica().unwrap(), moved);
    // And the reinstatement still owed changes nothing either.
    send_due_with(&w.locks, &w.st, &host, BATCH, &nothing).await;
    assert!(!w.shell(&made).replica().unwrap().record.taken_down);
    assert_eq!(w.st.access_notices_due(100).unwrap(), vec![]);
}

/// A notice that changes a clax's record and a route's change to it, at
/// once, each hold the clax's lock from the call to the write: the rows
/// end at the store's record, holding both.
#[tokio::test]
async fn a_notice_and_a_route_s_change_at_once_leave_the_rows_at_the_store_s_record() {
    let w = World::new();
    let host = w.host();
    let made = w.clax_of(&host, Some(w.mia()), false).await;
    w.st.revoke_person(DAEMON, &w.mia()).unwrap();
    let link = AccessOp::General {
        link: Some("viewer".into()),
        listed: false,
    };
    let id = made.clone();
    let (_, changed) = tokio::join!(
        send_due_with(&w.locks, &w.st, &host, BATCH, &nothing),
        crate::access_host::changed_in(&w.locks, &host, &w.st, &made, link, move |st, r| {
            st.set_general_access_answered(
                DAEMON,
                id.as_str(),
                Some(clax_store::hosted::LinkAccess::Viewer),
                None,
                r,
            )
            .map(drop)
        }),
    );
    changed.unwrap();
    let r = w.shell(&made).replica().unwrap();
    assert!(r.record.taken_down);
    assert_eq!(w.st.access_state(&made).unwrap().version, r.version);
    assert_eq!(r.record.link, Some(clax_store::hosted::LinkAccess::Viewer));
    assert_eq!(
        w.st.export_access(&made, true).unwrap().record,
        r.record,
        "the rows hold the store's record, the link and the takedown"
    );
    assert_eq!(w.st.access_notices_due(100).unwrap(), vec![]);
}

/// A first pass end to end: the shell object asks the instance, the
/// instance records it and answers on the wire ([`WireRecorded`]), and the
/// shell object takes the answer and hands out the pass.
#[tokio::test]
async fn a_first_pass_goes_from_the_shell_s_ask_through_the_instance_s_answer() {
    use clax_store::shell_access::Issue;
    let w = World::new();
    let host = w.host();
    let x = w.clax_of(&host, Some(w.mia()), false).await;
    let (ticket, _) = (w.st.access_ticket(&w.mia.session.sha256_hex()))
        .unwrap()
        .unwrap();
    let shell = w.shell(&x);
    let asked = shell.pass_for_ticket(ticket.expose(), w.now()).unwrap();
    let Issue::AskInstance { session, person } = asked.answer else {
        panic!("a first pass asks the instance: {asked:?}");
    };
    let call = FirstPass {
        artifact: x.as_str().to_string(),
        session,
        person,
    };
    let r = (w.st.access_record_pass(&x, &call.session, &call.person)).unwrap();
    let key = w.st.access_ticket_key().unwrap().verifying_key();
    let wire: WireRecorded =
        serde_json::from_str(&serde_json::to_string(&WireRecorded::new(&r, &key)).unwrap())
            .unwrap();
    let (answer, k) = wire.parse().unwrap();
    let issued = shell
        .first_pass_recorded(ticket.expose(), &answer, &k, w.now())
        .unwrap();
    assert!(matches!(issued.answer, Issue::Pass(_)), "{issued:?}");
}
