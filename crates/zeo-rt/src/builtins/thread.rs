//! `Thread`'s Path-2 (runtime `send`) rows -- for a dynamically-typed Thread
//! receiver (a thread stored in an Array/Hash/ivar, or `threads.each { |t|
//! t.join }` where `t` is `Poly`). The static Path-1 codegen arm emits
//! `thread_outcome` directly and never reaches here; these rows mirror it,
//! so both paths agree on join/value semantics. The reflection/state rows
//! (name/status/`[]`/thread-variables) live only here.
//!
//! Two rows report less than CRuby's:
//!
//! - `#priority=` records the number and nothing acts on it. CRuby's is
//!   advisory on the same platforms.
//! - `#set_trace_func`/`#add_trace_func` accept `nil` (there is no hook to
//!   clear) and REFUSE a Proc, rather than accepting one that would silently
//!   never fire -- the rule `TracePoint.new` already follows for the events
//!   zeo cannot raise.

use crate::builtins::type_error;
use crate::dispatch::raise_error;
use crate::thread::{
    self, RThread, Timing, thread_alive, thread_kill, thread_list, thread_outcome, thread_raise,
    thread_status,
};
use crate::value::RubyValue;
use crate::{Signal, Symbol};
use std::time::{Duration, Instant};
use zeo_macros::ruby_class;

/// A Symbol/String storage-key argument as a `Symbol`.
fn key_sym(v: &RubyValue) -> Result<Symbol, Signal> {
    match v {
        RubyValue::Symbol(s) => Ok(*s),
        RubyValue::Str(s) => Ok(Symbol::intern(&s.lock().to_utf8_lossy())),
        other => match crate::builtins::convert::check_to_str(other)? {
            Some(RubyValue::Str(s)) => Ok(Symbol::intern(&s.lock().to_utf8_lossy())),
            _ => Err(type_error!(
                "{} is not a symbol nor a string",
                other.try_inspect_string()?
            )),
        },
    }
}

/// `#backtrace`'s `(level = 0, length = nil)` or `(range)` over `total`
/// frames. `None` is ruby's nil for a start past the end.
fn trace_window(args: &[RubyValue], total: usize) -> Result<Option<(usize, usize)>, Signal> {
    let args = match args {
        [level, RubyValue::Nil] => std::slice::from_ref(level),
        args => args,
    };
    let natural = |v: &RubyValue, what: &str| {
        let n = crate::builtins::convert::to_index(v)?;
        usize::try_from(n).map_err(|_| crate::builtins::arg_error!("negative {what} ({n})"))
    };
    let (start, length) = match args {
        [] => (0, total),
        [RubyValue::Range(range)] => {
            let (first, last, exclusive) = range.parts();
            let end = |v: &RubyValue| -> Result<i64, Signal> {
                let n = crate::builtins::convert::to_index(v)?;
                Ok(if n < 0 { n + total as i64 } else { n })
            };
            let start = match first {
                Some(v) if !v.is_nil() => end(v)?,
                _ => 0,
            };
            let stop = match last {
                Some(v) if !v.is_nil() => end(v)? + i64::from(!exclusive),
                _ => total as i64,
            };
            let Ok(start) = usize::try_from(start) else {
                return Ok(None);
            };
            (
                start,
                usize::try_from(stop).unwrap_or(0).saturating_sub(start),
            )
        }
        [level] => (natural(level, "level")?, total),
        [level, length, ..] => (natural(level, "level")?, natural(length, "size")?),
    };
    Ok((start <= total).then(|| (start, length.min(total - start))))
}

/// `seconds` from now. `None` is a point too far off to name, which a wait
/// treats as never.
fn deadline_in(seconds: f64) -> Option<Instant> {
    let left = Duration::try_from_secs_f64(seconds.max(0.0)).ok()?;
    Instant::now().checked_add(left)
}

