//! `Thread`/`Mutex`/`Queue` -- Ruby's threading surface over REAL OS
//! threads (8MiB stacks, one per `Thread.new`), truly parallel by default:
//! per-object `Arc`/`parking_lot::Mutex` state carries memory
//! safety, and per-builtin-op atomicity matches the granularity CRuby's
//! GVL actually guarantees for its C-implemented methods. `ZEO_GVL=1`
//! arms the opt-in serialized scheduling mode (see `gvl`). Asynchronous
//! interrupts (`#kill`/`#raise`) deliver at `check_ints` checkpoints --
//! loop back-edges, method prologues, block exits, and every blocking
//! primitive here.
//!
//! Error contract, verified against CRuby `thread.c`/`thread_sync.c`: an
//! uncaught exception inside a Thread is
//! STORED and re-raised in whoever calls `#join`/`#value` (`thread.c:1195`)
//! AND, separately, reported to stderr as the thread terminates unless
//! `report_on_exception` is off for it -- a program can see both; Ruby
//! `Mutex` is NOT reentrant and ownership is per-execution-
//! context (`ec_serial`, `thread_sync.c:9`) -- relock by the owner raises
//! `ThreadError: "deadlock; recursive locking"`, foreign/idle unlock raises
//! too; `Queue#pop` on a closed empty queue returns nil, `#push` to a
//! closed queue raises `ClosedQueueError` (`thread_sync.c:969,1034`). All
//! exception CONSTRUCTION happens in codegen (the `IndexError` division of
//! labor); runtime functions return `Err(message)` / enums.
//!
//! The Ruby `Mutex` is an OWNER CELL plus condvar (not a Rust mutex whose
//! RAII guard can't span Ruby's split `lock`/`unlock` calls -- a guard is
//! lifetime-bound to the locking scope; Ruby's isn't): `lock` parks on the
//! condvar until the cell reads `None`, `unlock` clears it and wakes one
//! waiter. Owner identity for the error semantics comes from
//! [`execution_id`], a lazily-assigned per-thread id -- per-EXECUTION-
//! CONTEXT like CRuby's `ec_serial`.

use crate::{RubyValue, Signal, Symbol};
use parking_lot::Mutex as PlMutex;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

/// A pending asynchronous interrupt delivered by `Thread#kill`/`#raise`. It is
/// noticed at the next interruption CHECKPOINT the target thread reaches (an
/// empty `Queue#pop`, which the corpus uses as the deterministic delivery
/// point); the target then unwinds, running its `ensure` blocks.
enum InterruptKind {
    /// `Thread#kill`/`#exit`/`#terminate` -- unwind and die silently. Carried
    /// as an `Exception` (NOT a `StandardError`), so a bare `rescue` does not
    /// swallow it; the `was_killed` flag makes termination authoritative even
    /// past a `rescue Exception`.
    Kill,
    /// `Thread#raise(exc)` -- inject `exc`, which an ordinary `rescue` catches.
    Raise(RubyValue),
}

/// A unique id per execution context (the main coroutine, each Thread) --
/// CRuby's `ec_serial` analogue, backing `Mutex` ownership.
fn execution_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    std::thread_local!(static ID: u64 = NEXT.fetch_add(1, Ordering::Relaxed));
    ID.with(|id| *id)
}

// ---------------------------------------------------------------------------
// Thread
// ---------------------------------------------------------------------------

enum ThreadState {
    Running(std::thread::JoinHandle<Result<RubyValue, Signal>>),
    /// Cached after the first `join`/`value`, so repeats see the same
    /// outcome (CRuby: `join` on a dead thread returns immediately; the
    /// stored exception re-raises on EVERY join).
    Done(Result<RubyValue, Signal>),
}

pub struct ThreadData {
    state: PlMutex<Option<ThreadState>>,
    /// `Thread#name`/`name=` -- nil until set.
    name: PlMutex<Option<String>>,
    /// `Thread#report_on_exception` -- CRuby defaults this to true.
    report_on_exception: AtomicBool,
    /// `Thread#abort_on_exception` -- CRuby defaults this to false. Set, an
    /// uncaught exception in this thread takes the whole process down instead
    /// of dying quietly with the thread (minitest's parallel workers set it).
    abort_on_exception: AtomicBool,
    /// `Thread#[]`/`#[]=` storage for this thread's ROOT fiber. CRuby scopes
    /// this per-FIBER: the RUNNING fiber's map rides in the EC bundle
    /// ([`swap_fiber_locals`]), seeded from this field outside any fiber, and
    /// a fresh empty map inside one -- so a fiber's writes die with it.
    /// Cross-thread access (`other[:k]`) reads the other thread's root map, a
    /// documented narrowing (CRuby reads its current fiber's).
    locals: FiberLocals,
    /// `Thread#thread_variable_get`/`set` storage -- genuinely per-thread.
    tvars: PlMutex<HashMap<Symbol, RubyValue>>,
    /// The main thread never holds a join handle yet is always "running"; this
    /// flag lets `#status`/`#alive?` answer for it without a handle.
    is_main: bool,
    /// A pending `Thread#kill`/`#raise`, taken at the next checkpoint.
    interrupt: PlMutex<Option<InterruptKind>>,
    /// Whether this thread's body has reached a checkpoint yet. CRuby has
    /// NO checkpoint between thread start and the body's first back-edge
    /// or call, so an interrupt posted before the body runs is always
    /// delivered INSIDE the body's own protection (`Thread.new { begin
    /// .. rescue .. end }` catches a pre-start `#raise`). zeo's block
    /// prologue checkpoints before the first user statement, outside that
    /// protection -- so the FIRST checkpoint a spawned thread reaches
    /// only marks arrival, and delivery starts at the second.
    body_entered: AtomicBool,
    /// This thread's scheduling ctx, registered by its first interruptible
    /// sleep -- lets `#kill`/`#raise` wake exactly this sleeper instead of
    /// waiting out the timeout.
    ctx: PlMutex<Option<std::sync::Arc<crate::gvl::ThreadCtx>>>,
    /// Set by `#kill`; makes the thread's outcome a silent `nil` no matter what
    /// the unwinding exception was (so even a `rescue Exception` can't keep a
    /// killed thread alive).
    was_killed: AtomicBool,
    /// `.frozen?` state -- flag-only (a frozen Thread still runs, joins, and
    /// answers reflection in CRuby; only `#[]=`/`#name=`-style mutations
    /// check it, audited with the mutator family).
    frozen: AtomicBool,
    /// `file:line` where `Thread.new` was called -- shown in `#inspect`
    /// (`#<Thread:0xADDR file:line status>`). `None` for the main thread.
    origin: Option<String>,
    /// `Thread#priority`/`#priority=` -- stored and read back, never acted on.
    /// CRuby's is advisory too: on the platforms where `setpriority` needs
    /// privileges it also only records the number.
    priority: AtomicI64,
    /// Set while this thread is parked inside `Thread.stop`, cleared by
    /// `#wakeup`/`#run` -- what `#stop?` reports for a live thread.
    stopped: AtomicBool,
    /// How deep this thread sits inside blocking primitives -- a Queue pop, a
    /// contended Mutex, `sleep`, a `#join`, an IO syscall. Non-zero is what
    /// makes `#status` answer "sleep", which is the word CRuby gives all of
    /// them. It cannot ride on `stopped`: `thread_stop_current` LOOPS on that
    /// latch, so a blocking primitive that set it would park the thread.
    ///
    /// A counter rather than a flag, because blocking nests and an inner
    /// guard must not un-block the outer one.
    blocking: AtomicU64,
    /// The OS thread id, recorded by the thread ITSELF at start (no other
    /// thread can read it). Zero until then, which is what makes
    /// `#native_thread_id` answer nil for a thread that never ran.
    native_id: AtomicU64,
    /// This thread's class -- `Thread` for all but `Process.detach`'s
    /// answer, which CRuby RETAGS to `Process::Waiter` after creation
    /// (`process.c` `rb_detach_process`). Written once, right after spawn.
    class_id: AtomicU32,
}

