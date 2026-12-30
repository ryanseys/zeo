//! Calling back into Ruby, raising, and catching.
//!
//! This is the half of the C surface that has no zeo counterpart to wrap: an
//! extension calling `rb_funcall` is re-entering the interpreter, and one
//! calling `rb_protect` is asking to catch what comes back. Everything in
//! `cext/string.rs` and its neighbours is a thin cover over a Rust function
//! that already existed; nothing here is.
//!
//! `rb_funcall` is the reason so much else can be thin. It goes through
//! `dispatch::send_value`, which is the same door Ruby code uses, so a C
//! extension's call sees the same MRO, the same refinements, the same
//! `method_missing` and the same visibility rules. That is also why the
//! forwarding table in [`super::forward`] is honest: it is not reimplementing
//! `String#upcase`, it is calling it.

use super::convert::{to_value, value_of};
use super::symbol::{Id, symbol_of};
use super::value::{self, Value};
use std::ffi::{c_char, c_int};
use zeo_rt::{RubyValue, Signal, Symbol};

/// # Safety
///
/// `argv` must name `argc` readable `VALUE`s.
unsafe fn args_of(argc: c_int, argv: *const Value) -> Vec<RubyValue> {
    let n = argc.max(0) as usize;
    if n == 0 || argv.is_null() {
        return Vec::new();
    }
    // SAFETY: the caller's contract.
    unsafe { std::slice::from_raw_parts(argv, n) }
        .iter()
        .map(|v| unsafe { value_of(*v) })
        .collect()
}

/// # Safety
///
/// `p` must be NUL-terminated.
unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: the caller's contract.
    unsafe { String::from_utf8_lossy(std::ffi::CStr::from_ptr(p).to_bytes()).into_owned() }
}

pub(super) fn call(recv: &RubyValue, id: Id, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    zeo_rt::dispatch::send_value(recv, symbol_of(id), args, None)
}

