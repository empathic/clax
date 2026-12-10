//! The object's budget of dynamic Workers in flight: how [`LoaderSandbox`]
//! starts no load that could leave a script unable to finish.
//!
//! Cloudflare lets one Durable Object have [`MAX_IN_FLIGHT`] dynamic
//! Workers with requests in flight at once. A step's script and the
//! clax's library service its first library call starts are two
//! isolates, the service's loaded from inside the script's host call, which
//! waits for it: a *chain* of at most two loads. Were each load to take a
//! slot as it came, scripts could hold every slot while each waits on a
//! service that can never load.
//!
//! # The rule
//!
//! - An **outermost** load (a script, or a service no script's host call
//!   started: a pack's publish-time case) reserves its chain's whole room
//!   before its isolate is loaded, and takes the first of it: 2 for a
//!   script that may start a library service ([`Script::serves`]), else 1.
//!   When the room is not free it waits its turn: first come, first
//!   served, a later load never passing an earlier one, until the room is
//!   free or its run is cancelled (which gives up its place).
//! - A **nested** load (a service started from inside a host call of a
//!   script in the chain) takes the chain's other slot, at once. A chain
//!   whose room is all in use (a script that reserved none, or a second
//!   service) refuses it at once, as [`ErrorKind::Unavailable`]: it never
//!   waits.
//! - A load returns its slot when it ends, however it ends (a value, an
//!   error, a trap, a cancel, a dropped future, a service closed); the
//!   outermost run returns the chain's whole room.
//!
//! A service's invocations load nothing: one service answers every call
//! of the clax's libraries, a dependency's among them, from its one
//! isolate.
//!
//! # Invariant, and why nothing deadlocks
//!
//! The rooms of the live chains add up to at most the capacity, and each
//! chain has at most its room's slots in use; so the loads in flight are
//! never more than the capacity.
//!
//! No deadlock: a nested load never waits on the budget, so a live chain
//! never waits on it either and runs to its end, bounded by its own limits
//! and its cancellation, then returns its room. A waiting outermost load
//! holds no slot, so nothing waits on it. The loads that wait therefore
//! wait only on live chains, which never wait on them: the wait-for graph
//! has no cycle. Its turn comes: the loads ahead of it are finitely many,
//! and each is granted once the chains ahead of it end, since no room
//! (at most 2) is larger than the capacity (10).
//!
//! # Which chain a load is in
//!
//! A run's host calls are polled [`Admission::within`] its chain: while
//! one is polled, the chain is this thread's current chain, and a load
//! started inside it ([`admit`] is first polled there) is a nested load of
//! that chain. The service a script's library call starts is loaded so,
//! from inside the host call that waits on it, and holds its slot until
//! it is closed (when the script execution ends). A load spawned on a
//! task of its own, or one a host call waits on without polling it, is
//! an outermost load, and a host call must not wait on such a load: it
//! could wait on the room the waiting chain holds.
//!
//! One budget serves the isolate ([`Budget::shared`]): every
//! [`LoaderSandbox`] in it draws on it, so one rebuilt after a wake still
//! counts the runs of the one before. An isolate holding several objects
//! bounds their loads together, under each one's own figure.
//!
//! [`LoaderSandbox`]: super::LoaderSandbox
//! [`Script::serves`]: clax_bot_sandbox::Script::serves
//! [`ErrorKind::Unavailable`]: clax_bot_sandbox::ErrorKind::Unavailable

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

use clax_bot_sandbox::CancelToken;
use futures_util::future::{Either, select};

/// How many dynamic Workers one Durable Object may have with requests in
/// flight at once: Cloudflare's figure
/// (developers.cloudflare.com/dynamic-workers/platform/limits/).
pub const MAX_IN_FLIGHT: u32 = 10;

/// Slots of dynamic Workers in flight, shared by every run that draws on
/// it (see the module docs). Cloning it shares it.
#[derive(Clone)]
pub struct Budget(Arc<Mutex<State>>);

/// What a budget holds now, and the most it ever held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub capacity: u32,
    /// The rooms of the live chains, added up.
    pub reserved: u32,
    /// Slots in use: the runs in flight.
    pub in_flight: u32,
    /// Outermost loads waiting their turn.
    pub waiting: u32,
    /// The most slots ever in use at once.
    pub peak_in_flight: u32,
    /// The most rooms ever reserved at once, added up.
    pub peak_reserved: u32,
    /// Outermost loads that had to wait.
    pub waited: u32,
}

struct Room {
    room: u32,
    in_use: u32,
}

struct Waiter {
    ticket: u64,
    need: u32,
    waker: Option<Waker>,
}

