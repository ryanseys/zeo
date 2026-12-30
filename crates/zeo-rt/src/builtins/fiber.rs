//! `Fiber`'s method rows. Every fiber call -- statically typed or a
//! dynamic `send` -- dispatches through these rows, which wrap
//! `crate::fiber`'s primitives with CRuby-verbatim error messages.
//!
//! zeo has no fiber SCHEDULER, and the scheduler quartet says so rather than
//! pretending: `.scheduler`/`.current_scheduler` answer nil, `.set_scheduler`
//! accepts nil alone, and `.schedule` raises the same `RuntimeError` CRuby
//! raises when no scheduler is installed.

use crate::builtins::{arg_error, type_error};
use crate::fiber;
use crate::signal::Signal;
use crate::value::RubyValue;
use zeo_macros::ruby_class;

/// The keywords of `Fiber.new(blocking: false, storage: true)`.
fn options(args: &[RubyValue]) -> Result<fiber::FiberOptions, Signal> {
    // Positional arguments are accepted and ignored, as ruby does.
    let (keywords, _) = crate::builtins::peel_keywords(args, 0);
    crate::builtins::kw_check_unknown(keywords, &["blocking", "pool", "storage"])?;
    let mut given = fiber::FiberOptions {
        blocking: crate::builtins::kw_take(keywords, "blocking").is_some_and(|v| v.truthy()),
        ..Default::default()
    };
    match crate::builtins::kw_take(keywords, "storage") {
        None | Some(RubyValue::Bool(true)) => {}
        Some(v) => {
            validate_storage(&v)?;
            given.storage = Some(v);
        }
    }
    Ok(given)
}

/// CRuby's `fiber_storage_validate`.
fn validate_storage(v: &RubyValue) -> Result<(), Signal> {
    let h = match v {
        RubyValue::Nil => return Ok(()),
        RubyValue::Hash(h) => h,
        _ => return Err(type_error!("storage must be a hash")),
    };
    if v.is_frozen() {
        return Err(crate::builtins::frozen_error!("storage must not be frozen"));
    }
    for (k, _) in h.lock().values() {
        if !matches!(k, RubyValue::Symbol(_)) {
            return Err(type_error!(
                "wrong argument type {} (expected Symbol)",
                crate::dispatch::class_name(k.class_id()).unwrap_or_default()
            ));
        }
    }
    Ok(())
}

/// CRuby restricts `#storage`/`#storage=` to the fiber they belong to.
fn require_current(handle: &fiber::RFiber) -> Result<(), Signal> {
    if !fiber::fiber_is_current(handle) {
        return Err(arg_error!(
            "Fiber storage can only be accessed from the Fiber it belongs to"
        ));
    }
    Ok(())
}

fn allocate_fiber() -> RubyValue {
    RubyValue::Fiber(fiber::fiber_allocate(zeo_abi::FIBER_CLASS))
}