pub type RThread = Arc<ThreadData>;

/// `Thread.report_on_exception` -- the process-wide default each new thread
/// copies at spawn (true, as in CRuby). It lives here, beside the per-thread
/// flag it seeds, so `ThreadData::build` can read it; `Thread`'s class-method
/// rows are just accessors over it.
static REPORT_ON_EXCEPTION: AtomicBool = AtomicBool::new(true);

pub fn report_on_exception_default() -> bool {
    REPORT_ON_EXCEPTION.load(Ordering::Relaxed)
}

pub fn set_report_on_exception_default(on: bool) {
    REPORT_ON_EXCEPTION.store(on, Ordering::Relaxed);
}

/// `Thread.abort_on_exception` -- the process-wide default each new thread
/// copies at spawn. False, as in CRuby: a thread that dies of an uncaught
/// exception normally takes only itself down.
static ABORT_ON_EXCEPTION: AtomicBool = AtomicBool::new(false);

pub fn abort_on_exception_default() -> bool {
    ABORT_ON_EXCEPTION.load(Ordering::Relaxed)
}

pub fn set_abort_on_exception_default(on: bool) {
    ABORT_ON_EXCEPTION.store(on, Ordering::Relaxed);
}

impl ThreadData {
    fn build(state: Option<ThreadState>, is_main: bool, origin: Option<String>) -> RThread {
        Arc::new(ThreadData {
            state: PlMutex::new(state),
            name: PlMutex::new(None),
            report_on_exception: AtomicBool::new(report_on_exception_default()),
            abort_on_exception: AtomicBool::new(abort_on_exception_default()),
            locals: Arc::new(PlMutex::new(HashMap::new())),
            tvars: PlMutex::new(HashMap::new()),
            is_main,
            interrupt: PlMutex::new(None),
            body_entered: AtomicBool::new(is_main),
            ctx: PlMutex::new(None),
            was_killed: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            origin,
            priority: AtomicI64::new(0),
            stopped: AtomicBool::new(false),
            blocking: AtomicU64::new(0),
            native_id: AtomicU64::new(0),
            class_id: AtomicU32::new(zeo_abi::THREAD_CLASS.0),
        })
    }

