//! Buying ClaxBot's credits as state machines: the server's, declared in
//! `web/shell/src/purchase-states-cases.json` (with the shell's, which
//! `web/shell/src/purchase-states.test.ts` checks). Each scenario here asks
//! the routes in process, over the in-memory stand-in for Stripe, and
//! records the state before and after each step as it is read from the
//! database, the provider and the answer. What they took must be what is
//! declared, edge for edge.

use crate::api_claxbot_payment_contract::{Canned, Fault, stripe};
use crate::common::{Browser, cfg};
use clax_core::audit::AuditCtx;
use clax_core::home::Home;
use clax_core::working::{Clock, ManualClock};
use clax_core::{CoreError, Result};
use clax_http::bot::{Bot, Payments};
use clax_http::payments::FakePayments;
use clax_http::state::AppState;
use clax_server::core::Core;
use clax_store::Store;
use clax_store::credits::NewPurchase;
use clax_store::orders::{NewOrder, OrderState};
use clax_store::roles::OWNER;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The order's states by their names: one list, which the compiler holds
/// to [`OrderState`]'s variants.
macro_rules! order_states {
    ($($state:ident = $name:literal),* $(,)?) => {
        fn order_state(s: OrderState) -> &'static str {
            match s { $(OrderState::$state => $name),* }
        }
        const ORDER_STATES: &[&str] = &[$($name),*];
    };
}
order_states!(
    New = "new",
    Open = "open",
    Refused = "refused",
    Paid = "paid"
);

const PACK: i64 = 1_000_000;

// The declaration, and what was taken of it.

/// The edges taken, each with the tests that took it.
#[derive(Default)]
struct Taken(BTreeMap<String, BTreeSet<&'static str>>);

impl Taken {
    fn took(&mut self, by: &'static str, from: &str, event: &str, answer: &str, to: &str) {
        let edge = format!("{from} | {event} | {answer} | {to}");
        self.0.entry(edge).or_default().insert(by);
    }
}

fn declared() -> Value {
    serde_json::from_str(include_str!(
        "../../../web/shell/src/purchase-states-cases.json"
    ))
    .unwrap()
}

/// What is wrong between machine `name` of `all` and `taken`: nothing, when
/// each is the other.
fn wrong(all: &Value, name: &str, taken: &Taken) -> Vec<String> {
    let m = &all[name];
    let states: BTreeSet<&str> = m["states"]
        .as_object()
        .unwrap()
        .keys()
        .map(|s| &**s)
        .collect();
    let mut out = Vec::new();
    let mut edges = BTreeMap::new();
    for e in m["edges"].as_array().unwrap() {
        let parts: Vec<&str> = e.as_str().unwrap().split(" | ").collect();
        let [from, event, answer, to, by] = parts[..] else {
            panic!("{name}: an edge is five parts: {e}");
        };
        for s in [from, to] {
            if !states.contains(s) {
                out.push(format!("{name}: no state {s} is declared: {e}"));
            }
        }
        let by: BTreeSet<&str> = by.split(", ").collect();
        if edges
            .insert(format!("{from} | {event} | {answer} | {to}"), by)
            .is_some()
        {
            out.push(format!("{name}: declared twice: {e}"));
        }
    }
    for (e, by) in &edges {
        match taken.0.get(e) {
            None => out.push(format!("{name}: no test takes: {e}")),
            Some(t) if t != by => out.push(format!("{name}: taken by {t:?}, not {by:?}: {e}")),
            Some(_) => {}
        }
    }
    for e in taken.0.keys().filter(|e| !edges.contains_key(*e)) {
        out.push(format!("{name}: taken and not declared: {e}"));
    }
    let reached: BTreeSet<&str> = taken
        .0
        .keys()
        .flat_map(|e| [e.split(" | ").next(), e.split(" | ").last()])
        .flatten()
        .collect();
    for s in states.difference(&reached) {
        out.push(format!("{name}: no test reaches {s}"));
    }
    out
}

fn check(name: &str, taken: &Taken) {
    let all = declared();
    assert_eq!(wrong(&all, name, taken), Vec::<String>::new());
    // The check can fail: with any one scenario's steps gone, any one edge
    // undeclared, or a state nothing reaches.
    let scenarios: BTreeSet<&str> = taken.0.values().flatten().copied().collect();
    for gone in scenarios {
        let mut less = Taken::default();
        for (e, by) in &taken.0 {
            let by: BTreeSet<_> = by.iter().copied().filter(|b| *b != gone).collect();
            if !by.is_empty() {
                less.0.insert(e.clone(), by);
            }
        }
        assert!(!wrong(&all, name, &less).is_empty(), "without {gone}");
    }
    for i in 0..all[name]["edges"].as_array().unwrap().len() {
        let mut less = all.clone();
        less[name]["edges"].as_array_mut().unwrap().remove(i);
        assert!(!wrong(&less, name, taken).is_empty(), "without edge {i}");
    }
    let mut more = all.clone();
    more[name]["states"]["reached_by_nothing"] = json!("A state no test reaches.");
    assert_eq!(wrong(&more, name, taken).len(), 1);
}

// The order.

fn terms(person: &str) -> NewOrder<'_> {
    NewOrder {
        person,
        provider: "stripe",
        credits_milli: PACK,
        amount_minor: 1_000,
        currency: "usd",
        label: "1,000 ClaxBot credits",
    }
}

