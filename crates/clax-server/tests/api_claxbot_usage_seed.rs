//! The made-up usage a demonstration shows
//! (`clax_testkit::claxbot_usage`) adds up: every number the API answers of
//! it is the sum of the rows charged, and nothing of it is a purchase of a
//! payment provider's. `web/shell/src/usage-seed-cases.json` holds the
//! answers, which the shell's tests render (`usage-seed.test.ts`), so the
//! screens' numbers are these rows' too.

use crate::common::{Browser, cfg};
use clax_core::home::Home;
use clax_core::working::{Clock, ManualClock};
use clax_server::core::Core;
use clax_store::Store;
use clax_store::credits::{LINE_HARNESS_FEE, LINE_SCRIPT_COMPUTE, LINE_WEB_FETCH};
use clax_store::roles::OWNER;
use clax_testkit::claxbot_usage::{MARKER, MOCK_PROVIDER, Seeded, seed, seed_home};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

const NOW: &str = "2026-12-10T15:00:00Z";

fn seeded() -> (tempfile::TempDir, Arc<Store>, Arc<ManualClock>, Seeded) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::at(NOW));
    let st =
        Arc::new(Store::open_with_clock(&Home::at(dir.path().join("ax")), clock.clone()).unwrap());
    let s = seed(&st, &clock).unwrap();
    assert_eq!(clock.now(), ManualClock::at(NOW).now());
    (dir, st, clock, s)
}

#[test]
fn every_persons_week_is_the_sum_of_their_rows() {
    let (_d, st, clock, s) = seeded();
    for at in [clock.now(), clock.now() - chrono::Duration::days(7)] {
        let report = st.usage_report(at).unwrap();
        let runs = st.runs_in_week(at).unwrap();
        let mut all = 0;
        for (name, key) in &s.people {
            let rows = st.usage_rows(key, at).unwrap();
            let sum: i64 = rows.iter().map(|r| r.credits_milli).sum();
            let drawn: i64 = rows.iter().map(|r| r.purchased_milli).sum();
            let w = st.week_usage(key, at).unwrap();
            assert_eq!(w.spent_milli, sum - drawn, "{name}");
            assert_eq!(w.purchased_spent_milli, drawn, "{name}");
            let by_run = st.usage_by_run(key, at).unwrap();
            assert!(by_run.iter().all(|r| r.run_id.is_some()), "{name}");
            let total: i64 = by_run.iter().map(|r| r.total.credits_milli).sum();
            assert_eq!(total, sum, "{name}");
            for r in &by_run {
                let lines: i64 = r.lines.values().map(|t| t.credits_milli).sum();
                assert_eq!(lines, r.total.credits_milli, "{name}");
            }
            let told = report.by_person.iter().find(|p| p.person == *key);
            assert_eq!(
                told.map_or(0, |p| p.total.credits_milli),
                sum,
                "{name}: the admins' page"
            );
            assert_eq!(
                runs.get(key).copied().unwrap_or(0),
                i64::try_from(by_run.len()).unwrap(),
                "{name}"
            );
            // Nothing is charged after now.
            assert!(
                rows.iter()
                    .all(|r| r.at <= clax_core::time::stamp(clock.now()))
            );
            if !rows.is_empty() {
                assert!((5..=10).contains(&by_run.len()), "{name}: {}", by_run.len());
                for line in [LINE_HARNESS_FEE, LINE_SCRIPT_COMPUTE, LINE_WEB_FETCH] {
                    assert!(rows.iter().any(|r| r.line == line), "{name}: no {line}");
                }
                assert!(rows.iter().any(|r| r.unit.is_tokens()), "{name}");
            }
            all += sum;
        }
        let lines: i64 = report.by_line.values().map(|t| t.credits_milli).sum();
        assert_eq!(lines, all);
        assert_eq!(runs.len(), report.by_person.len());
    }
}

#[test]
fn the_people_stand_where_the_demonstration_says() {
    let (_d, st, _, s) = seeded();
    // Weekly credits used, bought credits used and left; warned; used up.
    let stands = |name: &str| {
        let w = st.week_usage_now(s.key(name)).unwrap();
        assert_eq!(w.weekly_milli, 2_000_000);
        let left = w.purchased_milli;
        (
            (w.spent_milli, w.purchased_spent_milli, left),
            w.warn,
            w.exhausted,
        )
    };
    assert_eq!(stands(OWNER), ((2_000_000, 0, 0), true, true));
    assert_eq!(stands("Mock Avery"), ((0, 0, 0), false, false));
    assert_eq!(stands("Mock Blake"), ((665_000, 0, 0), false, false));
    assert_eq!(stands("Mock Casey"), ((1_720_000, 0, 0), true, false));
    assert_eq!(
        stands("Mock Devon"),
        ((2_000_000, 310_000, 690_000), false, false)
    );
}

#[test]
fn nothing_seeded_is_a_purchase_of_a_payment_providers() {
    let (d, st, _, s) = seeded();
    for (name, key) in &s.people {
        let bought = st.purchases_of(key).unwrap();
        assert_eq!(bought.len(), usize::from(*name == "Mock Devon"), "{name}");
        for p in bought {
            assert_eq!(
                (p.provider.as_str(), p.currency.as_str()),
                (MOCK_PROVIDER, "xxx")
            );
        }
    }
    let c = rusqlite::Connection::open(Home::at(d.path().join("ax")).db_path()).unwrap();
    let count = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM payment_events"), 0);
    assert_eq!(
        count("SELECT count(*) FROM credit_orders WHERE provider <> 'mock-seed'"),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM credit_purchases WHERE provider <> 'mock-seed'"),
        0
    );
}

