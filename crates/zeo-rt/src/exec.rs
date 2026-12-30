//! Program entry: the generated program's top level runs with its
//! scheduling context installed and the process Gvl held for the duration
//! (see `gvl` -- the Gvl is DISABLED by default, so "held" is free and Ruby
//! `Thread`s run truly parallel; `ZEO_GVL=1` arms CRuby-fidelity serialized
//! scheduling). Every `Thread.new` is its own OS thread (`thread`);
//! `Fiber`'s corosensei coroutines nest inside whichever thread resumes
//! them.
//!
//! WHICH OS thread runs the top level is a platform decision -- see
//! `run_main`. On macOS it is the process main thread, the one CRuby uses
//! and the one Apple's frameworks insist on. Elsewhere it is a dedicated
//! 64 MiB thread, because that is the only way to size the stack.
//!
//! `Kernel#at_exit` handlers run in REVERSE registration order (CRuby's
//! rule) after the top-level body finishes -- including via `exit` (see
//! `kernel_exit`) and after an uncaught exception. A handler can OVERRIDE
//! the process exit status: `exit N` inside one sets it to N, an exception
//! raised inside one is reported immediately and sets it to 1, and either
//! way the remaining handlers still run -- the last override to happen
//! wins (all CRuby rules, oracle-verified). Minitest reports test failures
//! exactly this way (`exit code` inside its autorun handler).

use crate::{RubyValue, Signal};

static AT_EXIT: parking_lot::Mutex<Vec<RubyValue>> = parking_lot::Mutex::new(Vec::new());

/// The C `argv`, stashed by `zeo_rt_main` before registration runs. Under
/// an emitted C `main`, `std::env::args()` works on glibc and macOS but is
/// EMPTY on musl -- so `ARGV`/`$0` seeding reads this first and falls back
/// to `std::env::args()` when nothing stashed (a test harness, a host
/// without an emitted `main`).
static CLI_ARGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

pub(crate) fn stash_cli_args(args: Vec<String>) {
    let _ = CLI_ARGS.set(args);
}

/// The program's arguments, binary name first.
pub(crate) fn program_args() -> Vec<String> {
    match CLI_ARGS.get() {
        Some(args) => args.clone(),
        None => std::env::args().collect(),
    }
}

/// Flush the standard streams on the way out of the process.
///
/// Rust flushes its own `stdout` from `lang_start`, which an emitted C
/// `main` never enters -- so an AOT program that RETURNS its status (the
/// ordinary end, and the `SystemExit` end) left the buffer unwritten.
/// Output ending in a newline survived regardless, because stdout is
/// line-buffered; only a program printing raw bytes lost its tail, which
/// is why every newline-terminated golden passed over it.
pub fn flush_stdio() {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
}

pub fn at_exit_register(handler: RubyValue) {
    AT_EXIT.lock().push(handler);
}

/// Drain the handlers (`rb_ec_exec_end_proc`), answering the exception the
/// program ends with once they have run.
///
/// Each handler finds that exception in `$!` -- minitest and test-unit read it
/// there to decide whether to run. It is `ending` until a handler raises, and
/// then what the handler raised.
pub fn run_at_exit(mut ending: Option<RubyValue>) -> Option<RubyValue> {
    let mut shown = crate::builtins::exception::ShownCauses::default();
    loop {
        let Some(h) = AT_EXIT.lock().pop() else { break };
        let RubyValue::Proc(p) = h else { continue };
        let pushed = ending.is_some();
        if let Some(exc) = &ending {
            crate::handling::push_handling(exc.clone());
        }
        let outcome = p.call(&[]);
        if pushed {
            crate::handling::pop_handling();
        }
        if let Err(Signal::Raise(exc)) = outcome {
            if let Some(earlier) = &ending {
                shown.add(earlier);
            }
            if crate::builtins::exception::ending(&exc).reported {
                crate::builtins::exception::report_among(&exc, &mut shown);
            }
            ending = Some(exc);
        }
    }
    ending
}

