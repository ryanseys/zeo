//! `SystemStackError` -- CRuby's `ruby_stack_check` shape: compare the stack
//! pointer against a cached per-execution-context floor, no syscalls on the
//! call path. Infinite recursion in a compiled program is otherwise a
//! MACHINE stack overflow -- a hardware fault no `rescue` sees and no
//! `ensure` runs through -- because Ruby frames are native frames here.
//!
//! The floor lives in the thread's [`crate::frames::FrameHot`] header, which
//! emitted prologues already hold, so their check is one load and one compare
//! with no call. [`crate::ec::swap`] carries it per fiber (a fiber runs on its
//! own coroutine stack, with its own floor).

use crate::signal::Signal;
use crate::frames::STACK;

// `UNSET` = uninitialized: every SP is below it, so the first check on a
// thread takes the cold path, which derives the floor from the pthread bounds
// -- no per-thread init call sites to keep in sync, and no second compare on
// the fast path. `UNAVAILABLE` = bounds could not be read; fail open (no real
// SP is below 1). A FIBER never lazy-inits: its entry installs its own floor
// (`fiber_floor_here`, carried by `Ec::swap` across suspensions) before any
// check runs on the coroutine stack, where the thread's bounds would be
// wrong.
pub(crate) const UNSET: usize = usize::MAX;
const UNAVAILABLE: usize = 1;

/// Headroom kept under the check line: enough native stack for the raise
/// itself -- `Signal` construction, backtrace formatting over ~1e5 frames
/// (heap work, but with real native callees), and rescue dispatch.
const MARGIN: usize = 512 * 1024;

/// This thread's native stack: its lowest address and its size. `None` when
/// the platform will not say.
#[cfg(target_os = "macos")]
fn thread_stack() -> Option<(usize, usize)> {
    unsafe {
        let t = libc::pthread_self();
        // On macOS `stackaddr` is the HIGHEST address; the stack grows down.
        let top = libc::pthread_get_stackaddr_np(t) as usize;
        let size = libc::pthread_get_stacksize_np(t);
        (top != 0 && size != 0).then(|| (top.saturating_sub(size), size))
    }
}

#[cfg(target_os = "linux")]
fn thread_stack() -> Option<(usize, usize)> {
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 {
            return None;
        }
        let mut addr: *mut libc::c_void = std::ptr::null_mut();
        let mut size: libc::size_t = 0;
        let ok = libc::pthread_attr_getstack(&attr, &mut addr, &mut size) == 0;
        libc::pthread_attr_destroy(&mut attr);
        (ok && !addr.is_null() && size != 0).then_some((addr as usize, size))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn thread_stack() -> Option<(usize, usize)> {
    None
}

fn current_thread_floor() -> usize {
    thread_stack().map_or(UNAVAILABLE, |(low, _)| low.saturating_add(MARGIN))
}

/// How much native stack this thread has, or the most any thread is given
/// where the platform will not say. A fiber's stack is never larger.
pub(crate) fn thread_stack_size() -> usize {
    // An unlimited stack is no bound at all.
    const MOST: usize = 1 << 30;
    thread_stack().map_or(crate::MAIN_STACK_SIZE, |(_, size)| size.min(MOST))
}

/// Install a floor for a coroutine (fiber) stack whose bounds the entry code
/// derives itself, returning the previous floor. Paired with [`set_floor`]
/// on exit by the caller, or carried through `Ec::swap`.
pub fn set_floor(floor: usize) -> usize {
    STACK.with(|s| s.stack_floor.replace(floor))
}

/// A fiber's floor, derived at its entry: the entry stack pointer minus the
/// budget it may consume. Corosensei's default coroutine stack is small
/// (~1 MiB), so the budget stays conservatively under it.
pub fn fiber_floor_here() -> usize {
    let probe = 0u8;
    let sp = std::ptr::addr_of!(probe) as usize;
    const FIBER_BUDGET: usize = 512 * 1024;
    sp.saturating_sub(FIBER_BUDGET)
}

/// The per-call check: one TLS read, one compare, a never-taken branch.
/// Compiled method prologues emit the same compare inline and call
/// `zeo_rt_stack_check` only when it fails; `send_value`'s dynamic entry
/// takes this one.
#[inline(always)]
pub fn stack_check() -> Result<(), Signal> {
    let probe = 0u8;
    let sp = std::ptr::addr_of!(probe) as usize;
    if sp < STACK.with(|s| s.stack_floor.get()) {
        return below_floor(sp);
    }
    Ok(())
}

/// Below the floor, or on a thread that has none yet.
#[cold]
#[inline(never)]
fn below_floor(sp: usize) -> Result<(), Signal> {
    if STACK.with(|s| s.stack_floor.get()) == UNSET {
        let floor = current_thread_floor();
        set_floor(floor);
        if sp >= floor {
            return Ok(());
        }
    }
    Err(stack_overflow())
}

/// `SystemStackError` as an ORDINARY rescuable Signal: `rescue` catches it,
/// `ensure` runs during its unwind -- the whole point of checking above the
/// hardware fault line. `#[cold]` keeps the fast path's codegen tight.
#[cold]
#[inline(never)]
fn stack_overflow() -> Signal {
    crate::dispatch::raise_error("SystemStackError", "stack level too deep".to_string())
}