    /// `Thread#frozen?` -- see the `frozen` field.
    pub fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::Relaxed)
    }

    /// `Thread#freeze`'s storage half; repeat calls are harmless no-ops.
    pub fn set_frozen(&self) {
        self.frozen.store(true, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// The live-thread registry (`Thread.list`)
// ---------------------------------------------------------------------------

/// Every thread ever spawned (plus main), held WEAKLY so a finished, dropped
/// thread leaves the list on its own. `Thread.list` upgrades and filters to
/// the ones still alive.
static LIVE: OnceLock<PlMutex<Vec<Weak<ThreadData>>>> = OnceLock::new();

fn live() -> &'static PlMutex<Vec<Weak<ThreadData>>> {
    LIVE.get_or_init(|| PlMutex::new(Vec::new()))
}

fn register_live(t: &RThread) {
    live().lock().push(Arc::downgrade(t));
}

/// `Thread.list` -- main plus every still-running spawned thread (a joined or
/// finished thread is excluded, matching CRuby's "live threads" contract).
/// Prunes dead weak refs as a side effect.
pub fn thread_list() -> Vec<RubyValue> {
    // Make sure main is registered even if no thread was ever spawned.
    let _ = main_thread();
    let mut guard = live().lock();
    guard.retain(|w| w.strong_count() > 0);
    guard
        .iter()
        .filter_map(|w| w.upgrade())
        .filter(thread_alive)
        .map(RubyValue::Thread)
        .collect()
}

/// A forked child has the calling thread alone: every other `Thread` object it
/// inherited is of a thread that is not there, and dead.
pub(crate) fn after_fork_in_child() {
    // `try_lock` throughout: a lock some other thread held at the fork is
    // never going to be released.
    let Some(live) = live().try_lock() else {
        return;
    };
    for t in live.iter().filter_map(Weak::upgrade) {
        if t.is_main || is_current_thread(&t) {
            continue;
        }
        if let Some(mut state) = t.state.try_lock() {
            let gone = state.replace(ThreadState::Done(Ok(RubyValue::Nil)));
            // The handle names a thread of the parent's; there is nothing
            // here to detach.
            std::mem::forget(gone);
        }
    }
}

/// How many Ruby threads are alive -- main plus every still-running spawned
/// one. The deadlock verdict's denominator: [`crate::gvl::Gvl::live_members`]
/// counts only threads that installed a scheduling CONTEXT, and a thread
/// installs one lazily, the first time it sleeps or waits. A runnable thread
/// that has never waited is therefore invisible there, and calling that a
/// deadlock declares one while the thread about to push is still running --
/// which is what minitest's parallel executor does on every run.
pub fn live_thread_count() -> usize {
    let _ = main_thread();
    let mut guard = live().lock();
    guard.retain(|w| w.strong_count() > 0);
    guard
        .iter()
        .filter_map(|w| w.upgrade())
        .filter(thread_alive)
        .count()
}

/// The main thread's `Thread` object -- one process-wide instance, so
/// `Thread.main` and a top-level `Thread.current` are the same identity.
static MAIN_THREAD: OnceLock<RThread> = OnceLock::new();

fn main_thread() -> RThread {
    MAIN_THREAD
        .get_or_init(|| {
            let m = ThreadData::build(None, true, None);
            register_live(&m);
            m
        })
        .clone()
}

std::thread_local!(static CURRENT: PlMutex<Option<RThread>> = const { PlMutex::new(None) });

/// The [`execution_id`] of the OS thread running the program's toplevel. Zero
/// until a program starts, which is never in a unit test -- see
/// [`is_ruby_thread`]. `execution_id` counts from 1, so zero is unambiguous.
static MAIN_EXECUTION: AtomicU64 = AtomicU64::new(0);

/// Marks this OS thread as the one the toplevel runs on. Called once, from
/// `exec::run_main`'s program closure, which both backends enter through.
pub fn claim_main_os_thread() {
    MAIN_EXECUTION.store(execution_id(), Ordering::Relaxed);
}

/// Whether the current OS thread is a Ruby thread: a `Thread.new` body, or the
/// one running the toplevel.
///
/// A bare OS thread the runtime spawned for its own purposes is NOT one, and
/// the difference matters to deadlock detection -- such a thread can push to a
/// Queue that a Ruby thread is parked on, so counting its wait against the
/// Ruby thread total reports a deadlock that a live producer is about to end.
pub fn is_ruby_thread() -> bool {
    CURRENT.with(|c| c.lock().is_some()) || execution_id() == MAIN_EXECUTION.load(Ordering::Relaxed)
}

/// The calling OS thread's `Thread` object, or `None` when it is one the
/// runtime spawned for its own purposes. Unlike [`thread_current`] this never
/// mints the main thread for a bare worker, and it survives TLS teardown.
fn current_thread_opt() -> Option<RThread> {
    match CURRENT.try_with(|c| c.lock().clone()) {
        Ok(Some(t)) => Some(t),
        Ok(None) if execution_id() == MAIN_EXECUTION.load(Ordering::Relaxed) => Some(main_thread()),
        _ => None,
    }
}

/// Marks the calling Ruby thread blocked for as long as it lives -- see
/// [`ThreadData::blocking`]. Taken by [`crate::gvl::without_gvl`], the wrapper
/// a primitive that is about to block goes through, so one site covers
/// `sleep`, `#join`, ConditionVariable, the Ractor ports and the IO syscalls.
/// Mutex and the queues take it themselves, and only once they have to wait.
pub struct BlockGuard(Option<RThread>);

pub fn block_guard() -> BlockGuard {
    let t = current_thread_opt();
    if let Some(t) = &t {
        t.blocking.fetch_add(1, Ordering::Relaxed);
    }
    BlockGuard(t)
}

impl Drop for BlockGuard {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            t.blocking.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// Whether `t` is asleep: parked in `Thread.stop`, or inside a blocking
/// primitive. CRuby reports both as "sleep".
fn thread_is_asleep(t: &RThread) -> bool {
    t.stopped.load(Ordering::Relaxed) || t.blocking.load(Ordering::Relaxed) > 0
}

/// One fiber's `Thread#[]` storage -- shared by handle so the root fiber's
/// map IS the thread's [`ThreadData::locals`] field.
pub type FiberLocals = Arc<PlMutex<HashMap<Symbol, RubyValue>>>;

std::thread_local!(static FIBER_LOCALS: PlMutex<Option<FiberLocals>> = const { PlMutex::new(None) });

/// Install the entering fiber's `Thread#[]` map, returning the suspended
/// one -- an [`crate::ec::swap`] member. `None` restores "not yet bound":
/// the next access re-seeds from the current thread's root map.
pub fn swap_fiber_locals(new: Option<FiberLocals>) -> Option<FiberLocals> {
    FIBER_LOCALS.with(|s| std::mem::replace(&mut *s.lock(), new))
}

fn is_current_thread(t: &RThread) -> bool {
    CURRENT.with(|c| match &*c.lock() {
        Some(cur) => Arc::ptr_eq(cur, t),
        None => t.is_main,
    })
}

/// [`is_current_thread`] for the builtin rows -- `Thread#raise` at yourself
/// delivers synchronously, and `Thread#join` on yourself is a `ThreadError`.
pub fn is_current_thread_pub(t: &RThread) -> bool {
    is_current_thread(t)
}

/// The map a `Thread#[]`-family call on `t` reads: the RUNNING fiber's map
/// when `t` is the current thread (seeded from the root map outside any
/// fiber), `t`'s root map cross-thread.
fn locals_of(t: &RThread) -> FiberLocals {
    if !is_current_thread(t) {
        return t.locals.clone();
    }
    FIBER_LOCALS.with(|s| s.lock().get_or_insert_with(|| t.locals.clone()).clone())
}

/// `Thread.current` -- the running thread's object, or the main thread's when
/// called outside any spawned coroutine.
pub fn thread_current() -> RubyValue {
    let here = CURRENT.with(|c| c.lock().clone());
    RubyValue::Thread(here.unwrap_or_else(main_thread))
}

/// `Thread.main` -- the process's main thread object.
pub fn thread_main() -> RubyValue {
    RubyValue::Thread(main_thread())
}

/// `Thread.pass` -- give up the current quantum; nil.
pub fn thread_pass() -> RubyValue {
    // Armed Gvl: rejoin the back of the FIFO queue (a real handoff);
    // parallel: a plain OS yield is all "pass" can mean.
    crate::gvl::process_gvl().yield_now();
    std::thread::yield_now();
    RubyValue::Nil
}

/// `Thread.new(*args) { |*params| ... }` -- `args` pass through to the
/// block's params (bound leniently by the ordinary Proc machinery),
/// matching CRuby.
pub fn thread_new(block: RubyValue, args: Vec<RubyValue>) -> RubyValue {
    let body = block.as_proc_unchecked();
    let origin = crate::frames::current_location().map(|(f, l)| format!("{f}:{l}"));
    let data = ThreadData::build(None, false, origin);
    register_live(&data);
    let for_thread = data.clone();
    // A spawned Thread belongs to the ractor that spawned it (CRuby's
    // threads-within-a-ractor model), so `Ractor.current` and the port
    // creator guards keep answering inside the child.
    let parent_ractor = crate::ractor::current_ractor();
    // CRuby's `Thread.new` returns with the thread already RUNNING (the
    // creator waits for the new thread to start), which is what makes
    // `Thread.new { .. }; Thread.pass` a reliable handoff rather than a
    // race. Without the latch a `#kill` posted right after the spawn was
    // delivered at the body's first `check_ints`, before its first
    // statement -- and the `ensure` the golden asserts never ran.
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let run = move || {
        // Record identity so `Thread.current` inside the body finds THIS
        // thread rather than falling through to main.
        crate::ractor::install_current_ractor(parent_ractor);
        CURRENT.with(|c| *c.lock() = Some(for_thread.clone()));
        for_thread.native_id.store(native_id(), Ordering::Relaxed);
        // The frame stack needs no management here: this closure runs on
        // a brand-new OS thread whose `frames` TLS starts empty.
        let result = body.call(&args);
        // Suspended fibers this thread created are torn down here, while
        // its thread-locals are alive (see `fiber::terminate_thread_fibers`).
        crate::fiber::terminate_thread_fibers();
        crate::builtins::enumerator::terminate_thread_enum_fibers();
        // A killed thread dies silently with a nil value, whatever exception
        // unwound it (its `ensure` blocks already ran during that unwind).
        if for_thread.was_killed.load(Ordering::Relaxed) {
            return Ok(RubyValue::Nil);
        }
        if let Err(Signal::Raise(exc)) = &result {
            report_terminated(&for_thread, exc);
        }
        result
    };
    // A real OS thread: CRuby-sized 8MiB stack, its own scheduling ctx
    // attached to the process Gvl, the (usually disabled, hence free) Gvl
    // held for the body's duration -- released even on panic via the guard.
    // BEFORE the spawn -- see `gvl::note_thread_spawn`. From here on nothing
    // may take the sole-thread ivar path.
    crate::gvl::note_thread_spawn();
    let handle = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let _ctx = crate::gvl::install_ctx();
            // Under an ARMED Gvl the creator is still holding it here, so
            // the latch has to be released BEFORE the wait for it -- and
            // it need not be later, because a real Gvl makes `Thread.pass`
            // the handoff CRuby's is. In the parallel mode `hold` is free,
            // so the latch waits for the body to be genuinely runnable.
            let gvl = crate::gvl::process_gvl();
            if gvl.is_armed() {
                let _ = started_tx.send(());
                let _held = gvl.hold();
                return run();
            }
            let _held = gvl.hold();
            let _ = started_tx.send(());
            run()
        })
        .expect("spawning a Ruby Thread's OS thread");
    *data.state.lock() = Some(ThreadState::Running(handle));
    let _ = started_rx.recv();
    RubyValue::Thread(data)
}

