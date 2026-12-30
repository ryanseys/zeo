//! `rb_define_*`: the entry an extension's `Init_` actually uses.
//!
//! `rb_define_method` is the second most-called function in the census (695
//! uses, behind only `rb_intern`), because it is how every extension puts
//! itself into the world. What lands here is a raw C function pointer and an
//! `argc` code; what zeo's dispatch wants is an `RProc`. The bridge is a
//! trampoline, and there is exactly one, in [`method_proc`].
//!
//! # The three argc conventions
//!
//! MRI's `argc` argument is not an arity, it is a shape:
//!
//! | `argc` | The C function is |
//! |---|---|
//! | `0..=15` | `VALUE (*)(VALUE self, VALUE a1, ..., VALUE aN)` |
//! | `-1` | `VALUE (*)(int argc, VALUE *argv, VALUE self)` |
//! | `-2` | `VALUE (*)(VALUE self, VALUE args_array)` |
//!
//! All three are here. The fixed-arity form is a `match` over sixteen arms
//! because each one is a different function type, and transmuting to the
//! widest and passing garbage for the rest would be a real ABI violation
//! rather than the harmless one the stubs make -- these functions RUN, and
//! read every argument they declare.
//!
//! # What wraps every call
//!
//! A trampoline is a Ruby-to-C boundary, so it does what every one of them
//! does: push a [`super::scope::Scope`] so the arguments' handles outlive the
//! call, and run inside [`super::unwind::protect`] so an `rb_raise` from deep
//! inside the extension comes back as an `Err` instead of flying past Rust
//! frames.

use super::convert::{to_value, value_of};
use super::scope::Scope;
use super::symbol::{Id, symbol_of};
use super::value::{self, Value};
use std::ffi::{c_char, c_int, c_void};
use zeo_rt::dispatch::ClassId;
use zeo_rt::{RProc, RubyValue, Signal, Symbol};

/// The widest fixed-arity shape MRI accepts.
const MAX_FIXED_ARITY: c_int = 15;
/// `VALUE (*)(int argc, VALUE *argv, VALUE self)`.
const ARGC_VARIADIC: c_int = -1;
/// `VALUE (*)(VALUE self, VALUE args)`.
const ARGC_ARRAY: c_int = -2;

/// An untyped C method body. The real type is decided by `argc`, and
/// [`call_c`] is the only place it is recovered.
pub type MethodPtr = *const c_void;

/// # Safety
///
/// `p` must be a NUL-terminated C string.
unsafe fn cname(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: the caller's contract.
    unsafe { String::from_utf8_lossy(std::ffi::CStr::from_ptr(p).to_bytes()).into_owned() }
}

/// Call `f` with `args` in whichever shape `argc` names.
///
/// # Safety
///
/// `f` must be a C function of exactly the shape `argc` describes, and every
/// `VALUE` in `args` must be live. Both come from the extension's own
/// `rb_define_method` call.
unsafe fn call_c(f: MethodPtr, argc: c_int, this: Value, args: &[Value]) -> Value {
    /// One `Value` per repetition, discarding the name.
    macro_rules! arg_ty {
        ($_name:ident) => {
            Value
        };
    }
    macro_rules! fixed {
        ($($n:literal => ($($a:ident),*),)*) => {
            match argc {
                $($n => {
                    // SAFETY: the caller's contract -- `argc` IS the shape.
                    // One `Value` parameter per name in the arm's list;
                    // `arg_ty!` discards the name and keeps the count.
                    let f: unsafe extern "C-unwind" fn(Value $(, arg_ty!($a))*) -> Value =
                        unsafe { std::mem::transmute(f) };
                    let [$($a),*] = <[Value; $n]>::try_from(args)
                        .expect("the arity guard already counted these");
                    unsafe { f(this $(, $a)*) }
                })*
                _ => unreachable!("call_c reached with an unhandled argc {argc}"),
            }
        };
    }
    if argc == ARGC_VARIADIC {
        // SAFETY: the caller's contract.
        let f: unsafe extern "C-unwind" fn(c_int, *const Value, Value) -> Value =
            unsafe { std::mem::transmute(f) };
        return unsafe { f(args.len() as c_int, args.as_ptr(), this) };
    }
    fixed! {
        0 => (),
        1 => (a),
        2 => (a, b),
        3 => (a, b, c),
        4 => (a, b, c, d),
        5 => (a, b, c, d, e),
        6 => (a, b, c, d, e, f6),
        7 => (a, b, c, d, e, f6, g),
        8 => (a, b, c, d, e, f6, g, h),
        9 => (a, b, c, d, e, f6, g, h, i),
        10 => (a, b, c, d, e, f6, g, h, i, j),
        11 => (a, b, c, d, e, f6, g, h, i, j, k),
        12 => (a, b, c, d, e, f6, g, h, i, j, k, l),
        13 => (a, b, c, d, e, f6, g, h, i, j, k, l, m),
        14 => (a, b, c, d, e, f6, g, h, i, j, k, l, m, n),
        15 => (a, b, c, d, e, f6, g, h, i, j, k, l, m, n, o),
    }
}

