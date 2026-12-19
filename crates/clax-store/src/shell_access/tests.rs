//! The access design's rules (2026-12-17, "Access lives with the clax") at
//! one clax's store, and the schedules `antithesis/access-model`'s
//! `tests/holes.rs` pins that concern a shell object, replayed against it:
//! each test named after a hole shows the store closes it.

use super::*;
use clax_core::access::{
    AppFacts, NotServed, REPROOF_S, TICKET_LIFE_S, TicketClaims, serve, verify_pass,
};
use clax_core::rights::{PRESET_COLLABORATOR, PRESET_FULL, PRESET_READER};
use std::collections::HashSet;

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;
const CLAX: &str = "7q3k9mzx2b4t";
const ANN: &str = "ann";
const BO: &str = "bo";
const MIA: &str = "mia";
const OWNER: &str = "own";

fn instance() -> SigningKey {
    SigningKey::from_seed(&[1; 32])
}

fn ikey() -> VerifyingKey {
    instance().verifying_key()
}

/// Mia's clax, shared with Ann as an editor.
fn record() -> Record {
    Record {
        maker: Some(MIA.into()),
        taken_down: false,
        shares: vec![(ANN.into(), ShareAccess::Editor)],
        link: None,
        listed: false,
        world: false,
    }
}

fn import(record: Record) -> Import {
    Import {
        clax: CLAX.into(),
        owner: OWNER.into(),
        hosted: true,
        record,
        takedown_revision: 1,
        instance_key: ikey(),
    }
}

fn store_with(record: Record) -> ShellAccess {
    let s = ShellAccess::open_on(Connection::open_in_memory().unwrap()).unwrap();
    assert!(s.import(&import(record), [7; 32]).unwrap());
    s
}

fn store() -> ShellAccess {
    store_with(record())
}

fn person(revision: u64, rights: Option<Rights>, named: bool) -> PersonRights {
    PersonRights {
        revision,
        rights,
        named,
    }
}

fn preset(name: &str) -> Option<Rights> {
    Some(Rights::preset(name).unwrap())
}

/// The collaborator preset, a person's default, with a display name.
fn collaborator(revision: u64) -> PersonRights {
    person(revision, preset(PRESET_COLLABORATOR), true)
}

/// The collaborator preset, without a display name.
fn unnamed(revision: u64) -> PersonRights {
    person(revision, preset(PRESET_COLLABORATOR), false)
}

fn interact() -> PersonRights {
    collaborator(1)
}

fn removed(revision: u64) -> PersonRights {
    person(revision, None, true)
}

fn ticket(session: &str, person: &str, rights: PersonRights, issued: i64) -> String {
    let claims = TicketClaims {
        session: session.into(),
        person: person.into(),
        person_rights: rights,
        issued,
        session_expires: NOW + 30 * DAY,
    };
    instance().sign_ticket(&claims).unwrap().expose().to_owned()
}

fn pass_of(i: Issued) -> String {
    match i.answer {
        Issue::Pass(p) => p.expose().to_owned(),
        other => panic!("no pass: {other:?}"),
    }
}

fn refusal(i: Issued) -> NoPass {
    match i.answer {
        Issue::Refused(why) => why,
        other => panic!("not refused: {other:?}"),
    }
}

/// A first pass by `t`, through both halves, the instance answering with
/// `r` at `now`.
fn first_pass_at(s: &ShellAccess, t: &str, r: PersonRights, now: i64) -> Issued {
    let Issue::AskInstance { session, person } = s.pass_for_ticket(t, now).unwrap().answer else {
        panic!("the first pass did not ask the instance");
    };
    let answer = Recorded {
        session,
        person,
        recorded: true,
        rights: r,
    };
    s.first_pass_recorded(t, &answer, &ikey(), now).unwrap()
}

/// `person`'s first pass in `session`, at `NOW`.
fn first_pass(s: &ShellAccess, session: &str, person: &str, r: PersonRights) -> String {
    pass_of(first_pass_at(
        s,
        &ticket(session, person, r.clone(), NOW),
        r,
        NOW,
    ))
}

fn claims(s: &ShellAccess, pass: &str, now: i64) -> PassClaims {
    let key = s.app_asks(now).unwrap().app.key;
    verify_pass(pass, &[key], CLAX, now).unwrap().into_claims()
}

fn generation(s: &ShellAccess) -> u64 {
    s.app_asks(NOW).unwrap().app.generation
}

fn version(s: &ShellAccess) -> u64 {
    s.conn
        .query_row("SELECT version FROM record", [], |r| r.get(0))
        .unwrap()
}

/// Whether an app object at `generation`, knowing no ended session,
/// serves `pass` at `now`.
fn served(
    s: &ShellAccess,
    pass: &str,
    generation: u64,
    now: i64,
) -> std::result::Result<(), NotServed> {
    let key = s.app_asks(now).unwrap().app.key;
    let p = verify_pass(pass, &[key], CLAX, now).unwrap();
    let none = HashSet::new();
    let app = AppFacts {
        generation: Some(generation),
        ended_sessions: &none,
    };
    serve(&p, &app, now)
}

/// Asserts what one change did: whether it changed the record or the
/// generation, and whether it raised the generation.
fn changed(s: &ShellAccess, sends: &Sends, (g, v): (u64, u64), raised: bool) -> (u64, u64) {
    let now = (generation(s), version(s));
    if raised {
        assert_eq!(now, (g + 1, v + 1), "{sends:?}");
        assert_eq!(sends.app.as_ref().map(|a| a.generation), Some(g + 1));
    } else {
        assert_eq!(now, (g, v + 1), "{sends:?}");
        assert_eq!(sends.app, None);
    }
    assert_eq!(sends.instance.as_ref().map(|r| r.version), Some(v + 1));
    now
}