// ---------------------------------------------------------------------------
// Asynchronous interrupts (`Thread#kill`/`#raise`) and their checkpoints
// ---------------------------------------------------------------------------

/// `Thread#kill`/`#exit`/`#terminate` -- request the thread unwind and die. It
/// takes effect at the target's next checkpoint (or immediately, when it next
/// reaches one); `was_killed` makes the eventual outcome an authoritative nil.
pub fn thread_kill(t: &RThread) {
    t.was_killed.store(true, Ordering::Relaxed);
    if t.interrupt.lock().replace(InterruptKind::Kill).is_none() {
        crate::gvl::note_posted();
    }
    wake_target(t);
}

/// `Thread#raise(exc)` -- queue `exc` to be raised inside the target thread at
/// its next checkpoint, where an ordinary `rescue` can catch it. The main
/// thread is a first-class target: `check_ints` checkpoints run in its body
/// like any other thread's.
pub fn thread_raise(t: &RThread, exc: RubyValue) {
    if t.interrupt
        .lock()
        .replace(InterruptKind::Raise(exc))
        .is_none()
    {
        crate::gvl::note_posted();
    }
    wake_target(t);
}

/// Wake `t` if it registered an interruptible-sleep ctx (OS-thread mode) --
/// the queued interrupt delivers on its wake path rather than at timeout.
fn wake_target(t: &RThread) {
    if let Some(ctx) = &*t.ctx.lock() {
        ctx.wake();
    }
}

/// Register the calling OS thread's scheduling ctx on its own `ThreadData`
/// (main included, via the ordinary `Thread.current` fallback), so posters
/// can wake it -- `kernel_sleep`'s first os-mode call does this.
pub(crate) fn register_current_ctx(ctx: &std::sync::Arc<crate::gvl::ThreadCtx>) {
    let t = CURRENT
        .with(|c| c.lock().clone())
        .unwrap_or_else(main_thread);
    *t.ctx.lock() = Some(ctx.clone());
}

/// The `Exception` (deliberately NOT a `StandardError`) a `#kill` unwinds with.
/// Its message is irrelevant -- the `was_killed` flag turns the outcome into
/// nil regardless -- but its CLASS being `Exception` keeps a bare `rescue`
/// (which only catches `StandardError`) from swallowing the kill mid-unwind.
fn kill_signal() -> Signal {
    crate::dispatch::raise_error("Exception", String::new())
}

/// A checkpoint: if the CURRENT thread has a pending interrupt, take it and
/// return the `Signal` that delivers it (unwinding the thread's body). Called
/// from every blocking primitive that can park a thread indefinitely.
pub fn check_interrupt() -> Result<(), Signal> {
    // Outside any spawned coroutine the current thread IS main -- the same
    // fallback `Thread.current` makes, and what lets `Thread#raise` reach
    // the main thread's checkpoints.
    let t = CURRENT
        .with(|c| c.lock().clone())
        .unwrap_or_else(main_thread);
    deliver_pending(&t)
}

/// The EMITTED checkpoint's delivery half (`check_ints`): identical to
/// [`check_interrupt`], except a spawned thread's FIRST emitted checkpoint
/// -- its body's prologue, before the first user statement, outside any
/// `begin` the body opens -- only marks arrival, and delivery starts at
/// the second. CRuby has no instruction checkpoint there, so an interrupt
/// posted before the body runs is always delivered inside the body's own
/// protection. Blocking primitives keep the raw [`check_interrupt`]: a
/// `sleep` entry IS a delivery point in CRuby, first or not.
pub fn emitted_checkpoint() -> Result<(), Signal> {
    let t = CURRENT
        .with(|c| c.lock().clone())
        .unwrap_or_else(main_thread);
    if !t.body_entered.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    deliver_pending(&t)
}

fn deliver_pending(t: &RThread) -> Result<(), Signal> {
    // OS signals are the main thread's alone, whoever they landed on.
    if t.is_main && crate::builtins::signal::queued() {
        crate::builtins::signal::deliver()?;
    }
    let taken = t.interrupt.lock().take();
    if taken.is_some() {
        crate::gvl::note_consumed();
    }
    match taken {
        Some(InterruptKind::Kill) => Err(kill_signal()),
        Some(InterruptKind::Raise(exc)) => Err(Signal::Raise(exc)),
        None => Ok(()),
    }
}

/// Whether the CURRENT thread has a pending interrupt (a cheap peek used inside
/// a condvar-wait loop before committing to `check_interrupt`'s take --
/// `queue_pop`'s here and the ractor port waits' in `ractor.rs`).
pub(crate) fn interrupt_pending() -> bool {
    let t = CURRENT
        .with(|c| c.lock().clone())
        .unwrap_or_else(main_thread);
    t.interrupt.lock().is_some() || (t.is_main && crate::builtins::signal::queued())
}

/// Wake the main thread if it is parked, for the signal waker. Answers whether
/// it is inside a blocking primitive, where a system call may need
/// interrupting too. `try_lock` because the lock's holder is awake.
pub(crate) fn wake_main_if_blocked() -> bool {
    let Some(t) = MAIN_THREAD.get() else {
        return false;
    };
    if !thread_is_asleep(t) {
        return false;
    }
    if let Some(ctx) = t.ctx.try_lock().and_then(|c| c.clone()) {
        ctx.wake();
    }
    true
}

/// `Thread#pending_interrupt?` -- whether an asynchronous `#raise`/`#kill` is
/// queued for `t` and has not reached a checkpoint yet.
pub fn thread_pending_interrupt(t: &RThread) -> bool {
    t.interrupt.lock().is_some()
}

/// `Thread.pending_interrupt?` -- the same question about the caller.
pub fn current_pending_interrupt() -> bool {
    interrupt_pending()
}

// ---------------------------------------------------------------------------
// Scheduling state (`#priority`, `Thread.stop`/`#wakeup`/`#run`)
// ---------------------------------------------------------------------------

pub fn thread_priority(t: &RThread) -> i64 {
    t.priority.load(Ordering::Relaxed)
}

/// `Thread#priority=` -- stored, never acted on. Every thread here is a real
/// OS thread scheduled by the kernel, and CRuby's own priority is advisory on
/// the same platforms, so recording the number is the whole honest behavior.
pub fn thread_set_priority(t: &RThread, v: i64) {
    t.priority.store(v, Ordering::Relaxed);
}

/// `Thread.stop` -- park the caller until someone calls `#wakeup`/`#run` on
/// it. The park is the same interruptible sleep `Kernel#sleep` uses, so a
/// `#kill`/`#raise` still reaches a stopped thread.
pub fn thread_stop_current() -> Result<RubyValue, Signal> {
    // CRuby's `rb_thread_alone()` check, and NOT a deadlock verdict: only
    // another thread can call `#wakeup`, so with no other thread there is
    // nothing to wait for, and ruby says so before parking rather than
    // after. The two-line message is verbatim.
    if live_thread_count() <= 1 {
        return Err(crate::dispatch::raise_error(
            "ThreadError",
            "stopping only thread\n\tnote: use sleep to stop forever".to_string(),
        ));
    }
    let t = CURRENT
        .with(|c| c.lock().clone())
        .unwrap_or_else(main_thread);
    let ctx = crate::gvl::install_ctx();
    register_current_ctx(&ctx);
    t.stopped.store(true, Ordering::Relaxed);
    // A wake can arrive before the park starts (the flag inside `ThreadCtx`
    // is what keeps it from being lost), so loop on our own flag rather than
    // on the sleep's return.
    while t.stopped.load(Ordering::Relaxed) {
        // Before parking, for the reason `sleep_impl` documents: an interrupt
        // posted while this thread was starting up found no ctx to wake.
        crate::blocking_checkpoint()?;
        crate::gvl::without_gvl(|| ctx.sleep(None));
    }
    Ok(RubyValue::Nil)
}

