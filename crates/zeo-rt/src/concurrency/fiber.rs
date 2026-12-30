//! `Fiber` -- stackful coroutines over the `coroutine` module's corosensei
//! shim, and the switching rules of CRuby's `cont.c` on top of them.
//!
//! **The thread-pinned table.** `corosensei::Coroutine` is deliberately
//! `!Send` (no sound stackful-coroutine library can prove a suspended
//! stack's contents are Send), so a coroutine can never live inside
//! `RubyValue` -- which must stay `Send + Sync`. `RubyValue::Fiber` carries
//! an [`RFiber`] handle and the coroutine lives in a thread-local table on
//! the OS thread that first ran it. The restriction this imposes is exactly
//! ruby's own rule ("fiber called across threads"), so nothing is lost.
//!
//! **Switching.** corosensei gives one direction: a resumer runs a coroutine
//! until it suspends. Ruby needs any fiber to reach any other, because
//! `#transfer` establishes no resumer. So only the thread's own stack, the
//! root fiber, ever resumes a coroutine. A fiber that wants another one to
//! run suspends with a [`Hop`] naming it, and the loop in [`hop`] resumes
//! that one instead. A switch to or from the root costs one stack switch and
//! one between two fibers costs two.
//!
//! What a program may do is then only bookkeeping, and it is `cont.c`'s:
//! `prev` is the fiber a `Fiber.yield` returns to, `resuming` is the fiber
//! this one is waiting on, and `yielding` says it left by `Fiber.yield`. The
//! `FiberError`s are decided from those three.
//!
//! **Ending.** A body's value, or the exception it died of, goes to the
//! fiber [`return_fiber`] picks. `#kill` unwinds with the same private throw
//! `Thread#kill` uses, so it runs `ensure` and no `rescue` can stop it.
//!
//! A fiber never run to completion is torn down with the TERMINATE protocol
//! at its thread's tail ([`terminate_thread_fibers`], called from
//! `exec::run_main` and `Thread.new` bodies) or once nothing refers to it
//! ([`reap`]): the suspended coroutine is resumed one last time with
//! [`FiberInput::Terminate`], so its live values release through ordinary
//! `Result` propagation -- never a native stack unwind, which
//! Cranelift-compiled frames cannot support. `ensure` bodies are skipped and
//! rescue never matches (see [`Signal::Terminate`]), so no Ruby code
//! observably executes -- CRuby's own "no ensure on never-finished fibers".
//! The TLS destructor itself only ever `force_reset`s (see [`CoroTable`]).

use crate::builtins::fiber_error;
use crate::collections::{hash_delete, hash_get, hash_set};
use crate::coroutine::{Coroutine, CoroutineResult};
use crate::{RubyValue, Signal, Symbol};
use corosensei::stack::DefaultStack;
use parking_lot::Mutex as PlMutex;
use std::cell::{Cell, RefCell, UnsafeCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// What a fiber runs: the block of a `Fiber.new`, or the runtime's own
/// iteration behind an `Enumerator#next`.
type Body = Box<dyn FnOnce(&[RubyValue]) -> Result<RubyValue, Signal> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Created,
    Resumed,
    Suspended,
    Terminated,
}

/// The part of a fiber's switching state any thread may ask about, packed
/// into [`FiberHandle::state`].
#[derive(Clone, Copy)]
struct State {
    status: Status,
    /// `false` in a fiber `Fiber.allocate` or `#dup` made.
    initialized: bool,
    /// A fiber resumed this one and waits for it: `prev` is set.
    waited_for: bool,
    /// This one waits for a fiber it resumed: `resuming` is set.
    resuming: bool,
    /// It left by `Fiber.yield`.
    yielding: bool,
    killed: bool,
}

impl State {
    fn new(status: Status) -> State {
        State {
            status,
            initialized: status == Status::Resumed,
            waited_for: false,
            resuming: false,
            yielding: false,
            killed: false,
        }
    }

    fn pack(self) -> u32 {
        self.status as u32
            | u32::from(self.initialized) << 2
            | u32::from(self.waited_for) << 3
            | u32::from(self.resuming) << 4
            | u32::from(self.yielding) << 5
            | u32::from(self.killed) << 6
    }

    fn unpack(bits: u32) -> State {
        let on = |bit: u32| bits >> bit & 1 != 0;
        State {
            status: match bits & 3 {
                0 => Status::Created,
                1 => Status::Resumed,
                2 => Status::Suspended,
                _ => Status::Terminated,
            },
            initialized: on(2),
            waited_for: on(3),
            resuming: on(4),
            yielding: on(5),
            killed: on(6),
        }
    }
}

/// A link to another fiber, which only the owning thread follows, inside a
/// handle every thread can hold. A switch reads and writes the links several
/// times, and taking a lock each time was a third of what it cost.
struct Link(UnsafeCell<Option<RFiber>>);

// SAFETY: the two methods are the only access, both refuse every thread but
// the owner, and neither lets a reference out or runs other code while it
// holds one. So there is never a second reader or writer.
unsafe impl Sync for Link {}

impl Link {
    /// Point it elsewhere, answering what it was.
    fn set(&self, owner: u64, target: Option<RFiber>) -> Option<RFiber> {
        if owner != thread_token() {
            return None;
        }
        // SAFETY: see the `Sync` impl. The old value is dropped by the caller.
        unsafe { std::mem::replace(&mut *self.0.get(), target) }
    }

