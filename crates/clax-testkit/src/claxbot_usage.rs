//! Made-up ClaxBot usage for a throwaway demonstration home, and for the
//! test that adds it up.
//!
//! [`seed`] makes mock people (each named "Mock …"), one mock artifact and
//! their ClaxBot runs over the week before and this week so far, as a run
//! is really made: created, claimed, its steps begun and committed with
//! their metered usage, so every credit is charged by the store's own
//! ledger at its own lines' rates. Times are relative to the store's clock. The one
//! balance of bought credits is an order of [`MOCK_PROVIDER`]'s, which is
//! no payment provider, in `xxx`, the ISO 4217 code for no currency: it is
//! never a purchase of a real provider's.
//!
//! [`seed_home`] does it to a home on disk, and only to one marked
//! throwaway ([`MARKER`]) that has no database yet.

use clax_core::audit::{Actor, AuditCtx};
use clax_core::home::Home;
use clax_core::ids::ArtifactId;
use clax_core::rights::Rights;
use clax_core::working::{Clock, ManualClock};
use clax_core::{CoreError, Result};
use clax_store::Store;
use clax_store::bot_runs::{DriverId, NewRun, RequestKind, StepCommit, StepKind};
use clax_store::credits::{
    KeySource, LINE_HARNESS_FEE, LINE_SCRIPT_COMPUTE, LINE_WEB_FETCH, Metered, NewPurchase, Unit,
    row_credits_milli, token_line, week_start,
};
use clax_store::flags::Flag;
use clax_store::orders::NewOrder;
use clax_store::people::{GrantStart, InvitePerson, NewGrant};
use clax_store::roles::OWNER;
use std::sync::Arc;

/// The file that says a home may be thrown away: without it
/// [`seed_home`] refuses.
pub const MARKER: &str = "CLAXBOT-DEMO-THROWAWAY";
/// The provider named on the seeded balance: no payment provider's name.
pub const MOCK_PROVIDER: &str = "mock-seed";
/// The weekly credits the seed is made for: the default.
pub const WEEKLY_MILLI: i64 = 2_000_000;

const MODEL: &str = "claude-sonnet-5-5";

/// One person of the seed: their runs' credits the week before and this
/// week, in order, and the credits they bought before the last runs.
struct Mock {
    name: &'static str,
    before: &'static [i64],
    this: &'static [i64],
    bought: i64,
}

/// The owner, with the week's credits used up and none bought; nobody's
/// usage; a third; past 80 %; and used up with a balance partly drawn.
const PEOPLE: [Mock; 5] = [
    Mock {
        name: OWNER,
        before: &[140, 220, 90, 305, 180, 260],
        this: &[180, 240, 95, 310, 260, 205, 330, 380],
        bought: 0,
    },
    Mock {
        name: "Mock Avery",
        before: &[],
        this: &[],
        bought: 0,
    },
    Mock {
        name: "Mock Blake",
        before: &[60, 110, 75, 95, 130],
        this: &[85, 140, 70, 160, 95, 115],
        bought: 0,
    },
    Mock {
        name: "Mock Casey",
        before: &[210, 180, 240, 190, 205],
        this: &[260, 190, 310, 225, 270, 240, 225],
        bought: 0,
    },
    Mock {
        name: "Mock Devon",
        before: &[250, 310, 190, 280, 330],
        this: &[270, 240, 330, 290, 310, 260, 300, 190, 120],
        bought: 1_000,
    },
];

