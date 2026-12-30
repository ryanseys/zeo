//! `Signal` (CRuby signal.c) -- the name/number table, `Signal.trap`, and the
//! delivery of real OS signals.
//!
//! An OS signal can land on any thread, in the middle of anything, so the
//! handler does the one thing that is safe there: it counts the signal and
//! raises the process-wide pending word every checkpoint reads (`check_ints`).
//! The MAIN Ruby thread then runs the action at its next checkpoint, which is
//! where CRuby runs it too -- a trap block, an `Interrupt`, a
//! `SignalException`, or nothing.
//!
//! That reaches a thread that is running. One that is asleep -- in `sleep`, a
//! `Queue#pop`, a `read(2)` on a quiet pipe -- needs waking, and a handler may
//! not take the locks that does. So a small WAKER thread does it: the handler
//! pokes it with `SIGVTALRM` (the signal CRuby reserves for the same job), and
//! it wakes the main thread's sleep and interrupts its system call until the
//! signal has been taken. It starts the first time the main thread is about to
//! block, so a program that never blocks never pays for it.
//!
//! The name<->number table and its resolution helpers are shared with
//! `SignalException`'s `initialize` (see `builtins::exception`).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use crate::builtins::{arg_error, class_name_of};
use crate::dispatch::raise_error;
use crate::{RubyValue, Signal, string_new};
use zeo_macros::ruby_module;

/// Every signal this platform names, in the order `siglist` (signal.c) gives
/// them -- which is the order `Signal.list` answers. `EXIT` is the pseudo
/// signal 0. A number with two names answers the FIRST, so `IOT`, `CLD` and
/// `POLL` are spellings `trap` takes and `Signal.signame` never says.
pub(crate) const SIGNAL_TABLE: &[(&str, i32)] = &[
    ("EXIT", 0),
    ("HUP", libc::SIGHUP),
    ("INT", libc::SIGINT),
    ("QUIT", libc::SIGQUIT),
    ("ILL", libc::SIGILL),
    ("TRAP", libc::SIGTRAP),
    ("ABRT", libc::SIGABRT),
    ("IOT", libc::SIGABRT),
    #[cfg(target_vendor = "apple")]
    ("EMT", libc::SIGEMT),
    ("FPE", libc::SIGFPE),
    ("KILL", libc::SIGKILL),
    ("BUS", libc::SIGBUS),
    ("SEGV", libc::SIGSEGV),
    ("SYS", libc::SIGSYS),
    ("PIPE", libc::SIGPIPE),
    ("ALRM", libc::SIGALRM),
    ("TERM", libc::SIGTERM),
    ("URG", libc::SIGURG),
    ("STOP", libc::SIGSTOP),
    ("TSTP", libc::SIGTSTP),
    ("CONT", libc::SIGCONT),
    ("CHLD", libc::SIGCHLD),
    ("CLD", libc::SIGCHLD),
    ("TTIN", libc::SIGTTIN),
    ("TTOU", libc::SIGTTOU),
    ("IO", libc::SIGIO),
    ("XCPU", libc::SIGXCPU),
    ("XFSZ", libc::SIGXFSZ),
    ("VTALRM", libc::SIGVTALRM),
    ("PROF", libc::SIGPROF),
    ("WINCH", libc::SIGWINCH),
    ("USR1", libc::SIGUSR1),
    ("USR2", libc::SIGUSR2),
    #[cfg(target_os = "linux")]
    ("PWR", libc::SIGPWR),
    #[cfg(target_os = "linux")]
    ("POLL", libc::SIGPOLL),
    #[cfg(target_vendor = "apple")]
    ("INFO", libc::SIGINFO),
];

/// `NSIG`: one past the largest signal number. glibc and musl both say 65 with
/// the realtime signals included; Darwin has 32.
pub(crate) const NSIG: usize = if cfg!(target_os = "linux") { 65 } else { 32 };

