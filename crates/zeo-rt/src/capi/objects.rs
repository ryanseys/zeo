//! Compiled-object allocation and slot-indexed ivar access -- the
//! `CompiledObject`/`LAYOUTS` surface.

use super::dispatch::status_out;
use crate::compiled_object::{self, CompiledObject};
use crate::{RubyValue, Signal, Symbol};
use zeo_abi::ClassId;
use zeo_abi::abi::{STATUS_OK, STATUS_SIGNAL};

/// A fresh, `initialize`-less instance of compiled class `cid` (`Class#
/// allocate`'s storage half; `zeo_rt_class_new_instance` is the `new`
/// path). A class without a `LAYOUTS` row is an internal compiler error --
/// only classes `register_program` described allocate here.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_object_alloc(cid: u32, out: *mut RubyValue) {
    let id = ClassId(cid);
    let layout = compiled_object::alloc_layout_of(id)
        .unwrap_or_else(|| panic!("zeo_rt_object_alloc: no layout registered for class {cid}"));
    let v = RubyValue::Object(CompiledObject::alloc(id, layout));
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// `Object.new` -- a bare sentinel instance of the runtime root, whose
/// container holds no ivar layout at all (top-level `def`s are free
/// functions). Each call mints a fresh `Arc`, so identity is distinct --
/// the sentinel idiom's whole point.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_object_new_sentinel(out: *mut RubyValue) {
    let v = crate::Object::new_value();
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// `Class#new` for a compiled class: allocate, then run `initialize` (if
/// any ancestor defines one; with none, arguments are rejected as CRuby's
/// zero-arity `Object#initialize` would).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_class_new_instance(
    cid: u32,
    argv: *const RubyValue,
    argc: usize,
    blk: *mut RubyValue,
    out: *mut RubyValue,
) -> i32 {
    let id = ClassId(cid);
    // A C extension may have called `rb_define_alloc_func` on this class
    // AFTER it was compiled -- `msgpack` reopens `MessagePack::Factory` in
    // Ruby, so the call site is bound to the compiled allocator while the
    // object has to be a TypedData. The emitter's gate is a compile-time
    // decision and cannot see a run-time `Init_`, so the interception is
    // here, at the one entry every static `Foo.new` reaches.
    if let Some(alloc) = crate::capi_hooks::c_allocate(id) {
        let args = if argc == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(argv, argc) }
        };
        let block = if blk.is_null() {
            None
        } else {
            super::leakcheck::consumed(unsafe { &*blk });
            Some(unsafe { std::ptr::read(blk) })
        };
        let init = ||
            crate::dispatch::send_value(&alloc, crate::Symbol::intern("initialize"), args, block)
                .map(|_| alloc);
        return status_out(init, out);
    }
    // A `None` with a parked signal is a REFUSAL (an undef'd allocator, or a
    // raise inside one), not an invitation to allocate the compiled shape.
    if let Some(sig) = crate::signal::take_pending() {
        return status_out(|| Err(sig), out);
    }
    let layout = match compiled_object::layout_of(id) {
        Some(l) => l,
        None => panic!("zeo_rt_class_new_instance: no layout registered for class {cid}"),
    };
    let args = if argc == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(argv, argc) }
    };
    let block = if blk.is_null() {
        None
    } else {
        super::leakcheck::consumed(unsafe { &*blk });
        Some(unsafe { std::ptr::read(blk) })
    };
    let obj = CompiledObject::alloc(id, layout);
    let init = || {
        crate::dispatch::run_initialize(id, &obj, args, block)?;
        Ok(RubyValue::Object(obj))
    };
    status_out(init, out)
}

/// [`zeo_rt_class_new_instance`] behind a per-site [`ClassNewSite`] cache:
/// a hit skips the `LAYOUTS` lock and the `initialize` ancestor walk. The
/// C-extension `rb_define_alloc_func` interception stays FIRST and outside
/// the cache -- an `Init_` can run at any time, so that probe must stay a
/// per-call question (it is one relaxed load when no extension registered
/// an allocator).
///
/// [`ClassNewSite`]: crate::dispatch::ClassNewSite
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_class_new_instance_cached(
    site: &'static crate::dispatch::ClassNewSite,
    cid: u32,
    argv: *const RubyValue,
    argc: usize,
    blk: *mut RubyValue,
    out: *mut RubyValue,
) -> i32 {
    let id = ClassId(cid);
    if let Some(alloc) = crate::capi_hooks::c_allocate(id) {
        let (args, block) = unsafe { super::dispatch::call_views(argv, argc, blk) };
        let init = ||
            crate::dispatch::send_value(&alloc, crate::Symbol::intern("initialize"), args, block)
                .map(|_| alloc);
        return status_out(init, out);
    }
    let (args, block) = unsafe { super::dispatch::call_views(argv, argc, blk) };
    status_out(
        || crate::dispatch::class_new_cached(site, id, args, block),
        out,
    )
}

/// Read one ivar by its compile-time slot index. The receiver is always a
/// compiled `Object` (the emitter's static-self guarantee).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_ivar_get_slot(
    obj: *const RubyValue,
    slot: usize,
    out: *mut RubyValue,
) {
    let recv = unsafe { &*obj };
    let v = match recv {
        RubyValue::Object(o) => match o.ivar_slot_get(slot) {
            Some(v) => v,
            None => slotless_ivar_get(recv, slot),
        },
        other => {
            debug_assert!(false, "ivar_get_slot on a non-object receiver: {other:?}");
            RubyValue::Nil
        }
    };
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// A C-allocated instance of a compiled class has no slot storage; its ivars
/// live in the name-keyed store.
#[cold]
#[inline(never)]
fn slotless_ivar_get(recv: &RubyValue, slot: usize) -> RubyValue {
    match crate::dispatch::slot_ivar_name(recv.class_id(), slot) {
        Some(name) => crate::dispatch::ivar_get_dyn(recv, name),
        None => RubyValue::Nil,
    }
}

/// Write one ivar by slot, with the frozen check inside (a frozen receiver
/// raises `FrozenError` and the value at `v` is released, not stored --
/// either way the slot at `v` is dead afterward).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_ivar_set_slot(
    obj: *const RubyValue,
    slot: usize,
    v: *mut RubyValue,
) -> i32 {
    let recv = unsafe { &*obj };
    super::leakcheck::consumed(unsafe { &*v });
    let value = unsafe { std::ptr::read(v) };
    if let Err(sig) = crate::builtins::check_frozen(recv) {
        crate::signal::set_pending(sig);
        return STATUS_SIGNAL;
    }
    match recv {
        RubyValue::Object(o) => {
            if let Err(value) = o.ivar_slot_set(slot, value) {
                // No slot storage (a C-allocated instance of a compiled
                // class): the write must LAND, in the name-keyed store.
                let landed = crate::dispatch::slot_ivar_name(o.class_id(), slot)
                    .map(|name| crate::dispatch::ivar_set_dyn(recv, name, value));
                if let Some(Err(sig)) = landed {
                    crate::signal::set_pending(sig);
                    return STATUS_SIGNAL;
                }
            }
        }
        other => debug_assert!(false, "ivar_set_slot on a non-object receiver: {other:?}"),
    }
    STATUS_OK
}