#[test]
fn a_new_store_has_no_record_until_its_import_and_the_import_overwrites_until_fenced() {
    let s = ShellAccess::open_on(Connection::open_in_memory().unwrap()).unwrap();
    assert!(matches!(
        s.share(BO, ShareAccess::Viewer),
        Err(CoreError::NotFound)
    ));
    assert!(matches!(s.owed(), Err(CoreError::NotFound)));
    assert!(s.import(&import(record()), [7; 32]).unwrap());
    let mut open = record();
    open.world = true;
    assert!(s.import(&import(open.clone()), [8; 32]).unwrap());
    let first = s.app_asks(NOW).unwrap().app;
    assert_eq!((first.generation, first.open), (1, true));
    assert_eq!(first.key, SigningKey::from_seed(&[7; 32]).verifying_key());

    s.share(BO, ShareAccess::Viewer).unwrap();
    assert!(!s.import(&import(record()), [9; 32]).unwrap());
    let replica = s.owed().unwrap().instance.unwrap();
    open.shares.push((BO.into(), ShareAccess::Viewer));
    assert_eq!(replica.record, open);
    assert_eq!((replica.clax.as_str(), replica.version), (CLAX, 2));
}

#[test]
fn the_store_keeps_its_record_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clax").join("access.db");
    let s = ShellAccess::open(&path).unwrap();
    s.import(&import(record()), [7; 32]).unwrap();
    s.unshare(ANN).unwrap();
    drop(s);
    let s = ShellAccess::open(&path).unwrap();
    assert_eq!((generation(&s), version(&s)), (2, 2));
    assert!(s.owed().unwrap().instance.unwrap().record.shares.is_empty());
}

/// Rule 1, with rule 3's and the link pass's raises: the generation rises
/// exactly when someone loses access or has it lowered, and when the site
/// opens or closes to the world; the version with every change.
#[test]
fn the_generation_rises_exactly_when_access_is_taken_or_the_site_opens_or_closes() {
    let s = store();
    let mut at = (generation(&s), version(&s));
    type Step = Box<dyn Fn(&ShellAccess) -> Sends>;
    let steps: Vec<(Step, bool)> = vec![
        (
            Box::new(|s| s.share(BO, ShareAccess::Viewer).unwrap()),
            false,
        ),
        (
            Box::new(|s| s.share(BO, ShareAccess::Editor).unwrap()),
            false,
        ),
        (
            Box::new(|s| s.share(BO, ShareAccess::Commenter).unwrap()),
            true,
        ),
        (Box::new(|s| s.unshare(BO).unwrap()), true),
        (
            Box::new(|s| s.general_access(Some(LinkAccess::Viewer), false).unwrap()),
            false,
        ),
        (
            Box::new(|s| {
                s.general_access(Some(LinkAccess::Commenter), false)
                    .unwrap()
            }),
            false,
        ),
        (
            Box::new(|s| s.general_access(Some(LinkAccess::Commenter), true).unwrap()),
            false,
        ),
        (
            Box::new(|s| s.general_access(Some(LinkAccess::Viewer), true).unwrap()),
            true,
        ),
        (Box::new(|s| s.general_access(None, true).unwrap()), true),
        (Box::new(|s| s.world(true).unwrap()), true),
        (Box::new(|s| s.world(false).unwrap()), true),
    ];
    for (i, (step, raised)) in steps.iter().enumerate() {
        let sends = step(&s);
        at = changed(&s, &sends, at, *raised);
        assert_eq!(sends.app_ended, [], "step {i}");
    }
    // The same value again changes nothing.
    assert_eq!(s.share(ANN, ShareAccess::Editor).unwrap(), Sends::default());
    assert_eq!(s.unshare(BO).unwrap(), Sends::default());
    assert_eq!(s.general_access(None, true).unwrap(), Sends::default());
    assert_eq!(s.world(false).unwrap(), Sends::default());
    assert_eq!((generation(&s), version(&s)), at);
}

/// Rules 3 and 4: opening the site raises the generation with the fact;
/// a change that takes access away (closing it among them) is answered
/// as confirmed only once the app object keeps the new generation, which
/// the alarm sends until it does.
#[test]
fn a_change_that_takes_access_away_waits_for_the_app_object() {
    let s = store();
    let opened = s.world(true).unwrap();
    assert_eq!(opened.confirm, None);
    assert!(opened.app.unwrap().open);
    s.app_confirms(Some(2), &[]).unwrap();
    let closed = s.world(false).unwrap();
    assert_eq!(closed.confirm, Some(3));
    assert!(!closed.app.unwrap().open);
    let away = s.unshare(ANN).unwrap();
    assert_eq!(away.confirm, Some(4));
    assert_eq!(s.owed().unwrap().app.map(|a| a.generation), Some(4));
    assert_eq!(s.app_confirms(Some(3), &[]).unwrap(), 3);
    assert_eq!(s.owed().unwrap().app.map(|a| a.generation), Some(4));
    assert_eq!(s.app_confirms(Some(4), &[]).unwrap(), 4);
    assert_eq!(s.owed().unwrap().app, None);
    assert_eq!(s.app_confirms(Some(2), &[]).unwrap(), 4);
    assert_eq!(s.app_confirms(Some(9), &[]).unwrap(), 4);
}

/// Rule 6: a session's first pass at a clax waits for the instance to
/// record it; later passes of that session do not ask again. The instance
/// refuses for an ended session, and then no pass is issued.
#[test]
fn a_first_pass_waits_for_the_instance_s_record() {
    let s = store();
    let t = ticket("ses_a", ANN, interact(), NOW);
    let pass = pass_of(first_pass_at(&s, &t, interact(), NOW));
    let c = claims(&s, &pass, NOW);
    assert_eq!(
        (c.clax.as_str(), c.level, c.generation, c.proved),
        (CLAX, Level::Interact, 1, NOW)
    );
    assert!(matches!(&c.holder, Holder::Session(h) if h.session == "ses_a" && h.person == ANN));
    assert_eq!(served(&s, &pass, 1, NOW), Ok(()));

    let again = ticket("ses_a", ANN, interact(), NOW + 60);
    assert_eq!(
        claims(
            &s,
            &pass_of(s.pass_for_ticket(&again, NOW + 60).unwrap()),
            NOW + 60
        )
        .proved,
        NOW + 60
    );

    let t = ticket("ses_x", ANN, interact(), NOW);
    let answer = Recorded {
        session: "ses_x".into(),
        person: ANN.into(),
        recorded: false,
        rights: interact(),
    };
    assert!(matches!(
        s.pass_for_ticket(&t, NOW).unwrap().answer,
        Issue::AskInstance { .. }
    ));
    let refused = s.first_pass_recorded(&t, &answer, &ikey(), NOW).unwrap();
    assert_eq!(refusal(refused), NoPass::InstanceRefused);
    assert!(matches!(
        s.pass_for_ticket(&t, NOW).unwrap().answer,
        Issue::AskInstance { .. }
    ));

    let forged = SigningKey::from_seed(&[5; 32]);
    let claims = TicketClaims {
        session: "ses_a".into(),
        person: ANN.into(),
        person_rights: interact(),
        issued: NOW,
        session_expires: NOW + DAY,
    };
    let forged = forged.sign_ticket(&claims).unwrap();
    let refused = s.pass_for_ticket(forged.expose(), NOW).unwrap();
    assert_eq!(refusal(refused), NoPass::Ticket(Refused::UnknownKey));
    let stranger = ticket("ses_b", BO, interact(), NOW);
    let refused = s.pass_for_ticket(&stranger, NOW).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));
}