    fn get(&self, owner: u64) -> Option<RFiber> {
        if owner != thread_token() {
            return None;
        }
        // SAFETY: see the `Sync` impl. Cloning only counts.
        unsafe { (*self.0.get()).clone() }
    }
}

/// The Send+Sync half of a Fiber -- what `RubyValue::Fiber` actually
/// carries. The coroutine itself is in [`FIBERS`] on `owner`'s thread.
pub struct FiberHandle {
    id: u64,
    /// [`thread_token`] of the thread it belongs to.
    owner: u64,
    /// `Fiber`, or the `class F < Fiber` this one was made as.
    class: zeo_abi::ClassId,
    /// A packed [`State`]. Written only by the owning thread, so it needs no
    /// read-modify-write.
    state: AtomicU32,
    prev: Link,
    resuming: Link,
    /// `None` once the fiber has started.
    body: PlMutex<Option<Body>>,
    /// Where in [`FIBERS`] the coroutine is, once it has started.
    slot: AtomicUsize,
    /// This fiber's OWN execution context while it's suspended -- the
    /// `$!`/rescue stack, proc return-homes, live `catch` tags, and
    /// backtrace frames, swapped into the ambient cells whenever it runs
    /// (see `crate::ec`), the isolated context CRuby's per-fiber `saved_ec`
    /// provides. Starts fresh: a new fiber has no exception in flight,
    /// homes, catch frames, or backtrace, whatever its creator was doing.
    ///
    /// `None` while it runs, and before it ever has.
    saved_ec: PlMutex<Option<Box<crate::ec::Ec>>>,
    /// `Fiber[]`/`Fiber.[]=`/`#storage`: a Hash, or nil until the first
    /// write. A new fiber copies its creator's; writes are private after.
    storage: PlMutex<RubyValue>,
    /// `Fiber#blocking?`. A blocking fiber never consults a scheduler.
    blocking: AtomicBool,
    /// `.frozen?` state -- flag-only (freezing a Fiber changes nothing
    /// observable: resuming a frozen fiber is legal in CRuby).
    frozen: AtomicBool,
    /// `"file:line"` of the block, which `#inspect` names. `None` for the
    /// root fiber and for one without a block.
    origin: PlMutex<Option<String>>,
}

impl FiberHandle {
    fn new(class: zeo_abi::ClassId, status: Status) -> FiberHandle {
        FiberHandle {
            // The root fiber is 0.
            id: match status {
                Status::Resumed => 0,
                _ => NEXT_FIBER_ID.fetch_add(1, Ordering::Relaxed),
            },
            owner: thread_token(),
            class,
            state: AtomicU32::new(State::new(status).pack()),
            prev: Link(UnsafeCell::new(None)),
            resuming: Link(UnsafeCell::new(None)),
            body: PlMutex::new(None),
            slot: AtomicUsize::new(0),
            saved_ec: PlMutex::new(None),
            storage: PlMutex::new(RubyValue::Nil),
            blocking: AtomicBool::new(status == Status::Resumed),
            frozen: AtomicBool::new(false),
            origin: PlMutex::new(None),
        }
    }

    /// `Fiber#frozen?` -- see the `frozen` field.
    pub fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::Relaxed)
    }

    /// `Fiber#freeze`'s storage half; repeat calls are harmless no-ops.
    pub fn set_frozen(&self) {
        self.frozen.store(true, Ordering::Relaxed);
    }

    fn state(&self) -> State {
        State::unpack(self.state.load(Ordering::Relaxed))
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state();
        change(&mut state);
        self.state.store(state.pack(), Ordering::Relaxed);
    }

    /// The fiber that resumed this one, which is not waiting for it any more.
    fn take_prev(&self) -> Option<RFiber> {
        if !self.state().waited_for {
            return None;
        }
        self.update(|s| s.waited_for = false);
        let prev = self.prev.set(self.owner, None)?;
        prev.update(|s| s.resuming = false);
        prev.resuming.set(prev.owner, None);
        Some(prev)
    }

    /// `self` resumes `target` and waits for it.
    fn wait_for(self: &Arc<Self>, target: &RFiber) {
        self.update(|s| s.resuming = true);
        self.resuming.set(self.owner, Some(target.clone()));
        target.update(|s| {
            s.waited_for = true;
            s.yielding = false;
        });
        target.prev.set(target.owner, Some(self.clone()));
    }

    /// The fiber this one resumed and waits for.
    fn waiting_on(&self) -> Option<RFiber> {
        match self.state().resuming {
            true => self.resuming.get(self.owner),
            false => None,
        }
    }

    pub fn class_id(&self) -> zeo_abi::ClassId {
        self.class
    }

    pub fn is_blocking(&self) -> bool {
        self.blocking.load(Ordering::Relaxed)
    }
}

impl Drop for FiberHandle {
    /// A suspended fiber nothing refers to can never run again. Its stack is
    /// not torn down here -- a drop can happen under any lock -- but listed
    /// for the next [`reap`].
    fn drop(&mut self) {
        if self.state().status == Status::Suspended
            && self.id != 0
            && THREAD_TOKEN.try_with(Cell::get) == Ok(self.owner)
        {
            let doomed = (*self.slot.get_mut(), self.id);
            let _ = DOOMED.try_with(|d| {
                if let Ok(mut d) = d.try_borrow_mut() {
                    d.push(doomed);
                }
            });
        }
    }
}

