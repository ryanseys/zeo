//! `Thread` -- Ruby's threads over REAL OS threads (8MiB stacks, one per
//! `Thread.new`), truly parallel by default: per-object `Arc`/`parking_lot`
//! state carries memory safety, and per-builtin-op atomicity matches the
//! granularity CRuby's GVL actually guarantees for its C-implemented methods.
//! `ZEO_GVL=1` arms the opt-in serialized scheduling mode (see `gvl`).
//! `Mutex` and `Queue` are in [`super::sync`], and how any of them waits is in
//! [`super::wait`].
//!
//! # How a thread ends
//!
//! The thread publishes its own [`Outcome`] as its last act and wakes whoever
//! joined it, so `#alive?` and `#status` need no joiner to have looked first.
//! An uncaught exception is both STORED, to be re-raised in every `#join` and
//! `#value` (`thread.c:1195`), and reported to stderr unless
//! `report_on_exception` is off. `SystemExit`, and any exception with
//! `abort_on_exception` on, is raised in the main thread as well.
//!
//! # Interrupts
//!
//! `#kill` and `#raise` append to the target's queue and wake it. The target
//! takes them at `check_ints` checkpoints -- loop back-edges, method
//! prologues, block exits -- and in every wait, filtered by the masks
//! `Thread.handle_interrupt` pushed. A kill unwinds as a [`Signal::Throw`]
//! whose tag no program can name: `ensure` bodies run for a throw, no `rescue`
//! matches one, and `$!` stays what it was. All three are what CRuby's
//! `TAG_FATAL` gives a kill.

pub use super::sync::*;

pub use super::wait::WaitList;
use super::wait::{Parked, WaitKind, Waiter, park};
use crate::{RubyValue, Signal, Symbol};
use parking_lot::Mutex as PlMutex;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Execution contexts
// ---------------------------------------------------------------------------

/// The top bit of a thread serial: an OS thread the runtime spawned for its
/// own purposes, with no `Thread` object behind it.
const BARE: u64 = 1 << 31;

std::thread_local! {
    /// `thread serial << 32 | fiber serial`, each half zero until first asked
    /// for. The fiber half is a member of the [`crate::ec`] bundle.
    static EXECUTION: Cell<u64> = const { Cell::new(0) };
    /// Set while [`masked`] runs.
    static UNINTERRUPTIBLE: Cell<bool> = const { Cell::new(false) };
}

fn next_thread_serial() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A unique id per execution context -- each fiber of each thread -- which is
/// CRuby's `ec_serial` and what a `Mutex` calls its owner. The upper half is
/// the thread's.
pub(super) fn execution_id() -> u64 {
    let id = EXECUTION.get();
    if id >> 32 != 0 && id & 0xffff_ffff != 0 {
        return id;
    }
    static NEXT_FIBER: AtomicU32 = AtomicU32::new(1);
    let thread = match id >> 32 {
        0 => BARE | next_thread_serial(),
        t => t,
    };
    let fiber = match id & 0xffff_ffff {
        // Zero is "unassigned", so a wrapped counter steps over it.
        0 => u64::from(NEXT_FIBER.fetch_add(1, Ordering::Relaxed).max(1)),
        f => f,
    };
    EXECUTION.set(thread << 32 | fiber);
    thread << 32 | fiber
}

/// Install the entering fiber's half of the execution id, answering the
/// suspended one's -- an [`crate::ec::swap`] member. Zero is a fiber that has
/// not needed an id yet.
pub(crate) fn swap_execution_fiber(new: u32) -> u32 {
    let id = EXECUTION.get();
    EXECUTION.set(id & !0xffff_ffff | u64::from(new));
    id as u32
}

/// Record on the thread holding `m` that somebody waits for it, so that
/// thread's exit frees it -- CRuby unlocks every mutex a dying thread still
/// holds. `false` when the thread is gone already, which makes the lock free.
///
/// Asked only of a lock that is taken, so an uncontended `Mutex` keeps no
/// books.
pub(super) fn note_contended(m: &RMutex, owner: u64) -> bool {
    let serial = owner >> 32;
    if serial & BARE != 0 {
        return true;
    }
    let holder = live()
        .lock()
        .iter()
        .filter_map(Weak::upgrade)
        .find(|t| t.serial == serial);
    let Some(t) = holder else { return false };
    let mut contended = t.contended.lock();
    let Some(list) = &mut *contended else {
        return false;
    };
    if !list
        .iter()
        .any(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(m)))
    {
        list.retain(|w| w.strong_count() > 0);
        list.push(Arc::downgrade(m));
    }
    true
}

// ---------------------------------------------------------------------------
// Thread
// ---------------------------------------------------------------------------

/// How a thread's body ended.
enum Outcome {
    /// Its value, or the exception it died of. Every `join` sees the same.
    Ended(Result<RubyValue, Signal>),
    /// A Rust panic, whose payload goes to the first joiner -- the same
    /// whole-process posture as every other runtime panic.
    Panicked(Option<Box<dyn std::any::Any + Send>>),
}

#[derive(Default)]
struct Life {
    outcome: Option<Outcome>,
    joiners: WaitList,
}

/// One queued asynchronous interrupt.
enum Pending {
    Kill,
    Raise(RubyValue),
}

/// When a masked interrupt may be delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timing {
    Immediate,
    OnBlocking,
    Never,
}

#[derive(Default)]
struct Interrupts {
    queue: VecDeque<Pending>,
    /// What `Thread.handle_interrupt` pushed, innermost last.
    masks: Vec<Vec<(RubyValue, Timing)>>,
}

