//! The one way a Ruby thread waits for another.
//!
//! `Mutex#lock`, `Queue#pop`, `SizedQueue#push`, `ConditionVariable#wait`,
//! `Thread#join`, `Thread.stop` and `sleep` all end here, the shape CRuby's
//! `thread_sync.c` has: a primitive keeps a [`WaitList`] under its own lock,
//! a thread that has to wait adds a [`Waiter`] to it, lets the lock go and
//! [`park`]s. Whoever makes the wait worth ending takes a waiter off the list
//! and wakes it.
//!
//! Nothing polls. A parked thread sleeps on its own [`ThreadCtx`], so a
//! `Thread#kill`, a `Thread#raise` and a collector's stop request all reach
//! it at once whatever it is waiting for, and an idle thread costs no CPU.
//! `park` holds no lock of the primitive's, which is what makes it safe to
//! run a delivered exception -- or a stop-the-world -- from inside it.
//!
//! # Deadlock
//!
//! CRuby raises `fatal: No live threads left. Deadlock?` in the main thread
//! when the last runnable thread goes to sleep in a wait only another thread
//! can end. The test here is exact rather than sampled: [`BALANCE`] packs the
//! number of live Ruby threads and the number of them parked that way into
//! one word, and the WAKER takes a thread out of the second count, not the
//! thread it woke. So a woken thread the scheduler has not run yet is never
//! counted as blocked, however busy the machine is.

use super::gvl::ThreadCtx;
use super::scheduler::Blocked;
use crate::{RubyValue, Signal};
use parking_lot::Mutex as PlMutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

/// One parked thread, as the primitive it waits on sees it.
pub struct Waiter {
    ctx: Arc<ThreadCtx>,
    woken: AtomicBool,
    /// Which process it parked in, see [`FORKS`].
    forks: u32,
    /// The fiber to `#unblock` instead of a thread to wake, when the wait
    /// goes through a fiber scheduler.
    blocked: Option<Blocked>,
    /// What the scheduler's `#block` raised.
    failure: PlMutex<Option<Signal>>,
}

/// How many forks lie between the program's start and this process. The
/// threads a `fork` left behind stay on the lists they were parked on, and a
/// wake handed to one of those would be lost.
static FORKS: AtomicU32 = AtomicU32::new(0);

impl Waiter {
    /// A waiter for the calling thread, or for the calling fiber where a
    /// scheduler runs it. `blocker` is what it waits for, as that scheduler
    /// is told.
    pub(crate) fn here(blocker: impl FnOnce() -> RubyValue) -> Arc<Waiter> {
        Arc::new(Waiter {
            ctx: super::gvl::install_ctx(),
            woken: AtomicBool::new(false),
            forks: FORKS.load(Ordering::Relaxed),
            blocked: Blocked::here(blocker),
            failure: PlMutex::new(None),
        })
    }

    /// The caller owes [`super::scheduler::deliver_unblocks`] a call once it
    /// holds no lock.
    pub(crate) fn wake(&self) {
        self.woken.store(true, Ordering::Release);
        match &self.blocked {
            Some(b) => b.note_unblock(),
            None => self.ctx.wake(),
        }
    }

    /// What a [`Parked::Interrupted`] wait ends with. `Ok` when a handler
    /// dealt with it and the wait goes on.
    pub(crate) fn interruption(&self) -> Result<(), Signal> {
        if let Some(sig) = self.failure.lock().take() {
            return Err(sig);
        }
        crate::thread::check_interrupt()
    }

    /// Whether a scheduler runs this wait.
    pub(crate) fn scheduled(&self) -> bool {
        self.blocked.is_some()
    }

    /// Whether somebody woke this waiter. A primitive asks after an
    /// interrupted wait: a wake it will not act on belongs to the next in
    /// line.
    pub(crate) fn was_woken(&self) -> bool {
        self.woken.load(Ordering::Acquire)
    }
}

/// The threads parked on one primitive, oldest first. Always read and written
/// under the primitive's own lock.
#[derive(Default)]
pub struct WaitList(VecDeque<Arc<Waiter>>);

impl WaitList {
    pub(crate) fn enter(&mut self, blocker: impl FnOnce() -> RubyValue) -> Arc<Waiter> {
        let w = Waiter::here(blocker);
        self.add(w.clone());
        w
    }

    pub(crate) fn add(&mut self, w: Arc<Waiter>) {
        self.0.push_back(w);
    }

    pub(crate) fn add_first(&mut self, w: Arc<Waiter>) {
        self.0.push_front(w);
    }

    /// Take `w` out. `false` when a wake already did.
    pub(crate) fn leave(&mut self, w: &Arc<Waiter>) -> bool {
        let before = self.0.len();
        self.0.retain(|other| !Arc::ptr_eq(other, w));
        self.0.len() < before
    }