pub type RFiber = Arc<FiberHandle>;

/// What wakes a suspended fiber.
pub enum FiberInput {
    /// What a `resume`, a `transfer`, a `Fiber.yield` or a finished body
    /// passed on, as the suspended call answers it.
    Value(RubyValue),
    /// The arguments a fiber starts with.
    Args(Vec<RubyValue>),
    /// Anything to unwind with instead: `Fiber#raise`, or whatever ended the
    /// fiber this one was waiting on.
    Unwind(Signal),
    /// Teardown: the fiber is being disposed of. The suspended point wakes
    /// as `Err(Signal::Terminate)` and the body unwinds through ordinary
    /// `Result` propagation -- releases run, `ensure` bodies are skipped,
    /// rescue never matches (see [`Signal::Terminate`]). Delivered only by
    /// [`terminate_coro`].
    Terminate,
}

/// A suspended or finished coroutine's last word: who runs now, and what it
/// is told.
struct Hop {
    target: RFiber,
    input: FiberInput,
}

/// The return is `None` for a torn-down fiber, which hands control to nobody.
type FiberCoro = Coroutine<FiberInput, Hop, Option<Hop>>;

/// A coroutine table whose DROP never unwinds a suspended stack: any
/// coroutine still here when the thread's TLS dies is `force_reset` (marked
/// complete, stack contents leaked). The real teardown -- resuming with
/// [`FiberInput::Terminate`] so live values release -- runs earlier, at the
/// thread tails ([`terminate_thread_fibers`]), where every other
/// thread-local the unwinding code touches is still alive; TLS destruction
/// order is unspecified, so the destructor itself must not run compiled
/// code. (corosensei's own drop would force-UNWIND the stack instead --
/// native unwinding Cranelift-compiled frames cannot support.)
///
/// A handle knows its coroutine's slot, so a switch finds it without a
/// lookup. The id beside it tells a slot's old owner from its new one.
#[derive(Default)]
struct CoroTable {
    slots: Vec<Option<(u64, FiberCoro)>>,
    free: Vec<usize>,
    /// Stacks of finished fibers, for the next ones. Mapping one costs more
    /// than everything else about a short fiber.
    stacks: Vec<DefaultStack>,
}

/// How many spare stacks a thread keeps.
const SPARE_STACKS: usize = 32;

impl CoroTable {
    /// The coroutine in `slot`, which stays reserved for it.
    fn take(&mut self, slot: usize, id: u64) -> Option<FiberCoro> {
        self.slots
            .get_mut(slot)?
            .take_if(|(held, _)| *held == id)
            .map(|(_, coro)| coro)
    }

    fn put(&mut self, slot: usize, id: u64, coro: FiberCoro) {
        if let Some(place) = self.slots.get_mut(slot) {
            *place = Some((id, coro));
        }
    }

    fn reserve(&mut self) -> usize {
        self.free.pop().unwrap_or_else(|| {
            self.slots.push(None);
            self.slots.len() - 1
        })
    }

    /// A finished coroutine's slot and stack are free again.
    fn retire(&mut self, slot: Option<usize>, coro: FiberCoro) {
        self.free.extend(slot);
        if self.stacks.len() < SPARE_STACKS {
            self.stacks.push(coro.into_stack());
        }
    }
}

impl Drop for CoroTable {
    fn drop(&mut self) {
        for (_, mut coro) in self.slots.drain(..).flatten() {
            if !coro.done() {
                // SAFETY: leaks the suspended stack's contents instead of
                // dropping them -- the documented last resort for a
                // never-drained thread (a panicking body, a unit test); no
                // code runs, so no dead-TLS access.
                unsafe { coro.force_reset() };
            }
        }
    }
}

/// Dispose of one coroutine: if it ever started and is not finished, resume
/// it with [`FiberInput::Terminate`] (under a scratch execution context, so
/// its landing pops cannot touch the disposer's own stacks) until it
/// completes -- bounded, because a fiber that suspends AGAIN during teardown
/// is a bug -- then `force_reset` whatever remains.
fn terminate_coro(slot: Option<usize>, mut coro: FiberCoro) {
    if coro.started() && !coro.done() {
        let mut scratch = crate::ec::Ec::default();
        crate::ec::swap(&mut scratch);
        let mut finished = false;
        for _ in 0..8 {
            if let CoroutineResult::Return(_) =
                crate::coroutine::resume(&mut coro, FiberInput::Terminate)
            {
                finished = true;
                break;
            }
        }
        crate::ec::swap(&mut scratch);
        debug_assert!(finished, "a fiber suspended through 8 Terminate resumes");
    }
    if !coro.done() {
        // SAFETY: unstarted (empty stack), or the debug-asserted bug case
        // where leaking beats unwinding.
        unsafe { coro.force_reset() };
    }
    FIBERS.with(|f| f.borrow_mut().retire(slot, coro));
}