fn paid(provider_ref: &str, amount_minor: i64) -> NewPurchase<'_> {
    NewPurchase {
        person: OWNER,
        provider: "stripe",
        provider_ref,
        credits_milli: PACK,
        amount_minor,
        currency: "usd",
    }
}

fn said<T>(r: Result<T>, ok: impl Fn(T) -> &'static str) -> String {
    match r {
        Ok(v) => ok(v).into(),
        Err(CoreError::Invalid { code, .. }) => code.into(),
        Err(CoreError::NotFound) => "not found".into(),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn every_order_event() {
    const BY: &str = "every_order_event";
    let mut taken = Taken::default();
    let events = [
        "asked for",
        "asked for after 10 minutes",
        "answered",
        "answered, another checkout",
        "refused",
        "paid",
        "paid, other terms",
    ];
    for from in ["none"].iter().chain(ORDER_STATES) {
        for event in events {
            let dir = tempfile::tempdir().unwrap();
            let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
            let st =
                Store::open_with_clock(&Home::at(dir.path().join("ax")), clock.clone()).unwrap();
            let mut id = "ord_none".to_string();
            if *from != "none" {
                id = st.order_for(terms(OWNER)).unwrap().id;
            }
            match *from {
                "open" => st.order_opened(&id, "cs_1").unwrap(),
                "refused" => st.order_refused(&id).unwrap(),
                "paid" => {
                    assert!(
                        st.record_paid_order(&AuditCtx::DAEMON, &id, paid("cs_1", 1_000))
                            .unwrap()
                    );
                }
                _ => {}
            }
            let state = |id: &str| {
                let o = st.order(id).unwrap();
                o.map_or("none", |o| order_state(o.state))
            };
            assert_eq!(state(&id), *from);
            // An event of no order there, or of no checkout to be another than.
            let skip = match event {
                "asked for after 10 minutes" => *from == "none",
                "answered, another checkout" => !matches!(*from, "open" | "paid"),
                _ => false,
            };
            if skip {
                continue;
            }
            let answer = match event {
                "asked for" | "asked for after 10 minutes" => {
                    if event != "asked for" {
                        clock.advance(10 * 60 + 1);
                    }
                    let o = st.order_for(terms(OWNER)).unwrap();
                    let same = o.id == id;
                    if *from == "none" {
                        id = o.id;
                        "a new order".into()
                    } else if same {
                        "the same order".into()
                    } else {
                        assert_eq!(o.state, OrderState::New);
                        "another order".to_string()
                    }
                }
                "answered" => said(st.order_opened(&id, "cs_1"), |()| "taken"),
                "answered, another checkout" => said(st.order_opened(&id, "cs_2"), |()| "taken"),
                "refused" => said(st.order_refused(&id), |()| "nothing"),
                "paid" | "paid, other terms" => {
                    let amount = if event == "paid" { 1_000 } else { 1 };
                    said(
                        st.record_paid_order(&AuditCtx::DAEMON, &id, paid("cs_1", amount)),
                        |now| if now { "recorded" } else { "already recorded" },
                    )
                }
                _ => unreachable!(),
            };
            let to = state(&id);
            taken.took(BY, from, event, &answer, to);
            // The balance is the paid orders', once each.
            let had = st.week_usage_now(OWNER).unwrap().purchased_milli;
            assert_eq!(had, if to == "paid" { PACK } else { 0 }, "{from}, {event}");
        }
    }
    check("order", &taken);
    let all = declared();
    let names: BTreeSet<&str> = all["order"]["states"]
        .as_object()
        .unwrap()
        .keys()
        .map(|s| &**s)
        .collect();
    let code: BTreeSet<&str> = ORDER_STATES.iter().copied().chain(["none"]).collect();
    assert_eq!(names, code, "the declared states are OrderState's");
}

// The journey.

fn whsec() -> String {
    ["whsec", "for", "states"].join("_")
}

/// An instance whose owner may buy, and what it answers with.
pub(crate) async fn instance() -> (
    tempfile::TempDir,
    Core,
    Arc<Store>,
    Arc<ManualClock>,
    AppState,
) {
    let home = tempfile::tempdir().unwrap();
    let mut c = cfg(&home.path().join("core"), clax_testkit::web_ui(), false);
    c.require_credential = false;
    let core = Core::start(c, &mut |_| {}).await.unwrap();
    let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
    let st =
        Arc::new(Store::open_with_clock(&Home::at(home.path().join("ax")), clock.clone()).unwrap());
    st.ensure_root_grant().unwrap();
    st.set_flag(&AuditCtx::DAEMON, OWNER, "claxbot", true)
        .unwrap();
    let mut state = core.state().clone();
    state.store = st.clone();
    // The owner's grant of everything, as Core::start makes on its own
    // store: without it an owner session here holds nothing (#249).
    st.ensure_root_grant().unwrap();
    state.owner_sessions = Arc::new(clax_http::local_trust::OwnerSessions::load(&st).unwrap());
    (home, core, st, clock, state)
}

/// One instance selling over the stand-in for Stripe, and its owner's browser.
struct Shop<'t> {
    by: &'static str,
    taken: &'t mut Taken,
    core: Core,
    st: Arc<Store>,
    clock: Arc<ManualClock>,
    home: tempfile::TempDir,
    http: Canned,
    owner: Browser,
    state: AppState,
    unhooked: Browser,
}

impl<'t> Shop<'t> {
    async fn new(by: &'static str, taken: &'t mut Taken) -> Shop<'t> {
        let (home, core, st, clock, mut state) = instance().await;
        let (under, http) = stripe();
        let bot = |webhook_secret| {
            Arc::new(Bot {
                payments: Some(under.provider.clone()),
                webhook_secret,
                ..Default::default()
            })
        };
        state.bot = bot(None);
        let unhooked = Browser::owner(&state);
        state.bot = bot(Some(whsec()));
        let owner = Browser::owner(&state);
        Shop {
            by,
            taken,
            core,
            st,
            clock,
            home,
            http,
            owner,
            state,
            unhooked,
        }
    }

    /// The orders here, oldest first: each ID, state and checkout.
    fn orders(&self) -> Vec<(String, String, Option<String>)> {
        let db = Home::at(self.home.path().join("ax")).db_path();
        let c = rusqlite::Connection::open(db).unwrap();
        let mut q = c
            .prepare("SELECT id, state, provider_ref FROM credit_orders ORDER BY at, id")
            .unwrap();
        let rows = q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    fn provider_paid(&self, id: &str) -> bool {
        self.http.0.lock().unwrap().made[id]["payment_status"] == "paid"
    }

    /// Where the purchase is, as the database and the provider say; and the
    /// balance is what the paid orders granted, once each.
    fn at(&self) -> &'static str {
        let orders = self.orders();
        let recorded = orders.iter().filter(|o| o.1 == "paid").count();
        let had = self.st.week_usage_now(OWNER).unwrap().purchased_milli;
        assert_eq!(had, PACK * i64::try_from(recorded).unwrap());
        let waiting = |o: &&(String, String, Option<String>)| {
            o.1 == "open" && self.provider_paid(o.2.as_deref().unwrap())
        };
        if orders.iter().any(|o| waiting(&o)) {
            return "paid_waiting";
        }
        match orders.last().map(|o| o.1.as_str()) {
            None => "nothing",
            Some("new") => "asked",
            Some("refused") => "refused",
            Some("open") => "at_stripe",
            Some("paid") => "added",
            Some(s) => panic!("no order state is {s}"),
        }
    }

    /// The newest checkout.
    fn checkout(&self) -> String {
        self.orders().last().unwrap().2.clone().unwrap()
    }

    fn made(&self) -> usize {
        self.http.0.lock().unwrap().made.len()
    }

    /// Records the step from `from` to where the purchase is now.
    fn step(&mut self, from: &str, event: &str, answer: &str) {
        let to = self.at();
        self.taken.took(self.by, from, event, answer, to);
    }

    async fn buy(&mut self, how: &str, fault: Option<Fault>) {
        let from = self.at();
        // No two orders at one time: the newest is told by it.
        self.later(1);
        self.http.0.lock().unwrap().next = fault;
        let r = self
            .owner
            .api("POST", "/api/me/bot/purchase", Some(json!({})))
            .await;
        if r.0 == 200 {
            let id = r.1["id"].as_str().unwrap();
            assert_eq!(r.1["url"], format!("https://pay.example/{id}"));
            assert_eq!(self.checkout(), id);
        }
        self.step(from, how, &told(&r));
    }

    async fn confirm(&mut self, how: &str, id: &str) {
        let from = self.at();
        let r = confirm(&self.owner, id).await;
        let mut answer = told(&r);
        if r.0 == 200 {
            assert_eq!(r.1["granted_milli"], PACK);
            let had = self.st.week_usage_now(OWNER).unwrap().purchased_milli;
            assert_eq!(r.1["week"]["purchased_milli"], had);
            answer = format!(
                "200 {}",
                if r.1["recorded"] == true {
                    "recorded"
                } else {
                    "already recorded"
                }
            );
        }
        self.step(from, how, &answer);
    }

    /// Confirms `id` with the provider's record of it as `change` leaves it.
    async fn confirm_changed(&mut self, how: &str, id: &str, change: impl Fn(&mut Value)) {
        let kept = self.http.0.lock().unwrap().made[id].clone();
        change(self.http.0.lock().unwrap().made.get_mut(id).unwrap());
        self.confirm(how, id).await;
        self.http.0.lock().unwrap().made.insert(id.into(), kept);
    }

    async fn hook(&mut self, how: &str, to: &Browser, secret: &str, body: &Value) {
        let from = self.at();
        let body = body.to_string();
        let t = self.clock.now().timestamp();
        let signed = format!(
            "t={t},v1={}",
            clax_http::stripe_webhook::sign(secret, t, &body)
        );
        let r = to.hook("/_clax/stripe/webhook", &signed, &body).await;
        let answer = match (r.0, &r.1) {
            (200, v) if v["ignored"] == true => "200 ignored".into(),
            (200, v) if v["recorded"] == true => "200 recorded".into(),
            (200, v) if v["refused"].is_string() => {
                format!("200 refused {}", v["refused"].as_str().unwrap())
            }
            (200, _) => "200 already recorded".into(),
            _ => told(&r),
        };
        self.step(from, how, &answer);
    }

    fn event(&self, id: &str) -> Value {
        json!({"id": format!("evt_{id}"), "object": "event", "type": "checkout.session.completed",
            "data": {"object": self.http.0.lock().unwrap().made[id]}})
    }

    fn pay(&mut self, id: &str) {
        let from = self.at();
        self.http.0.lock().unwrap().made.get_mut(id).unwrap()["payment_status"] = "paid".into();
        self.step(from, "pay", "at the provider");
    }

    fn later(&mut self, secs: i64) {
        self.clock.advance(secs);
    }

    async fn done(self) {
        self.core.stop().await;
    }
}

