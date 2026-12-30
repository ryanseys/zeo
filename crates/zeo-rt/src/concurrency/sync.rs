//! Ruby's `Mutex` and `Queue`: a state cell and the list of threads waiting
//! for it to change, both under one short-lived native lock. The waiting
//! itself is [`super::wait`]'s.
//!
//! Error contract, verified against CRuby `thread_sync.c`: `Mutex` is NOT
//! reentrant and its owner is an EXECUTION CONTEXT -- a fiber, not a thread
//! (`ec_serial`, `thread_sync.c:9`) -- so relock by the owner raises
//! `ThreadError: "deadlock; recursive locking"` and a foreign or idle unlock
//! raises too; `Queue#pop` on a closed empty queue returns nil, `#push` to a
//! closed queue raises `ClosedQueueError` (`thread_sync.c:969,1034`).
//!
//! A mutex names its owner in a cell rather than holding a native guard
//! because a guard is bound to the scope that took it and Ruby's separate
//! `lock`/`unlock` calls are not. Freeing it wakes one waiter, which tries
//! again; a thread that arrives in between may take it first, as in CRuby.

use super::scheduler::deliver_unblocks;
use super::thread::{check_interrupt, execution_id, note_contended};
use super::wait::{Parked, WaitKind, WaitList, park};
use crate::{RubyValue, Signal};
use parking_lot::Mutex as PlMutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Mutex
// ---------------------------------------------------------------------------

/// Taking a free lock and freeing one nobody waits for are one atomic
/// operation each. A thread that has to wait first spins for about as long as
/// a short critical section takes, because parking costs a hundred of those.
///
/// `parked` is what lets an unlock skip the list. It says somebody is on the
/// list AND nobody has been woken off it since: a woken waiter that has not
/// run yet will take the lock or find it taken, and waking a second one
/// meanwhile only adds a context switch. Whoever leaves the list sets it
/// again for the ones still there.
pub struct MutexData {
    /// The [`execution_id`] of the holder, zero while free.
    owner: AtomicU64,
    parked: AtomicBool,
    waiters: PlMutex<WaitList>,
    /// `.frozen?` state -- flag-only (CRuby allows locking a frozen Mutex,
    /// oracle-verified).
    frozen: AtomicBool,
}

pub type RMutex = Arc<MutexData>;

impl MutexData {
    /// `Mutex#frozen?` -- see the `frozen` field.
    pub fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::Relaxed)
    }

    /// `Mutex#freeze`'s storage half; repeat calls are harmless no-ops.
    pub fn set_frozen(&self) {
        self.frozen.store(true, Ordering::Relaxed);
    }
}

pub fn mutex_new() -> RubyValue {
    RubyValue::Mutex(Arc::new(MutexData {
        owner: AtomicU64::new(0),
        parked: AtomicBool::new(false),
        waiters: PlMutex::new(WaitList::default()),
        frozen: AtomicBool::new(false),
    }))
}