/// The Terminate-protocol drain for this thread's fibers -- called at the
/// thread tails (`exec::run_main`'s program closure, `Thread.new` bodies)
/// while every thread-local is still alive.
pub fn terminate_thread_fibers() {
    loop {
        let drained: Vec<FiberCoro> = FIBERS.with(|f| {
            f.borrow_mut()
                .slots
                .iter_mut()
                .flat_map(Option::take)
                .map(|(_, c)| c)
                .collect()
        });
        if drained.is_empty() {
            break;
        }
        for coro in drained {
            terminate_coro(None, coro);
        }
    }
    FIBERS.with(|f| {
        let mut table = f.borrow_mut();
        table.slots.clear();
        table.free.clear();
        table.stacks.clear();
    });
    DOOMED.with(|d| d.borrow_mut().clear());
}

/// Tear down the suspended fibers nothing refers to any more. Called where a
/// new one is about to need a stack, which bounds how many can pile up.
fn reap() {
    loop {
        let Some((slot, id)) = DOOMED.with(|d| d.borrow_mut().pop()) else {
            return;
        };
        if let Some(coro) = FIBERS.with(|f| f.borrow_mut().take(slot, id)) {
            terminate_coro(Some(slot), coro);
        }
    }
}

thread_local! {
    static FIBERS: RefCell<CoroTable> = RefCell::new(CoroTable::default());
    /// See [`FiberHandle`]'s `Drop`.
    static DOOMED: RefCell<Vec<(usize, u64)>> = const { RefCell::new(Vec::new()) };
    /// Which thread this is, for [`FiberHandle::owner`]. Never reused, unlike
    /// an address.
    static THREAD_TOKEN: Cell<u64> = {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Cell::new(NEXT.fetch_add(1, Ordering::Relaxed))
    };
    /// The fiber running on this thread, `None` until somebody asks.
    static CURRENT_FIBER: RefCell<Option<RFiber>> = const { RefCell::new(None) };
    /// This thread's root fiber -- the implicit fiber the thread runs in
    /// before any `Fiber.new`. Lazily created so its identity stays stable
    /// (`Fiber.current.equal?(Fiber.current)` at the top level).
    static ROOT_FIBER: RefCell<Option<RFiber>> = const { RefCell::new(None) };
    /// CRuby's `th->blocking`: how many reasons this thread's running fiber
    /// has to block for real rather than ask a scheduler. `Fiber.blocking?`
    /// answers it.
    static BLOCKING: Cell<u32> = const { Cell::new(1) };
}

fn thread_token() -> u64 {
    THREAD_TOKEN.with(Cell::get)
}

/// This thread's root fiber handle, created on first need. It never holds a
/// coroutine (the thread's native stack IS its stack) and is always alive.
fn root_fiber() -> RFiber {
    ROOT_FIBER.with(|r| {
        r.borrow_mut()
            .get_or_insert_with(|| {
                Arc::new(FiberHandle::new(zeo_abi::FIBER_CLASS, Status::Resumed))
            })
            .clone()
    })
}

/// The fiber running right now on this thread.
pub(crate) fn current_handle() -> RFiber {
    with_current(RFiber::clone)
}

/// `f` must not switch fibers.
fn with_current<R>(f: impl FnOnce(&RFiber) -> R) -> R {
    CURRENT_FIBER.with(|c| {
        if let Some(current) = &*c.borrow() {
            return f(current);
        }
        let root = root_fiber();
        f(c.borrow_mut().insert(root))
    })
}

/// Whether `handle` is the fiber executing right now -- `#storage`/`#storage=`
/// are legal only on the current fiber (CRuby's own restriction).
pub fn fiber_is_current(handle: &RFiber) -> bool {
    with_current(|c| Arc::ptr_eq(handle, c))
}

/// `Fiber#inspect`/`#to_s` -- `#<Fiber:0xADDR file:line (state)>`.
pub fn fiber_inspect(handle: &RFiber) -> String {
    let is = handle.state();
    let state = match is.status {
        Status::Created => "created",
        Status::Resumed => "resumed",
        Status::Suspended => "suspended",
        Status::Terminated => "terminated",
    };
    let by = match is.resuming {
        true => " by resuming",
        false => "",
    };
    let origin = handle
        .origin
        .lock()
        .as_deref()
        .map_or_else(String::new, |o| format!(" {o}"));
    format!(
        "#<{}:0x{:016x}{origin} ({state}{by})>",
        crate::dispatch::class_name(handle.class).unwrap_or_else(|| "Fiber".to_string()),
        Arc::as_ptr(handle) as *const () as usize
    )
}

/// `Fiber.current` -- the running fiber as a Ruby value.
pub fn fiber_current() -> RubyValue {
    RubyValue::Fiber(current_handle())
}

/// Process-wide (not per-thread) so a handle's id says which fiber it is
/// unambiguously even if handles travel between threads (only RUNNING one is
/// thread-pinned, not holding it). 0 is every root fiber.
static NEXT_FIBER_ID: AtomicU64 = AtomicU64::new(1);

/// How a fiber is to start, the keywords of `Fiber.new`.
#[derive(Default)]
pub struct FiberOptions {
    pub blocking: bool,
    /// `None` copies the creating fiber's.
    pub storage: Option<RubyValue>,
}

