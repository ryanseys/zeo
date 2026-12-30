//! `Process` (CRuby process.c) -- the identity, limit, and clock surface,
//! plus fork/wait. Spawning itself (`spawn`/`Kernel#system`/backticks)
//! lives in `kernel.rs`; the `Process::Status` a wait answers lives here.
//!
//! SAFETY note for the module: most `unsafe` blocks here wrap libc calls
//! that take and return plain integers (`getuid`, `setpgid`, `kill`, ...);
//! for those, `unsafe` marks only the FFI boundary and there is no
//! invariant to state. Calls that pass pointers or read C static storage
//! carry their own SAFETY comment at the site.
//!
//! `clock_gettime` answers a Float of SECONDS (CRuby's default unit), which
//! is what `Process.clock_gettime(Process::CLOCK_MONOTONIC)` benchmark
//! idioms subtract. The clock CONSTANTS are declared as ordinary constants
//! under the Process module (the `const` rows in the `ruby_module!` below),
//! matching how a program writes them: `Process::CLOCK_MONOTONIC`.

use std::cell::RefCell;
use std::os::unix::process::ExitStatusExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use crate::builtins::{arg_error, type_error};
use crate::dispatch::{RObj, RubyObject, raise_error};
use crate::{RubyValue, Signal};
use zeo_abi::{ClassId, PROCESS_STATUS_CLASS, PROCESS_TMS_CLASS};
use zeo_macros::ruby_module;

mod launch;
#[cfg(target_os = "linux")]
mod title;
pub(crate) use launch::Launch;

