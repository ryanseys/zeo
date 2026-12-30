//! The inline caches: `CallSite`/`ClassMethodSite`/`DynCallerSite` (one
//! static slot per emitted call site), what they remember (`Cached`), the
//! cached send entries, and the explicit-receiver visibility barrier
//! (`Vet`/`FCALL`).

use super::*;

/// What one call site remembered: the receiver class, and the method that
/// class resolved to in whichever of the two dispatch shapes served it.
#[derive(Clone, Copy)]
pub(super) enum Cached {
    /// A generated object -- resolved through the registry's own method table.
    Obj(MethodFn),
    /// A Cranelift-compiled object method (`MethodImpl::CValue`) -- the
    /// receiver is already the `&RubyValue` the C body borrows.
    CObj(crate::capi::ValueFn),
    /// A builtin value (`Int`, `Str`, `Array`, ...) -- resolved through the
    /// flattened one-probe walk, with the row's synthetic-frame label so a
    /// cached hit shows the same backtrace as the uncached resolution.
    Value(ValueImpl, Option<&'static str>),
    /// An attr-GENERATED reader on the cached class: the hit reads the
    /// ivar slot directly, skipping the trampoline (block release, arity
    /// compare, capi hop). Frameless like the trampoline (iseq-less in
    /// CRuby). A wrong arity falls through to the full send for its
    /// ArgumentError.
    IvarRead(u32),
    /// The writer twin: frozen check, slot store, the value answered.
    IvarWrite(u32),
    /// A registered row no bare `fn` pointer can represent -- a user
    /// MODULE's bridged method (`MethodImpl::Dynamic`). The registry is
    /// never dropped, so the row is borrowed rather than cloned.
    Row(&'static MethodImpl),
}

/// What `(class, name)` resolves to where resolution is a pure function of
/// the receiver's class -- the caller has checked [`cacheable_class`]. The
/// probe order is `send_in_reason`'s for an object and
/// `send_value_in_reason`'s for anything else, with every probe the quiet
/// gates rule out left out. `None` = the ordinary route has to answer.
pub(super) fn resolve_cached(id: ClassId, name: Symbol, recv: &RubyValue) -> Option<Cached> {
    let registry = REGISTRY.get()?;
    let builtin_row = || {
        let hit = registry.flat_value_hit(id, name)??;
        Some(Cached::Value(hit.f, hit.frame_label))
    };
    let RubyValue::Object(o) = recv else {
        return match crate::runtime_meta::is_boot_singleton(name) {
            true => None,
            false => builtin_row(),
        };
    };
    // `ENV` is an ordinary object whose class IS `Object`, and its own
    // methods are probed by identity ahead of the registry.
    if id == zeo_abi::OBJECT_CLASS {
        return None;
    }
    Some(match registry.lookup_mro(id, name) {
        Some(MethodImpl::Static(f)) => Cached::Obj(*f),
        Some(MethodImpl::CValue(f)) => match registry.accessor_slot(id, name) {
            Some((slot, true)) => Cached::IvarWrite(slot),
            Some((slot, false)) => Cached::IvarRead(slot),
            None => Cached::CObj(*f),
        },
        Some(row @ MethodImpl::Dynamic(_)) => Cached::Row(row),
        // Kernel's methods on an ordinary object. A value subclass runs its
        // builtin rows against a payload, which is the full send's work.
        None if o.builtin_root().is_none() => builtin_row()?,
        None => return None,
    })
}

/// Call what a cache remembered. The class matched, so the receiver has the
/// shape the entry was resolved for.
#[inline(always)]
fn call_cached(
    target: &Cached,
    box_id: u32,
    recv: &RubyValue,
    name: Symbol,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    match (target, recv) {
        (Cached::Obj(f), RubyValue::Object(o)) => f(o, args, block),
        (Cached::CObj(f), RubyValue::Object(_)) => {
            crate::capi::dispatch::call_value_fn(*f, recv, args, block)
        }
        (Cached::Value(f, label), _) => with_c_frame(*label, || f.call(recv, args, block)),
        // The block, if any, is dropped -- an accessor ignores it, exactly
        // as the trampoline released it.
        (Cached::IvarRead(slot), RubyValue::Object(o)) if args.is_empty() => {
            match o.ivar_slot_get(*slot as usize) {
                Some(v) => Ok(v),
                None => send_value_in(box_id, recv, name, args, block),
            }
        }
        (Cached::IvarWrite(slot), RubyValue::Object(o)) if args.len() == 1 => {
            crate::builtins::check_frozen(recv)?;
            match o.ivar_slot_set(*slot as usize, args[0].clone()) {
                Ok(()) => Ok(args[0].clone()),
                Err(_) => send_value_in(box_id, recv, name, args, block),
            }
        }
        (Cached::Row(m), RubyValue::Object(o)) => m.call(o, args, block),
        // A class id cannot be both shapes (and a wrong-arity accessor call
        // needs the real ArgumentError), so fall through to the full send.
        _ => send_value_in(box_id, recv, name, args, block),
    }
}

/// One dynamic call site's monomorphic inline cache.
///
/// Neither resolution shape is walking anything on the hot path -- `lookup_mro`
/// finds the method on the receiver's own class because materialization put it
/// there, and `flat_value_hit` is a prebuilt map -- but both are two hash
/// probes per call, and that was a third of `bm_rbtree`. A site that keeps
/// seeing one receiver class remembers the answer and compares a `u32`.
///
/// Filled ONCE and never replaced, which keeps this a plain `OnceLock` -- no
/// tearing to reason about, no `unsafe`, and no write traffic on the hot path.
/// Every other class the site sees is answered by the program-wide
/// [`method_table`], one probe away.
pub struct CallSite {
    hit: std::sync::OnceLock<(u32, Cached)>,
    /// The class whose body this site sits in -- [`FCALL`] where ruby asks no
    /// visibility question at all. It rides in the site rather than in a call
    /// argument because it is a per-site CONSTANT, and because the hot path
    /// never reads it: a filled site was vetted when it filled.
    caller_class: u32,
}

impl Default for CallSite {
    fn default() -> Self {
        Self::new(FCALL)
    }
}

impl CallSite {
    pub const fn new(caller_class: u32) -> CallSite {
        CallSite {
            hit: std::sync::OnceLock::new(),
            caller_class,
        }
    }

    /// The receiver class this site filled for, or `None` while empty --
    /// test-only introspection of the fill-once contract.
    #[cfg(test)]
    pub(super) fn cached_class(&self) -> Option<u32> {
        self.hit.get().map(|(c, _)| *c)
    }
}

/// [`send_value_in`] with a call-site cache in front of it.
///
/// The cache is consulted only where resolution is a pure function of the
/// receiver's CLASS: box 0 with a dormant overlay, the same gate
/// `flat_value_hit` already uses. Once anything is defined at runtime -- a
/// singleton, a `define_method`, a spliced ancestry, a tombstone -- `is_live`
/// turns it off wholesale, so no invalidation edge has to be maintained.
///
/// Two receiver shapes never cache. `Object` the CLASS, because `ENV` is an
/// ordinary object whose class IS `Object` and its own methods are probed by
/// identity ahead of the registry, so a class-keyed answer would serve
/// `ENV.dup` the wrong body. And a `Class` receiver, whose class methods and
/// reflection set are resolved by an arm of their own further down.
///
/// NOT `#[inline]`: a generated program has tens of thousands of dynamic call
/// sites, and inlining this body into each cost uri 153% more rustc time for
/// no runtime gain -- the work it saves is two hash probes, not a call.
/// The site's own `caller_class` carries the visibility question (see
/// [`explicit_call_barrier`]). It is asked only where the cache does NOT
/// answer: a filled site was already vetted for that receiver class when it
/// filled, and visibility is a function of the same `(receiver class, name)`
/// the cache is keyed by -- so a hit reads neither the field nor the tables.
pub fn send_value_cached(
    site: &'static CallSite,
    box_id: u32,
    recv: &RubyValue,
    name: Symbol,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    cached_send_core(site, box_id, recv, name, args, block, |block| {
        send_value_explicit_in(box_id, recv, name, args, block, site.caller_class)
    })
}

/// The class of a receiver this file's caches may answer for, read in line
/// where the tag alone settles it. `None` for a `Class` receiver, as in
/// [`cacheable_class`].
#[inline(always)]
fn hit_class(recv: &RubyValue) -> Option<ClassId> {
    use zeo_abi::abi::{LAST_HEAP_TAG, ValueTag};
    /// The tag does not settle it.
    const ASK: u32 = u32::MAX;
    const BY_TAG: [u32; LAST_HEAP_TAG as usize + 1] = {
        let mut t = [ASK; LAST_HEAP_TAG as usize + 1];
        t[ValueTag::Nil as usize] = zeo_abi::NIL_CLASS.0;
        t[ValueTag::Int as usize] = zeo_abi::INTEGER_CLASS.0;
        t[ValueTag::BigInt as usize] = zeo_abi::INTEGER_CLASS.0;
        t[ValueTag::Float as usize] = zeo_abi::FLOAT_CLASS.0;
        t[ValueTag::Symbol as usize] = zeo_abi::SYMBOL_CLASS.0;
        t[ValueTag::Str as usize] = zeo_abi::STRING_CLASS.0;
        t[ValueTag::Array as usize] = zeo_abi::ARRAY_CLASS.0;
        t[ValueTag::Hash as usize] = zeo_abi::HASH_CLASS.0;
        t[ValueTag::Range as usize] = zeo_abi::RANGE_CLASS.0;
        t
    };
    match recv {
        RubyValue::Object(o) => Some(o.class_id()),
        RubyValue::Class(_) => None,
        _ => match BY_TAG[recv.tag_byte() as usize] {
            ASK => Some(recv.class_id()),
            id => Some(ClassId(id)),
        },
    }
}

/// A cached send whose site already answered for this class, run straight
/// into `out`: the call most sends are. `None` leaves everything untouched
/// for [`send_value_cached`], which is the whole of the rules; this is only
/// its hit, without the trip through a `Result` that each layer above would
/// copy out and test again.
///
/// # Safety
/// `argv` is `argc` live values, `blk` is null or an owned block, and `out`
/// is writable.
#[inline(always)]
pub(crate) unsafe fn cached_hit(
    site: &CallSite,
    box_id: u32,
    recv: &RubyValue,
    argv: *const RubyValue,
    argc: usize,
    blk: *mut RubyValue,
    out: *mut RubyValue,
) -> Option<i32> {
    use zeo_abi::abi::STATUS_SIGNAL;
    let (class, target) = site.hit.get()?;
    let gates = crate::runtime_meta::gates();
    if box_id != 0
        || crate::runtime_meta::gates_moved(gates)
        || crate::runtime_meta::gates_arity_debug(gates)
        || hit_class(recv)?.0 != *class
        || crate::runtime_meta::gates_cache_off(gates, ClassId(*class))
    {
        return None;
    }
    let raised = |sig| {
        crate::signal::set_pending(sig);
        STATUS_SIGNAL
    };
    match (target, recv) {
        (Cached::CObj(f), RubyValue::Object(_)) => {
            if let Err(sig) = crate::stack_guard::stack_check() {
                // SAFETY: the caller's block is ours to drop.
                drop(unsafe { crate::capi::dispatch::call_views(argv, argc, blk) });
                return Some(raised(sig));
            }
            // SAFETY: the contract above is the body's own.
            Some(unsafe { f(recv, argv, argc, blk, out) })
        }
        (Cached::Value(f, label), _) => {
            if let Err(sig) = crate::stack_guard::stack_check() {
                // SAFETY: the caller's block is ours to drop.
                drop(unsafe { crate::capi::dispatch::call_views(argv, argc, blk) });
                return Some(raised(sig));
            }
            let frame = label.map(crate::frames::synthetic_c_frame_hit);
            match f {
                ValueImpl::C(f) => {
                    // SAFETY: the contract above is the body's own.
                    let status = unsafe { f(recv, argv, argc, blk, out) };
                    drop(frame);
                    Some(status_after_keys(status, out))
                }
                ValueImpl::Rust(f) => {
                    // SAFETY: the contract above.
                    let (args, block) =
                        unsafe { crate::capi::dispatch::call_views(argv, argc, blk) };
                    // Written once, by the body, and read in place, which
                    // handing it to `status_out` would not be: see
                    // `RubyValue::move_to` for what a copy costs here.
                    let r = f(recv, args, block);
                    drop(frame);
                    let status = match &r {
                        Ok(v) => {
                            crate::capi::leakcheck::created(v);
                            // SAFETY: `r` is forgotten, so this moves the
                            // answer out of it.
                            unsafe { RubyValue::move_to(v, out) };
                            std::mem::forget(r);
                            zeo_abi::abi::STATUS_OK
                        }
                        Err(_) => crate::capi::dispatch::raised_out(r),
                    };
                    Some(status_after_keys(status, out))
                }
            }
        }
        (Cached::IvarRead(slot), RubyValue::Object(o)) if argc == 0 && blk.is_null() => {
            let v = o.ivar_slot_get(*slot as usize)?;
            crate::capi::leakcheck::created(&v);
            // SAFETY: the contract above, and `v` is forgotten.
            unsafe { RubyValue::move_to(&v, out) };
            std::mem::forget(v);
            Some(zeo_abi::abi::STATUS_OK)
        }
        // A frozen receiver raises, which the long way does.
        (Cached::IvarWrite(slot), RubyValue::Object(o))
            if argc == 1 && blk.is_null() && !o.is_frozen() =>
        {
            // SAFETY: the contract above.
            let v = unsafe { &*argv };
            if o.ivar_slot_set(*slot as usize, v.clone()).is_err() {
                return None;
            }
            crate::capi::leakcheck::created(v);
            // SAFETY: `out` is writable.
            unsafe { v.clone_to(out) };
            Some(zeo_abi::abi::STATUS_OK)
        }
        _ => None,
    }
}

/// `status`, unless a user `hash` raised while the body projected a key --
/// what [`with_c_frame`] asks after every built-in row.
#[inline(always)]
fn status_after_keys(status: i32, out: *mut RubyValue) -> i32 {
    match crate::value::collections::key_raise_pending() {
        false => status,
        true => key_raise_status(status, out),
    }
}

#[cold]
#[inline(never)]
fn key_raise_status(status: i32, out: *mut RubyValue) -> i32 {
    let Some(sig) = crate::value::collections::take_key_raise() else {
        return status;
    };
    if status == zeo_abi::abi::STATUS_OK {
        // SAFETY: an OK status wrote an answer the caller will not take now.
        let answer = unsafe { std::ptr::read(out) };
        crate::capi::leakcheck::consumed(&answer);
    } else {
        // The parked exception came first, and one of them is all there is
        // room for.
        drop(crate::signal::take_pending());
    }
    crate::signal::set_pending(sig);
    zeo_abi::abi::STATUS_SIGNAL
}

/// [`send_value_cached`] for a VCALL (`foo` bare, argument-less): the same
/// cache, with the vcall MISS tail -- ruby's "undefined local variable or
/// method" NameError instead of NoMethodError.
pub fn send_value_vcall_cached(
    site: &'static CallSite,
    box_id: u32,
    recv: &RubyValue,
    name: Symbol,
) -> Result<RubyValue, Signal> {
    cached_send_core(site, box_id, recv, name, &[], None, |_block| {
        send_value_vcall_in(box_id, recv, name)
    })
}

/// The receiver class a value cache may answer for, or `None` for a receiver
/// this site must send the slow way.
///
/// A `Class` receiver is ruled out FIRST, before the class id is computed or
/// the cache is even read: it resolves through a class-method arm of its own
/// further down, so a site that only ever sees one (`Math.sin`) would
/// otherwise pay the lookup on every call and never fill.
///
/// The gate question is asked WITH the class ([`runtime_meta::gates_cache_off`])
/// rather than about the process: a definition on some other class is no
/// reason for this site to stop caching. The wide bits that remain cover a
/// running definition hook, whose class is only part-built -- a filled cache
/// line would answer for a method that does not exist yet.
#[inline(always)]
fn cacheable_class(box_id: u32, recv: &RubyValue, gates: u16) -> Option<ClassId> {
    if box_id != 0 || matches!(recv, RubyValue::Class(_)) {
        return None;
    }
    let id = recv.class_id();
    (!crate::runtime_meta::gates_cache_off(gates, id)).then_some(id)
}

/// The shared body of the value-cache entries: everything the cache can
/// serve, with the route it cannot serve handed back to `miss` (which gets
/// the untouched block). [`send_value_cached`]'s documentation covers the
/// rules; the kw/splat capi twins reach here through their argument
/// builders with the full trailing-hash argument list.
fn cached_send_core(
    site: &'static CallSite,
    box_id: u32,
    recv: &RubyValue,
    name: Symbol,
    args: &[RubyValue],
    block: Option<RubyValue>,
    miss: impl FnOnce(Option<RubyValue>) -> Result<RubyValue, Signal>,
) -> Result<RubyValue, Signal> {
    // The caller's box, published for the whole send. A cache hit resolves
    // WITHOUT reaching `send_value_in_reason`, which is the other place this
    // is installed -- so a boxed body's `Array.zzz` looked its own row up
    // under box 0 and did not find it. Free for box 0.
    crate::boxes::in_box(box_id, || {
        cached_send_core_inner(site, box_id, recv, name, args, block, miss)
    })
}

fn cached_send_core_inner(
    site: &'static CallSite,
    box_id: u32,
    recv: &RubyValue,
    name: Symbol,
    args: &[RubyValue],
    block: Option<RubyValue>,
    miss: impl FnOnce(Option<RubyValue>) -> Result<RubyValue, Signal>,
) -> Result<RubyValue, Signal> {
    // A cache HIT calls the target without ever reaching
    // `send_value_in_reason`, which is where the dynamic entry's stack
    // check lives -- so the check has to happen here too, or a recursion
    // whose only carrier is a cached send runs the NATIVE stack out and
    // aborts the process instead of raising a rescuable SystemStackError.
    // One TLS read and a compare, beside an atomic load this path already
    // pays.
    crate::stack_guard::stack_check()?;
    // ONE gate-byte load serves both questions this path asks -- the same
    // single atomic load `is_live()` always cost. The moved branch is
    // never taken until a `move: true` send poisons something; from then on
    // a husk receiver raises here, BEFORE the cache can serve a container
    // husk its old class's method (its class id never changed).
    let gates = crate::runtime_meta::gates();
    if crate::runtime_meta::gates_moved(gates) && value_moved(recv) {
        return Err(crate::ractor::moved_object_error());
    }
    // Sending the whole call down the slow route while a hook runs puts that
    // question where it is already asked (`send_in_reason`).
    if let Some(id) = cacheable_class(box_id, recv, gates) {
        let first = site.hit.get();
        if let Some((cached, target)) = first
            && *cached == id.0
        {
            note_dispatch_gated(gates, name);
            return call_cached(target, box_id, recv, name, args, block);
        }
        // Resolved and remembered BEFORE the call, so a recursive method hits
        // its own site on the way down rather than only after the outermost
        // frame returns -- the shape `bm_rbtree` and `bm_splay` have.
        if let Some(entry) = method_table::entry(id, name, recv)
            && let Some(target) = &entry.target
        {
            // The site is vetted before it fills, so a hit on it is too.
            if let Some(reason) = vet_denies(entry.vet, site.caller_class) {
                return missing_or_raise(recv, name, args, block, reason);
            }
            if first.is_none() {
                let _ = site.hit.set((id.0, *target));
            }
            note_dispatch_gated(gates, name);
            return call_cached(target, box_id, recv, name, args, block);
        }
    }
    // Every route the caches did not serve -- a `Class` receiver, a box, a
    // patched class, a name only `method_missing` answers -- still has to ask.
    miss(block)
}

/// One CLASS-method call site's monomorphic inline cache -- `Math.sin(x)`,
/// `Time.now`, `File.read(p)`.
///
/// [`CallSite`] rules a `RubyValue::Class` receiver out before it even reads
/// its cache, because a class value's methods resolve through an arm of their
/// own; the note there names this exact case. So a site that only ever sees
/// `Math` paid the full class-method lookup on every call and never filled --
/// `bm_partial_sums` runs 2.5M iterations of three such sends.
///
/// The receiver class is a COMPILE-TIME constant here (the type is
/// `TyKind::ClassObj(cid)`), so the cache needs no class key on the hot path;
/// the emitted `cid` is compared against the receiver anyway, which costs one
/// `u32` and makes a wrong static type a miss rather than a wrong answer.
/// The caller class is cached alongside, so a shared body -- whose caller
/// varies per call -- misses instead of skipping a visibility question that
/// was answered for somebody else.
/// A site whose flat probe MISSES remembers that too. `Foo.new` on a
/// compiled class is the shape that forced it: `new` is served by the
/// class's constructor rather than by a class-method row, so the probe
/// never hits, and an unfillable site otherwise re-ran the visibility
/// barrier and the failed probe on every single call -- strictly more work
/// than the uncached route it was meant to replace. A remembered miss goes
/// straight to [`send_value_in`], which is LESS work than the uncached
/// route: the barrier was answered when the site filled, and its answer is
/// a function of the same `(receiver class, name, caller)` the key is.
/// What one site remembers: the receiver class it filled for, and either the
/// resolved row and its owner, or `None` for a remembered MISS.
type ClassMethodHit = (u32, Option<(ValueImpl, Option<&'static str>)>);

pub struct ClassMethodSite {
    hit: std::sync::OnceLock<ClassMethodHit>,
    /// The [`ClassVet`] this site last computed, packed with the patch
    /// generation it was computed at: `(gen << 32) | (code + 1)`, and zero
    /// while nothing is remembered.
    ///
    /// A site whose class IS patched cannot fill `hit` -- the answer may
    /// change -- so it took the uncached route, and the uncached route asks
    /// the visibility barrier on every call. The barrier's class arm is two
    /// ancestor walks with a lock acquisition per probe, and it measured
    /// **640ms of a 960ms loop** of 3M calls to a class method a run-time
    /// `extend` supplied. It is a pure function of `(class, name)`, both
    /// per-site constants, so all it needs is a stamp that moves when the
    /// class does.
    ///
    /// A plain `AtomicU64` rather than a second `OnceLock`: this line is
    /// REPLACED, not filled once. Both halves fit in the word, so there is
    /// no allocation to publish and no tearing to reason about -- a reader
    /// that loses the race sees either the old pair or the new one, and each
    /// is self-consistent.
    vet: std::sync::atomic::AtomicU64,
}

impl Default for ClassMethodSite {
    fn default() -> Self {
        Self::new()
    }
}

impl ClassMethodSite {
    pub const fn new() -> ClassMethodSite {
        ClassMethodSite {
            hit: std::sync::OnceLock::new(),
            vet: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// The caller class this site filled for, or `None` while empty --
    /// test-only introspection.
    #[cfg(test)]
    pub(super) fn cached_caller(&self) -> Option<u32> {
        self.hit.get().map(|(c, _)| *c)
    }

    /// Whether the fill remembered a MISS (`Some(true)`) or a resolved row
    /// (`Some(false)`); `None` while empty. Test-only introspection.
    #[cfg(test)]
    pub(super) fn cached_is_miss(&self) -> Option<bool> {
        self.hit.get().map(|(_, t)| t.is_none())
    }
}

/// [`send_value_explicit_in`] with a class-method cache in front of it, for a
/// receiver whose class `cid` is statically known.
///
/// Fills from [`Registry::flat_class_hit`] ONLY. Under `!gates_live` every
/// probe that precedes it in [`send_value_in_reason`] -- the `class << self`
/// undef set, a runtime `define_singleton_method`, a value singleton -- is
/// itself gated off, so a flat hit IS the answer, and the routes that follow
/// it (an extended module, a minted struct class, the Class/Module table) are
/// only reached when the flat probe found nothing and so never fill a site.
pub fn send_class_cached(
    site: &'static ClassMethodSite,
    cid: u32,
    recv: &RubyValue,
    name: Symbol,
    args: &[RubyValue],
    block: Option<RubyValue>,
    caller_class: u32,
) -> Result<RubyValue, Signal> {
    // A hit skips the dynamic entry, and with it the stack check -- see
    // `send_value_cached`.
    crate::stack_guard::stack_check()?;
    let gates = crate::runtime_meta::gates();
    // One gate-byte load, same as `send_value_cached`: the site stands down
    // while THIS class may have been redefined, and a poisoned (moved)
    // program takes the slow route so the husk raise stays in one place.
    //
    // The class asked about is the RECEIVER class, not the receiver's class:
    // a class method lives on the class itself, and every runtime write to
    // one -- `def self.x` through `define_singleton_method`, an `undef` or
    // `remove` inside `class << self`, a singleton visibility mark -- patches
    // that id (see `runtime_meta::mark_singletons_for`).
    if !crate::runtime_meta::gates_cache_off(gates, ClassId(cid))
        && !crate::runtime_meta::gates_moved(gates)
        && matches!(recv, RubyValue::Class(c) if c.0 == cid)
    {
        if let Some((cached_caller, target)) = site.hit.get() {
            if *cached_caller == caller_class {
                return match target {
                    Some((f, label)) => {
                        note_dispatch_gated(gates, name);
                        with_c_frame(*label, || f.call(recv, args, block))
                    }
                    None => send_value_in(0, recv, name, args, block),
                };
            }
        } else {
            // Vetted BEFORE it fills, exactly as `send_value_cached` does, so
            // every later hit on the site is vetted too.
            if let Some(reason) = explicit_call_barrier(recv, name, caller_class) {
                return missing_or_raise(recv, name, args, block, reason);
            }
            // A builtin `new` whose class the program reopened with its own
            // `initialize` belongs to `Class#new` -- see
            // `builtin_new_gave_way`. Decided BEFORE the site fills, so the
            // cache never remembers the fused row.
            // Box 0 only. The emitter already refuses this cache inside a box
            // (`call.rs` requires `fx.box_id == 0`), and this keeps the rule
            // true at the point that depends on it: the site remembers ONE
            // target, so a boxed row must never fill it.
            let target = match crate::dispatch::builtin_new_gave_way(ClassId(cid), name)
                || crate::boxes::current_box() != 0
            {
                true => None,
                false => REGISTRY
                    .get()
                    .and_then(|r| r.flat_class_hit(ClassId(cid), name)),
            };
            let _ = site.hit.set((caller_class, target));
            return match target {
                Some((f, label)) => {
                    note_dispatch_gated(gates, name);
                    with_c_frame(label, || f.call(recv, args, block))
                }
                None => send_value_in(0, recv, name, args, block),
            };
        }
    }
    // The uncached route, with the one piece of it this site CAN remember.
    //
    // A site whose class is patched never fills `hit`, so it re-ran the whole
    // barrier on every call -- and the barrier's class arm is two ancestor
    // walks, each probe taking the overlay's lock. That was 640ms of a 960ms
    // loop of 3M calls to a class method a run-time `extend` supplied.
    // `class_vet_at` reduces it to a load while the program's definitions
    // stand still, and re-asks the moment one moves.
    if caller_class != FCALL
        && !crate::runtime_meta::gates_cache_wide(gates)
        && matches!(recv, RubyValue::Class(c) if c.0 == cid)
    {
        return match class_vet_at(site, ClassId(cid), name) {
            ClassVet::Private => missing_or_raise(recv, name, args, block, MissingReason::Private),
            ClassVet::Provided => send_value_in(0, recv, name, args, block),
            // The caller-dependent remainder is not this site's to remember.
            ClassVet::NotProvided => {
                send_value_explicit_in(0, recv, name, args, block, caller_class)
            }
        };
    }
    send_value_explicit_in(0, recv, name, args, block, caller_class)
}

/// [`send_value_in`] behind ruby's explicit-receiver barrier. The uncached
/// entry point, and the one every non-cacheable route funnels into.
pub fn send_value_explicit_in(
    box_id: u32,
    recv: &RubyValue,
    name: Symbol,
    args: &[RubyValue],
    block: Option<RubyValue>,
    caller_class: u32,
) -> Result<RubyValue, Signal> {
    match explicit_call_barrier(recv, name, caller_class) {
        Some(reason) => missing_or_raise(recv, name, args, block, reason),
        None => send_value_in(box_id, recv, name, args, block),
    }
}

/// [`explicit_call_barrier`]'s CLASS arm as a value.
///
/// A pure function of `(class, name)`: neither outcome reads the caller, so
/// it can be remembered where the whole barrier cannot ([`ClassMethodSite`]'s
/// `vet`). The `NotProvided` arm hands the call to the rest of the barrier,
/// which does read the caller.
#[derive(Clone, Copy, PartialEq)]
enum ClassVet {
    /// `private_class_method` here or up the singleton chain.
    Private,
    /// The class supplies the name, so nothing below may overrule it.
    /// `File.open` is File's own public singleton method; the instance walk
    /// would reach past it to the private `Kernel#open`, which is not on
    /// File's singleton chain at all.
    Provided,
    /// It does not; the rest of the barrier decides.
    NotProvided,
}

fn class_vet(cid: ClassId, name: Symbol) -> ClassVet {
    if class_method_is_private(cid, name) {
        return ClassVet::Private;
    }
    match class_method_owner(cid, name).is_some() {
        true => ClassVet::Provided,
        false => ClassVet::NotProvided,
    }
}

/// [`class_vet`] for a `ClassMethodSite`, remembered against the patch
/// generation. Two ancestor walks become one relaxed load once the program's
/// definitions have run.
fn class_vet_at(site: &'static ClassMethodSite, cid: ClassId, name: Symbol) -> ClassVet {
    use std::sync::atomic::Ordering;
    let stamp = crate::runtime_meta::patch_gen();
    let word = site.vet.load(Ordering::Relaxed);
    if word != 0 && (word >> 32) as u32 == stamp {
        return match word as u8 {
            1 => ClassVet::Private,
            2 => ClassVet::Provided,
            _ => ClassVet::NotProvided,
        };
    }
    let vet = class_vet(cid, name);
    let code = match vet {
        ClassVet::Private => 1u64,
        ClassVet::Provided => 2,
        ClassVet::NotProvided => 3,
    };
    site.vet
        .store((u64::from(stamp) << 32) | code, Ordering::Relaxed);
    vet
}

/// The `caller_class` that means "run no visibility check" -- ruby's
/// `VM_CALL_FCALL`. The compiler passes it for an implicit receiver, for a
/// literal `self` receiver (allowed to reach a private method since 2.7), and
/// for `send`/`__send__`, which are visibility-blind by design.
pub const FCALL: u32 = u32::MAX;

/// Ruby's barrier on an explicit-receiver call (`rb_method_call_status`,
/// `vm_eval.c:837`), or `None` to let the call through. A name nothing defines
/// is `None` too: that is `NoEntry`'s job, and it carries a different message.
///
/// `caller_class` stands in for CRuby's caller `self`. The rule there is
/// `self.is_a?(owner)`, and an instance of `caller_class` is a kind of `owner`
/// exactly when `caller_class` has `owner` in its ancestry -- so the class the
/// call site sits in decides it, with no runtime `self` to thread through.
fn explicit_call_barrier(
    recv: &RubyValue,
    name: Symbol,
    caller_class: u32,
) -> Option<MissingReason> {
    if caller_class == FCALL {
        return None;
    }
    // A CLASS receiver's class methods keep their own visibility table; the
    // instance walk below reads Class/Module's, which says nothing about them.
    if let RubyValue::Class(cid) = recv {
        let (gates, box_id) = (crate::runtime_meta::gates(), crate::boxes::current_box());
        if method_table::class_fallthrough(gates, box_id, *cid, name).is_some_and(|r| r.public) {
            return None;
        }
        match class_vet(*cid, name) {
            ClassVet::Private => return Some(MissingReason::Private),
            ClassVet::Provided => return None,
            ClassVet::NotProvided => {}
        }
    }
    // ENV's rows are SINGLETON methods on one object, and dispatch probes them
    // by identity because `ENV.class` is `Object` (see `builtins::env`). The
    // instance walk below reads `Object`'s table, which knows nothing about
    // them -- so `ENV.select` was refused as the private `Kernel#select` that
    // ENV's own public row shadows. One pointer compare, on the vet path only.
    if let RubyValue::Object(o) = recv
        && crate::builtins::env::is_env_obj(o)
        && crate::builtins::env::lookup(name.name_str()).is_some()
    {
        return None;
    }
    // A row installed on THIS OBJECT answers before its class does, so its own
    // mark decides. `recv.class_id()` names the ordinary class and knows
    // nothing about it. Asked here and not in `method_vet`, which caches by
    // `(class, name)`: a per-object mark is not a function of the class -- and
    // a program with any singleton at all is `is_live`, so no cache serves it.
    if let Some(vis) = object_singleton_visibility(recv, name) {
        return match vis {
            MethodVisibility::Public => None,
            MethodVisibility::Private => Some(MissingReason::Private),
            // The singleton class is the owner, and nothing else is kin to it.
            MethodVisibility::Protected => Some(MissingReason::Protected),
        };
    }
    match instance_method_visibility(recv.class_id(), name)? {
        MethodVisibility::Public => None,
        MethodVisibility::Private => Some(MissingReason::Private),
        MethodVisibility::Protected => {
            let owner = method_owner(recv.class_id(), name)?;
            let kin = caller_class == owner.0
                || ancestors_of_value(ClassId(caller_class)).contains(&owner);
            (!kin).then_some(MissingReason::Protected)
        }
    }
}

/// What `defined?(recv.name)` asks: whether that call, written where it is,
/// would reach a method. Visibility counts as it does for the call, and a name
/// nothing defines is put to `respond_to_missing?`.
pub fn defined_call(recv: &RubyValue, name: Symbol, caller_class: u32) -> Result<bool, Signal> {
    if caller_class == FCALL {
        return super::responds_to_or_missing(recv, name, true);
    }
    if super::responds_to_value(recv, name, true) {
        return Ok(explicit_call_barrier(recv, name, caller_class).is_none());
    }
    let q = [RubyValue::Symbol(name), RubyValue::Bool(false)];
    let claimed = super::check_send(recv, crate::symbol::wk::respond_to_missing(), &q)?;
    Ok(claimed.is_some_and(|v| v.truthy()))
}

/// What a filled [`DynCallerSite`] must still ask on a hit, given the caller
/// class that arrives PER CALL. Everything else [`explicit_call_barrier`]
/// asks is a function of the `(receiver class, name)` pair the cache is
/// keyed by, so it is answered once, at fill.
#[derive(Clone, Copy)]
pub(super) enum Vet {
    /// No visibility question at all -- the overwhelmingly common case; a
    /// hit does zero extra work.
    Public,
    /// Reachable only from an `FCALL` caller.
    Private,
    /// Reachable when the caller class is kin to the owner -- the one rule
    /// that still needs the per-call caller, so the owner rides along.
    Protected(u32),
}

/// The [`Vet`] for `(class, name)`: [`explicit_call_barrier`]'s instance
/// walk, split at the caller-dependent step. Only asked for a non-`Class`
/// receiver -- the class-method half of the barrier never reaches a cache.
pub(super) fn method_vet(class: ClassId, name: Symbol) -> Vet {
    match instance_method_visibility(class, name) {
        None | Some(MethodVisibility::Public) => Vet::Public,
        Some(MethodVisibility::Private) => Vet::Private,
        // No owner row means the barrier waves the call through (its `?`).
        Some(MethodVisibility::Protected) => match method_owner(class, name) {
            Some(owner) => Vet::Protected(owner.0),
            None => Vet::Public,
        },
    }
}

/// Ask `vet` about one caller. `Public` answers before the `FCALL` compare,
/// so the common case is one branch and done.
#[inline]
fn vet_denies(vet: Vet, caller_class: u32) -> Option<MissingReason> {
    match vet {
        Vet::Public => None,
        _ if caller_class == FCALL => None,
        Vet::Private => Some(MissingReason::Private),
        Vet::Protected(owner) => {
            let kin = caller_class == owner
                || ancestors_of_value(ClassId(caller_class)).contains(&ClassId(owner));
            (!kin).then_some(MissingReason::Protected)
        }
    }
}

/// What one construction site resolved `initialize` to, under quiet gates
/// -- the exact target [`run_initialize`]'s walk would find, so a hit is
/// the same call minus the walk. `Dynamic` never caches ([`Cached`]'s
/// fat-pointer rule), so it has no arm here.
#[derive(Clone, Copy)]
enum InitTarget {
    /// A registry object-channel row (`MethodImpl::Static`).
    Obj(MethodFn),
    /// A Cranelift-compiled body (`MethodImpl::CValue`).
    CObj(crate::capi::ValueFn),
    /// A value-channel row a builtin REOPEN registered on an ancestor.
    Value(ValueImpl),
    /// No `initialize` anywhere in the chain: zero-arity accept, exactly
    /// `run_initialize`'s tail (including its ArgumentError shape).
    None,
}

/// What one `Foo.new` site remembered: the class's layout row (skipping
/// the `LAYOUTS` lock per construction) and the resolved `initialize`.
struct NewHit {
    layout: &'static crate::compiled_object::ClassLayout,
    init: InitTarget,
}

/// One compiled-construction site's cache (`Foo.new` where the emitter
/// proved the class constructs statically). The class id is a per-site
/// COMPILE-TIME constant -- the emitted `cid` argument -- so the hit needs
/// no key compare at all; the fill-once `OnceLock` and the gates bypass
/// carry the invalidation story ([`CallSite`]'s model: anything defined at
/// runtime flips `gates_live` and the cache stands down wholesale).
pub struct ClassNewSite {
    hit: std::sync::OnceLock<NewHit>,
}

impl Default for ClassNewSite {
    fn default() -> Self {
        Self::new()
    }
}

impl ClassNewSite {
    pub const fn new() -> ClassNewSite {
        ClassNewSite {
            hit: std::sync::OnceLock::new(),
        }
    }
}

/// Resolve what [`run_initialize`] would call for `class` UNDER QUIET
/// GATES: the per-ancestor two-channel walk, minus every `is_live`-gated
/// probe (all off while the cache is consulted at all). `None` = do not
/// fill (a `Dynamic` target, or a class with no layout row).
fn resolve_new_hit(class: ClassId) -> Option<NewHit> {
    let layout = crate::compiled_object::layout_of(class)?;
    let init = crate::symbol::wk::initialize();
    for &anc in ancestors_of_value(class) {
        if let Some(m) = registry().lookup(anc, init) {
            return match m {
                MethodImpl::Static(f) => Some(NewHit {
                    layout,
                    init: InitTarget::Obj(*f),
                }),
                MethodImpl::CValue(f) => Some(NewHit {
                    layout,
                    init: InitTarget::CObj(*f),
                }),
                MethodImpl::Dynamic(_) => None,
            };
        }
        if let Some(f) = value_method(anc, 0, init) {
            return Some(NewHit {
                layout,
                init: InitTarget::Value(f),
            });
        }
    }
    Some(NewHit {
        layout,
        init: InitTarget::None,
    })
}

/// `Foo.new` on a statically-constructed class, behind a [`ClassNewSite`]:
/// a hit allocates and calls the remembered `initialize` directly --
/// no `LAYOUTS` lock, no ancestor walk. Anything the cache does not serve
/// (live overlay, moved poison, a `Dynamic` target) takes the same
/// allocate-and-walk the uncached entry runs.
pub fn class_new_cached(
    site: &'static ClassNewSite,
    class: ClassId,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    // A hit never reaches a dynamic entry's stack check, so recursion
    // through a constructor (`initialize` building children) must be
    // checked here -- `send_value_cached`'s rule.
    crate::stack_guard::stack_check()?;
    let gates = crate::runtime_meta::gates();
    if !crate::runtime_meta::gates_cache_off(gates, class)
        && !crate::runtime_meta::gates_moved(gates)
    {
        let hit = match site.hit.get() {
            Some(h) => Some(h),
            // Resolve BEFORE the call fills anything (`CallSite`'s rule),
            // so a recursive constructor hits its own site on the way down.
            None => match resolve_new_hit(class) {
                Some(h) => {
                    let _ = site.hit.set(h);
                    site.hit.get()
                }
                None => None,
            },
        };
        if let Some(h) = hit {
            let obj = crate::compiled_object::CompiledObject::alloc(class, h.layout);
            return match &h.init {
                InitTarget::Obj(f) => f(&obj, args, block).map(|_| RubyValue::Object(obj)),
                // `MethodImpl::call`'s CValue arm verbatim: a borrowed
                // VIEW of the receiver, no Arc bump for the call.
                InitTarget::CObj(f) => {
                    let view = std::mem::ManuallyDrop::new(RubyValue::Object(unsafe {
                        std::ptr::read(&obj)
                    }));
                    crate::capi::dispatch::call_value_fn(*f, &view, args, block)
                        .map(|_| RubyValue::Object(obj))
                }
                InitTarget::Value(f) => f
                    .call(&RubyValue::Object(obj.clone()), args, block)
                    .map(|_| RubyValue::Object(obj)),
                InitTarget::None => {
                    // `run_initialize`'s tail, verbatim: the inherited
                    // zero-arity `initialize` rejects arguments with
                    // CRuby's message and frame.
                    if !args.is_empty() {
                        let __frame = crate::frames::synthetic_c_frame("BasicObject#initialize");
                        return Err(arg_error!(
                            "wrong number of arguments (given {}, expected 0)",
                            args.len()
                        ));
                    }
                    Ok(RubyValue::Object(obj))
                }
            };
        }
    }
    // The uncached route: allocate under the LAYOUTS lock and walk.
    let layout = match crate::compiled_object::layout_of(class) {
        Some(l) => l,
        None => panic!(
            "zeo_rt_class_new_instance: no layout registered for class {}",
            class.0
        ),
    };
    let obj = crate::compiled_object::CompiledObject::alloc(class, layout);
    run_initialize(class, &obj, args, block).map(|()| RubyValue::Object(obj))
}

/// A dynamic call site whose CALLER class is a per-call fact rather than a
/// per-site constant: a site inside a shared body (one emitted function
/// serving a whole hierarchy, where the runtime `self.class` decides
/// visibility) or inside a re-homed block. [`CallSite`] bakes the caller in
/// and vets once at fill; here the vet's caller-independent half is cached
/// (see [`Vet`]) and the caller-dependent remainder is asked per hit.
///
/// Same fill-once discipline as [`CallSite`], for the same reasons; the
/// emitter mints one `zeo_cm_sites` slot per site (`Fx::cm_site_ptr`),
/// never shared between sites.
pub struct DynCallerSite {
    hit: std::sync::OnceLock<(u32, Vet, Cached)>,
}

impl DynCallerSite {
    pub const fn new() -> DynCallerSite {
        DynCallerSite {
            hit: std::sync::OnceLock::new(),
        }
    }

    /// The receiver class this site filled for, or `None` while empty --
    /// test-only introspection (a denied call must fill nothing).
    #[cfg(test)]
    pub(super) fn cached_class(&self) -> Option<u32> {
        self.hit.get().map(|(c, _, _)| *c)
    }
}

impl Default for DynCallerSite {
    fn default() -> Self {
        Self::new()
    }
}

/// [`send_value_cached`] for a [`DynCallerSite`]: the same cache gates and
/// fill discipline, with the visibility question split so a hit pays only
/// the caller-dependent remainder -- nothing at all for a public target.
/// Every route the cache does not serve funnels into
/// [`send_value_explicit_in`] unchanged. NOT `#[inline]`, for `CallSite`'s
/// reason.
pub fn send_value_dyn_cached(
    site: &'static DynCallerSite,
    box_id: u32,
    recv: &RubyValue,
    name: Symbol,
    args: &[RubyValue],
    block: Option<RubyValue>,
    caller_class: u32,
) -> Result<RubyValue, Signal> {
    // Same rule as `send_value_cached`: a hit never reaches the dynamic
    // entry's stack check, so recursion carried by this cache must be
    // checked here or it aborts instead of raising SystemStackError.
    crate::stack_guard::stack_check()?;
    let gates = crate::runtime_meta::gates();
    if crate::runtime_meta::gates_moved(gates) && value_moved(recv) {
        return Err(crate::ractor::moved_object_error());
    }
    if let Some(id) = cacheable_class(box_id, recv, gates) {
        let first = site.hit.get();
        let found = match first {
            Some((cached, vet, target)) if *cached == id.0 => Some((*vet, target)),
            _ => method_table::entry(id, name, recv)
                .and_then(|e| e.target.as_ref().map(|target| (e.vet, target))),
        };
        if let Some((vet, target)) = found {
            // Asked before the site fills: a denied call fills nothing.
            if let Some(reason) = vet_denies(vet, caller_class) {
                return missing_or_raise(recv, name, args, block, reason);
            }
            if first.is_none() {
                let _ = site.hit.set((id.0, vet, *target));
            }
            note_dispatch_gated(gates, name);
            return call_cached(target, box_id, recv, name, args, block);
        }
    }
    send_value_explicit_in(box_id, recv, name, args, block, caller_class)
}