/// `Fiber.allocate` -- a handle with no body, on which every method but
/// `initialize` answers `FiberError: uninitialized fiber`.
pub fn fiber_allocate(class: zeo_abi::ClassId) -> RFiber {
    Arc::new(FiberHandle::new(class, Status::Created))
}

/// Give an allocated fiber its body. `false` when it has had one.
pub fn fiber_initialize(handle: &RFiber, block: &crate::RProc, options: FiberOptions) -> bool {
    let block = block.clone();
    if !install_body(handle, Box::new(move |args| block.call(args)), options) {
        return false;
    }
    *handle.origin.lock() =
        crate::frames::current_location().map(|(file, line)| format!("{file}:{line}"));
    true
}

fn install_body(handle: &RFiber, body: Body, options: FiberOptions) -> bool {
    if handle.state().initialized {
        return false;
    }
    handle.update(|s| s.initialized = true);
    *handle.body.lock() = Some(body);
    handle.blocking.store(options.blocking, Ordering::Relaxed);
    *handle.storage.lock() = match options.storage {
        Some(v) => copy_storage(&v),
        None => inherited_storage(),
    };
    true
}

/// A fiber around the runtime's own iteration (CRuby's `rb_fiber_new`).
pub(crate) fn fiber_for(
    body: impl FnOnce(&[RubyValue]) -> Result<RubyValue, Signal> + Send + Sync + 'static,
) -> RFiber {
    let handle = fiber_allocate(zeo_abi::FIBER_CLASS);
    install_body(&handle, Box::new(body), FiberOptions::default());
    handle
}

/// `Fiber#dup`/`#clone`'s payload: a fresh handle with nothing to run, as
/// CRuby's shallow copy skips the stack. Storage is copied (`dup`'s shallow
/// ivar rule); the frozen flag is the caller's business (`dup_value`'s
/// `keep_frozen`).
pub fn dup_uninitialized(src: &FiberHandle) -> RFiber {
    let copy = FiberHandle::new(src.class, Status::Created);
    *copy.storage.lock() = copy_storage(&src.storage.lock());
    *copy.origin.lock() = src.origin.lock().clone();
    Arc::new(copy)
}

fn check_initialized(handle: &RFiber) -> Result<(), Signal> {
    match handle.state().initialized {
        true => Ok(()),
        false => Err(fiber_error!("uninitialized fiber")),
    }
}

// ---------------------------------------------------------------------------
// Switching
// ---------------------------------------------------------------------------

/// Let `target` run until something hops back here. Runs on the calling
/// fiber's stack; see the module docs for why only the root resumes.
fn hop(target: RFiber, input: FiberInput) -> FiberInput {
    if !with_current(|c| c.id == 0) {
        return match crate::coroutine::yield_current(Hop { target, input }) {
            Some(input) => input,
            None => unreachable!("a current fiber runs on a coroutine"),
        };
    }
    let mut next = Hop { target, input };
    let root = enter(next.target.clone());
    drop(root);
    loop {
        // `target` is current and its context installed.
        let Hop { target, input } = next;
        // Checked OUT of the table while running (not borrowed in place): the
        // body may itself create fibers, which needs the `RefCell` free.
        let id = target.id;
        let slot = target.slot.load(Ordering::Relaxed);
        let (slot, mut coro) = match FIBERS.with(|f| f.borrow_mut().take(slot, id)) {
            Some(coro) => (slot, coro),
            None => start(&target),
        };
        // `CURRENT_FIBER` holds it while it runs.
        drop(target);
        // Sound because one thread's fibers never run concurrently. A Rust
        // panic propagating out of the resume skips the swap back --
        // acceptable: a runtime panic is already a dying process here.
        next = match crate::coroutine::resume(&mut coro, input) {
            CoroutineResult::Yield(hop) => {
                FIBERS.with(|f| f.borrow_mut().put(slot, id, coro));
                hop
            }
            CoroutineResult::Return(Some(hop)) => {
                FIBERS.with(|f| f.borrow_mut().retire(Some(slot), coro));
                hop
            }
            CoroutineResult::Return(None) => {
                unreachable!("only terminate_coro ends a fiber without a successor")
            }
        };
        let left = enter(next.target.clone());
        // Possibly its last reference, so not while anything is borrowed.
        drop(left);
        if next.target.id == 0 {
            return next.input;
        }
    }
}

/// Make `target` the current fiber and install its context, saving the one
/// of the fiber it replaces, which is the answer.
fn enter(target: RFiber) -> Option<RFiber> {
    // Reused, so that a switch allocates nothing.
    let mut context = target.saved_ec.lock().take().unwrap_or_default();
    crate::ec::swap(&mut context);
    let left = CURRENT_FIBER.with(|c| c.borrow_mut().replace(target));
    if let Some(left) = &left {
        *left.saved_ec.lock() = Some(context);
    }
    left
}