/// The three shapes MRI accepts, and nothing else. A predicate rather than a
/// `Result`: building the `ArgumentError` needs the class registry, and this
/// is the half that can be checked without one.
fn legal_argc(argc: c_int) -> bool {
    (ARGC_ARRAY..=MAX_FIXED_ARITY).contains(&argc)
}

fn bad_argc(argc: c_int) -> Signal {
    zeo_rt::builtins::arg_error!("arity out of range: {argc} for -2..{MAX_FIXED_ARITY}")
}

/// What a backtrace calls a C method: `Foo#bar`, `Foo.bar` for one on a
/// class's singleton, and the bare name on any other object's.
pub(super) fn frame_label(owner: ClassId, name: Symbol) -> String {
    let class = zeo_rt::dispatch::class_name(owner).unwrap_or_default();
    match class
        .strip_prefix("#<Class:")
        .and_then(|c| c.strip_suffix('>'))
    {
        Some(of) if of.starts_with("#<") => name.to_string(),
        Some(of) => format!("{of}.{name}"),
        None => format!("{class}#{name}"),
    }
}

/// [`frame_label`] for `obj`'s own singleton method.
fn singleton_label(obj: &RubyValue, name: Symbol) -> String {
    match obj {
        RubyValue::Class(cid) => {
            let class = zeo_rt::dispatch::class_name(*cid).unwrap_or_default();
            format!("{class}.{name}")
        }
        _ => name.to_string(),
    }
}

/// The `RProc` zeo's dispatch installs for a C method body. `label` is the
/// name its frame carries: a backtrace prints it, and `rb_frame_this_func`
/// reads the method's name back out of it, which is how `RETURN_ENUMERATOR`
/// names the method the enumerator will call.
///
/// # Safety
///
/// `f` must be a C function of the shape `argc` names, and must live as long
/// as the process -- which is true of every function in a loaded extension.
pub unsafe fn method_proc(f: MethodPtr, argc: c_int, label: &str) -> Result<RProc, Signal> {
    if !legal_argc(argc) {
        return Err(bad_argc(argc));
    }
    // `usize` rather than the pointer, so the closure is `Send + Sync`. The
    // function lives in the extension's image for the life of the process.
    let addr = f as usize;
    let label = zeo_rt::frames::intern_label(label);
    Ok(zeo_rt::rproc::ProcBuilder::from_rust(
        move |recv, args, block| {
            let _c_frame = zeo_rt::frames::synthetic_c_frame(label);
            let scope = Scope::enter();
            // `rb_yield` reads the FRAME's block, and this trampoline IS the
            // C method's frame.
            let _block = super::call::BlockFrame::enter(block.clone());
            // `rb_call_super` reads the receiver from here.
            // Keywords arrive as a marked Hash. The frame remembers them for
            // `rb_keyword_given_p`, and the body gets a Hash like any other:
            // passing it on makes it positional, as in MRI.
            let keywords = matches!(args.last(), Some(RubyValue::Hash(h))
                if zeo_rt::value::collections::hash_is_kwargs(h));
            let _frame = super::call::MethodFrame::enter(recv.clone(), keywords);
            let unmarked;
            let args = if keywords {
                let mut own = args.to_vec();
                zeo_rt::value::collections::unmark_kwargs_tail(&mut own);
                unmarked = own;
                &unmarked[..]
            } else {
                args
            };
            let this = to_value(recv)?;
            let raw: Vec<Value> = args.iter().map(to_value).collect::<Result<_, _>>()?;

            // MRI checks the count itself for a fixed-arity body; the C
            // function reads exactly `argc` arguments and reading a missing
            // one is what a wrong count would do.
            if argc >= 0 && raw.len() != argc as usize {
                return Err(zeo_rt::dispatch::wrong_arity(raw.len(), &argc.to_string()));
            }

            let (fixed, packed);
            let (argc, args) = if argc == ARGC_ARRAY {
                packed = [to_value(&RubyValue::Array(
                    zeo_rt::value::collections::array_new(args.to_vec()),
                ))?];
                (1, &packed[..])
            } else {
                fixed = raw;
                (argc, &fixed[..])
            };

            let out = super::unwind::protect(|| {
                // SAFETY: the caller of `method_proc` promised the shape, and
                // every `VALUE` here was pinned two statements ago.
                unsafe { call_c(addr as MethodPtr, argc, this, args) }
            })?;
            // The answer has to outlive this scope's pop, and the pop is the
            // `drop(scope)` on the next line.
            scope.keep(out);
            let answer = unsafe { value_of(out) };
            drop(scope);
            Ok(answer)
        },
        RubyValue::Nil,
        argc,
        true,
    )
    .build())
}

