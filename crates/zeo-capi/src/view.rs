//! The views every payload-struct cast macro answers.
//!
//! # The rule
//!
//! A payload struct carries UPSTREAM'S LAYOUT. `X(obj)` is a call, not a
//! cast, and answers a view the runtime owns. The view ALIASES real storage
//! wherever zeo owns that storage as C-shaped memory, and is REFILLED from
//! the object on every reach wherever it does not. A field zeo has no answer
//! for is zero, and the accessor named for it raises.
//!
//! That is one rule for all seven structs, and it is why upstream's own
//! `RSTRING_PTR`, `RARRAY_AREF`, `RREGEXP_SRC`,
//! `RMATCH_REGS`, `DATA_PTR` and `RTYPEDDATA_DATA` are unpatched code again:
//! each reads a field, and the field is there.
//!
//! # Aliased, and refilled
//!
//! [`rb_zeo_rtypeddata`] aliases. The cell it answers
//! lives inside the [`super::data::CData`], so `RTYPEDDATA(o)->data = p`
//! writes the object's ONE slot and cannot go stale. That is what date's
//! `d_lite_marshal_load` does after a `ruby_xrealloc`, and it is the reason
//! the cell moved into the object rather than being copied beside it -- two
//! slots would be two answers.
//!
//! Every other view is refilled, and lives until the scope pops. A pointer
//! held across a call back into Ruby therefore reads what the object looked
//! like at the reach. MRI gives the same warning about its own `RSTRING_PTR`,
//! whose buffer a `rb_str_cat` can move.
//!
//! [`super::io`] keeps its `struct rb_io` for longer, and that is deliberate
//! rather than inconsistent: MRI's `rb_io_t` IS the IO's own struct and lives
//! as long as the IO, so an extension holding an `fptr` across calls is doing
//! something MRI supports. Holding a `struct RString *` is not.

use super::layout as mri;
use super::value::Value;
use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_long, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use zeo_rt::{RubyValue, Signal};

/// One view: the struct's type, the object's address, the boxed block.
type View = (TypeId, usize, Box<dyn Any>);

thread_local! {
    /// One refilled view per object per struct, alive until the scope pops.
    ///
    /// Keyed by [`TypeId`] as well as by the object, because an address a
    /// collected object freed can come back as a different kind. The blocks
    /// are boxed, so pushing another entry never moves one C already holds.
    static VIEWS: RefCell<Vec<View>> = const {
        RefCell::new(Vec::new())
    };
}

/// Drop every view. Called from the scope pop, with the string pins.
pub(super) fn flush_views() {
    VIEWS.with_borrow_mut(Vec::clear);
}

/// Store `value` as the view of `key`, replacing what the last reach left,
/// and answer the address C reads it at.
fn mint<T: Any>(key: usize, value: T) -> *mut T {
    VIEWS.with_borrow_mut(|views| {
        let id = TypeId::of::<T>();
        if let Some((_, _, slot)) = views.iter_mut().find(|(i, k, _)| *i == id && *k == key) {
            let held: &mut T = slot.downcast_mut().expect("one type per key");
            *held = value;
            return std::ptr::from_mut(held);
        }
        views.push((id, key, Box::new(value)));
        let (_, _, slot) = views.last_mut().expect("just pushed");
        std::ptr::from_mut(slot.downcast_mut::<T>().expect("just boxed"))
    })
}

/// The object's own `struct RBasic`, which is the first two words of its
/// handle. Copying it rather than zeroing it keeps a `RSTRING(v)->basic.flags`
/// read answering the truth: the tag, the freeze bit and the shape flags are
/// all really there.
pub(super) fn basic_of(v: Value) -> mri::RBasic {
    // SAFETY: `v` is a live heap `VALUE`, so it addresses a `Handle` whose
    // first two words ARE a `struct RBasic`. They are `AtomicUsize` there
    // because C writes `flags` with a plain read-modify-write; reading them
    // atomically is the Rust-legal half of that arrangement.
    let words = v as *const AtomicUsize;
    unsafe {
        mri::RBasic {
            flags: (*words).load(Ordering::Relaxed) as mri::VALUE,
            klass: (*words.add(1)).load(Ordering::Relaxed) as mri::VALUE,
        }
    }
}