/// The coroutine of a fiber about to run for the first time, and its slot.
fn start(handle: &RFiber) -> (usize, FiberCoro) {
    reap();
    let body = handle.body.lock().take();
    let (slot, stack) = FIBERS.with(|f| {
        let mut table = f.borrow_mut();
        (table.reserve(), table.stacks.pop())
    });
    handle.slot.store(slot, Ordering::Relaxed);
    // Nothing on a fiber's own stack may hold its handle, or an abandoned
    // fiber would keep itself alive.
    let coro =
        crate::coroutine::new_fiber_on(stack.unwrap_or_default(), move |first: FiberInput| {
            // Running on the coroutine's own (heap-allocated) stack now: the
            // thread's pthread bounds are wrong here, so install this stack's
            // own overflow floor before any compiled prologue checks it.
            crate::stack_guard::set_floor(crate::stack_guard::fiber_floor_here());
            let args = match first {
                FiberInput::Args(args) => Ok(args),
                FiberInput::Value(v) => Ok(vec![v]),
                FiberInput::Unwind(sig) => Err(sig),
                // Torn down before ever running: nothing to unwind.
                FiberInput::Terminate => Err(Signal::Terminate),
            };
            let result = args.and_then(|args| {
                let Some(body) = body else {
                    return Err(fiber_error!("uninitialized fiber"));
                };
                if with_current(|c| c.is_blocking()) {
                    BLOCKING.set(BLOCKING.get() + 1);
                }
                body(&args)
            });
            // A fiber being torn down is not the current one: the disposer is.
            if matches!(result, Err(Signal::Terminate)) {
                return None;
            }
            Some(conclude(&current_handle(), result))
        });
    (slot, coro)
}

/// A finished body's outcome, and the fiber that hears of it (CRuby's
/// `rb_fiber_terminate`).
fn conclude(me: &RFiber, result: Result<RubyValue, Signal>) -> Hop {
    if me.is_blocking() {
        BLOCKING.set(BLOCKING.get().saturating_sub(1));
    }
    me.update(|s| s.status = Status::Terminated);
    let killed = me.state().killed;
    let mut input = match result {
        Ok(v) => FiberInput::Value(v),
        Err(sig) if killed && crate::thread::is_kill(&sig) => FiberInput::Value(RubyValue::Nil),
        Err(sig) => FiberInput::Unwind(crate::thread::stray_jump(sig)),
    };
    let mut target = match me.take_prev() {
        Some(prev) => prev,
        // Entered by `#transfer`, so nobody waits for it: the innermost fiber
        // the root is resuming takes over.
        None => {
            let mut at = root_fiber();
            while let Some(next) = at.waiting_on() {
                at = next;
            }
            at
        }
    };
    if target.state().status == Status::Terminated {
        target = root_fiber();
        input = FiberInput::Unwind(fiber_error!("dead fiber called"));
    }
    arrive(&target);
    Hop { target, input }
}

/// Mark `target` as the fiber about to run.
fn arrive(target: &RFiber) {
    target.update(|s| s.status = Status::Resumed);
}

/// CRuby's `fiber_switch`: suspend the calling fiber and run `target`, until
/// something switches back. `resuming` establishes the caller as the fiber
/// `target` yields to, and `yielding` says the caller leaves by `Fiber.yield`.
///
/// Holds neither fiber while suspended: see [`start`].
fn switch(
    target: RFiber,
    input: FiberInput,
    resuming: bool,
    yielding: bool,
) -> Result<RubyValue, Signal> {
    let me = current_handle();
    if Arc::ptr_eq(&me, &target) {
        return received(input);
    }
    if target.owner != me.owner {
        return Err(fiber_error!("fiber called across threads"));
    }
    if target.state().status == Status::Terminated {
        return Err(fiber_error!("dead fiber called"));
    }
    me.update(|s| {
        s.status = Status::Suspended;
        s.yielding = yielding;
    });
    if resuming {
        me.wait_for(&target);
    }
    arrive(&target);
    let blocking = me.is_blocking();
    if blocking {
        BLOCKING.set(BLOCKING.get().saturating_sub(1));
    }
    drop(me);
    let input = hop(target, input);
    if matches!(input, FiberInput::Terminate) {
        return Err(Signal::Terminate);
    }
    if blocking {
        BLOCKING.set(BLOCKING.get() + 1);
    }
    if crate::gvl::interrupts_pending_anywhere() {
        crate::thread::check_interrupt()?;
    }
    if with_current(|c| c.state().killed) {
        return Err(crate::thread::kill_signal());
    }
    received(input)
}

fn received(input: FiberInput) -> Result<RubyValue, Signal> {
    match input {
        FiberInput::Value(v) => Ok(v),
        FiberInput::Args(args) => Ok(pack_values(&args)),
        // The backtrace an exception gets here names this fiber's frames.
        FiberInput::Unwind(sig) => {
            if let Signal::Raise(exc) = &sig {
                crate::builtins::exception::attach_backtrace(exc);
            }
            Err(sig)
        }
        FiberInput::Terminate => Err(Signal::Terminate),
    }
}

/// `Fiber#resume(*args)` -- feed values in and run to the next yield/return.
pub fn fiber_resume(handle: &RFiber, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    resume_with(handle, passed_to(handle, args))
}

/// `args` as `handle` receives them: a block's arguments if it has yet to
/// start, and otherwise the value its suspended call answers.
fn passed_to(handle: &RFiber, args: &[RubyValue]) -> FiberInput {
    match handle.state().status {
        Status::Created => FiberInput::Args(args.to_vec()),
        _ => FiberInput::Value(pack_values(args)),
    }
}