crate::cext_fn! {
    /// `rb_funcallv(recv, mid, argc, argv)`. The one entry every other
    /// funcall spelling reduces to.
    fn rb_funcallv(recv: Value, mid: Id, argc: c_int, argv: *const Value) -> Value {
        let recv = unsafe { value_of(recv) };
        let args = unsafe { args_of(argc, argv) };
        to_value(&call(&recv, mid, &args)?)
    }

    /// `rb_funcallv_public`. zeo's `send_value` already enforces visibility
    /// for an explicit receiver, which is the third call mode ruby has and
    /// the one this asks for.
    fn rb_funcallv_public(recv: Value, mid: Id, argc: c_int, argv: *const Value) -> Value {
        let recv = unsafe { value_of(recv) };
        let args = unsafe { args_of(argc, argv) };
        to_value(&call(&recv, mid, &args)?)
    }

    fn rb_funcall_with_block(
        recv: Value,
        mid: Id,
        argc: c_int,
        argv: *const Value,
        block: Value,
    ) -> Value {
        let recv = unsafe { value_of(recv) };
        let args = unsafe { args_of(argc, argv) };
        let block = match unsafe { value_of(block) } {
            RubyValue::Nil => None,
            b => Some(b),
        };
        to_value(&zeo_rt::dispatch::send_value(&recv, symbol_of(mid), &args, block)?)
    }

    /// `rb_raise`'s worker. The format string was already run through
    /// `vsnprintf` by `csrc/cext_va.c`, which is where the `va_list` can be
    /// read safely -- see that file.
    ///
    /// `exc == 0` is `rb_fatal`, which has no class of its own.
    fn zeo_cext_raise_str(exc: Value, msg: *const c_char) -> Value {
        let msg = unsafe { cstr(msg) };
        if exc == 0 {
            return Err(zeo_rt::builtins::runtime_error!("{}", msg));
        }
        Err(with_cause(raise_with(&unsafe { value_of(exc) }, msg)))
    }

    fn rb_exc_raise(exc: Value) -> Value {
        Err(with_cause(Signal::Raise(unsafe { value_of(exc) })))
    }

    /// `rb_bug` is MRI's "the interpreter is broken" exit. It is not
    /// rescuable there and is not here.
    fn rb_bug(fmt: *const c_char) -> Value {
        eprintln!("zeo: a C extension called rb_bug: {}", unsafe { cstr(fmt) });
        std::process::abort()
    }

    /// `rb_protect(body, arg, &state)`. `*state` is non-zero when the body
    /// left through a raise, and the pending exception is readable with
    /// `rb_errinfo` until it is cleared or re-raised.
    fn rb_protect(
        body: unsafe extern "C-unwind" fn(Value) -> Value,
        arg: Value,
        state: *mut c_int,
    ) -> Value {
        let out = super::unwind::protect(|| unsafe { body(arg) });
        if !state.is_null() {
            // SAFETY: the caller's own `int` slot.
            unsafe { state.write(c_int::from(out.is_err())) };
        }
        match out {
            Ok(v) => Ok(v),
            Err(sig) => {
                set_errinfo(&sig);
                Ok(value::Q_NIL)
            }
        }
    }

    /// `rb_ensure(body, barg, ensure, earg)`. The ensure body runs on both
    /// paths, and a raise from the ensure body itself replaces the original
    /// -- which is what ruby's own `ensure` does.
    fn rb_ensure(
        body: unsafe extern "C-unwind" fn(Value) -> Value,
        barg: Value,
        ens: unsafe extern "C-unwind" fn(Value) -> Value,
        earg: Value,
    ) -> Value {
        let out = super::unwind::protect(|| unsafe { body(barg) });
        let cleanup = super::unwind::protect(|| unsafe { ens(earg) });
        cleanup?;
        out
    }

    /// `rb_rescue2`'s worker. `csrc/cext_va.c` walked the `0`-terminated
    /// class list into `classes`; an EMPTY list is `rb_rescue`, which means
    /// `StandardError`.
    fn zeo_cext_rescue2(
        body: unsafe extern "C-unwind" fn(Value) -> Value,
        barg: Value,
        resc: Option<unsafe extern "C-unwind" fn(Value, Value) -> Value>,
        rarg: Value,
        classes: *const Value,
        nclasses: c_int,
    ) -> Value {
        let wanted = unsafe { args_of(nclasses, classes) };
        match super::unwind::protect(|| unsafe { body(barg) }) {
            Ok(v) => Ok(v),
            Err(Signal::Raise(exc)) if rescued_by(&exc, &wanted) => {
                set_errinfo(&Signal::Raise(exc.clone()));
                // No handler means "swallow it": zlib rescues its close so.
                let Some(resc) = resc else {
                    return Ok(value::Q_NIL);
                };
                let e = to_value(&exc)?;
                super::unwind::protect(|| unsafe { resc(rarg, e) })
            }
            Err(other) => Err(other),
        }
    }

    /// How many `VALUE *` slots an `rb_scan_args` format names, so that
    /// `csrc/cext_va.c` knows how many to read from its `va_list`.
    fn zeo_cext_scan_slots(fmt: *const c_char) -> c_int {
        // SAFETY: the extension's own format string.
        let fmt = unsafe { cstr(fmt) };
        let plan = scan_args_plan(&fmt).ok_or_else(|| bad_scan_format(&fmt))?;
        Ok(plan.slots() as c_int)
    }

    /// `rb_scan_args`'s body, over the slots the shim collected. A slot may be
    /// NULL, which skips that argument.
    fn zeo_cext_scan_args(
        kw_flag: c_int,
        argc: c_int,
        argv: *const Value,
        fmt: *const c_char,
        slots: *const *mut Value,
    ) -> c_int {
        // SAFETY: the extension's own format string.
        let fmt = unsafe { cstr(fmt) };
        let plan = scan_args_plan(&fmt).ok_or_else(|| bad_scan_format(&fmt))?;
        let mut args: &[Value] = if argc > 0 && !argv.is_null() {
            // SAFETY: the extension's own `argc`/`argv`.
            unsafe { std::slice::from_raw_parts(argv, argc as usize) }
        } else {
            &[]
        };
        let mut keywords = value::Q_NIL;
        if plan.keywords && let Some((&last, rest)) = args.split_last() {
            // SAFETY: one of the extension's own arguments.
            let last = unsafe { value_of(last) };
            // The three `RB_SCAN_ARGS_*` flags: as called, always, and
            // whenever the last argument is a Hash.
            let taken = match kw_flag {
                0 => keywords_given(),
                1 => true,
                3 => matches!(last, RubyValue::Hash(_)),
                _ => false,
            };
            if taken {
                keywords = to_value(&super::object::send(&last, "dup", &[])?)?;
                args = rest;
            }
        }

        let required = plan.lead + plan.trail;
        let most = required + plan.optional;
        if args.len() < required || (!plan.splat && args.len() > most) {
            let wanted = match (plan.splat, plan.optional) {
                (true, _) => format!("{required}+"),
                (false, 0) => required.to_string(),
                (false, _) => format!("{required}..{most}"),
            };
            return Err(zeo_rt::dispatch::wrong_arity(args.len(), &wanted));
        }

        let (front, trail) = args.split_at(args.len() - plan.trail);
        let mut values: Vec<Value> = (0..plan.lead + plan.optional)
            .map(|i| front.get(i).copied().unwrap_or(value::Q_NIL))
            .collect();
        if plan.splat {
            let rest = front.get(plan.lead + plan.optional..).unwrap_or(&[]);
            // SAFETY: the same.
            let rest = rest.iter().map(|&v| unsafe { value_of(v) }).collect();
            values.push(to_value(&RubyValue::Array(
                zeo_rt::value::collections::array_new(rest),
            ))?);
        }
        values.extend_from_slice(trail);
        if plan.keywords {
            values.push(keywords);
        }
        if plan.block {
            values.push(to_value(&current_block().unwrap_or(RubyValue::Nil))?);
        }
        for (i, v) in values.into_iter().enumerate() {
            // SAFETY: the shim read `plan.slots()` pointers, and each is
            // the extension's own local or NULL.
            unsafe {
                let slot = *slots.add(i);
                if !slot.is_null() {
                    slot.write(v);
                }
            }
        }
        Ok(args.len() as c_int)
    }

    /// `rb_jump_tag(state)`: leave with the pending exception `rb_protect`
    /// left behind. An extension calls it to re-raise after cleaning up.
    ///
    /// What `rb_protect` stopped need not be an exception: a block that
    /// `return`s or `break`s out of `Psych.parse_stream` leaves through here.
    fn rb_jump_tag(_state: c_int) -> Value {
        if let Some(jump) = JUMP.with_borrow_mut(Option::take) {
            return Err(jump);
        }
        Err(ERRINFO.with_borrow_mut(Option::take).map_or_else(
            || zeo_rt::builtins::runtime_error!("rb_jump_tag with no pending exception"),
            Signal::Raise,
        ))
    }

    fn rb_errinfo() -> Value {
        let pending = ERRINFO.with_borrow(Clone::clone);
        to_value(&pending.unwrap_or(RubyValue::Nil))
    }

    fn rb_set_errinfo(v: Value) -> () {
        let v = unsafe { value_of(v) };
        ERRINFO.with_borrow_mut(|e| *e = if matches!(v, RubyValue::Nil) { None } else { Some(v) });
        Ok(())
    }

    /// `rb_yield(v)` -- call the block the current Ruby frame was given.
    fn rb_yield(v: Value) -> Value {
        let arg = unsafe { value_of(v) };
        to_value(&yield_to_block(&[arg])?)
    }

    fn rb_yield_values2(argc: c_int, argv: *const Value) -> Value {
        let args = unsafe { args_of(argc, argv) };
        to_value(&yield_to_block(&args)?)
    }

    fn rb_block_given_p() -> c_int {
        Ok(c_int::from(current_block().is_some()))
    }

    fn rb_obj_class(v: Value) -> Value {
        let v = unsafe { value_of(v) };
        to_value(&RubyValue::Class(v.class_id()))
    }

    fn rb_class_of(v: Value) -> Value {
        let v = unsafe { value_of(v) };
        to_value(&RubyValue::Class(v.class_id()))
    }

    fn rb_obj_is_kind_of(v: Value, klass: Value) -> Value {
        let v = unsafe { value_of(v) };
        let k = unsafe { value_of(klass) };
        Ok(super::convert::boolean(value_is_a(&v, &k)))
    }

    fn rb_respond_to(v: Value, mid: Id) -> c_int {
        let v = unsafe { value_of(v) };
        Ok(c_int::from(zeo_rt::dispatch::responds_to_value(&v, symbol_of(mid), false)))
    }

    /// `rb_type(v)` -- the `RUBY_T_*` tag. Reading it off the handle's own
    /// `RBasic` prefix keeps this and `RB_BUILTIN_TYPE` from ever disagreeing.
    fn rb_type(v: Value) -> c_int {
        Ok(unsafe { super::handles::type_tag(v) } as c_int)
    }

    /// `rb_gc_mark`. Records one edge while a walk is running, and does
    /// nothing otherwise -- which is what it does in MRI outside a GC too.
    fn rb_gc_mark(v: Value) -> () {
        if super::data::marking() {
            super::data::mark_edge(unsafe { value_of(v) });
        }
        if super::data::retaining() {
            super::data::retain_edge(v);
        }
        Ok(())
    }

    fn rb_gc_mark_movable(v: Value) -> () {
        if super::data::marking() {
            super::data::mark_edge(unsafe { value_of(v) });
        }
        if super::data::retaining() {
            super::data::retain_edge(v);
        }
        Ok(())
    }

    /// zeo never moves an object, so a location is the location it had.
    fn rb_gc_location(v: Value) -> Value {
        Ok(v)
    }

    fn rb_gc_mark_locations(start: *const Value, end: *const Value) -> () {
        if super::data::marking() && !start.is_null() && !end.is_null() {
            // SAFETY: the caller promised a contiguous run.
            let n = unsafe { end.offset_from(start) }.max(0) as usize;
            for i in 0..n {
                super::data::mark_edge(unsafe { value_of(start.add(i).read()) });
            }
        }
        Ok(())
    }

    /// `rb_gc_register_address`. Pins whatever the slot names for the life of
    /// the process, which is what a C global holding a `VALUE` needs -- see
    /// `cext::scope` for why an unregistered one would dangle.
    fn rb_gc_register_address(slot: *mut Value) -> () {
        register_root(slot);
        Ok(())
    }

    fn rb_global_variable(slot: *mut Value) -> () {
        register_root(slot);
        Ok(())
    }

    fn rb_gc_unregister_address(slot: *mut Value) -> () {
        ROOTS.lock().retain(|r| r.0 != slot as usize);
        Ok(())
    }
}