fn told((status, v): &(u16, Value)) -> String {
    match v["error"]["code"].as_str() {
        Some(code) => format!("{status} {code}"),
        None => status.to_string(),
    }
}

async fn confirm(who: &Browser, id: &str) -> (u16, Value) {
    who.api(
        "POST",
        "/api/me/bot/purchase/confirm",
        Some(json!({"id": id})),
    )
    .await
}

const TEN_MINUTES: i64 = 10 * 60 + 1;
const DAY: i64 = 86_400;

async fn paid_and_returned(taken: &mut Taken) {
    let mut s = Shop::new("paid_and_returned", taken).await;
    s.buy("buy", None).await;
    let id = s.checkout();
    s.pay(&id);
    // From the provider's page the browser's load is another site's. Held
    // to that, the buy page takes no session; the return page needs none
    // and goes on from here.
    let direct = format!("/settings/buy?purchase={id}");
    let back = format!("/_clax/buy/return?purchase={id}");
    let come_back = async |s: &mut Shop<'_>| {
        let from = s.at();
        let (status, page) = s.owner.load(&back, "cross-site").await;
        assert_eq!(status, 200);
        assert!(page.contains(&format!("location.replace(\"{direct}\")")));
        s.step(from, "come back", "200 to /settings/buy?purchase=");
    };
    let from = s.at();
    let (status, _) = s.owner.load(&direct, "cross-site").await;
    s.step(
        from,
        "come back straight to the buy page",
        &status.to_string(),
    );
    come_back(&mut s).await;
    let from = s.at();
    let (status, _) = s.owner.load(&direct, "same-origin").await;
    s.step(from, "open the buy page from here", &status.to_string());
    s.confirm("confirm", &id).await;
    // Every way of telling it again adds nothing.
    come_back(&mut s).await;
    s.confirm("confirm", &id).await;
    let (hooked, event) = (s.owner.clone(), s.event(&id));
    s.hook("webhook", &hooked, &whsec(), &event).await;
    // And another purchase is another.
    s.buy("buy", None).await;
    assert_ne!(s.checkout(), id);
    s.done().await;
}