/// holes.rs `a_first_pass_is_handed_out_after_the_re_proof_limit`: the
/// instance's answer arrives after the ticket died, so no pass is handed
/// out, though the session is recorded; one arriving within the ticket's
/// life is.
#[test]
fn a_first_pass_is_handed_out_after_the_re_proof_limit() {
    let s = store();
    let late = NOW + REPROOF_S + 60;
    let t = ticket("ses_a", ANN, interact(), NOW);
    let Issue::AskInstance { session, person } = s.pass_for_ticket(&t, NOW).unwrap().answer else {
        panic!("no question");
    };
    let answer = Recorded {
        session,
        person,
        recorded: true,
        rights: interact(),
    };
    let refused = s.first_pass_recorded(&t, &answer, &ikey(), late).unwrap();
    assert_eq!(refusal(refused), NoPass::Ticket(Refused::Expired));
    let fresh = ticket("ses_a", ANN, interact(), late);
    assert!(matches!(
        s.pass_for_ticket(&fresh, late).unwrap().answer,
        Issue::Pass(_)
    ));

    let t = ticket("ses_b", ANN, interact(), NOW);
    pass_of(first_pass_at(&s, &t, interact(), NOW + TICKET_LIFE_S));
}

/// Rule 5: a renewal without a ticket keeps `proved` and is refused past
/// the re-proof limit; one with a ticket of the same session proves it
/// again; none is issued to someone the record no longer admits.
#[test]
fn a_renewal_needs_a_ticket_past_the_re_proof_limit() {
    let s = store();
    let pass = first_pass(&s, "ses_a", ANN, interact());
    s.share(BO, ShareAccess::Viewer).unwrap();
    s.share(BO, ShareAccess::Editor).unwrap();
    let renewed = pass_of(s.renew(&pass, None, NOW + REPROOF_S).unwrap());
    let c = claims(&s, &renewed, NOW + REPROOF_S);
    assert_eq!((c.proved, c.generation), (NOW, 1));
    let refused = s.renew(&pass, None, NOW + REPROOF_S + 1).unwrap();
    assert_eq!(refusal(refused), NoPass::NeedsTicket);

    let later = NOW + 2 * 3600;
    let t = ticket("ses_a", ANN, interact(), later);
    let reproved = pass_of(s.renew(&pass, Some(&t), later).unwrap());
    assert_eq!(claims(&s, &reproved, later).proved, later);
    let bos = ticket("ses_b", BO, interact(), later);
    assert_eq!(
        refusal(s.renew(&pass, Some(&bos), later).unwrap()),
        NoPass::OtherSession
    );

    s.unshare(ANN).unwrap();
    let refused = s.renew(&reproved, None, later).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));
    let refused = s.renew(&reproved, Some(&t), later).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));

    let other = ShellAccess::open_on(Connection::open_in_memory().unwrap()).unwrap();
    other.import(&import(record()), [8; 32]).unwrap();
    let theirs = first_pass(&other, "ses_a", ANN, interact());
    let refused = s.renew(&theirs, None, NOW).unwrap();
    assert_eq!(refusal(refused), NoPass::Pass(Refused::UnknownKey));
}

/// holes.rs `a_change_to_one_person_closed_everyone_s_socket` and
/// `rule_11_asks_once_and_a_lost_ask_is_never_made_again`: Bo's share
/// removed, Ann's pass of the older generation is renewed in place, as
/// often as the app object asks; Bo's is refused.
#[test]
fn a_change_to_one_person_closed_everyone_s_socket() {
    let s = store();
    s.share(BO, ShareAccess::Viewer).unwrap();
    let ann = first_pass(&s, "ses_a", ANN, interact());
    let bo = first_pass(&s, "ses_b", BO, interact());
    let g = s.unshare(BO).unwrap().confirm.unwrap();
    s.app_confirms(Some(g), &[]).unwrap();
    assert_eq!(served(&s, &ann, g, NOW), Err(NotServed::OldGeneration));
    let first = pass_of(s.renew(&ann, None, NOW + 60).unwrap());
    let again = pass_of(s.renew(&ann, None, NOW + 60).unwrap());
    assert_eq!(first, again);
    assert_eq!(served(&s, &first, g, NOW + 60), Ok(()));
    let refused = s.renew(&bo, None, NOW + 60).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));
}

#[test]
fn rule_11_asks_once_and_a_lost_ask_is_never_made_again() {
    let s = store();
    s.share(BO, ShareAccess::Viewer).unwrap();
    let ann = first_pass(&s, "ses_a", ANN, interact());
    s.unshare(BO).unwrap();
    // The first answer is lost; the ask made again changes nothing and
    // gets a pass as good.
    let lost = s.renew(&ann, None, NOW + 60).unwrap();
    let before = (generation(&s), version(&s));
    let again = s.renew(&ann, None, NOW + 60).unwrap();
    assert_eq!(lost, again);
    assert_eq!(again.sends, Sends::default());
    assert_eq!((generation(&s), version(&s)), before);
}

