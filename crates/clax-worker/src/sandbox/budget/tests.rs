//! The budget's rule natively, over a fake loader: scripts that admit
//! themselves as [`LoaderSandbox`](super::super::LoaderSandbox) does and
//! start their library service inside their host call, driven by hand by
//! an executor that polls every run in turn.

use super::*;
use std::cell::Cell;
use std::rc::Rc;

type Run<T> = Pin<Box<dyn Future<Output = T>>>;

/// The load of a script that may start a library service (`serves`), of
/// one person whose share no test before the per-person ones reaches.
fn solo(serves: bool) -> Ask<'static> {
    Ask {
        room: room(serves, false),
        person: Some("solo"),
        share: u32::MAX,
    }
}

/// The load of a script of `person` reserving `room` slots, under the
/// share one run at a time gives ([`share`] of 1).
fn of(person: &'static str, room: u32) -> Ask<'static> {
    Ask {
        room,
        person: Some(person),
        share: share(1),
    }
}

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

/// A fake script: admitted as a load of `budget` that may start a
/// library service (`serves`); its isolate held across a few turns, and
/// its one host call starts a service inside it when `service`, as its
/// first library call does, which holds its own isolate across a few
/// turns. How many loads it made, itself included.
fn fake_run(
    budget: Budget,
    serves: bool,
    service: bool,
    cancel: CancelToken,
    seen: Rc<Seen>,
) -> Run<Result<u8, Refused>> {
    Box::pin(async move {
        let admitted = admit(&budget, solo(serves), &cancel).await?;
        seen.loaded.set(seen.loaded.get() + 1);
        seen.peak.set(seen.peak.get().max(seen.loaded.get()));
        let mut loads = 1;
        for _ in 0..YIELDS {
            YieldNow(false).await;
        }
        let ended = if service {
            let host = fake_run(budget.clone(), false, false, cancel.clone(), seen.clone());
            admitted.within(host).await.map(|d| loads += d)
        } else {
            Ok(())
        };
        seen.loaded.set(seen.loaded.get() - 1);
        ended.map(|()| loads)
    })
}

#[test]
fn scripts_past_the_budget_wait_and_every_service_loads() {
    // Seven scripts, each with its service, on ten slots: five fit at
    // once; the rest wait, and every service loads.
    let budget = Budget::new(10);
    let seen = Rc::new(Seen::default());
    let runs: Vec<_> = (0..7)
        .map(|_| fake_run(budget.clone(), true, true, CancelToken::new(), seen.clone()))
        .collect();
    let out = drive(runs).expect("no run is left waiting");
    assert_eq!(out, vec![Ok(2); 7]);
    let usage = budget.usage();
    assert_eq!(usage.peak_reserved, 10);
    assert_eq!(usage.peak_in_flight, 10);
    assert_eq!(seen.peak.get(), 10);
    assert_eq!(usage.waited, 2);
    assert_eq!(
        (usage.reserved, usage.in_flight, usage.waiting),
        (0, 0, 0),
        "everything returned"
    );
}

#[test]
fn a_script_and_its_service_take_two_slots() {
    let budget = Budget::new(2);
    let seen = Rc::new(Seen::default());
    let out = drive(vec![fake_run(
        budget.clone(),
        true,
        true,
        CancelToken::new(),
        seen,
    )]);
    assert_eq!(out, Some(vec![Ok(2)]));
    assert_eq!(budget.usage().peak_in_flight, 2);
}

#[test]
fn loads_wait_first_come_first_served_and_a_small_one_does_not_pass_a_large_one() {
    let budget = Budget::new(3);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let mut a = Box::pin(admit(&budget, solo(true), &cancel));
    let Poll::Ready(Ok(a_room)) = a.as_mut().poll(&mut cx) else {
        panic!("the first load fits");
    };
    // Two slots are wanted, one free: it waits.
    let mut b = Box::pin(admit(&budget, solo(true), &cancel));
    assert!(b.as_mut().poll(&mut cx).is_pending());
    // One slot would fit, but it came later: it waits behind the first.
    let mut c = Box::pin(admit(&budget, solo(false), &cancel));
    assert!(c.as_mut().poll(&mut cx).is_pending());
    assert_eq!(budget.usage().waiting, 2);
    drop(a_room);
    let Poll::Ready(Ok(b_room)) = b.as_mut().poll(&mut cx) else {
        panic!("the first waiter is granted");
    };
    let Poll::Ready(Ok(_c_room)) = c.as_mut().poll(&mut cx) else {
        panic!("then the second, which fits beside it");
    };
    assert_eq!(budget.usage().reserved, 3);
    drop(b_room);
    assert_eq!(budget.usage().reserved, 1);
}

#[test]
fn a_run_cancelled_while_it_waits_gives_up_its_place() {
    let budget = Budget::new(2);
    let mut cx = Context::from_waker(Waker::noop());
    let held = CancelToken::new();
    let mut a = Box::pin(admit(&budget, solo(true), &held));
    let Poll::Ready(Ok(room)) = a.as_mut().poll(&mut cx) else {
        panic!("the first load fits");
    };
    let cancel = CancelToken::new();
    let mut waiting = Box::pin(admit(&budget, solo(true), &cancel));
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    let later = CancelToken::new();
    let mut after = Box::pin(admit(&budget, solo(false), &later));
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
    let mut never = Box::pin(admit(&budget, solo(false), &gone));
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
    let mut a = Box::pin(admit(&budget, solo(true), &cancel));
    let Poll::Ready(Ok(room)) = a.as_mut().poll(&mut cx) else {
        panic!("the first load fits");
    };
    let mut b = Box::pin(admit(&budget, solo(true), &cancel));
    assert!(b.as_mut().poll(&mut cx).is_pending());
    let mut c = Box::pin(admit(&budget, solo(true), &cancel));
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
fn a_script_that_ends_while_its_service_runs_returns_its_whole_room() {
    // The script ends (a trap, an error, a cancel: its future is dropped)
    // while its service is in flight.
    let budget = Budget::new(2);
    let seen = Rc::new(Seen::default());
    let mut run = fake_run(budget.clone(), true, true, CancelToken::new(), seen.clone());
    let mut cx = Context::from_waker(Waker::noop());
    while seen.loaded.get() < 2 {
        assert!(run.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(budget.usage().in_flight, 2);
    let next = CancelToken::new();
    let mut waiting = Box::pin(admit(&budget, solo(true), &next));
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    drop(run);
    let usage = budget.usage();
    assert_eq!((usage.in_flight, usage.waiting), (1, 0), "{usage:?}");
    assert!(matches!(waiting.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
}

#[test]
fn a_service_of_a_script_that_reserved_none_is_refused_at_once() {
    let budget = Budget::new(10);
    let out = drive(vec![fake_run(
        budget.clone(),
        false,
        true,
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
    let budget = Budget::new(1);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let mut a = Box::pin(admit(&budget, solo(true), &cancel));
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
    let mut a = Box::pin(admit(&budget, solo(true), &cancel));
    let Poll::Ready(Ok(outer)) = a.as_mut().poll(&mut cx) else {
        panic!("fits");
    };
    assert!(!outer.is_nested());
    let mut inside = outer.within(Box::pin(admit(&budget, solo(false), &cancel)));
    let Poll::Ready(Ok(nested)) = Pin::new(&mut inside).poll(&mut cx) else {
        panic!("a slot of the chain");
    };
    assert!(nested.is_nested());
    // Outside the host call the chain is no longer current.
    let mut beside = Box::pin(admit(&budget, solo(false), &cancel));
    let Poll::Ready(Ok(beside)) = beside.as_mut().poll(&mut cx) else {
        panic!("fits");
    };
    assert!(!beside.is_nested());
    assert_eq!(budget.usage().reserved, 3);
}

/// A script whose service is not loaded within its chain: each load is an
/// outermost one, taking a slot as it comes.
fn unchained_run(budget: Budget, service: bool, cancel: CancelToken) -> Run<Result<u8, Refused>> {
    Box::pin(async move {
        let _admitted = admit(&budget, solo(false), &cancel).await?;
        YieldNow(false).await;
        if service {
            unchained_run(budget.clone(), false, cancel.clone()).await?;
        }
        Ok(1)
    })
}

#[test]
fn loads_that_take_a_slot_as_they_come_deadlock_where_chains_do_not() {
    // The hazard the rule removes: two scripts each take one of two slots,
    // then each waits on a service that can never load.
    let budget = Budget::new(2);
    let runs = (0..2)
        .map(|_| unchained_run(budget.clone(), true, CancelToken::new()))
        .collect();
    assert!(drive(runs).is_none(), "every run waits on another");
    // The same scripts as chains finish, one after the other.
    let budget = Budget::new(2);
    let seen = Rc::new(Seen::default());
    let runs = (0..2)
        .map(|_| fake_run(budget.clone(), true, true, CancelToken::new(), seen.clone()))
        .collect();
    assert_eq!(drive(runs), Some(vec![Ok(2), Ok(2)]));
}

/// Polls `admit` once: the admission when it is granted at once.
fn now(budget: &Budget, ask: Ask<'static>, cancel: &CancelToken) -> Option<Admission> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut a = Box::pin(admit(budget, ask, cancel));
    match a.as_mut().poll(&mut cx) {
        Poll::Ready(Ok(admitted)) => Some(admitted),
        Poll::Ready(Err(e)) => panic!("refused: {e:?}"),
        Poll::Pending => None,
    }
}

#[test]
fn a_share_is_one_run_at_a_time_of_the_largest_room_each() {
    assert_eq!(LARGEST_ROOM, room(true, true));
    assert_eq!(
        (room(false, false), room(true, false), room(false, true)),
        (1, 2, 2)
    );
    assert_eq!(share(1), 3);
    assert_eq!(share(4), 12);
    // The setting is at least 1: a share is never smaller than a room.
    assert_eq!(share(0), LARGEST_ROOM);
}

#[test]
fn a_person_at_their_share_does_not_delay_another() {
    let budget = Budget::new(10);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    // A holds their whole share: one publishing script with its service.
    let a_first = now(&budget, of("a", room(true, true)), &cancel).expect("fits");
    // A's next load waits on A's own share, with room free beside it.
    let mut a_next = Box::pin(admit(&budget, of("a", 1), &cancel));
    assert!(a_next.as_mut().poll(&mut cx).is_pending());
    // B, later, is not held behind it.
    let b = now(&budget, of("b", room(true, false)), &cancel).expect("b is not delayed");
    assert_eq!(budget.usage().reserved, 5);
    assert_eq!(budget.usage().waiting, 1);
    drop(b);
    assert!(
        a_next.as_mut().poll(&mut cx).is_pending(),
        "B's room is not A's"
    );
    drop(a_first);
    assert!(matches!(a_next.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
}

#[test]
fn a_person_at_their_share_is_granted_once_their_own_chain_ends_and_is_not_passed() {
    let budget = Budget::new(4);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let a_first = now(&budget, of("a", 2), &cancel).expect("fits");
    // A wants 3 more: past A's share of 3.
    let mut a_next = Box::pin(admit(&budget, of("a", 3), &cancel));
    assert!(a_next.as_mut().poll(&mut cx).is_pending());
    // B takes the two slots left, passing A's waiter, held by its share.
    let b = now(&budget, of("b", 2), &cancel).expect("b passes a waiter held by its share");
    // A's chain ends: A's waiter is within A's share now, but two of the
    // room's four are B's; it waits on the room, and so does every load
    // after it.
    drop(a_first);
    assert!(a_next.as_mut().poll(&mut cx).is_pending());
    let mut c = Box::pin(admit(&budget, of("c", 1), &cancel));
    assert!(
        c.as_mut().poll(&mut cx).is_pending(),
        "nothing passes a waiter held by the room"
    );
    // A's own later load does not pass it either.
    let mut a_after = Box::pin(admit(&budget, of("a", 1), &cancel));
    assert!(a_after.as_mut().poll(&mut cx).is_pending());
    drop(b);
    let Poll::Ready(Ok(_a_next)) = a_next.as_mut().poll(&mut cx) else {
        panic!("A's waiter is granted first");
    };
    let Poll::Ready(Ok(_c)) = c.as_mut().poll(&mut cx) else {
        panic!("then C");
    };
    // A holds their share again: A's later load waits on it.
    assert!(a_after.as_mut().poll(&mut cx).is_pending());
    assert_eq!(budget.usage().reserved, 4);
}

#[test]
fn people_under_their_share_are_still_served_first_come_first_served() {
    let budget = Budget::new(4);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let a = now(&budget, of("a", 3), &cancel).expect("fits");
    // B wants 2, one is free: B waits on the room.
    let mut b = Box::pin(admit(&budget, of("b", 2), &cancel));
    assert!(b.as_mut().poll(&mut cx).is_pending());
    // C would fit in the one free slot, but came later.
    let mut c = Box::pin(admit(&budget, of("c", 1), &cancel));
    assert!(c.as_mut().poll(&mut cx).is_pending());
    drop(a);
    let Poll::Ready(Ok(_b)) = b.as_mut().poll(&mut cx) else {
        panic!("B first");
    };
    let Poll::Ready(Ok(_c)) = c.as_mut().poll(&mut cx) else {
        panic!("then C beside it");
    };
    assert_eq!(budget.usage().reserved, 3);
}

#[test]
fn unattributed_loads_draw_on_one_share_of_their_own() {
    let budget = Budget::new(10);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let unattributed = |room| Ask {
        room,
        person: None,
        share: share(1),
    };
    let first = now(&budget, unattributed(3), &cancel).expect("fits");
    let mut next = Box::pin(admit(&budget, unattributed(1), &cancel));
    assert!(next.as_mut().poll(&mut cx).is_pending());
    // A person's load is not theirs.
    let _a = now(&budget, of("a", 1), &cancel).expect("a person has a share of their own");
    drop(first);
    assert!(matches!(next.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
}

#[test]
fn a_room_larger_than_its_share_is_refused_at_once() {
    let budget = Budget::new(10);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let mut a = Box::pin(admit(
        &budget,
        Ask {
            room: 3,
            person: Some("a"),
            share: 2,
        },
        &cancel,
    ));
    assert!(matches!(
        a.as_mut().poll(&mut cx),
        Poll::Ready(Err(Refused::Unavailable(_)))
    ));
    assert_eq!(budget.usage().waiting, 0);
}

#[test]
fn a_publish_case_inside_a_publishing_scripts_chain_is_admitted() {
    // A script that may publish and serve: its service is in flight when
    // a host call (draft.publish) runs a pack's case, a service load of
    // its own, nested in the script's chain.
    let budget = Budget::new(10);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    let script = now(&budget, of("a", room(true, true)), &cancel).expect("fits");
    let mut service = script.within(Box::pin(admit(&budget, of("a", 1), &cancel)));
    let Poll::Ready(Ok(service)) = Pin::new(&mut service).poll(&mut cx) else {
        panic!("the script's library service takes its slot");
    };
    let mut case = script.within(Box::pin(admit(&budget, of("a", 1), &cancel)));
    let Poll::Ready(Ok(case)) = Pin::new(&mut case).poll(&mut cx) else {
        panic!("the publish's case takes the third slot");
    };
    assert!(case.is_nested());
    assert_eq!(budget.usage().in_flight, 3);
    // A second case at once has no room: a suite's cases run one by one.
    let mut more = script.within(Box::pin(admit(&budget, of("a", 1), &cancel)));
    assert!(matches!(
        Pin::new(&mut more).poll(&mut cx),
        Poll::Ready(Err(Refused::Unavailable(_)))
    ));
    drop(case);
    let mut next = script.within(Box::pin(admit(&budget, of("a", 1), &cancel)));
    assert!(matches!(
        Pin::new(&mut next).poll(&mut cx),
        Poll::Ready(Ok(_))
    ));
    drop(next);
    drop(service);
    drop(script);
    // A script that may not publish has no room for the case.
    let plain = now(&budget, of("a", room(true, false)), &cancel).expect("fits");
    let mut service = plain.within(Box::pin(admit(&budget, of("a", 1), &cancel)));
    let Poll::Ready(Ok(_service)) = Pin::new(&mut service).poll(&mut cx) else {
        panic!("the service takes its slot");
    };
    let mut case = plain.within(Box::pin(admit(&budget, of("a", 1), &cancel)));
    assert!(matches!(
        Pin::new(&mut case).poll(&mut cx),
        Poll::Ready(Err(Refused::Unavailable(_)))
    ));
}

/// A publishing script of `person`'s whose service is in flight when its
/// host call runs a publish's case nested in its chain: three loads.
fn publishing_run(budget: Budget, person: &'static str) -> Run<Result<u8, Refused>> {
    Box::pin(async move {
        let cancel = CancelToken::new();
        let admitted = admit(&budget, of(person, room(true, true)), &cancel).await?;
        for _ in 0..YIELDS {
            YieldNow(false).await;
        }
        let service = admitted
            .within(Box::pin(admit(&budget, of(person, 1), &cancel)))
            .await?;
        let case = fake_run(
            budget.clone(),
            false,
            false,
            cancel.clone(),
            Rc::new(Seen::default()),
        );
        let loads = admitted.within(case).await?;
        drop(service);
        Ok(2 + loads)
    })
}

#[test]
fn several_peoples_publishing_scripts_at_their_shares_all_finish() {
    // Four people, two scripts each that publish and serve, on ten slots:
    // each person's second waits on their own share, and none is left
    // waiting.
    let budget = Budget::new(10);
    let runs: Vec<_> = ["a", "a", "b", "b", "c", "c", "d", "d"]
        .into_iter()
        .map(|p| publishing_run(budget.clone(), p))
        .collect();
    let out = drive(runs).expect("no run is left waiting");
    assert_eq!(out, vec![Ok(3); 8]);
    let usage = budget.usage();
    assert_eq!(usage.peak_reserved, 9);
    assert_eq!((usage.reserved, usage.in_flight, usage.waiting), (0, 0, 0));
}

/// Pending while `lock` is held, then ready: a host call waiting on a
/// clax's content lock (`draft.publish`). Waiting takes no turn.
struct LockWait(Rc<Cell<bool>>);

impl Future for LockWait {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.0.get() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

/// A's publishing script, holding A's whole share, whose host call then
/// waits on the clax's content lock; and A's publish through the API,
/// which holds that lock while its one case loads as an outermost load of
/// A's, `at_once` or not: whether the case was decided (its isolate
/// taken) or ended unavailable.
fn own_publish_and_own_run(at_once: bool) -> Vec<Run<Result<bool, Refused>>> {
    let budget = Budget::new(MAX_IN_FLIGHT);
    let lock = Rc::new(Cell::new(false));
    let (b, held) = (budget.clone(), lock.clone());
    let script: Run<Result<bool, Refused>> = Box::pin(async move {
        let cancel = CancelToken::new();
        let admitted = admit(&b, of("a", room(true, true)), &cancel).await?;
        YieldNow(false).await;
        admitted.within(Box::pin(LockWait(held))).await;
        Ok(true)
    });
    let publish: Run<Result<bool, Refused>> = Box::pin(async move {
        let cancel = CancelToken::new();
        lock.set(true);
        let case = if at_once {
            clax_bot_sandbox::at_once(admit(&budget, of("a", 1), &cancel)).await
        } else {
            admit(&budget, of("a", 1), &cancel).await
        };
        lock.set(false);
        match case {
            Ok(_) => Ok(true),
            Err(Refused::Unavailable(_)) => Ok(false),
            Err(e) => Err(e),
        }
    });
    vec![script, publish]
}

#[test]
fn a_person_s_own_publish_and_own_run_wait_on_each_other_only_when_its_case_may_wait() {
    // The case waiting its turn on A's share, which A's run holds, while
    // the run waits on the lock the case's publish holds: a cycle.
    assert_eq!(drive(own_publish_and_own_run(false)), None);
    // At once, the case ends unavailable (undecided), the publish lets go
    // of the lock, and the run finishes.
    assert_eq!(
        drive(own_publish_and_own_run(true)),
        Some(vec![Ok(true), Ok(false)])
    );
}

#[test]
fn a_load_at_once_is_granted_now_or_refused_and_leaves_no_place() {
    let budget = Budget::new(4);
    let mut cx = Context::from_waker(Waker::noop());
    let cancel = CancelToken::new();
    // Within its share and the free room: granted on its first poll.
    let mut a = Box::pin(clax_bot_sandbox::at_once(admit(
        &budget,
        of("a", 1),
        &cancel,
    )));
    let Poll::Ready(Ok(a)) = a.as_mut().poll(&mut cx) else {
        panic!("granted at once");
    };
    assert!(!a.is_nested());
    // B holds the rest of the room; C, waiting on it, is in line.
    let b = now(&budget, of("b", 3), &cancel).expect("fits");
    let mut c = Box::pin(admit(&budget, of("c", 1), &cancel));
    assert!(c.as_mut().poll(&mut cx).is_pending());
    // Held back by the room: refused at once, and out of line.
    let mut d = Box::pin(clax_bot_sandbox::at_once(admit(
        &budget,
        of("d", 1),
        &cancel,
    )));
    assert!(matches!(
        d.as_mut().poll(&mut cx),
        Poll::Ready(Err(Refused::Unavailable(_)))
    ));
    assert_eq!(budget.usage().waiting, 1, "only C waits");
    // Inside a script's host call it is nested all the same.
    std::mem::drop(b);
    let script = now(&budget, of("e", room(false, true)), &cancel).expect("fits");
    let mut case = script.within(Box::pin(clax_bot_sandbox::at_once(admit(
        &budget,
        of("e", 1),
        &cancel,
    ))));
    let Poll::Ready(Ok(case)) = Pin::new(&mut case).poll(&mut cx) else {
        panic!("nested");
    };
    assert!(case.is_nested());
}
