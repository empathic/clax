//! The budget's rule natively, over a fake loader: runs that admit
//! themselves as [`LoaderSandbox`](super::super::LoaderSandbox) does and
//! start their nested runs inside their host call, driven by hand by an
//! executor that polls every run in turn.

use super::*;
use std::cell::Cell;
use std::rc::Rc;

type Run<T> = Pin<Box<dyn Future<Output = T>>>;

thread_local! {
    /// Turns the fake runs have taken: a run that yields has moved on.
    static TURNS: Cell<u64> = const { Cell::new(0) };
}

/// Polls each unfinished run once per pass, in order, until all are done;
/// `None` when two passes in a row finish no run and no run takes a turn
/// (a deadlock: nothing here waits on anything outside the runs).
fn drive<T>(runs: Vec<Run<T>>) -> Option<Vec<T>> {
    let mut runs: Vec<Option<Run<T>>> = runs.into_iter().map(Some).collect();
    let mut out: Vec<Option<T>> = runs.iter().map(|_| None).collect();
    let mut cx = Context::from_waker(Waker::noop());
    let mut idle = 0;
    while runs.iter().any(Option::is_some) {
        let turns = TURNS.with(Cell::get);
        let mut progressed = false;
        for (i, slot) in runs.iter_mut().enumerate() {
            let Some(run) = slot else { continue };
            match run.as_mut().poll(&mut cx) {
                Poll::Ready(v) => {
                    out[i] = Some(v);
                    *slot = None;
                    progressed = true;
                }
                Poll::Pending => {}
            }
        }
        if progressed || TURNS.with(Cell::get) != turns {
            idle = 0;
        } else {
            idle += 1;
            if idle >= 2 {
                return None;
            }
        }
    }
    out.into_iter().collect()
}

/// How many times a fake run yields while it holds its isolate.
const YIELDS: usize = 3;

/// Pending once, then ready: a run busy across a turn of the loop.
struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            TURNS.with(|t| t.set(t.get() + 1));
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// What the fake runs saw.
#[derive(Default)]
struct Seen {
    /// The most runs loaded at once.
    peak: Cell<u32>,
    loaded: Cell<u32>,
}

/// A fake run: admitted as a load of `budget` that may start runs `nests`
/// deep; its isolate held across a few turns, and its one host call
/// starts a run `below` deep inside it, as a library call does. The
/// depth of the chain it saw, itself included.
fn fake_run(
    budget: Budget,
    nests: u8,
    below: u8,
    cancel: CancelToken,
    seen: Rc<Seen>,
) -> Run<Result<u8, Refused>> {
    Box::pin(async move {
        let admitted = admit(&budget, nests, &cancel).await?;
        seen.loaded.set(seen.loaded.get() + 1);
        seen.peak.set(seen.peak.get().max(seen.loaded.get()));
        let mut depth = 1;
        for _ in 0..YIELDS {
            YieldNow(false).await;
        }
        let ended = if below > 0 {
            let host = fake_run(budget.clone(), 0, below - 1, cancel.clone(), seen.clone());
            admitted.within(host).await.map(|d| depth += d)
        } else {
            Ok(())
        };
        seen.loaded.set(seen.loaded.get() - 1);
        ended.map(|()| depth)
    })
}

#[test]
fn outer_chains_past_the_budget_wait_and_every_nested_load_finishes() {
    // Seven chains of five (a script and four libraries below it) on ten
    // slots: two fit at once; the rest wait, and every nested load starts.
    let budget = Budget::new(10);
    let seen = Rc::new(Seen::default());
    let runs: Vec<_> = (0..7)
        .map(|_| fake_run(budget.clone(), 4, 4, CancelToken::new(), seen.clone()))
        .collect();
    let out = drive(runs).expect("no run is left waiting");
    assert_eq!(out, vec![Ok(5); 7]);
    let usage = budget.usage();
    assert_eq!(usage.peak_reserved, 10);
    assert_eq!(usage.peak_in_flight, 10);
    assert_eq!(seen.peak.get(), 10);
    assert_eq!(usage.waited, 5);
    assert_eq!(
        (usage.reserved, usage.in_flight, usage.waiting),
        (0, 0, 0),
        "everything returned"
    );
}