async fn left_without_paying(taken: &mut Taken) {
    let mut s = Shop::new("left_without_paying", taken).await;
    s.buy("buy", None).await;
    let id = s.checkout();
    let from = s.at();
    let (status, page) = s
        .owner
        .load("/_clax/buy/return?cancelled", "cross-site")
        .await;
    assert_eq!(status, 200);
    assert!(page.contains("location.replace(\"/settings/buy?cancelled\")"));
    s.step(
        from,
        "come back without paying",
        "200 to /settings/buy?cancelled",
    );
    s.confirm("confirm", &id).await;
    let (hooked, event) = (s.owner.clone(), s.event(&id));
    s.hook("webhook, not paid", &hooked, &whsec(), &event).await;
    s.buy("buy", None).await;
    s.buy("buy, no answer", Some(Fault::NoAnswer)).await;
    s.buy("buy, provider says 500", Some(Fault::Status(500)))
        .await;
    assert_eq!((s.checkout(), s.made()), (id.clone(), 1));
    let from = s.at();
    s.later(DAY);
    s.step(from, "a day passes", "nothing");
    s.buy("buy after 10 minutes", None).await;
    assert_eq!(s.made(), 2);
    s.done().await;
}

async fn no_answer_then_the_same_checkout(taken: &mut Taken) {
    for (how, fault) in [
        ("buy, no answer", Fault::NoAnswer),
        ("buy, provider says 429", Fault::Status(429)),
        ("buy, provider says 409", Fault::Status(409)),
    ] {
        let mut s = Shop::new("no_answer_then_the_same_checkout", taken).await;
        s.buy(how, Some(fault)).await;
        s.buy("buy, no answer", Some(Fault::NoAnswer)).await;
        s.buy("buy", None).await;
        assert_eq!((s.made(), s.orders().len()), (1, 1), "{how}");
        s.done().await;
    }
    let mut s = Shop::new("no_answer_then_the_same_checkout", taken).await;
    s.buy("buy, no answer", Some(Fault::NoAnswer)).await;
    s.buy("buy, provider says 500", Some(Fault::Status(500)))
        .await;
    s.done().await;
    let mut s = Shop::new("no_answer_then_the_same_checkout", taken).await;
    s.buy("buy, no answer", Some(Fault::NoAnswer)).await;
    s.later(TEN_MINUTES);
    s.buy("buy after 10 minutes", None).await;
    assert_eq!(s.orders().len(), 2);
    s.done().await;
}