/// The identity a view is keyed by: the payload address, which is what makes
/// two reaches for one object answer one pointer.
fn key_of(v: Value) -> Result<usize, Signal> {
    let val = unsafe { super::convert::value_of(v) };
    zeo_rt::value::weak_owner(&val)
        .map(|w| w.as_ptr() as *const () as usize)
        .ok_or_else(|| {
            zeo_rt::builtins::not_impl_error!(
                "this object has no stable address for a C view to key on"
            )
        })
}

crate::cext_fn! {
    /// `RSTRING(obj)`. `len` and `as.heap.ptr` come from the same pin
    /// `RSTRING_PTR` has always handed out, so a write through the bytes
    /// still reaches the String and is still written back at scope pop.
    ///
    /// zeo sets ::RSTRING_NOEMBED on a String handle, so upstream's own
    /// `RSTRING_PTR` and `RSTRING_END` take the `as.heap` arm this fills.
    fn rb_zeo_rstring(obj: Value) -> *mut mri::RString {
        let (ptr, len) = super::string::str_ptr_len(obj)?;
        Ok(mint(key_of(obj)?, mri::RString {
            basic: basic_of(obj),
            len,
            as_: mri::RStringPayload {
                heap: mri::RStringHeap {
                    ptr,
                    aux: mri::RStringAux { capa: len },
                },
            },
        }))
    }

    /// `RARRAY(obj)`. `as.heap.ptr` is the projection of tagged `VALUE`s
    /// `RARRAY_CONST_PTR` has always built -- a zeo Array element is a Rust
    /// enum, not a word, so there is no run of `VALUE`s inside the object to
    /// point at. A store through it stays in the projection, which is why
    /// `RARRAY_ASET` calls [`rb_zeo_ary_aset`] instead.
    ///
    /// zeo never sets ::RARRAY_EMBED_FLAG, so upstream's arms take
    /// `as.heap`.
    fn rb_zeo_rarray(obj: Value) -> *mut mri::RArray {
        let (ptr, len) = super::collection::ary_ptr_len(obj)?;
        Ok(mint(key_of(obj)?, mri::RArray {
            basic: basic_of(obj),
            as_: mri::RArrayPayload {
                heap: mri::RArrayHeap {
                    len,
                    aux: mri::RArrayAux { capa: len },
                    // zeo's `Value` and MRI's `VALUE` are both pointer-width
                    // words; the spellings differ (`usize` against
                    // `c_ulong`) and the cast is only that.
                    ptr: ptr.cast(),
                },
            },
        }))
    }

    /// `ROBJECT(obj)`. `as.ary` starts a materialized run of the object's
    /// instance variables, in `instance_variables` order.
    ///
    /// A store through the run does not reach the object. MRI 4.1 dropped
    /// `ROBJECT_FIELDS`, so nothing upstream reads the run any more.
    fn rb_zeo_robject(obj: Value) -> *mut mri::RObject {
        let basic = basic_of(obj);
        let mut words = vec![basic.flags, basic.klass];
        words.extend(ivar_projection(obj)?);
        // `struct RObject` holds one slot at least.
        words.resize(words.len().max(3), 0);
        let block = mint(key_of(obj)?, ObjectBlock(words));
        // SAFETY: `block` is the boxed view just minted, and nothing else
        // holds a reference to it.
        Ok(unsafe { (*block).0.as_mut_ptr().cast() })
    }

    /// `RREGEXP(obj)`. `src` is the pattern String. The variants stay zero
    /// and `RREGEXP_PTR` raises, because zeo's own engine owns the compiled
    /// pattern and may recompile it.
    fn rb_zeo_rregexp(obj: Value) -> *mut mri::RRegexp {
        let re = unsafe { super::convert::value_of(obj) };
        let src = super::convert::to_value(&super::object::send(&re, "source", &[])?)?;
        Ok(mint(key_of(obj)?, mri::RRegexp {
            basic: basic_of(obj),
            src: src as mri::VALUE,
            variants: std::ptr::null_mut(),
        }))
    }

    /// `RMATCH(obj)`. `as.onig` holds real registers, filled from the
    /// MatchData's own group offsets, so upstream's `RMATCH_REGS` reads them
    /// as it stands.
    fn rb_zeo_rmatch(obj: Value) -> *mut mri::RMatch {
        let m = unsafe { super::convert::value_of(obj) };
        let str_v = super::convert::to_value(&super::object::send(&m, "string", &[])?)?;
        let re_v = super::convert::to_value(&super::object::send(&m, "regexp", &[])?)?;
        let (beg, end) = group_offsets(&m)?;
        let n = beg.len() as c_int;
        let block = mint(key_of(obj)?, MatchBlock {
            m: mri::RMatch {
                basic: basic_of(obj),
                str_: str_v as mri::VALUE,
                regexp: re_v as mri::VALUE,
                char_offset_num_allocated: 0,
                char_offset: std::ptr::null_mut(),
                num_regs: n,
                capa: n,
                as_: mri::RMatchRegs {
                    // SAFETY: plain data; the members the next step does not
                    // set are pointers and counts a zero leaves unset.
                    onig: unsafe { std::mem::zeroed() },
                },
            },
            beg,
            end,
        });
        // The registers point INTO the block, so they can only be filled
        // once the block sits at its final address.
        //
        // SAFETY: `block` is the boxed view just minted, and nothing else
        // holds a reference to it.
        unsafe {
            (*block).m.as_.onig.allocated = n;
            (*block).m.as_.onig.num_regs = n;
            (*block).m.as_.onig.beg = (*block).beg.as_mut_ptr();
            (*block).m.as_.onig.end = (*block).end.as_mut_ptr();
            Ok(std::ptr::from_mut(&mut (*block).m))
        }
    }

    /// `rb_match_ensure_onig`, which `RMATCH_REGS` calls before it reads
    /// `as.onig`. The view [`rb_zeo_rmatch`] answers is always that shape.
    fn rb_match_ensure_onig(_m: Value) -> () {
        Ok(())
    }

    /// `RTYPEDDATA(obj)`: the object's own cell. `data` is the object's ONE
    /// slot, so a store through it lands in the object.
    fn rb_zeo_rtypeddata(obj: Value) -> *mut mri::RTypedData {
        data_cell(obj)
    }

    /// `RARRAY_ASET`, which has to reach the Array rather than the
    /// projection `RARRAY_PTR_USE` hands out.
    fn rb_zeo_ary_aset(ary: Value, i: c_long, v: Value) -> () {
        let a = unsafe { super::convert::value_of(ary) };
        let item = unsafe { super::convert::value_of(v) };
        super::object::send(&a, "[]=", &[RubyValue::Int(i as i64), item])?;
        Ok(())
    }

    /// The loud floor: a field zeo will not hand out. The return type only
    /// satisfies the caller, which never gets one.
    fn rb_zeo_no_field(what: *const c_char) -> *mut c_void {
        let name = unsafe { super::object::cstr(what) };
        Err(zeo_rt::builtins::not_impl_error!(
            "{name} reaches a field zeo does not hand out; use the object's own methods"
        ))
    }
}