/// Signals a program may not trap at all, because they answer a fault in the
/// thread that raised them -- plus `SIGVTALRM`, which wakes the main thread.
const RESERVED: &[i32] = &[
    libc::SIGSEGV,
    libc::SIGBUS,
    libc::SIGILL,
    libc::SIGFPE,
    libc::SIGVTALRM,
];

/// The signals whose default action ruby replaces with an exception on the
/// main thread: `Interrupt` for `INT`, `SignalException` for the rest.
const RAISING: &[i32] = &[
    libc::SIGINT,
    libc::SIGHUP,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGALRM,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// Resolve a signal name (with or without a leading `SIG`) to its number.
/// Case-sensitive, matching CRuby (`"INT"`/`"SIGINT"` resolve, `"int"` does not).
pub(crate) fn signo_from_name(name: &str) -> Option<i32> {
    let bare = name.strip_prefix("SIG").unwrap_or(name);
    SIGNAL_TABLE
        .iter()
        .find(|(s, _)| *s == bare)
        .map(|(_, n)| *n)
}

/// The canonical name (no `SIG` prefix) for a signal number, `None` if unknown.
pub(crate) fn name_from_signo(no: i32) -> Option<&'static str> {
    SIGNAL_TABLE.iter().find(|(_, n)| *n == no).map(|(s, _)| *s)
}

/// `signm2signo`: a signal's NAME -- a String, a Symbol, or anything with
/// `to_str` -- as its number. `negative` admits the `-TERM` spelling
/// `Process.kill` reads as "the process group", and `exit` admits `EXIT`.
pub(crate) fn signo_from_value(v: &RubyValue, negative: bool, exit: bool) -> Result<i32, Signal> {
    let name = match v {
        RubyValue::Symbol(s) => s.name(),
        other => match crate::builtins::convert::check_to_str(other)? {
            Some(RubyValue::Str(s)) => s.lock().to_utf8_lossy().into_owned(),
            _ => return Err(arg_error!("bad signal type {}", class_name_of(other))),
        },
    };
    if name.contains('\0') {
        return Err(arg_error!("signal name with null byte"));
    }
    let (minus, bare) = match name.strip_prefix('-') {
        Some(_) if !negative => return Err(arg_error!("negative signal name: {name}")),
        Some(rest) => (true, rest),
        None => (false, name.as_str()),
    };
    match signo_from_name(bare) {
        Some(no) if no != 0 || exit => Ok(if minus { -no } else { no }),
        _ => {
            let bare = bare.strip_prefix("SIG").unwrap_or(bare);
            Err(arg_error!("unsupported signal 'SIG{bare}'"))
        }
    }
}

// ---------------------------------------------------------------------------
// Delivery
// ---------------------------------------------------------------------------

/// How many of each signal have arrived and not been acted on.
static COUNTS: [AtomicU32; NSIG] = [const { AtomicU32::new(0) }; NSIG];

/// Whether [`COUNTS`] holds anything. It contributes exactly one to the
/// process-wide pending word while set, however many signals are behind it.
static QUEUED: AtomicBool = AtomicBool::new(false);

/// The waker's `pthread_t` (0 = not started), and the main Ruby thread's
/// (0 = between its end and [`main_moved_here`]).
static WAKER: AtomicUsize = AtomicUsize::new(0);
static MAIN: AtomicUsize = AtomicUsize::new(0);
/// The waker is about to read `MAIN` and signal what it finds.
static POKING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Set while a trap block runs, which no second signal interrupts --
    /// CRuby's `TRAP_INTERRUPT_MASK`.
    static IN_TRAP: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread is running a trap block.
pub(crate) fn in_trap() -> bool {
    IN_TRAP.get()
}

/// Whether a signal is waiting that the calling thread could act on now.
pub(crate) fn queued() -> bool {
    QUEUED.load(Ordering::Acquire) && !in_trap()
}

/// Queue one `sig` for the main thread. Async-signal-safe: atomics and
/// `pthread_kill`, nothing else.
fn enqueue(sig: i32) {
    COUNTS[sig as usize].fetch_add(1, Ordering::Release);
    mark_queued();
}