async fn refused_then_another(taken: &mut Taken) {
    for (how, fault) in [
        ("buy, provider says 500", Fault::Status(500)),
        ("buy, answer not a checkout", Fault::Garbled),
        ("buy, live-mode answer", Fault::Live),
    ] {
        let mut s = Shop::new("refused_then_another", taken).await;
        s.buy(how, Some(fault)).await;
        s.buy("buy", None).await;
        assert_eq!(s.orders().len(), 2, "{how}");
        s.done().await;
    }
}

async fn webhook_before_the_return(taken: &mut Taken) {
    let mut s = Shop::new("webhook_before_the_return", taken).await;
    s.buy("buy", None).await;
    let id = s.checkout();
    s.pay(&id);
    let hooked = s.owner.clone();
    let event = s.event(&id);
    let mut other = event.clone();
    other["type"] = "payment_intent.created".into();
    s.hook("webhook, another event", &hooked, &whsec(), &other)
        .await;
    s.hook("webhook, wrongly signed", &hooked, "whsec_other", &event)
        .await;
    let mut none = event.clone();
    none["data"]["object"] = json!({"object": "payment_intent"});
    s.hook("webhook, no session", &hooked, &whsec(), &none)
        .await;
    s.hook("webhook", &hooked, &whsec(), &event).await;
    s.confirm("confirm", &id).await;
    s.hook("webhook", &hooked, &whsec(), &event).await;
    let mut less = event.clone();
    less["data"]["object"]["amount_total"] = 1.into();
    s.hook("webhook, other amount", &hooked, &whsec(), &less)
        .await;
    s.done().await;
}

async fn never_returned(taken: &mut Taken) {
    let mut s = Shop::new("never_returned", taken).await;
    s.buy("buy", None).await;
    let id = s.checkout();
    s.pay(&id);
    let (unhooked, event) = (s.unhooked.clone(), s.event(&id));
    s.hook("webhook, none set up", &unhooked, &whsec(), &event)
        .await;
    s.buy("buy", None).await;
    assert_eq!((s.checkout(), s.made()), (id.clone(), 1));
    let from = s.at();
    s.later(DAY);
    s.step(from, "a day passes", "nothing");
    // Asked again later, it is another checkout: both could be paid.
    s.buy("buy after 10 minutes", None).await;
    assert_eq!(s.made(), 2);
    // Coming back, however late, still adds it. The newest order is open.
    let mut last = s.orders();
    assert_eq!(last.pop().unwrap().1, "open");
    let from = s.at();
    let r = confirm(&s.owner, &id).await;
    assert_eq!((r.0, &r.1["recorded"]), (200, &json!(true)));
    assert_eq!(s.at(), "at_stripe");
    s.taken.took(
        s.by,
        from,
        "confirm, after buying again",
        "200 recorded",
        "at_stripe",
    );
    s.done().await;
}