/// What [`seed`] made: each person's key by their name in [`PEOPLE`].
pub struct Seeded {
    pub people: Vec<(&'static str, String)>,
}

impl Seeded {
    /// The person key of the one named `name`.
    ///
    /// # Panics
    /// For a name not seeded.
    pub fn key(&self, name: &str) -> &str {
        &self
            .people
            .iter()
            .find(|(n, _)| *n == name)
            .expect("a seeded person")
            .1
    }
}

fn as_bot(person: &str) -> AuditCtx {
    AuditCtx {
        actor: Actor::Bot {
            on_behalf_of: person.into(),
        },
        ..AuditCtx::DAEMON
    }
}

/// Connects a mock person, as an invite does.
fn connect(st: &Store, name: &str, key: u8) -> Result<String> {
    let (_, code) = st.create_invite(&AuditCtx::DAEMON, InvitePerson::New(name.into()), None)?;
    let start = st.request_grant(
        &AuditCtx::DAEMON,
        NewGrant {
            key: [key; 32],
            client_name: "mock".into(),
            peer_ip: "127.0.0.1".into(),
            access: Rights::preset("reader").unwrap_or_default(),
            invite: Some(code),
        },
    )?;
    match start {
        GrantStart::Approved { grant, .. } => Ok(st.viewer_of_grant(&grant.id)?.public_id),
        GrantStart::Pending { .. } => Err(CoreError::invalid(
            "seed_failed",
            "a mock person's invite did not connect them",
        )),
    }
}

/// What `qty` of `line` charges, at its rate now.
fn priced(st: &Store, line: &str, qty: i64) -> Result<i64> {
    let r = st
        .rate_of(line)?
        .ok_or_else(|| CoreError::invalid("seed_failed", format!("no rate for {line}")))?;
    row_credits_milli(
        qty,
        r.cost_micro_usd,
        r.margin_bp,
        r.fixed_credits_milli,
        r.credit_price_micro_usd,
        r.unit.base(),
    )
}

/// The smallest quantity of `line` that charges `milli`.
fn qty_for(st: &Store, line: &str, milli: i64) -> Result<i64> {
    let (mut lo, mut hi) = (0i64, 1_000_000_000_000);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if priced(st, line, mid)? < milli {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if priced(st, line, lo)? == milli {
        Ok(lo)
    } else {
        Err(CoreError::invalid(
            "seed_failed",
            format!("no quantity of {line} charges {milli} milli-credits"),
        ))
    }
}

/// One finished run of `credits` for `person` now: a turn, a script and
/// its end, charged by the steps' commits.
fn run(st: &Store, aid: &str, person: &str, credits: i64, i: i64) -> Result<()> {
    let key = KeySource::Instance;
    let ctx = as_bot(person);
    let run = st.create_run(
        &ctx,
        NewRun {
            artifact_id: aid.into(),
            person: person.into(),
            request: RequestKind::Thread,
            thread_ids: vec!["t1".into()],
            model: MODEL.into(),
            key_source: key,
            base_version: 1,
            agent_grant: None,
            web: String::new(),
        },
    )?;
    let driver = DriverId::mint();
    st.claim_run(&run.id, &driver, 60)?;
    let input = token_line(MODEL, Unit::MtokInput);
    let script = [
        (
            LINE_SCRIPT_COMPUTE.to_string(),
            (5 + i % 9) * Unit::CpuGbS.base(),
        ),
        // Every other run read the web.
        (
            LINE_WEB_FETCH.to_string(),
            if i % 2 == 0 { 2 + i % 5 } else { 0 },
        ),
    ];
    let mut turn = vec![
        (LINE_HARNESS_FEE.to_string(), 1),
        (token_line(MODEL, Unit::MtokCachedInput), 20_000 + 1_000 * i),
        (token_line(MODEL, Unit::MtokOutput), credits * 160),
    ];
    let mut rest = credits * 1_000;
    for (line, qty) in turn.iter().chain(&script) {
        rest -= priced(st, line, *qty)?;
    }
    turn.push((input.clone(), qty_for(st, &input, rest)?));
    let metered = |lines: &[(String, i64)]| {
        lines
            .iter()
            .filter(|(_, q)| *q > 0)
            .map(|(l, q)| Metered::new(l.clone(), *q, key))
            .collect::<Vec<_>>()
    };
    for (n, kind, usage) in [
        (1, StepKind::Turn, metered(&turn)),
        (2, StepKind::Script, metered(&script)),
        (3, StepKind::Finish, vec![]),
    ] {
        st.begin_step(&run.id, &driver, n, kind)?;
        st.commit_bot_step(
            &ctx,
            &run.id,
            &driver,
            n,
            StepCommit {
                payload: serde_json::json!({"mock": true}),
                usage,
                ..Default::default()
            },
        )?;
    }
    Ok(())
}

/// The balance of mock credits, added against its own order.
fn add_balance(st: &Store, person: &str, credits: i64) -> Result<()> {
    let (credits_milli, amount_minor, currency) = (credits * 1_000, 1, "xxx");
    let order = st.order_for(NewOrder {
        person,
        provider: MOCK_PROVIDER,
        credits_milli,
        amount_minor,
        currency,
        label: "Mock credits (seeded, nothing was paid)",
    })?;
    let provider_ref = format!("mock_{}", order.id);
    st.record_paid_order(
        &AuditCtx::DAEMON,
        &order.id,
        NewPurchase {
            person,
            provider: MOCK_PROVIDER,
            provider_ref: &provider_ref,
            credits_milli,
            amount_minor,
            currency,
        },
    )?;
    Ok(())
}

/// Seconds in a week.
const WEEK: i64 = 7 * 86_400;

/// Seeds `st`, whose clock is `clock`, as of the clock's time, and leaves
/// the clock there.
///
/// # Errors
/// `seed_refused` when the weekly credits are not [`WEEKLY_MILLI`] (the
/// seed's sums would not be what they say); the store's.
pub fn seed(st: &Store, clock: &ManualClock) -> Result<Seeded> {
    // Times are seconds from the start of this week.
    let start = week_start(clock.now());
    let now = (clock.now() - start).num_seconds();
    let go = |to: i64| clock.advance(to - (clock.now() - start).num_seconds());
    // Runs from a little after a week begins until a little before it ends
    // (this one: before now), so none is in the future.
    let when = |from: i64, to: i64, i: usize, of: usize| {
        let (i, of) = (
            i64::try_from(i).unwrap_or(0),
            i64::try_from(of).unwrap_or(1),
        );
        from + (to - from) * (i + 1) / (of + 2)
    };
    let weekly = st.week_usage_now(OWNER)?.weekly_milli;
    if weekly != WEEKLY_MILLI {
        return Err(CoreError::invalid(
            "seed_refused",
            format!("the seed is for {WEEKLY_MILLI} weekly milli-credits, not {weekly}"),
        ));
    }
    go(-WEEK);
    let request = serde_json::from_value(serde_json::json!({
        "contract": "clax@1.0",
        "title": "Mock quarterly plan",
        "files": {"index.html": {"content": "<main><h2>Mock quarterly plan</h2></main>", "encoding": "utf8"}},
    }))
    .map_err(|e| CoreError::invalid("seed_failed", e.to_string()))?;
    let (artifact, _) = st.create_artifact(
        &AuditCtx::DAEMON,
        clax_core::publish::validate(request)?,
        None,
    )?;
    let aid = ArtifactId::parse(&artifact.id)?.to_string();
    let mut people = Vec::new();
    for (i, m) in PEOPLE.iter().enumerate() {
        let key = if m.name == OWNER {
            OWNER.to_string()
        } else {
            connect(st, m.name, 200 + u8::try_from(i).unwrap_or(0))?
        };
        st.set_flags(&AuditCtx::DAEMON, &key, &[(Flag::Claxbot, true)])?;
        people.push((m.name, key));
    }
    // Everyone's runs, in the order they happen.
    let mut todo: Vec<(i64, usize, usize, i64, bool)> = Vec::new();
    for (p, m) in PEOPLE.iter().enumerate() {
        for (week, from, to) in [(m.before, -WEEK, 0), (m.this, 0, now)] {
            for (i, credits) in week.iter().enumerate() {
                let buys = m.bought > 0 && from == 0 && i == week.len() / 2;
                todo.push((when(from, to, i, week.len()), p, i, *credits, buys));
            }
        }
    }
    todo.sort_unstable();
    for (at, p, i, credits, buys) in &todo {
        go(*at);
        let person = people[*p].1.clone();
        if *buys {
            add_balance(st, &person, PEOPLE[*p].bought)?;
        }
        run(st, &aid, &person, *credits, i64::try_from(*i).unwrap_or(0))?;
    }
    go(now);
    Ok(Seeded { people })
}

/// [`seed`] on the home at `home`, as of `clock`'s time.
///
/// # Errors
/// `seed_refused` unless the home holds [`MARKER`] and no database; those
/// of [`seed`].
pub fn seed_home(home: &Home, clock: ManualClock) -> Result<Seeded> {
    let refuse = |why: &str| Err(CoreError::invalid("seed_refused", why.to_string()));
    if !home.root().join(MARKER).is_file() {
        return refuse("this home is not marked throwaway, so nothing is seeded in it");
    }
    if home.db_path().exists() || home.daemon_json().exists() {
        return refuse("this home already has a database or a daemon, so nothing is seeded in it");
    }
    let clock = Arc::new(clock);
    let st = Store::open_with_clock(home, clock.clone())?;
    seed(&st, &clock)
}