/// Which classes got a C allocator, and which one.
///
/// `rb_get_alloc_func` is the only reader, and it answers null for a class
/// that has none -- which is how a caller tells a C-allocated class from a
/// plain Ruby one.
static ALLOC_FUNCS: parking_lot::Mutex<Option<zeo_rt::FMap<u32, usize>>> =
    parking_lot::Mutex::new(None);

/// Run a class's C allocator, if it has one. `dispatch::allocate_of` asks,
/// through the runtime's hook, which has already paid the one relaxed load
/// (`capi_hooks::any_alloc_func`) that keeps a program with no extension
/// off this map.
///
/// A raise from inside the allocator travels: it is an ordinary Ruby raise
/// by the time it leaves `protect`, which is what a `rescue` around
/// `Foo.new` expects.
pub fn c_allocate(owner: ClassId) -> Result<Option<RubyValue>, Signal> {
    let Some(addr) = resolved_alloc_func(owner) else {
        return Ok(None);
    };
    if addr == ALLOC_UNDEF {
        return Err(zeo_rt::builtins::type_error!(
            "allocator undefined for {}",
            zeo_rt::dispatch::class_name(owner).unwrap_or_else(|| format!("#<Class:{}>", owner.0))
        ));
    }
    let scope = Scope::enter();
    let this = to_value(&RubyValue::Class(owner))?;
    // SAFETY: the extension registered this function for exactly this call,
    // and it lives in the loaded image for the life of the process.
    let out = super::unwind::protect(|| {
        let f: unsafe extern "C-unwind" fn(Value) -> Value =
            unsafe { std::mem::transmute(addr as *const c_void) };
        unsafe { f(this) }
    });
    let v = out?;
    scope.keep(v);
    Ok(Some(unsafe { value_of(v) }))
}

fn remember_alloc_func(owner: ClassId, addr: usize) {
    ALLOC_FUNCS
        .lock()
        .get_or_insert_with(zeo_rt::FMap::default)
        .insert(owner.0, addr);
    zeo_rt::capi_hooks::note_alloc_func();
}

/// `rb_undef_alloc_func`'s mark in [`ALLOC_FUNCS`]: allocation refuses at
/// this class even when a class above still defines an allocator.
pub(super) const ALLOC_UNDEF: usize = 0;

/// The nearest registration on `owner`'s CLASS chain -- CRuby's
/// `rb_get_alloc_func` walk. zlib is the shape that needs it: the gem undefs
/// the allocator on `ZStream` and defines one on each subclass, so both the
/// definitions and the undef only mean anything relative to the chain.
fn resolved_alloc_func(owner: ClassId) -> Option<usize> {
    let guard = ALLOC_FUNCS.lock();
    let map = guard.as_ref()?;
    if let Some(&a) = map.get(&owner.0) {
        return Some(a);
    }
    for &anc in zeo_rt::dispatch::ancestors_of_value(owner).iter() {
        if anc == owner || zeo_rt::dispatch::class_is_module(anc).unwrap_or(true) {
            continue;
        }
        if let Some(&a) = map.get(&anc.0) {
            return Some(a);
        }
    }
    None
}