fn resume_with(handle: &RFiber, input: FiberInput) -> Result<RubyValue, Signal> {
    check_initialized(handle)?;
    let current = fiber_is_current(handle);
    let refusal = {
        let links = handle.state();
        if matches!(input, FiberInput::Unwind(_)) && links.status == Status::Created {
            Some("cannot raise exception on unborn fiber")
        } else if links.status == Status::Terminated {
            Some("attempt to resume a terminated fiber")
        } else if current {
            Some("attempt to resume the current fiber")
        } else if links.waited_for {
            Some("attempt to resume a resumed fiber (double resume)")
        } else if links.resuming {
            Some("attempt to resume a resuming fiber")
        } else if !links.yielding && links.status != Status::Created {
            Some("attempt to resume a transferring fiber")
        } else {
            None
        }
    };
    match refusal {
        Some(why) => Err(fiber_error!("{}", why)),
        None => switch(handle.clone(), input, true, false),
    }
}

/// `Fiber#transfer(*args)` -- symmetric control transfer.
pub fn fiber_transfer(handle: &RFiber, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    transfer_with(handle, passed_to(handle, args))
}

fn transfer_with(handle: &RFiber, input: FiberInput) -> Result<RubyValue, Signal> {
    check_initialized(handle)?;
    let refusal = {
        let links = handle.state();
        if links.resuming {
            Some("attempt to transfer to a resuming fiber")
        } else if links.yielding {
            Some("attempt to transfer to a yielding fiber")
        } else {
            None
        }
    };
    match refusal {
        Some(why) => Err(fiber_error!("{}", why)),
        None => switch(handle.clone(), input, false, false),
    }
}

/// `Fiber.yield(*args)` -- suspend back to the fiber that resumed this one,
/// and answer what the next `resume` passes in.
pub fn fiber_yield(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    let Some(prev) = with_current(|c| c.take_prev()) else {
        return Err(fiber_error!("attempt to yield on a not resumed fiber"));
    };
    switch(prev, FiberInput::Value(pack_values(args)), false, true)
}

/// `Fiber#raise(exc)` -- wake the fiber where it is suspended with `exc`
/// raised there. One that is resuming another passes it on to that one.
pub fn fiber_raise(handle: &RFiber, exc: RubyValue) -> Result<RubyValue, Signal> {
    unwind_with(handle, Signal::Raise(exc))
}

fn unwind_with(handle: &RFiber, sig: Signal) -> Result<RubyValue, Signal> {
    check_initialized(handle)?;
    if fiber_is_current(handle) {
        return Err(sig);
    }
    if handle.owner != thread_token() {
        return Err(fiber_error!("fiber called across threads"));
    }
    let deeper = handle.waiting_on();
    let is = handle.state();
    let transferring = is.status == Status::Suspended && !is.yielding;
    match deeper {
        Some(inner) => unwind_with(&inner, sig),
        None if transferring => transfer_with(handle, FiberInput::Unwind(sig)),
        None => resume_with(handle, FiberInput::Unwind(sig)),
    }
}

/// `Fiber#kill` -- end a fiber where it is suspended, running its `ensure`
/// blocks. One that never started just ends. `false` when it was killed
/// before.
pub fn fiber_kill(handle: &RFiber) -> Result<bool, Signal> {
    check_initialized(handle)?;
    let is = handle.state();
    if is.killed {
        return Ok(false);
    }
    handle.update(|s| s.killed = true);
    match is.status {
        Status::Terminated => return Ok(true),
        Status::Created => {
            handle.update(|s| s.status = Status::Terminated);
            let body = handle.body.lock().take();
            drop(body);
            return Ok(true);
        }
        _ => {}
    }
    unwind_with(handle, crate::thread::kill_signal()).map(|_| true)
}

pub fn fiber_alive(handle: &RFiber) -> bool {
    handle.state().status != Status::Terminated
}

/// `Fiber#alive?` and the rest refuse a fiber `initialize` never reached.
pub fn fiber_checked_alive(handle: &RFiber) -> Result<bool, Signal> {
    check_initialized(handle)?;
    Ok(fiber_alive(handle))
}

/// The frames of `handle`, innermost first: none before it starts or once it
/// has ended.
pub fn fiber_trace(handle: &RFiber) -> crate::thread::Trace {
    if fiber_is_current(handle) {
        return crate::frames::caller_frames(0);
    }
    if !fiber_alive(handle) {
        return Vec::new();
    }
    let context = handle.saved_ec.lock();
    context.as_ref().map_or_else(Vec::new, |ec| ec.trace())
}

// ---------------------------------------------------------------------------
// Blocking
// ---------------------------------------------------------------------------

/// `Fiber.blocking?`'s count; 0 when the running fiber is non-blocking.
pub fn blocking_count() -> u32 {
    BLOCKING.get()
}

/// `fork` leaves the child one fiber that matters, the one that called it, and
/// that one blocks: it has taken the place of the thread's own.
pub(super) fn block_after_fork() {
    with_current(|c| c.blocking.store(true, Ordering::Relaxed));
    BLOCKING.set(1);
}