ruby_module! {
    Process = zeo_abi::PROCESS_CLASS;

    // The clock ids `Process.clock_gettime` accepts, and the
    // `getpriority`/`setpriority` `which` selectors -- the OS's own values (see
    // `clock_seconds`), published as `Process::CLOCK_*` / `Process::PRIO_*`.
    const CLOCK_REALTIME = RubyValue::Int(libc::CLOCK_REALTIME as i64);
    const CLOCK_MONOTONIC = RubyValue::Int(libc::CLOCK_MONOTONIC as i64);
    const CLOCK_PROCESS_CPUTIME_ID = RubyValue::Int(libc::CLOCK_PROCESS_CPUTIME_ID as i64);
    const CLOCK_THREAD_CPUTIME_ID = RubyValue::Int(libc::CLOCK_THREAD_CPUTIME_ID as i64);
    const CLOCK_MONOTONIC_RAW = RubyValue::Int(libc::CLOCK_MONOTONIC_RAW as i64);
    #[cfg(target_vendor = "apple")]
    const CLOCK_MONOTONIC_RAW_APPROX = RubyValue::Int(libc::CLOCK_MONOTONIC_RAW_APPROX as i64);
    #[cfg(target_vendor = "apple")]
    const CLOCK_UPTIME_RAW = RubyValue::Int(libc::CLOCK_UPTIME_RAW as i64);
    #[cfg(target_vendor = "apple")]
    const CLOCK_UPTIME_RAW_APPROX = RubyValue::Int(libc::CLOCK_UPTIME_RAW_APPROX as i64);
    #[cfg(target_os = "linux")]
    const CLOCK_REALTIME_COARSE = RubyValue::Int(libc::CLOCK_REALTIME_COARSE as i64);
    #[cfg(target_os = "linux")]
    const CLOCK_MONOTONIC_COARSE = RubyValue::Int(libc::CLOCK_MONOTONIC_COARSE as i64);
    #[cfg(target_os = "linux")]
    const CLOCK_BOOTTIME = RubyValue::Int(libc::CLOCK_BOOTTIME as i64);
    #[cfg(target_os = "linux")]
    const CLOCK_REALTIME_ALARM = RubyValue::Int(libc::CLOCK_REALTIME_ALARM as i64);
    #[cfg(target_os = "linux")]
    const CLOCK_BOOTTIME_ALARM = RubyValue::Int(libc::CLOCK_BOOTTIME_ALARM as i64);
    #[cfg(target_os = "linux")]
    const CLOCK_TAI = RubyValue::Int(libc::CLOCK_TAI as i64);
    const PRIO_PROCESS = RubyValue::Int(libc::PRIO_PROCESS as i64);
    const PRIO_PGRP = RubyValue::Int(libc::PRIO_PGRP as i64);
    const PRIO_USER = RubyValue::Int(libc::PRIO_USER as i64);
    // `waitpid`/`wait` flags.
    const WNOHANG = RubyValue::Int(libc::WNOHANG as i64);
    const WUNTRACED = RubyValue::Int(libc::WUNTRACED as i64);
    // `getrlimit`/`setrlimit` resources and the "no limit" sentinel. No
    // platform here has an RLIM_SAVED_CUR/MAX distinct from RLIM_INFINITY, so
    // all three coincide.
    const RLIMIT_AS = RubyValue::Int(libc::RLIMIT_AS as i64);
    const RLIMIT_CORE = RubyValue::Int(libc::RLIMIT_CORE as i64);
    const RLIMIT_CPU = RubyValue::Int(libc::RLIMIT_CPU as i64);
    const RLIMIT_DATA = RubyValue::Int(libc::RLIMIT_DATA as i64);
    const RLIMIT_FSIZE = RubyValue::Int(libc::RLIMIT_FSIZE as i64);
    const RLIMIT_MEMLOCK = RubyValue::Int(libc::RLIMIT_MEMLOCK as i64);
    const RLIMIT_NOFILE = RubyValue::Int(libc::RLIMIT_NOFILE as i64);
    const RLIMIT_NPROC = RubyValue::Int(libc::RLIMIT_NPROC as i64);
    const RLIMIT_RSS = RubyValue::Int(libc::RLIMIT_RSS as i64);
    const RLIMIT_STACK = RubyValue::Int(libc::RLIMIT_STACK as i64);
    #[cfg(target_os = "linux")]
    const RLIMIT_MSGQUEUE = RubyValue::Int(libc::RLIMIT_MSGQUEUE as i64);
    #[cfg(target_os = "linux")]
    const RLIMIT_NICE = RubyValue::Int(libc::RLIMIT_NICE as i64);
    #[cfg(target_os = "linux")]
    const RLIMIT_RTPRIO = RubyValue::Int(libc::RLIMIT_RTPRIO as i64);
    #[cfg(target_os = "linux")]
    const RLIMIT_RTTIME = RubyValue::Int(libc::RLIMIT_RTTIME as i64);
    #[cfg(target_os = "linux")]
    const RLIMIT_SIGPENDING = RubyValue::Int(libc::RLIMIT_SIGPENDING as i64);
    const RLIM_INFINITY = rlim_value(libc::RLIM_INFINITY);
    const RLIM_SAVED_CUR = rlim_value(libc::RLIM_INFINITY);
    const RLIM_SAVED_MAX = rlim_value(libc::RLIM_INFINITY);

    module_function def pid(_recv) {
        Ok(RubyValue::Int(std::process::id() as i64))
    }
    // `Process._fork` (process.c) -- the low-level primitive `Process.fork` /
    // `Kernel#fork` build on. Gems hook fork by prepending a module onto
    // `Process.singleton_class` and overriding `_fork` (connection_pool's
    // `ForkTracker`, whose `super` lands here). Performs the real fork(2) and
    // answers the child pid (0 in the child), matching CRuby on a fork-capable
    // platform; it only ever runs if the program actually forks.
    def self._fork(_recv) {
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(crate::builtins::system_call_error!("{}", std::io::Error::last_os_error().to_string()));
        }
        if pid == 0 {
            after_fork_in_child();
        }
        Ok(RubyValue::Int(pid as i64))
    }
    // `Process.fork [{ block }]` -- the high-level fork, defined in terms of the
    // `_fork` primitive: it DISPATCHES `Process._fork`, so a
    // prepended override (connection_pool's `ForkTracker`, whose `super` reaches
    // the native `_fork` above) is honored -- which is the whole reason gems
    // hook `_fork` rather than `fork`. Parent: the child pid. Child WITH a
    // block: run it, then exit through the SAME at_exit/finalizer epilogue the
    // top level uses (a `SystemExit` status is respected; any other uncaught
    // exception is reported and exits 1). Child with NO block: `nil`, so the
    // caller drives the child itself.
    def self.fork(_recv, &block) {
        fork(block)
    }
    // `Process.kill(sig, *pids)` -- answer how many were signaled. A negative
    // signal, by number or as `"-TERM"`, goes to each process GROUP.
    //
    // A signal the main thread sends its own process is expected to have
    // HAPPENED by the time this returns, so it skips the trip through the OS:
    // `kill_self` queues it and the checkpoint below acts on it.
    module_function def kill cfunc (_recv, sig, *pids, &_block) {
        let no = match sig {
            RubyValue::Int(n) => *n as i32,
            name => crate::builtins::signal::signo_from_value(name, true, true)?,
        };
        let group = no < 0;
        let no = no.abs();
        let me = std::process::id() as i64;
        for pv in pids {
            let pid = crate::builtins::convert::to_index(pv)?;
            if !group && no != 0 && pid == me && crate::builtins::signal::kill_self(no) {
                continue;
            }
            let target = if group { -pid } else { pid };
            // SAFETY: a plain call on two integers.
            if unsafe { libc::kill(target as libc::pid_t, no) } != 0 {
                return Err(sys_fail());
            }
        }
        crate::thread::check_interrupt()?;
        Ok(RubyValue::Int(pids.len() as i64))
    }
    // `Process.exit`, `Process.exit!`, `Process.abort` are the module-function
    // twins of the `Kernel#` forms and share their exact semantics, so they
    // delegate rather than reimplement: `exit` raises a catchable `SystemExit`
    // that unwinds `ensure`/runs `at_exit`; `exit!` is the uncatchable immediate
    // `_exit(2)` (no unwinding, no `at_exit`); `abort` writes its message to
    // stderr first, then raises `SystemExit` with status 1.
    def self.exit(_recv, _status?) {
        Err(crate::builtins::kernel::kernel_exit(__args))
    }
    def self."exit!"(_recv, _status?) {
        Err(crate::builtins::kernel::kernel_exit_bang(__args))
    }
    def self.abort(_recv, _msg?) {
        Err(crate::builtins::kernel::kernel_abort(__args))
    }
    // `Process.ppid` has no portable std equivalent; libc's getppid is the
    // honest answer rather than a fabricated one.
    module_function def ppid(_recv) {
        Ok(RubyValue::Int(unsafe { libc::getppid() } as i64))
    }
    module_function def clock_gettime cfunc (_recv, arg1, arg2?) {
        clock_reading(arg1, false)?.in_unit(arg2)
    }
    // `Process.clock_getres(clock_id [, unit])` -- the clock's resolution, in the
    // same units `clock_gettime` accepts (default a Float of seconds).
    module_function def clock_getres cfunc (_recv, arg1, arg2?) {
        let res = clock_reading(arg1, true)?;
        match arg2 {
            Some(RubyValue::Symbol(s)) if s.name() == "hertz" => {
                Ok(RubyValue::Float(res.den as f64 / res.num as f64))
            }
            unit => res.in_unit(unit),
        }
    }
    // Real/effective user and group ids (libc getuid/geteuid/getgid/getegid).
    module_function def uid(_recv) {
        Ok(RubyValue::Int(unsafe { libc::getuid() } as i64))
    }
    module_function def euid(_recv) {
        Ok(RubyValue::Int(unsafe { libc::geteuid() } as i64))
    }
    module_function def gid(_recv) {
        Ok(RubyValue::Int(unsafe { libc::getgid() } as i64))
    }
    module_function def egid(_recv) {
        Ok(RubyValue::Int(unsafe { libc::getegid() } as i64))
    }
    // `Process.getpgrp` -- the current process group id.
    module_function def getpgrp(_recv) {
        Ok(RubyValue::Int(unsafe { libc::getpgrp() } as i64))
    }
    // `Process.getsid([pid])` -- the session id of `pid` (0/none = this process).
    module_function def getsid(_recv, arg?) {
        let pid = match arg {
            None | Some(RubyValue::Nil) => 0,
            Some(v) => int_arg(v)? as libc::pid_t,
        };
        let sid = unsafe { libc::getsid(pid) };
        if sid < 0 {
            return Err(raise_error("Errno::ESRCH", "No such process".to_string()));
        }
        Ok(RubyValue::Int(sid as i64))
    }
    // `Process.getpriority(which, who)` -- the scheduling priority. `getpriority`
    // returns -1 both for a real -1 priority and on error, so errno is cleared
    // first and checked after (CRuby does the same).
    module_function def getpriority(_recv, arg1, arg2) {
        let which = int_arg(arg1)? as libc::c_int;
        let who = int_arg(arg2)? as libc::id_t;
        // SAFETY: `errno_ptr` is this thread's own errno location, valid for
        // the write, the call, and the read-back.
        unsafe { *crate::errno_ptr() = 0 };
        let prio = unsafe { libc::getpriority(which as _, who) };
        if prio == -1 && unsafe { *crate::errno_ptr() } != 0 {
            return Err(raise_error("Errno::ESRCH", "No such process".to_string()));
        }
        Ok(RubyValue::Int(prio as i64))
    }
    // `Process.groups` -- the supplementary group ids, as an Array of Integer.
    module_function def groups(_recv) {
        // SAFETY: the size-then-fill protocol -- a (0, NULL) probe for the
        // count, then a buffer of exactly that many gid_t for the fill.
        let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
        let mut buf = vec![0 as libc::gid_t; count.max(0) as usize];
        let n = unsafe { libc::getgroups(buf.len() as libc::c_int, buf.as_mut_ptr()) };
        let list = buf
            .iter()
            .take(n.max(0) as usize)
            .map(|g| RubyValue::Int(*g as i64))
            .collect();
        Ok(RubyValue::Array(crate::array_new(list)))
    }
    // `Process.times` -- a Process::Tms of CPU seconds, from `getrusage` for
    // this process (utime/stime) and its reaped children (cutime/cstime).
    module_function def times(_recv) {
        // SAFETY: each `getrusage` fully initializes its zeroed out-param.
        let rusage = |who: libc::c_int| -> libc::rusage {
            let mut u: libc::rusage = unsafe { std::mem::zeroed() };
            unsafe { libc::getrusage(who, &mut u) };
            u
        };
        let secs = |tv: libc::timeval| tv.tv_sec as f64 + tv.tv_usec as f64 / 1e6;
        let me = rusage(libc::RUSAGE_SELF);
        let kids = rusage(libc::RUSAGE_CHILDREN);
        Ok(new_tms(secs(me.ru_utime), secs(me.ru_stime), secs(kids.ru_utime), secs(kids.ru_stime)))
    }
    // `Process.getpgid(pid)` -- the process group id of `pid` (0 = this process).
    module_function def getpgid(_recv, arg) {
        let pid = int_arg(arg)? as libc::pid_t;
        let pgid = unsafe { libc::getpgid(pid) };
        if pgid < 0 {
            return Err(errno_fail("getpgid"));
        }
        Ok(RubyValue::Int(pgid as i64))
    }
    // `Process.setpgid(pid, pgrp)` -- put `pid` into process group `pgrp`.
    module_function def setpgid(_recv, arg1, arg2) {
        let pid = int_arg(arg1)? as libc::pid_t;
        let pgrp = int_arg(arg2)? as libc::pid_t;
        if unsafe { libc::setpgid(pid, pgrp) } != 0 {
            return Err(errno_fail("setpgid"));
        }
        Ok(RubyValue::Int(0))
    }
    // `Process.setpgrp` -- make this process a group leader (setpgid(0, 0)).
    module_function def setpgrp(_recv) {
        if unsafe { libc::setpgid(0, 0) } != 0 {
            return Err(errno_fail("setpgrp"));
        }
        Ok(RubyValue::Int(0))
    }
    // `Process.setsid` -- start a new session; answers the new session id.
    module_function def setsid(_recv) {
        let sid = unsafe { libc::setsid() };
        if sid < 0 {
            return Err(errno_fail("setsid"));
        }
        Ok(RubyValue::Int(sid as i64))
    }
    // `Process.setpriority(which, who, prio)` -- set a scheduling priority.
    module_function def setpriority(_recv, arg1, arg2, arg3) {
        let which = int_arg(arg1)? as libc::c_int;
        let who = int_arg(arg2)? as libc::id_t;
        let prio = int_arg(arg3)? as libc::c_int;
        if unsafe { libc::setpriority(which as _, who, prio) } != 0 {
            return Err(errno_fail("setpriority"));
        }
        Ok(RubyValue::Int(0))
    }
    // Real/effective id setters -- each answers its Integer argument (CRuby's shape).
    module_function def "uid="(_recv, arg) {
        let id = user_id(arg)?;
        // SAFETY: a plain call over a number.
        if unsafe { libc::setreuid(id, libc::uid_t::MAX) } != 0 {
            return Err(errno_fail(""));
        }
        Ok(arg.clone())
    }
    module_function def "gid="(_recv, arg) {
        let id = group_id(arg)?;
        // SAFETY: a plain call over a number.
        if unsafe { libc::setregid(id, libc::gid_t::MAX) } != 0 {
            return Err(errno_fail(""));
        }
        Ok(arg.clone())
    }
    module_function def "euid="(_recv, arg) {
        let id = user_id(arg)?;
        // SAFETY: a plain call over a number.
        if unsafe { libc::seteuid(id) } != 0 {
            return Err(errno_fail("seteuid"));
        }
        Ok(arg.clone())
    }
    module_function def "egid="(_recv, arg) {
        let id = group_id(arg)?;
        // SAFETY: a plain call over a number.
        if unsafe { libc::setegid(id) } != 0 {
            return Err(errno_fail("setegid"));
        }
        Ok(arg.clone())
    }
    // `Process.groups = [gid, ...]` -- replace the supplementary groups; answers the arg.
    module_function def "groups="(_recv, arg) {
        let RubyValue::Array(a) = arg else {
            return Err(type_error!(
                "no implicit conversion of {} into Array",
                crate::builtins::class_name_of(arg)
            ));
        };
        let gids: Vec<libc::gid_t> = a
            .lock()
            .iter()
            .map(|v| int_arg(v).map(|n| n as libc::gid_t))
            .collect::<Result<_, _>>()?;
        // SAFETY: `gids` is a live Vec; the pointer/length pair describes
        // exactly its initialized elements.
        if unsafe { libc::setgroups(gids.len() as _, gids.as_ptr()) } != 0 {
            return Err(errno_fail("setgroups"));
        }
        Ok((*arg).clone())
    }
    // `Process.getrlimit(resource)` -> `[soft, hard]`.
    module_function def getrlimit(_recv, arg) {
        let res = rlimit_arg(arg)?;
        // SAFETY: getrlimit fully initializes the zeroed out-param on success.
        let mut lim: libc::rlimit = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrlimit(res as _, &mut lim) } != 0 {
            return Err(errno_fail("getrlimit"));
        }
        Ok(RubyValue::Array(crate::array_new(vec![
            rlim_value(lim.rlim_cur),
            rlim_value(lim.rlim_max),
        ])))
    }
    // `Process.setrlimit(resource, soft [, hard])` -- hard defaults to soft.
    module_function def setrlimit cfunc (_recv, arg1, arg2, arg3?) {
        let res = rlimit_arg(arg1)?;
        let cur = launch::rlimit_value(arg2)?;
        let max = match arg3 {
            Some(v) => launch::rlimit_value(v)?,
            None => cur,
        };
        let lim = libc::rlimit {
            rlim_cur: cur,
            rlim_max: max,
        };
        // SAFETY: `lim` is a fully-initialized local; the kernel only reads it.
        if unsafe { libc::setrlimit(res as _, &lim) } != 0 {
            return Err(errno_fail("setrlimit"));
        }
        Ok(RubyValue::Nil)
    }
    // `Process.maxgroups` / `maxgroups=` -- a settable ceiling CRuby keeps for
    // `getgroups`; not a syscall, just a stored bound.
    module_function def maxgroups(_recv) {
        // CRuby caps the reported ceiling at the system NGROUPS_MAX (16 on
        // macOS), so a larger stored bound reads back clamped.
        let stored = PROCESS_MAXGROUPS.load(Ordering::Relaxed);
        let cap = unsafe { libc::sysconf(libc::_SC_NGROUPS_MAX) };
        Ok(RubyValue::Int(if cap > 0 { stored.min(cap) } else { stored }))
    }
    module_function def "maxgroups="(_recv, arg) {
        let n = int_arg(arg)?;
        PROCESS_MAXGROUPS.store(n, Ordering::Relaxed);
        Ok(RubyValue::Int(n))
    }
    // `Process.argv0` -- the program name (`$0`) at startup, as one frozen
    // String.
    module_function def argv0(_recv) {
        static NAME: std::sync::OnceLock<RubyValue> = std::sync::OnceLock::new();
        let name = NAME.get_or_init(|| {
            let name = crate::globals::global_get(0, "$0").to_display_string();
            let name = RubyValue::Str(crate::string_new(name));
            let _ = name.freeze_value();
            name
        });
        Ok(name.clone())
    }
    // `Process.setproctitle(str)` -- what `ps` shows for this process; answers
    // the title. Only Linux has somewhere to write it.
    module_function def setproctitle(_recv, title) {
        let title = crate::builtins::convert::to_str(title)?;
        if let RubyValue::Str(s) = &title {
            #[cfg(target_os = "linux")]
            title::set(s.lock().bytes());
            let _ = s;
        }
        Ok(title)
    }
    // `Process.warmup` -- a JIT/heap warmup hint; nothing to warm here.
    module_function def warmup(_recv) {
        Ok(RubyValue::Bool(true))
    }
    // `Process.initgroups(username, gid)` -- set the supplementary group list
    // from the group database for `username` plus `gid`; answers the new
    // groups. Typically root-only.
    module_function def initgroups(_recv, arg1, arg2) {
        let RubyValue::Str(user) = arg1 else {
            return Err(type_error!(
                "no implicit conversion of {} into String",
                crate::builtins::class_name_of(arg1)
            ));
        };
        let gid = int_arg(arg2)? as libc::c_int;
        let cuser = std::ffi::CString::new(user.lock().to_utf8_lossy().into_owned())
            .map_err(|_| arg_error!("string contains null byte"))?;
        // SAFETY: `cuser` is a NUL-terminated CString that outlives the call.
        if unsafe { libc::initgroups(cuser.as_ptr(), gid as _) } != 0 {
            return Err(errno_fail("initgroups"));
        }
        Ok(current_groups())
    }
    // `Process.daemon(nochdir = nil, noclose = nil)` -- detach into the
    // background; answers 0.
    module_function def daemon(_recv, nochdir?, noclose?) {
        let flag = |v: Option<&RubyValue>, name| v.map_or(Ok(false), |v| launch::flag(v, name));
        let (nochdir, noclose) = (flag(nochdir, "nochdir")?, flag(noclose, "noclose")?);
        daemonize(nochdir, noclose).map_err(|e| {
            crate::builtins::file::raise_errno(&e, "daemon", "")
        })?;
        Ok(RubyValue::Int(0))
    }
    // `Process.wait([pid = -1, flags = 0])` / its alias `Process.waitpid` --
    // reap one child, answer its pid, and set `$?` to its `Process::Status`.
    // A default pid of -1 waits for any child; `WNOHANG` makes a not-yet-exited
    // child answer `nil` (with `$?` cleared) instead of blocking. No children
    // at all raises `Errno::ECHILD`, CRuby's own behaviour.
    module_function def "wait" | "waitpid"(_recv, arg1?, arg2?) {
        let pid = arg1.map(int_arg).transpose()?.unwrap_or(-1);
        let flags = arg2.map(int_arg).transpose()?.unwrap_or(0);
        match raw_waitpid(pid, flags)? {
            Some((reaped, raw)) => {
                set_last_child_status(new_status(reaped, raw));
                Ok(RubyValue::Int(reaped))
            }
            None => {
                set_last_child_status(RubyValue::Nil);
                Ok(RubyValue::Nil)
            }
        }
    }
    // `Process.wait2` / `Process.waitpid2` -- like `wait`, but the answer is the
    // `[pid, Process::Status]` pair (still setting `$?`), or `nil` under
    // `WNOHANG` with no ready child.
    module_function def "wait2" | "waitpid2"(_recv, arg1?, arg2?) {
        let pid = arg1.map(int_arg).transpose()?.unwrap_or(-1);
        let flags = arg2.map(int_arg).transpose()?.unwrap_or(0);
        match raw_waitpid(pid, flags)? {
            Some((reaped, raw)) => {
                let status = new_status(reaped, raw);
                set_last_child_status(status.clone());
                Ok(RubyValue::Array(crate::array_new(vec![
                    RubyValue::Int(reaped),
                    status,
                ])))
            }
            None => {
                set_last_child_status(RubyValue::Nil);
                Ok(RubyValue::Nil)
            }
        }
    }
    // `Process.waitall` -- reap EVERY child, answering an Array of
    // `[pid, Process::Status]` pairs (empty when there were none). `$?` ends as
    // the last reaped child's status, matching CRuby.
    module_function def waitall(_recv) {
        let mut pairs = Vec::new();
        loop {
            match raw_waitpid(-1, 0) {
                Ok(Some((reaped, raw))) => {
                    let status = new_status(reaped, raw);
                    set_last_child_status(status.clone());
                    pairs.push(RubyValue::Array(crate::array_new(vec![
                        RubyValue::Int(reaped),
                        status,
                    ])));
                }
                // ECHILD is the normal "no more children" terminator, not an
                // error here -- every other errno propagates.
                Ok(None) => break,
                Err(_) => break,
            }
        }
        Ok(RubyValue::Array(crate::array_new(pairs)))
    }
    // `Process.last_status` -- the `$?` of the current thread: the
    // `Process::Status` of the last child this thread waited on, or `nil`.
    def self.last_status(_recv) {
        Ok(last_child_status())
    }
    // `Process.detach(pid)` -- reap `pid` in the BACKGROUND so it never lingers
    // as a zombie, answering a Thread whose `#value` is the child's
    // `Process::Status`. CRuby returns a `Process::Waiter` (a Thread subclass
    // exposing `#pid`); zeo returns a plain Thread, which covers the usual
    // `detach(pid).join` / `.value` contract. The reaper runs on its own
    // thread, so it does not touch the caller's `$?`.
    module_function def detach(_recv, arg) {
        Ok(detach_thread(int_arg(arg)?))
    }
    // `Process.spawn([env,] command... [,options])` -- start a child WITHOUT
    // waiting (unlike `system`), answering its pid; the child is reapable with
    // `Process.wait`. See `Launch` for the arguments.
    def self.spawn(_recv, *args, &_block) {
        spawn_pid(args)
    }
    // `Process.exec([env,] command... [,options])` -- REPLACE the current
    // process image (execvp), never returning on success. Shares spawn's
    // argument parsing, so env/chdir/redirects apply to THIS process in the
    // instant before the exec. A failure to exec raises the matching Errno.
    def self.exec(_recv, *args, &_block) {
        Err(Launch::parse(args, false)?.exec())
    }

    // `Process::Status` -- the object `$?` holds after a wait/system/backtick.
    // Its instances are the `RProcessStatus` payload (defined below); the
    // accessors read the raw wait-status word it carries. Nested here so the one
    // process.rs owns the whole `Process` namespace, Ruby-style.
    class Status = zeo_abi::PROCESS_STATUS_CLASS < zeo_abi::OBJECT_CLASS {
        allocate status_allocate;

        def "exitstatus"(recv) {
            Ok(match recv_status(recv).exitstatus() {
                Some(code) => RubyValue::Int(code as i64),
                None => RubyValue::Nil,
            })
        }
        // `nil` (not `false`) when the child was signalled rather than exiting --
        // CRuby's own three-valued answer.
        def "success?"(recv) {
            Ok(match recv_status(recv).exitstatus() {
                Some(code) => RubyValue::Bool(code == 0),
                None => RubyValue::Nil,
            })
        }
        def "pid"(recv) {
            Ok(RubyValue::Int(recv_status(recv).pid))
        }
        def "to_i"(recv) {
            Ok(RubyValue::Int(recv_status(recv).raw as i64))
        }
        def "exited?"(recv) {
            Ok(RubyValue::Bool(recv_status(recv).exitstatus().is_some()))
        }
        def "signaled?"(recv) {
            Ok(RubyValue::Bool(recv_status(recv).termsig().is_some()))
        }
        // `wait()` sets neither `WUNTRACED` nor `WCOREDUMP`, so a reaped child
        // is never stopped and never reports a dump -- CRuby answers the same
        // for a status obtained the same way.
        def "coredump?"(_recv) {
            Ok(RubyValue::Bool(false))
        }
        def "stopsig"(_recv) {
            Ok(RubyValue::Nil)
        }
        // `Process::Status.wait(pid, flags = 0)` -- `Process.wait2`'s object
        // form, which answers the Status without touching `$?`.
        def self."wait" cfunc (_recv, *args, &_block) {
            status_wait(args)
        }
        def "termsig"(recv) {
            Ok(match recv_status(recv).termsig() {
                Some(sig) => RubyValue::Int(sig as i64),
                None => RubyValue::Nil,
            })
        }
        def "stopped?"(recv) {
            // A reaped child is never in the stopped state (that needs WUNTRACED,
            // which `wait()` doesn't set), so this is always false here.
            let _ = recv_status(recv);
            Ok(RubyValue::Bool(false))
        }
        // `$? == 0` (an Integer) and `$? == other_status` both compare the raw
        // status word, CRuby's rule.
        def "=="(recv, other) {
            let me = recv_status(recv).raw as i64;
            Ok(RubyValue::Bool(match other {
                RubyValue::Int(i) => *i == me,
                RubyValue::Object(o) => o
                    .as_any()
                    .downcast_ref::<RProcessStatus>()
                    .is_some_and(|s| s.raw as i64 == me),
                _ => false,
            }))
        }
        def "to_s"(recv) {
            Ok(RubyValue::Str(crate::string_new(status_describe(recv_status(recv)))))
        }
        def "inspect"(recv) {
            let s = recv_status(recv);
            let body = match s.initialized {
                true => status_describe(s),
                // `to_s` still answers "pid 0 exit 0" here; only `inspect`
                // names the state, which is ruby's split too.
                false => "uninitialized".to_string(),
            };
            Ok(RubyValue::Str(crate::string_new(format!(
                "#<Process::Status: {body}>"
            ))))
        }
    }

    // `Process::Tms` -- the CPU-times struct `Process.times` answers. Instances
    // are the `RTms` payload (defined below) carrying utime/stime/cutime/cstime
    // as Float seconds.
    class Tms = zeo_abi::PROCESS_TMS_CLASS < zeo_abi::STRUCT_CLASS {

        // `Process::Tms` is a `Struct` in CRuby, so it carries the class
        // methods every Struct has and a writer per member.
        def self."members"(_recv) {
            Ok(tms_member_symbols())
        }
        // Never keyword-initialized: `Struct.new` built it positionally.
        def self."keyword_init?"(_recv) {
            Ok(RubyValue::Nil)
        }
        def self."[]" cfunc (_recv, *args, &_block) {
            tms_construct(args)
        }
        // `new` is `[]` under its other name, as on every Struct.
        def self."new" cfunc (_recv, *args, &_block) {
            tms_construct(args)
        }
        // A Struct subclass re-declares `inspect` on its own singleton, where
        // it answers exactly what `Module#inspect` answers. Declaring it here
        // is what puts the name in `singleton_methods(false)`.
        def self."inspect"(recv) {
            crate::builtins::inherited_row!(rmodule, "inspect", recv, __args, None)
        }

        def "utime"(recv) {
            Ok(recv_tms(recv).get(0))
        }
        def "stime"(recv) {
            Ok(recv_tms(recv).get(1))
        }
        def "cutime"(recv) {
            Ok(recv_tms(recv).get(2))
        }
        def "cstime"(recv) {
            Ok(recv_tms(recv).get(3))
        }
        def "utime=" params "_"(recv, v) {
            tms_set(recv, 0, v)
        }
        def "stime=" params "_"(recv, v) {
            tms_set(recv, 1, v)
        }
        def "cutime=" params "_"(recv, v) {
            tms_set(recv, 2, v)
        }
        def "cstime=" params "_"(recv, v) {
            tms_set(recv, 3, v)
        }
    }

    // ----------------------------------------------------------------------
    // `Process::Sys` -- the raw `set*id` syscalls, one module function each.
    // Every setter answers nil and fails with the BARE `Errno::*` CRuby's
    // `rb_sys_fail(0)` raises: the strerror text and nothing appended.
    // ----------------------------------------------------------------------
    module Sys = zeo_abi::PROCESS_SYS_MODULE {
        module_function def getuid(_recv) {
            Ok(RubyValue::Int(unsafe { libc::getuid() } as i64))
        }
        module_function def geteuid(_recv) {
            Ok(RubyValue::Int(unsafe { libc::geteuid() } as i64))
        }
        module_function def getgid(_recv) {
            Ok(RubyValue::Int(unsafe { libc::getgid() } as i64))
        }
        module_function def getegid(_recv) {
            Ok(RubyValue::Int(unsafe { libc::getegid() } as i64))
        }
        // Whether the process was started set-uid or set-gid.
        module_function def issetugid(_recv) {
            Ok(RubyValue::Bool(issetugid_now()))
        }

        module_function def setuid(_recv, id) {
            sys_result(unsafe { libc::setuid(uid_arg(id)?) })
        }
        module_function def setgid(_recv, id) {
            sys_result(unsafe { libc::setgid(gid_arg(id)?) })
        }
        module_function def seteuid(_recv, id) {
            sys_result(unsafe { libc::seteuid(uid_arg(id)?) })
        }
        module_function def setegid(_recv, id) {
            sys_result(unsafe { libc::setegid(gid_arg(id)?) })
        }
        // `setruid`/`setrgid` ARE the two-argument call with the effective id
        // left alone -- that is how the platforms that publish them define
        // them, so there is nothing else to reach for on the ones that do not.
        module_function def setruid(_recv, id) {
            sys_result(unsafe { libc::setreuid(uid_arg(id)?, libc::uid_t::MAX) })
        }
        module_function def setrgid(_recv, id) {
            sys_result(unsafe { libc::setregid(gid_arg(id)?, libc::gid_t::MAX) })
        }
        module_function def setreuid(_recv, rid, eid) {
            sys_result(unsafe { libc::setreuid(uid_arg(rid)?, uid_arg(eid)?) })
        }
        module_function def setregid(_recv, rid, eid) {
            sys_result(unsafe { libc::setregid(gid_arg(rid)?, gid_arg(eid)?) })
        }
        // No `setresuid`/`setresgid` here. CRuby installs its
        // not-implemented stub on any platform that lacks them -- and that
        // stub reports arity 0, not 3, so the real three-argument form
        // cannot share a declaration with it (see docs/reference/compatibility.md).
        // The stub takes ANY arguments while reporting arity 0, which is
        // exactly what a `rb_f_notimplement` registration does -- so the
        // parameter list and the declared arity have to disagree here.
        module_function def "setresuid" arity 0 (_recv, *_args) {
            Err(unimplemented_syscall("setresuid"))
        }
        module_function def "setresgid" arity 0 (_recv, *_args) {
            Err(unimplemented_syscall("setresgid"))
        }
    }

    // ----------------------------------------------------------------------
    // `Process::UID` and `Process::GID` -- the privilege API CRuby layers
    // over `Process::Sys`. The ten names are identical either way, so both
    // modules' rows call the same helpers with an `IdKind` telling them
    // which family of syscalls to use.
    // ----------------------------------------------------------------------
    module UID = zeo_abi::PROCESS_UID_MODULE {
        module_function def rid(_recv) { Ok(RubyValue::Int(IdKind::User.rid() as i64)) }
        module_function def eid(_recv) { Ok(RubyValue::Int(IdKind::User.eid() as i64)) }
        module_function def from_name(_recv, name) { id_from_name(IdKind::User, name) }
        module_function def grant_privilege(_recv, id) { id_grant(IdKind::User, id) }
        module_function def change_privilege(_recv, id) { id_change(IdKind::User, id) }
        module_function def re_exchange(_recv) { id_re_exchange(IdKind::User) }
        module_function def "re_exchangeable?"(_recv) { Ok(RubyValue::Bool(RE_EXCHANGEABLE)) }
        module_function def "sid_available?"(_recv) { Ok(RubyValue::Bool(true)) }
        module_function def switch(_recv, &block) { id_switch(IdKind::User, block) }
        // The writer is a singleton method ALONE -- CRuby never mirrors it
        // into the private instance half the way `module_function` does.
        def self."eid="(_recv, id) { id_grant(IdKind::User, id) }
    }

    module GID = zeo_abi::PROCESS_GID_MODULE {
        module_function def rid(_recv) { Ok(RubyValue::Int(IdKind::Group.rid() as i64)) }
        module_function def eid(_recv) { Ok(RubyValue::Int(IdKind::Group.eid() as i64)) }
        module_function def from_name(_recv, name) { id_from_name(IdKind::Group, name) }
        module_function def grant_privilege(_recv, id) { id_grant(IdKind::Group, id) }
        module_function def change_privilege(_recv, id) { id_change(IdKind::Group, id) }
        module_function def re_exchange(_recv) { id_re_exchange(IdKind::Group) }
        module_function def "re_exchangeable?"(_recv) { Ok(RubyValue::Bool(RE_EXCHANGEABLE)) }
        module_function def "sid_available?"(_recv) { Ok(RubyValue::Bool(true)) }
        module_function def switch(_recv, &block) { id_switch(IdKind::Group, block) }
        def self."eid="(_recv, id) { id_grant(IdKind::Group, id) }
    }
}