/// `Thread#wakeup` -- clear the stop flag and wake the target. `Err` when the
/// thread is already dead, which CRuby reports as a `ThreadError`.
pub fn thread_wakeup(t: &RThread) -> Result<(), &'static str> {
    if !thread_alive(t) {
        return Err("killed thread");
    }
    t.stopped.store(false, Ordering::Relaxed);
    wake_target(t);
    Ok(())
}

/// `Thread#stop?` -- true while parked in `Thread.stop`, and always true for a
/// thread that has finished (CRuby counts dead as stopped).
pub fn thread_is_stopped(t: &RThread) -> bool {
    !thread_alive(t) || thread_is_asleep(t)
}

/// `Thread#native_thread_id` -- the OS-level id, which only the thread itself
/// can read, so it is recorded at start. `None` before that and for a thread
/// that has finished, matching CRuby's nil.
pub fn thread_native_id(t: &RThread) -> Option<u64> {
    if t.is_main {
        // Main never runs `thread_new`'s prologue; fill it in on first ask,
        // which is necessarily from main itself when it is the live thread.
        let _ = t
            .native_id
            .compare_exchange(0, native_id(), Ordering::Relaxed, Ordering::Relaxed);
    }
    if !thread_alive(t) {
        return None;
    }
    match t.native_id.load(Ordering::Relaxed) {
        0 => None,
        id => Some(id),
    }
}

/// This OS thread's kernel-visible id.
fn native_id() -> u64 {
    #[cfg(target_vendor = "apple")]
    {
        let mut id: u64 = 0;
        // SAFETY: the null pthread_t means "this thread"; `id` is a live u64.
        unsafe { libc::pthread_threadid_np(0, &mut id) };
        id
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        // SAFETY: `gettid` takes no arguments and cannot fail.
        (unsafe { libc::gettid() }) as u64
    }
}

/// `Thread.ignore_deadlock` -- stored, and nothing reads it: zeo runs real OS
/// threads with no deadlock detector to switch off, so a program that sets it
/// gets exactly the behavior it asked for.
static IGNORE_DEADLOCK: AtomicBool = AtomicBool::new(false);

pub fn ignore_deadlock() -> bool {
    IGNORE_DEADLOCK.load(Ordering::Relaxed)
}

pub fn set_ignore_deadlock(on: bool) {
    IGNORE_DEADLOCK.store(on, Ordering::Relaxed);
}

/// `Thread#[]`'s `fetch` twin -- the stored value, or `None` for a miss (the
/// caller supplies CRuby's default/block/`KeyError` handling).
pub fn thread_local_fetch(t: &RThread, key: Symbol) -> Option<RubyValue> {
    locals_of(t).lock().get(&key).cloned()
}

/// `Thread#status` -- "run" while alive, `false` after a clean finish, `nil`
/// after one that ended in an exception. (We can only observe the exit code
/// once the outcome is cached, i.e. after a `join`; before that a finished
/// thread still reads "run", since the outcome isn't observable until
/// joined.)
pub fn thread_status(t: &RThread) -> RubyValue {
    // The main thread reads its state like any other: CRuby reports a main
    // blocked on a Queue or a `sleep` as "sleep" too.
    reap_if_finished(t);
    match &*t.state.lock() {
        Some(ThreadState::Running(_)) | None => {
            // A thread parked in `Thread.stop`, or inside a blocking
            // primitive, reports "sleep" -- CRuby's `THREAD_STOPPED` /
            // `THREAD_STOPPED_FOREVER` both do.
            let word = match thread_is_asleep(t) {
                true => "sleep",
                false => "run",
            };
            RubyValue::Str(crate::string_new(word.to_string()))
        }
        Some(ThreadState::Done(Ok(_))) => RubyValue::Bool(false),
        Some(ThreadState::Done(Err(_))) => RubyValue::Nil,
    }
}

pub fn thread_name(t: &RThread) -> RubyValue {
    match &*t.name.lock() {
        Some(n) => RubyValue::Str(crate::string_new(n.clone())),
        None => RubyValue::Nil,
    }
}

pub fn thread_set_name(t: &RThread, name: Option<String>) {
    *t.name.lock() = name;
}

/// `Thread#inspect` -- `#<Thread:0xADDR file:line status>`, CRuby's shape,
/// including the `Thread.new` call site (the main thread has none). Shared
/// with the at-termination report, which names the thread the same way.
///
/// `status` is the caller's word rather than [`thread_alive`]'s, because a
/// thread reporting its OWN uncaught exception is plainly still running even
/// though its state cell may not hold the join handle yet -- `Thread.new`
/// fills that in after `spawn` returns, which the body can outrun.
pub fn thread_inspect(t: &RThread, status: &str) -> String {
    let addr = Arc::as_ptr(t) as usize;
    let origin = thread_origin(t).map_or_else(String::new, |o| format!(" {o}"));
    format!("#<Thread:0x{addr:016x}{origin} {status}>")
}

/// CRuby reports a thread that dies of an uncaught exception to stderr as it
/// terminates -- the thread's own `#inspect`, then the ordinary uncaught
/// report -- unless `report_on_exception` is off for it. This happens whether
/// or not anyone later joins: a `#join` re-raise and this report are separate
/// mechanisms, and a program can see both.
///
/// A `SystemExit` is not a failure of the thread at all: `exit` ends the
/// PROGRAM from wherever it is called, so it goes to the main thread to unwind
/// from there, and nothing is reported.
fn report_terminated(t: &RThread, exc: &RubyValue) {
    if !t.is_main && crate::builtins::kernel::system_exit_status(exc).is_some() {
        thread_raise(&main_thread(), exc.clone());
        return;
    }
    if t.report_on_exception.load(Ordering::Relaxed) {
        let preamble = format!(
            "{} terminated with exception (report_on_exception is true):",
            thread_inspect(t, "run")
        );
        crate::builtins::exception::report_exception(exc, Some(&preamble));
    }
    // `abort_on_exception` is the separate, louder flag: CRuby carries the
    // exception into the MAIN thread, which then dies of it. There is no main
    // thread to re-raise into from here, so the effect is produced directly --
    // the ordinary uncaught report, `at_exit` handlers, exit 1 -- which is
    // what the main thread's own death would have printed and returned.
    if t.abort_on_exception.load(Ordering::Relaxed)
        || (ABORT_ON_EXCEPTION.load(Ordering::Relaxed) && !t.is_main)
    {
        if !t.report_on_exception.load(Ordering::Relaxed) {
            crate::builtins::exception::report_exception(exc, None);
        }
        crate::run_at_exit(Some(exc.clone()));
        std::process::exit(1);
    }
}

/// The `Thread.new` call site (`file:line`) that `#inspect` shows. `None` for
/// the main thread.
pub fn thread_origin(t: &RThread) -> Option<String> {
    t.origin.clone()
}