/// Why a blocking primitive gave up.
///
/// The runtime carries the REASON and the row builds the exception, which is
/// what keeps these testable without a registry installed.
#[derive(Debug)]
pub enum WaitFailure {
    /// CRuby's `ThreadError`, with its exact text.
    Thread(&'static str),
    /// CRuby's `ClosedQueueError`.
    Closed,
    /// `Thread#kill`, `Thread#raise` or the deadlock verdict ended the wait.
    Interrupted(Signal),
}

impl WaitFailure {
    #[must_use]
    pub fn signal(self) -> Signal {
        match self {
            WaitFailure::Thread(msg) => {
                crate::dispatch::raise_error("ThreadError", msg.to_string())
            }
            WaitFailure::Closed => {
                crate::dispatch::raise_error("ClosedQueueError", "queue closed".to_string())
            }
            WaitFailure::Interrupted(sig) => sig,
        }
    }
}

/// `Mutex#lock`: a `ThreadError` for a lock this fiber or a sibling of it
/// already holds, and an interruption point once it has to wait.
pub fn mutex_lock(m: &RMutex) -> Result<(), WaitFailure> {
    lock_loop(m, execution_id(), true)
}

/// The re-lock at the end of `Mutex#sleep`: whatever arrived meanwhile is
/// delivered by the caller once the lock is held again, never instead of it.
///
/// What a scheduler raises in the fiber meanwhile is the answer, but only
/// once the lock is held.
fn mutex_relock(m: &RMutex) -> Result<(), Signal> {
    let mut raised = Ok(());
    while let Err(WaitFailure::Interrupted(sig)) = lock_loop(m, execution_id(), false) {
        raised = Err(sig);
    }
    raised
}

fn take(m: &RMutex, me: u64) -> bool {
    m.owner
        .compare_exchange(0, me, Ordering::SeqCst, Ordering::Relaxed)
        .is_ok()
}

fn lock_loop(m: &RMutex, me: u64, interruptible: bool) -> Result<(), WaitFailure> {
    if take(m, me) {
        return Ok(());
    }
    let mut first = true;
    loop {
        if spin(m, me) {
            return Ok(());
        }
        let owner = m.owner.load(Ordering::SeqCst);
        if owner == me {
            return Err(WaitFailure::Thread("deadlock; recursive locking"));
        }
        if owner != 0 && !note_contended(m, owner) {
            // Its thread ended without freeing it.
            let _ = m
                .owner
                .compare_exchange(owner, 0, Ordering::SeqCst, Ordering::Relaxed);
            continue;
        }
        let w = super::wait::Waiter::here(|| RubyValue::Mutex(m.clone()));
        // A scheduler can run the sibling fiber that will free it.
        if interruptible
            && !w.scheduled()
            && same_thread(owner, me)
            && !super::thread::ignore_deadlock()
        {
            return Err(WaitFailure::Thread(
                "deadlock; lock already owned by another fiber belonging to the same thread",
            ));
        }
        {
            let mut waiters = m.waiters.lock();
            // One that was woken and lost the race keeps its place.
            match std::mem::take(&mut first) {
                true => waiters.add(w.clone()),
                false => waiters.add_first(w.clone()),
            }
            m.parked.store(true, Ordering::SeqCst);
        }
        // An unlock before that store did not see this waiter.
        if take(m, me) {
            leave(m, &w);
            return Ok(());
        }
        let parked = match interruptible {
            true => park(&w, None, WaitKind::OnThreads),
            false => super::thread::masked(|| park(&w, None, WaitKind::OnThreads)),
        };
        leave(m, &w);
        if parked == Parked::Interrupted
            && let Err(sig) = w.interruption()
        {
            // An unlock may have woken this waiter before it was interrupted;
            // pass that on.
            if m.owner.load(Ordering::SeqCst) == 0 {
                wake_next(m);
                let _ = deliver_unblocks();
            }
            return Err(WaitFailure::Interrupted(sig));
        }
    }
}

/// Watch a held lock for a moment, and take it if it frees up. Not while the
/// GVL is armed: its holder cannot run until this thread lets go.
fn spin(m: &RMutex, me: u64) -> bool {
    if super::gvl::process_gvl().is_armed() {
        return take(m, me);
    }
    for round in 0..10u32 {
        match m.owner.load(Ordering::Relaxed) {
            0 if take(m, me) => return true,
            owner if owner == me => return false,
            _ => {}
        }
        match round {
            0..4 => (0..1u32 << (round + 2)).for_each(|_| std::hint::spin_loop()),
            _ => std::thread::yield_now(),
        }
    }
    false
}

fn leave(m: &RMutex, w: &Arc<super::wait::Waiter>) {
    let mut waiters = m.waiters.lock();
    waiters.leave(w);
    m.parked.store(waiters.len() > 0, Ordering::SeqCst);
}

/// The waiter an unlock wakes, if one is due it.
fn wake_next(m: &RMutex) {
    if m.parked.load(Ordering::SeqCst) {
        let mut waiters = m.waiters.lock();
        m.parked.store(false, Ordering::SeqCst);
        waiters.wake_one();
    }
}

/// Whether two execution ids are fibers of one thread.
fn same_thread(a: u64, b: u64) -> bool {
    a >> 32 == b >> 32
}

/// Free `m` on behalf of a thread that has finished.
pub(super) fn mutex_abandon(m: &RMutex, thread: u64) {
    let owner = m.owner.load(Ordering::SeqCst);
    if owner >> 32 == thread
        && m.owner
            .compare_exchange(owner, 0, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok()
    {
        wake_next(m);
    }
}

/// Frees the lock. The caller owes [`deliver_unblocks`] a call.
pub fn mutex_unlock(m: &RMutex) -> Result<(), &'static str> {
    // Only the holder writes over its own id, so the check and the store need
    // not be one operation.
    match m.owner.load(Ordering::Relaxed) {
        0 => return Err("Attempt to unlock a mutex which is not locked"),
        o if o != execution_id() => {
            return Err("Attempt to unlock a mutex which is locked by another thread/fiber");
        }
        _ => {}
    }
    m.owner.store(0, Ordering::SeqCst);
    wake_next(m);
    Ok(())
}

pub fn mutex_locked(m: &RMutex) -> bool {
    let owner = m.owner.load(Ordering::SeqCst);
    owner != 0 && note_contended(m, owner)
}

/// `Mutex#try_lock` -- acquire without blocking. `true` if the lock was free
/// and is now ours; `false` if it was already held (by anyone, including
/// ourselves -- CRuby never deadlocks on a recursive `try_lock`).
pub fn mutex_try_lock(m: &RMutex) -> bool {
    let me = execution_id();
    if take(m, me) {
        return true;
    }
    let owner = m.owner.load(Ordering::SeqCst);
    owner != 0
        && !note_contended(m, owner)
        && m.owner
            .compare_exchange(owner, me, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok()
}

pub fn mutex_owned(m: &RMutex) -> bool {
    m.owner.load(Ordering::Relaxed) == execution_id()
}

/// `Mutex#sleep`, and the wait inside `ConditionVariable#wait`: free the
/// lock, park, take it back. `Ok(false)` says the deadline ended it.
///
/// `timeout` is the deadline as the program wrote it, for a scheduler.
/// `enlist` runs after the caller's state is settled and before the lock is
/// free, which is where a condition variable adds the waiter to its own list
/// without losing a signal sent the moment the lock opens.
pub(crate) fn mutex_sleep(
    m: &RMutex,
    deadline: Option<Instant>,
    timeout: Option<&RubyValue>,
    enlist: impl FnOnce(&Arc<super::wait::Waiter>),
) -> Result<bool, Signal> {
    let w = super::wait::Waiter::here(|| RubyValue::Mutex(m.clone()));
    if !mutex_owned(m) {
        // The unlock's own refusal, before anything is enlisted.
        return match mutex_unlock(m) {
            Err(msg) => Err(WaitFailure::Thread(msg).signal()),
            Ok(()) => Ok(true),
        };
    }
    enlist(&w);
    let _ = mutex_unlock(m);
    let slept = deliver_unblocks().and_then(|()| match w.scheduled() {
        // The scheduler's own sleep, which a signal ends through `#unblock`
        // like any other. It does not say which of the two it was.
        true => super::scheduler::sleep(&[timeout.cloned().unwrap_or(RubyValue::Nil)]),
        false => Ok(park(&w, deadline, WaitKind::OnThreads) != Parked::TimedOut),
    });
    let relocked = mutex_relock(m);
    let woken = slept?;
    relocked?;
    check_interrupt()?;
    Ok(woken)
}

// ---------------------------------------------------------------------------
// Queue
// ---------------------------------------------------------------------------

struct QueueInner {
    items: VecDeque<RubyValue>,
    closed: bool,
    /// False for the blank `Queue.allocate` answers. Ruby refuses `push`,
    /// `pop`, `size` and `clear` on one; a `SizedQueue` blank additionally
    /// has a bound of 0, so letting `push` through does not answer wrongly --
    /// it BLOCKS forever waiting for room that cannot arrive.
    initialized: bool,
    /// `Some(n)` for a `SizedQueue` -- `push` back-pressures at `n` items.
    /// `None` for an unbounded `Queue`. Mutable via `SizedQueue#max=`.
    max: Option<usize>,
    /// Parked in `pop` until an item or a close arrives.
    poppers: WaitList,
    /// Parked in `push` on a full `SizedQueue` until a slot frees.
    pushers: WaitList,
}

pub struct QueueData {
    inner: PlMutex<QueueInner>,
    /// Whether this value is a `SizedQueue` (vs a plain `Queue`) -- fixed at
    /// construction, so `class_id` reads it lock-free. Distinct from `max`,
    /// which is the (mutable) bound: the class never changes even if `max=`
    /// does.
    is_sized: bool,
}

pub type RQueue = Arc<QueueData>;

/// Whether a queue value is a `SizedQueue` -- drives `RubyValue::class_id`.
pub fn queue_is_sized(q: &RQueue) -> bool {
    q.is_sized
}

fn queue_with(max: Option<usize>, is_sized: bool) -> RubyValue {
    RubyValue::Queue(Arc::new(QueueData {
        inner: PlMutex::new(QueueInner {
            items: VecDeque::new(),
            closed: false,
            initialized: true,
            max,
            poppers: WaitList::default(),
            pushers: WaitList::default(),
        }),
        is_sized,
    }))
}

pub fn queue_new() -> RubyValue {
    queue_with(None, false)
}

/// `Queue.allocate` / `SizedQueue.allocate` -- a queue no `initialize` has
/// seeded. `queue_is_initialized` is the read side.
pub fn queue_uninit(is_sized: bool) -> RubyValue {
    let q = queue_with(is_sized.then_some(0), is_sized);
    if let RubyValue::Queue(inner) = &q {
        inner.inner.lock().initialized = false;
    }
    q
}

/// Whether an `initialize` has seeded this queue -- false only for the blank
/// `allocate` answers.
pub fn queue_is_initialized(q: &RQueue) -> bool {
    q.inner.lock().initialized
}

pub fn queue_mark_initialized(q: &RQueue) {
    q.inner.lock().initialized = true;
}

/// `SizedQueue.new(n)`.
pub fn sized_queue_new(n: i64) -> RubyValue {
    queue_with(Some(n.max(0) as usize), true)
}

/// `SizedQueue#max` -- the bound, or `None` for an unbounded `Queue`.
pub fn queue_max(q: &RQueue) -> Option<i64> {
    q.inner.lock().max.map(|m| m as i64)
}

/// `SizedQueue#max=` -- a raised bound lets that many parked pushers in.
pub fn queue_set_max(q: &RQueue, n: i64) -> Result<(), Signal> {
    let mut inner = q.inner.lock();
    let n = n.max(0) as usize;
    let grown = n.saturating_sub(inner.max.unwrap_or(0));
    inner.max = Some(n);
    for _ in 0..grown.min(inner.pushers.len()) {
        inner.pushers.wake_one();
    }
    drop(inner);
    deliver_unblocks()
}

/// How long a queue operation may wait.
#[derive(Clone, Copy)]
pub enum Patience {
    /// `non_block = true`: fail instead.
    None,
    Until(Instant),
    Forever,
}

impl Patience {
    fn deadline(self) -> Option<Instant> {
        match self {
            Patience::Until(d) => Some(d),
            _ => None,
        }
    }

    /// A wait with a deadline ends by itself.
    fn kind(self) -> WaitKind {
        match self {
            Patience::Until(_) => WaitKind::Free,
            _ => WaitKind::OnThreads,
        }
    }
}

/// `Queue#push`. `Ok(false)` when a full `SizedQueue` stayed full past the
/// deadline, which the row answers nil for.
pub fn queue_push(q: &RQueue, value: RubyValue, patience: Patience) -> Result<bool, WaitFailure> {
    let mut inner = q.inner.lock();
    loop {
        if inner.closed {
            return Err(WaitFailure::Closed);
        }
        if inner.max.is_none_or(|m| inner.items.len() < m) {
            break;
        }
        if matches!(patience, Patience::None) {
            return Err(WaitFailure::Thread("queue full"));
        }
        if patience.deadline().is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
        let w = inner.pushers.enter(|| RubyValue::Queue(q.clone()));
        drop(inner);
        let parked = park(&w, patience.deadline(), patience.kind());
        inner = q.inner.lock();
        inner.pushers.leave(&w);
        if parked == Parked::Interrupted {
            drop(inner);
            let delivered = w.interruption();
            inner = q.inner.lock();
            if let Err(sig) = delivered {
                if w.was_woken() {
                    inner.pushers.wake_one();
                    drop(inner);
                    let _ = deliver_unblocks();
                }
                return Err(WaitFailure::Interrupted(sig));
            }
        }
    }
    inner.items.push_back(value);
    inner.poppers.wake_one();
    drop(inner);
    deliver_unblocks().map_err(WaitFailure::Interrupted)?;
    Ok(true)
}

/// `Queue#pop`. `Ok(None)` is the answer nil: the queue is closed and
/// drained, or the deadline passed.
pub fn queue_pop(q: &RQueue, patience: Patience) -> Result<Option<RubyValue>, WaitFailure> {
    let mut inner = q.inner.lock();
    loop {
        if let Some(v) = inner.items.pop_front() {
            inner.pushers.wake_one();
            drop(inner);
            deliver_unblocks().map_err(WaitFailure::Interrupted)?;
            return Ok(Some(v));
        }
        // An EMPTY queue refuses the non-blocking form whether it is closed
        // or not, the one place the two forms differ.
        if matches!(patience, Patience::None) {
            return Err(WaitFailure::Thread("queue empty"));
        }
        if inner.closed || patience.deadline().is_some_and(|d| Instant::now() >= d) {
            return Ok(None);
        }
        let w = inner.poppers.enter(|| RubyValue::Queue(q.clone()));
        drop(inner);
        let parked = park(&w, patience.deadline(), patience.kind());
        inner = q.inner.lock();
        inner.poppers.leave(&w);
        if parked == Parked::Interrupted {
            drop(inner);
            let delivered = w.interruption();
            inner = q.inner.lock();
            if let Err(sig) = delivered {
                if w.was_woken() && !inner.items.is_empty() {
                    inner.poppers.wake_one();
                    drop(inner);
                    let _ = deliver_unblocks();
                }
                return Err(WaitFailure::Interrupted(sig));
            }
        }
    }
}

/// `Queue#num_waiting` -- how many threads are parked in `pop` (or, for a full
/// `SizedQueue`, in `push`) right now.
pub fn queue_num_waiting(q: &RQueue) -> i64 {
    let inner = q.inner.lock();
    (inner.poppers.len() + inner.pushers.len()) as i64
}

/// `Queue#clear` -- drop every queued element and let any back-pressured
/// pusher through. Answers nothing; the caller returns the queue.
pub fn queue_clear(q: &RQueue) -> Result<(), Signal> {
    let mut inner = q.inner.lock();
    let dropped = std::mem::take(&mut inner.items);
    inner.pushers.wake_all();
    drop(inner);
    // Outside the lock: releasing an element can run a finalizer.
    drop(dropped);
    deliver_unblocks()
}

pub fn queue_close(q: &RQueue) -> Result<(), Signal> {
    let mut inner = q.inner.lock();
    inner.closed = true;
    // Every parked thread has to see it: a popper drains or answers nil, a
    // pusher raises.
    inner.poppers.wake_all();
    inner.pushers.wake_all();
    drop(inner);
    deliver_unblocks()
}

pub fn queue_closed(q: &RQueue) -> bool {
    q.inner.lock().closed
}

pub fn queue_len(q: &RQueue) -> i64 {
    q.inner.lock().items.len() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn queue_rendezvous_and_close_semantics() {
        let q_val = queue_new();
        let RubyValue::Queue(q) = &q_val else {
            panic!()
        };
        queue_push(q, RubyValue::Int(1), Patience::Forever).unwrap();
        queue_push(q, RubyValue::Int(2), Patience::Forever).unwrap();
        assert_eq!(queue_len(q), 2);
        assert!(matches!(
            queue_pop(q, Patience::Forever),
            Ok(Some(RubyValue::Int(1)))
        ));
        queue_close(q).unwrap();
        assert!(
            queue_push(q, RubyValue::Int(3), Patience::Forever).is_err(),
            "push to closed queue"
        );
        // Closed queues still DRAIN before returning nil.
        assert!(matches!(
            queue_pop(q, Patience::Forever),
            Ok(Some(RubyValue::Int(2)))
        ));
        assert!(matches!(queue_pop(q, Patience::Forever), Ok(None)));
    }

    #[test]
    fn mutex_error_semantics_match_cruby() {
        let m_val = mutex_new();
        let RubyValue::Mutex(m) = &m_val else {
            panic!()
        };
        assert_eq!(
            mutex_unlock(m).unwrap_err(),
            "Attempt to unlock a mutex which is not locked"
        );
        mutex_lock(m).unwrap();
        assert!(mutex_locked(m));
        assert!(mutex_owned(m));
        assert!(matches!(
            mutex_lock(m),
            Err(WaitFailure::Thread("deadlock; recursive locking"))
        ));
        mutex_unlock(m).unwrap();
        assert!(!mutex_locked(m));
    }

    /// `execution_id` (the Mutex-ownership key) is a thread-local read:
    /// stable within one OS thread, distinct across OS threads.
    #[test]
    fn execution_ids_isolate_per_bare_os_thread() {
        let main_a = execution_id();
        let main_b = execution_id();
        assert_eq!(main_a, main_b, "stable within a thread");
        let t1 = std::thread::spawn(execution_id).join().unwrap();
        let t2 = std::thread::spawn(execution_id).join().unwrap();
        assert_ne!(t1, main_a);
        assert_ne!(t2, main_a);
        assert_ne!(t1, t2);
    }

    /// An empty `Queue#pop` parks a bare OS thread; a push from ANOTHER
    /// bare OS thread wakes it with the value.
    #[test]
    fn queue_pop_parks_and_wakes_across_bare_os_threads() {
        let q_val = queue_new();
        let RubyValue::Queue(q) = &q_val else {
            panic!()
        };
        let q2 = q.clone();
        let popper = std::thread::spawn(move || queue_pop(&q2, Patience::Forever));
        // Let the popper reach the parked wait before the push.
        std::thread::sleep(Duration::from_millis(20));
        queue_push(q, RubyValue::Int(7), Patience::Forever).unwrap();
        assert!(matches!(
            popper.join().unwrap(),
            Ok(Some(RubyValue::Int(7)))
        ));
    }

    /// A contended Ruby `Mutex` blocks a bare OS thread until the owning
    /// THREAD unlocks, and ownership (keyed by per-thread execution id)
    /// transfers to the waiter.
    #[test]
    fn mutex_token_hands_off_across_bare_os_threads() {
        let m_val = mutex_new();
        let RubyValue::Mutex(m) = &m_val else {
            panic!()
        };
        mutex_lock(m).unwrap();
        let m2 = m.clone();
        let waiter = std::thread::spawn(move || {
            mutex_lock(&m2).unwrap();
            let owned = mutex_owned(&m2);
            mutex_unlock(&m2).unwrap();
            owned
        });
        std::thread::sleep(Duration::from_millis(20));
        mutex_unlock(m).unwrap();
        assert!(
            waiter.join().unwrap(),
            "the waiter thread must own the mutex after the handoff"
        );
    }
}