// ---------------------------------------------------------------------------
// `Process::Sys` / `Process::UID` / `Process::GID` -- the identity surface.
// ---------------------------------------------------------------------------

/// Whether `re_exchange` can swap the real and effective ids here. CRuby
/// answers false wherever `setreuid` is present but flagged obsolete, which
/// is every Darwin -- and there `re_exchange` raises rather than swapping.
const RE_EXCHANGEABLE: bool = !cfg!(target_vendor = "apple");

/// An rlimit value as a Ruby Integer. Linux's `RLIM_INFINITY` is `u64::MAX`,
/// beyond this runtime's `i64` Integer, so the sentinel (and any saved-limit
/// value at or past `i64::MAX`) saturates -- it stays the greatest
/// representable value, which is the only property programs compare against.
/// macOS's sentinel is already `i64::MAX`, so this is the identity there.
fn rlim_value(v: libc::rlim_t) -> RubyValue {
    crate::builtins::integer::int_value(num_bigint::BigInt::from(v))
}

/// A resource by the name `getrlimit` takes for it: `:NOFILE`, `"CORE"`.
fn rlimit_resource(name: &str) -> Option<i64> {
    let resource = match name {
        "AS" => libc::RLIMIT_AS,
        "CORE" => libc::RLIMIT_CORE,
        "CPU" => libc::RLIMIT_CPU,
        "DATA" => libc::RLIMIT_DATA,
        "FSIZE" => libc::RLIMIT_FSIZE,
        "MEMLOCK" => libc::RLIMIT_MEMLOCK,
        "NOFILE" => libc::RLIMIT_NOFILE,
        "NPROC" => libc::RLIMIT_NPROC,
        "RSS" => libc::RLIMIT_RSS,
        "STACK" => libc::RLIMIT_STACK,
        #[cfg(target_os = "linux")]
        "MSGQUEUE" => libc::RLIMIT_MSGQUEUE,
        #[cfg(target_os = "linux")]
        "NICE" => libc::RLIMIT_NICE,
        #[cfg(target_os = "linux")]
        "RTPRIO" => libc::RLIMIT_RTPRIO,
        #[cfg(target_os = "linux")]
        "RTTIME" => libc::RLIMIT_RTTIME,
        #[cfg(target_os = "linux")]
        "SIGPENDING" => libc::RLIMIT_SIGPENDING,
        _ => return None,
    };
    Some(resource as i64)
}