thread_local! {
    /// The exception `rb_protect` caught, readable through `rb_errinfo` until
    /// it is cleared or re-raised. Thread-local, as `$!` is.
    static ERRINFO: std::cell::RefCell<Option<RubyValue>> =
        const { std::cell::RefCell::new(None) };

    /// The `break`, `return` or `throw` that `rb_protect` caught, for
    /// `rb_jump_tag` to resume. Apart from [`ERRINFO`] because it is not an
    /// exception and `rb_errinfo` must not show one.
    static JUMP: std::cell::RefCell<Option<Signal>> =
        const { std::cell::RefCell::new(None) };
}

/// Record what a protected call left with. The latest one is what
/// `rb_jump_tag` resumes, so an exception drops an older jump.
pub(super) fn set_errinfo(sig: &Signal) {
    let jump = if let Signal::Raise(e) = sig {
        ERRINFO.with_borrow_mut(|slot| *slot = Some(e.clone()));
        None
    } else {
        Some(sig.clone())
    };
    JUMP.with_borrow_mut(|slot| *slot = jump);
}

/// A C global holding a `VALUE`, kept alive for the process.
struct Root(usize);
// SAFETY: the address is an extension's own static, which outlives every
// thread. Only the GVL-holding thread reads through it.
unsafe impl Send for Root {}

