//! Running a recursive parser of untrusted text where it cannot overflow
//! its stack.
//!
//! oxc's parser recurses once for each level of nesting in a JavaScript
//! text (a bracket, a function or class, a prefix operator, `=>`, `?:`,
//! an `else if`…), and a walk of its tree once for each level of the tree
//! (a left-nested `a + b + …` or `a.b.…` included), with no bound of its
//! own: on a caller's stack, a deep enough text aborts the process. A
//! scan of the text that tried to bound the depth would have to read
//! JavaScript as the parser does (a `/` that is a regular expression or a
//! division, a `{` that is a block or an object, where a semicolon is
//! inserted), and every guess would refuse a text the parser takes or
//! let through one it overflows on. So nothing here reads the text.
//!
//! # The invariant
//!
//! [`on_stack`] runs a parse on a thread of its own whose stack is
//! [`javascript`]`(text)` bytes, a bound that holds for every text without
//! understanding it: the parser's depth never passes the number of bytes,
//! and each byte is charged the most stack any one level of nesting has
//! been measured to take for a byte like it, four times over.
//!
//! - A *heavy* byte, one of `(`, `[`, `{`, `` ` `` and `$`, wherever it is
//!   (in a string or a comment too, which only charges more), costs
//!   [`HEAVY_BYTE`].
//! - Any other byte costs [`LIGHT_BYTE`].
//! - [`FLOOR`] is added for the frames below the first level.
//!
//! The costs were measured on oxc 0.139, parsing as a module and then
//! walking the tree with `oxc_ast_visit` (a pack's library check), and
//! parsing a script wrapped as the sandbox's body check does, for 47
//! recursive constructs, each nested until it overflowed a 1 MiB stack,
//! in an unoptimised build and an optimised one. A level's cost was fitted
//! as `heavy × h + light × l` over the bytes of the construct: the most
//! for a byte with no heavy byte in its construct was 690 bytes
//! unoptimised (`new new … X`; 427 optimised, `a => a => …`), and the
//! most a heavy byte then needed was 3,267 (`a => { a => { … } }`; 1,493
//! optimised, parentheses). The constants are those, unoptimised, times
//! [`MARGIN`]. Dropping the tree recurses on nothing: oxc's arena never drops
//! its nodes one by one.
//!
//! A stack reserved is address space, not memory: the pages a parse does
//! not touch cost nothing. A text of 256 KiB reserves between about
//! 0.7 GiB (no heavy byte) and 3.3 GiB (every byte heavy). If the system
//! will not reserve it, the thread is not made and the text is refused
//! ([`Refused`]); the parse never runs on the caller's stack instead.
//!
//! # On wasm32
//!
//! The hosted Worker has no threads, and a parse there runs on two stacks
//! it cannot size from the text: the module's own, fixed when it is
//! linked, and the runtime's machine stack, which holds the module's
//! frames and which the module can neither size nor read. A deep text
//! overflows one or the other, and either ends the module's call in
//! progress with its state half written. So on wasm32 nothing here runs a
//! parse: [`apart`] hands the text to the checker module (crates/clax-checker),
//! a wasm module of its own that holds only the parsing checks, run in an
//! instance of its own by the Worker's glue (bazel/wasm/checker_glue.mjs).
//! An overflow there, of either stack, ends that instance's call only; the
//! glue makes a fresh instance for the next text and the text is refused
//! ([`Refused`]). It needs no bound of its own: whatever stack the checker
//! has, a text too deep for it is refused instead of trapping the Worker.