/// holes.rs `an_erased_app_object_serves_a_pass_a_confirmed_change_revoked`:
/// an app object that lost its storage asks, and the answer carries the
/// generation the confirmed change raised, so the revoked pass stays
/// refused.
#[test]
fn an_erased_app_object_serves_a_pass_a_confirmed_change_revoked() {
    let s = store();
    let ann = first_pass(&s, "ses_a", ANN, interact());
    let g = s.unshare(ANN).unwrap().confirm.unwrap();
    s.app_confirms(Some(g), &[]).unwrap();
    let answer = s.app_asks(NOW).unwrap();
    assert_eq!(answer.app.generation, g);
    assert_eq!(
        served(&s, &ann, answer.app.generation, NOW),
        Err(NotServed::OldGeneration)
    );
}

/// Rule 7 and holes.rs
/// `a_sign_out_that_raises_the_generation_cuts_off_the_other_session`: a
/// sign-out raises no generation; the session's passes are refused, by
/// ticket or not, and Ann's other session renews as before.
#[test]
fn a_sign_out_that_raises_the_generation_cuts_off_the_other_session() {
    let s = store();
    let a0 = first_pass(&s, "ses_a0", ANN, interact());
    let a1 = first_pass(&s, "ses_a1", ANN, interact());
    let before = (generation(&s), version(&s));
    let sends = s.session_ended("ses_a0", NOW + 10, &ikey()).unwrap();
    assert_eq!(
        sends,
        Sends {
            app_ended: vec![EndedSession {
                session: "ses_a0".into(),
                learned: NOW + 10,
            }],
            ..Sends::default()
        }
    );
    assert_eq!((generation(&s), version(&s)), before);
    assert_eq!(
        refusal(s.renew(&a0, None, NOW + 20).unwrap()),
        NoPass::SessionEnded
    );
    let t = ticket("ses_a0", ANN, interact(), NOW + 20);
    assert_eq!(
        refusal(s.pass_for_ticket(&t, NOW + 20).unwrap()),
        NoPass::SessionEnded
    );
    assert_eq!(
        refusal(s.renew(&a0, Some(&t), NOW + 20).unwrap()),
        NoPass::SessionEnded
    );
    let renewed = pass_of(s.renew(&a1, None, NOW + 20).unwrap());
    assert_eq!(served(&s, &renewed, before.0, NOW + 20), Ok(()));
}

/// holes.rs `a_duplicated_sign_out_notice_raises_the_generation_twice`:
/// the notice taken twice changes nothing the second time.
#[test]
fn a_duplicated_sign_out_notice_raises_the_generation_twice() {
    let s = store();
    let before = (generation(&s), version(&s));
    let first = s.session_ended("ses_a", NOW, &ikey()).unwrap();
    assert_eq!(first.app_ended.len(), 1);
    assert_eq!(
        s.session_ended("ses_a", NOW + 5, &ikey()).unwrap(),
        Sends::default()
    );
    assert_eq!((generation(&s), version(&s)), before);
    assert_eq!(s.owed().unwrap().app_ended, first.app_ended);
}

/// holes.rs `an_ended_session_told_once_and_lost_is_served`: what a
/// session's end tells the app object is lost; the alarm tells it again
/// until the app object confirms it took it.
#[test]
fn an_ended_session_told_once_and_lost_is_served() {
    let s = store();
    let lost = s.session_ended("ses_a", NOW, &ikey()).unwrap().app_ended;
    assert_eq!(s.owed().unwrap().app_ended, lost);
    s.app_confirms(None, &["ses_other".into()]).unwrap();
    assert_eq!(s.owed().unwrap().app_ended, lost);
    s.app_confirms(None, &["ses_a".into()]).unwrap();
    assert_eq!(s.owed().unwrap().app_ended, []);
}

/// holes.rs `an_erased_app_object_that_ignores_an_ended_session_serves_it`:
/// a session ends between an erased app object's question and its answer.
/// The answer had no ended session; the end is still told, and again from
/// the alarm, until taken. Every later answer carries it, until the hard
/// limit has passed since the shell object learned it.
#[test]
fn an_erased_app_object_that_ignores_an_ended_session_serves_it() {
    let s = store();
    assert_eq!(s.app_asks(NOW).unwrap().ended, []);
    let told = s.session_ended("ses_a", NOW, &ikey()).unwrap().app_ended;
    assert_eq!(told.len(), 1);
    assert_eq!(s.owed().unwrap().app_ended, told);
    assert_eq!(s.app_asks(NOW + HARD_LIMIT_S).unwrap().ended, told);
    assert_eq!(s.app_asks(NOW + HARD_LIMIT_S + 1).unwrap().ended, []);
}

/// Rule 8: a person's notice is taken only with a larger revision; a
/// lowering or removal raises the generation and passes follow it, a raise
/// does not.
#[test]
fn a_person_s_notice_takes_only_a_larger_revision() {
    let s = store();
    let pass = first_pass(&s, "ses_a", ANN, interact());
    let g = generation(&s);
    let lowered = s.person_notice(ANN, unnamed(2), &ikey()).unwrap();
    assert_eq!(
        (lowered.confirm, lowered.app.map(|a| a.generation)),
        (Some(g + 1), Some(g + 1))
    );
    let renewed = pass_of(s.renew(&pass, None, NOW).unwrap());
    assert_eq!(claims(&s, &renewed, NOW).level, Level::View);
    let late = s.person_notice(ANN, collaborator(1), &ikey()).unwrap();
    assert_eq!(late, Sends::default());
    s.person_notice(ANN, removed(3), &ikey()).unwrap();
    assert_eq!(generation(&s), g + 2);
    let refused = s.renew(&pass, None, NOW).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));
    let raised = s.person_notice(ANN, collaborator(4), &ikey()).unwrap();
    assert_eq!((raised.app, generation(&s)), (None, g + 2));
    assert_eq!(
        s.person_notice(ANN, removed(4), &ikey()).unwrap(),
        Sends::default()
    );
    let renewed = pass_of(s.renew(&pass, None, NOW).unwrap());
    assert_eq!(claims(&s, &renewed, NOW).level, Level::Interact);
}