impl Interrupts {
    /// The mask that applies to `p`: the innermost `handle_interrupt` naming
    /// any class of it. A kill answers to `Integer`, because the marker CRuby
    /// queues for one is a Fixnum -- so `Object => :never` holds a kill off
    /// and `Exception => :never` does not.
    fn timing(&self, p: &Pending) -> Timing {
        if self.masks.is_empty() {
            return Timing::Immediate;
        }
        let class = pending_class(p);
        self.masks
            .iter()
            .rev()
            .find_map(|mask| {
                mask.iter().find_map(|(c, timing)| match c {
                    RubyValue::Class(c) if crate::dispatch::is_a(class, *c) => Some(*timing),
                    _ => None,
                })
            })
            .unwrap_or(Timing::Immediate)
    }

    /// The first queued interrupt that may be delivered now.
    fn due(&self, blocking: bool) -> Option<usize> {
        self.queue.iter().position(|p| match self.timing(p) {
            Timing::Immediate => true,
            Timing::OnBlocking => blocking,
            Timing::Never => false,
        })
    }
}

fn pending_class(p: &Pending) -> zeo_abi::ClassId {
    match p {
        Pending::Kill => zeo_abi::INTEGER_CLASS,
        Pending::Raise(exc) => exc.class_id(),
    }
}

pub struct ThreadData {
    /// The upper half of every [`execution_id`] this thread runs under.
    serial: u64,
    life: PlMutex<Life>,
    /// The OS thread, until the first joiner collects it. Collected after the
    /// outcome is known, so it never waits for more than the thread's tail.
    handle: PlMutex<Option<std::thread::JoinHandle<()>>>,
    /// The mutexes somebody waits for while this thread holds them; `None`
    /// once it has ended. See [`note_contended`].
    contended: PlMutex<Option<Vec<Weak<MutexData>>>>,
    /// `Thread#name`/`name=` -- nil until set.
    name: PlMutex<Option<String>>,
    /// `Thread#report_on_exception` -- CRuby defaults this to true.
    report_on_exception: AtomicBool,
    /// `Thread#abort_on_exception` -- CRuby defaults this to false. Set, an
    /// uncaught exception in this thread is raised in the main thread too
    /// (minitest's parallel workers set it).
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
    /// The main thread never ends as far as a program can ask. A `fork` in
    /// another thread makes that one the child's main.
    is_main: AtomicBool,
    interrupts: PlMutex<Interrupts>,
    /// Threads waiting to be told where this one is -- see [`trace_of`].
    trace_requests: PlMutex<Vec<std::sync::mpsc::Sender<Trace>>>,
    /// The `ThreadGroup`; `None` is `ThreadGroup::Default`.
    group: PlMutex<Option<RubyValue>>,
    /// Whether this thread's body has reached a checkpoint yet. CRuby has
    /// NO checkpoint between thread start and the body's first back-edge
    /// or call, so an interrupt posted before the body runs is always
    /// delivered INSIDE the body's own protection (`Thread.new { begin
    /// .. rescue .. end }` catches a pre-start `#raise`). zeo's block
    /// prologue checkpoints before the first user statement, outside that
    /// protection -- so the FIRST checkpoint a spawned thread reaches
    /// only marks arrival, and delivery starts at the second.
    body_entered: AtomicBool,
    /// This thread's scheduling ctx, there from its first instruction to its
    /// last, so whoever queues an interrupt can wake it.
    ctx: PlMutex<Option<Arc<crate::gvl::ThreadCtx>>>,
    /// A kill has been delivered and is unwinding: `#status` says "aborting".
    dying: AtomicBool,
    /// `.frozen?` state -- flag-only (a frozen Thread still runs, joins, and
    /// answers reflection in CRuby; only `#[]=`/`#name=`-style mutations
    /// check it, audited with the mutator family).
    frozen: AtomicBool,
    /// `file:line` where `Thread.new` was called -- shown in `#inspect`
    /// (`#<Thread:0xADDR file:line status>`). `None` for the main thread.
    origin: OnceLock<String>,
    /// Whether [`thread_start`] has run: false only between a subclass's
    /// `new` and the `super` in its `initialize`.
    started: AtomicBool,
    /// `Thread#priority`/`#priority=` -- stored and read back, never acted on.
    /// CRuby's is advisory too: on the platforms where `setpriority` needs
    /// privileges it also only records the number.
    priority: AtomicI64,
    /// The waits this thread is inside, innermost last. Non-empty is what
    /// makes `#status` answer "sleep", and `#wakeup` ends the last.
    parks: PlMutex<Vec<(Arc<Waiter>, WaitKind)>>,
    /// How deep this thread sits inside blocking syscalls, which also read
    /// "sleep". A counter, because they nest and an inner one ending must not
    /// un-block the outer.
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

/// `Thread.abort_on_exception` -- asked as each thread dies, so it applies to
/// threads already running when it is set. False, as in CRuby: a thread that
/// dies of an uncaught exception normally takes only itself down.
static ABORT_ON_EXCEPTION: AtomicBool = AtomicBool::new(false);

pub fn abort_on_exception_default() -> bool {
    ABORT_ON_EXCEPTION.load(Ordering::Relaxed)
}

pub fn set_abort_on_exception_default(on: bool) {
    ABORT_ON_EXCEPTION.store(on, Ordering::Relaxed);
}

impl ThreadData {
    fn build(is_main: bool) -> RThread {
        Arc::new(ThreadData {
            serial: next_thread_serial(),
            life: PlMutex::new(Life::default()),
            handle: PlMutex::new(None),
            contended: PlMutex::new(Some(Vec::new())),
            name: PlMutex::new(None),
            report_on_exception: AtomicBool::new(report_on_exception_default()),
            abort_on_exception: AtomicBool::new(false),
            locals: Arc::new(PlMutex::new(HashMap::new())),
            tvars: PlMutex::new(HashMap::new()),
            is_main: AtomicBool::new(is_main),
            interrupts: PlMutex::new(Interrupts::default()),
            trace_requests: PlMutex::new(Vec::new()),
            group: PlMutex::new(None),
            body_entered: AtomicBool::new(is_main),
            ctx: PlMutex::new(None),
            dying: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            origin: OnceLock::new(),
            started: AtomicBool::new(is_main),
            priority: AtomicI64::new(0),
            parks: PlMutex::new(Vec::new()),
            blocking: AtomicU64::new(0),
            native_id: AtomicU64::new(0),
            class_id: AtomicU32::new(zeo_abi::THREAD_CLASS.0),
        })
    }