/// How many times over the measured costs a byte is charged: the margin
/// for frames the measurements did not meet (another oxc release, another
/// build). No measurement fixes it; it is the one factor this crate
/// chooses.
pub const MARGIN: usize = 4;
/// The stack charged once, for the frames below the first level of
/// nesting: the 1 MiB stack the costs were measured on, which held every
/// construct's frames below its first level. No measurement fixes it.
pub const FLOOR: usize = 1024 * 1024;
/// The most stack a level of nesting took for a byte when no heavy byte
/// was in its construct, measured unoptimised (`new new … X`).
const LIGHT_MEASURED: usize = 690;
/// The most stack a heavy byte's level then took, measured unoptimised
/// (`a => { a => { … } }`).
const HEAVY_MEASURED: usize = 3_267;
/// The stack charged for each byte that is not heavy: [`MARGIN`] times the
/// 690 bytes measured.
pub const LIGHT_BYTE: usize = MARGIN * LIGHT_MEASURED;
/// The stack charged for each heavy byte (`(`, `[`, `{`, `` ` ``, `$`):
/// [`MARGIN`] times the 3,267 bytes measured.
pub const HEAVY_BYTE: usize = MARGIN * HEAVY_MEASURED;
/// The bytes that open the costliest levels of nesting.
pub const HEAVY: &[u8] = b"([{`$";

/// The stack, in bytes, on which oxc parses `text` and a visitor walks
/// its tree without overflowing (the crate's documentation says why).
#[must_use]
pub fn javascript(text: &str) -> usize {
    FLOOR.saturating_add(charge(text))
}

/// What `text`'s bytes are charged, without [`FLOOR`]: the stack for the
/// text's part of a parse of a longer source, which [`javascript`] of
/// another part already counts the floor of.
#[must_use]
pub fn charge(text: &str) -> usize {
    let heavy = text.bytes().filter(|b| HEAVY.contains(b)).count();
    let light = text.len() - heavy;
    heavy
        .saturating_mul(HEAVY_BYTE)
        .saturating_add(light.saturating_mul(LIGHT_BYTE))
}

/// Why a parse did not run, or did not end: natively, the system would
/// not make a thread with the stack asked for; on wasm32, the checker
/// module's call ended without an answer ([`apart`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The bytes of stack asked for; 0 when none was.
    pub stack: usize,
    /// What the system said.
    pub message: String,
}

/// Runs the checker module's check `check` (`check_body`,
/// `read_library`) on `text` in an instance of its own, and answers the
/// check's answer as it serialised it (crates/clax-checker). Nothing of
/// the parse is on this module's stacks.
///
/// # Errors
/// The checker's call ended without an answer: its instance trapped (its
/// own stack overflowed, or the parse panicked) or the runtime's machine
/// stack ran out under it. That instance is dropped; the next call gets a
/// fresh one.
#[cfg(target_arch = "wasm32")]
pub fn apart(check: &str, text: &str) -> Result<String, Refused> {
    glue::clax_check(check, text).map_err(|e| Refused {
        stack: 0,
        message: format!(
            "the parse ran out of stack or failed ({})",
            e.as_string().unwrap_or_default()
        ),
    })
}

/// The Worker's glue (bazel/wasm/checker_glue.mjs), which the bundle
/// resolves `clax-checker` to.
#[cfg(target_arch = "wasm32")]
mod glue {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(module = "clax-checker")]
    extern "C" {
        /// The answer of the checker's `check` for `text`; a thrown
        /// string says why there is none.
        #[wasm_bindgen(catch)]
        pub fn clax_check(check: &str, text: &str) -> Result<String, JsValue>;
    }
}

impl std::fmt::Display for Refused {
    /// What the system said, after the stack asked for when there was one
    /// (a `stack` of 0 asked for none: the message says why).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.stack == 0 {
            return f.write_str(&self.message);
        }
        write!(
            f,
            "checking it needs {} MiB of stack, which the system would not reserve: {}",
            self.stack.div_ceil(1024 * 1024),
            self.message
        )
    }
}

/// The stack Rust gives a thread it spawns by default (`std::thread`'s
/// documented 2 MiB).
const RUST_THREAD_STACK: usize = 2 * 1024 * 1024;

/// The largest stack, as [`javascript`] sizes it, that a parse takes
/// without the gate: [`MARGIN`] times Rust's default thread stack, 8 MiB.
/// Such a parse touches at most one [`MARGIN`]th of it, 2 MiB, Rust's own
/// default for a thread, so any number of them at once commit no more
/// than as many ordinary threads.
/// A larger parse runs only while no other larger one does, so the
/// memory larger parses commit at once is one parse's.
///
/// Measured, optimised: a 256 KiB text of nested parentheses, the costliest per byte, commits 249 MiB at its
/// peak; `(function(){return …})` 77 MiB; a 256 KiB `!!!…` 39 MiB.
pub const SMALL: usize = MARGIN * RUST_THREAD_STACK;