/// A duration as `Kernel#sleep`, `Mutex#sleep` and `ConditionVariable#wait`
/// take it (CRuby's `rb_time_interval`): a number, or anything `divmod` can
/// split into whole seconds and a fraction.
pub(crate) fn time_interval(v: &RubyValue) -> Result<Option<Instant>, Signal> {
    let refused = || {
        type_error!(
            "can't convert {} into time interval",
            crate::builtins::convert_name_of(v)
        )
    };
    let seconds = match v {
        RubyValue::Int(_) | RubyValue::BigInt(_) | RubyValue::Float(_) | RubyValue::Rational(_) => {
            crate::builtins::numeric::num_to_f64_unchecked(v)
        }
        _ => {
            let divmod = Symbol::intern("divmod");
            if !crate::dispatch::responds_to_value(v, divmod, true) {
                return Err(refused());
            }
            let parts = crate::dispatch::send_value(v, divmod, &[RubyValue::Int(1)], None)?;
            let RubyValue::Array(parts) = parts else {
                return Err(refused());
            };
            let parts = parts.lock().to_vec();
            let [whole, fraction] = parts.as_slice() else {
                return Err(refused());
            };
            let number = |v: &RubyValue| match v {
                RubyValue::Int(_)
                | RubyValue::BigInt(_)
                | RubyValue::Float(_)
                | RubyValue::Rational(_) => Ok(crate::builtins::numeric::num_to_f64_unchecked(v)),
                _ => Err(refused()),
            };
            number(whole)? + number(fraction)?
        }
    };
    // A NEGATIVE number is an ArgumentError about the interval, not a
    // TypeError about the type: the value converted fine, it is just out of
    // range.
    if seconds < 0.0 {
        return Err(crate::builtins::arg_error!(
            "time interval must not be negative"
        ));
    }
    Ok(deadline_in(seconds))
}

/// A timeout as `Thread#join` and `Queue#pop` take it, which is plain
/// `rb_num2dbl`: a value already past polls once, and an object may answer
/// `to_f`.
pub(crate) fn float_seconds(v: &RubyValue) -> Result<Option<Instant>, Signal> {
    match v {
        RubyValue::Int(_) | RubyValue::BigInt(_) | RubyValue::Float(_) | RubyValue::Rational(_) => {
            Ok(deadline_in(crate::builtins::numeric::num_to_f64_unchecked(
                v,
            )))
        }
        RubyValue::Str(_) | RubyValue::Symbol(_) | RubyValue::Nil | RubyValue::Bool(_) => {
            Err(crate::builtins::no_implicit(v, "Float"))
        }
        other => match crate::builtins::convert::check_convert(other, "Float", "to_f")? {
            Some(seconds) => float_seconds(&seconds),
            None => Err(type_error!(
                "can't convert {} into Float",
                crate::builtins::convert_name_of(other)
            )),
        },
    }
}

/// `Thread.handle_interrupt`'s mask: exception classes to timings.
fn interrupt_mask(mask: &RubyValue) -> Result<Vec<(RubyValue, Timing)>, Signal> {
    let pairs = crate::collections::hash_pairs(&crate::builtins::convert::to_rhash(mask)?);
    pairs
        .into_iter()
        .map(|(class, timing)| {
            let named = match &timing {
                RubyValue::Symbol(s) => match s.name().as_ref() {
                    "immediate" => Some(Timing::Immediate),
                    "on_blocking" => Some(Timing::OnBlocking),
                    "never" => Some(Timing::Never),
                    _ => None,
                },
                _ => None,
            };
            named
                .map(|timing| (class, timing))
                .ok_or_else(|| crate::builtins::arg_error!("unknown mask signature"))
        })
        .collect()
}

/// `pending_interrupt?`'s optional class argument.
fn interrupt_class(error: Option<&RubyValue>) -> Result<Option<zeo_abi::ClassId>, Signal> {
    match error {
        None => Ok(None),
        Some(RubyValue::Class(c)) => Ok(Some(*c)),
        Some(_) => Err(type_error!("class or module required for rescue clause")),
    }
}

/// The calling thread's own handle -- what the `Thread.exit`/`.stop`/
/// `.pending_interrupt?` class rows operate on.
fn current() -> RThread {
    thread::thread_current().as_thread_unchecked()
}

/// `#set_trace_func`/`#add_trace_func`: `nil` clears a hook that was never
/// installed, so it succeeds; anything else would be accepted and then never
/// called, so it is refused instead.
fn no_trace_func(arg: &RubyValue) -> Result<RubyValue, Signal> {
    if matches!(arg, RubyValue::Nil) {
        return Ok(RubyValue::Nil);
    }
    Err(crate::builtins::not_impl_error!(
        "Thread#set_trace_func is not supported; use TracePoint"
    ))
}