    /// Whether this is the program's main thread.
    pub fn is_main(&self) -> bool {
        self.is_main.load(Ordering::Relaxed)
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
    live_threads().into_iter().map(RubyValue::Thread).collect()
}

/// How many Ruby threads are alive -- main plus every still-running one.
pub fn live_thread_count() -> usize {
    let _ = main_thread();
    live_threads().len()
}

/// Every Ruby thread that has not ended.
fn live_threads() -> Vec<RThread> {
    let mut guard = live().lock();
    guard.retain(|w| w.strong_count() > 0);
    let all: Vec<RThread> = guard.iter().filter_map(Weak::upgrade).collect();
    drop(guard);
    all.into_iter().filter(thread_alive).collect()
}

/// The main thread's `Thread` object, so `Thread.main` and a top-level
/// `Thread.current` are the same identity. Replaced only by a `fork` in
/// another thread.
static MAIN_THREAD: PlMutex<Option<RThread>> = PlMutex::new(None);

fn main_thread() -> RThread {
    let mut slot = MAIN_THREAD.lock();
    if let Some(m) = &*slot {
        return m.clone();
    }
    let m = ThreadData::build(true);
    *slot = Some(m.clone());
    drop(slot);
    register_live(&m);
    m
}

std::thread_local!(static CURRENT: PlMutex<Option<RThread>> = const { PlMutex::new(None) });

/// Marks this OS thread as the one the main thread runs on. Called from
/// `exec::run_main`'s program closure, which both backends enter through, and
/// again by the OS thread that takes over for `at_exit`.
pub fn claim_main_os_thread() {
    become_thread(&main_thread());
}

/// Make the calling OS thread `t`'s, before it runs any Ruby.
fn become_thread(t: &RThread) {
    EXECUTION.set(t.serial << 32);
    CURRENT.with(|c| *c.lock() = Some(t.clone()));
    t.native_id.store(native_id(), Ordering::Relaxed);
    *t.ctx.lock() = Some(crate::gvl::install_ctx());
}

/// Whether the current OS thread is a Ruby thread: a `Thread.new` body, or the
/// one running the toplevel.
///
/// A bare OS thread the runtime spawned for its own purposes is NOT one, and
/// the difference matters to deadlock detection -- such a thread can push to a
/// Queue that a Ruby thread is parked on, so counting its wait against the
/// Ruby thread total reports a deadlock that a live producer is about to end.
pub fn is_ruby_thread() -> bool {
    let serial = EXECUTION.get() >> 32;
    serial != 0 && serial & BARE == 0
}

/// The calling OS thread's `Thread` object, or `None` when it is one the
/// runtime spawned for its own purposes. Unlike [`thread_current`] this never
/// answers the main thread for a bare worker, and it survives TLS teardown.
fn current_thread_opt() -> Option<RThread> {
    CURRENT.try_with(|c| c.lock().clone()).ok().flatten()
}

/// Marks the calling Ruby thread blocked for as long as it lives -- see
/// [`ThreadData::blocking`]. Taken by [`crate::gvl::without_gvl`], the wrapper
/// a syscall that is about to block goes through.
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

/// Lists a wait on its thread for as long as it lasts -- see
/// [`ThreadData::parks`].
pub(super) struct SleepGuard(Option<RThread>);

/// Taken by [`park`]. The waiter is on the list before anybody can read the
/// thread as asleep, so a `#wakeup` sent the moment `#stop?` turns true always
/// has something to end.
pub(super) fn sleep_guard(w: &Arc<Waiter>, kind: WaitKind) -> SleepGuard {
    let t = current_thread_opt();
    if let Some(t) = &t {
        t.parks.lock().push((w.clone(), kind));
    }
    SleepGuard(t)
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            t.parks.lock().pop();
        }
    }
}

/// Whether `t` is in a wait or a blocking syscall. CRuby reports both as
/// "sleep".
fn thread_is_asleep(t: &RThread) -> bool {
    t.blocking.load(Ordering::Relaxed) > 0 || !t.parks.lock().is_empty()
}

/// One fiber's `Thread#[]` storage -- shared by handle so the root fiber's
/// map IS the thread's [`ThreadData::locals`] field.
pub type FiberLocals = Arc<PlMutex<HashMap<Symbol, RubyValue>>>;