/// Guarded accessor READ: the emitter proved at COMPILE time that class
/// `cid` resolves `sym` to a public ivar-slot reader at `slot`. The fast
/// arm runs under the conditions a cached send trusts -- gates quiet
/// (no runtime definition, no move anywhere), the class not patched,
/// and the receiver's class exactly `cid` -- and reads the slot with no
/// dispatch, no trampoline, no frame (an attr row is iseq-less in CRuby
/// too). Anything else takes the full explicit send, visibility barrier
/// and all: a subclass instance is slower, never wrong.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_attr_read(
    recv: *const RubyValue,
    cid: u32,
    slot: usize,
    sym: u32,
    caller: u32,
    out: *mut RubyValue,
) -> i32 {
    let r = unsafe { &*recv };
    let gates = crate::runtime_meta::gates();
    if !crate::runtime_meta::gates_cache_off(gates, zeo_abi::ClassId(cid))
        && !crate::runtime_meta::gates_moved(gates)
        && let RubyValue::Object(o) = r
        && o.class_id().0 == cid
        && let Some(v) = o.ivar_slot_get(slot)
    {
        super::leakcheck::created(&v);
        unsafe { out.write(v) };
        return zeo_abi::abi::STATUS_OK;
    }
    let name = crate::Symbol::from_u32(sym);
    status_out(
        || crate::dispatch::send_value_explicit_in(0, r, name, &[], None, caller),
        out,
    )
}

/// Guarded accessor WRITE -- [`zeo_rt_attr_read`]'s twin for an
/// `attr_writer`-GENERATED row (a hand-written writer never nominates:
/// its raise carries its own frame). `v` is BORROWED; the fast arm
/// stores a clone after the frozen check and answers `v` (the
/// assignment expression's value), both exactly what the trampolined
/// row does.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_attr_write(
    recv: *const RubyValue,
    cid: u32,
    slot: usize,
    sym: u32,
    caller: u32,
    v: *const RubyValue,
    out: *mut RubyValue,
) -> i32 {
    let r = unsafe { &*recv };
    let value = unsafe { &*v };
    let gates = crate::runtime_meta::gates();
    if !crate::runtime_meta::gates_cache_off(gates, zeo_abi::ClassId(cid))
        && !crate::runtime_meta::gates_moved(gates)
        && let RubyValue::Object(o) = r
        && o.class_id().0 == cid
        && o.has_ivar_slots()
    {
        if let Err(sig) = crate::builtins::check_frozen(r) {
            crate::signal::set_pending(sig);
            return STATUS_SIGNAL;
        }
        let _ = o.ivar_slot_set(slot, value.clone());
        let vv = value.clone();
        super::leakcheck::created(&vv);
        unsafe { out.write(vv) };
        return zeo_abi::abi::STATUS_OK;
    }
    let name = crate::Symbol::from_u32(sym);
    status_out(
        || crate::dispatch::send_value_explicit_in(
            0,
            r,
            name,
            std::slice::from_ref(value),
            None,
            caller,
        ),
        out,
    )
}

/// The bare frozen guard (`FrozenError` channel), for the emitted write
/// paths whose storage is not a compiled-object slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_frozen_check(v: *const RubyValue) -> i32 {
    match crate::builtins::check_frozen(unsafe { &*v }) {
        Ok(()) => STATUS_OK,
        Err(sig) => {
            crate::signal::set_pending(sig);
            STATUS_SIGNAL
        }
    }
}

/// An uncached constant read on `owner` (0 = `Object`, the toplevel).
/// Miss = CRuby's `NameError: uninitialized constant <name>`. The cached
/// form takes a [`crate::constants::ConstSite`] (see below).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_get_at(
    owner: u32,
    name: *const u8,
    name_len: usize,
    out: *mut RubyValue,
) -> i32 {
    super::dispatch::caught(|| {
        let name = unsafe { super::str_slice(name, name_len) };
        match crate::constants::const_get(owner, name) {
            Some(v) => {
                super::leakcheck::created(&v);
                unsafe { out.write(v) };
                STATUS_OK
            }
            None => {
                crate::signal::set_pending(crate::builtins::name_error!(
                    "uninitialized constant {name}"
                ));
                STATUS_SIGNAL
            }
        }
    })
}

/// Whether `owner::name` still owes an `autoload` target -- `defined?`'s
/// answer for such a name is "constant" before anything loads, and asking
/// loads nothing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_autoload_pending(
    owner: u32,
    name: *const u8,
    name_len: usize,
) -> i8 {
    if !crate::builtins::rmodule::ANY_PENDING_AUTOLOAD.load(std::sync::atomic::Ordering::Relaxed) {
        return 0;
    }
    // SAFETY: compiled code passes a constant name it emitted, `name_len`
    // bytes of UTF-8 that outlive the call.
    let name = unsafe { super::str_slice(name, name_len) };
    i8::from(crate::builtins::rmodule::has_pending_autoload(owner, name))
}

/// Run the `autoload` target `owner::name` still owes, before the read that
/// asked for it resolves.
///
/// A constant a compiled-in unit provides is in the tables from startup, so
/// the read never misses and no `const_missing` hook can carry this. The
/// emitter therefore gates the read itself -- see `clif::expr`'s fold. The
/// gate is one relaxed load when the program declared no autoload.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_autoload_touch(
    owner: u32,
    name: *const u8,
    name_len: usize,
) -> i32 {
    super::dispatch::caught(|| {
        if !crate::builtins::rmodule::ANY_PENDING_AUTOLOAD.load(std::sync::atomic::Ordering::Relaxed) {
            return STATUS_OK;
        }
        let name = unsafe { super::str_slice(name, name_len) };
        match crate::builtins::rmodule::run_pending_autoload(owner, name) {
            Ok(()) => STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                STATUS_SIGNAL
            }
        }
    })
}

/// [`zeo_rt_autoload_touch`]'s value-keyed twin: the scope is a VALUE the
/// program just computed, not a class id the compiler resolved.
///
/// A read like `Demo::Thing::VALUE` whose scope is no compile-time class
/// reaches the runtime with the scope in hand and nothing else, so the
/// id-keyed form has nothing to be given. A non-class scope is not an
/// error here -- the read below reports it -- so this quietly does
/// nothing for one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_autoload_touch_value(
    scope: *const RubyValue,
    name: *const u8,
    name_len: usize,
) -> i32 {
    super::dispatch::caught(|| {
        if !crate::builtins::rmodule::ANY_PENDING_AUTOLOAD.load(std::sync::atomic::Ordering::Relaxed) {
            return STATUS_OK;
        }
        let RubyValue::Class(owner) = (unsafe { &*scope }) else {
            return STATUS_OK;
        };
        let name = unsafe { super::str_slice(name, name_len) };

        match crate::builtins::rmodule::run_pending_autoload(owner.0, name) {
            Ok(()) => STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                STATUS_SIGNAL
            }
        }
    })
}