#[test]
fn a_chain_as_deep_as_the_budget_runs_to_its_end() {
    let budget = Budget::new(MAX_IN_FLIGHT);
    let deepest = u8::try_from(MAX_IN_FLIGHT - 1).unwrap_or(u8::MAX);
    let seen = Rc::new(Seen::default());
    let out = drive(vec![fake_run(
        budget.clone(),
        deepest,
        deepest,
        CancelToken::new(),
        seen,
    )]);
    assert_eq!(out, Some(vec![Ok(deepest + 1)]));
    assert_eq!(budget.usage().peak_in_flight, MAX_IN_FLIGHT);
}

#[test]
fn loads_wait_first_come_first_served_and_a_small_one_does_not_pass_a_large_one() {
    let budget = Budget::new(10);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let mut a = Box::pin(admit(&budget, 7, &cancel));
    let Poll::Ready(Ok(a_room)) = a.as_mut().poll(&mut cx) else {
        panic!("the first load fits");
    };
    // Six slots are wanted, three free: it waits.
    let mut b = Box::pin(admit(&budget, 5, &cancel));
    assert!(b.as_mut().poll(&mut cx).is_pending());
    // One slot would fit, but it came later: it waits behind the first.
    let mut c = Box::pin(admit(&budget, 0, &cancel));
    assert!(c.as_mut().poll(&mut cx).is_pending());
    assert_eq!(budget.usage().waiting, 2);
    drop(a_room);
    let Poll::Ready(Ok(b_room)) = b.as_mut().poll(&mut cx) else {
        panic!("the first waiter is granted");
    };
    let Poll::Ready(Ok(_c_room)) = c.as_mut().poll(&mut cx) else {
        panic!("then the second, which fits beside it");
    };
    assert_eq!(budget.usage().reserved, 7);
    drop(b_room);
    assert_eq!(budget.usage().reserved, 1);
}

#[test]
fn a_run_cancelled_while_it_waits_gives_up_its_place() {
    let budget = Budget::new(5);
    let mut cx = Context::from_waker(Waker::noop());
    let held = CancelToken::new();
    let mut a = Box::pin(admit(&budget, 4, &held));
    let Poll::Ready(Ok(room)) = a.as_mut().poll(&mut cx) else {
        panic!("the first load fits");
    };
    let cancel = CancelToken::new();
    let mut waiting = Box::pin(admit(&budget, 4, &cancel));
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    let later = CancelToken::new();
    let mut after = Box::pin(admit(&budget, 0, &later));
    assert!(after.as_mut().poll(&mut cx).is_pending());
    cancel.cancel();
    assert!(matches!(
        waiting.as_mut().poll(&mut cx),
        Poll::Ready(Err(Refused::Cancelled))
    ));
    drop(waiting);
    assert_eq!(budget.usage().waiting, 1);
    drop(room);
    let Poll::Ready(Ok(_)) = after.as_mut().poll(&mut cx) else {
        panic!("the load behind the cancelled one is granted");
    };
    // A run cancelled before it asks waits for nothing.
    let gone = CancelToken::new();
    gone.cancel();
    let mut never = Box::pin(admit(&budget, 0, &gone));
    assert!(matches!(
        never.as_mut().poll(&mut cx),
        Poll::Ready(Err(Refused::Cancelled))
    ));
}

#[test]
fn a_run_dropped_after_its_room_was_granted_returns_it() {
    let budget = Budget::new(2);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let mut a = Box::pin(admit(&budget, 1, &cancel));
    let Poll::Ready(Ok(room)) = a.as_mut().poll(&mut cx) else {
        panic!("the first load fits");
    };
    let mut b = Box::pin(admit(&budget, 1, &cancel));
    assert!(b.as_mut().poll(&mut cx).is_pending());
    let mut c = Box::pin(admit(&budget, 1, &cancel));
    assert!(c.as_mut().poll(&mut cx).is_pending());
    drop(room);
    // b was granted the room, then ended before it took it.
    assert_eq!(budget.usage().reserved, 2);
    drop(b);
    let Poll::Ready(Ok(c_room)) = c.as_mut().poll(&mut cx) else {
        panic!("the room b gave back goes to c");
    };
    assert_eq!(budget.usage().reserved, 2);
    drop(c_room);
    assert_eq!(
        budget.usage(),
        Usage {
            capacity: 2,
            peak_reserved: 2,
            peak_in_flight: 1,
            waited: 2,
            ..Usage::default()
        }
    );
}

