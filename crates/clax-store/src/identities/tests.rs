//! The identity store's tests: [`decide`]'s table, then
//! [`Store::sign_in_identity`] and what it applies, then members' caps.

use super::*;
use crate::test_util::{DAEMON, artifact, store, store_with_clock};
use clax_core::attribution::Attribution;
use clax_core::publish::{PublishRequest, ValidatedPublish, validate};
use clax_core::working::ManualClock;
use serde_json::Value;
use std::sync::Arc;

fn gh(id: i64, login: &str) -> GitHubUser {
    GitHubUser {
        id,
        login: login.into(),
        name: None,
        avatar_url: None,
    }
}

/// An identity of a second connection, `bsky`, by DID.
fn bsky(did: &str, handle: &str) -> VerifiedIdentity {
    VerifiedIdentity::from_provider_verification("bsky", Protocol::Atproto, did).with_handle(handle)
}

fn code_of<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(CoreError::Invalid { code, .. }) => code.to_string(),
        other => format!("{other:?}"),
    }
}

fn count(st: &Store, sql: &str, arg: &str) -> i64 {
    st.with_read(|c| Ok(c.query_row(sql, params![arg], |r| r.get(0))?))
        .unwrap()
}

/// The body of the newest `session.start` record.
fn last_start(st: &Store) -> Value {
    st.with_read(|c| {
        let body: String = c.query_row(
            "SELECT body FROM audit_events WHERE kind = 'session.start' ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&body).unwrap())
    })
    .unwrap()
}

/// Account `account`'s identities as `(connection, subject, handle)`,
/// oldest first.
fn identities_of(st: &Store, account: &str) -> Vec<(String, String, Option<String>)> {
    st.with_read(|c| {
        let mut stmt = c.prepare(
            "SELECT connection, subject, handle FROM identities WHERE account_id = ?1
              ORDER BY created_at, id",
        )?;
        Ok(stmt
            .query_map(params![account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    })
    .unwrap()
}

/// Every row of the spec's `decide` table, one case each.
#[test]
fn decide_follows_the_table() {
    let id = bsky("did:plc:new", "New.Bsky.Social");
    let known = |account: &str, blocked: bool| IdentityRow {
        id: "i1".into(),
        account: account.into(),
        blocked,
    };
    let designated = OwnerDesignation {
        connection: "bsky".into(),
        handle: "new.bsky.social".into(),
    };
    let someone_else = OwnerDesignation {
        connection: "bsky".into(),
        handle: "ada.bsky.social".into(),
    };
    let unbound = OwnerState {
        account: "owner".into(),
        subject: None,
    };
    let bound_here = OwnerState {
        account: "owner".into(),
        subject: Some("did:plc:new".into()),
    };
    let bound_other = OwnerState {
        account: "owner".into(),
        subject: Some("did:plc:ada".into()),
    };
    use Decision::*;
    type Case<'a> = (
        &'a str,
        Option<IdentityRow>,
        Option<(&'a OwnerDesignation, &'a OwnerState)>,
        Decision,
    );
    let cases: Vec<Case<'_>> = vec![
        (
            "known, signs in",
            Some(known("a", false)),
            None,
            SignIn("a".into()),
        ),
        (
            "known, designated the owner's, owner unbound: moves to the owner",
            Some(known("a", false)),
            Some((&designated, &unbound)),
            Attach("owner".into()),
        ),
        (
            "known, on the owner's row, signs in as the owner",
            Some(known("owner", false)),
            Some((&designated, &bound_here)),
            SignIn("owner".into()),
        ),
        (
            "known, designated the owner's, owner bound to another subject",
            Some(known("a", false)),
            Some((&designated, &bound_other)),
            Refuse(Reason::NotOwner),
        ),
        (
            "known, blocked",
            Some(known("a", true)),
            None,
            Refuse(Reason::Blocked),
        ),
        (
            "known, blocked, designated the owner's: the designation wins",
            Some(known("a", true)),
            Some((&designated, &unbound)),
            Attach("owner".into()),
        ),
        (
            "new, designated the owner's, owner unbound",
            None,
            Some((&designated, &unbound)),
            Attach("owner".into()),
        ),
        (
            "new, designated the owner's, owner bound to it",
            None,
            Some((&designated, &bound_here)),
            SignIn("owner".into()),
        ),
        (
            "new, designated the owner's, owner bound to another subject",
            None,
            Some((&designated, &bound_other)),
            Refuse(Reason::NotOwner),
        ),
        (
            "new, designation of someone else",
            None,
            Some((&someone_else, &unbound)),
            Create,
        ),
        ("new, no designation", None, None, Create),
    ];
    for (name, found, owner, want) in cases {
        assert_eq!(decide(&id, found.as_ref(), owner), want, "{name}");
    }
}

/// GitHub's refusals keep their codes; another connection's are
/// connection-neutral.
#[test]
fn refusals_carry_githubs_codes_on_github() {
    let codes = |connection: &str| -> Vec<&str> {
        [Reason::Blocked, Reason::NotOwner]
            .iter()
            .map(|r| r.code(connection))
            .collect()
    };
    assert_eq!(codes(GITHUB), ["github_blocked", "github_not_owner"]);
    assert_eq!(codes("bluesky"), ["identity_blocked", "identity_not_owner"]);
}

/// The first owner sign-in on a fresh instance sets it up, names the owner
/// and attaches the identity; a failure late in that sign-in leaves the
/// instance as it was: still open for setup, the owner unnamed, no
/// identity.
#[test]
fn the_first_owner_sign_in_sets_up_and_attaches_in_one_transaction() {
    let (_d, st) = store();
    assert!(st.hosted_needs_setup().unwrap());
    // Every new session fails: the sign-in's last write.
    st.with_write(|c| {
        c.execute_batch(
            "CREATE TRIGGER no_sessions BEFORE INSERT ON browser_sessions
             BEGIN SELECT RAISE(ABORT, 'no session'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let ada = GitHubUser {
        name: Some("Ada L".into()),
        ..gh(1, "Ada-GH")
    };
    assert!(crate::test_util::github_sign_in(&st, DAEMON, &ada, true).is_err());
    assert!(st.hosted_needs_setup().unwrap(), "setup is still open");
    assert_eq!(
        count(&st, "SELECT COUNT(*) FROM identities WHERE ?1 = ?1", ""),
        0
    );
    assert_eq!(
        count(
            &st,
            "SELECT COUNT(*) FROM viewers WHERE owner = 1 AND display_name IS NOT NULL AND ?1 = ?1",
            ""
        ),
        0,
        "the owner is unnamed"
    );

    st.with_write(|c| {
        c.execute_batch("DROP TRIGGER no_sessions;")?;
        Ok(())
    })
    .unwrap();
    let (signed, outcome) = crate::test_util::github_sign_in(&st, DAEMON, &ada, true).unwrap();
    assert!(matches!(outcome, Decision::Attach(_)), "{outcome:?}");
    assert!(signed.who.owner);
    assert_eq!(signed.who.viewer.display_name.as_deref(), Some("Ada L"));
    assert!(!st.hosted_needs_setup().unwrap());
    assert_eq!(
        identities_of(&st, &signed.who.viewer.id),
        [("github".into(), "1".into(), Some("Ada-GH".into()))]
    );
    // Another account with the owner's login (given up and taken) does
    // not become the owner, nor does it sign up.
    assert_eq!(
        code_of(crate::test_util::github_sign_in(
            &st,
            DAEMON,
            &gh(2, "ada-gh"),
            true
        )),
        "github_not_owner"
    );
}

#[test]
fn every_sign_in_refreshes_the_identity_and_records_its_session() {
    let clock = Arc::new(ManualClock::at("2026-12-10T10:00:00Z"));
    let (_d, st) = store_with_clock(clock.clone());
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let (first, outcome) =
        crate::test_util::github_sign_in(&st, DAEMON, &gh(7, "sam-lee"), false).unwrap();
    assert_eq!(outcome, Decision::Create);
    clock.advance(60);
    let renamed = GitHubUser {
        name: Some("Sam Lee".into()),
        avatar_url: Some("https://avatars.example/7".into()),
        ..gh(7, "Sam-Renamed")
    };
    let (again, outcome) = crate::test_util::github_sign_in(&st, DAEMON, &renamed, false).unwrap();
    assert!(matches!(outcome, Decision::SignIn(_)), "{outcome:?}");
    assert_eq!(again.who.viewer.id, first.who.viewer.id);
    let row: (String, String, String, String, String, String) = st
        .with_read(|c| {
            Ok(c.query_row(
                "SELECT subject, handle, display_name, avatar_url, last_used_at, created_at
                   FROM identities WHERE account_id = ?1",
                params![first.who.viewer.id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?)
        })
        .unwrap();
    assert_eq!(
        row,
        (
            "7".into(),
            "Sam-Renamed".into(),
            "Sam Lee".into(),
            "https://avatars.example/7".into(),
            "2026-12-10T10:01:00.000Z".into(),
            "2026-12-10T10:00:00.000Z".into()
        ),
        "the subject never changes; the rest is as the last sign-in left it"
    );
    let link = &st.github_links().unwrap()[&first.who.viewer.public_id];
    assert_eq!(link.login, "Sam-Renamed", "the login as GitHub cases it");
    let start = last_start(&st);
    let fields = start.get("fields").unwrap_or(&start);
    assert_eq!(fields["how"], "github", "{start}");
    assert_eq!(fields["connection"], "github", "{start}");
    assert_eq!(fields["github_login"], "Sam-Renamed", "{start}");
    // Another connection's sign-in records its handle.
    crate::test_util::sign_in_identity(&st, &bsky("did:plc:mia", "mia.test")).unwrap();
    let start = last_start(&st);
    let fields = start.get("fields").unwrap_or(&start);
    assert_eq!(fields["how"], "bsky", "{start}");
    assert_eq!(fields["handle"], "mia.test", "{start}");
}

/// A new identity of any connection makes a member's account, named
/// after it, with the member's rights.
#[test]
fn a_new_identity_of_any_connection_makes_a_member() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let (mia, outcome) = crate::test_util::sign_in_identity(
        &st,
        &bsky("did:plc:mia", "mia.test").with_display_name("Mia"),
    )
    .unwrap();
    assert_eq!(outcome, Decision::Create);
    assert!(!mia.who.owner);
    assert_eq!(mia.who.viewer.display_name.as_deref(), Some("Mia"));
    assert_eq!(
        st.person_rights(&mia.who.viewer.public_id).unwrap(),
        member_rights()
    );
}

/// A handle longer than a display name may be still makes an account: its
/// name is the handle cut to fit, then numbered within the limit.
#[test]
fn a_handle_longer_than_a_name_makes_an_account_named_by_its_start() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let handle = format!("{}.bsky.social", "m".repeat(49));
    assert_eq!(handle.len(), crate::viewers::MAX_NAME_CHARS + 1);
    let name_of = |did: &str| {
        let (signed, outcome) =
            crate::test_util::sign_in_identity(&st, &bsky(did, &handle)).unwrap();
        assert_eq!(outcome, Decision::Create);
        signed.who.viewer.display_name.unwrap()
    };
    assert_eq!(name_of("did:plc:1"), handle[..60]);
    assert_eq!(name_of("did:plc:2"), format!("{} 2", &handle[..58]));
}

/// Any number of identities that share a name, or have none, or one no
/// display name may be, each make an account with a name of its own.
#[test]
fn identities_without_a_handle_never_run_out_of_names() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let long = "Mia ".repeat(20);
    for (kind, display, base) in [
        ("none", "", "Member"),
        ("shared", "Sam", "Sam"),
        ("long", long.as_str(), "Mia Mia"),
        ("bidi", "\u{202E}aiM", "Member"),
    ] {
        let mut names = std::collections::HashSet::new();
        for n in 0..12 {
            let id = VerifiedIdentity::from_provider_verification(
                "bsky",
                Protocol::Atproto,
                &format!("did:plc:{kind}{n}"),
            )
            .with_display_name(display);
            let (signed, outcome) = crate::test_util::sign_in_identity(&st, &id).unwrap();
            assert_eq!(outcome, Decision::Create, "{kind} {n}");
            let name = signed.who.viewer.display_name.unwrap();
            assert!(name.starts_with(base), "{kind} {n}: {name}");
            assert!(name.chars().count() <= crate::viewers::MAX_NAME_CHARS);
            assert!(names.insert(name), "{kind} {n}");
        }
    }
}

/// A sign-in whose handle or profile could not be checked keeps what the
/// last sign-in left; one that was checked and has none clears it.
#[test]
fn what_a_sign_in_could_not_check_keeps_what_the_last_one_left() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let did = "did:plc:mia";
    let stored = |st: &Store| -> (Option<String>, Option<String>, Option<String>) {
        st.with_read(|c| {
            Ok(c.query_row(
                "SELECT handle, display_name, avatar_url FROM identities WHERE subject = ?1",
                params![did],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?)
        })
        .unwrap()
    };
    let some = |s: &str| Some(s.to_string());
    let full = bsky(did, "mia.example")
        .with_display_name("Mia")
        .with_avatar_url("https://cdn.example/mia");
    crate::test_util::sign_in_identity(&st, &full).unwrap();
    let bare = || VerifiedIdentity::from_provider_verification("bsky", Protocol::Atproto, did);

    // Neither could be checked: all three stay.
    let outage = bare().with_handle_unchecked().with_profile_unchecked();
    crate::test_util::sign_in_identity(&st, &outage).unwrap();
    assert_eq!(
        stored(&st),
        (
            some("mia.example"),
            some("Mia"),
            some("https://cdn.example/mia")
        )
    );

    // The handle was checked and does not hold; the profile was not read.
    crate::test_util::sign_in_identity(&st, &bare().with_profile_unchecked()).unwrap();
    assert_eq!(
        stored(&st),
        (None, some("Mia"), some("https://cdn.example/mia"))
    );

    // The profile was read and has neither; the handle was not checked.
    crate::test_util::sign_in_identity(&st, &full).unwrap();
    crate::test_util::sign_in_identity(&st, &bare().with_handle_unchecked()).unwrap();
    assert_eq!(stored(&st), (some("mia.example"), None, None));
}

/// The owner is named after their identity at each sign-in, when the name
/// is free.
#[test]
fn the_owner_is_named_after_their_identity_at_each_sign_in() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Placeholder").unwrap();
    let ada = GitHubUser {
        name: Some("Ada L".into()),
        ..gh(1, "ada")
    };
    let (owner, outcome) = crate::test_util::github_sign_in(&st, DAEMON, &ada, true).unwrap();
    assert!(matches!(outcome, Decision::Attach(_)), "{outcome:?}");
    assert_eq!(owner.who.viewer.display_name.as_deref(), Some("Ada L"));
    let renamed = GitHubUser {
        name: Some("Ada Lovelace".into()),
        ..gh(1, "ada")
    };
    crate::test_util::github_sign_in(&st, DAEMON, &renamed, true).unwrap();
    assert_eq!(
        st.owner().unwrap().unwrap().display_name.as_deref(),
        Some("Ada Lovelace")
    );
    // A name a member holds is not taken: the owner's stays.
    let (sam, _) = crate::test_util::github_sign_in(
        &st,
        DAEMON,
        &GitHubUser {
            name: Some("Sam".into()),
            ..gh(7, "sam")
        },
        false,
    )
    .unwrap();
    assert_eq!(sam.who.viewer.display_name.as_deref(), Some("Sam"));
    let as_sam = GitHubUser {
        name: Some("Sam".into()),
        ..gh(1, "ada")
    };
    crate::test_util::github_sign_in(&st, DAEMON, &as_sam, true).unwrap();
    assert_eq!(
        st.owner().unwrap().unwrap().display_name.as_deref(),
        Some("Ada Lovelace")
    );
}

/// An owner designation that names an identity a member's account holds
/// moves it to the owner's row, blocked or not, and signs in as the owner
/// from then on, designated or not; while the owner holds another
/// identity on the connection, the designated one is refused.
#[test]
fn a_designated_identity_another_account_holds_moves_to_the_owner() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let (member, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), false).unwrap();
    st.revoke_person(DAEMON, &member.who.viewer.public_id)
        .unwrap();
    let (again, outcome) =
        crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), true).unwrap();
    assert!(matches!(outcome, Decision::Attach(_)), "{outcome:?}");
    assert!(again.who.owner);
    let owner = st.owner().unwrap().unwrap();
    assert_eq!(again.who.viewer.id, owner.id);
    assert_eq!(identities_of(&st, &owner.id).len(), 1);
    assert!(identities_of(&st, &member.who.viewer.id).is_empty());
    // The former account's block does not follow it.
    assert_eq!(
        st.github_links().unwrap()[&owner.public_id].blocked_at,
        None
    );
    assert_eq!(
        st.identity_links().unwrap()[&owner.public_id][0].blocked_at,
        None
    );
    // On the owner's row, it signs in as the owner without the designation.
    let (later, outcome) =
        crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), false).unwrap();
    assert!(matches!(outcome, Decision::SignIn(_)), "{outcome:?}");
    assert_eq!(later.who.viewer.id, owner.id);

    // Another member whose login the designation names while the owner
    // holds GitHub account 9 is refused, and stays where it was.
    let (sam, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(7, "sam"), false).unwrap();
    assert_eq!(
        code_of(crate::test_util::github_sign_in(
            &st,
            DAEMON,
            &gh(7, "sam"),
            true
        )),
        "github_not_owner"
    );
    assert_eq!(identities_of(&st, &sam.who.viewer.id).len(), 1);
}