/// A global variable read (`$foo`) from box `box_id`'s table. Never-assigned
/// = nil (Ruby's rule), so this is infallible. The `$!`/`$?` specials read
/// dedicated runtime slots and have their own entries below.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_gvar_get(
    box_id: u32,
    name: *const u8,
    name_len: usize,
    out: *mut RubyValue,
) {
    let name = unsafe { super::str_slice(name, name_len) };
    let v = crate::globals::global_get(box_id, name);
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// A global variable assignment. `v` is BORROWED (cloned into the table),
/// so the emitter's temporary keeps its own ownership. Fallible: read-only
/// globals and alias hooks raise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_gvar_assign(
    box_id: u32,
    name: *const u8,
    name_len: usize,
    v: *const RubyValue,
) -> i32 {
    super::dispatch::caught(|| {
        let name = unsafe { super::str_slice(name, name_len) };
        match crate::globals::global_assign(box_id, name, unsafe { &*v }.clone()) {
            Ok(()) => STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                STATUS_SIGNAL
            }
        }
    })
}

/// `$!` -- the exception currently being handled (the same slot a bare
/// `raise` re-raises), nil outside any rescue. NOT the `$foo` table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_gvar_err_info(out: *mut RubyValue) {
    let v = crate::current_exception().unwrap_or(RubyValue::Nil);
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// `$?` -- the last child's wait status (set by `system`/backticks), nil
/// until the first child runs. NOT the `$foo` table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_gvar_child_status(out: *mut RubyValue) {
    let v = crate::last_child_status();
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// A class variable read whose never-assigned answer is nil -- the
/// `@@x ||= v` read half. Every other read is the checked twin below.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_cvar_get(
    owner: u32,
    name: *const u8,
    name_len: usize,
    out: *mut RubyValue,
) {
    let name = unsafe { super::str_slice(name, name_len) };
    let v = crate::cvars::cvar_get(owner, name);
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// A class variable read: unassigned raises CRuby's NameError.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_cvar_get_checked(
    owner: u32,
    name: *const u8,
    name_len: usize,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    super::dispatch::status_out(|| crate::cvars::cvar_get_checked(owner, name), out)
}

/// A class variable write. `v` is BORROWED (cloned into the table).
/// Fallible: writing over a parent's cvar from a child raises.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_cvar_set(
    owner: u32,
    name: *const u8,
    name_len: usize,
    v: *const RubyValue,
) -> i32 {
    super::dispatch::caught(|| {
        let name = unsafe { super::str_slice(name, name_len) };
        match crate::cvars::cvar_set(owner, name, unsafe { &*v }.clone()) {
            Ok(()) => STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                STATUS_SIGNAL
            }
        }
    })
}

/// A constant assignment with its source location (what
/// `Module#const_source_location` reads back; a re-assignment warns and
/// restamps, exactly [`crate::constants::const_set_at`]'s contract).
/// `v` is BORROWED (cloned into the table); `file` must point at `.rodata`
/// (the `'static` the location table keeps).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_set_at(
    owner: u32,
    name: *const u8,
    name_len: usize,
    v: *const RubyValue,
    file: *const u8,
    file_len: usize,
    line: u32,
    box_id: u32,
) {
    let name = unsafe { super::str_slice(name, name_len) };
    let file = unsafe { super::static_str(file, file_len) };
    // The box the assignment was WRITTEN in, published for the write. A class
    // body is not a send, so the ambient box a send would have installed is
    // not set here -- without this a box's `class Array; C = 1; end` landed on
    // the shared record and main could read it.
    crate::boxes::in_box(box_id, || {
        crate::constants::const_set_at(owner, name, unsafe { &*v }.clone(), file, line);
    });
}

/// `private_constant :A` / `public_constant :A` running at its DOCUMENT
/// POSITION -- privacy is a run-time flag a later directive restores, and
/// a read written between the two must see what had run by then.
/// `owner` is the DEFINEE the directive names -- `self`, which in a class
/// body is the class.
///
/// # Safety
/// `owner` is a live value; `name` covers `name_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_visibility(
    owner: *const RubyValue,
    name: *const u8,
    name_len: usize,
    private: u8,
) {
    let name = unsafe { super::str_slice(name, name_len) };
    if let Some(v) = unsafe { owner.as_ref() } {
        crate::constants::const_set_private_value(v, &[name], private != 0);
    }
}

/// The HANDLE value for a box -- `Ruby::Box.new` at a program's top level
/// (which allocates a COMPILE-time box) and `Ruby::Box.current`.
///
/// The env gate lives here rather than at the compile that allocated the
/// box: `RUBY_BOX=1` is a run-time flag, and asking it while compiling
/// would bake the build machine's environment into the program.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_box_handle(box_id: u32, out: *mut RubyValue) -> i32 {
    // The refusal is CRuby's `Ruby::Box#initialize` one, so the frame it
    // reports is that method's.
    let _c = crate::frames::synthetic_c_frame("Ruby::Box#initialize");
    super::dispatch::status_out(|| crate::boxes::handle_of(box_id), out)
}

/// `Ruby::Box.current` for a site in box `box_id`. Disabled mode answers
/// `nil`, as CRuby's does.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_box_current(box_id: u32, out: *mut RubyValue) -> i32 {
    if !crate::boxes::boxes_enabled() {
        unsafe { out.write(RubyValue::Nil) };
        return zeo_abi::abi::STATUS_OK;
    }
    super::dispatch::status_out(|| crate::boxes::handle_of(box_id), out)
}

/// `zeo_rt_const_get_cref`'s `flags`: the owner's chain defines a user
/// `const_missing`, so a miss DISPATCHES it.
pub const CONST_CREF_HOOK: u8 = 1;
/// `zeo_rt_const_get_cref`'s `flags`: the read runs inside a BOX, so the
/// tail past the box's surrogate reaches the MASTER constants.
pub const CONST_CREF_MASTER: u8 = 2;
/// `zeo_rt_const_get_cref`'s `flags`: a miss answers nil, for `NAME ||= v`.
pub const CONST_CREF_NIL: u8 = 4;