/// The gate larger parses take one at a time, process-wide.
#[cfg(not(target_arch = "wasm32"))]
mod gate {
    use std::sync::{Condvar, Mutex, MutexGuard};
    use std::task::Waker;

    pub(crate) struct Gate {
        state: Mutex<State>,
        freed: Condvar,
    }

    #[derive(Default)]
    pub(crate) struct State {
        pub busy: bool,
        /// Parses waiting, blocked or polled (for tests).
        pub waiting: usize,
        pub wakers: Vec<Waker>,
    }

    pub(crate) static GATE: Gate = Gate {
        state: Mutex::new(State {
            busy: false,
            waiting: 0,
            wakers: Vec::new(),
        }),
        freed: Condvar::new(),
    };

    /// The gate held: dropping it lets the next larger parse in.
    pub(crate) struct Held(());

    impl Drop for Held {
        fn drop(&mut self) {
            let wakers = {
                let mut st = GATE.lock();
                st.busy = false;
                std::mem::take(&mut st.wakers)
            };
            GATE.freed.notify_all();
            for w in wakers {
                w.wake();
            }
        }
    }

    impl Gate {
        pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Waits, blocking this thread, until the gate is free; takes it.
        pub(crate) fn take(&self) -> Held {
            let mut st = self.lock();
            st.waiting += 1;
            while st.busy {
                st = self.freed.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            st.waiting -= 1;
            st.busy = true;
            Held(())
        }

        /// Takes the gate when it is free; else leaves `waker` to be woken
        /// when it is.
        pub(crate) fn try_take(&self, waker: &Waker) -> Option<Held> {
            let mut st = self.lock();
            if st.busy {
                st.wakers.push(waker.clone());
                None
            } else {
                st.busy = true;
                Some(Held(()))
            }
        }
    }
}

/// How many larger parses are waiting for the gate now: for tests.
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub fn waiting() -> usize {
    gate::GATE.lock().waiting
}

/// Runs `f` on a thread of its own with `stack` bytes of stack, and
/// answers what it answers; a panic in `f` is resumed here. A `stack`
/// over [`SMALL`] first waits, blocking this thread, until no other
/// such parse runs. An async caller uses [`on_stack_async`], which waits
/// without blocking.
///
/// # Errors
/// The system would not make the thread: `f` did not run.
#[cfg(not(target_arch = "wasm32"))]
pub fn on_stack<T: Send>(stack: usize, f: impl FnOnce() -> T + Send) -> Result<T, Refused> {
    let _held = (stack > SMALL).then(|| gate::GATE.take());
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .name("clax-stack".into())
            .stack_size(stack)
            .spawn_scoped(scope, f)
            .map_err(|e| Refused {
                stack,
                message: e.to_string(),
            })?;
        match handle.join() {
            Ok(v) => Ok(v),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// [`on_stack`] for an async caller: it waits for the gate (a `stack`
/// over [`SMALL`]) and for the parse without blocking its thread. Dropped
/// while it waits for the gate, it takes nothing; dropped while `f` runs,
/// `f` runs to its end on its own thread, which then lets the gate go. A
/// panic in `f` answers [`Refused`] naming it.
///
/// A small parse (a `stack` of at most [`SMALL`]) runs to its end within
/// the first poll.
#[cfg(not(target_arch = "wasm32"))]
pub fn on_stack_async<T: Send + 'static>(
    stack: usize,
    f: impl FnOnce() -> T + Send + 'static,
) -> OnStack<T> {
    OnStack {
        stack,
        f: Some(Box::new(f)),
        slot: std::sync::Arc::new(std::sync::Mutex::new(Slot {
            value: None,
            waker: None,
        })),
        waiting: false,
    }
}

/// The [`Refused`] of a parse that panicked, naming the panic.
#[cfg(not(target_arch = "wasm32"))]
fn panicked(panic: Box<dyn std::any::Any + Send>) -> Refused {
    Refused {
        stack: 0,
        message: format!(
            "the parse panicked: {}",
            panic
                .downcast_ref::<&str>()
                .map(|m| (*m).to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default()
        ),
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct Slot<T> {
    value: Option<Result<T, Refused>>,
    waker: Option<std::task::Waker>,
}

/// The future of [`on_stack_async`].
#[cfg(not(target_arch = "wasm32"))]
pub struct OnStack<T> {
    stack: usize,
    f: Option<Box<dyn FnOnce() -> T + Send>>,
    slot: std::sync::Arc<std::sync::Mutex<Slot<T>>>,
    /// Counted among the waiting.
    waiting: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl<T> Drop for OnStack<T> {
    fn drop(&mut self) {
        if self.waiting {
            gate::GATE.lock().waiting -= 1;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + 'static> std::future::Future for OnStack<T> {
    type Output = Result<T, Refused>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        use std::task::Poll;
        let this = &mut *self;
        if let Some(f) = this.f.take() {
            {
                // A small parse waits for nothing: it runs within this
                // poll, as `on_stack` runs it.
                if this.stack <= SMALL {
                    let caught = on_stack(this.stack, move || {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                    });
                    return Poll::Ready(caught.and_then(|v| v.map_err(panicked)));
                }
                let held = if this.stack > SMALL {
                    match gate::GATE.try_take(cx.waker()) {
                        Some(held) => {
                            if this.waiting {
                                this.waiting = false;
                                gate::GATE.lock().waiting -= 1;
                            }
                            Some(held)
                        }
                        None => {
                            if !this.waiting {
                                this.waiting = true;
                                gate::GATE.lock().waiting += 1;
                            }
                            this.f = Some(f);
                            return Poll::Pending;
                        }
                    }
                } else {
                    None
                };
                this.slot.lock().unwrap_or_else(|e| e.into_inner()).waker =
                    Some(cx.waker().clone());
                let slot = this.slot.clone();
                let spawned = std::thread::Builder::new()
                    .name("clax-stack".into())
                    .stack_size(this.stack)
                    .spawn(move || {
                        let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
                        // The gate goes when the parse ends, whoever waits.
                        drop(held);
                        let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
                        s.value = Some(value.map_err(panicked));
                        if let Some(w) = s.waker.take() {
                            w.wake();
                        }
                    });
                if let Err(e) = spawned {
                    return Poll::Ready(Err(Refused {
                        stack: this.stack,
                        message: e.to_string(),
                    }));
                }
                return Poll::Pending;
            }
        }
        let mut s = this.slot.lock().unwrap_or_else(|e| e.into_inner());
        match s.value.take() {
            Some(v) => Poll::Ready(v),
            None => {
                s.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn the_stack_is_charged_by_the_byte() {
        assert_eq!(javascript(""), FLOOR);
        assert_eq!(javascript("a+b"), FLOOR + 3 * LIGHT_BYTE);
        assert_eq!(
            javascript("f(`${x}`)"),
            FLOOR + 5 * HEAVY_BYTE + 4 * LIGHT_BYTE
        );
        // A string's and a comment's brackets count too: only more.
        assert_eq!(
            javascript("'(' //["),
            FLOOR + 2 * HEAVY_BYTE + 5 * LIGHT_BYTE
        );
    }

    #[test]
    fn a_part_is_charged_its_bytes_without_the_floor() {
        assert_eq!(charge(""), 0);
        assert_eq!(charge("(a"), HEAVY_BYTE + LIGHT_BYTE);
        assert_eq!(javascript("(a"), FLOOR + charge("(a"));
    }

    #[test]
    fn a_function_runs_on_the_stack_asked_for_and_its_answer_comes_back() {
        let text = String::from("x");
        assert_eq!(on_stack(javascript(&text), || text.len()), Ok(1));
    }

    /// Runs `fut` to its end on this thread, parking between polls.
    fn block_on<F: std::future::Future>(fut: F) -> F::Output {
        struct Unpark(std::thread::Thread);
        impl std::task::Wake for Unpark {
            fn wake(self: std::sync::Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = std::task::Waker::from(std::sync::Arc::new(Unpark(std::thread::current())));
        let mut cx = std::task::Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);
        loop {
            if let std::task::Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::park();
        }
    }

    /// Waits, yielding, until `n` larger parses wait for the gate.
    fn until_waiting(n: usize) {
        while waiting() != n {
            std::thread::yield_now();
        }
    }

    /// Every case of the gate, in one test since the gate is the
    /// process's: two larger parses never run at once, a small one is
    /// never held behind a larger one, an async waiter takes nothing
    /// until the gate is free and nothing once dropped, and a stack the
    /// system will not reserve is refused without running anything.
    #[test]
    fn larger_parses_run_one_at_a_time_and_small_ones_never_wait() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc;
        let large = SMALL + 1;
        let inside = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let enter = || {
            let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
        };
        let b_ran = AtomicBool::new(false);
        let (a_in, a_is_in) = mpsc::channel();
        let (release_a, a_released) = mpsc::channel::<()>();
        let (inside, enter, b_ran) = (&inside, &enter, &b_ran);
        std::thread::scope(|scope| {
            let a = scope.spawn(move || {
                on_stack(large, move || {
                    enter();
                    a_in.send(()).unwrap();
                    a_released.recv().unwrap();
                    inside.fetch_sub(1, Ordering::SeqCst);
                })
            });
            a_is_in.recv().unwrap();
            let b = scope.spawn(move || {
                on_stack(large, move || {
                    enter();
                    b_ran.store(true, Ordering::SeqCst);
                    inside.fetch_sub(1, Ordering::SeqCst);
                })
            });
            until_waiting(1);
            assert!(!b_ran.load(Ordering::SeqCst), "B ran beside A");
            // A small parse is not held behind A.
            assert_eq!(on_stack(FLOOR, || 7), Ok(7));
            // An async larger parse waits without taking the gate, and
            // dropped, leaves nothing behind.
            {
                let mut fut = std::pin::pin!(on_stack_async(large, || 1));
                let waker = std::task::Waker::noop();
                let mut cx = std::task::Context::from_waker(waker);
                assert!(fut.as_mut().poll(&mut cx).is_pending());
                until_waiting(2);
            }
            until_waiting(1);
            release_a.send(()).unwrap();
            a.join().unwrap().unwrap();
            b.join().unwrap().unwrap();
        });
        assert!(b_ran.load(Ordering::SeqCst));
        assert_eq!(most.load(Ordering::SeqCst), 1);
        assert_eq!(block_on(on_stack_async(large, || 2)), Ok(2));
        assert_eq!(block_on(on_stack_async(FLOOR, || 3)), Ok(3));
        // A stack no system reserves is refused, and the function not run.
        let ran = AtomicBool::new(false);
        let got = on_stack(usize::MAX / 2, || ran.store(true, Ordering::SeqCst));
        assert!(got.is_err(), "{got:?}");
        assert!(!ran.load(Ordering::SeqCst));
        assert!(got.unwrap_err().to_string().contains("MiB of stack"));
        let got = block_on(on_stack_async(usize::MAX / 2, || ()));
        assert!(got.is_err());
        // A larger parse's panic answers `Refused`, and lets the gate go.
        let got = block_on(on_stack_async(large, || -> u8 { panic!("inside") }));
        assert!(got.unwrap_err().message.contains("inside"));
        assert_eq!(block_on(on_stack_async(large, || 4)), Ok(4));
        assert_eq!(waiting(), 0);
    }

    /// A small parse's panic through [`on_stack_async`] answers `Refused`
    /// naming it, as a larger parse's does, rather than panicking the
    /// awaiting task.
    #[test]
    fn a_panic_in_a_small_async_parse_answers_refused() {
        let got = block_on(on_stack_async(FLOOR, || -> u8 { panic!("inside") }));
        assert!(got.unwrap_err().message.contains("inside"));
    }

    #[test]
    #[should_panic(expected = "inside")]
    fn a_panic_inside_comes_out() {
        let _ = on_stack(FLOOR, || panic!("inside"));
    }
}