async fn not_what_was_ordered(taken: &mut Taken) {
    let mut s = Shop::new("not_what_was_ordered", taken).await;
    s.buy("buy", None).await;
    let id = s.checkout();
    s.pay(&id);
    let from = s.at();
    let r = confirm(&s.owner.signed_out(), &id).await;
    s.step(from, "confirm, signed out", &told(&r));
    s.confirm_changed("confirm, made for another person", &id, |v| {
        v["client_reference_id"] = "u_another".into();
    })
    .await;
    s.confirm("confirm, unknown checkout", "cs_test_unknown")
        .await;
    s.confirm_changed("confirm, of no order here", &id, |v| {
        v["metadata"]["order"] = "ord_none".into();
    })
    .await;
    s.confirm_changed("confirm, other amount", &id, |v| {
        v["amount_total"] = 1.into()
    })
    .await;
    s.confirm_changed("confirm, other currency", &id, |v| {
        v["currency"] = "eur".into()
    })
    .await;
    s.confirm_changed("confirm, other credits", &id, |v| {
        v["metadata"]["credits_milli"] = "9000000".into();
    })
    .await;
    s.confirm_changed("confirm, no amount told", &id, |v| {
        v["amount_total"] = Value::Null
    })
    .await;
    for (how, fault) in [
        ("confirm, live-mode answer", Fault::Live),
        ("confirm, answer not a checkout", Fault::Garbled),
        ("confirm, no answer", Fault::NoAnswer),
        ("confirm, provider says 429", Fault::Status(429)),
        ("confirm, provider says 500", Fault::Status(500)),
    ] {
        s.http.0.lock().unwrap().next = Some(fault);
        s.confirm(how, &id).await;
    }
    s.confirm("confirm", &id).await;
    s.done().await;
}

#[tokio::test]
async fn every_step_of_a_purchase() {
    let mut taken = Taken::default();
    paid_and_returned(&mut taken).await;
    left_without_paying(&mut taken).await;
    no_answer_then_the_same_checkout(&mut taken).await;
    refused_then_another(&mut taken).await;
    webhook_before_the_return(&mut taken).await;
    never_returned(&mut taken).await;
    not_what_was_ordered(&mut taken).await;
    known_gap_a_the_provider_changed(&mut taken).await;
    check("journey", &taken);
}

// Who may buy.

#[tokio::test]
async fn who_may_buy() {
    const BY: &str = "who_may_buy";
    let mut taken = Taken::default();
    let home = tempfile::tempdir().unwrap();
    let mut c = cfg(home.path(), clax_testkit::web_ui(), false);
    c.require_credential = false;
    let core = Core::start(c, &mut |_| {}).await.unwrap();
    let mut state = core.state().clone();
    state
        .store
        .set_flag(&AuditCtx::DAEMON, OWNER, "claxbot", true)
        .unwrap();
    let none = Browser::owner(&state);
    state.bot = Arc::new(Bot {
        payments: Some(stripe().0.provider),
        ..Default::default()
    });
    let owner = Browser::owner(&state);
    let out = owner.signed_out();
    let mut was: Option<&str> = None;
    for (at, who) in [
        ("signed_in_selling", &owner),
        ("signed_in_not_selling", &none),
        ("signed_in_selling", &owner),
        ("signed_out", &out),
        ("signed_in_selling", &owner),
    ] {
        let read = who.api("GET", "/api/me/bot", None).await;
        let now = match (read.0, &read.1["purchase"]["available"]) {
            (200, Value::Bool(true)) => "signed_in_selling",
            (200, Value::Bool(false)) => "signed_in_not_selling",
            (401, _) => "signed_out",
            other => panic!("{other:?}"),
        };
        assert_eq!(now, at);
        if let Some(was) = was {
            let event = match (was, now) {
                (_, "signed_out") => "sign out",
                ("signed_out", _) => "sign in",
                (_, "signed_in_selling") => "selling is turned on",
                _ => "selling is turned off",
            };
            taken.took(BY, was, event, "nothing", now);
        }
        was = Some(now);
        let answer = match now {
            "signed_in_selling" => "200 sells".into(),
            "signed_in_not_selling" => "200 sells nothing".into(),
            _ => told(&read),
        };
        taken.took(BY, now, "read", &answer, now);
        if now != "signed_in_not_selling" {
            let (status, _) = who.load("/settings/buy", "same-origin").await;
            taken.took(BY, now, "open the buy page", &status.to_string(), now);
        }
        if now != "signed_in_selling" {
            let r = who
                .api("POST", "/api/me/bot/purchase", Some(json!({})))
                .await;
            taken.took(BY, now, "buy", &told(&r), now);
            let r = confirm(who, "cs_test_1").await;
            taken.took(BY, now, "confirm", &told(&r), now);
        }
        if now == "signed_out" {
            let (status, _) = who.load("/_clax/buy/return?cancelled", "cross-site").await;
            taken.took(BY, now, "open the return page", &status.to_string(), now);
        }
    }
    check("access", &taken);
    core.stop().await;
}

// The same purchase where the provider pays at once.