/// `getrlimit`/`setrlimit`'s first argument: a number, or a resource's name
/// as a Symbol or a String.
fn rlimit_arg(v: &RubyValue) -> Result<i64, Signal> {
    let name = match v {
        RubyValue::Int(n) => return Ok(*n),
        RubyValue::Symbol(s) => s.name().to_string(),
        other => match crate::builtins::convert::check_to_str(other)? {
            Some(RubyValue::Str(s)) => s.lock().to_utf8_lossy().into_owned(),
            _ => return int_arg(other),
        },
    };
    rlimit_resource(&name).ok_or_else(|| arg_error!("invalid resource name: {name}"))
}

/// A user id, given as a number or by login name.
fn user_id(v: &RubyValue) -> Result<libc::uid_t, Signal> {
    match crate::builtins::convert::check_to_str(v)? {
        Some(RubyValue::Str(s)) => {
            let name = s.lock().to_utf8_lossy().into_owned();
            passwd_entry(&name, |name| {
                // SAFETY: `name` is NUL-terminated; the entry is static
                // storage read before anything else asks for one.
                unsafe { libc::getpwnam(name.as_ptr()).as_ref().map(|e| e.pw_uid) }
            })
            .ok_or_else(|| arg_error!("can't find user for {name}"))
        }
        _ => Ok(int_arg(v)? as libc::uid_t),
    }
}

/// [`user_id`]'s twin for groups.
fn group_id(v: &RubyValue) -> Result<libc::gid_t, Signal> {
    match crate::builtins::convert::check_to_str(v)? {
        Some(RubyValue::Str(s)) => {
            let name = s.lock().to_utf8_lossy().into_owned();
            passwd_entry(&name, |name| {
                // SAFETY: as in `user_id`.
                unsafe { libc::getgrnam(name.as_ptr()).as_ref().map(|e| e.gr_gid) }
            })
            .ok_or_else(|| arg_error!("can't find group for {name}"))
        }
        _ => Ok(int_arg(v)? as libc::gid_t),
    }
}

/// One lookup in the user or group database. They answer from static storage,
/// so lookups take turns.
fn passwd_entry<T>(name: &str, find: impl FnOnce(&std::ffi::CStr) -> Option<T>) -> Option<T> {
    static TURN: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let name = std::ffi::CString::new(name).ok()?;
    let _turn = TURN.lock();
    find(&name)
}

/// A syscall's `0`/`-1` result as the row's answer: `nil`, or the bare
/// `Errno::*` CRuby's `rb_sys_fail(0)` raises -- the strerror text alone,
/// with no ` @ syscall - path` suffix.
fn sys_result(rc: libc::c_int) -> Result<RubyValue, Signal> {
    if rc == 0 {
        return Ok(RubyValue::Nil);
    }
    Err(sys_fail())
}

/// The current `errno` as its `Errno::*` exception, message-bare.
fn sys_fail() -> Signal {
    let e = std::io::Error::last_os_error();
    match e.raw_os_error().and_then(zeo_abi::errno_class) {
        Some((_, row)) => raise_error(row.name, crate::builtins::exception::strerror(row.errno)),
        None => crate::builtins::system_call_error!("Unknown error"),
    }
}

/// CRuby's `rb_f_notimplement` message for a syscall this platform lacks.
fn unimplemented_syscall(name: &str) -> Signal {
    crate::builtins::not_impl_error!("{name}() function is unimplemented on this machine")
}

fn issetugid_now() -> bool {
    #[cfg(target_vendor = "apple")]
    unsafe {
        libc::issetugid() != 0
    }
    // Linux publishes no `issetugid`, and CRuby therefore defines no such
    // method there. zeo keeps the name and answers the question it asks --
    // whether either id pair was raised at exec.
    #[cfg(not(target_vendor = "apple"))]
    unsafe {
        libc::getuid() != libc::geteuid() || libc::getgid() != libc::getegid()
    }
}

/// A user id argument -- CRuby's `OBJ2UID`: a String is a NAME to look up,
/// and anything else goes through the ordinary Integer conversion (so a
/// Symbol fails with "no implicit conversion of Symbol into Integer").
fn uid_arg(v: &RubyValue) -> Result<libc::uid_t, Signal> {
    if let RubyValue::Str(s) = v {
        let name = s.lock().to_utf8_lossy().into_owned();
        // SAFETY: `getpwnam` answers libc's static passwd storage (or NULL);
        // the one field is copied out before anything can overwrite it.
        let entry = with_cstr(&name, |p| unsafe { libc::getpwnam(p) });
        return match entry {
            Some(pw) if !pw.is_null() => Ok(unsafe { (*pw).pw_uid }),
            _ => Err(arg_error!("can't find user for {name}")),
        };
    }
    id_num(v)
}

/// CRuby's `NUM2UIDT`, which is `rb_num2ulong` -- close to the ordinary
/// index conversion but with the UNSIGNED shapes: `nil` takes the plain
/// `to_int` refusal rather than `rb_num2long`'s lowercase one, and a bignum
/// names 'unsigned long'. A Float truncates and a negative wraps, both of
/// which real callers use (`-1` is the "leave this one alone" id).
fn id_num(v: &RubyValue) -> Result<u32, Signal> {
    let too_big =
        || crate::builtins::range_error!("bignum too big to convert into 'unsigned long'");
    let n = match v {
        RubyValue::Int(i) => *i,
        RubyValue::Float(f) => *f as i64,
        RubyValue::BigInt(_) => return Err(too_big()),
        other => match crate::builtins::convert::to_int(other)? {
            RubyValue::Int(i) => i,
            _ => return Err(too_big()),
        },
    };
    Ok(n as u32)
}

/// The group half of [`uid_arg`], down to the message wording.
fn gid_arg(v: &RubyValue) -> Result<libc::gid_t, Signal> {
    if let RubyValue::Str(s) = v {
        let name = s.lock().to_utf8_lossy().into_owned();
        // SAFETY: as in [`uid_arg`] -- static group storage, one field copied.
        let entry = with_cstr(&name, |p| unsafe { libc::getgrnam(p) });
        return match entry {
            Some(gr) if !gr.is_null() => Ok(unsafe { (*gr).gr_gid }),
            _ => Err(arg_error!("can't find group for {name}")),
        };
    }
    id_num(v)
}

/// Call `f` with `name` as a C string; `None` when the name holds a NUL,
/// which no passwd or group entry can match.
fn with_cstr<T>(name: &str, f: impl FnOnce(*const libc::c_char) -> T) -> Option<T> {
    let c = std::ffi::CString::new(name).ok()?;
    Some(f(c.as_ptr()))
}

/// Which identity family a `Process::UID`/`Process::GID` row works on. The
/// ten names are identical either way; only the syscalls behind them differ.
#[derive(Clone, Copy, PartialEq, Eq)]
enum IdKind {
    User,
    Group,
}