/// How a program's end went, between [`end_program`] and [`ProgramEnd::exit_status`].
pub(crate) struct ProgramEnd {
    result: Result<RubyValue, Signal>,
    /// What the `EXIT` trap or an `at_exit` handler raised, if any did.
    replaced: Option<RubyValue>,
}

/// The first half of a program's end, for the toplevel and for a forked
/// child alike (`rb_ec_teardown`): the `EXIT` trap, then the `at_exit`
/// handlers, then every other thread. What the trap raises is not the
/// handlers' to see.
pub(crate) fn end_program(result: Result<RubyValue, Signal>) -> ProgramEnd {
    let body = match &result {
        Err(Signal::Raise(exc)) => Some(exc.clone()),
        _ => None,
    };
    let trap = {
        // `$!` is the body's exception there, and so the cause of a new one.
        let _bang = crate::handling::PropagatingGuard::enter(&result);
        crate::builtins::signal::run_exit_trap()
    };
    let replaced = match trap {
        Err(Signal::Raise(exc)) => {
            run_at_exit(None);
            if crate::builtins::exception::ending(&exc).reported {
                crate::report_uncaught(&exc);
            }
            Some(exc)
        }
        _ => {
            let last = run_at_exit(body.clone());
            let same = match (&last, &body) {
                (Some(RubyValue::Object(a)), Some(RubyValue::Object(b))) => {
                    std::sync::Arc::ptr_eq(a, b)
                }
                _ => false,
            };
            if same { None } else { last }
        }
    };
    crate::thread::terminate_other_threads();
    ProgramEnd { result, replaced }
}

impl ProgramEnd {
    /// The second half (`rb_ec_cleanup`): report what nothing rescued and
    /// answer the exit status. A status from the end handlers outranks the
    /// body's; a signal outranks both, and does not return.
    pub(crate) fn exit_status(self) -> i32 {
        use crate::builtins::exception::ending;
        let end = self.replaced.as_ref().map(ending);
        let mut status = end.and_then(|e| e.status);
        let mut signal = end.and_then(|e| e.signal);
        match self.result {
            // A top-level `return` ends the program silently, successfully.
            Ok(_) | Err(Signal::Return(_)) => {}
            Err(Signal::Raise(exc)) => {
                let body = ending(&exc);
                status = status.or(body.status);
                signal = body.signal.or(signal);
                if body.reported {
                    crate::report_uncaught(&exc);
                }
            }
            Err(
                escaped @ (Signal::Break(_)
                | Signal::Next(_)
                | Signal::Redo
                | Signal::Retry
                | Signal::Throw(_)
                | Signal::Terminate),
            ) => {
                eprintln!("uncaught signal escaped the top level: {escaped:?}");
                return 1;
            }
        }
        if let Some(signo) = signal {
            flush_stdio();
            crate::builtins::signal::terminate_by(signo);
        }
        status.unwrap_or(0)
    }
}

/// The native stack the top level runs on. The main thread's default is a
/// ulimit the program does not control (8 MiB typically), and unoptimized
/// native frames blow through it at recursion depths CRuby handles
/// routinely; 64 MiB keeps the depth platform-independent. Every platform
/// delivers it differently: the darwin link line stamps it into the
/// executable (`-stack_size`, see `link_binary`), and the spawn below sizes
/// its own thread with it.
pub const MAIN_STACK_SIZE: usize = 64 * 1024 * 1024;

