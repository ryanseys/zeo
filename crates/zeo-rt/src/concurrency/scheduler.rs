//! The fiber scheduler: `Fiber.set_scheduler` and the hooks a wait goes
//! through while one is current, CRuby's `scheduler.c`.
//!
//! A scheduler is a Ruby object. While a NON-BLOCKING fiber runs on a thread
//! that has one, an operation that would put the thread to sleep calls a
//! method of the scheduler instead, and that method switches to a fiber with
//! something to do. A program without a scheduler pays nothing for this:
//! [`current`] is asked only where the thread was about to sleep.
//!
//! A wait for another fiber or thread goes through [`super::wait::park`],
//! which calls `#block`; whoever ends it calls `#unblock` instead of waking
//! the thread. The primitives take waiters off their lists under their own
//! locks, where no Ruby code may run, so a wake only notes the call down and
//! [`deliver_unblocks`] makes it once the lock is released.

use super::fiber::{RFiber, blocking_count, current_handle};
use crate::dispatch::{responds_to_value, send_value};
use crate::{RubyValue, Signal, Symbol};
use std::cell::RefCell;

/// A fiber waiting in its scheduler's `#block`, and what it waits for.
#[derive(Clone)]
pub(crate) struct Blocked {
    scheduler: RubyValue,
    blocker: RubyValue,
    fiber: RFiber,
}

thread_local! {
    static SCHEDULER: RefCell<RubyValue> = const { RefCell::new(RubyValue::Nil) };
    /// The `#unblock` calls this thread owes.
    static UNBLOCKS: RefCell<Vec<Blocked>> = const { RefCell::new(Vec::new()) };
}

/// `Fiber.scheduler` -- the calling thread's, whatever fiber asks.
pub fn scheduler() -> RubyValue {
    SCHEDULER.with_borrow(RubyValue::clone)
}

/// `Fiber.current_scheduler` -- the scheduler a wait must go through, `None`
/// when there is none or the running fiber is a blocking one.
pub fn current_scheduler() -> Option<RubyValue> {
    if blocking_count() > 0 {
        return None;
    }
    Some(scheduler()).filter(|s| !s.is_nil())
}

/// `Fiber.set_scheduler`. The old one is closed first, which is where it runs
/// the fibers it still has to completion.
pub fn set_scheduler(new: RubyValue) -> Result<RubyValue, Signal> {
    if !new.is_nil() {
        for hook in [
            "block",
            "unblock",
            "kernel_sleep",
            "io_wait",
            "fiber_interrupt",
        ] {
            if !responds_to_value(&new, Symbol::intern(hook), true) {
                return Err(crate::builtins::arg_error!(
                    "Scheduler must implement #{}",
                    hook
                ));
            }
        }
    }
    let old = scheduler();
    if !old.is_nil() {
        // It stays the thread's scheduler while it runs its fibers.
        let closed = close(&old);
        SCHEDULER.set(RubyValue::Nil);
        closed?;
    }
    SCHEDULER.set(new.clone());
    Ok(new)
}

/// `fork`: the child starts without a scheduler, and nothing is closed. The
/// fibers the old one looks after belong to the parent.
pub(super) fn forget() {
    SCHEDULER.set(RubyValue::Nil);
    UNBLOCKS.take();
}

/// `scheduler_close`, or the `close` of a scheduler from before that hook
/// existed.
fn close(scheduler: &RubyValue) -> Result<(), Signal> {
    for hook in ["scheduler_close", "close"] {
        if hook_if_any(scheduler, hook, &[])?.is_some() {
            break;
        }
    }
    Ok(())
}

/// Call a hook a scheduler need not have. `None` when it does not.
pub(crate) fn hook_if_any(
    scheduler: &RubyValue,
    hook: &str,
    args: &[RubyValue],
) -> Result<Option<RubyValue>, Signal> {
    let name = Symbol::intern(hook);
    if !responds_to_value(scheduler, name, true) {
        return Ok(None);
    }
    send_value(scheduler, name, args, None).map(Some)
}

/// `Fiber.schedule { ... }`.
pub fn schedule(args: &[RubyValue], block: Option<RubyValue>) -> Result<RubyValue, Signal> {
    let scheduler = scheduler();
    if scheduler.is_nil() {
        return Err(crate::dispatch::raise_error(
            "RuntimeError",
            "No scheduler is available!".to_string(),
        ));
    }
    send_value(&scheduler, Symbol::intern("fiber"), args, block)
}

/// `Kernel#sleep` and `Mutex#sleep`: whether a scheduler took it.
pub(crate) fn sleep(args: &[RubyValue]) -> Result<bool, Signal> {
    let Some(scheduler) = current_scheduler() else {
        return Ok(false);
    };
    send_value(&scheduler, Symbol::intern("kernel_sleep"), args, None)?;
    Ok(true)
}

/// Hand the thread to the calling fiber's scheduler until `io` is ready for
/// one of `events`, `IO::READABLE` and its kin. The caller found it not ready
/// and tries again: a scheduler may come back early.
///
/// It must hold no lock, since other fibers of this thread run meanwhile.
pub(crate) fn io_wait(io: &RubyValue, events: i64) -> Result<(), Signal> {
    let Some(scheduler) = current_scheduler() else {
        return Ok(());
    };
    let args = [io.clone(), RubyValue::Int(events), RubyValue::Nil];
    send_value(&scheduler, Symbol::intern("io_wait"), &args, None).map(drop)
}

impl Blocked {
    /// For the calling fiber, if a wait of its goes through a scheduler.
    pub(crate) fn here(blocker: impl FnOnce() -> RubyValue) -> Option<Blocked> {
        Some(Blocked {
            scheduler: current_scheduler()?,
            blocker: blocker(),
            fiber: current_handle(),
        })
    }

    /// Hand the thread to the scheduler until `#unblock`, or until `timeout`
    /// seconds pass. It may come back for no reason.
    pub(crate) fn block(&self, timeout: Option<std::time::Duration>) -> Result<(), Signal> {
        let timeout = timeout.map_or(RubyValue::Nil, |t| RubyValue::Float(t.as_secs_f64()));
        let args = [self.blocker.clone(), timeout];
        send_value(&self.scheduler, Symbol::intern("block"), &args, None).map(drop)
    }

    /// Owe this fiber's scheduler an `#unblock`.
    pub(crate) fn note_unblock(&self) {
        UNBLOCKS.with_borrow_mut(|owed| owed.push(self.clone()));
    }
}

/// Make the `#unblock` calls the last wake put off. Everything that wakes a
/// waiter calls this once its own lock is released.
///
/// No interrupt arrives during one: a fiber whose `#unblock` was cut short
/// would never run again.
#[inline]
pub(crate) fn deliver_unblocks() -> Result<(), Signal> {
    match UNBLOCKS.with_borrow(Vec::is_empty) {
        true => Ok(()),
        false => deliver_owed(),
    }
}

#[cold]
fn deliver_owed() -> Result<(), Signal> {
    let mut outcome = Ok(());
    for b in UNBLOCKS.take() {
        let args = [b.blocker, RubyValue::Fiber(b.fiber)];
        let sent = super::thread::masked(|| {
            send_value(&b.scheduler, Symbol::intern("unblock"), &args, None)
        });
        if outcome.is_ok() {
            outcome = sent.map(drop);
        }
    }
    outcome?;
    super::thread::check_interrupt()
}