std::thread_local!(static FIBER_LOCALS: RefCell<Option<FiberLocals>> = const { RefCell::new(None) });

/// Install the entering fiber's `Thread#[]` map, returning the suspended
/// one -- an [`crate::ec::swap`] member. `None` restores "not yet bound":
/// the next access re-seeds from the current thread's root map.
pub fn swap_fiber_locals(other: &mut Option<FiberLocals>) {
    FIBER_LOCALS.with_borrow_mut(|s| std::mem::swap(s, other));
}

fn is_current_thread(t: &RThread) -> bool {
    CURRENT.with(|c| match &*c.lock() {
        Some(cur) => Arc::ptr_eq(cur, t),
        None => t.is_main(),
    })
}

/// The map a `Thread#[]`-family call on `t` reads: the RUNNING fiber's map
/// when `t` is the current thread (seeded from the root map outside any
/// fiber), `t`'s root map cross-thread.
fn locals_of(t: &RThread) -> FiberLocals {
    if !is_current_thread(t) {
        return t.locals.clone();
    }
    FIBER_LOCALS.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| t.locals.clone())
            .clone()
    })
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
    let t = thread_allocate(zeo_abi::THREAD_CLASS);
    thread_start(&t, block, args);
    RubyValue::Thread(t)
}

/// A thread with no body yet, of `Thread` or a subclass of it.
pub fn thread_allocate(class: zeo_abi::ClassId) -> RThread {
    let t = ThreadData::build(false);
    t.class_id.store(class.0, Ordering::Relaxed);
    t
}

/// Run `block` on `data`'s own OS thread. `false` when it already has one.
pub fn thread_start(data: &RThread, block: RubyValue, args: Vec<RubyValue>) -> bool {
    if data.started.swap(true, Ordering::Relaxed) {
        return false;
    }
    let body = block.as_proc_unchecked();
    if let Some((f, l)) = crate::frames::current_location() {
        let _ = data.origin.set(format!("{f}:{l}"));
    }
    // A thread starts in its creator's group, at its creator's priority.
    if let Some(creator) = current_thread_opt() {
        *data.group.lock() = creator.group.lock().clone();
        data.priority
            .store(thread_priority(&creator), Ordering::Relaxed);
    }
    register_live(data);
    let me = data.clone();
    // A spawned Thread belongs to the ractor that spawned it (CRuby's
    // threads-within-a-ractor model), so `Ractor.current` and the port
    // creator guards keep answering inside the child.
    let parent_ractor = crate::ractor::current_ractor();
    let storage = crate::fiber::inherited_storage();
    // CRuby's `Thread.new` returns with the thread already RUNNING (the
    // creator waits for the new thread to start), which is what makes
    // `Thread.new { .. }; Thread.pass` a reliable handoff rather than a
    // race. Without the latch a `#kill` posted right after the spawn was
    // delivered at the body's first `check_ints`, before its first
    // statement -- and the `ensure` the golden asserts never ran.
    let (started_tx, started_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let run = move || {
        // Whether this OS thread really started is what `note_dead` balances.
        become_thread(&me);
        // Under an ARMED Gvl the creator is still holding it here, so the
        // latch has to be released BEFORE the wait for it -- and it need not
        // be later, because a real Gvl makes `Thread.pass` the handoff
        // CRuby's is. In the parallel mode `hold` is free, so the latch waits
        // for the body to be genuinely runnable.
        let gvl = crate::gvl::process_gvl();
        if gvl.is_armed() {
            let _ = started_tx.send(());
        }
        let _held = gvl.hold();
        let _ = started_tx.send(());
        crate::ractor::install_current_ractor(parent_ractor);
        crate::fiber::adopt_storage(storage);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // The frame stack needs no management here: this closure runs on
            // a brand-new OS thread whose `frames` TLS starts empty.
            let result = body.call(&args);
            drop((body, args));
            // The fibers a scheduler still has run to their end first. What it
            // raises replaces nothing the body raised.
            let closed = super::scheduler::set_scheduler(RubyValue::Nil);
            let result = result.and_then(|v| closed.map(|_| v));
            // Suspended fibers this thread created are torn down here, while
            // its thread-locals are alive (see
            // `fiber::terminate_thread_fibers`).
            crate::fiber::terminate_thread_fibers();
            conclude(&me, result)
        }));
        finish(
            &me,
            match outcome {
                Ok(result) => Outcome::Ended(result),
                Err(payload) => Outcome::Panicked(Some(payload)),
            },
        );
    };
    // BEFORE the spawn -- see `gvl::note_thread_spawn`. From here on nothing
    // may take the sole-thread ivar path.
    crate::gvl::note_thread_spawn();
    super::wait::note_live();
    // A CRuby-sized 8MiB stack.
    let handle = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(run)
        .expect("spawning a Ruby Thread's OS thread");
    *data.handle.lock() = Some(handle);
    let _ = started_rx.recv();
    true
}

/// A `break` or `return` that reached the end of a thread's or a fiber's body
/// had nowhere left to go: the block's home is not on this stack.
pub(crate) fn stray_jump(sig: Signal) -> Signal {
    match sig {
        Signal::Break(_) => crate::builtins::local_jump_error!("break from proc-closure"),
        Signal::Return(_) => crate::builtins::local_jump_error!("unexpected return"),
        other => other,
    }
}

