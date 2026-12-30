//! Non-local control-flow propagation. Every generated method/closure body
//! returns `Result<RubyValue, Signal>` instead of a bare `RubyValue`, decided
//! once, up front, rather than retrofitted later: the moment any of
//! `break`/`next`/`redo`/`retry`/`raise`/an explicit `return` needs to unwind
//! across a function or closure boundary, a bare return value can't carry
//! "and also, unwind" information, and changing every already-generated
//! method/closure/trampoline signature after several phases assume a bare
//! `RubyValue` would be a much larger rewrite than fixing the ABI once, now.
//!
//! Most variants are dormant until later phases: loop-scoped `break`/`next`/
//! `redo` compile to native Rust `break`/`continue` on a labeled loop and
//! never touch `Signal` at all (see codegen's loop lowering); `Signal::Break`/
//! `Next`/`Redo` only become load-bearing once a block can be a real escaping
//! `Proc` invoked from a different Rust function than the loop that owns it,
//! and `Signal::Raise` isn't populated until `raise`/`rescue` exist. `Raise`'s
//! payload is a plain `RubyValue` for now (any raised exception is just a
//! value at this stage) rather than a dedicated exception type -- introducing
//! a `RubyException` type is deferred to the phase that actually needs
//! exception-class/backtrace machinery. `Raise` is also already the intended
//! vehicle for a *future* dynamic (runtime-string) `eval`'s parse/syntax
//! errors -- see `docs/explanation/eval.md` -- so no `Signal` change is anticipated
//! for that either, once it's built.

use crate::RubyValue;

#[derive(Clone, Debug)]
pub enum Signal {
    Break(RubyValue),
    Next(RubyValue),
    Redo,
    Retry,
    Return(RubyValue),
    Raise(RubyValue),
    /// `Kernel#throw(tag, value)` unwinding toward the matching
    /// `Kernel#catch`. A throw with no matching `catch` on the stack never
    /// becomes this: `throw` raises `UncaughtThrowError` at the throw site
    /// (see `catch.rs`).
    ///
    /// BOXED, and the only arm that is. Every other variant carries at most
    /// one `RubyValue` (24 bytes); this one carried two, and since an enum is
    /// as wide as its widest variant, that one outlier set the size of
    /// `Signal` -- and so of `Result<RubyValue, Signal>`, the return type of
    /// EVERY ruby method call in every generated program:
    ///
    /// ```text
    /// size_of::<Result<RubyValue, Signal>>()   48 -> 32
    /// ```
    ///
    /// The allocation lands on `throw`, which is rare control flow already
    /// unwinding through arbitrary frames, instead of on every return.
    ///
    /// This is NOT the experiment ROADMAP records measuring worse (4.479 ->
    /// 5.15 ns): that boxed `Signal` as a WHOLE, putting an allocation on
    /// `Break`/`Next`/`Return`, which are ordinary block control flow.
    Throw(Box<Thrown>),
    /// Fiber/enumerator TEARDOWN: a suspended coroutine being disposed of is
    /// resumed one last time with this in flight, so its live locals and
    /// temporaries release through ordinary `Result` propagation -- never
    /// native stack unwinding (which Cranelift-compiled frames cannot
    /// support on Mach-O). Rescue clauses never match it and `ensure`
    /// bodies are SKIPPED for it (the "no ensure on never-finished fibers"
    /// rule, CRuby's own); every landing propagates it until the coroutine
    /// entry finishes on `Err(Signal::Terminate)`.
    Terminate,
}

/// [`Signal::Throw`]'s payload. A named struct rather than a tuple because
/// the two halves are easy to swap at a use site and impossible to tell
/// apart by type.
#[derive(Clone, Debug)]
pub struct Thrown {
    pub tag: RubyValue,
    pub value: RubyValue,
}

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};

/// A place a jump out of a block lands: a method or lambda activation, which
/// a `return` ends, or a call that was given a block with a `break` in it,
/// which the `break` ends. Never reused, so a `Proc` that outlives its place
/// can still ask whether it is there.
pub type JumpHome = u64;

/// The home of a block written where no `return` can land (a class body): no
/// entry ever has it.
const NOWHERE: JumpHome = 1;
/// The mark of a jump that compiled code has just armed. The `Proc` it leaves
/// replaces it with the home it captured.
const ARMED: JumpHome = 1;
const FIRST_HOME: JumpHome = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// A method or lambda activation.
    Activation,
    /// A block running under the home its `Proc` captured, for the blocks
    /// written inside it to capture in turn. Nothing lands here.
    Inherited,
    /// A call whose literal block contains a `break`.
    Call,
}