ruby_class! {
    Fiber = zeo_abi::FIBER_CLASS < zeo_abi::OBJECT_CLASS;

    receiver f = crate::RubyValue::Fiber;

    allocate allocate_fiber;

    // `Fiber.new(blocking: false, storage: true) { |*args| }`. A subclass's
    // `initialize` runs, and is what gives the fiber its block by reaching
    // `super`; one that does not leaves an uninitialized fiber.
    def self."new" cfunc inherits (recv, *args, &block) {
        let class = match recv {
            RubyValue::Class(c) => *c,
            _ => zeo_abi::FIBER_CLASS,
        };
        let made = RubyValue::Fiber(fiber::fiber_allocate(class));
        crate::dispatch::send_value(
            &made,
            crate::symbol::wk::initialize(),
            args,
            block,
        )?;
        Ok(made)
    }
    def self."current"(_recv) {
        Ok(fiber::fiber_current())
    }
    def self."[]"(_recv, key) {
        Ok(fiber::fiber_storage_get(crate::builtins::convert::to_id(key)?))
    }
    def self."[]="(_recv, key, value) {
        fiber::fiber_storage_set(crate::builtins::convert::to_id(key)?, value.clone());
        Ok(value.clone())
    }
    // `Fiber.yield(*args)` -- suspend back to whoever resumed us. Codegen
    // intercepts the literal call; this row serves a `send` and is what makes
    // the name appear in `Fiber.singleton_methods`.
    def self."yield" cfunc (_recv, *args) {
        fiber::fiber_yield(args)
    }
    // The scheduler quartet. There is no fiber scheduler here, so every query
    // answers nil, `set_scheduler` takes only the nil that installs none, and
    // `schedule` raises the very error CRuby raises without one.
    def self."scheduler" | "current_scheduler" (_recv) {
        Ok(RubyValue::Nil)
    }
    def self."set_scheduler"(_recv, scheduler) {
        if !scheduler.is_nil() {
            return Err(crate::builtins::not_impl_error!("zeo has no fiber scheduler"));
        }
        Ok(RubyValue::Nil)
    }
    def self."schedule" cfunc (_recv, *_args, &_block) {
        Err(crate::builtins::runtime_error!("No scheduler is available!"))
    }
    // How many reasons the running fiber has to block, or false for none.
    def self."blocking?"(_recv) {
        Ok(match fiber::blocking_count() {
            0 => RubyValue::Bool(false),
            n => RubyValue::Int(i64::from(n)),
        })
    }
    // `Fiber.blocking { |fiber| ... }` -- run the block with the current fiber
    // forced into blocking mode.
    def self."blocking"(_recv, &block) {
        let Some(block) = block else {
            return Err(crate::builtins::local_jump_error!("no block given (yield)"));
        };
        let block = block.as_proc_unchecked();
        fiber::fiber_blocking(|me| block.call(&[me]))
    }

    def "resume" cfunc (_recv, *args) {
        fiber::fiber_resume(f, args)
    }
    def "transfer" cfunc (_recv, *args) {
        fiber::fiber_transfer(f, args)
    }
    private def "initialize" cfunc (_recv, *args, &block) {
        let given = options(args)?;
        let Some(RubyValue::Proc(block)) = block else {
            return Err(arg_error!("tried to create Proc object without a block"));
        };
        match fiber::fiber_initialize(f, &block, given) {
            true => Ok(RubyValue::Nil),
            false => Err(crate::builtins::runtime_error!("cannot initialize twice")),
        }
    }
    def "alive?"(_recv) {
        Ok(RubyValue::Bool(fiber::fiber_checked_alive(f)?))
    }
    def "kill"(recv) {
        // The fiber itself the first time, false for one already killed.
        Ok(match fiber::fiber_kill(f)? {
            true => recv.clone(),
            false => RubyValue::Bool(false),
        })
    }
    def "raise" cfunc (_recv, *args) {
        fiber::fiber_raise(f, crate::builtins::exception::exception_setup(args)?)
    }
    def "storage"(_recv) {
        require_current(f)?;
        Ok(fiber::fiber_storage_hash(f))
    }
    def "storage="(_recv, value) {
        crate::builtins::warning::warn_fiber_storage_experimental();
        require_current(f)?;
        validate_storage(value)?;
        fiber::fiber_set_storage(f, value);
        Ok(value.clone())
    }
    def "blocking?"(_recv) {
        Ok(RubyValue::Bool(f.is_blocking()))
    }
    def "backtrace" cfunc (_recv, _level?, _length?) {
        crate::builtins::thread::backtrace_lines(Some(fiber::fiber_trace(f)), __args)
    }
    def "backtrace_locations" cfunc (_recv, _level?, _length?) {
        crate::builtins::thread::backtrace_objects(Some(fiber::fiber_trace(f)), __args)
    }
    def "inspect" | "to_s"(_recv) {
        Ok(RubyValue::Str(crate::string_new(fiber::fiber_inspect(f))))
    }
    // Two Fiber objects are equal iff they are the same fiber (identity).
    // Ruby owns none of the three on Fiber -- see the same note on `Thread`.
    def "==" | "eql?" | "equal?" inherits (_recv, other) {
        let same = matches!(other, RubyValue::Fiber(o) if std::sync::Arc::ptr_eq(f, o));
        Ok(RubyValue::Bool(same))
    }
}