struct State {
    usage: Usage,
    next: u64,
    chains: HashMap<u64, Room>,
    /// Outermost loads waiting, first come first.
    queue: VecDeque<Waiter>,
    /// Loads granted their room (ticket to chain) whose future has not
    /// taken it yet.
    granted: HashMap<u64, u64>,
}

impl State {
    fn free(&self) -> u32 {
        self.usage.capacity - self.usage.reserved
    }

    fn open(&mut self, need: u32) -> u64 {
        self.next += 1;
        let id = self.next;
        self.chains.insert(
            id,
            Room {
                room: need,
                in_use: 1,
            },
        );
        self.usage.reserved += need;
        self.usage.in_flight += 1;
        self.usage.peak_reserved = self.usage.peak_reserved.max(self.usage.reserved);
        self.usage.peak_in_flight = self.usage.peak_in_flight.max(self.usage.in_flight);
        id
    }

    fn close(&mut self, chain: u64) {
        if let Some(room) = self.chains.remove(&chain) {
            self.usage.reserved -= room.room;
            self.usage.in_flight -= room.in_use;
        }
    }

    /// Grants the waiting loads at the head of the queue whose room is
    /// free, in order; their wakers, to wake once the lock is let go.
    fn grant(&mut self) -> Vec<Waker> {
        let mut wake = Vec::new();
        while let Some(head) = self.queue.front() {
            if head.need > self.free() {
                break;
            }
            let Some(head) = self.queue.pop_front() else {
                break;
            };
            let chain = self.open(head.need);
            self.granted.insert(head.ticket, chain);
            self.usage.waiting -= 1;
            wake.extend(head.waker);
        }
        wake
    }
}

fn wake_all(wakers: Vec<Waker>) {
    for w in wakers {
        w.wake();
    }
}

thread_local! {
    static SHARED: Budget = Budget::new(MAX_IN_FLIGHT);
    /// The chain whose host call is being polled on this thread, if any.
    static CURRENT: RefCell<Option<(Budget, u64)>> = const { RefCell::new(None) };
}

/// Why a load was not admitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The run was cancelled while it waited its turn.
    Cancelled,
    /// The load can never be admitted: a room larger than the budget, or
    /// a nested load whose chain's room is all in use.
    Unavailable(String),
}

impl Budget {
    /// A budget of `capacity` slots.
    #[must_use]
    pub fn new(capacity: u32) -> Self {
        Budget(Arc::new(Mutex::new(State {
            usage: Usage {
                capacity,
                ..Usage::default()
            },
            next: 0,
            chains: HashMap::new(),
            queue: VecDeque::new(),
            granted: HashMap::new(),
        })))
    }

    /// The isolate's budget, of [`MAX_IN_FLIGHT`] slots.
    #[must_use]
    pub fn shared() -> Self {
        SHARED.with(Clone::clone)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What the budget holds now.
    #[must_use]
    pub fn usage(&self) -> Usage {
        self.lock().usage
    }

    /// Reserves a chain's room of `1 + serves` slots, taking the first,
    /// once the loads before it are granted and the room is free.
    fn reserve(&self, serves: bool) -> Reserve {
        Reserve {
            budget: self.clone(),
            need: 1 + u32::from(serves),
            ticket: None,
        }
    }

    /// Takes one slot of `chain`'s room, or says why not.
    fn enter(&self, chain: u64) -> Result<Slot, Refused> {
        let mut state = self.lock();
        let Some(room) = state.chains.get_mut(&chain) else {
            return Err(Refused::Unavailable(
                "the run's chain has ended: its outermost run is over".into(),
            ));
        };
        if room.in_use >= room.room {
            return Err(Refused::Unavailable(if room.room > 1 {
                "the run's chain has no room left: its script's one library service is in flight"
                    .to_string()
            } else {
                "the run's chain has no room left: its script reserved none for a library service (Script::serves)".to_string()
            }));
        }
        room.in_use += 1;
        state.usage.in_flight += 1;
        state.usage.peak_in_flight = state.usage.peak_in_flight.max(state.usage.in_flight);
        Ok(Slot {
            budget: self.clone(),
            chain,
        })
    }
}

/// The future of [`Budget::reserve`]. Dropped before it is ready, it
/// gives up its place, or the room it was granted.
struct Reserve {
    budget: Budget,
    need: u32,
    ticket: Option<u64>,
}

impl Future for Reserve {
    type Output = Result<Chain, Refused>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut state = this.budget.lock();
        let Some(ticket) = this.ticket else {
            if this.need > state.usage.capacity {
                return Poll::Ready(Err(Refused::Unavailable(format!(
                    "the script's chain needs {} isolates at once; the sandbox runs at most {}",
                    this.need, state.usage.capacity
                ))));
            }
            if state.queue.is_empty() && this.need <= state.free() {
                let id = state.open(this.need);
                return Poll::Ready(Ok(Chain {
                    budget: this.budget.clone(),
                    id,
                }));
            }
            state.next += 1;
            let ticket = state.next;
            state.queue.push_back(Waiter {
                ticket,
                need: this.need,
                waker: Some(cx.waker().clone()),
            });
            state.usage.waiting += 1;
            state.usage.waited += 1;
            this.ticket = Some(ticket);
            return Poll::Pending;
        };
        if let Some(id) = state.granted.remove(&ticket) {
            this.ticket = None;
            return Poll::Ready(Ok(Chain {
                budget: this.budget.clone(),
                id,
            }));
        }
        if let Some(w) = state.queue.iter_mut().find(|w| w.ticket == ticket) {
            w.waker = Some(cx.waker().clone());
        }
        Poll::Pending
    }
}