/// holes.rs `a_person_s_rights_never_reach_a_shell_object`: no notice
/// reaches the shell object, but the ticket and the instance's answer
/// carry the person's revision and rights. Lowered then raised, Ann is
/// admitted at her rights; Bo, lowered before his share, at his lowered
/// ones.
#[test]
fn a_person_s_rights_never_reach_a_shell_object() {
    let s = store();
    let pass = first_pass(&s, "ses_a", ANN, interact());
    // Ann lowered (revision 2) and raised (3): neither notice arrives.
    let t = ticket("ses_a", ANN, collaborator(3), NOW + 60);
    let renewed = pass_of(s.renew(&pass, Some(&t), NOW + 60).unwrap());
    assert_eq!(claims(&s, &renewed, NOW + 60).level, Level::Interact);
    assert_eq!(
        s.person_notice(ANN, unnamed(2), &ikey()).unwrap(),
        Sends::default()
    );

    // Bo lowered to view (revision 2), then shared as an editor.
    s.share(BO, ShareAccess::Editor).unwrap();
    let bo = first_pass(&s, "ses_b", BO, unnamed(2));
    assert_eq!(claims(&s, &bo, NOW).level, Level::View);
}

/// Rule 13 and holes.rs
/// `rule_13_leaves_an_open_site_closed_after_its_maker_is_reinstated`:
/// taking the maker down admits no one and closes the site; reinstating
/// raises the generation again, carrying the site open.
#[test]
fn rule_13_leaves_an_open_site_closed_after_its_maker_is_reinstated() {
    let s = store();
    let ann = first_pass(&s, "ses_a", ANN, interact());
    s.general_access(Some(LinkAccess::Viewer), false).unwrap();
    s.world(true).unwrap();
    let g = generation(&s);
    let down = s.maker_notice(2, true, &ikey()).unwrap();
    assert_eq!(down.confirm, Some(g + 1));
    assert_eq!(
        down.app.as_ref().map(|a| (a.generation, a.open)),
        Some((g + 1, false))
    );
    assert!(down.instance.unwrap().record.taken_down);
    assert_eq!(
        refusal(s.renew(&ann, None, NOW).unwrap()),
        NoPass::NotAdmitted(Refusal::Gone)
    );
    assert_eq!(
        refusal(s.link_pass(NOW).unwrap()),
        NoPass::NotAdmitted(Refusal::Gone)
    );

    let up = s.maker_notice(3, false, &ikey()).unwrap();
    assert_eq!(up.confirm, None);
    assert_eq!(up.app.map(|a| (a.generation, a.open)), Some((g + 2, true)));
    let renewed = pass_of(s.renew(&ann, None, NOW).unwrap());
    assert_eq!(claims(&s, &renewed, NOW).generation, g + 2);
    pass_of(s.link_pass(NOW).unwrap());
}

/// holes.rs
/// `rule_13_read_with_one_revision_per_person_never_takes_the_clax_down`:
/// one removal owes the clax rule 8's notice and rule 13's at the same
/// revision; the second still takes the clax down. A takedown notice no
/// newer than the one held changes nothing.
#[test]
fn rule_13_read_with_one_revision_per_person_never_takes_the_clax_down() {
    let s = store();
    s.person_notice(MIA, removed(2), &ikey()).unwrap();
    let down = s.maker_notice(2, true, &ikey()).unwrap();
    assert!(down.instance.unwrap().record.taken_down);
    assert_eq!(s.maker_notice(2, false, &ikey()).unwrap(), Sends::default());
    assert_eq!(s.maker_notice(1, false, &ikey()).unwrap(), Sends::default());
    let up = s.maker_notice(4, true, &ikey()).unwrap();
    assert_eq!((up.app, up.instance), (None, None));
}

/// The link pass: issued on the link alone, proved when the shell object
/// found the link on, renewed by issuing anew; refused once the link is
/// off.
#[test]
fn a_link_pass_lives_by_the_link() {
    let s = store();
    let refused = s.link_pass(NOW).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));
    s.general_access(Some(LinkAccess::Commenter), true).unwrap();
    let pass = pass_of(s.link_pass(NOW).unwrap());
    let c = claims(&s, &pass, NOW);
    assert_eq!(
        (c.holder, c.level, c.proved),
        (Holder::Link, Level::Public, NOW)
    );
    s.share(BO, ShareAccess::Viewer).unwrap();
    s.unshare(BO).unwrap();
    let later = NOW + 2 * 3600;
    let renewed = pass_of(s.renew(&pass, None, later).unwrap());
    let c = claims(&s, &renewed, later);
    assert_eq!((c.proved, c.generation), (later, generation(&s)));
    s.general_access(None, false).unwrap();
    let refused = s.renew(&pass, None, later).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));
}

/// The decision is [`read_level`]'s: the owner holds `admin` at what the
/// owner made and nothing beyond it unshared; a person's rights apply
/// within their reach, reader rights as well as any.
#[test]
fn passes_carry_the_decision_s_level() {
    let owner_rights = person(1, preset(PRESET_FULL), true);
    let s = store();
    let t = ticket("ses_o", OWNER, owner_rights.clone(), NOW);
    let refused = s.pass_for_ticket(&t, NOW).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));

    let mut owners = record();
    owners.maker = None;
    owners.shares.clear();
    let s = store_with(owners);
    let pass = first_pass(&s, "ses_o", OWNER, owner_rights.clone());
    assert_eq!(claims(&s, &pass, NOW).level, Level::Admin);
    let reader = first_pass(&s, "ses_b", BO, person(1, preset(PRESET_READER), true));
    assert_eq!(claims(&s, &reader, NOW).level, Level::Interact);
    let t = ticket("ses_c", "cy", removed(1), NOW);
    let refused = s.pass_for_ticket(&t, NOW).unwrap();
    assert_eq!(refusal(refused), NoPass::NotAdmitted(Refusal::NotAdmitted));
}