fn mark_queued() {
    if !QUEUED.swap(true, Ordering::AcqRel) {
        crate::gvl::note_posted();
    }
    let waker = WAKER.load(Ordering::Acquire);
    if waker != 0 {
        // SAFETY: the waker never exits, so its id stays valid.
        unsafe { libc::pthread_kill(waker as libc::pthread_t, libc::SIGVTALRM) };
    }
}

extern "C" fn on_signal(sig: libc::c_int) {
    let saved = std::io::Error::last_os_error().raw_os_error();
    enqueue(sig);
    if let Some(e) = saved {
        set_errno(e);
    }
}

/// A handler that does nothing but exist: what turns a write to a closed pipe
/// into `Errno::EPIPE`, and what makes `SIGVTALRM` interrupt a system call.
extern "C" fn on_nothing(_: libc::c_int) {}

fn set_errno(e: i32) {
    // SAFETY: both answer this thread's own errno cell.
    unsafe {
        #[cfg(target_vendor = "apple")]
        {
            *libc::__error() = e;
        }
        #[cfg(not(target_vendor = "apple"))]
        {
            *libc::__errno_location() = e;
        }
    }
}

/// What the OS is told to do with a signal.
#[derive(Clone, Copy, PartialEq)]
enum Disposition {
    /// `SIG_DFL`.
    System,
    /// `SIG_IGN`.
    Ignore,
    /// Queue it for the main thread.
    Queue,
    /// Catch it and do nothing.
    Nothing,
}

/// What the program asked for, which decides what the queue does with it.
#[derive(Clone)]
enum Action {
    /// Nobody has said, or `"DEFAULT"`/`"SYSTEM_DEFAULT"`/`"IGNORE"`: the
    /// disposition alone tells those apart.
    Unset,
    /// `"EXIT"`.
    Exit,
    /// A block, a callable, a command String -- or the nil `trap` was given.
    Command(RubyValue),
}

struct Trap {
    action: Action,
    os: Disposition,
}

/// The disposition ruby starts each signal with, and `"DEFAULT"` restores.
/// `CHLD` is ruby's to report ("DEFAULT") but needs no handler until a program
/// traps it, so the OS keeps it: a handler would interrupt a system call in
/// every program that starts a child.
fn default_disposition(sig: i32) -> Disposition {
    match sig {
        libc::SIGPIPE | libc::SIGSYS => Disposition::Nothing,
        s if RAISING.contains(&s) => Disposition::Queue,
        _ => Disposition::System,
    }
}

static TRAPS: parking_lot::Mutex<[Trap; NSIG]> = parking_lot::Mutex::new(
    [const {
        Trap {
            action: Action::Unset,
            os: Disposition::System,
        }
    }; NSIG],
);

fn sigaction(sig: i32, d: Disposition) -> std::io::Result<()> {
    // SAFETY: a zeroed `sigaction` is an empty mask with no flags; the handler
    // is one of the two `extern "C"` functions above or a constant.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = match d {
            Disposition::System => libc::SIG_DFL,
            Disposition::Ignore => libc::SIG_IGN,
            Disposition::Queue => on_signal as *const () as libc::sighandler_t,
            Disposition::Nothing => on_nothing as *const () as libc::sighandler_t,
        };
        // No SA_RESTART, as in CRuby: a system call the signal lands in has
        // to come back so the main thread can act on it.
        sa.sa_flags = libc::SA_ONSTACK;
        match libc::sigaction(sig, &sa, std::ptr::null_mut()) {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        }
    }
}