/// What a finished body leaves behind: its value, nil for a kill, or the
/// exception it died of -- reported, and passed on to the main thread where
/// ruby does that.
fn conclude(t: &RThread, result: Result<RubyValue, Signal>) -> Result<RubyValue, Signal> {
    let exc = match result {
        Ok(v) => return Ok(v),
        Err(sig) if is_kill(&sig) => return Ok(RubyValue::Nil),
        Err(sig) => match stray_jump(sig) {
            Signal::Raise(exc) => exc,
            other => return Err(other),
        },
    };
    let exits = crate::builtins::kernel::system_exit_status(&exc).is_some();
    if !exits && t.report_on_exception.load(Ordering::Relaxed) {
        let preamble = format!(
            "{} terminated with exception (report_on_exception is true):",
            thread_inspect(t)
        );
        crate::builtins::exception::report_exception(&exc, Some(&preamble));
    }
    if exits || t.abort_on_exception.load(Ordering::Relaxed) || abort_on_exception_default() {
        raise_in_main(exc.clone());
    }
    Err(Signal::Raise(exc))
}

/// The thread's last act: free its mutexes, publish how it ended, wake its
/// joiners.
fn finish(t: &RThread, outcome: Outcome) {
    let held = t.contended.lock().take();
    for m in held.into_iter().flatten().filter_map(|w| w.upgrade()) {
        mutex_abandon(&m, t.serial);
    }
    // An interrupt nobody will take must not keep every other thread on the
    // slow path of its checkpoints.
    let dropped = std::mem::take(&mut *t.interrupts.lock());
    for _ in &dropped.queue {
        crate::gvl::note_consumed();
    }
    drop(dropped);
    for _ in std::mem::take(&mut *t.trace_requests.lock()) {
        crate::gvl::note_consumed();
    }
    *t.ctx.lock() = None;
    let mut life = t.life.lock();
    life.outcome = Some(outcome);
    life.joiners.wake_all();
    drop(life);
    // What a joiner's scheduler raises becomes this thread's own end, for
    // whoever asks from here on. That joiner may have read the outcome already.
    if let Err(sig) = super::scheduler::deliver_unblocks() {
        t.life.lock().outcome = Some(Outcome::Ended(Err(sig)));
    }
    // After the joiners are awake, so a program whose last runnable thread
    // ends by releasing another is not a deadlock.
    super::wait::note_dead();
}

/// `fork` copies the calling thread and no other: in the child it is the main
/// thread, and every other one has ended.
pub fn after_fork_in_child() {
    super::wait::only_this_thread_is_live();
    super::scheduler::forget();
    crate::fiber::block_after_fork();
    let Some(me) = current_thread_opt() else {
        return;
    };
    for t in live_threads() {
        if Arc::ptr_eq(&t, &me) {
            continue;
        }
        t.is_main.store(false, Ordering::Relaxed);
        *t.contended.lock() = None;
        for _ in std::mem::take(&mut *t.interrupts.lock()).queue {
            crate::gvl::note_consumed();
        }
        // The OS thread behind it does not exist here, so nothing may join
        // it.
        std::mem::forget(t.handle.lock().take());
        t.life.lock().outcome = Some(Outcome::Ended(Ok(RubyValue::Nil)));
    }
    me.is_main.store(true, Ordering::Relaxed);
    *MAIN_THREAD.lock() = Some(me);
}

/// The program is over: kill every other thread and let its `ensure` bodies
/// run, as CRuby's `rb_thread_terminate_all` does. A thread stuck in a syscall
/// is left behind after a moment, where CRuby interrupts the call.
pub fn terminate_other_threads() {
    let others = || -> Vec<RThread> {
        live_threads()
            .into_iter()
            .filter(|t| !is_current_thread(t) && !t.is_main())
            .collect()
    };
    for t in others() {
        post(&t, Pending::Kill);
    }
    let grace = Instant::now() + std::time::Duration::from_millis(100);
    loop {
        let left = others();
        let stuck = |t: &RThread| t.blocking.load(Ordering::Relaxed) > 0;
        if left.is_empty() || (Instant::now() > grace && left.iter().all(stuck)) {
            return;
        }
        // Whichever ends first is a reason to look again.
        let w = {
            let mut life = left[0].life.lock();
            if life.outcome.is_some() {
                continue;
            }
            life.joiners.enter(|| RubyValue::Nil)
        };
        let slice = Instant::now() + std::time::Duration::from_millis(20);
        masked(|| park(&w, Some(slice), WaitKind::Free));
        left[0].life.lock().joiners.leave(&w);
    }
}

// ---------------------------------------------------------------------------
// Asynchronous interrupts (`Thread#kill`/`#raise`) and their checkpoints
// ---------------------------------------------------------------------------

/// Queue `p` for `t` and wake it wherever it waits. Nothing happens to a
/// thread that has ended.
fn post(t: &RThread, p: Pending) {
    if !thread_alive(t) {
        return;
    }
    t.interrupts.lock().queue.push_back(p);
    crate::gvl::note_posted();
    if let Some(ctx) = &*t.ctx.lock() {
        ctx.wake();
    }
}

/// The unwinding a kill is: a throw to a tag no program can name. See the
/// module docs.
pub(crate) fn kill_signal() -> Signal {
    Signal::Throw(Box::new(crate::signal::Thrown {
        tag: kill_tag(),
        value: RubyValue::Nil,
    }))
}

fn kill_tag() -> RubyValue {
    static TAG: OnceLock<RubyValue> = OnceLock::new();
    // Any value with an identity will do, and this one needs no class table.
    TAG.get_or_init(mutex_new).clone()
}