/// `Fiber.blocking { |fiber| ... }`.
pub fn fiber_blocking(
    body: impl FnOnce(RubyValue) -> Result<RubyValue, Signal>,
) -> Result<RubyValue, Signal> {
    let me = current_handle();
    if me.is_blocking() {
        return body(RubyValue::Fiber(me));
    }
    me.blocking.store(true, Ordering::Relaxed);
    BLOCKING.set(BLOCKING.get() + 1);
    let result = body(RubyValue::Fiber(me.clone()));
    me.blocking.store(false, Ordering::Relaxed);
    BLOCKING.set(BLOCKING.get().saturating_sub(1));
    result
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

fn copy_storage(storage: &RubyValue) -> RubyValue {
    match storage {
        RubyValue::Hash(h) => {
            let pairs = h.lock().values().cloned().collect();
            RubyValue::Hash(crate::hash_new(pairs))
        }
        _ => RubyValue::Nil,
    }
}

/// A copy of the running fiber's storage, which a new fiber or thread starts
/// with.
pub(crate) fn inherited_storage() -> RubyValue {
    copy_storage(&current_handle().storage.lock())
}

/// Seed the calling thread's root fiber with its creator's storage.
pub(crate) fn adopt_storage(storage: RubyValue) {
    if !storage.is_nil() {
        *root_fiber().storage.lock() = storage;
    }
}

/// `Fiber[key]` -- read the CURRENT fiber's storage (nil if unset).
pub fn fiber_storage_get(key: Symbol) -> RubyValue {
    match &*current_handle().storage.lock() {
        RubyValue::Hash(h) => hash_get(h, &RubyValue::Symbol(key)),
        _ => RubyValue::Nil,
    }
}

/// `Fiber[key] = value` -- write the current fiber's storage, allocating it on
/// the first write. Nil deletes the key.
pub fn fiber_storage_set(key: Symbol, value: RubyValue) {
    let me = current_handle();
    let mut storage = me.storage.lock();
    let key = RubyValue::Symbol(key);
    match (&*storage, value.is_nil()) {
        (RubyValue::Hash(h), true) => {
            hash_delete(h, &key);
        }
        (RubyValue::Hash(h), false) => {
            hash_set(h, key, value);
        }
        (_, true) => {}
        (_, false) => *storage = RubyValue::Hash(crate::hash_new(vec![(key, value)])),
    }
}

/// `Fiber#storage` -- a copy of `handle`'s storage, or nil if it was never
/// written (CRuby's lazy allocation).
pub fn fiber_storage_hash(handle: &RFiber) -> RubyValue {
    copy_storage(&handle.storage.lock())
}

/// `Fiber#storage = { ... }`, already validated.
pub fn fiber_set_storage(handle: &RFiber, storage: &RubyValue) {
    *handle.storage.lock() = copy_storage(storage);
}

/// CRuby's `make_passing_arg`: 0 -> nil, 1 -> the value, N -> an Array.
fn pack_values(vals: &[RubyValue]) -> RubyValue {
    match vals {
        [] => RubyValue::Nil,
        [one] => one.clone(),
        _ => RubyValue::Array(crate::array_new(vals.to_vec())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(r: Result<RubyValue, Signal>) -> i64 {
        match r {
            Ok(RubyValue::Int(n)) => n,
            other => panic!("expected an Integer, got {other:?}"),
        }
    }

    #[test]
    fn resume_and_yield_pass_values_both_ways() {
        let h = fiber_for(|args| fiber_yield(&[args[0].clone()]));
        // First resume: args become block params; body yields them back.
        assert_eq!(int(fiber_resume(&h, &[RubyValue::Int(7)])), 7);
        assert!(fiber_alive(&h));
        // Second resume: its arg becomes the yield's return, then the body
        // returns it as its final value.
        assert_eq!(int(fiber_resume(&h, &[RubyValue::Int(42)])), 42);
        assert!(!fiber_alive(&h));
    }

    #[test]
    fn two_fibers_transfer_to_each_other() {
        let root = current_handle();
        let b = fiber_for({
            let root = root.clone();
            move |args| {
                let RubyValue::Fiber(a) = &args[0] else {
                    panic!("expected a Fiber")
                };
                let n = int(fiber_transfer(a, &[RubyValue::Int(1)]));
                fiber_transfer(&root, &[RubyValue::Int(n * 10)])
            }
        });
        let a = fiber_for({
            let b = b.clone();
            move |_| {
                let me = fiber_current();
                let n = int(fiber_transfer(&b, &[me]));
                fiber_transfer(&b, &[RubyValue::Int(n + 1)])
            }
        });
        assert_eq!(int(fiber_transfer(&a, &[])), 20);
        assert!(fiber_alive(&a) && fiber_alive(&b));
        terminate_thread_fibers();
    }

    #[test]
    fn a_dropped_fiber_gives_its_stack_back() {
        for _ in 0..100 {
            let h = fiber_for(|_| fiber_yield(&[]));
            let _ = fiber_resume(&h, &[]);
        }
        assert!(FIBERS.with(|f| f.borrow().slots.len()) <= 2);
        terminate_thread_fibers();
    }

    #[test]
    fn multiple_yield_args_pack_into_an_array() {
        let h = fiber_for(|_| fiber_yield(&[RubyValue::Int(1), RubyValue::Int(2)]));
        match fiber_resume(&h, &[]) {
            Ok(RubyValue::Array(a)) => assert_eq!(a.lock().len(), 2),
            _ => panic!("expected a packed Array"),
        }
        terminate_thread_fibers();
    }
}