/// Runs the `autoload` any of `owners` declared for `name`, and answers
/// whether one did. The retry a MISSING constant owes: a target whose body
/// assigns the constant leaves no class registered, so the read misses and
/// this is where ruby would have loaded.
///
/// Costs one relaxed load when the program declared no autoload.
fn autoload_retry(owners: &[u32], name: &str) -> Result<bool, crate::Signal> {
    if !crate::builtins::rmodule::ANY_PENDING_AUTOLOAD.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(false);
    }
    for &owner in owners {
        if crate::builtins::rmodule::has_pending_autoload(owner, name) {
            crate::builtins::rmodule::run_pending_autoload(owner, name)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// The PURE half of the cref walk: the chain's own tables, then -- inside
/// a box -- the master tail. No autoload, no `const_missing`, no raise:
/// exactly the part a [`crate::constants::ConstSite`] may cache.
fn cref_table_probe(ids: &[u32], name: &str, flags: u8, box_id: u32) -> Option<RubyValue> {
    // The whole walk runs in the reading box. A constant read is not a send,
    // so nothing else publishes it -- and the WRITE side already stores under
    // the box (`const_set_at`), so a read under box 0 misses what the same
    // box just wrote. That is what broke a run-time box's own constant.
    let _box = crate::boxes::BoxGuard::enter(box_id);
    // Each LEXICAL scope answers what it OWNS -- `Module.nesting`, no
    // ancestors -- and only the innermost one's ancestry follows. An ancestry
    // walk per scope let `Object`'s own constant answer at the first entry, so
    // a nested `class Widget` reading a bare `Widget` reached the TOP-LEVEL
    // one it shadows.
    for &id in ids {
        if let Some(v) = crate::constants::const_get_at(id, name) {
            return Some(v);
        }
    }
    if let Some(&innermost) = ids.first()
        && let Some(v) = crate::constants::const_get(innermost, name)
    {
        return Some(v);
    }
    // Inside a BOX the chain ends at the box's own surrogate, and the tail
    // past it reaches only the MASTER constants -- the ones installed
    // before the main program ran. Falling through to `Object` would hand
    // the box main's own top-level constants, which a box (a copy of
    // master) never sees.
    if flags & CONST_CREF_MASTER != 0 {
        // The box's OWN copy of a shared owner comes first. A box's
        // `Object.const_set(:X, 1)` writes into its record for `Object`, and
        // the chain above never reaches `Object` -- so without this the box
        // could not read back what it just wrote, while main (correctly)
        // still cannot see it at all.
        // `Object` is class id 0, the owner every top-level `const_set` names.
        if let Some(v) = crate::constants::const_get_in_box(box_id, 0, name) {
            return Some(v);
        }
        return crate::constants::const_get_master(name);
    }
    None
}

/// [`zeo_rt_const_get_cref`] behind a per-site epoch-validated cache. A hit
/// is two atomic loads and a clone. Only the pure table probe is cached:
/// the autoload/`const_missing`/miss tail stays outside the cache (its
/// answers must re-run per read, and a successful autoload bumps the epoch
/// anyway), delegated to the uncached entry.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_get_cref_cached(
    site: &'static crate::constants::ConstSite,
    ids: *const u32,
    n_ids: usize,
    name: *const u8,
    name_len: usize,
    qualified: *const u8,
    qualified_len: usize,
    flags: u8,
    box_id: u32,
    out: *mut RubyValue,
) -> i32 {
    super::dispatch::caught(|| {
        let name_s = unsafe { super::str_slice(name, name_len) };
        let ids_s = unsafe { std::slice::from_raw_parts(ids, n_ids) };
        if let Some(v) = site.get(|| cref_table_probe(ids_s, name_s, flags, box_id)) {
            super::leakcheck::created(&v);
            unsafe { out.write(v) };
            return STATUS_OK;
        }
        unsafe {
            zeo_rt_const_get_cref(
                ids,
                n_ids,
                name,
                name_len,
                qualified,
                qualified_len,
                flags,
                box_id,
                out,
            )
        }
    })
}

/// A BARE constant read resolved through its compile-time cref chain:
/// `ids` = the owner first, then each enclosing cref scope, then the top
/// (the emitter's `emit_const_read` order); each entry searches its own
/// ancestry (`const_get`). Miss = the `const_miss_signal` NameError whose
/// message carries the pre-qualified name (`Store::Cart::DEFAULT` for a
/// nested miss, bare at the top level), or -- when [`CONST_CREF_HOOK`] is
/// set because the owner's chain defines one -- the `const_missing`
/// dispatch whose answer this read then takes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_get_cref(
    ids: *const u32,
    n_ids: usize,
    name: *const u8,
    name_len: usize,
    qualified: *const u8,
    qualified_len: usize,
    flags: u8,
    box_id: u32,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    let ids = unsafe { std::slice::from_raw_parts(ids, n_ids) };
    if let Some(v) = cref_table_probe(ids, name, flags, box_id) {
        super::leakcheck::created(&v);
        unsafe { out.write(v) };
        return STATUS_OK;
    }
    match autoload_retry(ids, name) {
        Ok(true) => {
            for &id in ids {
                if let Some(v) = crate::constants::const_get(id, name) {
                    super::leakcheck::created(&v);
                    unsafe { out.write(v) };
                    return STATUS_OK;
                }
            }
        }
        Ok(false) => {}
        Err(sig) => {
            crate::signal::set_pending(sig);
            return STATUS_SIGNAL;
        }
    }
    if flags & CONST_CREF_NIL != 0 {
        // SAFETY: `out` is the caller's fresh slot.
        unsafe { out.write(RubyValue::Nil) };
        return STATUS_OK;
    }
    if flags & CONST_CREF_HOOK != 0 && crate::dispatch::user_const_missing(ClassId(ids[0])) {
        return status_out(|| crate::dispatch::const_miss(ClassId(ids[0]), name), out);
    }
    let qualified = unsafe { super::str_slice(qualified, qualified_len) };
    crate::signal::set_pending(crate::builtins::rmodule::const_miss_signal(
        ClassId(ids[0]),
        name,
        &format!("uninitialized constant {qualified}"),
    ));
    STATUS_SIGNAL
}

/// The ids of the classes among `classes`.
///
/// # Safety
/// Each points to a live value.
unsafe fn ids_of_classes(classes: &[*const RubyValue]) -> Vec<u32> {
    let ids = classes.iter().filter_map(|&class| {
        // SAFETY: the caller's contract.
        match unsafe { &*class } {
            RubyValue::Class(cid) => Some(cid.0),
            _ => None,
        }
    });
    ids.collect()
}

/// `defined?(NAME)` where [`zeo_rt_const_get_cref_in`] reads it.
///
/// # Safety
/// The conventions of [`zeo_rt_const_get_cref_in`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_defined_cref_in(
    classes: *const *const RubyValue,
    n_classes: usize,
    ids: *const u32,
    n_ids: usize,
    name: *const u8,
    name_len: usize,
    box_id: u32,
) -> u8 {
    // SAFETY: the caller's contract.
    let (mut chain, name, rest) = unsafe {
        (
            ids_of_classes(std::slice::from_raw_parts(classes, n_classes)),
            super::str_slice(name, name_len),
            std::slice::from_raw_parts(ids, n_ids),
        )
    };
    chain.extend_from_slice(rest);
    let flags = if box_id == 0 { 0 } else { CONST_CREF_MASTER };
    u8::from(cref_table_probe(&chain, name, flags, box_id).is_some())
}