/// `Init_signal`: called once, on the main Ruby thread, before the program.
/// A signal the parent process had already set to ignore stays ignored
/// (`nohup`), which is CRuby's rule for every one but `SIGPIPE`.
pub(crate) fn install() {
    // SAFETY: plain queries about the calling thread and the process.
    unsafe {
        MAIN.store(libc::pthread_self() as usize, Ordering::Release);
        let mut traps = TRAPS.lock();
        for &sig in RAISING {
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(sig, std::ptr::null(), &mut old);
            if old.sa_sigaction != libc::SIG_DFL {
                traps[sig as usize].os = Disposition::Ignore;
            } else if sigaction(sig, Disposition::Queue).is_ok() {
                traps[sig as usize].os = Disposition::Queue;
            }
        }
        for sig in [libc::SIGPIPE, libc::SIGSYS] {
            if sigaction(sig, Disposition::Nothing).is_ok() {
                traps[sig as usize].os = Disposition::Nothing;
            }
        }
    }
}

/// The main Ruby thread's work moved to the calling OS thread, as it does for
/// `at_exit` where the toplevel ran on a thread of its own.
#[cfg(not(target_os = "macos"))]
pub(crate) fn main_moved_here() {
    // SAFETY: a plain query about the calling thread.
    MAIN.store(unsafe { libc::pthread_self() } as usize, Ordering::Release);
}

/// The main Ruby thread is about to end. The waker must not poke it after
/// that: `pthread_kill` reads the thread's own memory, which goes with it.
/// `MAIN` stays 0 until [`main_moved_here`].
#[cfg(not(target_os = "macos"))]
pub(crate) fn main_ends_here() {
    MAIN.store(0, Ordering::SeqCst);
    // A poke is two system calls at most, and it either saw the 0 or is under
    // way now.
    while POKING.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }
}

/// Start the waker, if the calling thread is the main one and is about to
/// block. One relaxed load once it is running.
#[inline]
pub(crate) fn before_blocking() {
    if WAKER.load(Ordering::Relaxed) == 0 {
        start_waker();
    }
}

#[cold]
fn start_waker() {
    let main = MAIN.load(Ordering::Acquire);
    // SAFETY: a plain query.
    if main == 0 || main != unsafe { libc::pthread_self() } as usize {
        return;
    }
    let _ = sigaction(libc::SIGVTALRM, Disposition::Nothing);
    let _ = std::thread::Builder::new()
        .name("ruby-signals".into())
        .stack_size(64 * 1024)
        .spawn(waker);
}

fn waker() {
    // SAFETY: the sets are initialized by the calls that name them, and every
    // call acts on this thread alone.
    unsafe {
        let mut only: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut only);
        libc::sigaddset(&mut only, libc::SIGVTALRM);
        let mut open: libc::sigset_t = std::mem::zeroed();
        // Blocked except inside `sigsuspend`, so a poke that lands between
        // the check and the wait is held rather than lost.
        libc::pthread_sigmask(libc::SIG_BLOCK, &only, &mut open);
        WAKER.store(libc::pthread_self() as usize, Ordering::Release);
        loop {
            let mut pause = std::time::Duration::from_micros(200);
            while QUEUED.load(Ordering::Acquire) {
                // Repeated because the first poke can land just before the
                // main thread enters its system call, where it does nothing.
                if crate::thread::wake_main_if_blocked() {
                    POKING.store(true, Ordering::SeqCst);
                    let main = MAIN.load(Ordering::SeqCst);
                    if main != 0 {
                        libc::pthread_kill(main as libc::pthread_t, libc::SIGVTALRM);
                    }
                    POKING.store(false, Ordering::SeqCst);
                }
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(10));
            }
            libc::sigsuspend(&open);
        }
    }
}

/// A forked child has the one thread that called `fork`: it is the main thread
/// now, there is no waker, and nothing the parent had queued is its business.
pub(crate) fn after_fork_in_child() {
    // SAFETY: a plain query.
    MAIN.store(unsafe { libc::pthread_self() } as usize, Ordering::Release);
    WAKER.store(0, Ordering::Release);
    POKING.store(false, Ordering::SeqCst);
    for c in &COUNTS {
        c.store(0, Ordering::Relaxed);
    }
    if QUEUED.swap(false, Ordering::AcqRel) {
        crate::gvl::note_consumed();
    }
}