pub fn thread_report_on_exception(t: &RThread) -> bool {
    t.report_on_exception.load(Ordering::Relaxed)
}

pub fn thread_set_report_on_exception(t: &RThread, v: bool) {
    t.report_on_exception.store(v, Ordering::Relaxed);
}

pub fn thread_abort_on_exception(t: &RThread) -> bool {
    t.abort_on_exception.load(Ordering::Relaxed)
}

pub fn thread_set_abort_on_exception(t: &RThread, v: bool) {
    t.abort_on_exception.store(v, Ordering::Relaxed);
}

/// The thread's class -- `Thread`, or `Process::Waiter` once
/// [`retag_process_waiter`] ran. What `RubyValue::class_id` reports.
pub fn thread_class_id(t: &RThread) -> zeo_abi::ClassId {
    zeo_abi::ClassId(t.class_id.load(Ordering::Relaxed))
}

/// `Process.detach`'s retag -- CRuby swaps the watcher thread's class
/// pointer to `Process::Waiter` right after creating it.
pub(crate) fn retag_process_waiter(t: &RThread) {
    t.class_id
        .store(zeo_abi::PROCESS_WAITER_CLASS.0, Ordering::Relaxed);
}

/// `Thread#[]` -- a fiber-local value, or nil.
pub fn thread_local_get(t: &RThread, key: Symbol) -> RubyValue {
    locals_of(t)
        .lock()
        .get(&key)
        .cloned()
        .unwrap_or(RubyValue::Nil)
}

pub fn thread_local_set(t: &RThread, key: Symbol, value: RubyValue) {
    locals_of(t).lock().insert(key, value);
}

pub fn thread_local_key(t: &RThread, key: Symbol) -> bool {
    locals_of(t).lock().contains_key(&key)
}

pub fn thread_local_keys(t: &RThread) -> Vec<RubyValue> {
    locals_of(t)
        .lock()
        .keys()
        .map(|k| RubyValue::Symbol(*k))
        .collect()
}

pub fn thread_variable_get(t: &RThread, key: Symbol) -> RubyValue {
    t.tvars.lock().get(&key).cloned().unwrap_or(RubyValue::Nil)
}

pub fn thread_variable_set(t: &RThread, key: Symbol, value: RubyValue) {
    t.tvars.lock().insert(key, value);
}

pub fn thread_variable_key(t: &RThread, key: Symbol) -> bool {
    t.tvars.lock().contains_key(&key)
}

pub fn thread_variable_keys(t: &RThread) -> Vec<RubyValue> {
    t.tvars
        .lock()
        .keys()
        .map(|k| RubyValue::Symbol(*k))
        .collect()
}

/// Blocks until the thread finishes, then returns its stored outcome --
/// `Err(Signal)` re-raises in the CALLER, CRuby's `thread_join` semantics.
/// A Rust PANIC inside the thread propagates here with its original
/// payload (same whole-process posture as every other runtime panic).
/// `join` and `value` share this; only what the codegen arm does with the
/// `Ok` differs (`join` -> the thread itself, `value` -> the block's
/// result).
pub fn thread_outcome(t: &RThread) -> Result<RubyValue, Signal> {
    // Take the handle OUT of the lock before joining: a concurrent joiner
    // must be able to lock the state slot while we block in join.
    let taken = t.state.lock().take();
    match taken {
        Some(ThreadState::Running(handle)) => {
            // The joiner must not sit on an ARMED Gvl across the blocking
            // join -- the target needs it to finish (the release is free
            // when the Gvl is disabled, the default).
            let joined = crate::gvl::without_gvl(|| handle.join());
            let outcome = match joined {
                Ok(result) => result,
                Err(panic_payload) => std::panic::resume_unwind(panic_payload),
            };
            *t.state.lock() = Some(ThreadState::Done(outcome.clone()));
            outcome
        }
        Some(ThreadState::Done(outcome)) => {
            *t.state.lock() = Some(ThreadState::Done(outcome.clone()));
            outcome
        }
        // Another coroutine is currently INSIDE `handle.join()` for this
        // same thread (it took the handle; the state slot is empty until it
        // stores `Done`). CRuby lets every joiner wait and hand each the
        // same outcome -- poll for the first joiner's stored result, the
        // same 2ms cadence the queue waits use. (If the target PANICKED,
        // the first joiner re-threw and the process is already dying;
        // spinning here briefly is moot.)
        None => loop {
            if let Some(ThreadState::Done(outcome)) = &*t.state.lock() {
                return outcome.clone();
            }
            crate::gvl::process_gvl()
                .without(|| std::thread::sleep(std::time::Duration::from_millis(2)));
        },
    }
}

/// `Thread#join(limit = nil)`.
///
/// `Ok(false)` = the limit expired with the thread still running, which is
/// CRuby's `nil` return. A finished thread re-raises whatever it stored,
/// through `thread_outcome`.
///
/// Joining YOURSELF is a `ThreadError`, not a wait: nobody is left to
/// finish the thread being waited on, and `Thread.main.join` from the main
/// thread is the same statement said differently. A wait would park forever.
pub fn thread_join(t: &RThread, limit: Option<std::time::Duration>) -> Result<bool, Signal> {
    if is_current_thread(t) {
        return Err(crate::dispatch::raise_error(
            "ThreadError",
            "Target thread must not be current thread".to_string(),
        ));
    }
    let Some(limit) = limit else {
        // `pthread_join` cannot be interrupted, so the wait for a thread that
        // is still running polls, and only the reaping below joins. Without
        // it a main thread in `workers.each(&:join)` never saw a signal.
        let mut slice = std::time::Duration::from_micros(20);
        while !thread_finished(t) && t.state.lock().is_some() {
            check_interrupt()?;
            crate::gvl::without_gvl(|| std::thread::sleep(slice));
            slice = (slice * 2).min(std::time::Duration::from_micros(500));
        }
        // The thread may have ended by sending this one an exception -- `exit`
        // does -- which is then the same one the outcome holds.
        check_interrupt()?;
        thread_outcome(t)?;
        return Ok(true);
    };
    // A limited join polls rather than blocking: the outcome has to be
    // re-raised the moment it exists, and the deadline has to be honoured
    // even when it never does.
    let deadline = std::time::Instant::now() + limit;
    loop {
        // `thread_alive` is the wrong test here: the state stays `Running`
        // until somebody CONSUMES the handle, so a finished thread still
        // reads alive and every limited join answered nil.
        if thread_finished(t) {
            check_interrupt()?;
            thread_outcome(t)?;
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        check_interrupt()?;
        let slice = std::time::Duration::from_millis(1)
            .min(deadline.saturating_duration_since(std::time::Instant::now()));
        crate::gvl::without_gvl(|| std::thread::sleep(slice));
    }
}

/// Whether the thread's body has RUN OUT, which `thread_alive` cannot
/// answer: the state stays `Running` until a joiner consumes the handle, so
/// a thread that has finished still reads alive there.
fn thread_finished(t: &RThread) -> bool {
    match &*t.state.lock() {
        Some(ThreadState::Done(_)) => true,
        Some(ThreadState::Running(h)) => h.is_finished(),
        // Another joiner holds the handle and will store `Done`; that
        // joiner's own wait is what decides.
        None => false,
    }
}

/// Whether the thread is still running (`Thread#alive?`) -- a peek at the
/// state that, unlike `thread_outcome`, never joins or consumes the handle.
pub fn thread_alive(t: &RThread) -> bool {
    reap_if_finished(t);
    t.is_main || matches!(&*t.state.lock(), Some(ThreadState::Running(_)))
}

/// Cache a finished thread's outcome WITHOUT blocking, so `#status` and
/// `#alive?` can answer for a thread nobody has joined.
///
/// CRuby has no join handle: a thread marks itself dead as it exits, and
/// every observer sees that at once. zeo only learned the outcome at the
/// `join`, so a thread killed by `#raise` read "run" and `alive?` true for
/// the rest of the program.
fn reap_if_finished(t: &RThread) {
    let mut slot = t.state.lock();
    if !matches!(&*slot, Some(ThreadState::Running(h)) if h.is_finished()) {
        return;
    }
    let Some(ThreadState::Running(handle)) = slot.take() else {
        return;
    };
    // `is_finished` just said the OS thread is done, so this cannot block.
    match handle.join() {
        Ok(outcome) => *slot = Some(ThreadState::Done(outcome)),
        // Same whole-process posture as `thread_outcome`: a Rust panic in a
        // thread body propagates with its original payload.
        Err(payload) => {
            drop(slot);
            std::panic::resume_unwind(payload)
        }
    }
}

// ---------------------------------------------------------------------------
// Mutex
// ---------------------------------------------------------------------------

pub struct MutexData {
    /// `Some(execution_id)` while held. The one cell both the CRuby error
    /// semantics (owner identity) and the blocking handoff key off --
    /// waiters park on `freed` until it reads `None`.
    owner: PlMutex<Option<u64>>,
    freed: parking_lot::Condvar,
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
        owner: PlMutex::new(None),
        freed: parking_lot::Condvar::new(),
        frozen: AtomicBool::new(false),
    }))
}