/// CRuby's `SAVED_USER_ID`/`SAVED_GROUP_ID` -- the id `switch` returns to.
/// CRuby seeds them from the effective ids at startup; zeo seeds them on the
/// first read, which differs only for a program that moved its effective id
/// through `Process::Sys` BEFORE ever touching `Process::UID`/`GID`.
static SAVED_IDS: std::sync::LazyLock<[AtomicI64; 2]> = std::sync::LazyLock::new(|| {
    [
        AtomicI64::new(unsafe { libc::geteuid() } as i64),
        AtomicI64::new(unsafe { libc::getegid() } as i64),
    ]
});

impl IdKind {
    fn rid(self) -> u32 {
        match self {
            IdKind::User => unsafe { libc::getuid() },
            IdKind::Group => unsafe { libc::getgid() },
        }
    }

    fn eid(self) -> u32 {
        match self {
            IdKind::User => unsafe { libc::geteuid() },
            IdKind::Group => unsafe { libc::getegid() },
        }
    }

    /// The argument conversion, which is where a name is resolved.
    fn arg(self, v: &RubyValue) -> Result<u32, Signal> {
        match self {
            IdKind::User => uid_arg(v),
            IdKind::Group => gid_arg(v),
        }
    }

    /// Set the effective id alone (`setre*id(-1, id)`, CRuby's
    /// `grant_privilege` on a platform without `setres*id`).
    fn set_effective(self, id: u32) -> libc::c_int {
        match self {
            IdKind::User => unsafe { libc::setreuid(libc::uid_t::MAX, id) },
            IdKind::Group => unsafe { libc::setregid(libc::gid_t::MAX, id) },
        }
    }

    /// Set the real, effective and saved ids together -- what a privileged
    /// process's `change_privilege` uses.
    fn set_all(self, id: u32) -> libc::c_int {
        match self {
            IdKind::User => unsafe { libc::setuid(id) },
            IdKind::Group => unsafe { libc::setgid(id) },
        }
    }

    fn swap(self, rid: u32, eid: u32) -> libc::c_int {
        match self {
            IdKind::User => unsafe { libc::setreuid(rid, eid) },
            IdKind::Group => unsafe { libc::setregid(rid, eid) },
        }
    }

    fn saved(self) -> u32 {
        SAVED_IDS[self as usize].load(Ordering::Relaxed) as u32
    }

    fn set_saved(self, id: u32) {
        SAVED_IDS[self as usize].store(id as i64, Ordering::Relaxed);
    }
}

/// `Process::UID.from_name(name)` -- the id behind a passwd or group name.
/// An Integer passes straight through, which is CRuby's own conversion.
fn id_from_name(kind: IdKind, name: &RubyValue) -> Result<RubyValue, Signal> {
    Ok(RubyValue::Int(kind.arg(name)? as i64))
}

/// `#grant_privilege(id)` / `#eid=(id)` -- raise the EFFECTIVE id only.
/// Answers the argument as written, which is what CRuby returns.
fn id_grant(kind: IdKind, id: &RubyValue) -> Result<RubyValue, Signal> {
    let want = kind.arg(id)?;
    if kind.set_effective(want) < 0 {
        return Err(sys_fail());
    }
    Ok(id.clone())
}

/// `#change_privilege(id)` -- move the real, effective AND saved ids to
/// `id`, so the change cannot be undone. A privileged process gets that from
/// `set*id` alone; an unprivileged one may only re-assert the id it already
/// holds, and CRuby reports anything else as `EPERM`.
fn id_change(kind: IdKind, id: &RubyValue) -> Result<RubyValue, Signal> {
    let want = kind.arg(id)?;
    if kind.eid() == 0 {
        if kind.set_all(want) < 0 {
            return Err(sys_fail());
        }
    } else if want == kind.rid() && kind.saved() == want {
        if kind.set_effective(want) < 0 {
            return Err(sys_fail());
        }
    } else {
        return Err(eperm());
    }
    kind.set_saved(want);
    Ok(id.clone())
}

/// `#re_exchange` -- swap the real and effective ids, leaving the old
/// effective id saved.
fn id_re_exchange(kind: IdKind) -> Result<RubyValue, Signal> {
    if !RE_EXCHANGEABLE {
        return Err(unimplemented_syscall("re_exchange"));
    }
    let (rid, eid) = (kind.rid(), kind.eid());
    if kind.swap(eid, rid) < 0 {
        return Err(sys_fail());
    }
    kind.set_saved(rid);
    Ok(RubyValue::Int(rid as i64))
}

/// `#switch` -- exchange the real and effective ids, or drop back to the
/// saved one. With a block, the exchange is undone when the block ends,
/// however it ends; without one, the previous effective id is answered.
fn id_switch(kind: IdKind, block: Option<RubyValue>) -> Result<RubyValue, Signal> {
    let (rid, eid) = (kind.rid(), kind.eid());
    let (restore, answer) = if rid != eid {
        if kind.set_effective(rid) < 0 {
            return Err(sys_fail());
        }
        (kind.saved(), eid)
    } else if eid != kind.saved() {
        if kind.set_effective(kind.saved()) < 0 {
            return Err(sys_fail());
        }
        (rid, rid)
    } else {
        // Nothing to exchange and nothing saved to fall back to.
        return Err(eperm());
    };
    let Some(RubyValue::Proc(p)) = block else {
        return Ok(RubyValue::Int(answer as i64));
    };
    let out = p.call(&[]);
    kind.set_effective(restore);
    out
}

/// `EPERM` with CRuby's bare message, for the refusals it decides itself
/// rather than reading back from a syscall.
fn eperm() -> Signal {
    raise_error(
        "Errno::EPERM",
        crate::builtins::exception::strerror(libc::EPERM),
    )
}

/// The stored `Process.maxgroups` bound. Defaults to CRuby's `RB_MAX_GROUPS`;
/// the reader clamps it to the runtime `NGROUPS_MAX`.
static PROCESS_MAXGROUPS: AtomicI64 = AtomicI64::new(65536);

/// `daemon(3)`, which is what CRuby calls: a fork, and a new session the child
/// leads. Written out because `libc` no longer binds it on Apple targets.
fn daemonize(nochdir: bool, noclose: bool) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // SAFETY: the parent leaves at once, running no handlers; the child is the
    // one thread that goes on, and `setsid` is a plain call.
    match unsafe { libc::fork() } {
        -1 => return Err(std::io::Error::last_os_error()),
        0 => after_fork_in_child(),
        // SAFETY: `_exit` runs no handlers and touches no memory of ours.
        _ => unsafe { libc::_exit(0) },
    }
    // SAFETY: `setsid` takes nothing and reports failure by its result.
    if unsafe { libc::setsid() } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if !nochdir {
        std::env::set_current_dir("/")?;
    }
    if !noclose
        && let Ok(null) = std::fs::File::options()
            .read(true)
            .write(true)
            .open("/dev/null")
    {
        for fd in 0..3 {
            // SAFETY: `null` is open for the length of the loop.
            unsafe { libc::dup2(null.as_raw_fd(), fd) };
        }
    }
    Ok(())
}

/// What a child has to put right before it runs any Ruby.
fn after_fork_in_child() {
    crate::builtins::signal::after_fork_in_child();
    crate::thread::after_fork_in_child();
    let pid = i64::from(std::process::id());
    crate::globals::global_set(0, "$$", RubyValue::Int(pid));
}

/// `Process.fork` and `Kernel#fork`.
pub(crate) fn fork(block: Option<RubyValue>) -> Result<RubyValue, Signal> {
    let process = RubyValue::Class(zeo_abi::PROCESS_CLASS);
    let pid = crate::dispatch::send_value(&process, crate::Symbol::intern("_fork"), &[], None)?;
    if !matches!(pid, RubyValue::Int(0)) {
        return Ok(pid);
    }
    if let Some(RubyValue::Proc(p)) = block {
        let end = crate::exec::end_program(p.call(&[]));
        crate::builtins::weak::run_finalizers();
        std::process::exit(end.exit_status());
    }
    Ok(RubyValue::Nil)
}

/// Raise the current `errno` as the matching `Errno::*` (via File's mapper, the
/// single place errno -> exception-class lives).
fn errno_fail(syscall: &str) -> crate::Signal {
    crate::builtins::file::raise_errno(&std::io::Error::last_os_error(), syscall, "")
}

/// One `waitpid(2)`, in zeo's terms: `Ok(Some((pid, raw)))` for a reaped child,
/// `Ok(None)` when `WNOHANG` finds no child ready yet (`ret == 0`), and an
/// `Err` otherwise, which with no children left is `Errno::ECHILD`. `EINTR` is
/// where a trap runs, and then the wait goes on. The syscall runs GVL-released so a
/// blocking wait cannot stall sibling threads.
pub(crate) fn raw_waitpid(pid: i64, flags: i64) -> Result<Option<(i64, i32)>, Signal> {
    try_waitpid(pid, flags)?.map_err(|e| crate::builtins::file::raise_bare_errno(&e))
}

/// A child reaped as `(pid, status word)`, or `None` when none was ready.
type Reaped = Option<(i64, i32)>;

/// [`raw_waitpid`] with the system's refusal left as a value. The outer error
/// is an interrupt raising in this thread.
fn try_waitpid(pid: i64, flags: i64) -> Result<std::io::Result<Reaped>, Signal> {
    loop {
        let mut raw: libc::c_int = 0;
        // SAFETY: `raw` outlives the closure; `waitpid` writes it and reads
        // nothing else.
        let ret = crate::gvl::without_gvl(|| unsafe {
            libc::waitpid(pid as libc::pid_t, &mut raw, flags as libc::c_int)
        });
        if ret >= 0 {
            return Ok(Ok((ret > 0).then_some((i64::from(ret), raw))));
        }
        let error = std::io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EINTR) => crate::thread::check_interrupt()?,
            _ => return Ok(Err(error)),
        }
    }
}

/// The current supplementary groups as an Array of Integer -- shared by the
/// `groups` reader and `initgroups`'s answer.
fn current_groups() -> RubyValue {
    // SAFETY: the same size-then-fill protocol as the `groups` reader.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    let mut buf = vec![0 as libc::gid_t; count.max(0) as usize];
    let n = unsafe { libc::getgroups(buf.len() as libc::c_int, buf.as_mut_ptr()) };
    let list = buf
        .iter()
        .take(n.max(0) as usize)
        .map(|g| RubyValue::Int(*g as i64))
        .collect();
    RubyValue::Array(crate::array_new(list))
}

/// What a clock reads: `num / den` seconds, exactly. Going through a Float of
/// seconds first would round a wall-clock nanosecond count to the nearest few
/// hundred.
struct Reading {
    num: i128,
    den: i128,
}

impl Reading {
    fn nanos(sec: i128, nsec: i128) -> Reading {
        Reading {
            num: sec * 1_000_000_000 + nsec,
            den: 1_000_000_000,
        }
    }

    /// `make_clock_result`: in the unit asked for, a Float of seconds unless
    /// one was.
    fn in_unit(&self, unit: Option<&RubyValue>) -> Result<RubyValue, Signal> {
        let whole = |per_sec: i128| {
            crate::builtins::integer::int_value(num_bigint::BigInt::from(
                (self.num * per_sec).div_euclid(self.den),
            ))
        };
        // Both factors reduced first, as CRuby does, so the division rounds
        // once.
        let float = |per_sec: i128| {
            let common = num_integer::gcd(per_sec, self.den);
            RubyValue::Float(
                self.num as f64 * (per_sec / common) as f64 / (self.den / common) as f64,
            )
        };
        let name = match unit {
            None | Some(RubyValue::Nil) => return Ok(float(1)),
            Some(RubyValue::Symbol(s)) => s.name().to_string(),
            Some(other) => other.try_display_string()?,
        };
        Ok(match name.as_str() {
            "float_second" => float(1),
            "float_millisecond" => float(1_000),
            "float_microsecond" => float(1_000_000),
            "second" => whole(1),
            "millisecond" => whole(1_000),
            "microsecond" => whole(1_000_000),
            "nanosecond" => whole(1_000_000_000),
            _ => return Err(arg_error!("unexpected unit: {name}")),
        })
    }
}