/// The replica, and holes.rs
/// `the_replica_takes_an_older_answer_of_the_same_generation`: two changes
/// that raise no generation carry versions in their order.
#[test]
fn the_replica_takes_an_older_answer_of_the_same_generation() {
    let s = store();
    let shared = s.share(BO, ShareAccess::Editor).unwrap().instance.unwrap();
    let linked = s
        .general_access(Some(LinkAccess::Viewer), false)
        .unwrap()
        .instance
        .unwrap();
    assert_eq!(shared.generation, linked.generation);
    assert!(linked.version > shared.version);
    assert_eq!(linked.record.link, Some(LinkAccess::Viewer));
}

/// holes.rs `the_replica_misses_a_lost_answer`: the answer to a change is
/// lost; the alarm sends the record until the instance confirms it.
#[test]
fn the_replica_misses_a_lost_answer() {
    let s = store();
    let lost = s.share(BO, ShareAccess::Editor).unwrap().instance.unwrap();
    assert_eq!(s.owed().unwrap().instance, Some(lost.clone()));
    s.instance_confirms(lost.version - 1).unwrap();
    assert_eq!(s.owed().unwrap().instance, Some(lost.clone()));
    s.instance_confirms(lost.version).unwrap();
    assert_eq!(s.owed().unwrap().instance, None);
}

fn not_admitted() -> NoPass {
    NoPass::NotAdmitted(Refusal::NotAdmitted)
}

/// A removed person is admitted by no rights: Cy's collaborator rights at
/// a clax the owner made, unshared, admit her until her removal, after
/// which neither a renewal nor a ticket does.
#[test]
fn a_removed_person_s_rights_admit_nothing_at_an_owner_made_clax() {
    let mut owners = record();
    owners.maker = None;
    owners.shares.clear();
    let s = store_with(owners);
    let pass = first_pass(&s, "ses_c", "cy", interact());
    assert_eq!(claims(&s, &pass, NOW).level, Level::Interact);
    let g = generation(&s);
    let sends = s.person_notice("cy", removed(2), &ikey()).unwrap();
    assert_eq!(sends.confirm, Some(g + 1));
    assert_eq!(refusal(s.renew(&pass, None, NOW).unwrap()), not_admitted());
    let t = ticket("ses_c", "cy", removed(2), NOW + 60);
    assert_eq!(
        refusal(s.renew(&pass, Some(&t), NOW + 60).unwrap()),
        not_admitted()
    );
    assert_eq!(
        refusal(s.pass_for_ticket(&t, NOW + 60).unwrap()),
        not_admitted()
    );
}

/// A removed person's share admits them to nothing, and stays in the
/// record: reinstated, it counts again, with no generation raised.
#[test]
fn a_removed_person_s_share_counts_again_once_reinstated() {
    let s = store();
    let pass = first_pass(&s, "ses_a", ANN, interact());
    s.person_notice(ANN, removed(2), &ikey()).unwrap();
    assert_eq!(refusal(s.renew(&pass, None, NOW).unwrap()), not_admitted());
    let replica = s.owed().unwrap().instance.unwrap();
    assert_eq!(replica.record.shares, [(ANN.into(), ShareAccess::Editor)]);

    let g = generation(&s);
    let back = s.person_notice(ANN, collaborator(3), &ikey()).unwrap();
    assert_eq!((back.app, generation(&s)), (None, g));
    let renewed = pass_of(s.renew(&pass, None, NOW).unwrap());
    assert_eq!(claims(&s, &renewed, NOW).level, Level::Interact);
}

/// While the link is on, a removed person reads as a guest does: by the
/// link alone, at `public`, until the link is off.
#[test]
fn a_removed_person_reads_by_the_link_alone() {
    let s = store();
    s.general_access(Some(LinkAccess::Commenter), false)
        .unwrap();
    let pass = first_pass(&s, "ses_a", ANN, interact());
    s.person_notice(ANN, removed(2), &ikey()).unwrap();
    let renewed = pass_of(s.renew(&pass, None, NOW).unwrap());
    assert_eq!(claims(&s, &renewed, NOW).level, Level::Public);
    let t = ticket("ses_a", ANN, removed(2), NOW + 60);
    let reproved = pass_of(s.renew(&pass, Some(&t), NOW + 60).unwrap());
    assert_eq!(claims(&s, &reproved, NOW + 60).level, Level::Public);
    s.general_access(None, false).unwrap();
    assert_eq!(refusal(s.renew(&pass, None, NOW).unwrap()), not_admitted());
}

/// The removal notice before a renewal refuses it; after one, it raises
/// the generation past the renewed pass, and the next renewal is refused;
/// taken twice, the second changes nothing.
#[test]
fn a_removal_notice_before_after_and_twice_around_a_renewal() {
    let before = store();
    let pass = first_pass(&before, "ses_a", ANN, interact());
    before.person_notice(ANN, removed(2), &ikey()).unwrap();
    assert_eq!(
        refusal(before.renew(&pass, None, NOW + 60).unwrap()),
        not_admitted()
    );

    let after = store();
    let pass = first_pass(&after, "ses_a", ANN, interact());
    let renewed = pass_of(after.renew(&pass, None, NOW + 60).unwrap());
    let g = after
        .person_notice(ANN, removed(2), &ikey())
        .unwrap()
        .confirm
        .unwrap();
    assert_eq!(
        served(&after, &renewed, g, NOW + 60),
        Err(NotServed::OldGeneration)
    );
    assert_eq!(
        refusal(after.renew(&renewed, None, NOW + 60).unwrap()),
        not_admitted()
    );

    let twice = store();
    let pass = first_pass(&twice, "ses_a", ANN, interact());
    twice.person_notice(ANN, removed(2), &ikey()).unwrap();
    let at = (generation(&twice), version(&twice));
    assert_eq!(
        refusal(twice.renew(&pass, None, NOW + 60).unwrap()),
        not_admitted()
    );
    assert_eq!(
        twice.person_notice(ANN, removed(2), &ikey()).unwrap(),
        Sends::default()
    );
    assert_eq!((generation(&twice), version(&twice)), at);
    assert_eq!(
        refusal(twice.renew(&pass, None, NOW + 60).unwrap()),
        not_admitted()
    );
}