/// [`zeo_rt_const_get_cref`] where the innermost scopes are classes only the
/// run time knows: `class C < parent_of(x)` builds `C` when it runs, so its
/// constants and its parent's are found through the class object itself.
/// `ids` is the rest of the chain. One site may run for several classes, so
/// what it holds is good for the innermost one it was filled under.
///
/// # Safety
/// The conventions of [`zeo_rt_const_get_cref`]; `classes` holds `n_classes`
/// pointers to live values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_get_cref_in(
    classes: *const *const RubyValue,
    n_classes: usize,
    site: *const crate::constants::ConstSite,
    ids: *const u32,
    n_ids: usize,
    name: *const u8,
    name_len: usize,
    flags: u8,
    box_id: u32,
    out: *mut RubyValue,
) -> i32 {
    // SAFETY: the caller's contract -- live class values, `name_len` bytes of
    // UTF-8, `n_ids` ids, and a site that is a static of the compiled program.
    let (classes, site, name_s, rest) = unsafe {
        (
            std::slice::from_raw_parts(classes, n_classes),
            &*site,
            super::str_slice(name, name_len),
            std::slice::from_raw_parts(ids, n_ids),
        )
    };
    let innermost = classes.first().and_then(|&class| {
        // SAFETY: as above.
        match unsafe { &*class } {
            RubyValue::Class(cid) => Some(cid.0),
            _ => None,
        }
    });
    let chain = || {
        // SAFETY: as above.
        let mut chain = unsafe { ids_of_classes(classes) };
        chain.extend_from_slice(rest);
        chain
    };
    if let Some(v) = site.get_for(innermost.unwrap_or(0), || {
        cref_table_probe(&chain(), name_s, flags, box_id)
    }) {
        super::leakcheck::created(&v);
        // SAFETY: `out` is the caller's fresh slot.
        unsafe { out.write(v) };
        return STATUS_OK;
    }
    let chain = chain();
    let qualified = match innermost {
        Some(cid) => {
            let class = RubyValue::Class(crate::ClassId(cid)).to_display_string();
            format!("{class}::{name_s}")
        }
        None => name_s.to_string(),
    };
    // SAFETY: `chain` and `qualified` outlive the call; the rest is the
    // caller's own contract passed on.
    unsafe {
        zeo_rt_const_get_cref(
            chain.as_ptr(),
            chain.len(),
            name,
            name_len,
            qualified.as_ptr(),
            qualified.len(),
            flags,
            box_id,
            out,
        )
    }
}

/// An explicit `Scope::NAME` read: the scope operator's own search
/// (`const_get_scoped` -- excludes `Object`'s constants for a non-root
/// scope, ruby's `exclude` flag). Miss = the same NameError shape, with
/// the path as written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_get_scoped(
    owner: u32,
    name: *const u8,
    name_len: usize,
    qualified: *const u8,
    qualified_len: usize,
    hook: u8,
    box_id: u32,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    // `Array::X` read from inside a box has to reach the box's own record
    // for `Array`. A scope operator is not a send, so nothing else installs
    // the ambient box here.
    let _box = crate::boxes::BoxGuard::enter(box_id);
    match crate::constants::const_get_scoped(owner, name) {
        Some(v) => {
            super::leakcheck::created(&v);
            unsafe { out.write(v) };
            STATUS_OK
        }
        None => {
            match autoload_retry(&[owner], name) {
                Ok(true) => {
                    if let Some(v) = crate::constants::const_get_scoped(owner, name) {
                        super::leakcheck::created(&v);
                        unsafe { out.write(v) };
                        return STATUS_OK;
                    }
                }
                Ok(false) => {}
                Err(sig) => {
                    crate::signal::set_pending(sig);
                    return STATUS_SIGNAL;
                }
            }
            if hook != 0 {
                return status_out(|| crate::dispatch::const_miss(ClassId(owner), name), out);
            }
            let qualified = unsafe { super::str_slice(qualified, qualified_len) };
            crate::signal::set_pending(crate::builtins::rmodule::const_miss_signal(
                ClassId(owner),
                name,
                &format!("uninitialized constant {qualified}"),
            ));
            STATUS_SIGNAL
        }
    }
}

/// A `require` succeeded, at its own document position -- CRuby's
/// `rb_provide_feature`. `feature` is empty for an ordinary spliced file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_feature_loaded(
    box_id: u32,
    entry: *const u8,
    entry_len: usize,
    feature: *const u8,
    feature_len: usize,
) {
    let entry = unsafe { super::str_slice(entry, entry_len) };
    let feature = unsafe { super::str_slice(feature, feature_len) };
    crate::features::feature_loaded(box_id, entry, feature);
}

/// `alias $new $old` -- a real, bidirectional alias of the STORAGE, so
/// writing either name is visible through both.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_gvar_alias(
    box_id: u32,
    new: *const u8,
    new_len: usize,
    old: *const u8,
    old_len: usize,
) {
    let new = unsafe { super::str_slice(new, new_len) };
    let old = unsafe { super::str_slice(old, old_len) };
    crate::globals::global_alias(box_id, new, old);
}

/// The `private constant X::Y referenced` NameError. A GUARD rather than a
/// compile-time refusal, because a later `X.public_constant :Y` restores
/// the name and only the runtime flag knows.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_raise_private_constant(
    owner: u32,
    name: *const u8,
    name_len: usize,
    path: *const u8,
    path_len: usize,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    let path = unsafe { super::str_slice(path, path_len) };
    crate::signal::set_pending(Signal::Raise(crate::dispatch::raise_with_cause(
        crate::dispatch::make_name_error(
            format!("private constant {path} referenced"),
            name,
            RubyValue::Class(ClassId(owner)),
        ),
    )));
    STATUS_SIGNAL
}

/// A class body's `extend M` performed at its own statement -- see
/// `runtime_meta::class_extend_at`. Fallible only through the mixin
/// primitive itself, which raises for a frozen receiver.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_class_extend_at(class: u32, module: u32) -> i32 {
    super::dispatch::caught(|| {
        match crate::runtime_meta::class_extend_at(ClassId(class), ClassId(module)) {
            Ok(()) => zeo_abi::abi::STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                zeo_abi::abi::STATUS_SIGNAL
            }
        }
    })
}

/// A method REDEFINITION applied at its document position: `f` becomes
/// the class's current body of `name` in the overlay, so code running
/// between two same-name `def`s dispatches to the earlier one (ruby's
/// install-where-it-stands, which zeo's static tables flatten away).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_runtime_replace_method(
    class: u32,
    name: *const u8,
    name_len: usize,
    f: super::ValueFn,
) {
    let name = unsafe { super::str_slice(name, name_len) };
    crate::runtime_meta::runtime_replace_method_c(ClassId(class), Symbol::intern(name), f);
}