/// Whether `sig` is a kill on its way out of the thread.
pub(crate) fn is_kill(sig: &Signal) -> bool {
    matches!(sig, Signal::Throw(t)
        if crate::builtins::basic_object::value_identity(&t.tag, &kill_tag()))
}

/// `Thread#kill`/`#exit`/`#terminate`. Killing yourself takes effect here and
/// now, and killing the main thread is `exit`, raised in the CALLER.
pub fn thread_kill(t: &RThread) -> Result<(), Signal> {
    if t.dying.load(Ordering::Relaxed) || !thread_alive(t) {
        return Ok(());
    }
    if t.is_main() {
        return Err(crate::builtins::kernel::kernel_exit(&[]));
    }
    if is_current_thread(t) {
        return Err(begin_dying(t));
    }
    post(t, Pending::Kill);
    Ok(())
}

/// A kill is being delivered: whatever else was queued is moot.
fn begin_dying(t: &RThread) -> Signal {
    let dropped = std::mem::take(&mut t.interrupts.lock().queue);
    for _ in &dropped {
        crate::gvl::note_consumed();
    }
    t.dying.store(true, Ordering::Relaxed);
    kill_signal()
}

/// `Thread#raise(exc)` -- queue `exc` for the target's next checkpoint, where
/// an ordinary `rescue` can catch it. Raising at yourself is delivered before
/// this returns, as CRuby's `thread_raise_m` does.
pub fn thread_raise(t: &RThread, exc: RubyValue) -> Result<(), Signal> {
    post(t, Pending::Raise(exc));
    match is_current_thread(t) {
        true => deliver(t, false),
        false => Ok(()),
    }
}

/// Raise `exc` in the main thread, whichever thread is asking.
pub(super) fn raise_in_main(exc: RubyValue) {
    post(&main_thread(), Pending::Raise(exc));
}

/// The delivery point of a WAIT: whatever is queued for the calling thread and
/// not masked `:never` unwinds from here.
pub fn check_interrupt() -> Result<(), Signal> {
    if !crate::gvl::interrupts_pending_anywhere() {
        return Ok(());
    }
    match current_thread_opt() {
        Some(t) => deliver(&t, true),
        None => Ok(()),
    }
}

/// The EMITTED checkpoint's delivery half (`check_ints`): [`check_interrupt`]
/// for code that is running rather than waiting, so `:on_blocking` holds. A
/// spawned thread's FIRST one only marks arrival -- see
/// [`ThreadData::body_entered`]. Blocking primitives keep the raw
/// [`check_interrupt`]: a `sleep` entry IS a delivery point in CRuby, first or
/// not.
pub fn emitted_checkpoint() -> Result<(), Signal> {
    let Some(t) = current_thread_opt() else {
        return Ok(());
    };
    if !t.body_entered.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    deliver(&t, false)
}

fn deliver(t: &RThread, blocking: bool) -> Result<(), Signal> {
    if UNINTERRUPTIBLE.get() {
        return Ok(());
    }
    // OS signals are the main thread's alone, whoever they landed on.
    if t.is_main() && crate::builtins::signal::queued() {
        crate::builtins::signal::deliver()?;
    }
    let taken = {
        let mut ints = t.interrupts.lock();
        ints.due(blocking).and_then(|at| ints.queue.remove(at))
    };
    let Some(p) = taken else { return Ok(()) };
    crate::gvl::note_consumed();
    match p {
        Pending::Kill => Err(begin_dying(t)),
        Pending::Raise(exc) => {
            // Ruby makes the exception twice, once where `#raise` was called
            // and once where it lands, and a class with its own `#exception`
            // can tell.
            let exc = crate::dispatch::send_value(&exc, Symbol::intern("exception"), &[], None)?;
            // Here and not where `#raise` was called: the trace is the
            // target's.
            crate::builtins::exception::attach_backtrace(&exc);
            Err(Signal::Raise(exc))
        }
    }
}

/// Whether [`check_interrupt`] would unwind -- what a wait asks before it
/// leaves its list for one.
pub(super) fn interrupt_deliverable() -> bool {
    !UNINTERRUPTIBLE.get()
        && current_thread_opt().is_some_and(|t| {
            t.interrupts.lock().due(true).is_some()
                || (t.is_main() && crate::builtins::signal::queued())
        })
}

/// Wake the main thread if it is parked, for the signal waker. Answers whether
/// it is inside a blocking primitive, where a system call may need
/// interrupting too. `try_lock` because a lock's holder is awake.
pub(crate) fn wake_main_if_blocked() -> bool {
    let Some(t) = MAIN_THREAD.try_lock().and_then(|m| m.clone()) else {
        return false;
    };
    if !thread_is_asleep(&t) {
        return false;
    }
    if let Some(ctx) = t.ctx.try_lock().and_then(|c| c.clone()) {
        ctx.wake();
    }
    true
}

/// Run `f` with no interrupt delivered to this thread.
pub(super) fn masked<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            UNINTERRUPTIBLE.set(self.0);
        }
    }
    let _restore = Restore(UNINTERRUPTIBLE.replace(true));
    f()
}

/// `Thread.handle_interrupt(mask) { ... }`. Both edges are delivery points:
/// the entry for what the new mask makes immediate, the exit for what it held
/// back.
pub fn with_interrupt_mask(
    mask: Vec<(RubyValue, Timing)>,
    body: impl FnOnce() -> Result<RubyValue, Signal>,
) -> Result<RubyValue, Signal> {
    let Some(t) = current_thread_opt() else {
        return body();
    };
    t.interrupts.lock().masks.push(mask);
    let result = match deliver(&t, false) {
        Ok(()) => body(),
        Err(sig) => Err(sig),
    };
    t.interrupts.lock().masks.pop();
    // A kill already unwinding is not replaced by a raise that was waiting.
    match &result {
        Err(sig) if is_kill(sig) => {}
        _ => deliver(&t, false)?,
    }
    result
}