#[tokio::test]
async fn every_step_of_an_instant_purchase() {
    const BY: &str = "every_step_of_an_instant_purchase";
    let mut taken = Taken::default();
    let (_home, core, st, clock, mut state) = instance().await;
    state.bot = Arc::new(Bot {
        payments: Some(Arc::new(FakePayments::paying())),
        ..Default::default()
    });
    let owner = Browser::owner(&state);
    let at = |id: &str| match st.order(id).unwrap().map(|o| o.state) {
        None => "nothing",
        Some(OrderState::Open) => "paid_waiting",
        Some(OrderState::Paid) => "added",
        Some(s) => panic!("{s:?}"),
    };
    let had = || st.week_usage_now(OWNER).unwrap().purchased_milli;
    let order = |checkout: &str| checkout.replace("cs_test_fake_", "");
    let buy = async || {
        clock.advance(1);
        let r = owner
            .api("POST", "/api/me/bot/purchase", Some(json!({})))
            .await;
        let id = r.1["id"].as_str().unwrap().to_string();
        // There is no provider's page: they are sent straight back.
        let url = r.1["url"].as_str().unwrap().to_string();
        assert!(url.ends_with(&format!("/_clax/buy/return?purchase={id}")));
        (told(&r), id)
    };
    let (answer, id) = buy().await;
    taken.took(BY, "nothing", "buy", &answer, at(&order(&id)));
    let (answer, same) = buy().await;
    assert_eq!(same, id);
    taken.took(BY, "paid_waiting", "buy", &answer, at(&order(&id)));
    let back = format!("/_clax/buy/return?purchase={id}");
    let (status, page) = owner.load(&back, "cross-site").await;
    assert!(page.contains(&format!(
        "location.replace(\"/settings/buy?purchase={id}\")"
    )));
    let to = at(&order(&id));
    taken.took(BY, "paid_waiting", "come back", &status.to_string(), to);
    let direct = format!("/settings/buy?purchase={id}");
    let (status, _) = owner.load(&direct, "cross-site").await;
    let how = "come back straight to the buy page";
    taken.took(
        BY,
        "paid_waiting",
        how,
        &status.to_string(),
        at(&order(&id)),
    );
    let r = confirm(&owner, "cs_test_unknown").await;
    let to = at(&order(&id));
    taken.took(
        BY,
        "paid_waiting",
        "confirm, unknown checkout",
        &told(&r),
        to,
    );
    clock.advance(DAY);
    taken.took(
        BY,
        "paid_waiting",
        "a day passes",
        "nothing",
        at(&order(&id)),
    );
    assert_eq!(had(), 0);
    for (from, now) in [("paid_waiting", true), ("added", false)] {
        assert_eq!(at(&order(&id)), from);
        let r = confirm(&owner, &id).await;
        assert_eq!((r.0, r.1["recorded"].as_bool()), (200, Some(now)));
        assert_eq!(had(), PACK);
        let answer = if now {
            "200 recorded"
        } else {
            "200 already recorded"
        };
        taken.took(BY, from, "confirm", answer, at(&order(&id)));
    }
    let (status, _) = owner.load(&back, "cross-site").await;
    taken.took(
        BY,
        "added",
        "come back",
        &status.to_string(),
        at(&order(&id)),
    );
    let (answer, next) = buy().await;
    assert_ne!(next, id);
    assert_eq!(had(), PACK);
    taken.took(BY, "added", "buy", &answer, at(&order(&next)));
    check("instant", &taken);
    core.stop().await;
}

// What must not happen to an order.