static ROOTS: parking_lot::Mutex<Vec<Root>> = parking_lot::Mutex::new(Vec::new());

pub(super) fn register_root(slot: *mut Value) {
    if slot.is_null() {
        return;
    }
    let mut roots = ROOTS.lock();
    if !roots.iter().any(|r| r.0 == slot as usize) {
        roots.push(Root(slot as usize));
    }
}

/// Every registered root's current value, so the pin can be refreshed.
///
/// A root is a SLOT, not a value: the extension assigns into it whenever it
/// likes, and what it named last time may be gone. Re-reading is the only way
/// to keep the pin on the right object.
pub fn root_values() -> Vec<Value> {
    ROOTS
        .lock()
        .iter()
        .map(|r| unsafe { (r.0 as *const Value).read() })
        .collect()
}

/// Does `exc` match one of the classes `rb_rescue2` named?
///
/// An empty list is `rb_rescue`, which means `StandardError` -- the same
/// thing a bare `rescue` means in Ruby.
fn rescued_by(exc: &RubyValue, classes: &[RubyValue]) -> bool {
    if classes.is_empty() {
        return zeo_rt::dispatch::is_a(exc.class_id(), zeo_abi::exc_id(4));
    }
    classes.iter().any(|c| value_is_a(exc, c))
}

