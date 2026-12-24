//! What one request cost the instance's object, stage by stage, for the
//! test mode alone ([`Stages`]): with `CLAX_TEST_ROUTES` = `1` each of the
//! instance's answers carries it in [`HEADER`], which `perf-requests.mjs`
//! reads; without it nothing is counted and no answer carries anything of
//! it.
//!
//! The object handles one request at a time, so what one costs, every
//! other waits for. The stages follow one another through
//! `crate::instance`'s `Host::serve`: `body` (the request's body read),
//! `revive`, `route` (the router: the credential, the gate, the handler),
//! `sync` (what the request changed sent to the claxen's own objects),
//! `settle` (every socket sent what it has) and `schedule` (seats and
//! presence kept, the alarm set), after `total`, their sum. A request
//! answered before the first stage ended (a call between objects, a test
//! route) has a total of nothing.
//!
//! Each has its elapsed milliseconds and its [`Work`]: the store jobs it
//! ran, and the database's 4 KiB chunks it read and wrote in
//! `ctx.storage.sql`, with the commits. The work is the request's own: it
//! is counted around each poll of its future ([`Stages::polled`]), so what
//! another request did while this one waited is not in it. A page SQLite's
//! cache held is no chunk read. The counts follow from the data, not from
//! the machine, so they say the same of a deployed object, where a clock
//! read by the code stands still while it runs.

use std::cell::{Cell, RefCell};
use std::ops::{Add, Sub};

/// The test mode's header with a request's cost.
pub(crate) const HEADER: &str = "x-clax-stages";

/// What was asked of the store and of the object's storage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Work {
    /// Jobs run on the store's connection (`clax_store::Store::jobs_run`).
    pub(crate) jobs: u64,
    /// Chunks read from `ctx.storage.sql`.
    pub(crate) reads: u64,
    /// Chunks written to it.
    pub(crate) writes: u64,
    /// Commits handed to it.
    pub(crate) commits: u64,
}

impl Add for Work {
    type Output = Work;
    fn add(self, o: Work) -> Work {
        Work {
            jobs: self.jobs + o.jobs,
            reads: self.reads + o.reads,
            writes: self.writes + o.writes,
            commits: self.commits + o.commits,
        }
    }
}

impl Sub for Work {
    type Output = Work;
    /// Saturating: a server rebuilt meanwhile counts from 0 again.
    fn sub(self, o: Work) -> Work {
        Work {
            jobs: self.jobs.saturating_sub(o.jobs),
            reads: self.reads.saturating_sub(o.reads),
            writes: self.writes.saturating_sub(o.writes),
            commits: self.commits.saturating_sub(o.commits),
        }
    }
}

/// What a stage, or a whole request, cost.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Cost {
    pub(crate) ms: f64,
    pub(crate) work: Work,
}

impl std::fmt::Display for Cost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Work {
            jobs,
            reads,
            writes,
            commits,
        } = self.work;
        write!(
            f,
            "{}ms,jobs:{jobs},reads:{reads},writes:{writes},commits:{commits}",
            self.ms
        )
    }
}

/// The meter over one request's stages (see the module docs).
pub(crate) struct Stages<C: Fn() -> f64, W: Fn() -> Work> {
    /// Whether the test mode is on; else neither `clock` nor `work` is
    /// ever called.
    on: bool,
    /// The time now, in milliseconds.
    clock: C,
    /// The object's work so far, whoever it was for.
    work: W,
    /// When the running stage began.
    since: Cell<f64>,
    /// The object's work as this request's future was last polled, while
    /// it is being polled.
    polling: Cell<Option<Work>>,
    /// The running stage's work in the polls that ended.
    own: Cell<Work>,
    done: RefCell<Vec<(&'static str, Cost)>>,
}

impl<C: Fn() -> f64, W: Fn() -> Work> Stages<C, W> {
    /// Starts the first stage now, when `on`.
    pub(crate) fn start(on: bool, clock: C, work: W) -> Self {
        let now = if on { clock() } else { 0.0 };
        Stages {
            on,
            clock,
            work,
            since: Cell::new(now),
            polling: Cell::new(None),
            own: Cell::default(),
            done: RefCell::default(),
        }
    }

    /// Runs `poll`, one poll of the request's future: the work done in it
    /// is the request's.
    pub(crate) fn polled<T>(&self, poll: impl FnOnce() -> T) -> T {
        if !self.on {
            return poll();
        }
        self.polling.set(Some((self.work)()));
        let out = poll();
        self.own.set(self.own_so_far());
        self.polling.set(None);
        out
    }

    fn own_so_far(&self) -> Work {
        match self.polling.get() {
            Some(from) => self.own.get() + ((self.work)() - from),
            None => self.own.get(),
        }
    }

    /// Ends the running stage, named `name`, and starts the next.
    pub(crate) fn end(&self, name: &'static str) {
        if !self.on {
            return;
        }
        // A clock set back meanwhile makes no stage negative.
        let now = (self.clock)().max(self.since.get());
        let cost = Cost {
            ms: now - self.since.replace(now),
            work: self.own_so_far(),
        };
        self.own.set(Work::default());
        if self.polling.get().is_some() {
            self.polling.set(Some((self.work)()));
        }
        self.done.borrow_mut().push((name, cost));
    }

    /// [`HEADER`]'s value: `total`, then each ended stage, in order
    /// (`total=3ms,jobs:9,reads:0,writes:0,commits:0 body=…`); `None`
    /// outside the test mode.
    pub(crate) fn header(&self) -> Option<String> {
        if !self.on {
            return None;
        }
        let done = self.done.borrow();
        let total = done.iter().fold(Cost::default(), |a, (_, b)| Cost {
            ms: a.ms + b.ms,
            work: a.work + b.work,
        });
        let mut out = format!("total={total}");
        for (name, cost) in done.iter() {
            out.push_str(&format!(" {name}={cost}"));
        }
        Some(out)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn work(jobs: u64, reads: u64) -> Work {
        Work {
            jobs,
            reads,
            ..Work::default()
        }
    }

    #[test]
    fn each_stage_has_its_own_time_and_work_and_total_their_sum() {
        let (now, did) = (Cell::new(1_000.0), Cell::new(work(5, 70)));
        let s = Stages::start(true, || now.get(), || did.get());
        s.polled(|| {
            now.set(1_002.0);
            s.end("body");
            did.set(work(8, 90));
            now.set(1_009.0);
        });
        // Another request's work while this one waits is not this one's.
        did.set(work(108, 9_090));
        s.polled(|| {
            did.set(work(109, 9_091));
            s.end("route");
            // A clock set back makes no stage negative.
            now.set(900.0);
            did.set(work(110, 9_091));
            s.end("schedule");
        });
        assert_eq!(
            s.header().unwrap(),
            "total=9ms,jobs:5,reads:21,writes:0,commits:0 \
             body=2ms,jobs:0,reads:0,writes:0,commits:0 \
             route=7ms,jobs:4,reads:21,writes:0,commits:0 \
             schedule=0ms,jobs:1,reads:0,writes:0,commits:0"
        );
    }

    #[test]
    fn outside_the_test_mode_nothing_is_counted_and_there_is_no_header() {
        let s = Stages::start(false, || panic!("the clock"), || panic!("the work"));
        assert_eq!(s.polled(|| 7), 7);
        s.polled(|| s.end("body"));
        assert_eq!(s.header(), None);
    }
}