/// The words of a `struct RObject`: the two of its `RBasic`, then one per
/// instance variable where `as.ary` begins.
struct ObjectBlock(Vec<mri::VALUE>);

/// `struct RMatch` and the registers its `as.onig` points at. `#[repr(C)]`
/// and this field order are load-bearing only for `m`, which is what C sees.
#[repr(C)]
struct MatchBlock {
    m: mri::RMatch,
    beg: Vec<mri::OnigPosition>,
    end: Vec<mri::OnigPosition>,
}

/// A `struct RTypedData` whose descriptor matches nothing, for a `T_DATA`
/// with no C struct behind it.
struct OpaqueBlock {
    cell: mri::RTypedData,
    ty: mri::rb_data_type_t,
    name: std::ffi::CString,
}

/// The `CData` cell for a `T_DATA`, or the stand-in for one of the values
/// that crosses as `T_DATA` without being a `CData`.
fn data_cell(obj: Value) -> Result<*mut mri::RTypedData, Signal> {
    let val = unsafe { super::convert::value_of(obj) };
    if let RubyValue::Object(o) = &val
        && let Some(d) = o.as_any().downcast_ref::<super::data::CData>()
    {
        return Ok(d.refill_cell(basic_of(obj)));
    }
    opaque_cell(obj, &val)
}