/// A raise C asked for: `$!` becomes the cause, as in `Kernel#raise`.
fn with_cause(sig: Signal) -> Signal {
    match sig {
        Signal::Raise(exc) => Signal::Raise(zeo_rt::dispatch::raise_with_cause(exc)),
        other => other,
    }
}

/// Build the exception `rb_raise` asks for. `exc` is a class in every census
/// use; an instance is accepted too, because `rb_raise(rb_eArgError, ...)`
/// and `rb_raise(some_exception, ...)` are spelled the same.
/// Build and throw `class.new(msg)`.
///
/// Through `exception`/`new` on the CLASS OBJECT, not through
/// `raise_error(name)`. The name-keyed path reads a registry of classes the
/// COMPILER knew about, and an extension's own exception class is not one --
/// `msgpack`'s `MessagePack::MalformedFormatError` is defined inside `Init_`,
/// so a `rb_raise` naming it panicked with "no such class registered" instead
/// of raising something a `rescue` could catch.
fn raise_with(class: &RubyValue, msg: String) -> Signal {
    let RubyValue::Class(_) = class else {
        // Already an exception INSTANCE, which `rb_raise` also accepts.
        return Signal::Raise(class.clone());
    };
    let text = zeo_rt::builtins::string::str_value_in_enc(zeo_rt::encoding::UTF_8, &msg);
    // `exception` is the protocol `raise` itself uses, and a class that
    // overrides it -- several gems do, to attach state -- is honoured.
    match zeo_rt::dispatch::send_value(class, Symbol::intern("exception"), &[text], None) {
        Ok(exc) => Signal::Raise(exc),
        // A class with neither `exception` nor `new` cannot be raised at all;
        // saying which class beats a bare RuntimeError.
        Err(_) => zeo_rt::builtins::type_error!(
            "exception class/object expected: {}",
            zeo_rt::dispatch::class_name(class.class_id()).unwrap_or("Object".into())
        ),
    }
}