/// The allocator `owner` allocates with (its own or an inherited one), or
/// null -- for a class with none, and for one whose nearest registration is
/// `rb_undef_alloc_func`'s, which is what CRuby's own walk answers there.
pub(super) fn alloc_func_of(owner: ClassId) -> *const c_void {
    match resolved_alloc_func(owner) {
        Some(a) if a != ALLOC_UNDEF => a as *const c_void,
        _ => std::ptr::null(),
    }
}

/// Whether `owner` allocates through the C registry, WITHOUT running it --
/// what `dispatch::constructor_of` asks to decide whose `Class#new` this is.
/// An undef counts: its `new` must reach [`c_allocate`] to raise CRuby's
/// TypeError.
pub fn has_alloc_func(owner: ClassId) -> bool {
    resolved_alloc_func(owner).is_some()
}

/// # Safety
///
/// `v` must be a live `VALUE` naming a Class or Module.
unsafe fn as_class(v: Value) -> Result<ClassId, Signal> {
    match unsafe { value_of(v) } {
        RubyValue::Class(cid) => Ok(cid),
        other => Err(zeo_rt::builtins::wrong_arg_type(&other, "Class/Module")),
    }
}

fn install(owner: ClassId, name: Symbol, body: RProc) -> Result<(), Signal> {
    zeo_rt::runtime_meta::runtime_define_method(owner, name, body)?;
    Ok(())
}

/// Mint a class and give it a name and a home, the way `rb_define_class_id_under`
/// does: the constant is what makes it findable, and the name is what
/// `#inspect` prints.
pub(super) fn new_class(
    outer: ClassId,
    name: &str,
    superclass: Option<RubyValue>,
) -> Result<Value, Signal> {
    // MRI REOPENS: `rb_define_class` answers the existing constant when it
    // is already a class. Every gem whose Ruby half and C half share a
    // namespace depends on that -- creating a second class would leave the
    // constant pointing at whichever half ran last, and the other half's
    // methods invisible.
    if let Some(existing) = reopen_target(outer, name)? {
        return to_value(&existing);
    }
    let cls = zeo_rt::runtime_meta::runtime_class_new(superclass, None)?;
    if let RubyValue::Class(cid) = &cls {
        let full = qualified(outer, name);
        zeo_rt::runtime_meta::name_runtime_class_if_anonymous(*cid, &full);
        zeo_rt::constants::const_set(outer.0, name, cls.clone());
    }
    to_value(&cls)
}

/// The class `outer::name` already names, for `new_class`/`new_module` to
/// REOPEN rather than mint a second one.
///
/// Two sources, because zeo stores a class's home two ways -- the same split
/// `Module#constants` reads. An ordinary `Foo = Class.new` lands in the
/// constant table; a COMPILED `class Foo; class Bar; end; end` is registered
/// by its qualified NAME and never reaches that table, because codegen
/// resolves `Foo::Bar` statically.
///
/// Reading only the constant table minted a second class for every compiled
/// namespace a C extension also writes to: `rb_define_class_under(mPB,
/// "Engine", ...)` answered a fresh id, the extension's rows went there, and
/// the program's own `PB::Engine` -- folded to the compiled id -- had none of
/// them. bcrypt is the corpus case (`BCrypt::Engine.__bc_salt`).
///
/// A pending `autoload` of the name runs first, as in MRI: the C half reopens
/// what the Ruby file defines, superclass included.
fn reopen_target(outer: ClassId, name: &str) -> Result<Option<RubyValue>, Signal> {
    zeo_rt::features::run_pending_autoload(outer.0, name)?;
    if let Some(existing @ RubyValue::Class(_)) = zeo_rt::constants::const_get_own(outer.0, name) {
        return Ok(Some(existing));
    }
    let full = qualified(outer, name);
    let Some(cid) = zeo_rt::dispatch::registered_class_id_by_name(&full) else {
        return Ok(None);
    };
    // The define MAKES it exist, so a class still concealed (its compiled body
    // has not run) is revealed here, exactly as `rb_define_class_under` makes
    // one exist in CRuby. Its own body reopens it when it runs.
    zeo_rt::constants::reveal_class(cid.0);
    Ok(Some(RubyValue::Class(cid)))
}

fn qualified(outer: ClassId, name: &str) -> String {
    match zeo_rt::dispatch::class_name(outer) {
        Some(o) if outer != zeo_abi::OBJECT_CLASS => format!("{o}::{name}"),
        _ => name.to_string(),
    }
}