pub fn run_main<F>(body: F) -> Result<RubyValue, Signal>
where
    F: FnOnce() -> Result<RubyValue, Signal> + Send + 'static,
{
    // Arm the `ZEO_ARITY_DEBUG` breadcrumb before any Ruby code dispatches --
    // the bit rides in the dispatch gate byte (see `runtime_meta`).
    if std::env::var_os("ZEO_ARITY_DEBUG").is_some() {
        crate::runtime_meta::arm_arity_debug();
    }
    crate::log::init();
    // `Thread.current` answers the main-thread object on whichever OS thread
    // this runs (`thread::CURRENT` is only set by `Thread.new` bodies), and
    // the sole-thread ivar path is valid because exactly one Ruby thread
    // exists here and it is this one.
    let program = move || {
        crate::gvl::mark_sole_thread();
        crate::thread::claim_main_os_thread();
        crate::builtins::signal::install();
        let _held = crate::gvl::process_gvl().hold();
        let result = body();
        // The fibers a scheduler still has run to their end before anything
        // else the program's end does. An error of its is reported and goes
        // no further, whatever `body` ended with.
        if let Err(Signal::Raise(exc)) =
            crate::concurrency::scheduler::set_scheduler(RubyValue::Nil)
        {
            crate::builtins::exception::report_exception(&exc, None);
        }
        // Tear down this thread's suspended fibers HERE, while every
        // thread-local is alive -- the Terminate protocol, not a stack
        // unwind (see `fiber::terminate_thread_fibers`). `at_exit` runs
        // later, and on Linux on a DIFFERENT thread, where a cross-thread
        // resume of these fibers was already a FiberError.
        crate::fiber::terminate_thread_fibers();
        result
    };
    run_program(program)
}

/// The caller's thread is the process main thread (the emitted C `main`
/// calls straight in, and the JIT driver enters from its own `main`), and
/// the top level runs ON it. Apple's frameworks require exactly that
/// thread: AppKit refuses to instantiate an `NSWindow` anywhere else
/// (`pthread_main_np`, which no dispatch trick satisfies), and WebKit,
/// Metal and the Cocoa run loop share the rule -- so a spawned thread, big
/// stack or not, could never host a native macOS app. The stack depth
/// guarantee is the link line's job here (see [`MAIN_STACK_SIZE`]).
#[cfg(target_os = "macos")]
fn run_program<F>(program: F) -> Result<RubyValue, Signal>
where
    F: FnOnce() -> Result<RubyValue, Signal> + Send + 'static,
{
    program()
}

/// A dedicated thread rather than the OS main: an ELF cannot size the main
/// thread's stack at link time (it is `RLIMIT_STACK`, read at exec), and
/// musl reports only the TOUCHED extent of the main stack from
/// `pthread_getattr_np`, which would put the `SystemStackError` floor
/// (`stack_guard`) above the live stack pointer. No Linux framework demands
/// the main thread, so the spawn stays and the stack guarantee rides on it.
/// The real main only blocks in `join` and touches no Ruby object (so no
/// `note_thread_spawn`, deliberately).
#[cfg(not(target_os = "macos"))]
fn run_program<F>(program: F) -> Result<RubyValue, Signal>
where
    F: FnOnce() -> Result<RubyValue, Signal> + Send + 'static,
{
    let main = std::thread::Builder::new()
        .name("ruby-main".into())
        .stack_size(MAIN_STACK_SIZE)
        .spawn(move || {
            struct Ends;
            impl Drop for Ends {
                fn drop(&mut self) {
                    crate::builtins::signal::main_ends_here();
                }
            }
            let _ends = Ends;
            let parent = std::process::id();
            let result = program();
            // A `fork` without a block comes back HERE in the child, which
            // has only this thread: nobody is left in the join below to end
            // the program, so it ends where it is.
            if std::process::id() != parent {
                let end = end_program(result);
                crate::run_finalizers();
                crate::capi_hooks::run_vm_at_exit();
                let status = end.exit_status();
                flush_stdio();
                std::process::exit(status);
            }
            result
        })
        .expect("spawn the ruby main thread");
    let joined = main.join();
    // From here the REAL main runs `at_exit`/finalizers over objects the
    // ruby-main thread stamped -- give up this thread's sole-thread claim so
    // those accesses take the locks (see `gvl::clear_sole_thread`).
    crate::gvl::clear_sole_thread();
    // It is the same Ruby thread from here on, `Thread.current` and the
    // mutexes it holds included, and the one `at_exit` handlers take signals
    // on.
    crate::thread::claim_main_os_thread();
    crate::builtins::signal::main_moved_here();
    match joined {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