    pub(crate) fn wake_one(&mut self) {
        self.drop_left_behind();
        if let Some(w) = self.0.pop_front() {
            w.wake();
        }
    }

    fn drop_left_behind(&mut self) {
        let here = FORKS.load(Ordering::Relaxed);
        self.0.retain(|w| w.forks == here);
    }

    pub(crate) fn wake_all(&mut self) {
        for w in self.0.drain(..) {
            w.wake();
        }
    }

    pub(crate) fn len(&self) -> usize {
        let here = FORKS.load(Ordering::Relaxed);
        self.0.iter().filter(|w| w.forks == here).count()
    }
}

/// Why [`park`] came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Parked {
    Woken,
    TimedOut,
    /// An asynchronous exception is waiting for this thread, or the
    /// scheduler raised. The caller leaves its list first and then asks
    /// [`Waiter::interruption`].
    Interrupted,
}

/// What kind of wait this is, which decides two things a program can see:
/// the deadlock verdict and the word `Thread#inspect` uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitKind {
    /// Only another Ruby thread can end it.
    OnThreads,
    /// It ends by itself, or something outside the program can end it.
    /// CRuby puts a bare `sleep` here too.
    Free,
}

/// Park the calling thread until `w` is woken, `deadline` passes, or an
/// interrupt it may receive arrives. The caller holds no lock.
pub(crate) fn park(w: &Arc<Waiter>, deadline: Option<Instant>, kind: WaitKind) -> Parked {
    crate::builtins::signal::before_blocking();
    // The thread goes on running other fibers while a scheduler has this one.
    let _sleeping = (!w.scheduled()).then(|| crate::thread::sleep_guard(w, kind));
    let counted = kind == WaitKind::OnThreads && crate::thread::is_ruby_thread();
    loop {
        // Before the wake: an interrupt that arrived together with one wins,
        // which is the order ruby checks them in.
        if super::gvl::interrupts_pending_anywhere() {
            crate::service_interrupts();
            if crate::thread::interrupt_deliverable() {
                return Parked::Interrupted;
            }
        }
        if w.was_woken() {
            return Parked::Woken;
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Parked::TimedOut;
        }
        if let Some(b) = &w.blocked {
            let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            if let Err(sig) = b.block(left) {
                *w.failure.lock() = Some(sig);
                return Parked::Interrupted;
            }
            continue;
        }
        super::gvl::process_gvl().without(|| w.ctx.sleep_until(deadline, counted));
    }
}

// ---------------------------------------------------------------------------
// The deadlock verdict
// ---------------------------------------------------------------------------

/// `live << 32 | parked`: the Ruby threads that have not finished, and how
/// many of them are parked in a [`WaitKind::OnThreads`] wait nobody has ended.
/// One word, because the verdict compares the two and reading them apart can
/// pair a thread's park with another's exit that came after it woke the first.
static BALANCE: AtomicU64 = AtomicU64::new(ONE_LIVE);
const ONE_LIVE: u64 = 1 << 32;

fn stuck(balance: u64) -> bool {
    (balance >> 32) <= (balance & 0xffff_ffff)
}

/// A Ruby thread is about to exist. Called by its creator, so the count never
/// misses one that has not run yet.
pub(crate) fn note_live() {
    BALANCE.fetch_add(ONE_LIVE, Ordering::SeqCst);
}

/// A Ruby thread has finished, and that may leave only parked ones behind.
pub(crate) fn note_dead() {
    if stuck(BALANCE.fetch_sub(ONE_LIVE, Ordering::SeqCst) - ONE_LIVE) {
        declare_deadlock();
    }
}

/// The calling thread is parking where only another Ruby thread can wake it.
/// Answers whether nobody is left to.
pub(crate) fn note_parked() -> bool {
    stuck(BALANCE.fetch_add(1, Ordering::SeqCst) + 1)
}

/// A parked thread is runnable again -- see the module docs for who calls it.
pub(crate) fn note_unparked() {
    BALANCE.fetch_sub(1, Ordering::SeqCst);
}

/// `fork` keeps the calling thread and no other.
pub(crate) fn only_this_thread_is_live() {
    FORKS.fetch_add(1, Ordering::Relaxed);
    BALANCE.store(ONE_LIVE, Ordering::SeqCst);
}

/// Raise CRuby's `fatal` in the main thread, which is where it goes whichever
/// thread was the last to park. Its message is the FIRST LINE of CRuby's, the
/// part that describes the program: the rest is a dump of native addresses.
pub(crate) fn declare_deadlock() {
    if crate::thread::ignore_deadlock() {
        return;
    }
    let crate::Signal::Raise(exc) =
        crate::dispatch::raise_error("fatal", "No live threads left. Deadlock?".to_string())
    else {
        return;
    };
    crate::thread::raise_in_main(exc);
}