/// `Proc`, `Thread`, `Mutex`, `Queue`, `Fiber` and `Enumerator` all cross as
/// `T_DATA`, and none of them is a `CData` with a C struct behind it.
///
/// The refusal uses MRI'S OWN mechanism rather than a bespoke one: the view
/// names a `rb_data_type_t` that matches nothing, so `TypedData_Get_Struct`
/// raises the `TypeError` a type mismatch always raises. An extension that
/// reads `->data` past that gets NULL, which is also what MRI hands an
/// extension reaching into an object whose internals it was never given.
fn opaque_cell(obj: Value, val: &RubyValue) -> Result<*mut mri::RTypedData, Signal> {
    let name = std::ffi::CString::new(zeo_rt::builtins::class_name_of(val)).unwrap_or_default();
    let block = mint(
        key_of(obj)?,
        OpaqueBlock {
            cell: mri::RTypedData {
                basic: basic_of(obj),
                fields_obj: super::value::Q_NIL as mri::VALUE,
                type_: 0,
                data: std::ptr::null_mut(),
            },
            // SAFETY: plain data, and a descriptor of zeroes names no
            // functions, no parent and no flags.
            ty: unsafe { std::mem::zeroed() },
            name,
        },
    );
    // The cell points INTO the block, so it can only be filled once the
    // block sits at its final address.
    //
    // SAFETY: `block` is the boxed view just minted, and nothing else holds a
    // reference to it.
    unsafe {
        (*block).ty.wrap_struct_name = (*block).name.as_ptr();
        (*block).cell.type_ = (&raw const (*block).ty) as mri::VALUE;
        Ok(&raw mut (*block).cell)
    }
}

/// The object's instance variables as a run of `VALUE`s, in
/// `instance_variables` order.
fn ivar_projection(obj: Value) -> Result<Vec<mri::VALUE>, Signal> {
    let recv = unsafe { super::convert::value_of(obj) };
    let names = match super::object::send(&recv, "instance_variables", &[])? {
        RubyValue::Array(a) => a.lock().to_vec(),
        _ => Vec::new(),
    };
    let mut out = Vec::with_capacity(names.len());
    for name in &names {
        let got = super::object::send(&recv, "instance_variable_get", std::slice::from_ref(name))?;
        out.push(super::convert::to_value(&got)? as mri::VALUE);
    }
    Ok(out)
}

/// Group begin and end offsets, in bytes, group 0 first -- which is onig's
/// own register order. A group that did not participate is `-1` in both,
/// which is `ONIG_REGION_NOTPOS`.
fn group_offsets(
    m: &RubyValue,
) -> Result<(Vec<mri::OnigPosition>, Vec<mri::OnigPosition>), Signal> {
    let n = match super::object::send(m, "size", &[])? {
        RubyValue::Int(n) => n.max(0) as usize,
        _ => 1,
    };
    let mut beg = Vec::with_capacity(n);
    let mut end = Vec::with_capacity(n);
    for i in 0..n {
        let at = RubyValue::Int(i as i64);
        let b = super::object::send(m, "begin", std::slice::from_ref(&at))?;
        let e = super::object::send(m, "end", &[at])?;
        beg.push(offset_or_notpos(&b));
        end.push(offset_or_notpos(&e));
    }
    Ok((beg, end))
}

fn offset_or_notpos(v: &RubyValue) -> mri::OnigPosition {
    match v {
        RubyValue::Int(n) => *n as mri::OnigPosition,
        _ => -1,
    }
}