ruby_class! {
    Thread = zeo_abi::THREAD_CLASS < zeo_abi::OBJECT_CLASS;

    receiver t = crate::RubyValue::Thread;

    // `Thread.new(*args) { |*params| }`. Codegen intercepts the literal
    // `Thread.new` form; this row serves the rest. A subclass's `initialize`
    // runs, and is what starts the thread by reaching `super`.
    def self."new"(recv, *args, &block) {
        let class = match recv {
            RubyValue::Class(c) => *c,
            _ => zeo_abi::THREAD_CLASS,
        };
        let made = thread::thread_allocate(class);
        let value = RubyValue::Thread(made.clone());
        crate::dispatch::send_value(
            &value,
            crate::symbol::wk::initialize(),
            args,
            block,
        )?;
        if !thread::thread_started(&made) {
            return Err(crate::builtins::thread_error!(
                "uninitialized thread - check '{}#initialize'",
                crate::dispatch::class_name(class).unwrap_or_default()
            ));
        }
        Ok(value)
    }
    // The two that start the block without asking `initialize`.
    def self."start" | "fork"(recv, *args, &block) {
        let Some(block) = block else {
            return Err(crate::builtins::arg_error!("tried to create Proc object without a block"));
        };
        let class = match recv {
            RubyValue::Class(c) => *c,
            _ => zeo_abi::THREAD_CLASS,
        };
        let made = thread::thread_allocate(class);
        thread::thread_start(&made, block.clone(), args.to_vec());
        Ok(RubyValue::Thread(made))
    }

    def self."current"(_recv) {
        Ok(thread::thread_current())
    }
    def self."main"(_recv) {
        Ok(thread::thread_main())
    }
    def self."pass"(_recv) {
        Ok(thread::thread_pass())
    }
    // `Thread.list` -- main plus every still-running spawned thread, from the
    // process-wide live registry (finished/joined threads are pruned out).
    def self."list"(_recv) {
        Ok(RubyValue::Array(crate::array_new(thread_list())))
    }
    // `Thread.kill(thr)` and `Thread.exit` -- the class spellings of `#kill`,
    // aimed at a named thread and at the caller.
    def self."kill"(_recv, target) {
        let RubyValue::Thread(target) = target else {
            return Err(type_error!(
                "wrong argument type {} (expected VM/thread)",
                crate::builtins::check_type_name(target)
            ));
        };
        thread_kill(target)?;
        Ok(RubyValue::Thread(target.clone()))
    }
    def self."exit"(_recv) {
        let me = current();
        thread_kill(&me)?;
        Ok(RubyValue::Thread(me))
    }
    // `Thread.stop` -- park the caller until another thread wakes it. The park
    // is the same interruptible sleep `Kernel#sleep` uses, so `#kill`/`#raise`
    // still reach a stopped thread.
    def self."stop"(_recv) {
        thread::thread_stop_current()
    }

    // `Thread.report_on_exception` -- the process-wide default a new thread
    // copies at spawn; setting it false silences the at-termination stderr
    // report for threads spawned AFTERWARDS (already-running ones keep the
    // value they were born with, as in CRuby).
    def self."report_on_exception"(_recv) {
        Ok(RubyValue::Bool(thread::report_on_exception_default()))
    }
    def self."report_on_exception="(_recv, on) {
        thread::set_report_on_exception_default(on.truthy());
        Ok(on.clone())
    }
    def self."abort_on_exception"(_recv) {
        Ok(RubyValue::Bool(thread::abort_on_exception_default()))
    }
    def self."abort_on_exception="(_recv, on) {
        thread::set_abort_on_exception_default(on.truthy());
        Ok(on.clone())
    }
    def self."ignore_deadlock"(_recv) {
        Ok(RubyValue::Bool(thread::ignore_deadlock()))
    }
    def self."ignore_deadlock="(_recv, on) {
        thread::set_ignore_deadlock(on.truthy());
        Ok(on.clone())
    }
    def self."pending_interrupt?" cfunc (_recv, error?) {
        let class = interrupt_class(error)?;
        Ok(RubyValue::Bool(thread::thread_pending_interrupt(&current(), class)))
    }
    // `Thread.each_caller_location { |loc| }` -- the caller's frames as
    // `Thread::Backtrace::Location` objects, yielded rather than collected.
    def self."each_caller_location" cfunc (_recv, _level?, _length?, &block) {
        let Some(block) = block else {
            return Err(crate::builtins::local_jump_error!("no block given"));
        };
        let block = block.as_proc_unchecked();
        for (f, l, m) in crate::frames::caller_frames(1) {
            block.call(&[crate::builtins::backtrace_location::location_new(f, l, m)])?;
        }
        Ok(RubyValue::Nil)
    }

    // `Thread.handle_interrupt(ExceptionClass => :immediate/:on_blocking/
    // :never) { ... }` -- when a `Thread#raise`/`#kill` aimed at this thread
    // may land while the block runs.
    def self."handle_interrupt"(_recv, mask, &block) {
        let Some(b) = block else {
            return Err(crate::builtins::arg_error!("block is needed."));
        };
        let mask = interrupt_mask(mask)?;
        thread::with_interrupt_mask(mask, || b.as_proc_unchecked().call(&[]))
    }

    // `Thread#join(limit = nil)` -- block until the thread finishes,
    // re-raising a stored exception in the caller, then answer the thread
    // itself. With a limit, answer nil if it expires first.
    def "join" cfunc (recv, limit?) {
        // A non-positive limit polls once and answers, ruby's own reading of
        // a timeout already past.
        let limit = match limit {
            None | Some(RubyValue::Nil) => None,
            Some(v) => float_seconds(v)?,
        };
        match crate::thread::thread_join(t, limit)? {
            true => Ok(recv.clone()),
            false => Ok(RubyValue::Nil),
        }
    }
    // `Thread#value` -- join, then answer the BLOCK's result (vs `join`'s thread).
    def "value"(_recv) {
        // The wait is a join's, which signals and `#raise` can interrupt.
        crate::thread::thread_join(t, None)?;
        thread_outcome(t)
    }
    // `Thread#alive?` -- true until the thread has finished (a non-joining peek).
    private def "initialize" cfunc (_recv, *args, &block) {
        let Some(block) = block else {
            return Err(crate::builtins::thread_error!("must be called with a block"));
        };
        if thread::thread_start(t, block.clone(), args.to_vec()) {
            return Ok(RubyValue::Nil);
        }
        // With the ORIGINAL spawn site appended when one is recorded.
        let msg = match crate::thread::thread_origin(t) {
            Some(loc) => format!("already initialized thread - {loc}"),
            None => "already initialized thread".to_string(),
        };
        Err(crate::builtins::thread_error!("{}", msg))
    }
    def "alive?"(_recv) {
        Ok(RubyValue::Bool(thread_alive(t)))
    }
    def "status"(_recv) {
        Ok(thread_status(t))
    }
    def "inspect" | "to_s"(_recv) {
        let text = thread::thread_inspect(t).into_bytes();
        Ok(RubyValue::Str(crate::string_from_bytes(text, crate::encoding::ASCII_8BIT)))
    }
    def "name"(_recv) {
        Ok(thread::thread_name(t))
    }
    def "name="(_recv, name) {
        let text = match name {
            RubyValue::Nil => None,
            other => Some(
                crate::builtins::convert::to_rstr(other)?
                    .lock()
                    .to_utf8_lossy()
                    .into_owned(),
            ),
        };
        if text.as_ref().is_some_and(|name| name.contains('\0')) {
            return Err(crate::builtins::arg_error!("string contains null byte"));
        }
        thread::thread_set_name(t, text);
        Ok(name.clone())
    }
    def "group"(_recv) {
        Ok(thread::thread_group(t).unwrap_or(RubyValue::Nil))
    }
    def "report_on_exception"(_recv) {
        Ok(RubyValue::Bool(thread::thread_report_on_exception(t)))
    }
    def "report_on_exception="(_recv, on) {
        thread::thread_set_report_on_exception(t, on.truthy());
        Ok(on.clone())
    }
    def "abort_on_exception"(_recv) {
        Ok(RubyValue::Bool(thread::thread_abort_on_exception(t)))
    }
    def "abort_on_exception="(_recv, on) {
        thread::thread_set_abort_on_exception(t, on.truthy());
        Ok(on.clone())
    }

    def "[]"(_recv, key) {
        Ok(thread::thread_local_get(t, key_sym(key)?))
    }
    def "[]="(_recv, key, value) {
        if t.is_frozen() {
            return Err(crate::builtins::frozen_error!("can't modify frozen thread locals"));
        }
        thread::thread_local_set(t, key_sym(key)?, value.clone());
        Ok(value.clone())
    }
    def "key?"(_recv, key) {
        Ok(RubyValue::Bool(thread::thread_local_key(t, key_sym(key)?)))
    }
    def "keys"(_recv) {
        Ok(RubyValue::Array(crate::array_new(thread::thread_local_keys(t))))
    }
    // `Thread#fetch(key, default = nil)` -- the `#[]` read with CRuby's
    // three-way miss: the block, then the default, then a KeyError.
    def "fetch" cfunc (_recv, key, default?, &block) {
        if block.is_some() && default.is_some() {
            crate::builtins::warning::rb_warn("block supersedes default value argument");
        }
        let sym = key_sym(key)?;
        if let Some(v) = thread::thread_local_fetch(t, sym) {
            return Ok(v);
        }
        if let Some(b) = block {
            return b.as_proc_unchecked().call(std::slice::from_ref(key));
        }
        match default {
            Some(v) => Ok(v.clone()),
            None => Err(raise_error(
                "KeyError",
                format!("key not found: {}", key.inspect_string()),
            )),
        }
    }
    def "thread_variable_get"(_recv, key) {
        Ok(thread::thread_variable_get(t, key_sym(key)?))
    }
    def "thread_variable_set"(_recv, key, value) {
        if t.is_frozen() {
            return Err(crate::builtins::frozen_error!("can't modify frozen thread locals"));
        }
        thread::thread_variable_set(t, key_sym(key)?, value.clone());
        Ok(value.clone())
    }
    def "thread_variable?"(_recv, key) {
        Ok(RubyValue::Bool(thread::thread_variable_key(t, key_sym(key)?)))
    }
    def "thread_variables"(_recv) {
        Ok(RubyValue::Array(crate::array_new(thread::thread_variable_keys(t))))
    }

    // `Thread#kill`/`#exit`/`#terminate` -- request termination, running the
    // thread's `ensure` blocks; answers the thread itself.
    def "kill" | "exit" | "terminate" (recv) {
        thread_kill(t)?;
        Ok(recv.clone())
    }
    // `Thread#raise(exc = RuntimeError, message, backtrace, cause:)` -- raise
    // in the thread, where its next `rescue` can catch it.
    def "raise"(_recv, *args) {
        if thread_alive(t) {
            thread_raise(t, crate::builtins::exception::exception_setup(args)?)?;
        }
        Ok(RubyValue::Nil)
    }
    // `Thread#wakeup` -- end the target's `sleep` or `Thread.stop`; `#run` also
    // gives up the caller's quantum so the woken thread can make progress.
    def "wakeup"(recv) {
        match thread::thread_wakeup(t) {
            Ok(()) => Ok(recv.clone()),
            Err(msg) => Err(crate::builtins::thread_error!("{}", msg.to_string())),
        }
    }
    def "run"(recv) {
        match thread::thread_wakeup(t) {
            Ok(()) => {
                thread::thread_pass();
                Ok(recv.clone())
            }
            Err(msg) => Err(crate::builtins::thread_error!("{}", msg.to_string())),
        }
    }
    def "stop?"(_recv) {
        Ok(RubyValue::Bool(thread::thread_is_stopped(t)))
    }
    def "priority"(_recv) {
        Ok(RubyValue::Int(thread::thread_priority(t)))
    }
    def "priority="(_recv, level) {
        thread::thread_set_priority(t, crate::builtins::convert::to_index(level)?);
        Ok(level.clone())
    }
    def "native_thread_id"(_recv) {
        Ok(match thread::thread_native_id(t) {
            Some(id) => RubyValue::Int(id as i64),
            None => RubyValue::Nil,
        })
    }
    def "pending_interrupt?" cfunc (_recv, error?) {
        let class = interrupt_class(error)?;
        Ok(RubyValue::Bool(thread::thread_pending_interrupt(t, class)))
    }
    def "set_trace_func" | "add_trace_func" (_recv, func) {
        no_trace_func(func)
    }
    // Nil for a thread that has ended or is being killed.
    def "backtrace" cfunc (_recv, _level?, _length?) {
        let Some(trace) = thread::trace_of(t) else {
            return Ok(RubyValue::Nil);
        };
        let Some((start, length)) = trace_window(__args, trace.len())? else {
            return Ok(RubyValue::Nil);
        };
        let lines = trace[start..start + length]
            .iter()
            .map(|(f, l, m)| RubyValue::Str(crate::string_new(format!("{f}:{l}:in '{m}'"))))
            .collect();
        Ok(RubyValue::Array(crate::array_new(lines)))
    }
    def "backtrace_locations" cfunc (_recv, _level?, _length?) {
        let Some(trace) = thread::trace_of(t) else {
            return Ok(RubyValue::Nil);
        };
        let Some((start, length)) = trace_window(__args, trace.len())? else {
            return Ok(RubyValue::Nil);
        };
        let rows: Vec<(String, u32, String)> = trace
            .iter()
            .map(|(f, l, m)| ((*f).to_string(), *l, (*m).to_string()))
            .collect();
        // Callees come off the whole trace, before the window is cut: the
        // first location kept still calls into the one ahead of it.
        let mut locations = crate::builtins::backtrace_location::thread_callees(
            &rows,
            Some("backtrace_locations".to_string()),
        );
        locations.drain(..start);
        locations.truncate(length);
        Ok(RubyValue::Array(crate::array_new(locations)))
    }

    // Two Thread objects are equal iff they are the same thread (identity).
    // Ruby declares none of the three on Thread -- they are Kernel's `==`/
    // `eql?` and BasicObject's `equal?`, all of which already mean identity.
    // The rows exist because a `RubyValue::Thread` receiver reaches this
    // table, so they are marked `inherits` and reflection looks past them.
    def "==" | "eql?" | "equal?" inherits (_recv, other) {
        let same = matches!(other, RubyValue::Thread(o) if std::sync::Arc::ptr_eq(t, o));
        Ok(RubyValue::Bool(same))
    }
}