/// Act on every queued signal. Only the main thread calls this, from the slow
/// path of a checkpoint. An action that raises leaves the rest queued.
pub(crate) fn deliver() -> Result<(), Signal> {
    if in_trap() {
        return Ok(());
    }
    if QUEUED.swap(false, Ordering::AcqRel) {
        crate::gvl::note_consumed();
    }
    for (sig, count) in COUNTS.iter().enumerate() {
        while count.load(Ordering::Acquire) > 0 {
            count.fetch_sub(1, Ordering::AcqRel);
            if let Err(e) = act_on(sig as i32) {
                if COUNTS.iter().any(|c| c.load(Ordering::Acquire) > 0) {
                    mark_queued();
                }
                return Err(e);
            }
        }
    }
    Ok(())
}

/// `rb_signal_exec`.
fn act_on(sig: i32) -> Result<(), Signal> {
    let (action, os) = {
        let t = &TRAPS.lock()[sig as usize];
        (t.action.clone(), t.os)
    };
    match action {
        Action::Unset if os != Disposition::Queue => Ok(()),
        Action::Unset if sig == libc::SIGINT => Err(raise_error("Interrupt", String::new())),
        Action::Unset if RAISING.contains(&sig) => Err(signal_exception(sig)),
        Action::Unset => Ok(()),
        Action::Exit => Err(raise_error("SystemExit", "exit".to_string())),
        Action::Command(cmd) => run_command(&cmd, sig),
    }
}

/// `SignalException.new(sig)`, raised here.
fn signal_exception(sig: i32) -> Signal {
    let class = crate::constants::const_get(0, "SignalException").unwrap_or(RubyValue::Nil);
    let new = crate::Symbol::intern("new");
    match crate::dispatch::send_value(&class, new, &[RubyValue::Int(sig.into())], None) {
        Ok(exc) => {
            crate::builtins::exception::attach_backtrace(&exc);
            Signal::Raise(exc)
        }
        Err(e) => e,
    }
}

/// `signal_exec`: call the block with the signal number, or evaluate the
/// command String at the top level, with further signals held off.
fn run_command(cmd: &RubyValue, sig: i32) -> Result<(), Signal> {
    struct Masked(bool);
    impl Drop for Masked {
        fn drop(&mut self) {
            IN_TRAP.set(self.0);
        }
    }
    let _masked = Masked(IN_TRAP.replace(true));
    match cmd {
        RubyValue::Nil => Ok(()),
        RubyValue::Str(s) => {
            let src = s.lock().to_utf8_lossy().into_owned();
            crate::eval::eval_string_mode(
                &src,
                crate::dispatch::main_object(),
                0,
                crate::eval::EvalMode::Caller,
            )
            .map(drop)
        }
        RubyValue::Proc(p) => p.call(&[RubyValue::Int(sig.into())]).map(drop),
        other => crate::dispatch::send_value(
            other,
            crate::symbol::wk::call(),
            &[RubyValue::Int(sig.into())],
            None,
        )
        .map(drop),
    }
}

/// `rb_vm_trap_exit`: the `EXIT` trap, run once as the program ends and before
/// any `at_exit` handler.
pub(crate) fn run_exit_trap() -> Result<(), Signal> {
    let action = std::mem::replace(&mut TRAPS.lock()[0].action, Action::Unset);
    match action {
        Action::Command(cmd) => run_command(&cmd, 0),
        _ => Ok(()),
    }
}

/// End the process BY `sig`, so whoever waits for it sees a signal and not a
/// status -- how ruby exits on an uncaught `SignalException`.
pub(crate) fn terminate_by(sig: i32) -> ! {
    // SAFETY: resetting this process's own disposition and mask, then raising.
    unsafe {
        let _ = sigaction(sig, Disposition::System);
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, sig);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        libc::kill(libc::getpid(), sig);
        // A signal whose default is to do nothing leaves the process running.
        libc::_exit(0)
    }
}