/// A clock's time, or its resolution: a `CLOCK_*` number, or a Symbol naming
/// one of the few clocks every platform has or one built on an older call.
/// The Symbol is the portable spelling, because a clock this system lacks is
/// a rescuable `Errno::EINVAL` rather than a missing constant.
fn clock_reading(clock: &RubyValue, resolution: bool) -> Result<Reading, Signal> {
    let failed = |e: &std::io::Error| {
        let call = match resolution {
            true => "clock_getres",
            false => "clock_gettime",
        };
        spawn_error_for(e, &format!("{call}({})", clock.inspect_string()))
    };
    let id = match clock {
        RubyValue::Symbol(s) => match s.name().as_str() {
            "CLOCK_REALTIME" => libc::CLOCK_REALTIME,
            "CLOCK_MONOTONIC" => libc::CLOCK_MONOTONIC,
            "CLOCK_PROCESS_CPUTIME_ID" => libc::CLOCK_PROCESS_CPUTIME_ID,
            "CLOCK_THREAD_CPUTIME_ID" => libc::CLOCK_THREAD_CPUTIME_ID,
            other => {
                return emulated_clock(other, resolution)
                    .ok_or_else(|| failed(&std::io::Error::from_raw_os_error(libc::EINVAL)));
            }
        },
        n => int_arg(n)? as libc::clockid_t,
    };
    // SAFETY: a zeroed timespec is a valid out-param, and the call writes it
    // and nothing else.
    let (rc, ts) = unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        let rc = match resolution {
            true => libc::clock_getres(id, &mut ts),
            false => libc::clock_gettime(id, &mut ts),
        };
        (rc, ts)
    };
    match rc {
        0 => Ok(Reading::nanos(ts.tv_sec.into(), ts.tv_nsec.into())),
        _ => Err(failed(&std::io::Error::last_os_error())),
    }
}

/// The clocks CRuby builds on calls older than `clock_gettime`.
fn emulated_clock(name: &str, resolution: bool) -> Option<Reading> {
    // SAFETY throughout: each call takes a zeroed out-param of its own type,
    // or no pointer at all.
    Some(match (name, resolution) {
        (
            "GETTIMEOFDAY_BASED_CLOCK_REALTIME" | "GETRUSAGE_BASED_CLOCK_PROCESS_CPUTIME_ID",
            true,
        ) => Reading::nanos(0, 1_000),
        ("TIME_BASED_CLOCK_REALTIME", true) => Reading::nanos(1, 0),
        ("GETTIMEOFDAY_BASED_CLOCK_REALTIME", false) => {
            // SAFETY: a zeroed `timeval` is a valid out-param.
            let now = unsafe {
                let mut now: libc::timeval = std::mem::zeroed();
                libc::gettimeofday(&mut now, std::ptr::null_mut());
                now
            };
            Reading::nanos(now.tv_sec.into(), i128::from(now.tv_usec) * 1_000)
        }
        ("TIME_BASED_CLOCK_REALTIME", false) => {
            // SAFETY: a null argument asks `time` for the result alone.
            Reading::nanos(unsafe { libc::time(std::ptr::null_mut()) }.into(), 0)
        }
        ("GETRUSAGE_BASED_CLOCK_PROCESS_CPUTIME_ID", false) => {
            // SAFETY: a zeroed `rusage` is a valid out-param.
            let used = unsafe {
                let mut used: libc::rusage = std::mem::zeroed();
                libc::getrusage(libc::RUSAGE_SELF, &mut used);
                used
            };
            Reading::nanos(
                i128::from(used.ru_utime.tv_sec) + i128::from(used.ru_stime.tv_sec),
                (i128::from(used.ru_utime.tv_usec) + i128::from(used.ru_stime.tv_usec)) * 1_000,
            )
        }
        ("TIMES_BASED_CLOCK_MONOTONIC" | "TIMES_BASED_CLOCK_PROCESS_CPUTIME_ID", _) => {
            // SAFETY: a zeroed `tms` is a valid out-param.
            let (up, used, per_sec) = unsafe {
                let mut used: libc::tms = std::mem::zeroed();
                let up = libc::times(&mut used);
                (up, used, libc::sysconf(libc::_SC_CLK_TCK))
            };
            Reading {
                num: match (resolution, name) {
                    (true, _) => 1,
                    (_, "TIMES_BASED_CLOCK_MONOTONIC") => up.into(),
                    _ => i128::from(used.tms_utime) + i128::from(used.tms_stime),
                },
                den: per_sec.into(),
            }
        }
        ("CLOCK_BASED_CLOCK_PROCESS_CPUTIME_ID", _) => Reading {
            num: match resolution {
                true => 1,
                // `clock(3)` counts the process's CPU time, whatever unit the
                // platform keeps it in.
                false => {
                    // SAFETY: `timespec` is plain integers, for which zero is a value.
                    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
                    // SAFETY: `ts` is a live out-param.
                    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
                    i128::from(ts.tv_sec) * 1_000_000 + i128::from(ts.tv_nsec) / 1000
                }
            },
            // POSIX fixes `CLOCKS_PER_SEC` at a million.
            den: 1_000_000,
        },
        _ => return None,
    })
}

/// Coerce an argument to an `i64` through the `to_int` protocol.
fn int_arg(v: &RubyValue) -> Result<i64, crate::Signal> {
    crate::builtins::convert::to_index(v)
}

// ---------------------------------------------------------------------------
// `Process::Status` -- the object `$?` holds after a `system` or a backtick.
// ---------------------------------------------------------------------------

/// A finished child's wait status. `raw` is the platform `wait()` status word
/// (what `#to_i` answers, and what `ExitStatus` decodes); `pid` is the child
/// that produced it.
pub struct RProcessStatus {
    pid: i64,
    raw: i32,
    /// False for the blank `Process::Status.allocate` answers. Every accessor
    /// still reads the zeros -- ruby's blank reports `to_i` 0 and `pid` 0 --
    /// but `#inspect` names the state, which pid 0 alone cannot distinguish
    /// from a real status word of 0.
    initialized: bool,
}

impl RProcessStatus {
    /// The normal-exit code (`nil` when terminated by a signal instead) --
    /// `ExitStatus` owns the platform bit-layout so we don't re-derive it.
    fn exitstatus(&self) -> Option<i32> {
        std::process::ExitStatus::from_raw(self.raw).code()
    }
    /// The terminating signal number, when the child died from one.
    fn termsig(&self) -> Option<i32> {
        std::process::ExitStatus::from_raw(self.raw).signal()
    }
}