/// Moving a member's identity to the owner folds the member's account into
/// the owner's: what they made and held is the owner's, their browser
/// sessions, sign-in links and agents' grants end, their live ClaxBot run
/// is asked to stop, and the account is gone.
#[test]
fn a_members_account_folds_into_the_owners_when_its_identity_moves() {
    use crate::bot_runs::RunStatus;
    use crate::queues::{NewQueue, OWNER_MEMBER};
    use crate::shares::{ShareAccess, ShareTo};
    use clax_core::queue::{ReportersSee, Role};
    use clax_core::visibility::OWNER;
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let (member, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), false).unwrap();
    assert!(member.folded.is_none());
    let was = member.who.viewer.clone();
    let (sam, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(7, "sam"), false).unwrap();
    let sam = sam.who.viewer.public_id;
    st.create_artifact(DAEMON, by(&was.public_id), None)
        .unwrap();
    // Sam's artifact is shared with the member.
    st.create_artifact(DAEMON, by(&sam), None).unwrap();
    let id_made_by = |person: &str| -> String {
        st.with_read(|c| {
            Ok(c.query_row(
                "SELECT id FROM artifacts WHERE person = ?1",
                params![person],
                |r| r.get(0),
            )?)
        })
        .unwrap()
    };
    let (mine, sams) = (id_made_by(&was.public_id), id_made_by(&sam));
    st.share_artifact(
        DAEMON,
        &sams,
        &ShareTo::Person(was.public_id.clone()),
        ShareAccess::Editor,
        None,
    )
    .unwrap();
    // A queue the member made, and one of Sam's they administer, where the
    // owner is a member with less.
    let queue = |person: &str| {
        st.create_queue(
            DAEMON,
            Some(person),
            NewQueue {
                name: "Reports".into(),
                origins: vec!["https://app.example".into()],
                reporters_see: ReportersSee::Own,
            },
        )
        .unwrap()
        .id
    };
    let (made, joined) = (queue(&was.public_id), queue(&sam));
    st.set_member(DAEMON, &joined, OWNER_MEMBER, Some(Role::Triage))
        .unwrap();
    st.set_member(DAEMON, &joined, &was.public_id, Some(Role::Admin))
        .unwrap();
    // An agent's token, a sign-in link, an inbox the owner has one item of
    // already, and a run of ClaxBot's.
    let (token, secret) = st
        .mint_agent_token(DAEMON, &was.id, "laptop", "127.0.0.1")
        .unwrap();
    let (link, _) = st.create_signin_link(&was.id).unwrap();
    st.with_write(|c| {
        c.execute_batch(&format!(
            "INSERT INTO inbox_items (id, kind, key, recipient, created_at) VALUES
                 ('i1', 'finished', 'finished:a', NULL, 'x'),
                 ('i2', 'finished', 'finished:a@{p}', '{p}', 'x'),
                 ('i3', 'finished', 'finished:b@{p}', '{p}', 'x');
             INSERT INTO bot_runs (id, artifact_id, person, request, thread_ids_json, status,
                     model, key_source, base_version, created_at, updated_at)
                 VALUES ('01JC0000000000000000000001', '{mine}', '{p}', 'thread', '[]', 'queued',
                     'm', 'instance', 1, 'x', 'x');",
            p = was.public_id
        ))?;
        Ok(())
    })
    .unwrap();

    let generation = st.visibility_generation();
    let (moved, outcome) =
        crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), true).unwrap();
    assert!(matches!(outcome, Decision::Attach(_)), "{outcome:?}");
    assert!(moved.who.owner);
    assert!(st.visibility_generation() > generation);
    let owner = st.owner().unwrap().unwrap();
    assert_eq!(moved.who.viewer.id, owner.id);
    let folded = moved.folded.expect("the account folded");
    assert_eq!(folded.public_id, was.public_id);
    assert_eq!(folded.artifacts, std::slice::from_ref(&mine));
    assert_eq!(folded.runs, ["01JC0000000000000000000001"]);
    assert!(folded.unlinked.is_empty());
    assert_eq!(folded.ended.grants.len(), 1);
    assert_eq!(folded.ended.grants[0].grant_id, token.id);
    assert!(folded.ended.grants[0].ended);

    // The account is gone, and its name with it: the owner takes it.
    assert_eq!(st.viewer_by_public_id(&was.public_id).unwrap(), None);
    assert!(
        !st.people()
            .unwrap()
            .iter()
            .any(|p| p.viewer.public_id == was.public_id)
    );
    assert_eq!(owner.display_name.as_deref(), Some("octo"));
    assert_eq!(identities_of(&st, &owner.id).len(), 1);
    assert_eq!(
        count(
            &st,
            "SELECT COUNT(*) FROM identities WHERE account_id = ?1",
            &was.id
        ),
        0
    );
    // What it made and held is the owner's.
    assert_eq!(live_made_by(&st, &was.public_id), 0);
    assert_eq!(live_made_by(&st, OWNER), 1);
    assert_eq!(
        st.artifact_shares(&sams).unwrap()[0].person.as_deref(),
        Some(owner.public_id.as_str())
    );
    assert_eq!(st.queue_role(&made, None).unwrap(), Some(Role::Admin));
    assert_eq!(
        st.queue_members(&made).unwrap(),
        [(OWNER_MEMBER.to_string(), Role::Admin)]
    );
    assert_eq!(
        st.queue_members(&joined).unwrap(),
        [
            (sam.clone(), Role::Admin),
            (OWNER_MEMBER.to_string(), Role::Admin)
        ],
        "the higher of the two roles"
    );
    let inbox: Vec<(String, String, Option<String>)> = st
        .with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT id, key, recipient FROM inbox_items WHERE id IN ('i1', 'i2', 'i3')
                  ORDER BY id",
            )?;
            Ok(stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .unwrap();
    assert_eq!(
        inbox,
        [
            ("i1".to_string(), "finished:a".to_string(), None),
            ("i3".to_string(), "finished:b".to_string(), None)
        ]
    );
    let run = st.run("01JC0000000000000000000001").unwrap().unwrap();
    assert_eq!(
        (run.person.as_str(), run.status),
        (OWNER, RunStatus::Stopping)
    );
    // Its credentials act as no one.
    assert!(
        st.browser_session(member.session.expose())
            .unwrap()
            .is_none()
    );
    assert_eq!(st.bearer_grant(secret.expose()).unwrap(), None);
    assert!(st.peek_signin_link(link.expose()).unwrap().is_none());

    // The sign-in and the fold are on record, as the owner's.
    let start = last_start(&st);
    let fields = start.get("fields").unwrap_or(&start);
    assert_eq!(fields["folded_account"], was.public_id.as_str(), "{start}");
    assert!(fields.get("unlinked_connections").is_none(), "{start}");
    let claims: Vec<(Value, Value)> = st
        .events_after(0, 1000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "viewer.claim")
        .map(|e| {
            (
                serde_json::from_str(&e.actor).unwrap(),
                serde_json::from_str(&e.body).unwrap(),
            )
        })
        .collect();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].0["type"], "owner");
    assert_eq!(claims[0].1["from_public_id"], was.public_id.as_str());
    assert_eq!(claims[0].1["to_public_id"], owner.public_id.as_str());

    // The next sign-ins find nothing left to fold, designated or not.
    for designated in [true, false] {
        let (later, outcome) =
            crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), designated).unwrap();
        assert!(matches!(outcome, Decision::SignIn(_)), "{outcome:?}");
        assert_eq!(later.who.viewer.id, owner.id);
        assert!(later.folded.is_none());
        let start = last_start(&st);
        let fields = start.get("fields").unwrap_or(&start);
        assert!(fields.get("folded_account").is_none(), "{start}");
    }
    assert!(st.expire_grants_releasing().unwrap().1.is_empty());
}