/// One pid of `Process.kill`, for a signal the process sends ITSELF from its
/// main thread. The caller expects it to have happened by the time `kill`
/// answers, so it is queued directly rather than sent round through the OS.
/// Answers false when the OS has to deliver it after all.
pub(crate) fn kill_self(sig: i32) -> bool {
    let synchronous = [
        libc::SIGSEGV,
        libc::SIGBUS,
        libc::SIGKILL,
        libc::SIGILL,
        libc::SIGFPE,
        libc::SIGSTOP,
    ];
    if synchronous.contains(&sig) || !(1..NSIG as i32).contains(&sig) {
        return false;
    }
    let os = TRAPS.lock()[sig as usize].os;
    match os {
        Disposition::Queue => enqueue(sig),
        Disposition::Ignore | Disposition::Nothing => {}
        Disposition::System => return false,
    }
    true
}

ruby_module! {
    Signal = zeo_abi::SIGNAL_MODULE;

    // `Signal.list` -> {name => number}, the platform's table as a fresh Hash.
    module_function def "list"(_recv) {
        let pairs = SIGNAL_TABLE
            .iter()
            .map(|(name, no)| {
                (RubyValue::Str(string_new(name.to_string())), RubyValue::Int(*no as i64))
            })
            .collect();
        Ok(RubyValue::Hash(crate::hash_new(pairs)))
    }
    // `Signal.signame(n)` -> the canonical name (no `SIG` prefix) or nil. A Float
    // truncates toward zero; a non-numeric argument is a TypeError.
    module_function def "signame"(_recv, arg) {
        let no = crate::builtins::convert::to_index(arg)? as i32;
        match name_from_signo(no) {
            Some(name) => Ok(RubyValue::Str(string_new(name.to_string()))),
            None => Ok(RubyValue::Nil),
        }
    }
    // `Signal.trap(sig, action = nil) { block }` -> the PREVIOUS action for
    // `sig`. See `trap_impl`.
    module_function def "trap" cfunc (_recv, sig, command?, &block) {
        trap_impl(sig, command, block)
    }
}

/// `trap_handler`: what a command asks of the OS, and what of the queue.
fn read_command(cmd: &RubyValue, sig: i32) -> Result<(Action, Disposition), Signal> {
    if cmd.is_nil() {
        return Ok((Action::Command(RubyValue::Nil), Disposition::Ignore));
    }
    let text = match cmd {
        RubyValue::Symbol(s) => Some(s.name()),
        other => match crate::builtins::convert::check_to_str(other)? {
            Some(RubyValue::Str(s)) => Some(s.lock().to_utf8_lossy().into_owned()),
            _ => None,
        },
    };
    Ok(match text.as_deref() {
        None => (Action::Command(cmd.clone()), Disposition::Queue),
        Some("" | "IGNORE" | "SIG_IGN") => (Action::Unset, Disposition::Ignore),
        Some("DEFAULT" | "SIG_DFL") => (Action::Unset, default_disposition(sig)),
        Some("SYSTEM_DEFAULT") => (Action::Unset, Disposition::System),
        Some("EXIT") => (Action::Exit, Disposition::Queue),
        Some(src) => (
            Action::Command(RubyValue::Str(string_new(src.to_string()))),
            Disposition::Queue,
        ),
    })
}