/// [`zeo_rt_runtime_replace_method`]'s CLASS-METHOD twin -- a `def self.x`
/// applied at its document position.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_runtime_replace_class_method(
    class: u32,
    name: *const u8,
    name_len: usize,
    f: super::ValueFn,
) {
    let name = unsafe { super::str_slice(name, name_len) };
    crate::runtime_meta::runtime_replace_class_method_c(ClassId(class), Symbol::intern(name), f);
}

/// One body's reflection row, registered at the position that body
/// installs at. `idx` names a row in `ProgramDesc::redef_metas`.
///
/// The overlay carried a redefinition timeline's BODIES and nothing beside
/// them, so `#arity`, `#parameters` and `#source_location` answered the last
/// `def` from the program's first line. They are compile-time tables keyed by
/// `(class, name)` with no position; this is the position.
#[unsafe(no_mangle)]
pub extern "C" fn zeo_rt_install_meta_row(idx: u32) {
    crate::method_meta::install_redef_meta(idx as usize);
}

/// `Foo::NAME`'s lenient half (`||=`'s read, `defined?`'s probe): an
/// absent constant -- or a scope class the compiler never registered --
/// is `nil`, never a raise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_get_or_nil(
    owner: u32,
    name: *const u8,
    name_len: usize,
    out: *mut RubyValue,
) {
    let name = unsafe { super::str_slice(name, name_len) };
    let v = crate::constants::const_get(owner, name).unwrap_or(RubyValue::Nil);
    super::leakcheck::created(&v);
    unsafe { out.write(v) };
}

/// `obj::NAME` -- the scope operator on a VALUE, so the whole search runs
/// here: the scoped search (not `const_get`'s, which reaches through
/// `Object` and past a `private_constant`), the privacy gate, and the
/// `const_missing` dispatch on a miss.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_scope_const_get(
    scope: *const RubyValue,
    name: *const u8,
    name_len: usize,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    status_out(
        || crate::builtins::rmodule::scope_const_get(unsafe { &*scope }, name),
        out,
    )
}

/// The lenient half of `obj::NAME ||= v`: nil where the strict read would
/// raise `NameError`. A non-module scope is still a `TypeError` -- the
/// leniency is about the NAME, not the receiver.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_scope_const_get_or_nil(
    scope: *const RubyValue,
    name: *const u8,
    name_len: usize,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    status_out(
        || crate::builtins::rmodule::scope_const_get_or_nil(unsafe { &*scope }, name),
        out,
    )
}

/// `defined?(obj::NAME)`'s membership test -- a scope that is not a module
/// answers false rather than raising.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_scope_const_defined(
    scope: *const RubyValue,
    name: *const u8,
    name_len: usize,
) -> u8 {
    let name = unsafe { super::str_slice(name, name_len) };
    u8::from(crate::builtins::rmodule::scope_const_defined(
        unsafe { &*scope },
        name,
    ))
}

/// `obj::NAME = value` -- writes the scope's OWN table (assignment never
/// walks an ancestry), records the writing line, fires `const_added`, and
/// answers the value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_scope_const_set(
    scope: *const RubyValue,
    name: *const u8,
    name_len: usize,
    v: *const RubyValue,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    status_out(
        || crate::builtins::rmodule::scope_const_set(unsafe { &*scope }, name, unsafe { &*v }.clone()),
        out,
    )
}

/// `Scope::NAME` where the SCOPE is only a runtime constant (a
/// `Struct.new` result, a class built under a computed superclass): the
/// caller read the scope path and hands the value here, and the leaf is
/// looked up with the scope operator's own search. A non-module scope is
/// ruby's TypeError; a missing leaf the NameError naming the scope class
/// as its receiver (rustc's runtime-scope arm, verbatim).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_const_get_on_value(
    scope: *const RubyValue,
    name: *const u8,
    name_len: usize,
    qualified: *const u8,
    qualified_len: usize,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    let scope = unsafe { &*scope };
    let RubyValue::Class(cid) = scope else {
        crate::signal::set_pending(crate::builtins::type_error!(
            "{} is not a class/module",
            scope.inspect_string()
        ));
        return STATUS_SIGNAL;
    };
    match crate::constants::const_get_scoped(cid.0, name) {
        Some(v) => {
            super::leakcheck::created(&v);
            unsafe { out.write(v) };
            STATUS_OK
        }
        // CRuby dispatches `const_missing` on the scope for every miss --
        // the default row raises exactly the NameError the baked one did,
        // and a user hook answers where ruby's answers. `qualified` stays
        // in the signature: it is what the row's own message rebuilds.
        None if crate::dispatch::user_const_missing(*cid) => {
            let _ = (qualified, qualified_len);
            status_out(|| crate::dispatch::const_miss(*cid, name), out)
        }
        None => {
            // The same two steps `zeo_rt_const_get_scoped` takes on a miss:
            // an `autoload` this scope still owes runs here, and a name it
            // owed and could not load raises the `LoadError` the read is
            // what asks for -- not a NameError.
            match autoload_retry(&[cid.0], name) {
                Ok(true) => {
                    if let Some(v) = crate::constants::const_get_scoped(cid.0, name) {
                        super::leakcheck::created(&v);
                        unsafe { out.write(v) };
                        return STATUS_OK;
                    }
                }
                Ok(false) => {}
                Err(sig) => {
                    crate::signal::set_pending(sig);
                    return STATUS_SIGNAL;
                }
            }
            let qualified = unsafe { super::str_slice(qualified, qualified_len) };
            crate::signal::set_pending(crate::builtins::rmodule::const_miss_signal(
                *cid,
                name,
                &format!("uninitialized constant {qualified}"),
            ));
            STATUS_SIGNAL
        }
    }
}

/// Where a `class`/`module` DECLARATION bound its name -- the
/// `Module#const_source_location` record for constants that live outside
/// the value table (the class registry holds them). Recorded when the
/// declaring site runs, CRuby's timing; a reopen creates nothing and
/// records nothing. `file` must point at `.rodata`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_record_const_location(
    owner: u32,
    name: *const u8,
    name_len: usize,
    file: *const u8,
    file_len: usize,
    line: u32,
) {
    let name = unsafe { super::str_slice(name, name_len) };
    let file = unsafe { super::static_str(file, file_len) };
    crate::constants::record_const_location(owner, name, file, line);
}

/// Read `@name` from a NATIVE-BACKED self (an exception/value-subclass
/// instance): name-keyed, behind CRuby's Ractor guard -- the rustc
/// backend's `ivar_get_dyn_isolated`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_ivar_get_dyn(
    recv: *const RubyValue,
    name: *const u8,
    len: usize,
    box_id: u32,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, len) };
    // A CLASS receiver routes to `civars`, which is keyed by box. A class
    // BODY is not a send, so nothing else publishes the box it was written
    // in -- and without it a box's `class Array; @x = 1; end` wrote main's.
    let _box = crate::boxes::BoxGuard::enter(box_id);
    status_out(
        || crate::dispatch::ivar_get_dyn_isolated(unsafe { &*recv }, name),
        out,
    )
}