/// Links identity `subject` of connection `connection` to account
/// `account`, blocked or not, as if it had signed in with it.
fn link(st: &Store, account: &str, connection: &str, subject: &str, blocked: bool) {
    st.with_write(|c| {
        c.execute(
            "INSERT INTO identities (id, account_id, connection, protocol, subject, created_at,
                 blocked_at)
             VALUES (?1, ?2, ?3, 'atproto', ?4, 'x', CASE WHEN ?5 THEN 'x' END)",
            params![new_ulid(), account, connection, subject, blocked],
        )?;
        Ok(())
    })
    .unwrap();
}

/// A folded account's other identities move with it, unblocked; one of a
/// connection the owner has an identity on is unlinked, the owner's kept,
/// and the sign-in says so. A revoked member's account folds as any does.
#[test]
fn a_folded_accounts_other_identities_follow_unless_the_owner_has_one_there() {
    let (_d, st) = store();
    let owner = st.hosted_setup(DAEMON, "Ada").unwrap().who.viewer;
    let (member, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), false).unwrap();
    let was = member.who.viewer;
    st.create_artifact(DAEMON, by(&was.public_id), None)
        .unwrap();
    st.revoke_person(DAEMON, &was.public_id).unwrap();
    link(&st, &owner.id, "bsky", "did:plc:ada", false);
    link(&st, &was.id, "bsky", "did:plc:octo", true);
    link(&st, &was.id, "other", "octo-1", true);

    let (moved, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), true).unwrap();
    let folded = moved.folded.expect("a revoked account folds too");
    assert_eq!(folded.unlinked, ["bsky"]);
    assert!(folded.ended.grants.is_empty() && folded.ended.invites.is_empty());
    let mut held: Vec<(String, String)> = identities_of(&st, &owner.id)
        .into_iter()
        .map(|(connection, subject, _)| (connection, subject))
        .collect();
    held.sort();
    let pair = |c: &str, s: &str| (c.to_string(), s.to_string());
    assert_eq!(
        held,
        [
            pair("bsky", "did:plc:ada"),
            pair("github", "9"),
            pair("other", "octo-1")
        ]
    );
    assert_eq!(
        count(
            &st,
            "SELECT COUNT(*) FROM identities WHERE account_id = ?1 AND blocked_at IS NOT NULL",
            &owner.id
        ),
        0
    );
    assert!(!st.identity_known("bsky", "did:plc:octo").unwrap());
    assert_eq!(live_made_by(&st, clax_core::visibility::OWNER), 1);
    let start = last_start(&st);
    let fields = start.get("fields").unwrap_or(&start);
    assert_eq!(fields["unlinked_connections"], serde_json::json!(["bsky"]));
}