#[test]
fn every_illegal_change_of_an_order() {
    const SQL: [(&str, &str); 15] = [
        ("change the ID", "UPDATE credit_orders SET id = 'ord_x'"),
        (
            "change the person",
            "UPDATE credit_orders SET person = 'u_x'",
        ),
        (
            "change the provider",
            "UPDATE credit_orders SET provider = 'x'",
        ),
        (
            "change the credits",
            "UPDATE credit_orders SET credits_milli = 1",
        ),
        (
            "change the amount",
            "UPDATE credit_orders SET amount_minor = 1",
        ),
        (
            "change the currency",
            "UPDATE credit_orders SET currency = 'eur'",
        ),
        ("change the label", "UPDATE credit_orders SET label = 'x'"),
        ("change the time", "UPDATE credit_orders SET at = 'x'"),
        (
            "change the checkout",
            "UPDATE credit_orders SET provider_ref = 'cs_2'",
        ),
        ("remove it", "DELETE FROM credit_orders"),
        (
            "make it again",
            "INSERT INTO credit_orders SELECT * FROM credit_orders",
        ),
        (
            "write a state there is none of",
            "UPDATE credit_orders SET state = 'expired'",
        ),
        ("write new", "UPDATE credit_orders SET state = 'new'"),
        (
            "write refused",
            "UPDATE credit_orders SET state = 'refused'",
        ),
        (
            "write open with no checkout",
            "UPDATE credit_orders SET state = 'open', provider_ref = NULL",
        ),
    ];
    const PAID: [&str; 3] = [
        "paid, of another provider",
        "paid, for another person",
        "paid, under another checkout",
    ];
    let mut got: BTreeSet<String> = BTreeSet::new();
    for from in ORDER_STATES {
        let attempts = SQL.iter().map(|a| a.0).chain(PAID);
        for attempt in attempts {
            // It is that already, or any checkout is its own.
            if attempt == format!("write {from}")
                || ((attempt == PAID[2] || attempt == "change the checkout")
                    && matches!(*from, "new" | "refused"))
            {
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let home = Home::at(dir.path().join("ax"));
            let st =
                Store::open_with_clock(&home, Arc::new(ManualClock::at("2026-12-03T10:00:00Z")))
                    .unwrap();
            let id = st.order_for(terms(OWNER)).unwrap().id;
            match *from {
                "open" => st.order_opened(&id, "cs_1").unwrap(),
                "refused" => st.order_refused(&id).unwrap(),
                "paid" => assert!(
                    st.record_paid_order(&AuditCtx::DAEMON, &id, paid("cs_1", 1_000))
                        .unwrap()
                ),
                _ => {}
            }
            let c = rusqlite::Connection::open(home.db_path()).unwrap();
            let row = || {
                c.query_row("SELECT * FROM credit_orders", [], |r| {
                    (0..10)
                        .map(|i| r.get::<_, rusqlite::types::Value>(i))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap()
            };
            let was = row();
            let answer = if let Some((_, sql)) = SQL.iter().find(|a| a.0 == attempt) {
                match c.execute(sql, []) {
                    Ok(n) => {
                        assert_eq!(n, 1);
                        "not refused".to_string()
                    }
                    Err(e) => {
                        let e = e.to_string();
                        e.split(':').next().unwrap().to_string()
                    }
                }
            } else {
                let mut p = paid("cs_1", 1_000);
                match attempt {
                    "paid, of another provider" => p.provider = "fake",
                    "paid, for another person" => p.person = "u_another",
                    _ => p.provider_ref = "cs_2",
                }
                said(
                    st.record_paid_order(&AuditCtx::DAEMON, &id, p),
                    |_| "not refused",
                )
            };
            assert_eq!(answer == "not refused", row() != was, "{from}: {attempt}");
            got.insert(format!("{attempt} | {answer} | {from}"));
        }
    }
    let all = declared();
    let mut want: BTreeSet<String> = BTreeSet::new();
    for line in all["order"]["illegal"].as_array().unwrap() {
        let parts: Vec<&str> = line.as_str().unwrap().split(" | ").collect();
        let [attempt, answer, from] = parts[..] else {
            panic!("an illegal change is three parts: {line}");
        };
        for s in from.split(", ") {
            assert!(want.insert(format!("{attempt} | {answer} | {s}")), "{line}");
        }
    }
    assert_eq!(got, want);
}

// The known gaps: a step here that should not be as it is. Each is a
// declared step some test takes, so mending one fails its test until the
// declaration says so.

/// Every ID of a flow's steps is one declared step, as the tests take it.
#[test]
fn every_flow_id_is_a_declared_step() {
    let all = declared();
    for flow in ["hosted", "instant"] {
        let mut seen = BTreeSet::new();
        for (id, step) in all["flows"][flow].as_object().unwrap() {
            let step = step.as_str().unwrap();
            assert!(seen.insert(step), "{flow}: {id} is another's step");
            let (machine, step) = step.split_once(": ").unwrap();
            let edges = all[machine]["edges"].as_array().unwrap();
            let n = edges
                .iter()
                .filter(|e| e.as_str().unwrap().starts_with(&format!("{step} | ")))
                .count();
            assert_eq!(n, 1, "{flow} {id}: {step}");
        }
    }
}

#[test]
fn every_known_gap_is_a_declared_step() {
    let all = declared();
    let gaps = all["known_gaps"].as_object().unwrap();
    assert_eq!(gaps.keys().collect::<Vec<_>>(), ["a", "b", "c"]);
    for (gap, g) in gaps {
        let steps = g["steps"].as_array().unwrap();
        assert!(!steps.is_empty());
        for step in steps {
            let (machine, step) = step.as_str().unwrap().split_once(": ").unwrap();
            let m = &all[machine];
            let mut edges = m["edges"].as_array().unwrap().iter();
            let mut illegal = m["illegal"].as_array().into_iter().flatten();
            let is = |e: &Value| {
                let e = e.as_str().unwrap();
                e == step || e.starts_with(&format!("{step} | "))
            };
            assert!(edges.any(is) || illegal.any(is), "{gap}: {machine}: {step}");
        }
    }
}

/// Gap a: confirm asks the provider the instance sells with now, not the
/// order's.
async fn known_gap_a_the_provider_changed(taken: &mut Taken) {
    let mut s = Shop::new("known_gap_a_the_provider_changed", taken).await;
    s.buy("buy", None).await;
    let id = s.checkout();
    s.pay(&id);
    let owner = s.owner.clone();
    for (how, payments) in [
        (
            "confirm, another provider sells now",
            Some(Arc::new(FakePayments::new()) as Payments),
        ),
        ("confirm, nothing is sold now", None),
    ] {
        let mut state = s.state.clone();
        state.bot = Arc::new(Bot {
            payments,
            ..Default::default()
        });
        s.owner = Browser::owner(&state);
        s.confirm(how, &id).await;
    }
    // The payment is not lost: put back, it is added.
    s.owner = owner;
    s.confirm("confirm", &id).await;
    s.done().await;
}