/// `(file, line, label)` rows, innermost first.
pub type Trace = Vec<(&'static str, u32, &'static str)>;

/// Where `t` is right now, for `#backtrace`. A thread's frames are its own to
/// read, so another thread asks for them and the target answers at its next
/// checkpoint; one asleep in a wait is woken to answer and goes back to it.
/// `None` for a thread that has ended.
///
/// A thread inside a blocking SYSCALL reaches no checkpoint, so after a moment
/// the answer is an empty trace, where ruby -- whose GVL lets it read a
/// stopped thread's stack -- names the call.
pub fn trace_of(t: &RThread) -> Option<Trace> {
    if is_current_thread(t) {
        return Some(crate::frames::caller_frames(0));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    {
        // Under the lock `finish` drains the list with, so a request is
        // either answered or dropped, never left behind.
        let life = t.life.lock();
        let going = life.outcome.is_some() || t.dying.load(Ordering::Relaxed);
        if going || t.ctx.lock().is_none() {
            return None;
        }
        t.trace_requests.lock().push(tx);
        crate::gvl::note_posted();
    }
    if let Some(ctx) = &*t.ctx.lock() {
        ctx.wake();
    }
    let slice = std::time::Duration::from_millis(1);
    let patience = Instant::now() + std::time::Duration::from_millis(50);
    loop {
        match crate::gvl::process_gvl().without(|| rx.recv_timeout(slice)) {
            Ok(trace) => return Some(trace),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        // Two threads may be asking each other.
        crate::service_interrupts();
        if Instant::now() > patience && t.blocking.load(Ordering::Relaxed) > 0 {
            return Some(Vec::new());
        }
    }
}

/// The target's half of [`trace_of`].
pub(crate) fn answer_trace_requests() {
    let Some(t) = current_thread_opt() else {
        return;
    };
    let asked = std::mem::take(&mut *t.trace_requests.lock());
    if asked.is_empty() {
        return;
    }
    let trace = crate::frames::caller_frames(0);
    for tx in asked {
        crate::gvl::note_consumed();
        // One that gave up has dropped its end.
        let _ = tx.send(trace.clone());
    }
}

/// `Thread#group` -- nil once the thread has ended.
pub fn thread_group(t: &RThread) -> Option<RubyValue> {
    if !thread_alive(t) {
        return None;
    }
    let group = t.group.lock().clone();
    Some(group.unwrap_or_else(crate::builtins::thread_group::default_group))
}

pub fn thread_set_group(t: &RThread, group: RubyValue) {
    *t.group.lock() = Some(group);
}

/// `Thread#pending_interrupt?(error = nil)` -- whether an asynchronous
/// `#raise`/`#kill` is queued for `t`, and of `class` when one is named.
pub fn thread_pending_interrupt(t: &RThread, class: Option<zeo_abi::ClassId>) -> bool {
    let ints = t.interrupts.lock();
    match class {
        None => !ints.queue.is_empty(),
        Some(c) => ints
            .queue
            .iter()
            .any(|p| crate::dispatch::is_a(pending_class(p), c)),
    }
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
/// The range is ruby's.
pub fn thread_set_priority(t: &RThread, v: i64) {
    t.priority.store(v.clamp(-3, 3), Ordering::Relaxed);
}

/// `Thread.stop` -- park the caller until someone calls `#wakeup`/`#run` on
/// it. A `#kill`/`#raise` still reaches a stopped thread.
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
    let w = Waiter::here(thread_current);
    park(&w, None, WaitKind::OnThreads);
    w.interruption()?;
    Ok(RubyValue::Nil)
}

/// `Kernel#sleep`: until the deadline, or until `#wakeup` ends it early.
pub fn thread_sleep(deadline: Option<Instant>) -> Result<(), Signal> {
    let w = Waiter::here(thread_current);
    park(&w, deadline, WaitKind::Free);
    w.interruption()
}

/// `Thread#wakeup` -- end the wait the target is in. A `Queue#pop` or a
/// `Mutex#lock` finds nothing changed and waits again; a `sleep` or a
/// `Thread.stop` is over. `Err` when the thread is already dead, which CRuby
/// reports as a `ThreadError`.
pub fn thread_wakeup(t: &RThread) -> Result<(), &'static str> {
    if !thread_alive(t) {
        return Err("killed thread");
    }
    let parked = t.parks.lock().last().map(|(w, _)| w.clone());
    if let Some(w) = parked {
        w.wake();
    }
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

/// `Thread.ignore_deadlock` -- set, the verdict in [`super::wait`] is never
/// raised.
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

/// `Thread#status` -- "run", "sleep" or "aborting" while alive, `false` after
/// a clean finish or a kill, `nil` after one that ended in an exception.
pub fn thread_status(t: &RThread) -> RubyValue {
    match &t.life.lock().outcome {
        Some(Outcome::Ended(Ok(_))) => return RubyValue::Bool(false),
        Some(_) => return RubyValue::Nil,
        None => {}
    }
    let word = match thread_state_word(t) {
        "sleep_forever" => "sleep",
        word => word,
    };
    RubyValue::Str(crate::string_new(word.to_string()))
}

/// The word `#inspect` ends with, which tells more than `#status` does.
fn thread_state_word(t: &RThread) -> &'static str {
    if !thread_alive(t) {
        return "dead";
    }
    match t.parks.lock().last() {
        Some((_, WaitKind::OnThreads)) => return "sleep_forever",
        Some((_, WaitKind::Free)) => return "sleep",
        None => {}
    }
    if t.blocking.load(Ordering::Relaxed) > 0 {
        return "sleep";
    }
    match t.dying.load(Ordering::Relaxed) {
        true => "aborting",
        false => "run",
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

/// `Thread#inspect` -- `#<Thread:0xADDR@name file:line status>`, CRuby's
/// shape, including the `Thread.new` call site (the main thread has none).
/// Shared with the at-termination report, which names the thread the same way.
pub fn thread_inspect(t: &RThread) -> String {
    let class = crate::dispatch::class_name(thread_class_id(t));
    let class = class.as_deref().unwrap_or("Thread");
    let addr = Arc::as_ptr(t) as usize;
    let name = t
        .name
        .lock()
        .as_ref()
        .map_or_else(String::new, |n| format!("@{n}"));
    let origin = thread_origin(t).map_or_else(String::new, |o| format!(" {o}"));
    let status = thread_state_word(t);
    format!("#<{class}:0x{addr:016x}{name}{origin} {status}>")
}

/// Whether the thread was given a body.
pub fn thread_started(t: &RThread) -> bool {
    t.started.load(Ordering::Relaxed)
}

/// The `Thread.new` call site (`file:line`) that `#inspect` shows. `None` for
/// the main thread.
pub fn thread_origin(t: &RThread) -> Option<String> {
    t.origin.get().cloned()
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
    match value.is_nil() {
        // CRuby deletes the slot, so `key?` turns false again.
        true => locals_of(t).lock().remove(&key),
        false => locals_of(t).lock().insert(key, value),
    };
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
    match value.is_nil() {
        // CRuby deletes the slot, so `thread_variable?` turns false again.
        true => t.tvars.lock().remove(&key),
        false => t.tvars.lock().insert(key, value),
    };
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

/// Waits until the thread has ended, or answers `false` at the deadline.
fn wait_for_end(t: &RThread, deadline: Option<Instant>) -> Result<bool, Signal> {
    let mut life = t.life.lock();
    while life.outcome.is_none() {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(false);
        }
        let w = life.joiners.enter(|| RubyValue::Thread(t.clone()));
        drop(life);
        let kind = match deadline {
            Some(_) => WaitKind::Free,
            None => WaitKind::OnThreads,
        };
        let parked = park(&w, deadline, kind);
        life = t.life.lock();
        life.joiners.leave(&w);
        if parked == Parked::Interrupted {
            drop(life);
            w.interruption()?;
            life = t.life.lock();
        }
    }
    drop(life);
    // A thread that ends by raising here queues that before it wakes its
    // joiners: `SystemExit` arrives once, not again after this returns.
    check_interrupt()?;
    // The OS thread is past everything a program can see. Collecting it here
    // means its thread-locals are released before the joiner goes on.
    let handle = t.handle.lock().take();
    if let Some(handle) = handle {
        let _ = handle.join();
    }
    Ok(true)
}

/// Blocks until the thread finishes, then returns its stored outcome --
/// `Err(Signal)` re-raises in the CALLER, CRuby's `thread_join` semantics.
/// A Rust PANIC inside the thread propagates here with its original
/// payload (same whole-process posture as every other runtime panic).
/// `join` and `value` share this; only what the caller does with the
/// `Ok` differs (`join` -> the thread itself, `value` -> the block's
/// result).
pub fn thread_outcome(t: &RThread) -> Result<RubyValue, Signal> {
    refuse_join(t)?;
    wait_for_end(t, None)?;
    stored_outcome(t)
}

fn stored_outcome(t: &RThread) -> Result<RubyValue, Signal> {
    let payload = match &mut t.life.lock().outcome {
        Some(Outcome::Ended(result)) => return result.clone(),
        Some(Outcome::Panicked(payload)) => payload.take(),
        None => return Ok(RubyValue::Nil),
    };
    match payload {
        Some(payload) => std::panic::resume_unwind(payload),
        None => panic!("a joined Ruby thread had panicked"),
    }
}

/// Joining YOURSELF is a `ThreadError`, not a wait: nobody is left to finish
/// the thread being waited on. The main thread ends only with the program, so
/// joining it is refused for the same reason.
fn refuse_join(t: &RThread) -> Result<(), Signal> {
    let who = match (is_current_thread(t), t.is_main()) {
        (true, _) => "current",
        (_, true) => "main",
        _ => return Ok(()),
    };
    Err(crate::dispatch::raise_error(
        "ThreadError",
        format!("Target thread must not be {who} thread"),
    ))
}

/// `Thread#join(limit = nil)`.
///
/// `Ok(false)` = the limit expired with the thread still running, which is
/// CRuby's `nil` return. A finished thread re-raises whatever it stored.
pub fn thread_join(t: &RThread, deadline: Option<Instant>) -> Result<bool, Signal> {
    refuse_join(t)?;
    if !wait_for_end(t, deadline)? {
        return Ok(false);
    }
    stored_outcome(t)?;
    Ok(true)
}

/// Whether the thread is still running (`Thread#alive?`).
pub fn thread_alive(t: &RThread) -> bool {
    t.life.lock().outcome.is_none()
}