// The block belonging to the C method frame currently running.
//
// ruby's `yield` reads the FRAME's block, and a C method's frame is the
// trampoline in `cext::method`. zeo passes blocks explicitly rather than
// keeping an ambient one, so the trampoline parks it here for the length of
// the call and `rb_yield` reads the top.
thread_local! {
    static BLOCKS: std::cell::RefCell<Vec<Option<RubyValue>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Park `block` for the length of one C method call.
pub(super) struct BlockFrame;

impl BlockFrame {
    pub(super) fn enter(block: Option<RubyValue>) -> BlockFrame {
        BLOCKS.with_borrow_mut(|b| b.push(block));
        BlockFrame
    }
}

impl Drop for BlockFrame {
    fn drop(&mut self) {
        BLOCKS.with_borrow_mut(Vec::pop);
    }
}

pub(super) fn current_block() -> Option<RubyValue> {
    BLOCKS.with_borrow(|b| b.last().cloned().flatten())
}

// `rb_call_super` names no receiver: MRI reads the one the running frame was
// called on. A C body's frame is the trampoline in `cext::method`, so it parks
// its receiver here for the length of the call. Separate from `BLOCKS` because
// `rb_iterate` pushes a block frame without being a method call.
thread_local! {
    static RECEIVERS: std::cell::RefCell<Vec<(RubyValue, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Park `recv` for the length of one C method call, and whether the call
/// wrote keywords -- `rb_keyword_given_p` asks the same frame.
pub(super) struct MethodFrame;

impl MethodFrame {
    pub(super) fn enter(recv: RubyValue, keywords: bool) -> MethodFrame {
        RECEIVERS.with_borrow_mut(|r| r.push((recv, keywords)));
        MethodFrame
    }
}

impl Drop for MethodFrame {
    fn drop(&mut self) {
        RECEIVERS.with_borrow_mut(Vec::pop);
    }
}

pub(super) fn current_receiver() -> Option<RubyValue> {
    RECEIVERS.with_borrow(|r| r.last().map(|(recv, _)| recv.clone()))
}

/// Whether the running C method was called with keywords.
pub(super) fn keywords_given() -> bool {
    RECEIVERS.with_borrow(|r| r.last().is_some_and(|&(_, keywords)| keywords))
}

/// Run `call` with the arguments a `_kw` entry was given.
///
/// A nonzero `kw` says the last argument is a keyword Hash. zeo carries that
/// as a mark on the Hash itself, so the call gets a marked COPY -- the Hash the
/// extension holds stays an ordinary one -- and an empty Hash is no argument at
/// all, which is what `f(**{})` means.
///
/// # Safety
/// `argv` must name `argc` readable `VALUE`s.
pub(super) unsafe fn with_keywords(
    argc: c_int,
    argv: *const Value,
    kw: c_int,
    call: impl FnOnce(c_int, *const Value) -> Result<Value, Signal>,
) -> Result<Value, Signal> {
    if kw == 0 || argc <= 0 || argv.is_null() {
        return call(argc, argv);
    }
    // SAFETY: the caller's contract.
    let mut args = unsafe { std::slice::from_raw_parts(argv, argc as usize) }.to_vec();
    // SAFETY: `argc` is positive, and each is a live `VALUE`.
    let Some(marked) = marked_keywords(unsafe { value_of(args[args.len() - 1]) }) else {
        return call(argc, argv);
    };
    args.pop();
    if let Some(marked) = marked {
        args.push(to_value(&marked)?);
    }
    call(args.len() as c_int, args.as_ptr())
}

/// [`with_keywords`] for the entries that take their arguments in an Array.
///
/// # Safety
/// `args` is a live `VALUE`.
pub(super) unsafe fn array_with_keywords(args: Value, kw: c_int) -> Result<Value, Signal> {
    // SAFETY: the caller's contract.
    let RubyValue::Array(list) = (unsafe { value_of(args) }) else {
        return Ok(args);
    };
    let mut list = list.lock().to_vec();
    let marked = list.last().cloned().and_then(marked_keywords);
    let (true, Some(marked)) = (kw != 0, marked) else {
        return Ok(args);
    };
    list.pop();
    list.extend(marked);
    to_value(&RubyValue::Array(zeo_rt::value::collections::array_new(
        list,
    )))
}

/// `last` as the keywords of a call: `Some(None)` when it holds none, and
/// `None` when it is not a Hash and so cannot be keywords.
fn marked_keywords(last: RubyValue) -> Option<Option<RubyValue>> {
    let RubyValue::Hash(h) = last else {
        return None;
    };
    let pairs: Vec<_> = h.lock().values().cloned().collect();
    if pairs.is_empty() {
        return Some(None);
    }
    let copy = zeo_rt::value::collections::hash_new(pairs);
    zeo_rt::value::collections::hash_mark_kwargs(&copy);
    Some(Some(RubyValue::Hash(copy)))
}

pub(super) fn yield_to_block(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    match current_block() {
        Some(RubyValue::Proc(p)) => p.call(args),
        Some(other) => zeo_rt::dispatch::send_value(&other, Symbol::intern("call"), args, None),
        None => Err(zeo_rt::builtins::local_jump_error!(
            "no block given (yield)"
        )),
    }
}

/// `Object#is_a?` over two values, for the two entries that need it.
fn value_is_a(v: &RubyValue, klass: &RubyValue) -> bool {
    match klass {
        RubyValue::Class(cid) => zeo_rt::dispatch::is_a(v.class_id(), *cid),
        _ => false,
    }
}

/// What an `rb_scan_args` format asks for: `"12*:&"` is one leading required
/// argument, two optional ones, a splat, keywords and the block. A digit after
/// the splat, or a third digit, is the required arguments at the end.
///
/// `ruby.h` parses a constant format itself when the extension is compiled with
/// optimization. This serves every other call.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScanPlan {
    pub lead: usize,
    pub optional: usize,
    pub trail: usize,
    pub splat: bool,
    pub keywords: bool,
    pub block: bool,
}

impl ScanPlan {
    fn slots(&self) -> usize {
        self.lead
            + self.optional
            + self.trail
            + usize::from(self.splat)
            + usize::from(self.keywords)
            + usize::from(self.block)
    }
}

fn bad_scan_format(fmt: &str) -> Signal {
    zeo_rt::builtins::runtime_error!("bad scan arg format: {fmt}")
}

/// `None` for a format MRI refuses.
pub fn scan_args_plan(fmt: &str) -> Option<ScanPlan> {
    let mut rest = fmt.bytes().peekable();
    let mut digits = [0; 2];
    for d in &mut digits {
        let Some(c) = rest.next_if(u8::is_ascii_digit) else {
            break;
        };
        *d = usize::from(c - b'0');
    }
    let splat = rest.next_if_eq(&b'*').is_some();
    let trail = rest.next_if(u8::is_ascii_digit);
    let plan = ScanPlan {
        lead: digits[0],
        optional: digits[1],
        trail: trail.map_or(0, |c| usize::from(c - b'0')),
        splat,
        keywords: rest.next_if_eq(&b':').is_some(),
        block: rest.next_if_eq(&b'&').is_some(),
    };
    rest.next().is_none().then_some(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C-unwind" fn returns(v: Value) -> Value {
        v
    }
    unsafe extern "C-unwind" fn raises(_v: Value) -> Value {
        super::super::unwind::raise(Signal::Break(RubyValue::Int(1)))
    }
    unsafe extern "C-unwind" fn note(v: Value) -> Value {
        RAN.with(|r| r.set(r.get() + 1));
        v
    }
    thread_local! {
        static RAN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn protect_reports_the_state_both_ways() {
        let _scope = super::super::scope::Scope::enter();
        let mut state: c_int = 99;
        let v = unsafe { rb_protect(returns, value::fixnum(5), &raw mut state) };
        assert_eq!((v, state), (value::fixnum(5), 0));

        let v = unsafe { rb_protect(raises, value::Q_NIL, &raw mut state) };
        assert_eq!(v, value::Q_NIL);
        assert_eq!(state, 1, "a raise left state zero");
    }

    /// The cleanup runs whether the body returned or raised. An extension
    /// that frees in its ensure body leaks otherwise.
    #[test]
    fn ensure_runs_on_both_paths() {
        let _scope = super::super::scope::Scope::enter();
        RAN.with(|r| r.set(0));
        let v = unsafe { rb_ensure(returns, value::fixnum(7), note, value::Q_NIL) };
        assert_eq!(v, value::fixnum(7));
        assert_eq!(RAN.with(std::cell::Cell::get), 1);

        let out = super::super::unwind::protect(|| unsafe {
            rb_ensure(raises, value::Q_NIL, note, value::Q_NIL)
        });
        assert!(out.is_err(), "the body's raise was swallowed");
        assert_eq!(
            RAN.with(std::cell::Cell::get),
            2,
            "cleanup skipped on raise"
        );
    }

    #[test]
    fn a_registered_root_is_read_back_from_its_slot() {
        let mut slot: Value = value::fixnum(3);
        unsafe { rb_gc_register_address(&raw mut slot) };
        assert!(root_values().contains(&value::fixnum(3)));
        // A root is a SLOT: reassigning it changes what is pinned.
        slot = value::fixnum(4);
        assert!(root_values().contains(&value::fixnum(4)));
        unsafe { rb_gc_unregister_address(&raw mut slot) };
        assert!(!root_values().contains(&value::fixnum(4)));
    }

    #[test]
    fn errinfo_holds_what_protect_caught_until_it_is_cleared() {
        let _scope = super::super::scope::Scope::enter();
        let mut state: c_int = 0;
        unsafe { rb_protect(raises, value::Q_NIL, &raw mut state) };
        // A `Break` is not a `Raise`, so nothing is recorded -- which is the
        // point: only a real exception becomes `$!`.
        assert!(ERRINFO.with_borrow(Option::is_none));
    }

    /// `rb_scan_args("12*&")` means one required, two optional, a splat and a
    /// block slot.
    #[test]
    fn a_scan_args_format_parses_into_its_parts() {
        let plan = |lead, optional, trail| ScanPlan {
            lead,
            optional,
            trail,
            ..ScanPlan::default()
        };
        assert_eq!(scan_args_plan("0"), Some(plan(0, 0, 0)));
        assert_eq!(scan_args_plan("11"), Some(plan(1, 1, 0)));
        assert_eq!(scan_args_plan("101"), Some(plan(1, 0, 1)));
        assert_eq!(
            scan_args_plan("12*&"),
            Some(ScanPlan {
                splat: true,
                block: true,
                ..plan(1, 2, 0)
            })
        );
        assert_eq!(
            scan_args_plan("02:"),
            Some(ScanPlan {
                keywords: true,
                ..plan(0, 2, 0)
            })
        );
        assert_eq!(
            scan_args_plan("1*1"),
            Some(ScanPlan {
                splat: true,
                ..plan(1, 0, 1)
            })
        );
        assert_eq!(scan_args_plan("1&:"), None, "MRI fixes the order");
        assert_eq!(scan_args_plan("1x"), None);
    }
}