// Only what is honest without spawning: `Thread.current`'s identity and the
// storage rows it carries. Spawn/join/kill and the GVL states belong to the
// goldens -- a unit-test thread start can deadlock an armed GVL.
#[cfg(test)]
mod tests {
    use super::*;

    // Each test runs in its own nextest process -- see the crate README for
    // the with_core() bootstrap pattern.
    fn install_core() {
        crate::dispatch::install_class_registry(crate::dispatch::ClassRegistry::with_core());
    }

    fn call(recv: &RubyValue, name: &str, args: &[RubyValue]) -> Result<RubyValue, Signal> {
        crate::dispatch::send_value(recv, Symbol::intern(name), args, None)
    }

    #[test]
    fn thread_current_answers_one_stable_handle() {
        install_core();
        let a = call(&RubyValue::Class(zeo_abi::THREAD_CLASS), "current", &[]).unwrap();
        let b = call(&RubyValue::Class(zeo_abi::THREAD_CLASS), "current", &[]).unwrap();
        let (RubyValue::Thread(a), RubyValue::Thread(b)) = (&a, &b) else {
            panic!("Thread.current answers a Thread");
        };
        assert!(std::sync::Arc::ptr_eq(a, b));
    }

    #[test]
    fn fiber_local_storage_round_trips_and_coerces_string_keys() {
        install_core();
        let t = call(&RubyValue::Class(zeo_abi::THREAD_CLASS), "current", &[]).unwrap();
        let key = RubyValue::Symbol(Symbol::intern("zeo_test_key"));

        call(&t, "[]=", &[key.clone(), RubyValue::Int(42)]).unwrap();
        assert!(matches!(
            call(&t, "[]", std::slice::from_ref(&key)),
            Ok(RubyValue::Int(42))
        ));
        // A String key names the same slot (`key_sym`'s coercion).
        let str_key = RubyValue::Str(crate::string_new("zeo_test_key".to_string()));
        assert!(matches!(
            call(&t, "[]", std::slice::from_ref(&str_key)),
            Ok(RubyValue::Int(42))
        ));
        assert!(matches!(
            call(&t, "key?", std::slice::from_ref(&key)),
            Ok(RubyValue::Bool(true))
        ));
    }
}