/// A sign-in that fails after the fold leaves both accounts as they were.
#[test]
fn a_fold_whose_sign_in_fails_changes_nothing() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let (member, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), false).unwrap();
    let was = &member.who.viewer;
    st.with_write(|c| {
        c.execute_batch(
            "CREATE TRIGGER no_sessions BEFORE INSERT ON browser_sessions
             BEGIN SELECT RAISE(ABORT, 'no session'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(crate::test_util::github_sign_in(&st, DAEMON, &gh(9, "octo"), true).is_err());
    assert_eq!(identities_of(&st, &was.id).len(), 1);
    let open = st.browser_session(member.session.expose()).unwrap();
    assert_eq!(open.unwrap().viewer.id, was.id);
}

/// Revoking a person blocks their identities, of every connection: none
/// signs in, nor signs up again, until the person is reinstated.
#[test]
fn a_revoked_persons_identities_are_refused_until_reinstated() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let (sam, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(7, "sam-lee"), false).unwrap();
    let (mia, _) =
        crate::test_util::sign_in_identity(&st, &bsky("did:plc:mia", "mia.test")).unwrap();
    st.revoke_person(DAEMON, &sam.who.viewer.public_id).unwrap();
    st.revoke_person(DAEMON, &mia.who.viewer.public_id).unwrap();
    assert_eq!(
        code_of(crate::test_util::github_sign_in(
            &st,
            DAEMON,
            &gh(7, "sam-lee"),
            false
        )),
        "github_blocked"
    );
    assert_eq!(
        code_of(crate::test_util::sign_in_identity(
            &st,
            &bsky("did:plc:mia", "mia.test")
        )),
        "identity_blocked"
    );
    st.reinstate_person(DAEMON, &sam.who.viewer.public_id)
        .unwrap();
    let (again, _) =
        crate::test_util::github_sign_in(&st, DAEMON, &gh(7, "sam-lee"), false).unwrap();
    assert_eq!(again.who.viewer.id, sam.who.viewer.id);
}

/// A share given to a GitHub login waits for that login's sign-in and
/// binds to the account it makes; a Bluesky sign-in binds nothing by
/// handle.
#[test]
fn a_share_to_a_login_binds_at_its_github_sign_in_only() {
    use crate::shares::{ShareAccess, ShareTo};
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let aid = artifact(&st, None);
    st.share_artifact(
        DAEMON,
        aid.as_str(),
        &ShareTo::GitHub("mia".into()),
        ShareAccess::Commenter,
        None,
    )
    .unwrap();
    crate::test_util::sign_in_identity(&st, &bsky("did:plc:mia", "mia")).unwrap();
    assert_eq!(st.artifact_shares(aid.as_str()).unwrap()[0].person, None);
    let (mia, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(8, "Mia"), false).unwrap();
    assert_eq!(
        st.artifact_shares(aid.as_str()).unwrap()[0]
            .person
            .as_deref(),
        Some(mia.who.viewer.public_id.as_str())
    );
}

/// A hosted store whose members keep at most one artifact, and a
/// member, Sam: their public ID.
fn capped() -> (tempfile::TempDir, Store, String) {
    let (d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    st.set_member_caps(Some(MemberCaps { max_artifacts: 1 }));
    let sam = GitHubUser {
        id: 7,
        login: "sam-lee".into(),
        name: None,
        avatar_url: None,
    };
    let (signed, _) = crate::test_util::github_sign_in(&st, DAEMON, &sam, false).unwrap();
    (d, st, signed.who.viewer.public_id)
}

/// A new artifact's publish, made by `person`.
fn by(person: &str) -> ValidatedPublish {
    let req: PublishRequest = serde_json::from_value(serde_json::json!({
        "contract": "clax@1.0",
        "title": "Notes",
        "files": {"index.html": {"content": "<main></main>", "encoding": "utf8"}}
    }))
    .unwrap();
    validate(req).unwrap().by(Attribution::of_token(person))
}

fn live_made_by(st: &Store, person: &str) -> i64 {
    st.with_read(|c| {
        Ok(c.query_row(
            "SELECT COUNT(*) FROM artifacts WHERE person = ?1 AND deleted_at IS NULL
           AND current_version > 0",
            params![person],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}

fn quota_code<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(CoreError::Invalid { code, .. }) => code.to_string(),
        other => format!("{other:?}"),
    }
}

#[test]
fn a_row_a_crash_left_without_a_version_counts_toward_no_quota_and_is_swept_once_old() {
    let (_d, st, sam) = capped();
    // Rows a crash left between an artifact's row and its first version:
    // one old, one made a moment ago (a create may still be under way).
    let old = clax_core::time::stamp(st.now_utc() - chrono::Duration::seconds(600));
    let young = st.now();
    st.with_write(|c| {
        for (id, at) in [("zzzzzzzzzzzz", &old), ("yyyyyyyyyyyy", &young)] {
            c.execute(
                "INSERT INTO artifacts (id, title, created_at, updated_at, current_version,
                    contract_version, person) VALUES (?1, 'x', ?2, ?2, 0, '1', ?3)",
                params![id, at, sam],
            )?;
        }
        Ok(())
    })
    .unwrap();
    // Neither takes Sam's one artifact.
    st.create_artifact(DAEMON, by(&sam), None).unwrap();
    assert_eq!(live_made_by(&st, &sam), 1);
    let swept = st
        .block_on(st.sweep_zero_version_artifacts(chrono::Duration::seconds(60)))
        .unwrap();
    assert_eq!(swept, 1);
    assert_eq!(st.zero_version_artifacts().unwrap(), ["yyyyyyyyyyyy"]);
}

#[test]
fn a_create_racing_another_never_takes_a_member_past_the_cap() {
    let (_d, st, sam) = capped();
    let other = by(&sam);
    // Another create by Sam lands between this one's start and its insert.
    st.at_point("artifact.create.insert", move |st| {
        st.create_artifact(DAEMON, other, None).unwrap();
    });
    assert_eq!(
        quota_code(st.create_artifact(DAEMON, by(&sam), None)),
        "quota_exceeded"
    );
    assert_eq!(live_made_by(&st, &sam), 1);
}

#[test]
fn a_fork_racing_a_create_never_takes_a_member_past_the_cap() {
    let (_d, st, sam) = capped();
    let source = artifact(&st, None);
    let other = by(&sam);
    st.at_point("artifact.fork.insert", move |st| {
        st.create_artifact(DAEMON, other, None).unwrap();
    });
    assert_eq!(
        quota_code(st.fork_artifact(DAEMON, &source, None, &Attribution::of_token(&sam), None)),
        "quota_exceeded"
    );
    assert_eq!(live_made_by(&st, &sam), 1);
}

#[test]
fn a_seeded_quickstart_is_made_past_a_zero_cap_and_counts_toward_none() {
    let (_d, st, sam) = capped();
    st.set_member_caps(Some(MemberCaps { max_artifacts: 0 }));
    let release = clax_core::quickstart::Release::from_tree(&clax_core::embedded::MemTree(
        [
            (
                "quickstart/index.html".to_string(),
                b"<!doctype html><title>Clax Quickstart</title><p>a</p>".to_vec(),
            ),
            (
                "quickstart/clax.json".to_string(),
                br#"{"contract":"clax@1.0","capabilities":{"db":{}}}"#.to_vec(),
            ),
        ]
        .into_iter()
        .collect(),
    ))
    .unwrap();
    let seeded = st
        .block_on(st.seed_quickstart(DAEMON, Some(&sam), &release))
        .unwrap();
    assert!(matches!(seeded, crate::quickstart::Seeded::Made { .. }));
    assert_eq!(
        quota_code(st.create_artifact(DAEMON, by(&sam), None)),
        "quota_exceeded"
    );
    // At a cap of two, the member still makes two of their own.
    st.set_member_caps(Some(MemberCaps { max_artifacts: 2 }));
    st.create_artifact(DAEMON, by(&sam), None).unwrap();
    st.create_artifact(DAEMON, by(&sam), None).unwrap();
    assert_eq!(
        quota_code(st.create_artifact(DAEMON, by(&sam), None)),
        "quota_exceeded"
    );
    assert_eq!(live_made_by(&st, &sam), 3);
}

/// People names every identity of each account, of any connection, with
/// its handle.
#[test]
fn identity_links_name_every_connection() {
    let (_d, st) = store();
    st.hosted_setup(DAEMON, "Ada").unwrap();
    let (sam, _) = crate::test_util::github_sign_in(&st, DAEMON, &gh(7, "sam-lee"), false).unwrap();
    let (mia, _) =
        crate::test_util::sign_in_identity(&st, &bsky("did:plc:mia", "mia.test")).unwrap();
    let links = st.identity_links().unwrap();
    let of = |pid: &str| -> Vec<(String, Option<String>)> {
        links[pid]
            .iter()
            .map(|l| (l.connection.clone(), l.handle.clone()))
            .collect()
    };
    assert_eq!(
        of(&sam.who.viewer.public_id),
        [("github".to_string(), Some("sam-lee".to_string()))]
    );
    assert_eq!(
        of(&mia.who.viewer.public_id),
        [("bsky".to_string(), Some("mia.test".to_string()))]
    );
}
