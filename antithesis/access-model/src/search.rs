//! Drives a [`World`]: every schedule up to a depth, breadth first, so the
//! first breach found is a shortest one; and seeded random walks over long
//! schedules.
//!
//! The network's faults are added to every schedule: any message in flight
//! may be delivered (in any order, after any delay the clock's steps give
//! it), and within a [`Budget`] dropped, duplicated, or handled by a
//! receiver that then crashes before it sends; and any object may crash.

use crate::{Action, Msg, To, Violation, World};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashSet, VecDeque};
use std::hash::{Hash, Hasher};

/// How many faults one schedule may hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Budget {
    pub drops: u8,
    pub dups: u8,
    pub crashes: u8,
    pub wipes: u8,
}

/// A breach and the schedule that shows it, from the start state.
#[derive(Clone, Debug)]
pub struct Found {
    pub schedule: Vec<Action>,
    pub violation: Violation,
    /// The breach showed only once the faults stopped (invariant 5).
    pub after_heal: bool,
}

impl std::fmt::Display for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "invariant {}: {}",
            self.violation.invariant, self.violation.what
        )?;
        for (n, a) in self.schedule.iter().enumerate() {
            writeln!(f, "  {:>2}. {a:?}", n + 1)?;
        }
        if self.after_heal {
            writeln!(f, "  then the faults stop (World::heal)")?;
        }
        Ok(())
    }
}

/// What a search covered.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Distinct states reached.
    pub states: usize,
    /// Actions applied, counting those that reached a state already seen.
    pub transitions: usize,
    /// The depth every schedule was explored to.
    pub depth: usize,
    /// False if `max_states` stopped the search early.
    pub complete: bool,
    pub found: Option<Found>,
}

fn key(w: &World, b: &Budget) -> u64 {
    let mut h = DefaultHasher::new();
    w.hash(&mut h);
    b.hash(&mut h);
    h.finish()
}

/// Every move from `w`: the alphabet's actions and the network's.
pub fn moves(w: &World, alphabet: &[Action], budget: Budget) -> Vec<(Action, Budget)> {
    let mut out = Vec::new();
    for a in alphabet {
        if let Action::WipeApp { .. } = a {
            if budget.wipes > 0 {
                out.push((
                    *a,
                    Budget {
                        wipes: budget.wipes - 1,
                        ..budget
                    },
                ));
            }
        } else {
            out.push((*a, budget));
        }
    }
    let mut prev: Option<&Msg> = None;
    for (i, m) in w.net.iter().enumerate() {
        if prev == Some(m) {
            continue;
        }
        prev = Some(m);
        let i = i as u8;
        out.push((Action::Deliver { i }, budget));
        if budget.drops > 0 {
            out.push((
                Action::Drop { i },
                Budget {
                    drops: budget.drops - 1,
                    ..budget
                },
            ));
        }
        if budget.dups > 0 {
            out.push((
                Action::Duplicate { i },
                Budget {
                    dups: budget.dups - 1,
                    ..budget
                },
            ));
        }
        if budget.crashes > 0 && !matches!(m.to(), To::Browser(_) | To::Instance) {
            out.push((
                Action::DeliverThenCrash { i },
                Budget {
                    crashes: budget.crashes - 1,
                    ..budget
                },
            ));
        }
    }
    if budget.crashes > 0 {
        for c in 0..w.shells.len() as u8 {
            let b = Budget {
                crashes: budget.crashes - 1,
                ..budget
            };
            out.push((Action::Crash { to: To::Shell(c) }, b));
            out.push((Action::Crash { to: To::App(c) }, b));
        }
    }
    out
}

/// Every schedule of at most `depth` moves from `start`, breadth first.
/// With `heal`, invariant 5 is checked from every state reached.
pub fn bfs(
    start: &World,
    alphabet: &[Action],
    budget: Budget,
    depth: usize,
    max_states: usize,
    heal: bool,
) -> Outcome {
    let mut seen = HashSet::new();
    let mut trail: Vec<(usize, Action)> = Vec::new();
    let mut queue = VecDeque::new();
    seen.insert(key(start, &budget));
    queue.push_back((usize::MAX, start.clone(), budget, 0usize));
    let mut outcome = Outcome {
        states: 1,
        complete: true,
        ..Outcome::default()
    };
    let path = |trail: &Vec<(usize, Action)>, mut at: usize| {
        let mut s = Vec::new();
        while at != usize::MAX {
            s.push(trail[at].1);
            at = trail[at].0;
        }
        s.reverse();
        s
    };
    while let Some((at, w, b, d)) = queue.pop_front() {
        outcome.depth = outcome.depth.max(d);
        if d == depth {
            continue;
        }
        for (a, nb) in moves(&w, alphabet, b) {
            outcome.transitions += 1;
            let mut next = w.clone();
            let r = next.apply(&a);
            trail.push((at, a));
            let here = trail.len() - 1;
            if let Err(violation) = r {
                outcome.found = Some(Found {
                    schedule: path(&trail, here),
                    violation,
                    after_heal: false,
                });
                return outcome;
            }
            if !seen.insert(key(&next, &nb)) {
                trail.pop();
                continue;
            }
            outcome.states += 1;
            if heal && let Err(violation) = next.clone().heal() {
                outcome.found = Some(Found {
                    schedule: path(&trail, here),
                    violation,
                    after_heal: true,
                });
                return outcome;
            }
            if outcome.states >= max_states {
                outcome.complete = false;
                return outcome;
            }
            queue.push_back((here, next, nb, d + 1));
        }
    }
    outcome
}

/// A deterministic generator (splitmix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// One random schedule of `steps` moves from `start`, seeded, then the
/// faults stop and invariant 5 is checked. Faults are drawn about one move
/// in `fault_one_in`; the alphabet's actions about one in three.
pub fn walk(
    start: &World,
    alphabet: &[Action],
    seed: u64,
    steps: usize,
    fault_one_in: usize,
) -> Result<(), Found> {
    let mut rng = Rng::new(seed);
    let mut w = start.clone();
    let mut schedule = Vec::new();
    let unlimited = Budget {
        drops: u8::MAX,
        dups: u8::MAX,
        crashes: u8::MAX,
        wipes: u8::MAX,
    };
    for _ in 0..steps {
        let all = moves(&w, alphabet, unlimited);
        let (faults, calm): (Vec<_>, Vec<_>) = all.into_iter().map(|(a, _)| a).partition(|a| {
            matches!(
                a,
                Action::Drop { .. }
                    | Action::Duplicate { .. }
                    | Action::DeliverThenCrash { .. }
                    | Action::Crash { .. }
                    | Action::WipeApp { .. }
            )
        });
        let (deliveries, chosen): (Vec<_>, Vec<_>) = calm
            .into_iter()
            .partition(|a| matches!(a, Action::Deliver { .. }));
        let a = if !faults.is_empty() && rng.below(fault_one_in) == 0 {
            faults[rng.below(faults.len())]
        } else if !deliveries.is_empty() && rng.below(3) != 0 {
            deliveries[rng.below(deliveries.len())]
        } else {
            chosen[rng.below(chosen.len())]
        };
        schedule.push(a);
        if let Err(violation) = w.apply(&a) {
            return Err(Found {
                schedule,
                violation,
                after_heal: false,
            });
        }
    }
    w.heal().map_err(|violation| Found {
        schedule,
        violation,
        after_heal: true,
    })
}