/// A store with no revision of a person learns whether they are removed
/// from the ticket, then from the instance's rule 6 answer, whichever is
/// newer: a ticket that says removed asks nothing of the instance; an
/// answer that says removed after the ticket said not hands out no pass.
#[test]
fn whether_a_person_is_removed_comes_with_the_ticket_and_the_instance_s_answer() {
    let s = store();
    let t = ticket("ses_a", ANN, removed(2), NOW);
    assert_eq!(refusal(s.pass_for_ticket(&t, NOW).unwrap()), not_admitted());

    let s = store();
    let t = ticket("ses_a", ANN, interact(), NOW);
    let refused = first_pass_at(&s, &t, removed(2), NOW);
    assert_eq!(refusal(refused), not_admitted());

    let s = store();
    s.general_access(Some(LinkAccess::Viewer), false).unwrap();
    let t = ticket("ses_a", ANN, removed(2), NOW);
    let pass = pass_of(first_pass_at(&s, &t, removed(2), NOW));
    assert_eq!(claims(&s, &pass, NOW).level, Level::Public);
}

const OTHER_CLAX: &str = "9z8y7x6w5v4u";

/// The owner's clax, shared with no one.
fn owners() -> Record {
    Record {
        maker: None,
        shares: Vec::new(),
        ..record()
    }
}

/// Rights to read and take part at `clax` alone.
fn at_one(clax: &str) -> Option<Rights> {
    let json = serde_json::json!([
        {"type": "clax-artifacts", "actions": ["read"], "locations": [clax]},
        {"type": "clax-db", "actions": ["read", "write"], "locations": [clax], "level": "interact"},
    ]);
    Some(Rights::parse(&json).unwrap())
}

/// A person's rights are what the instance set, not a level: rights at one
/// clax admit at that clax alone among the owner's.
#[test]
fn rights_at_one_clax_admit_at_no_other() {
    let s = store_with(owners());
    let elsewhere = ticket("ses_c", "cy", person(1, at_one(OTHER_CLAX), true), NOW);
    let refused = s.pass_for_ticket(&elsewhere, NOW).unwrap();
    assert_eq!(refusal(refused), not_admitted());
    let here = first_pass(&s, "ses_d", "di", person(1, at_one(CLAX), true));
    assert_eq!(claims(&s, &here, NOW).level, Level::Interact);
}

/// Collaborator rights admit at a clax the owner made, and not at one
/// another person made that is not shared with them.
#[test]
fn collaborator_rights_admit_at_the_owner_s_claxen_and_not_at_another_person_s() {
    let s = store_with(owners());
    let pass = first_pass(&s, "ses_c", "cy", interact());
    assert_eq!(claims(&s, &pass, NOW).level, Level::Interact);

    let mias = store_with(Record {
        shares: Vec::new(),
        ..record()
    });
    let t = ticket("ses_c", "cy", interact(), NOW);
    assert_eq!(
        refusal(mias.pass_for_ticket(&t, NOW).unwrap()),
        not_admitted()
    );
}

/// Rule 8 with rights: narrowing them raises the generation, and the
/// narrower rights decide; widening them again raises none.
#[test]
fn narrower_rights_raise_the_generation() {
    let s = store_with(owners());
    let pass = first_pass(&s, "ses_c", "cy", interact());
    let g = generation(&s);
    let narrowed = s
        .person_notice("cy", person(2, at_one(OTHER_CLAX), true), &ikey())
        .unwrap();
    assert_eq!(narrowed.confirm, Some(g + 1));
    assert_eq!(refusal(s.renew(&pass, None, NOW).unwrap()), not_admitted());
    let widened = s.person_notice("cy", collaborator(3), &ikey()).unwrap();
    assert_eq!((widened.app, generation(&s)), (None, g + 1));
    let renewed = pass_of(s.renew(&pass, None, NOW).unwrap());
    assert_eq!(claims(&s, &renewed, NOW).level, Level::Interact);
}

/// Each kind of caller is issued the level its browser holds at the site
/// today (`clax_http::db_caller::site_caller_at`, which this crate cannot
/// call): the owner `admin` within the owner's reach on a hosted instance
/// and everywhere on a local daemon, else `interact` with a display name
/// and `view` without; a person `interact` with a display name and `view`
/// without; a link holder and a removed person (a guest) `public`.
#[test]
fn each_caller_is_issued_the_level_its_browser_holds_today() {
    let owner = |named| person(1, preset(PRESET_FULL), named);
    let level = |s: &ShellAccess, session: &str, who: &str, r: PersonRights| {
        claims(s, &first_pass(s, session, who, r), NOW).level
    };

    let s = store_with(owners());
    assert_eq!(level(&s, "ses_o", OWNER, owner(false)), Level::Admin);

    let mut shared = record();
    shared.shares.push((OWNER.into(), ShareAccess::Viewer));
    shared.link = Some(LinkAccess::Commenter);
    let s = store_with(shared.clone());
    assert_eq!(level(&s, "ses_o1", OWNER, owner(true)), Level::Interact);
    let s = store_with(shared.clone());
    assert_eq!(level(&s, "ses_o2", OWNER, owner(false)), Level::View);
    assert_eq!(level(&s, "ses_a", ANN, collaborator(1)), Level::Interact);
    assert_eq!(level(&s, "ses_b", BO, unnamed(1)), Level::View);
    assert_eq!(level(&s, "ses_c", "cy", removed(1)), Level::Public);
    let link = pass_of(s.link_pass(NOW).unwrap());
    assert_eq!(claims(&s, &link, NOW).level, Level::Public);

    let local = ShellAccess::open_on(Connection::open_in_memory().unwrap()).unwrap();
    let import = Import {
        hosted: false,
        ..import(record())
    };
    local.import(&import, [7; 32]).unwrap();
    assert_eq!(level(&local, "ses_o", OWNER, owner(false)), Level::Admin);
}

/// Delivers `to_shell` to `s` and what it answers to `app`, both ways, at
/// `now`, until neither owes the other anything: the renewal answered on
/// the way, if any.
fn talk(
    s: &ShellAccess,
    app: &mut clax_core::access::app::AppObject,
    mut to_shell: Vec<clax_core::access::messages::ToShell>,
    now: i64,
) -> Option<clax_core::access::messages::Renewed> {
    let mut renewed = None;
    while !to_shell.is_empty() {
        let mut to_app = Vec::new();
        for m in to_shell.drain(..) {
            to_app.extend(s.app_message(&m, now).unwrap());
        }
        for m in to_app {
            let step = app.take::<()>(m, &[], now);
            to_shell.extend(step.send);
            renewed = step.renewed.or(renewed);
        }
    }
    renewed
}