impl Drop for Reserve {
    fn drop(&mut self) {
        let Some(ticket) = self.ticket.take() else {
            return;
        };
        let wake = {
            let mut state = self.budget.lock();
            if let Some(at) = state.queue.iter().position(|w| w.ticket == ticket) {
                state.queue.remove(at);
                state.usage.waiting -= 1;
            } else if let Some(chain) = state.granted.remove(&ticket) {
                state.close(chain);
            }
            state.grant()
        };
        wake_all(wake);
    }
}

/// A chain's room, held by its outermost run: dropped, the whole room
/// returns, and the loads waiting their turn are granted theirs.
pub struct Chain {
    budget: Budget,
    id: u64,
}

impl Drop for Chain {
    fn drop(&mut self) {
        let wake = {
            let mut state = self.budget.lock();
            state.close(self.id);
            state.grant()
        };
        wake_all(wake);
    }
}

/// One slot of a chain's room, held by a nested run: dropped, it returns
/// to the chain.
pub struct Slot {
    budget: Budget,
    chain: u64,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.budget.lock();
        if let Some(room) = state.chains.get_mut(&self.chain) {
            room.in_use -= 1;
            state.usage.in_flight -= 1;
        }
    }
}

/// A run's place in the budget: the room of the chain it is the outermost
/// run of, or a slot of the chain it was started in.
pub enum Admission {
    Outer(Chain),
    Nested(Slot),
}

impl Admission {
    fn chain(&self) -> (Budget, u64) {
        match self {
            Admission::Outer(c) => (c.budget.clone(), c.id),
            Admission::Nested(s) => (s.budget.clone(), s.chain),
        }
    }

    /// `future` polled with this run's chain as the current one: a run
    /// started inside it is a nested load of the chain.
    pub fn within<F: Future + Unpin>(&self, future: F) -> Within<F> {
        Within {
            chain: self.chain(),
            future,
        }
    }

    /// Whether this is a slot of a chain another run started.
    #[must_use]
    pub fn is_nested(&self) -> bool {
        matches!(self, Admission::Nested(_))
    }
}

/// The future of [`Admission::within`].
pub struct Within<F> {
    chain: (Budget, u64),
    future: F,
}

impl<F: Future + Unpin> Future for Within<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = self.get_mut();
        let outer = CURRENT.with(|c| c.replace(Some(this.chain.clone())));
        let polled = Pin::new(&mut this.future).poll(cx);
        CURRENT.with(|c| *c.borrow_mut() = outer);
        polled
    }
}

/// Admits a load that may start a library service inside it (`serves`):
/// a slot of the current chain when it is started inside one's host call
/// (`serves` then unread), else its own chain's room from `budget`,
/// waiting its turn until then or until `cancel` is cancelled.
///
/// # Errors
/// [`Refused::Cancelled`] when cancelled while it waited, and
/// [`Refused::Unavailable`] for a load that can never be admitted.
pub async fn admit(
    budget: &Budget,
    serves: bool,
    cancel: &CancelToken,
) -> Result<Admission, Refused> {
    // Read on the first poll, inside the starting host call's.
    if let Some((current, chain)) = CURRENT.with(|c| c.borrow().clone()) {
        // A run on another budget nests in its chain's all the same:
        // that is where the chain's room is.
        return current.enter(chain).map(Admission::Nested);
    }
    if cancel.is_cancelled() {
        return Err(Refused::Cancelled);
    }
    match select(budget.reserve(serves), Box::pin(cancel.cancelled())).await {
        Either::Left((reserved, _)) => reserved.map(Admission::Outer),
        Either::Right(((), _)) => Err(Refused::Cancelled),
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