// The per-coroutine stack of the places a jump can land, innermost on top.
// Coroutine-local (each `Thread`/`Fiber` is its own coroutine, so its frames
// never mingle with another's); the top-level program is itself a coroutine.
std::thread_local!(static HOME_STACK: RefCell<HomeStack> = const { RefCell::new(Vec::new()) });

/// One coroutine's [`HOME_STACK`], as the fiber switch moves it.
pub type HomeStack = Vec<(JumpHome, HomeKind)>;

/// The opaque second half of a [`HomeStack`] entry.
#[derive(Clone, Copy)]
pub struct HomeKind(Entry);

/// A fresh home. Threads take ids in blocks, so entering a method that needs
/// one touches no shared memory.
fn next_home() -> JumpHome {
    const BLOCK: u64 = 1 << 20;
    static NEXT_BLOCK: AtomicU64 = AtomicU64::new(1);
    std::thread_local!(static NEXT: Cell<u64> = const { Cell::new(0) });
    NEXT.with(|n| {
        let mut id = n.get();
        if id % BLOCK == 0 {
            id = NEXT_BLOCK.fetch_add(1, Ordering::Relaxed) * BLOCK + FIRST_HOME;
        }
        n.set(id + 1);
        id
    })
}

fn push(home: JumpHome, kind: Entry) {
    HOME_STACK.with(|s| s.borrow_mut().push((home, HomeKind(kind))));
}

/// Enter a method or lambda activation. Balanced by `home_pop`.
pub fn home_push() {
    push(next_home(), Entry::Activation);
}

/// Enter a call whose block has a `break`. Balanced by `home_pop`.
pub fn call_push() {
    push(next_home(), Entry::Call);
}

/// Enter a body under a home captured earlier, or under none. Balanced by
/// `home_pop`.
pub fn home_enter(home: Option<JumpHome>) {
    push(home.unwrap_or(NOWHERE), Entry::Inherited);
}

/// Leave whatever was entered last.
pub fn home_pop() {
    HOME_STACK.with(|s| s.borrow_mut().pop());
}

// Which place the `Signal::Return` or `Signal::Break` in flight is aimed at. A
// `Signal` is a value with nowhere to carry that, and only one is in flight per
// coroutine at a time, so one slot is the whole record; what parks a signal
// aside parks its target too ([`take_target`]). Zero is a signal the runtime
// raised itself: it belongs to the nearest catcher that asks for one.
std::thread_local!(static TARGET: Cell<JumpHome> = const { Cell::new(0) });

/// Record that the signal being armed is a jump compiled code wrote, or that
/// it is no jump at all.
pub(crate) fn arm(is_jump: bool) {
    TARGET.with(|t| t.set(if is_jump { ARMED } else { 0 }));
}

/// The in-flight target, leaving the slot empty.
pub(crate) fn take_target() -> JumpHome {
    TARGET.with(|t| t.replace(0))
}

pub(crate) fn set_target(home: JumpHome) {
    TARGET.with(|t| t.set(home));
}

/// Whether the jump in flight was armed by the body that just returned, rather
/// than relayed through it.
pub(crate) fn is_armed() -> bool {
    TARGET.with(|t| t.get() == ARMED)
}

/// Whether the in-flight `Signal::Return` belongs to the activation on top of
/// the home stack -- asked by its catch BEFORE its `home_pop`. One with no
/// target belongs to the nearest catcher.
pub fn return_targets_here() -> bool {
    lands_on_top(Entry::Activation)
}

/// Whether the in-flight `Signal::Break` belongs to the call on top of the
/// home stack, asked BEFORE its `home_pop`.
pub(crate) fn break_targets_here() -> bool {
    lands_on_top(Entry::Call)
}

fn lands_on_top(kind: Entry) -> bool {
    TARGET.with(|t| {
        let mine = match t.get() {
            0 | ARMED => kind == Entry::Activation,
            target => HOME_STACK.with(|s| {
                s.borrow()
                    .last()
                    .is_some_and(|&(h, k)| h == target && k.0 == kind)
            }),
        };
        if mine {
            t.set(0);
        }
        mine
    })
}

/// The home a `return` in a block built here unwinds to.
pub fn home_current() -> JumpHome {
    HOME_STACK.with(|s| {
        let s = s.borrow();
        let innermost = s.iter().rev().find(|(_, k)| k.0 != Entry::Call);
        innermost.map_or(NOWHERE, |&(h, _)| h)
    })
}

/// The call a `break` in the block being built ends.
pub(crate) fn call_current() -> JumpHome {
    HOME_STACK.with(|s| {
        let s = s.borrow();
        match s.last() {
            Some(&(h, k)) if k.0 == Entry::Call => h,
            _ => NOWHERE,
        }
    })
}