#[test]
fn a_chain_that_ends_midway_returns_its_whole_room() {
    // The outermost run ends (a trap, an error, a cancel: its future is
    // dropped) while two runs below it are in flight.
    let budget = Budget::new(4);
    let seen = Rc::new(Seen::default());
    let mut run = fake_run(budget.clone(), 3, 3, CancelToken::new(), seen.clone());
    let mut cx = Context::from_waker(Waker::noop());
    while seen.loaded.get() < 3 {
        assert!(run.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(budget.usage().in_flight, 3);
    let next = CancelToken::new();
    let mut waiting = Box::pin(admit(&budget, 3, &next));
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    drop(run);
    let usage = budget.usage();
    assert_eq!((usage.in_flight, usage.waiting), (1, 0), "{usage:?}");
    assert!(matches!(waiting.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
}

#[test]
fn a_nested_load_past_its_chain_room_is_refused_at_once() {
    let budget = Budget::new(10);
    // It declared one run below it, and its host starts two.
    let out = drive(vec![fake_run(
        budget.clone(),
        1,
        2,
        CancelToken::new(),
        Rc::new(Seen::default()),
    )]);
    let Some([Err(Refused::Unavailable(why))]) = out.as_deref() else {
        panic!("{:?}", out.map(|o| o.len()));
    };
    assert!(why.contains("no room"), "{why}");
    let usage = budget.usage();
    assert_eq!((usage.reserved, usage.in_flight), (0, 0));
}

#[test]
fn a_chain_larger_than_the_budget_is_refused_at_once() {
    let budget = Budget::new(3);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let mut a = Box::pin(admit(&budget, 3, &cancel));
    assert!(matches!(
        a.as_mut().poll(&mut cx),
        Poll::Ready(Err(Refused::Unavailable(_)))
    ));
    assert_eq!(budget.usage().waiting, 0);
}

#[test]
fn only_a_load_started_inside_a_host_call_is_nested() {
    let budget = Budget::new(10);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let mut a = Box::pin(admit(&budget, 1, &cancel));
    let Poll::Ready(Ok(outer)) = a.as_mut().poll(&mut cx) else {
        panic!("fits");
    };
    assert!(!outer.is_nested());
    let mut inside = outer.within(Box::pin(admit(&budget, 0, &cancel)));
    let Poll::Ready(Ok(nested)) = Pin::new(&mut inside).poll(&mut cx) else {
        panic!("a slot of the chain");
    };
    assert!(nested.is_nested());
    // Outside the host call the chain is no longer current.
    let mut beside = Box::pin(admit(&budget, 0, &cancel));
    let Poll::Ready(Ok(beside)) = beside.as_mut().poll(&mut cx) else {
        panic!("fits");
    };
    assert!(!beside.is_nested());
    assert_eq!(budget.usage().reserved, 3);
}

/// A run whose nested run is not polled within its chain: each load is an
/// outermost one, taking a slot as it comes.
fn unchained_run(budget: Budget, below: u8, cancel: CancelToken) -> Run<Result<u8, Refused>> {
    Box::pin(async move {
        let _admitted = admit(&budget, 0, &cancel).await?;
        YieldNow(false).await;
        if below > 0 {
            unchained_run(budget.clone(), below - 1, cancel.clone()).await?;
        }
        Ok(1)
    })
}

#[test]
fn loads_that_take_a_slot_as_they_come_deadlock_where_chains_do_not() {
    // The hazard the rule removes: two runs each take one of two slots,
    // then each waits on a nested load that can never start.
    let budget = Budget::new(2);
    let runs = (0..2)
        .map(|_| unchained_run(budget.clone(), 1, CancelToken::new()))
        .collect();
    assert!(drive(runs).is_none(), "every run waits on another");
    // The same runs as chains finish.
    let budget = Budget::new(2);
    let seen = Rc::new(Seen::default());
    let runs = (0..2)
        .map(|_| fake_run(budget.clone(), 1, 1, CancelToken::new(), seen.clone()))
        .collect();
    assert_eq!(drive(runs), Some(vec![Ok(2), Ok(2)]));
}