/// The shared body of `Signal.trap` and the private `Kernel#trap`: install the
/// new action and answer the one it replaces.
pub(crate) fn trap_impl(
    sig: &RubyValue,
    command: Option<&RubyValue>,
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let no = match sig {
        RubyValue::Int(i) if (0..NSIG as i64).contains(i) => *i as i32,
        RubyValue::Int(i) => return Err(arg_error!("invalid signal number ({i})")),
        name => signo_from_value(name, false, true)?,
    };
    if RESERVED.contains(&no) {
        return Err(match name_from_signo(no) {
            Some(name) => arg_error!("can't trap reserved signal: SIG{name}"),
            None => arg_error!("can't trap reserved signal: {no}"),
        });
    }
    let (action, os) = match (command, block) {
        (Some(cmd), _) => read_command(cmd, no)?,
        (None, Some(b)) => (Action::Command(b), Disposition::Queue),
        (None, None) => return Err(arg_error!("tried to create Proc object without a block")),
    };
    let mut traps = TRAPS.lock();
    let slot = &mut traps[no as usize];
    if no != 0 {
        sigaction(no, os).map_err(|e| {
            let name = name_from_signo(no).unwrap_or_default();
            crate::builtins::file::raise_bare_errno_named(&e, &format!("SIG{name}"))
        })?;
    }
    let old = std::mem::replace(slot, Trap { action, os });
    drop(traps);
    let text = |s: &str| RubyValue::Str(string_new(s.to_string()));
    Ok(match old.action {
        Action::Command(cmd) => cmd,
        Action::Exit => text("EXIT"),
        // `EXIT` is no OS signal, so nothing was installed for it before.
        Action::Unset if no == 0 => RubyValue::Nil,
        Action::Unset => match old.os {
            Disposition::Ignore => text("IGNORE"),
            Disposition::Queue => text("DEFAULT"),
            // See `default_disposition`: ruby has a handler here.
            Disposition::System if no == libc::SIGCHLD => text("DEFAULT"),
            Disposition::System => text("SYSTEM_DEFAULT"),
            Disposition::Nothing => RubyValue::Nil,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `ruby_module!`-generated class methods are reachable only through
    /// the dispatch table (their Rust fn names are mangled), so the tests call
    /// them the way real dispatch does -- through `Signal`'s registered
    /// class-method `lookup`.
    fn cmethod(name: &str) -> crate::builtins::BuiltinMethodFn {
        let tbl = crate::builtins::registered_table(zeo_abi::SIGNAL_MODULE)
            .expect("Signal is a registered builtin table")
            .class
            .as_ref()
            .expect("Signal has class methods");
        (tbl.lookup)(name).unwrap_or_else(|| panic!("Signal.{name} is defined"))
    }

    fn sym(name: &str) -> RubyValue {
        RubyValue::Symbol(crate::Symbol::intern(name))
    }

    #[test]
    fn list_maps_canonical_names_to_numbers() {
        let RubyValue::Hash(h) = cmethod("list")(&RubyValue::Nil, &[], None).unwrap() else {
            panic!("Signal.list is a Hash")
        };
        // A representative canonical entry resolves to its number.
        let int = crate::hash_get(&h, &RubyValue::Str(string_new("INT".to_string())));
        assert!(matches!(int, RubyValue::Int(2)));
        assert!(h.lock().len() == SIGNAL_TABLE.len());
    }

    #[test]
    fn signame_answers_the_canonical_name_or_nil() {
        let got = cmethod("signame")(&RubyValue::Nil, &[RubyValue::Int(9)], None).unwrap();
        assert!(matches!(got, RubyValue::Str(ref s) if s.lock().to_utf8_lossy() == "KILL"));
        // An out-of-table number is nil, not an error.
        let miss = cmethod("signame")(&RubyValue::Nil, &[RubyValue::Int(99)], None).unwrap();
        assert!(matches!(miss, RubyValue::Nil));
    }

    #[test]
    fn trap_returns_the_previous_action_and_records_the_new_one() {
        let trap = cmethod("trap");
        // nil ignores the signal, and is what the next call reads back.
        trap(&RubyValue::Nil, &[sym("WINCH"), RubyValue::Nil], None).unwrap();
        let again = trap(&RubyValue::Nil, &[sym("WINCH"), RubyValue::Nil], None).unwrap();
        assert!(matches!(again, RubyValue::Nil));
    }

    #[test]
    fn a_number_with_two_names_answers_the_first() {
        assert_eq!(signo_from_name("SIGCLD"), signo_from_name("CHLD"));
        assert_eq!(name_from_signo(libc::SIGCHLD), Some("CHLD"));
        assert_eq!(name_from_signo(libc::SIGABRT), Some("ABRT"));
    }
}