crate::cext_fn! {
    /// `rb_define_class(name, super)` -- a top-level class, so its home is
    /// `Object`, which is where a top-level constant lives in ruby too.
    fn rb_define_class(name: *const c_char, superclass: Value) -> Value {
        let name = unsafe { cname(name) };
        let sup = unsafe { value_of(superclass) };
        new_class(zeo_abi::OBJECT_CLASS, &name, Some(sup))
    }

    fn rb_define_class_under(outer: Value, name: *const c_char, superclass: Value) -> Value {
        let outer = unsafe { as_class(outer)? };
        let name = unsafe { cname(name) };
        let sup = unsafe { value_of(superclass) };
        new_class(outer, &name, Some(sup))
    }

    fn rb_define_module(name: *const c_char) -> Value {
        let name = unsafe { cname(name) };
        new_module(zeo_abi::OBJECT_CLASS, &name)
    }

    fn rb_define_module_under(outer: Value, name: *const c_char) -> Value {
        let outer = unsafe { as_class(outer)? };
        let name = unsafe { cname(name) };
        new_module(outer, &name)
    }

    fn rb_define_method(klass: Value, name: *const c_char, f: MethodPtr, argc: c_int) -> () {
        let owner = unsafe { as_class(klass)? };
        let name = Symbol::intern(&unsafe { cname(name) });
        install(owner, name, unsafe { method_proc(f, argc, &frame_label(owner, name))? })
    }

    fn rb_define_private_method(klass: Value, name: *const c_char, f: MethodPtr, argc: c_int) -> () {
        let owner = unsafe { as_class(klass)? };
        let sym = Symbol::intern(&unsafe { cname(name) });
        install(owner, sym, unsafe { method_proc(f, argc, &frame_label(owner, sym))? })?;
        zeo_rt::runtime_meta::runtime_set_visibility(
            owner,
            &[RubyValue::Symbol(sym)],
            zeo_rt::dispatch::MethodVisibility::Private,
        )?;
        Ok(())
    }

    fn rb_define_protected_method(klass: Value, name: *const c_char, f: MethodPtr, argc: c_int) -> () {
        let owner = unsafe { as_class(klass)? };
        let sym = Symbol::intern(&unsafe { cname(name) });
        install(owner, sym, unsafe { method_proc(f, argc, &frame_label(owner, sym))? })?;
        zeo_rt::runtime_meta::runtime_set_visibility(
            owner,
            &[RubyValue::Symbol(sym)],
            zeo_rt::dispatch::MethodVisibility::Protected,
        )?;
        Ok(())
    }

    fn rb_define_singleton_method(obj: Value, name: *const c_char, f: MethodPtr, argc: c_int) -> () {
        let recv = unsafe { value_of(obj) };
        let sym = Symbol::intern(&unsafe { cname(name) });
        zeo_rt::runtime_meta::runtime_define_singleton_method(
            &recv,
            sym,
            unsafe { method_proc(f, argc, &singleton_label(&recv, sym))? },
        )?;
        Ok(())
    }

    /// `rb_define_alias(klass, new, old)`. Note the argument order: MRI puts
    /// the NEW name first, the opposite of `alias_method`'s C spelling in
    /// several other engines.
    fn rb_define_alias(klass: Value, new: *const c_char, old: *const c_char) -> () {
        let owner = unsafe { as_class(klass)? };
        let new = Symbol::intern(&unsafe { cname(new) });
        let old = Symbol::intern(&unsafe { cname(old) });
        zeo_rt::runtime_meta::runtime_alias_method(owner, new, old)?;
        Ok(())
    }

    fn rb_define_const(klass: Value, name: *const c_char, val: Value) -> () {
        let owner = unsafe { as_class(klass)? };
        let name = unsafe { cname(name) };
        zeo_rt::constants::const_set(owner.0, &name, unsafe { value_of(val) });
        Ok(())
    }

    /// An extension writes `rb_ivar_set(self, rb_intern("@x"), v)`, so the
    /// `ID` already carries the `@`. `instance_variable_get` wants the same
    /// spelling, so the symbol passes straight through.
    /// `rb_define_alloc_func(klass, f)`. The allocator runs for `Klass.new`
    /// before `initialize`, and is how a TypedData class gets its struct.
    ///
    /// It is RECORDED rather than installed as a singleton `allocate`.
    /// Installing one worked for a class the C half created and only that:
    /// `msgpack` reopens `MessagePack::Factory` in Ruby, so zeo registers the
    /// class at compile time and `Factory.new` binds to the registered
    /// allocator -- a plain object, which the very next `RTYPEDDATA_DATA`
    /// rejects. `dispatch::allocate_of` is the one funnel every path reaches,
    /// so that is where the answer belongs.
    fn rb_define_alloc_func(klass: Value, f: unsafe extern "C-unwind" fn(Value) -> Value) -> () {
        let owner = unsafe { as_class(klass)? };
        remember_alloc_func(owner, f as usize);
        Ok(())
    }

    /// Recorded as DATA, not as a refusing `new` -- a singleton method here
    /// shadowed `Class#new` for every SUBCLASS, where CRuby's undef is a
    /// per-class mark the chain walk stops at (see [`resolved_alloc_func`]).
    fn rb_undef_alloc_func(klass: Value) -> () {
        let owner = unsafe { as_class(klass)? };
        remember_alloc_func(owner, ALLOC_UNDEF);
        Ok(())
    }

    fn rb_ivar_get(obj: Value, id: Id) -> Value {
        let recv = unsafe { value_of(obj) };
        to_value(&super::object::ivar_read(&recv, symbol_of(id).name_str())?)
    }

    fn rb_ivar_set(obj: Value, id: Id, val: Value) -> Value {
        let recv = unsafe { value_of(obj) };
        super::object::ivar_write(&recv, symbol_of(id).name_str(), unsafe { value_of(val) })?;
        Ok(val)
    }
}