/// Write `@name` on a native-backed self; `v` is BORROWED (cloned in).
/// The frozen check lives inside, exactly the rustc `ivar_set_dyn` path;
/// the echoed value is dropped here (the emitter reads the ivar back when
/// the assignment's value is consumed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_ivar_set_dyn(
    recv: *const RubyValue,
    name: *const u8,
    len: usize,
    box_id: u32,
    v: *const RubyValue,
) -> i32 {
    super::dispatch::caught(|| {
        use zeo_abi::abi::{STATUS_OK, STATUS_SIGNAL};
        let name = unsafe { super::str_slice(name, len) };
        // See `zeo_rt_ivar_get_dyn`: a class body publishes no box of its own.
        let _box = crate::boxes::BoxGuard::enter(box_id);
        match crate::dispatch::ivar_set_dyn(unsafe { &*recv }, name, unsafe { &*v }.clone()) {
            Ok(_echo) => STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                STATUS_SIGNAL
            }
        }
    })
}

/// A runtime `def` in expression position: install `name` on the DEFAULT
/// DEFINEE -- the cref's, unless an `*_eval`/`Class.new` on the stack
/// replaced it, which only the runtime can say, so both candidates go.
/// `place` marks the top-level rule (a bare top-level `def` is a private
/// instance method of `Object`) and a `def` nested in a method the run time
/// installed. The value is the method-name Symbol.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_define_in_default_definee(
    cref: *const RubyValue,
    slf: *const RubyValue,
    name: u32,
    body: *mut RubyValue,
    place: u8,
    body_vis: u8,
    out: *mut RubyValue,
) -> i32 {
    // The proc is MOVED in (the caller hands over its reference).
    let body = unsafe { body.read() };
    super::leakcheck::consumed(&body);
    // `body_vis`: 0 = none, 1 = private, 2 = protected -- the enclosing
    // body's running default, applied to whatever definee the runtime picks.
    let body_vis = match body_vis {
        1 => Some(crate::dispatch::MethodVisibility::Private),
        2 => Some(crate::dispatch::MethodVisibility::Protected),
        _ => None,
    };
    super::dispatch::status_out(
        || crate::dispatch::define_in_default_definee_vis(
            unsafe { &*cref },
            unsafe { &*slf },
            crate::Symbol::from_u32(name),
            body,
            place,
            body_vis,
        ),
        out,
    )
}

/// A `def` written inside a run-time `eval`, installed where CRuby installs
/// it -- the `mode` byte is `eval::EvalMode`, and the rule is the
/// interpreter's own `initial_definee`: `instance_eval` installs on the
/// receiver's SINGLETON, `class_eval` on the receiver (a Class), and a
/// plain `Kernel#eval` on the receiver's class -- privately when that
/// receiver is `main`, which is the whole of what makes a top-level `def`
/// private.
///
/// The definee cannot be a compile-time constant the way a program's is:
/// one snippet is compiled once and may be evaluated against any number
/// of receivers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_define(
    mode: u8,
    slf: *const RubyValue,
    name: u32,
    body: *mut RubyValue,
    vis: u8,
    out: *mut RubyValue,
) -> i32 {
    let body = unsafe { body.read() };
    super::leakcheck::consumed(&body);
    let slf = unsafe { &*slf };
    let name = crate::Symbol::from_u32(name);
    super::dispatch::status_out(
        || crate::dispatch::eval_define(mode, slf, name, body, vis),
        out,
    )
}

/// Open a `class`/`module` written inside a run-time `eval`: the constant
/// if it already names one, a freshly minted and bound class otherwise.
/// `superclass` is null for a bare `class Foo`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_class_open(
    owner: *const RubyValue,
    name: *const u8,
    name_len: usize,
    superclass: *const RubyValue,
    is_module: u8,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(name, name_len) };
    let superclass = (!superclass.is_null()).then(|| unsafe { &*superclass });
    super::dispatch::status_out(
        || crate::eval::class_open(unsafe { &*owner }, name, superclass, is_module != 0),
        out,
    )
}

/// `def recv.name`: install `body` on `recv`'s singleton class. No send, so a
/// `BasicObject` takes it, and a `define_singleton_method` of the program's
/// own is not called.
///
/// # Safety
///
/// `recv` and `body` are live values the caller keeps, and `out` is a free
/// value slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_define_singleton(
    recv: *const RubyValue,
    name: u32,
    body: *const RubyValue,
    out: *mut RubyValue,
) -> i32 {
    // SAFETY: both are live, by this function's contract.
    let (recv, body) = unsafe { (&*recv, &*body) };
    super::dispatch::status_out(
        || {
            let body = crate::runtime_meta::coerce_method_body(Some(body), &None)?;
            crate::runtime_define_singleton_method(recv, crate::Symbol::from_u32(name), body)
        },
        out,
    )
}

/// The singleton class a `class << recv` opens, with no send.
///
/// # Safety
///
/// `recv` is a live value, and `out` is a free value slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_singleton_class(
    recv: *const RubyValue,
    out: *mut RubyValue,
) -> i32 {
    // SAFETY: `recv` is live, by this function's contract.
    let recv = unsafe { &*recv };
    super::dispatch::status_out(|| crate::runtime_meta::runtime_singleton_class(recv), out)
}

/// Run a `class`/`module` BODY written inside a run-time `eval` -- one more
/// `class_eval`, which is what a class body IS (see `eval::class_body`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_class_body(
    class_val: *const RubyValue,
    src: *const u8,
    src_len: usize,
    file: *const u8,
    file_len: usize,
    line: u32,
    label: *const u8,
    label_len: usize,
    box_id: u32,
    outer_cref: *const zeo_abi::ClassId,
    n_outer: usize,
    out: *mut RubyValue,
) -> i32 {
    let src = unsafe { super::str_slice(src, src_len) };
    let file = unsafe { super::str_slice(file, file_len) };
    let label = unsafe { super::str_slice(label, label_len) };
    let outer = match n_outer {
        0 => &[][..],
        n => unsafe { std::slice::from_raw_parts(outer_cref, n) },
    };
    super::dispatch::status_out(
        || crate::eval::class_body(
            unsafe { &*class_val },
            src,
            file,
            line,
            label,
            box_id,
            outer,
        ),
        out,
    )
}

/// The class a definition-level statement written inside a run-time `eval`
/// names -- `alias`, `undef`, `private`, `module_function`,
/// `private_constant`. Same rule as [`zeo_rt_eval_define`]'s definee, with
/// an `instance_eval`'s singleton materialized, since those verbs are
/// Module's and have to reach a class.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_eval_definee(
    mode: u8,
    slf: *const RubyValue,
    out: *mut RubyValue,
) -> i32 {
    super::dispatch::status_out(|| crate::dispatch::eval_definee(mode, unsafe { &*slf }), out)
}