/// Why a blocking primitive gave up.
///
/// The runtime carries the REASON and the row builds the exception -- the
/// split every other primitive here already makes, and the reason these
/// stay testable without a registry installed.
#[derive(Debug, PartialEq, Eq)]
pub enum WaitFailure {
    /// CRuby's `ThreadError`, with its exact text.
    Thread(&'static str),
    /// CRuby's `ClosedQueueError`.
    Closed,
    /// Nothing left running could end this wait -- CRuby's `fatal`.
    Deadlock,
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
            WaitFailure::Deadlock => crate::gvl::deadlock::signal(),
        }
    }
}

/// A `ThreadError` on recursive locking, and CRuby's `fatal` when nothing
/// left running could ever unlock it.
pub fn mutex_lock(m: &RMutex) -> Result<(), WaitFailure> {
    let me = execution_id();
    // The whole potentially-blocking section runs with an armed Gvl
    // released (free otherwise) -- a waiter holding the scheduling lock
    // would starve the very owner it waits on. The recursive-lock check
    // lives inside so the read and the park see one consistent owner.
    crate::gvl::without_gvl_awake(|| {
        let mut owner = m.owner.lock();
        if *owner == Some(me) {
            return Err(WaitFailure::Thread("deadlock; recursive locking"));
        }
        // The uncontended path is straight-line and builds nothing: a lock
        // that is free must not pay for a wait it never enters.
        if owner.is_none() {
            *owner = Some(me);
            return Ok(());
        }
        let wait = crate::gvl::deadlock::SupervisedWait::enter();
        let _asleep = block_guard();
        while owner.is_some() {
            if !wait.slice(&m.freed, &mut owner) {
                return Err(WaitFailure::Deadlock);
            }
        }
        *owner = Some(me);
        Ok(())
    })
}

pub fn mutex_unlock(m: &RMutex) -> Result<(), &'static str> {
    let me = execution_id();
    let mut owner = m.owner.lock();
    match *owner {
        None => return Err("Attempt to unlock a mutex which is not locked"),
        Some(o) if o != me => {
            return Err("Attempt to unlock a mutex which is locked by another thread/fiber");
        }
        Some(_) => {}
    }
    *owner = None;
    drop(owner);
    crate::gvl::deadlock::note_progress();
    m.freed.notify_one();
    Ok(())
}

pub fn mutex_locked(m: &RMutex) -> bool {
    m.owner.lock().is_some()
}

/// `Mutex#try_lock` -- acquire without blocking. `true` if the lock was free
/// and is now ours; `false` if it was already held (by anyone, including
/// ourselves -- CRuby never deadlocks on a recursive `try_lock`).
pub fn mutex_try_lock(m: &RMutex) -> bool {
    let me = execution_id();
    let mut owner = m.owner.lock();
    match *owner {
        None => {
            *owner = Some(me);
            true
        }
        Some(_) => false,
    }
}

pub fn mutex_owned(m: &RMutex) -> bool {
    *m.owner.lock() == Some(execution_id())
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
}

pub struct QueueData {
    inner: PlMutex<QueueInner>,
    not_empty: parking_lot::Condvar,
    /// Wakes a `push` back-pressured on a full `SizedQueue` after a `pop`
    /// frees a slot.
    not_full: parking_lot::Condvar,
    /// How many threads are parked in `pop` (or, for a full `SizedQueue`, in
    /// `push`) right now -- what `#num_waiting` reports.
    waiting: std::sync::atomic::AtomicUsize,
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
        }),
        not_empty: parking_lot::Condvar::new(),
        not_full: parking_lot::Condvar::new(),
        waiting: std::sync::atomic::AtomicUsize::new(0),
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

/// `Queue#initialize`'s half of the seed, so a blank becomes usable.
pub fn queue_mark_initialized(q: &RQueue) {
    q.inner.lock().initialized = true;
}

/// `SizedQueue.new(n)` -- a bounded queue whose `push` blocks once `n`
/// items are enqueued, until a `pop` frees a slot.
pub fn sized_queue_new(n: i64) -> RubyValue {
    queue_with(Some(n.max(0) as usize), true)
}

/// `SizedQueue#max` -- the current bound (`None` for an unbounded `Queue`).
pub fn queue_max(q: &RQueue) -> Option<i64> {
    q.inner.lock().max.map(|m| m as i64)
}

/// `SizedQueue#max=` -- raise or lower the bound; a raised bound wakes any
/// back-pressured pushers.
pub fn queue_set_max(q: &RQueue, n: i64) {
    let mut inner = q.inner.lock();
    inner.max = Some(n.max(0) as usize);
    drop(inner);
    crate::gvl::deadlock::note_progress();
    q.not_full.notify_all();
}

/// `Err` = `ClosedQueueError` for a closed queue, or CRuby's `fatal` when a
/// `SizedQueue`'s back-pressure can never be relieved.
pub fn queue_push(q: &RQueue, value: RubyValue) -> Result<(), WaitFailure> {
    // The WHOLE lock-wait-store section runs with an armed Gvl released
    // (plain call-through otherwise). The release must wrap the queue's
    // own mutex region, not sit inside it: re-acquiring the Gvl while
    // still holding the queue guard inverts lock order against a holder
    // trying to lock this same queue -- the armed-mode gate found exactly
    // that deadlock on the SizedQueue back-pressure tests.
    crate::gvl::without_gvl_awake(|| queue_push_locked(q, value))
}