pub(super) fn new_module(outer: ClassId, name: &str) -> Result<Value, Signal> {
    // Reopen, for the reason `new_class` states.
    if let Some(existing) = reopen_target(outer, name)? {
        return to_value(&existing);
    }
    let m = zeo_rt::runtime_meta::runtime_module_new(None)?;
    if let RubyValue::Class(cid) = &m {
        let full = qualified(outer, name);
        zeo_rt::runtime_meta::name_runtime_class_if_anonymous(*cid, &full);
        zeo_rt::constants::const_set(outer.0, name, m.clone());
    }
    to_value(&m)
}

/// `Qnil`'s spelling, for the `-> ()` entries above whose C prototype is
/// `void`.
const _: () = assert!(value::Q_NIL == 0x04);

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C-unwind" fn zero_args(_self: Value) -> Value {
        value::fixnum(100)
    }
    unsafe extern "C-unwind" fn two_args(_self: Value, a: Value, b: Value) -> Value {
        value::fixnum(value::fixnum_value(a) + value::fixnum_value(b))
    }
    unsafe extern "C-unwind" fn variadic(argc: c_int, argv: *const Value, _self: Value) -> Value {
        let mut sum = 0;
        for i in 0..argc {
            // SAFETY: the caller passed `argc` readable slots.
            sum += value::fixnum_value(unsafe { argv.offset(i as isize).read() });
        }
        value::fixnum(sum)
    }

    /// Each fixed arity is a different C function type, so the transmute has
    /// to pick the right one. Passing the widest and hoping is what this
    /// arm-per-arity `match` exists to avoid.
    #[test]
    fn each_argc_shape_reaches_the_c_function() {
        let _scope = Scope::enter();
        let this = value::Q_NIL;
        assert_eq!(
            unsafe { call_c(zero_args as MethodPtr, 0, this, &[]) },
            value::fixnum(100)
        );
        assert_eq!(
            unsafe {
                call_c(
                    two_args as MethodPtr,
                    2,
                    this,
                    &[value::fixnum(2), value::fixnum(3)],
                )
            },
            value::fixnum(5)
        );
        assert_eq!(
            unsafe {
                call_c(
                    variadic as MethodPtr,
                    ARGC_VARIADIC,
                    this,
                    &[value::fixnum(1), value::fixnum(2), value::fixnum(4)],
                )
            },
            value::fixnum(7)
        );
    }

    #[test]
    fn an_argc_outside_the_three_shapes_refuses() {
        assert!(!legal_argc(16), "16 is past MRI's widest fixed arity");
        assert!(!legal_argc(-3), "-3 is not one of the two negative shapes");
        for argc in [ARGC_ARRAY, ARGC_VARIADIC, 0, MAX_FIXED_ARITY] {
            assert!(legal_argc(argc), "argc {argc} was refused");
            assert!(unsafe { method_proc(zero_args as MethodPtr, argc, "T#m") }.is_ok());
        }
    }

    /// A trampoline is a Ruby-to-C boundary, so it must release the handles
    /// it pinned for the arguments -- otherwise every call to a C method
    /// leaks one per argument, for the life of the process.
    #[test]
    fn a_call_releases_the_handles_it_pinned_for_its_arguments() {
        let before = super::super::handles::live_count();
        let p = unsafe { method_proc(two_args as MethodPtr, 2, "T#m") }.expect("argc 2 is legal");
        let out = p.call(&[RubyValue::Int(20), RubyValue::Int(22)]);
        assert!(matches!(out, Ok(RubyValue::Int(42))), "got {out:?}");
        assert_eq!(
            super::super::handles::live_count(),
            before,
            "the trampoline leaked a handle"
        );
    }

    /// A fixed-arity C body reads exactly `argc` slots. Handing it fewer is
    /// what a missing arity check would turn into a read of whatever was in
    /// the register, so the count is checked before the call.
    ///
    /// `raise_error` panics with the message registry-less, which is its
    /// documented unit-test behaviour and what makes the refusal visible.
    #[test]
    #[should_panic(expected = "ArgumentError: wrong number of arguments")]
    fn a_wrong_argument_count_raises_rather_than_reading_a_missing_slot() {
        let p = unsafe { method_proc(two_args as MethodPtr, 2, "T#m") }.expect("argc 2 is legal");
        let _ = p.call(&[RubyValue::Int(1)]);
    }

    // What the C body under test saw on the frame while it ran.
    thread_local! {
        static SEEN: std::cell::RefCell<Option<RubyValue>> =
            const { std::cell::RefCell::new(None) };
    }

    /// `rb_call_super` names no receiver, so it reads the running frame's --
    /// and only the trampoline can park one. A hard-coded `main` would walk
    /// `main`'s ancestors instead of the receiver's.
    ///
    /// io-console writes `IO#tty?` as a C body that is nothing but
    /// `rb_call_super(0, 0)`, in a module PREPENDED to `IO`. With `main` as
    /// the receiver that raises `no superclass method 'tty?' for main`. What
    /// the frame carries is the whole of the rule, so that is what is
    /// checked here; the end-to-end half needs a loaded extension.
    #[test]
    fn a_c_method_frame_carries_its_receiver_for_rb_call_super() {
        unsafe extern "C-unwind" fn seen(this: Value) -> Value {
            SEEN.with_borrow_mut(|s| *s = super::super::call::current_receiver());
            this
        }

        assert!(
            super::super::call::current_receiver().is_none(),
            "a receiver outlived an earlier call"
        );
        let p = unsafe { method_proc(seen as MethodPtr, 0, "T#m") }.expect("argc 0 is legal");
        assert!(p.call(&[]).is_ok(), "the trampoline refused");
        // The trampoline's own receiver, NOT `main`.
        assert!(
            SEEN.with_borrow(Option::is_some),
            "the body found no receiver on the frame"
        );
        assert!(
            super::super::call::current_receiver().is_none(),
            "the frame outlived its call"
        );
    }

    /// zlib's shape: `rb_undef_alloc_func` on a class is a per-class MARK the
    /// resolution answers, not a refusing `new` -- so it neither shadows a
    /// subclass's own allocator nor hands `rb_get_alloc_func` a callable.
    /// (The chain half of the walk needs a class registry, so the live probe
    /// through the C zlib gem is its proof.)
    #[test]
    fn an_undef_mark_is_data_the_resolution_answers() {
        super::remember_alloc_func(zeo_abi::NUMERIC_CLASS, 0xbeef);
        assert!(super::has_alloc_func(zeo_abi::NUMERIC_CLASS));
        assert!(!super::alloc_func_of(zeo_abi::NUMERIC_CLASS).is_null());
        super::remember_alloc_func(zeo_abi::INTEGER_CLASS, super::ALLOC_UNDEF);
        assert!(super::has_alloc_func(zeo_abi::INTEGER_CLASS));
        assert_eq!(
            super::resolved_alloc_func(zeo_abi::INTEGER_CLASS),
            Some(super::ALLOC_UNDEF)
        );
        assert!(super::alloc_func_of(zeo_abi::INTEGER_CLASS).is_null());
        assert!(super::alloc_func_of(zeo_abi::STRING_CLASS).is_null());
    }
}