/// The visibility a runtime-installed `def` carries from its class body's
/// running default (`private`/`protected` mode), and the one a REOPEN's
/// `private :m` applies at its document position. Verb 0 = private, 1 =
/// protected, 2 = public.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_runtime_set_visibility(cid: u32, name: u32, verb: u8) -> i32 {
    super::dispatch::caught(|| {
        let vis = match verb {
            0 => crate::dispatch::MethodVisibility::Private,
            1 => crate::dispatch::MethodVisibility::Protected,
            _ => crate::dispatch::MethodVisibility::Public,
        };
        match crate::runtime_meta::runtime_set_visibility(
            ClassId(cid),
            &[RubyValue::Symbol(crate::Symbol::from_u32(name))],
            vis,
        ) {
            Ok(_) => zeo_abi::abi::STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                zeo_abi::abi::STATUS_SIGNAL
            }
        }
    })
}

/// The visibility a POSITIONAL `def` carries, applied beside the body the
/// install on the line above replaced. `verb` is the byte
/// `zeo_rt_runtime_set_visibility` uses; `singleton` picks the channel.
///
/// Infallible, and that is the difference from
/// `zeo_rt_runtime_set_visibility`: there is no name to resolve and no hook
/// to fire, because the install just created the method.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_install_positional_visibility(
    cid: u32,
    name: u32,
    verb: u8,
    singleton: u8,
) {
    let vis = match verb {
        0 => crate::dispatch::MethodVisibility::Private,
        1 => crate::dispatch::MethodVisibility::Protected,
        _ => crate::dispatch::MethodVisibility::Public,
    };
    crate::runtime_meta::install_positional_visibility(
        ClassId(cid),
        crate::Symbol::from_u32(name),
        vis,
        singleton != 0,
    );
}

/// The FROZEN-REOPEN guard: a class body that would install a name the
/// class does not already carry raises `FrozenError` when the class was
/// frozen, and retires the names it could not install. `names` is a
/// `.rodata` Str array, in the emitter's sorted order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_guard_class_reopen(
    cid: u32,
    names: *const zeo_abi::abi::Str,
    n: usize,
) -> i32 {
    super::dispatch::caught(|| {
        let rows = if n == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(names, n) }
        };
        let names: Vec<&str> = rows
            .iter()
            .map(|s| unsafe { super::str_slice(s.ptr, s.len) })
            .collect();
        match crate::dispatch::guard_class_reopen(ClassId(cid), &names) {
            Ok(()) => STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                STATUS_SIGNAL
            }
        }
    })
}

/// A reopen's `private_class_method :m` / `public_class_method :m`, applied
/// at its document position (analyze leaves those in the site's statements
/// precisely so they do).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_runtime_class_method_visibility(
    cid: u32,
    name: u32,
    private: u8,
) -> i32 {
    super::dispatch::caught(|| {
        match crate::runtime_meta::runtime_class_method_visibility(
            ClassId(cid),
            &[RubyValue::Symbol(crate::Symbol::from_u32(name))],
            private != 0,
        ) {
            Ok(()) => zeo_abi::abi::STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                zeo_abi::abi::STATUS_SIGNAL
            }
        }
    })
}

/// An `undef` in a REOPENED `class << self`, applied where it stands.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_runtime_undef_class_method(cid: u32, name: u32) -> i32 {
    super::dispatch::caught(|| {
        match crate::runtime_meta::runtime_undef_class_method_names(
            ClassId(cid),
            &[crate::Symbol::from_u32(name).name().as_str()],
        ) {
            Ok(()) => zeo_abi::abi::STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                zeo_abi::abi::STATUS_SIGNAL
            }
        }
    })
}

/// A runtime-conditional class starts CONCEALED: its shape is registered
/// (the static MRO needs one) but nothing may treat the constant as
/// existing until its guarded body runs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_conceal_class(cid: u32) {
    crate::constants::conceal_class(cid);
}

/// The guarded definition just RAN: the constant exists from here on.
/// Idempotent -- a reopened conditional class reveals at every site.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_reveal_class(cid: u32) {
    crate::constants::reveal_class(cid);
}

/// The method twin: unit `unit`'s file is running now, so the `def`s it
/// wrote answer from here on. Emitted at the head of every unit function
/// and idempotent -- one feature reachable under two spellings runs one
/// function, and a unit that concealed nothing is simply not in the table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_reveal_unit_methods(unit: u32) {
    crate::dispatch::concealed::reveal_unit(unit);
}

/// A reference to a runtime-CONDITIONAL class: `NameError` while the
/// guarded body has not run (`uninitialized constant Foo`), the Class
/// value once it has.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_conditional_class_ref(
    cid: u32,
    fq: *const u8,
    fq_len: usize,
    owner: u32,
    out: *mut RubyValue,
) -> i32 {
    let name = unsafe { super::str_slice(fq, fq_len) };
    status_out(
        || crate::constants::conditional_class_ref(ClassId(cid), name, ClassId(owner)),
        out,
    )
}

/// [`crate::runtime_meta::with_pending_defs`]' two halves: the definition
/// hook's send runs with `names` marked as not yet defined on `class`, so
/// the hook body sees the half-built class ruby shows it. The emitter
/// pairs them around the send (and its raise path).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pending_defs_begin(class: u32, syms: *const u32, n: usize) {
    let ids = if n == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(syms, n) }
    };
    let names: Vec<Symbol> = ids.iter().map(|&s| Symbol::from_u32(s)).collect();
    crate::runtime_meta::pending_defs_begin(ClassId(class), &names);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pending_defs_end() {
    crate::runtime_meta::pending_defs_end();
}

/// A separately compiled definition's `method_added`-family probe: fires
/// the hook only if this program carries a body for it. `event` is 0 for
/// an added definition, 1 for `remove_method`, 2 for `undef_method`;
/// `singleton` distinguishes `def self.x`. `pending` is a sym-id array on
/// [`zeo_rt_pending_defs_begin`]'s shape.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_probe_def_hook(
    class: u32,
    singleton: u8,
    event: u8,
    name: u32,
    pending: *const u32,
    n_pending: usize,
) -> i32 {
    super::dispatch::caught(|| {
        let event = match event {
            1 => crate::runtime_meta::DefEvent::Removed,
            2 => crate::runtime_meta::DefEvent::Undefined,
            _ => crate::runtime_meta::DefEvent::Added,
        };
        let ids = if n_pending == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(pending, n_pending) }
        };
        let names: Vec<Symbol> = ids.iter().map(|&s| Symbol::from_u32(s)).collect();
        match crate::runtime_meta::probe_def_hook(
            ClassId(class),
            singleton != 0,
            event,
            Symbol::from_u32(name),
            &names,
        ) {
            Ok(()) => zeo_abi::abi::STATUS_OK,
            Err(sig) => {
                crate::signal::set_pending(sig);
                zeo_abi::abi::STATUS_SIGNAL
            }
        }
    })
}