fn queue_push_locked(q: &RQueue, value: RubyValue) -> Result<(), WaitFailure> {
    let mut inner = q.inner.lock();
    // Built lazily: an unbounded queue, or one with room, never blocks and
    // must not pay for the registration.
    let mut wait: Option<crate::gvl::deadlock::SupervisedWait> = None;
    let mut asleep: Option<BlockGuard> = None;
    loop {
        if inner.closed {
            return Err(WaitFailure::Closed);
        }
        // A `SizedQueue` at capacity back-pressures until a `pop` frees a
        // slot; an unbounded `Queue` (`max` = None) never waits.
        match inner.max {
            Some(m) if inner.items.len() >= m => {
                let w = wait.get_or_insert_with(crate::gvl::deadlock::SupervisedWait::enter);
                asleep.get_or_insert_with(block_guard);
                q.waiting.fetch_add(1, Ordering::Relaxed);
                // Supervised: with every other thread blocked, no pop can
                // free the slot this push waits for, and CRuby raises
                // rather than hanging.
                let progress = w.slice(&q.not_full, &mut inner);
                q.waiting.fetch_sub(1, Ordering::Relaxed);
                if !progress {
                    return Err(WaitFailure::Deadlock);
                }
            }
            _ => break,
        }
    }
    inner.items.push_back(value);
    crate::gvl::deadlock::note_progress();
    q.not_empty.notify_one();
    Ok(())
}

/// Blocks while empty and open; a CLOSED empty queue
/// returns nil -- CRuby `thread_sync.c:1034`. This is an interruption
/// CHECKPOINT: a `Thread#kill`/`#raise` on the blocked thread is delivered
/// here (`Err(Signal)`), so the wait uses a short TIMEOUT and re-checks the
/// interrupt each cycle (the killer doesn't own this condvar to notify it).
pub fn queue_pop(q: &RQueue) -> Result<RubyValue, Signal> {
    check_interrupt()?;
    // Whole lock-wait-take section under one armed-Gvl release -- see
    // `queue_push` for the lock-order rationale (the Gvl must never be
    // re-acquired while the queue's own guard is held).
    crate::gvl::without_gvl_awake(|| queue_pop_locked(q))
}

/// `Queue#pop(true)` -- take a queued value or raise, never wait.
///
/// An EMPTY queue is `ThreadError: queue empty` whether it is closed or
/// not, which is the one place the non-blocking form differs from the
/// blocking one (that answers nil for a closed empty queue).
pub fn queue_pop_nonblock(q: &RQueue) -> Result<RubyValue, WaitFailure> {
    check_interrupt().map_err(|_| WaitFailure::Thread("queue empty"))?;
    let mut inner = q.inner.lock();
    match inner.items.pop_front() {
        Some(v) => {
            crate::gvl::deadlock::note_progress();
            q.not_full.notify_one();
            Ok(v)
        }
        None => Err(WaitFailure::Thread("queue empty")),
    }
}

/// `Queue#pop(timeout: n)` -- wait at most `limit`, then answer `None`.
pub fn queue_pop_timeout(q: &RQueue, limit: Duration) -> Result<Option<RubyValue>, Signal> {
    check_interrupt()?;
    let deadline = std::time::Instant::now() + limit;
    crate::gvl::without_gvl_awake(|| {
        let mut inner = q.inner.lock();
        let mut asleep: Option<BlockGuard> = None;
        loop {
            if let Some(v) = inner.items.pop_front() {
                crate::gvl::deadlock::note_progress();
                q.not_full.notify_one();
                return Ok(Some(v));
            }
            if inner.closed {
                return Ok(None);
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            asleep.get_or_insert_with(block_guard);
            q.waiting.fetch_add(1, Ordering::Relaxed);
            let slice = Duration::from_millis(2).min(deadline - now);
            let _ = q.not_empty.wait_for(&mut inner, slice);
            q.waiting.fetch_sub(1, Ordering::Relaxed);
            if interrupt_pending() {
                drop(inner);
                check_interrupt()?;
                inner = q.inner.lock();
            }
        }
    })
}

fn queue_pop_locked(q: &RQueue) -> Result<RubyValue, Signal> {
    // Only another Ruby thread can end this wait, so it counts toward the
    // deadlock verdict for as long as it lasts.
    let _waiting = crate::gvl::deadlock::Waiting::enter();
    let mut inner = q.inner.lock();
    let mut asleep: Option<BlockGuard> = None;
    loop {
        if let Some(v) = inner.items.pop_front() {
            // A freed slot may unblock a `SizedQueue` pusher.
            crate::gvl::deadlock::note_progress();
            q.not_full.notify_one();
            return Ok(v);
        }
        if inner.closed {
            return Ok(RubyValue::Nil);
        }
        asleep.get_or_insert_with(block_guard);
        q.waiting.fetch_add(1, Ordering::Relaxed);
        let _ = q.not_empty.wait_for(&mut inner, Duration::from_millis(2));
        q.waiting.fetch_sub(1, Ordering::Relaxed);
        // Nobody left who could push: CRuby's `fatal`, not a hang.
        if crate::gvl::deadlock::no_progress_possible() {
            drop(inner);
            return Err(crate::gvl::deadlock::signal());
        }
        // Deliver a pending kill/raise now that we're awake, dropping the lock
        // first so the unwinding thread isn't holding the queue mutex.
        if interrupt_pending() {
            drop(inner);
            check_interrupt()?;
            // No interrupt after all (a spurious peek); re-acquire and continue.
            inner = q.inner.lock();
        }
    }
}

/// `Queue#num_waiting` -- how many threads are parked in `pop` (or, for a full
/// `SizedQueue`, in `push`) right now.
pub fn queue_num_waiting(q: &RQueue) -> i64 {
    q.waiting.load(Ordering::Relaxed) as i64
}

/// `Queue#clear` -- drop every queued element and let any back-pressured
/// pusher through. Answers nothing; the caller returns the queue.
pub fn queue_clear(q: &RQueue) {
    q.inner.lock().items.clear();
    crate::gvl::deadlock::note_progress();
    q.not_full.notify_all();
}

pub fn queue_close(q: &RQueue) {
    let mut inner = q.inner.lock();
    inner.closed = true;
    // Every parked popper must wake to observe closure (and drain or nil).
    crate::gvl::deadlock::note_progress();
    q.not_empty.notify_all();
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

    #[test]
    fn queue_rendezvous_and_close_semantics() {
        let q_val = queue_new();
        let RubyValue::Queue(q) = &q_val else {
            panic!()
        };
        queue_push(q, RubyValue::Int(1)).unwrap();
        queue_push(q, RubyValue::Int(2)).unwrap();
        assert_eq!(queue_len(q), 2);
        assert!(matches!(queue_pop(q), Ok(RubyValue::Int(1))));
        queue_close(q);
        assert!(
            queue_push(q, RubyValue::Int(3)).is_err(),
            "push to closed queue"
        );
        // Closed queues still DRAIN before returning nil.
        assert!(matches!(queue_pop(q), Ok(RubyValue::Int(2))));
        assert!(matches!(queue_pop(q), Ok(RubyValue::Nil)));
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
        assert_eq!(
            mutex_lock(m).unwrap_err(),
            WaitFailure::Thread("deadlock; recursive locking")
        );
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
        let popper = std::thread::spawn(move || queue_pop(&q2));
        // Let the popper reach the parked wait before the push.
        std::thread::sleep(Duration::from_millis(20));
        queue_push(q, RubyValue::Int(7)).unwrap();
        assert!(matches!(popper.join().unwrap(), Ok(RubyValue::Int(7))));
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