#[test]
fn only_a_marked_home_with_nothing_in_it_is_seeded() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at(dir.path().join("ax"));
    std::fs::create_dir_all(home.root()).unwrap();
    let refused = || match seed_home(&home, ManualClock::at(NOW)) {
        Err(clax_core::CoreError::Invalid { code, .. }) => assert_eq!(code, "seed_refused"),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("seeded"),
    };
    refused();
    assert!(!home.db_path().exists());
    std::fs::write(home.root().join(MARKER), "").unwrap();
    std::fs::write(home.daemon_json(), "{}").unwrap();
    refused();
    assert!(!home.db_path().exists());
    std::fs::remove_file(home.daemon_json()).unwrap();
    assert_eq!(
        seed_home(&home, ManualClock::at(NOW)).unwrap().people.len(),
        5
    );
    // And never again.
    refused();
}

/// `v` with each ID made for the seed named by the order it is met in.
fn named(v: &mut Value, names: &mut BTreeMap<String, String>, people: &Seeded) {
    match v {
        Value::Object(m) => {
            for (k, v) in m.iter_mut() {
                match (k.as_str(), &v) {
                    ("id", Value::String(id)) if !id.is_empty() => {
                        let n = names.len() + 1;
                        let name = names.entry(id.clone()).or_insert(format!("run_{n}"));
                        *v = json!(name.clone());
                    }
                    ("artifact_id", Value::String(_)) => *v = json!("mockartifact"),
                    ("person", Value::String(p)) => {
                        let found = people.people.iter().find(|(_, key)| key == p);
                        *v = json!(found.expect("a seeded person").0);
                    }
                    _ => named(v, names, people),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| named(v, names, people)),
        _ => {}
    }
}

#[tokio::test]
async fn the_api_answers_the_rows_sums_as_the_shell_renders_them() {
    let (_d, st, clock, s) = seeded();
    let dir = tempfile::tempdir().unwrap();
    let core = Core::start(cfg(dir.path(), clax_testkit::web_ui(), false), &mut |_| {})
        .await
        .unwrap();
    st.ensure_root_grant().unwrap();
    let mut state = core.state().clone();
    // The owner's grant of everything, as Core::start makes on its own
    // store: without it an owner session here holds nothing (#249).
    st.ensure_root_grant().unwrap();
    state.owner_sessions = Arc::new(clax_http::local_trust::OwnerSessions::load(&st).unwrap());
    state.store = st.clone();
    // It sells what the demonstration sells.
    state.bot = Arc::new(clax_http::bot::Bot {
        payments: Some(Arc::new(clax_http::payments::FakePayments::new())),
        ..Default::default()
    });
    let owner = Browser::owner(&state);
    let ask = async |path: &str| {
        let (status, v) = owner.api("GET", path, None).await;
        assert_eq!(status, 200, "{path}: {v}");
        v
    };
    let me = ask("/api/me/bot").await;
    let usage = ask("/api/me/usage").await;
    let admin = ask("/api/admin/usage").await;
    let sum = |v: &Value| -> i64 {
        let all = v.as_array().unwrap().iter();
        all.map(|x| x["credits_milli"].as_i64().unwrap()).sum()
    };
    let rows = st.usage_rows(OWNER, clock.now()).unwrap();
    let spent: i64 = rows.iter().map(|r| r.credits_milli).sum();
    assert_eq!(spent, 2_000_000);
    assert_eq!(me["week"]["spent_milli"], spent);
    assert_eq!(sum(&usage["runs"]), spent);
    assert_eq!(sum(&usage["totals"]), spent);
    for r in usage["runs"].as_array().unwrap() {
        assert_eq!(sum(&r["lines"]), r["credits_milli"], "{r}");
    }
    let of = |person: &str| {
        let all = admin["by_person"].as_array().unwrap();
        all.iter().find(|p| p["person"] == person).cloned().unwrap()
    };
    assert_eq!(of(OWNER)["credits_milli"], spent);
    assert_eq!(of(s.key("Mock Devon"))["credits_milli"], 2_310_000);
    assert_eq!(of(s.key("Mock Devon"))["free_milli"], 2_000_000);
    assert_eq!(sum(&admin["by_person"]), sum(&admin["by_line"]));
    assert_eq!(
        sum(&admin["by_person"]),
        admin["paid_milli"].as_i64().unwrap() + admin["free_milli"].as_i64().unwrap()
    );
    // The fixture the shell's tests read: these answers, and each other
    // person's week, which is the `week` of their own `GET /api/me/bot`.
    let weeks: BTreeMap<&str, Value> = s
        .people
        .iter()
        .map(|(name, key)| (*name, json!(st.week_usage_now(key).unwrap())))
        .collect();
    assert_eq!(weeks[OWNER], me["week"]);
    let mut got = json!({"me": {"week": me["week"], "purchase": me["purchase"], "enabled": me["enabled"], "unenforced": me["unenforced"]},
        "usage": usage, "admin": admin, "weeks": weeks});
    named(&mut got, &mut BTreeMap::new(), &s);
    let kept: Value =
        serde_json::from_str(include_str!("../../../web/shell/src/usage-seed-cases.json")).unwrap();
    if got != kept {
        // Cargo names a directory for this; Bazel does not.
        let at = option_env!("CARGO_TARGET_TMPDIR")
            .map_or_else(std::env::temp_dir, std::path::PathBuf::from)
            .join("usage-seed-cases.json");
        std::fs::write(&at, format!("{got:#}\n")).unwrap();
        panic!(
            "web/shell/src/usage-seed-cases.json is not what the API answers; that is in {at:?}"
        );
    }
    core.stop().await;
}