/// The app object (`clax_core::access::app`) and the store, talking in
/// `clax_core::access::messages`: a fresh app object asks for and keeps
/// the generation, a change that takes access away and a session's end
/// reach it and are confirmed, and a pass of an older generation is
/// renewed through the store.
#[test]
fn the_app_object_and_the_store_talk_in_its_messages() {
    use clax_core::access::app::{AppObject, Authority, Decision, Refusal, Request, StoredFacts};
    let s = store();
    let mia = first_pass(&s, "s-mia", MIA, interact());
    let mut app = AppObject::wake(CLAX, StoredFacts::default(), 42);
    fn req(pass: &str) -> Request<'_> {
        Request {
            pass: Some(pass),
            needs: Level::View,
            page_load: false,
        }
    }

    // No generation yet: it asks, and keeps the answer.
    let (d, ask) = app.decide(&req(&mia), NOW);
    assert!(matches!(d, Decision::Refuse(_)), "{d:?}");
    assert_eq!(talk(&s, &mut app, ask, NOW), None);
    let held = app.facts().current.clone().unwrap();
    assert_eq!(held.generation, generation(&s));
    assert_eq!(
        held.shell_key.verifying_key(),
        s.app_asks(NOW).unwrap().app.key
    );
    assert!(matches!(
        app.decide(&req(&mia), NOW).0,
        Decision::Serve(Authority::Pass(_))
    ));
    assert_eq!(s.owed().unwrap().app, None, "the app object confirmed it");

    // A change that takes access away reaches it and is confirmed.
    let away = s.unshare(ANN).unwrap();
    let mut step = Vec::new();
    for m in away.to_app() {
        step.extend(app.take::<()>(m, &[], NOW).send);
    }
    talk(&s, &mut app, step, NOW);
    assert_eq!(
        app.facts().current.as_ref().map(|g| g.generation),
        Some(generation(&s))
    );
    assert_eq!(s.owed().unwrap().app, None);

    // Mia's pass is of the older generation: renewed through the store.
    let (d, ask) = app.decide(&req(&mia), NOW + 1);
    assert!(matches!(d, Decision::Wait(_)), "{d:?}");
    let r = talk(&s, &mut app, ask, NOW + 1).unwrap();
    assert_eq!(r.pass, mia);
    let renewed = r.renewed.clone().unwrap();
    let (d, _) = app.decide_renewed(&r, &req(&mia), NOW + 1);
    assert!(
        matches!(&d, Decision::ServeRenewed { pass, .. } if *pass == renewed),
        "{d:?}"
    );

    // Her session's end reaches it, is kept and confirmed.
    let ended = s.session_ended("s-mia", NOW + 2, &ikey()).unwrap();
    let mut send = Vec::new();
    for m in ended.to_app() {
        send.extend(app.take::<()>(m, &[], NOW + 2).send);
    }
    talk(&s, &mut app, send, NOW + 2);
    assert_eq!(app.facts().ended.get("s-mia"), Some(&(NOW + 2)));
    assert_eq!(s.owed().unwrap().app_ended, vec![]);
    assert_eq!(
        app.decide(&req(&renewed), NOW + 2).0,
        Decision::Refuse(Refusal::NotServed(NotServed::SessionEnded))
    );
}

/// A pass held for a code is fetched once, only beside its state and
/// before it expires; expired codes are deleted by the next write.
#[test]
fn a_held_pass_is_fetched_once_beside_its_state_before_it_expires() {
    let s = store();
    let now = 1_800_000_000;
    s.hold_pass("h1", "the-pass", "s1", now).unwrap();
    assert_eq!(
        s.redeem_code("h1", "s1", now).unwrap().as_deref(),
        Some("the-pass")
    );
    assert_eq!(s.redeem_code("h1", "s1", now).unwrap(), None, "spent");
    s.hold_pass("h2", "the-pass", "s1", now).unwrap();
    assert_eq!(
        s.redeem_code("h2", "s2", now).unwrap(),
        None,
        "another state"
    );
    assert_eq!(
        s.redeem_code("h2", "s1", now).unwrap(),
        None,
        "spent by the wrong state"
    );
    s.hold_pass("h3", "the-pass", "s1", now).unwrap();
    assert_eq!(
        s.redeem_code("h3", "s1", now + CODE_LIFE_S).unwrap(),
        None,
        "expired"
    );
    s.hold_pass("h4", "the-pass", "s1", now).unwrap();
    s.hold_pass("h5", "the-pass", "s1", now + CODE_LIFE_S)
        .unwrap();
    let left: i64 = s
        .conn
        .query_row("SELECT COUNT(*) FROM pass_codes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 1, "the expired code went with the next write");
}

#[test]
fn pass_claims_reads_a_pass_of_this_clax_alone() {
    let s = store();
    let pass = first_pass(&s, "browser-ann", ANN, interact());
    let c = s.pass_claims(&pass, NOW).unwrap().unwrap();
    assert_eq!(c, claims(&s, &pass, NOW));
    let Holder::Session(h) = &c.holder else {
        panic!("a session's pass: {c:?}");
    };
    assert_eq!(
        (h.session.as_str(), h.person.as_str()),
        ("browser-ann", ANN)
    );
    let other = store_with(record());
    other
        .conn
        .execute("UPDATE record SET seed = ?1", [vec![9u8; 32]])
        .unwrap();
    assert_eq!(other.pass_claims(&pass, NOW).unwrap(), None, "another key");
    assert_eq!(s.pass_claims("not a pass", NOW).unwrap(), None);
    let empty = ShellAccess::open_on(Connection::open_in_memory().unwrap()).unwrap();
    assert!(matches!(
        empty.pass_claims(&pass, NOW),
        Err(CoreError::NotFound)
    ));
}