impl RubyObject for RProcessStatus {
    fn class_id(&self) -> ClassId {
        PROCESS_STATUS_CLASS
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_rc(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
    // Immutable once built (a status word never changes), so `freeze` has
    // nothing to guard.
    fn is_frozen(&self) -> bool {
        false
    }
    fn set_frozen(&self) {}
    fn ivar_values(&self) -> Vec<RubyValue> {
        Vec::new()
    }
    fn dup_object(&self, _copy_frozen: bool) -> RObj {
        Arc::new(RProcessStatus {
            pid: self.pid,
            raw: self.raw,
            initialized: self.initialized,
        })
    }
}

pub(crate) fn new_status(pid: i64, raw: i32) -> RubyValue {
    RubyValue::Object(Arc::new(RProcessStatus {
        pid,
        raw,
        initialized: true,
    }))
}

/// `Process::Status.allocate` -- pid 0, status word 0, and NOT initialized.
fn status_allocate() -> RubyValue {
    RubyValue::Object(Arc::new(RProcessStatus {
        pid: 0,
        raw: 0,
        initialized: false,
    }))
}

/// `Process::Status.wait(pid = -1, flags = 0)` -- reap a child and answer its
/// Status. Unlike `Process.wait2` it leaves `$?` alone, which is the whole
/// reason CRuby added it.
fn status_wait(args: &[RubyValue]) -> Result<RubyValue, crate::Signal> {
    let pid = args.first().map(int_arg).transpose()?.unwrap_or(-1);
    let flags = args.get(1).map(int_arg).transpose()?.unwrap_or(0);
    Ok(match try_waitpid(pid, flags)? {
        Ok(Some((reaped, raw))) => new_status(reaped, raw),
        Ok(None) => RubyValue::Nil,
        // No child is not an error here: a status says so with pid -1.
        Err(_) => new_status(-1, 0),
    })
}

/// `Process::Tms`'s member names as Symbols, in `Struct` order.
fn tms_member_symbols() -> RubyValue {
    RubyValue::Array(crate::array_new(
        TMS_MEMBERS
            .iter()
            .map(|n| RubyValue::Symbol(crate::Symbol::intern(n)))
            .collect(),
    ))
}

/// `Process::Tms[a, b, c, d]` -- the `Struct` constructor. Fewer arguments than
/// members leaves the rest nil, and the values are kept AS GIVEN: `Tms[1, 2]`
/// holds Integers, like any Struct, even though `Process.times` fills Floats.
fn tms_construct(args: &[RubyValue]) -> Result<RubyValue, crate::Signal> {
    if args.len() > TMS_MEMBERS.len() {
        return Err(crate::builtins::arg_error!("struct size differs"));
    }
    let mut members = [
        RubyValue::Nil,
        RubyValue::Nil,
        RubyValue::Nil,
        RubyValue::Nil,
    ];
    for (slot, arg) in members.iter_mut().zip(args) {
        *slot = arg.clone();
    }
    Ok(tms_of(members))
}

/// A `Process::Tms` writer: store the value and answer what was assigned.
fn tms_set(recv: &RubyValue, at: usize, v: &RubyValue) -> Result<RubyValue, crate::Signal> {
    recv_tms(recv).members.lock()[at] = v.clone();
    Ok(v.clone())
}

fn recv_status(recv: &RubyValue) -> &RProcessStatus {
    match recv {
        RubyValue::Object(o) => o
            .as_any()
            .downcast_ref::<RProcessStatus>()
            .expect("Process::Status table row dispatched on a non-Status receiver"),
        _ => panic!("Process::Status table row dispatched on a non-Object receiver"),
    }
}

/// The body of `#to_s` (and, wrapped, `#inspect`): CRuby renders a normal exit
/// as `pid N exit C` and a signal death as `pid N signal S`.
fn status_describe(s: &RProcessStatus) -> String {
    if let Some(code) = s.exitstatus() {
        format!("pid {} exit {}", s.pid, code)
    } else if let Some(sig) = s.termsig() {
        format!("pid {} signal {}", s.pid, sig)
    } else {
        format!("pid {}", s.pid)
    }
}

// ---------------------------------------------------------------------------
// `Process::Tms` -- the CPU-times struct `Process.times` answers (utime/stime/
// cutime/cstime, all Float seconds). CRuby makes it an actual Struct; here it
// is a small payload object carrying the four values with matching accessors.
// ---------------------------------------------------------------------------

pub struct RTms {
    /// The four members in `Struct` order. Arbitrary values, not Floats:
    /// `Process.times` fills them with Floats, but `Process::Tms[1, 2, 3, 4]`
    /// keeps the Integers it was given, exactly as any Struct does. Mutable
    /// behind the `Arc` every `RObj` lives in, because a Struct has writers.
    members: parking_lot::Mutex<[RubyValue; 4]>,
}

impl RTms {
    fn get(&self, at: usize) -> RubyValue {
        self.members.lock()[at].clone()
    }
}

/// The `Struct` protocol reaches a member by INDEX through these two -- see
/// `RubyObject::hidden_ivar_get`. Implementing them is the whole of what makes
/// `Process::Tms` a real Struct: `to_a`, `to_h`, `==`, `each`, `[]`, `dig`,
/// `size`, `deconstruct` and `Marshal` all read the slots this way, so none of
/// them has to be written here.
impl RTms {
    fn slot_get(&self, i: usize) -> Option<RubyValue> {
        (i < TMS_MEMBERS.len()).then(|| self.members.lock()[i].clone())
    }
    fn slot_set(&self, i: usize, v: RubyValue) -> bool {
        let ok = i < TMS_MEMBERS.len();
        if ok {
            self.members.lock()[i] = v;
        }
        ok
    }
}

/// `Process::Tms`'s `Struct` member names, in order.
pub(crate) const TMS_MEMBERS: [&str; 4] = ["utime", "stime", "cutime", "cstime"];

impl RubyObject for RTms {
    fn class_id(&self) -> ClassId {
        PROCESS_TMS_CLASS
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_rc(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
    fn is_frozen(&self) -> bool {
        false
    }
    fn set_frozen(&self) {}
    fn ivar_values(&self) -> Vec<RubyValue> {
        Vec::new()
    }
    fn hidden_ivar_get(&self, i: usize) -> Option<RubyValue> {
        self.slot_get(i)
    }
    fn hidden_ivar_set(&self, i: usize, v: RubyValue) -> bool {
        self.slot_set(i, v)
    }
    fn dup_object(&self, _copy_frozen: bool) -> RObj {
        Arc::new(RTms {
            members: parking_lot::Mutex::new(self.members.lock().clone()),
        })
    }
}

fn new_tms(utime: f64, stime: f64, cutime: f64, cstime: f64) -> RubyValue {
    tms_of([utime, stime, cutime, cstime].map(RubyValue::Float))
}

fn tms_of(members: [RubyValue; 4]) -> RubyValue {
    RubyValue::Object(Arc::new(RTms {
        members: parking_lot::Mutex::new(members),
    }))
}

fn recv_tms(recv: &RubyValue) -> &RTms {
    match recv {
        RubyValue::Object(o) => o
            .as_any()
            .downcast_ref::<RTms>()
            .expect("Process::Tms table row dispatched on a non-Tms receiver"),
        _ => panic!("Process::Tms table row dispatched on a non-Object receiver"),
    }
}

// ---------------------------------------------------------------------------
// `$?` -- the last child status, thread-local like CRuby's own special global.
// ---------------------------------------------------------------------------

thread_local! {
    static LAST_CHILD_STATUS: RefCell<RubyValue> = const { RefCell::new(RubyValue::Nil) };
}

/// `$?` -- the `Process::Status` of the last `system`/backtick child, or nil.
pub fn last_child_status() -> RubyValue {
    LAST_CHILD_STATUS.with(|c| c.borrow().clone())
}

pub(crate) fn set_last_child_status(v: RubyValue) {
    LAST_CHILD_STATUS.with(|c| *c.borrow_mut() = v);
}

// ---------------------------------------------------------------------------
// Running a command -- shared by `Kernel#system` and the backtick.
// ---------------------------------------------------------------------------

/// The background reaper `Process.detach` answers: a Thread whose value is the
/// child's `Process::Status` (nil if the pid was already gone). Also what
/// `PTY.spawn`'s block form leaves behind, CRuby's own detach call there.
pub(crate) fn detach_thread(pid: i64) -> RubyValue {
    let reaper = crate::RProc::new(move |_args: &[RubyValue]| {
        match raw_waitpid(pid, 0) {
            Ok(Some((reaped, raw))) => Ok(new_status(reaped, raw)),
            // A pid that is already gone (or never ours) yields nil rather
            // than propagating ECHILD out of the detached thread.
            _ => Ok(RubyValue::Nil),
        }
    });
    let v = crate::thread::thread_new(RubyValue::Proc(reaper), Vec::new());
    if let RubyValue::Thread(t) = &v {
        // CRuby retags the watcher's class and stashes the pid in its
        // thread-local storage (`rb_detach_process`); `Waiter#pid` reads it.
        crate::thread::retag_process_waiter(t);
        crate::thread::thread_local_set(t, crate::Symbol::intern("pid"), RubyValue::Int(pid));
    }
    v
}

/// Start a child without waiting, answering its pid -- the shared engine of
/// `Process.spawn` and `Kernel#spawn` (Open3 calls the latter receiverless).
pub(crate) fn spawn_pid(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    Launch::parse(args, false)?.start().map(RubyValue::Int)
}

/// A launch failure NAMES the program, and in CRuby's BARE shape --
/// `No such file or directory - prog`, with no `@ syscall` at all.
fn spawn_error_for(e: &std::io::Error, program: &str) -> Signal {
    crate::builtins::file::raise_bare_errno_named(e, program)
}

/// How a child failed, in CRuby's two wordings: `exit N` for an ordinary
/// non-zero status, and `SIGNAME (signal N)` for a death by signal.
fn failure_shape(status: &std::process::ExitStatus) -> String {
    match status.signal() {
        Some(sig) => {
            let name = crate::builtins::signal::name_from_signo(sig).unwrap_or_default();
            format!("SIG{name} (signal {sig})")
        }
        None => format!("exit {}", status.code().unwrap_or(-1)),
    }
}

/// `Kernel#system` -- runs the command with this process's streams, sets `$?`,
/// and answers `true` (exit 0), `false` (any other end) or `nil` (it could not
/// be run). `exception: true` turns the last two into raises: a command that
/// could not start keeps its `Errno`, and one that failed is a RuntimeError
/// saying how.
pub fn system(
    _recv: &RubyValue,
    args: &[RubyValue],
    _block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    set_last_child_status(RubyValue::Nil);
    let launch = Launch::parse(args, true)?;
    let raising = launch.exception;
    let command = launch.command_name();
    let pid = match launch.start() {
        Ok(pid) => pid,
        // Only an `Errno` is a command that did not run. A bad redirect or an
        // interrupt is the caller's to see.
        Err(sig) if raising || last_child_status().is_nil() => return Err(sig),
        Err(_) => return Ok(RubyValue::Nil),
    };
    let Some((pid, raw)) = raw_waitpid(pid, 0)? else {
        return Ok(RubyValue::Nil);
    };
    set_last_child_status(new_status(pid, raw));
    let status = std::process::ExitStatus::from_raw(raw);
    if raising && !status.success() {
        return Err(raise_error(
            "RuntimeError",
            format!("Command failed with {}: {command}", failure_shape(&status)),
        ));
    }
    Ok(RubyValue::Bool(status.success()))
}

/// `Kernel#\`` -- runs the command, captures its stdout, sets `$?`, and
/// answers what it wrote. A nonzero exit does not raise; a command that cannot
/// be started raises its `Errno`.
pub fn backquote(
    _recv: &RubyValue,
    args: &[RubyValue],
    _block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    crate::builtins::check_arity(args.len(), 1, Some(1))?;
    let command = crate::builtins::convert::to_str(&args[0])?;
    set_last_child_status(RubyValue::Nil);
    let mut launch = Launch::parse(std::slice::from_ref(&command), false)?;
    let (mut reader, writer) =
        std::io::pipe().map_err(|e| crate::builtins::file::raise_bare_errno_named(&e, "pipe"))?;
    launch.give(1, writer.into());
    let pid = launch.start()?;
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 16 * 1024];
    // One read at a time, so a signal that arrives while the child runs is
    // acted on between them.
    loop {
        use std::io::Read;
        match crate::gvl::without_gvl(|| reader.read(&mut chunk)) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                crate::thread::check_interrupt()?;
            }
            Err(e) => return Err(crate::builtins::file::raise_bare_errno(&e)),
        }
    }
    drop(reader);
    if let Some((pid, raw)) = raw_waitpid(pid, 0)? {
        set_last_child_status(new_status(pid, raw));
    }
    // Tagged with the default external encoding, as CRuby's backtick output is.
    Ok(RubyValue::Str(crate::string_from_bytes(
        out,
        crate::encoding::default_external(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process_module() -> RubyValue {
        RubyValue::Class(zeo_abi::PROCESS_CLASS)
    }

    /// The `ruby_module!`-generated class methods are reachable only through
    /// the dispatch table (their Rust fn names are mangled), so the tests call
    /// them the way real dispatch does -- through `Process`'s registered
    /// class-method `lookup`.
    fn cmethod(name: &str) -> crate::builtins::BuiltinMethodFn {
        let tbl = crate::builtins::registered_table(zeo_abi::PROCESS_CLASS)
            .expect("Process is a registered builtin table")
            .class
            .as_ref()
            .expect("Process has class methods");
        (tbl.lookup)(name).unwrap_or_else(|| panic!("Process.{name} is defined"))
    }

    #[test]
    fn pid_answers_this_process() {
        let got = cmethod("pid")(&process_module(), &[], None).unwrap();
        assert!(matches!(got, RubyValue::Int(p) if p == std::process::id() as i64));
    }

    #[test]
    fn ppid_is_a_positive_integer() {
        let got = cmethod("ppid")(&process_module(), &[], None).unwrap();
        assert!(matches!(got, RubyValue::Int(p) if p > 0));
    }

    /// The monotonic clock advances and never goes backwards -- the one
    /// property the benchmark idiom depends on.
    #[test]
    fn the_monotonic_clock_advances() {
        let m = RubyValue::Int(libc::CLOCK_MONOTONIC as i64);
        let RubyValue::Float(a) =
            cmethod("clock_gettime")(&process_module(), std::slice::from_ref(&m), None).unwrap()
        else {
            panic!("expected a Float")
        };
        std::thread::sleep(std::time::Duration::from_millis(2));
        let RubyValue::Float(b) = cmethod("clock_gettime")(&process_module(), &[m], None).unwrap()
        else {
            panic!("expected a Float")
        };
        assert!(b > a, "monotonic clock went backwards: {a} -> {b}");
    }

    /// The unit argument scales the answer and picks Int vs Float, CRuby's
    /// own contract.
    #[test]
    fn the_unit_argument_scales_and_types_the_answer() {
        let m = RubyValue::Int(libc::CLOCK_MONOTONIC as i64);
        let ms = cmethod("clock_gettime")(
            &process_module(),
            &[
                m.clone(),
                RubyValue::Symbol(crate::Symbol::intern("millisecond")),
            ],
            None,
        )
        .unwrap();
        assert!(matches!(ms, RubyValue::Int(_)));

        let fs = cmethod("clock_gettime")(
            &process_module(),
            &[m, RubyValue::Symbol(crate::Symbol::intern("float_second"))],
            None,
        )
        .unwrap();
        assert!(matches!(fs, RubyValue::Float(_)));
    }

    /// An unknown unit raises rather than silently answering seconds.
    #[test]
    fn an_unknown_unit_raises() {
        let r = std::panic::catch_unwind(|| {
            cmethod("clock_gettime")(
                &process_module(),
                &[
                    RubyValue::Int(libc::CLOCK_MONOTONIC as i64),
                    RubyValue::Symbol(crate::Symbol::intern("fortnights")),
                ],
                None,
            )
        });
        // Registry-less, `raise_error` surfaces as a panic.
        assert!(r.is_err());
    }

    #[test]
    fn lookup_finds_the_process_names() {
        let tbl = crate::builtins::registered_table(zeo_abi::PROCESS_CLASS)
            .unwrap()
            .class
            .as_ref()
            .unwrap();
        assert!((tbl.lookup)("pid").is_some());
        assert!((tbl.lookup)("clock_gettime").is_some());
        assert!((tbl.lookup)("wait").is_some());
        assert!((tbl.lookup)("nope").is_none());
    }

    /// Reach a NESTED class's (`Process::Status`/`Process::Tms`) instance method
    /// through its own registered instance table -- the same dispatch path real
    /// code takes, and proof the nested `ruby_class!` blocks register at all.
    fn imethod(id: ClassId, name: &str) -> crate::builtins::BuiltinMethodFn {
        let tbl = crate::builtins::registered_table(id)
            .unwrap_or_else(|| panic!("class {id:?} is registered"))
            .instance
            .as_ref()
            .expect("class has instance methods");
        (tbl.lookup)(name).unwrap_or_else(|| panic!("#{name} is defined"))
    }

    fn call(
        f: crate::builtins::BuiltinMethodFn,
        recv: &RubyValue,
        args: &[RubyValue],
    ) -> RubyValue {
        f(recv, args, None).expect("method should not raise")
    }

    // `RubyValue` has no Rust `PartialEq` (equality is dispatched), so the tests
    // project each result to a primitive to assert on.
    fn int(v: &RubyValue) -> i64 {
        match v {
            RubyValue::Int(i) => *i,
            other => panic!("expected an Integer, got {}", other.inspect_string()),
        }
    }
    fn float(v: &RubyValue) -> f64 {
        match v {
            RubyValue::Float(f) => *f,
            other => panic!("expected a Float, got {}", other.inspect_string()),
        }
    }
    fn boolean(v: &RubyValue) -> bool {
        match v {
            RubyValue::Bool(b) => *b,
            other => panic!("expected a Boolean, got {}", other.inspect_string()),
        }
    }
    fn text(v: &RubyValue) -> String {
        match v {
            RubyValue::Str(s) => s.lock().to_utf8_lossy().into_owned(),
            other => panic!("expected a String, got {}", other.inspect_string()),
        }
    }

    // -- Process::Status (nested class) -------------------------------------

    /// A normal exit: `raw = code << 8` on every Unix, so `WEXITSTATUS` reads
    /// the code back and `WIFSIGNALED` is false.
    #[test]
    fn status_reads_a_normal_exit() {
        let s = new_status(4242, 7 << 8);
        assert_eq!(
            int(&call(imethod(PROCESS_STATUS_CLASS, "exitstatus"), &s, &[])),
            7
        );
        assert!(!boolean(&call(
            imethod(PROCESS_STATUS_CLASS, "success?"),
            &s,
            &[]
        )));
        assert!(boolean(&call(
            imethod(PROCESS_STATUS_CLASS, "exited?"),
            &s,
            &[]
        )));
        assert!(!boolean(&call(
            imethod(PROCESS_STATUS_CLASS, "signaled?"),
            &s,
            &[]
        )));
        assert!(call(imethod(PROCESS_STATUS_CLASS, "termsig"), &s, &[]).is_nil());
        assert!(!boolean(&call(
            imethod(PROCESS_STATUS_CLASS, "stopped?"),
            &s,
            &[]
        )));
        assert_eq!(
            int(&call(imethod(PROCESS_STATUS_CLASS, "pid"), &s, &[])),
            4242
        );
        assert_eq!(
            int(&call(imethod(PROCESS_STATUS_CLASS, "to_i"), &s, &[])),
            (7 << 8) as i64
        );
        assert_eq!(
            text(&call(imethod(PROCESS_STATUS_CLASS, "to_s"), &s, &[])),
            "pid 4242 exit 7"
        );
    }

    /// Exit code 0 is the only `success? == true` case.
    #[test]
    fn status_zero_exit_is_the_only_success() {
        let ok = new_status(1, 0);
        assert_eq!(
            int(&call(imethod(PROCESS_STATUS_CLASS, "exitstatus"), &ok, &[])),
            0
        );
        assert!(boolean(&call(
            imethod(PROCESS_STATUS_CLASS, "success?"),
            &ok,
            &[]
        )));
    }

    /// A signal death: `raw = signo`, so `exitstatus`/`success?` are nil (the
    /// three-valued answer) and `termsig` carries the number.
    #[test]
    fn status_reads_a_signal_death() {
        let s = new_status(5, 9); // SIGKILL
        assert!(call(imethod(PROCESS_STATUS_CLASS, "exitstatus"), &s, &[]).is_nil());
        assert!(call(imethod(PROCESS_STATUS_CLASS, "success?"), &s, &[]).is_nil());
        assert!(boolean(&call(
            imethod(PROCESS_STATUS_CLASS, "signaled?"),
            &s,
            &[]
        )));
        assert_eq!(
            int(&call(imethod(PROCESS_STATUS_CLASS, "termsig"), &s, &[])),
            9
        );
        assert!(!boolean(&call(
            imethod(PROCESS_STATUS_CLASS, "exited?"),
            &s,
            &[]
        )));
    }

    /// `$? == int` and `$? == other_status` both compare the raw status word.
    #[test]
    fn status_equality_compares_the_raw_word() {
        let s = new_status(1, 7 << 8);
        let eq = imethod(PROCESS_STATUS_CLASS, "==");
        assert!(boolean(&call(eq, &s, &[RubyValue::Int((7 << 8) as i64)])));
        assert!(!boolean(&call(eq, &s, &[RubyValue::Int(0)])));
        // A different pid but the same raw word still compares equal.
        assert!(boolean(&call(eq, &s, &[new_status(999, 7 << 8)])));
        assert!(!boolean(&call(eq, &s, &[RubyValue::Nil])));
    }

    // -- Process::Tms (nested class) ----------------------------------------

    #[test]
    fn tms_exposes_the_four_cpu_times() {
        let t = new_tms(1.0, 2.0, 3.0, 4.0);
        assert_eq!(
            float(&call(imethod(PROCESS_TMS_CLASS, "utime"), &t, &[])),
            1.0
        );
        assert_eq!(
            float(&call(imethod(PROCESS_TMS_CLASS, "stime"), &t, &[])),
            2.0
        );
        assert_eq!(
            float(&call(imethod(PROCESS_TMS_CLASS, "cutime"), &t, &[])),
            3.0
        );
        assert_eq!(
            float(&call(imethod(PROCESS_TMS_CLASS, "cstime"), &t, &[])),
            4.0
        );
        // A writer round-trips, which is what makes it a mutable Struct.
        call(
            imethod(PROCESS_TMS_CLASS, "stime="),
            &t,
            &[RubyValue::Float(9.0)],
        );
        assert_eq!(
            float(&call(imethod(PROCESS_TMS_CLASS, "stime"), &t, &[])),
            9.0
        );
    }

    /// The two hooks the INHERITED struct protocol (`to_a`, `to_h`, `==`,
    /// `each`, `[]`, `dig`, `deconstruct`, `Marshal`) reads a member by. None
    /// of those rows lives on `Process::Tms` -- they are `Struct`'s,
    /// and reaching them needs a class registry, so the goldens cover them and
    /// this covers the bridge.
    #[test]
    fn tms_members_are_hidden_slots_in_order() {
        let RubyValue::Object(o) = new_tms(1.0, 2.0, 3.0, 4.0) else {
            panic!("Tms is an object")
        };
        assert_eq!(float(&o.hidden_ivar_get(0).unwrap()), 1.0);
        assert_eq!(float(&o.hidden_ivar_get(3).unwrap()), 4.0);
        assert!(o.hidden_ivar_get(TMS_MEMBERS.len()).is_none());
        assert!(o.hidden_ivar_set(1, RubyValue::Float(9.0)));
        assert_eq!(float(&o.hidden_ivar_get(1).unwrap()), 9.0);
        assert!(!o.hidden_ivar_set(TMS_MEMBERS.len(), RubyValue::Nil));
    }

    /// `Process.times` answers a live `Process::Tms` whose accessors work.
    #[test]
    fn times_answers_a_tms_struct() {
        let t = call(cmethod("times"), &process_module(), &[]);
        assert!(matches!(&t, RubyValue::Object(o) if o.class_id() == PROCESS_TMS_CLASS));
        assert!(matches!(
            call(imethod(PROCESS_TMS_CLASS, "utime"), &t, &[]),
            RubyValue::Float(_)
        ));
    }

    // -- resource limits / groups / pgrp ------------------------------------

    /// `getrlimit` answers a `[soft, hard]` Integer pair with `soft <= hard`
    /// (RLIM_INFINITY comparing greater than any finite soft limit).
    #[test]
    fn getrlimit_answers_a_soft_hard_pair() {
        let lim = call(
            cmethod("getrlimit"),
            &process_module(),
            &[RubyValue::Int(libc::RLIMIT_NOFILE as i64)],
        );
        let RubyValue::Array(a) = lim else {
            panic!("getrlimit is an Array")
        };
        let a = a.lock();
        assert_eq!(a.len(), 2);
        let (soft, hard) = (int(&a[0]), int(&a[1]));
        assert!(soft <= hard, "soft {soft} should not exceed hard {hard}");
    }

    /// `maxgroups=` stores the request but the reader clamps it to the OS
    /// `NGROUPS_MAX`, so a huge write never reads back larger than the ceiling,
    /// and a small write round-trips.
    #[test]
    fn maxgroups_write_is_clamped_on_read() {
        let ceiling = unsafe { libc::sysconf(libc::_SC_NGROUPS_MAX) };
        call(
            cmethod("maxgroups="),
            &process_module(),
            &[RubyValue::Int(1_000_000)],
        );
        let capped = int(&call(cmethod("maxgroups"), &process_module(), &[]));
        assert!(
            capped > 0 && capped <= ceiling,
            "{capped} should be within (0, {ceiling}]"
        );

        call(
            cmethod("maxgroups="),
            &process_module(),
            &[RubyValue::Int(8)],
        );
        assert_eq!(int(&call(cmethod("maxgroups"), &process_module(), &[])), 8);
    }

    /// `getpgrp`/`getpgid(0)` agree and are positive.
    #[test]
    fn process_group_queries_agree() {
        let pgrp = int(&call(cmethod("getpgrp"), &process_module(), &[]));
        let pgid = int(&call(
            cmethod("getpgid"),
            &process_module(),
            &[RubyValue::Int(0)],
        ));
        assert_eq!(pgrp, pgid);
        assert!(pgrp > 0);
    }

    // -- constants ----------------------------------------------------------

    /// The `install_constants` thunk seeds every declared `Process::*` constant
    /// under `PROCESS_CLASS` with the OS's own value.
    #[test]
    fn constants_install_with_the_os_values() {
        let install = crate::builtins::registered_table(zeo_abi::PROCESS_CLASS)
            .unwrap()
            .install_constants
            .expect("Process seeds constants");
        install();
        let owner = zeo_abi::PROCESS_CLASS.0;
        let get = |n: &str| crate::constants::const_get(owner, n).expect("constant seeded");
        assert_eq!(int(&get("WNOHANG")), libc::WNOHANG as i64);
        assert_eq!(int(&get("RLIMIT_NOFILE")), libc::RLIMIT_NOFILE as i64);
        assert_eq!(int(&get("CLOCK_MONOTONIC")), libc::CLOCK_MONOTONIC as i64);
        assert_eq!(int(&get("PRIO_PROCESS")), libc::PRIO_PROCESS as i64);
    }

    // -- surface completeness -----------------------------------------------

    /// Every method this batch series added is present on the class-method
    /// table (a regression guard against a `def` being dropped in a refactor),
    /// and the nested classes register under their own ids.
    #[test]
    fn the_class_method_surface_is_complete() {
        let names = crate::builtins::registered_table(zeo_abi::PROCESS_CLASS)
            .unwrap()
            .class
            .as_ref()
            .unwrap()
            .names;
        let present: std::collections::HashSet<&str> = names().iter().copied().collect();
        for expected in [
            "pid",
            "fork",
            "_fork",
            "kill",
            "ppid",
            "exit",
            "exit!",
            "abort",
            "wait",
            "waitpid",
            "wait2",
            "waitpid2",
            "waitall",
            "detach",
            "last_status",
            "getpgid",
            "setpgid",
            "getrlimit",
            "setrlimit",
            "maxgroups",
            "maxgroups=",
            "setproctitle",
            "warmup",
            "daemon",
            "getpriority",
            "setpriority",
            "clock_gettime",
            "clock_getres",
            "times",
            "spawn",
            "exec",
        ] {
            assert!(
                present.contains(expected),
                "Process.{expected} missing from the surface"
            );
        }
        // The nested classes are registered as their own tables.
        assert!(crate::builtins::registered_table(PROCESS_STATUS_CLASS).is_some());
        assert!(crate::builtins::registered_table(PROCESS_TMS_CLASS).is_some());
    }
}