/// Whether a captured home is still on THIS coroutine's stack: a method that
/// has returned is gone, and one another thread or fiber runs is out of reach.
pub(crate) fn home_reachable(home: JumpHome) -> bool {
    HOME_STACK.with(|s| {
        s.borrow()
            .iter()
            .rev()
            .any(|&(h, k)| h == home && k.0 != Entry::Inherited)
    })
}

/// Install `new` as this context's home stack, returning the previous one
/// -- the fiber ec-swap's slice of this cell (see `crate::ec`).
pub fn swap_home_stack(other: &mut HomeStack) {
    HOME_STACK.with_borrow_mut(|s| std::mem::swap(s, other));
}

/// A `Signal::Break` that the runtime's own block raises to end the iteration
/// it drives. The nearest [`stopped`] takes it.
pub fn stop() -> Signal {
    stop_with(RubyValue::Nil)
}

/// [`stop`], with a value for the driver.
pub fn stop_with(value: RubyValue) -> Signal {
    TARGET.with(|t| t.set(0));
    Signal::Break(value)
}

/// Whether `sig` is a [`stop`] nobody has claimed for a particular driver.
pub fn stopped(sig: &Signal) -> bool {
    matches!(sig, Signal::Break(_)) && TARGET.with(|t| t.get() == 0)
}

/// One driver's own [`stop`]: what it raises, only it takes, so a driver that
/// runs inside its iteration does not end instead of it.
#[derive(Clone, Copy)]
pub struct Stop(JumpHome);

impl Stop {
    #[expect(clippy::new_without_default, reason = "each one is a new identity")]
    pub fn new() -> Stop {
        Stop(next_home())
    }

    /// Claim an unclaimed [`stop`] on its way out of this driver's block.
    pub fn claim(self, sig: Signal) -> Signal {
        if stopped(&sig) {
            set_target(self.0);
        }
        sig
    }

    /// `result`, with this driver's stop as the answer it carries.
    pub fn catch(self, result: Result<RubyValue, Signal>) -> Result<RubyValue, Signal> {
        match result {
            Err(sig) if self.took(&sig) => match sig {
                Signal::Break(v) => Ok(v),
                other => Err(other),
            },
            other => other,
        }
    }

    /// Whether `sig` is this driver's.
    pub fn took(self, sig: &Signal) -> bool {
        let mine = matches!(sig, Signal::Break(_)) && TARGET.with(|t| t.get() == self.0);
        if mine {
            set_target(0);
        }
        mine
    }
}

// The pending-signal slot of the C-ABI status protocol: a compiled function
// that returns `STATUS_SIGNAL` has parked its `Signal` here for the caller
// to read back (`zeo_rt_signal_take`/`_kind`, arriving with `capi/`). One
// slot per coroutine -- exactly one signal is in flight at a time, the same
// invariant `TARGET` rests on -- and fiber-swapped through `Ec` so a
// fiber switch never observes another fiber's signal.
std::thread_local!(static PENDING: RefCell<Option<Signal>> = const { RefCell::new(None) });

/// Park `sig` as the pending signal. Debug-asserts the slot is empty: a
/// second set before a take means a landing forgot to consume or forward.
pub fn set_pending(sig: Signal) {
    PENDING.with(|p| {
        let mut p = p.borrow_mut();
        debug_assert!(
            p.is_none(),
            "pending-signal slot set while already occupied"
        );
        *p = Some(sig);
    });
}

/// Take the pending signal, emptying the slot.
pub fn take_pending() -> Option<Signal> {
    PENDING.with(|p| p.borrow_mut().take())
}

/// Read the pending signal without consuming it -- `zeo_rt_signal_kind`'s
/// peek, and `zeo_rt_signal_take`'s payload/no-payload split.
pub(crate) fn with_pending<R>(f: impl FnOnce(&Option<Signal>) -> R) -> R {
    PENDING.with(|p| f(&p.borrow()))
}

/// Install `new` as this context's pending signal, returning the previous
/// one -- the fiber ec-swap's slice of this cell (see `crate::ec`).
pub fn swap_pending(other: &mut Option<Signal>) {
    PENDING.with_borrow_mut(|p| std::mem::swap(p, other));
}

/// Exchange this context's in-flight target with `other` -- the fiber
/// ec-swap's slice of this cell (see `crate::ec`): a `Fiber.yield` inside an
/// `ensure` running under a propagating jump must not let another fiber's jump
/// retarget this one.
pub fn swap_target(other: &mut JumpHome) {
    *other = TARGET.with(|t| t.replace(*other));
}
