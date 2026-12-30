//! Runtime string `eval`, and the seam it reaches the compiler through.
//!
//! A snippet is COMPILED, by the same front end and the same Cranelift
//! emitter a whole program is. The compiler cannot be a plain
//! dependency -- the runtime must not depend on it -- so the runtime
//! declares the seam here and the `zeo` library reaches down and fills it
//! through [`install`]. An AOT program carries the installer only when it
//! can eval at all, which is what lets the linker drop the compiler from
//! every program that cannot.
//!
//! There is no second implementation of Ruby behind this. What the
//! compiler declines, it declines LOUDLY.

pub use crate::builtins::binding::RBinding;
use crate::{RubyValue, Signal};
use std::sync::OnceLock;

/// Everything an evaluator needs about one `eval` call.
pub struct EvalRequest<'a> {
    /// The source text.
    pub src: &'a str,
    /// What `__FILE__`/`__LINE__` report -- `eval`'s own 3rd/4th arguments
    /// when given, `("(eval)", 1)` otherwise.
    pub file: &'a str,
    pub line: u32,
    /// The `self` every implicit-receiver call and `@ivar` binds to.
    pub self_val: RubyValue,
    /// Defining box for constant and global resolution.
    pub box_id: u32,
    pub mode: EvalMode,
    /// The enclosing scope's frame label -- the snippet runs in the
    /// caller's name, not the entry cfunc's.
    pub label: &'static str,
    /// The Binding the source runs in, when it has one: its locals ARE the
    /// eval's locals (shared cells, so a write reaches the compiled
    /// frame), its `self` is the receiver, and its cref is what a constant
    /// resolves against.
    pub binding: Option<&'a RBinding>,
    /// The LEXICAL class chain a bare constant searches, innermost first
    /// and excluding the top level -- CRuby's cref list. Empty for an
    /// ordinary eval, whose one cref [`cref_of`] reads off the binding or
    /// the mode; a `class` body opened inside a snippet runs as an eval of
    /// its own and prepends its class to the chain it inherited, which is
    /// what lets `class Inside` written in `Wrap.class_eval` still see
    /// `Wrap::IN_WRAP`.
    pub cref_chain: &'a [zeo_abi::ClassId],
}

/// The lexical classes a snippet runs under -- CRuby's cref list.
#[derive(Default)]
pub struct Cref {
    /// What a bare constant searches, innermost first. A constant the source
    /// writes, and a `class` it opens, belong to the first one.
    pub chain: Vec<zeo_abi::ClassId>,
    /// What a NameError qualifies a missing constant with.
    pub name: Option<String>,
    /// The class a `@@x` belongs to, which skips every singleton class
    /// (`vm_get_cvar_base`). `None` is ruby's toplevel, where one raises.
    pub cvar_base: Option<zeo_abi::ClassId>,
}

/// The cref of one eval. A Binding names its capture's own. The two `*_eval`
/// string forms push the receiver onto the CALLER's chain: `class_eval` the
/// class itself, `instance_eval` the class the receiver's methods come from,
/// which is its singleton class where it has one. A `class` body opened
/// inside a snippet prepends its own.
///
/// The compiler and the runtime must read this from ONE place, or a
/// constant resolves differently depending on which one ran it.
pub fn cref_of(req: &EvalRequest<'_>) -> Cref {
    // The caller's chain comes with its Binding, or off the published stack
    // when a reflective send brought the call here.
    let caller = || match req.binding {
        Some(b) => b.cref.clone(),
        None => caller_cref(),
    };
    let mut chain = match (req.mode, &req.self_val) {
        _ if !req.cref_chain.is_empty() => req.cref_chain.to_vec(),
        (EvalMode::ClassEval, RubyValue::Class(cid)) => {
            let mut chain = vec![*cid];
            chain.extend(caller());
            chain
        }
        (EvalMode::InstanceEval, recv) => {
            let mut chain = vec![methods_come_from(recv)];
            chain.extend(caller());
            chain
        }
        _ => req.binding.map(|b| b.cref.clone()).unwrap_or_default(),
    };
    // `Object`'s table IS the top level, which every search ends at anyway.
    let name = chain
        .first()
        .filter(|&&head| head != zeo_abi::OBJECT_CLASS)
        .and_then(|&head| crate::dispatch::class_name(head));
    let first_written = usize::from(req.mode == EvalMode::InstanceEval);
    let cvar_base = chain[first_written.min(chain.len())..]
        .iter()
        .copied()
        .find(|&c| {
            crate::runtime_meta::singleton_owner_value(c).is_none()
        })
        .filter(|&c| c != zeo_abi::OBJECT_CLASS);
    chain.retain(|&c| c != zeo_abi::OBJECT_CLASS);
    Cref {
        chain,
        name,
        cvar_base,
    }
}

/// `CLASS_OF` for `instance_eval`'s cref. An ordinary object answers its
/// singleton class only when that class holds constants or modules of its own:
/// the compiled snippet is cached by its cref, and one singleton class per
/// object would compile the same source again for each.
fn methods_come_from(recv: &RubyValue) -> zeo_abi::ClassId {
    let singleton = match recv {
        RubyValue::Class(_) => crate::runtime_meta::runtime_singleton_class(recv),
        _ if crate::runtime_meta::has_singleton_class(recv) => {
            crate::runtime_meta::runtime_singleton_class(recv)
        }
        _ => return recv.class_id(),
    };
    match singleton {
        Ok(RubyValue::Class(c))
            if matches!(recv, RubyValue::Class(_))
                || !crate::constants::const_names_of(c.0).is_empty()
                || !crate::runtime_meta::extended_modules(recv).is_empty() =>
        {
            c
        }
        _ => recv.class_id(),
    }
}

/// The block channel and `super` target a snippet reaches through.
///
/// `yield`, `block_given?` and a bare `super` written at a snippet's own
/// level belong to the method the `eval` was called from -- CRuby reads
/// them off the caller's control frame, which zeo has no equivalent of.
/// So a compiled scope that LEXICALLY contains a run-time `eval`
/// publishes its own home for the length of the call, and the snippet
/// reads the top of the stack. A block publishes the home it inherited
/// (`ProcEnv::lexical_blk`), which is what keeps an `eval` written inside
/// one aimed at the enclosing method rather than at whatever Ruby method
/// happens to be driving the block.
pub struct EvalHome {
    block: Option<RubyValue>,
    /// The enclosing method's own arguments and `super` target. `None` for
    /// a block's home -- a block carries neither, and a snippet that needs
    /// one says so rather than forwarding nothing.
    zsuper: Option<(Vec<RubyValue>, zeo_abi::ClassId, crate::Symbol)>,
}

thread_local! {
    static EVAL_HOMES: std::cell::RefCell<Vec<EvalHome>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Each entry is one scope's LEXICAL class chain, innermost first --
    /// published on entry by any scope that lexically contains a run-time
    /// eval, popped on every exit. The top is what CRuby reads off the
    /// caller's control frame when a string `*_eval` builds its cref.
    /// Separate from `EVAL_HOMES`: a class body publishes a cref but no
    /// home (`has_home` false is what makes its `yield` an Invalid yield).
    static CREF_STACK: std::cell::RefCell<Vec<Vec<zeo_abi::ClassId>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// See [`crate::ec`] -- the stack is per-fiber, like every other
/// frame-shaped piece of ambient state.
pub(crate) fn swap_eval_homes(other: &mut Vec<EvalHome>) {
    EVAL_HOMES.with_borrow_mut(|h| std::mem::swap(h, other));
}

/// See [`crate::ec`] -- per-fiber, like `swap_eval_homes`.
pub(crate) fn swap_cref_stack(other: &mut Vec<Vec<zeo_abi::ClassId>>) {
    CREF_STACK.with_borrow_mut(|h| std::mem::swap(h, other));
}

pub fn cref_push(chain: Vec<zeo_abi::ClassId>) {
    CREF_STACK.with(|h| h.borrow_mut().push(chain));
}

pub fn cref_pop() {
    CREF_STACK.with(|h| {
        h.borrow_mut().pop();
    });
}

/// The calling scope's lexical class chain, innermost first -- empty when
/// the caller published none (the top level, or a scope the compiler did
/// not see an eval call in).
#[must_use]
pub fn caller_cref() -> Vec<zeo_abi::ClassId> {
    CREF_STACK.with(|h| h.borrow().last().cloned().unwrap_or_default())
}

/// Publish this scope's block channel (and, for a method, what a bare
/// `super` written in a snippet would forward) for the length of the call.
pub fn home_push(
    block: Option<RubyValue>,
    zsuper: Option<(Vec<RubyValue>, zeo_abi::ClassId, crate::Symbol)>,
) {
    EVAL_HOMES.with(|h| h.borrow_mut().push(EvalHome { block, zsuper }));
}

pub fn home_pop() {
    EVAL_HOMES.with(|h| {
        h.borrow_mut().pop();
    });
}

/// The block a snippet's `yield`/`block_given?` means, or `None` where no
/// enclosing scope has one.
#[must_use]
pub fn home_block() -> Option<RubyValue> {
    EVAL_HOMES.with(|h| h.borrow().last().and_then(|e| e.block.clone()))
}

/// Whether any enclosing scope published a home at all. `false` means the
/// `eval` was called from a scope that can never have a block -- the top
/// level, or a class body -- which is what makes a `yield` written in the
/// snippet CRuby's compile-time `Invalid yield` rather than a run-time
/// `LocalJumpError`.
#[must_use]
pub fn has_home() -> bool {
    EVAL_HOMES.with(|h| !h.borrow().is_empty())
}

/// Box `box_id`'s `$LOADED_FEATURES`, for a compile that must not splice
/// a file the program already ran.
#[must_use]
pub fn loaded_features(box_id: u32) -> Vec<String> {
    crate::globals::loaded_features_in(box_id)
}

/// `yield` written at a snippet's own level.
pub fn home_yield(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    match home_block() {
        Some(RubyValue::Proc(p)) => p.call(args),
        _ => Err(crate::builtins::local_jump_error!("no block given (yield)")),
    }
}

/// The `(defining class, name)` a `super` written at a snippet's own
/// level resumes from -- the enclosing method's, published for the call.
#[must_use]
pub fn home_super_target() -> Option<(zeo_abi::ClassId, crate::Symbol)> {
    EVAL_HOMES.with(|h| {
        h.borrow()
            .last()
            .and_then(|e| e.zsuper.as_ref().map(|(_, c, n)| (*c, *n)))
    })
}

/// `defined?(super)` written at a snippet's own level: the same walk,
/// without running it. Nil where no enclosing method published a target,
/// which is what CRuby answers for an `eval` at the top level.
#[must_use]
pub fn home_super_defined(recv: &RubyValue) -> bool {
    EVAL_HOMES
        .with(|h| h.borrow().last().and_then(|e| e.zsuper.clone()))
        .is_some_and(|(_, defining, name)| crate::dispatch::super_defined(recv, defining, name))
}

/// A bare `super` written at a snippet's own level: the enclosing
/// method's own arguments, resumed after the class that defined it.
pub fn home_super(recv: &RubyValue) -> Result<RubyValue, Signal> {
    let home = EVAL_HOMES.with(|h| {
        h.borrow()
            .last()
            .and_then(|e| e.zsuper.clone().map(|z| (z, e.block.clone())))
    });
    match home {
        Some(((args, defining, name), block)) => {
            crate::dispatch::send_super_from(recv, defining, name, &args, block)
        }
        None => Err(crate::builtins::not_impl_error!(
            "a bare `super` inside an `eval` forwards the enclosing method's arguments, which \
             zeo hands a snippet only where the `eval` is written in the method itself"
        )),
    }
}

/// Reserve `n` flip-flop latch ids for one compiled snippet -- see
/// `flipflop::reserve`. A snippet is compiled by a fresh compiler whose
/// ids start at zero, which are the running program's own.
#[must_use]
pub fn reserve_flip_flops(n: u32) -> u32 {
    crate::flipflop::reserve(n)
}

/// One `using` site's activation slot: the refinements the module named
/// there holds, resolved when the `using` RUNS.
///
/// A snippet's `using` cannot be resolved at compile time -- the module is
/// a run-time constant, and what it refines lives in the running program's
/// registry, which the snippet's own fresh compiler has no entry for. So
/// the site reserves a slot (ids are global, exactly like a flip-flop
/// latch's), fills it when it runs, and every call site the `using` covers
/// reads it. A slot outlives the call, which is what lets a `def` written
/// after the `using` in the same snippet still see the refinement.
///
/// A program's own `using` takes the same road when its module is a value.
///
/// The activations are `(refined class, refinement module, is class side)`.
type Activations = Vec<(zeo_abi::ClassId, zeo_abi::ClassId, bool)>;

#[derive(Clone, Default)]
struct UsingSlot {
    active: Activations,
    /// The module whose `refine` block this slot covers. The block sees each
    /// refinement the module gains, later ones included, where a `using` sees
    /// those there when it ran.
    refining: Option<zeo_abi::ClassId>,
}

thread_local! {
    /// See [`expect_refine`].
    static REFINE_SLOT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Notes that the `Module#refine` about to run is the call `slot` belongs to.
pub(crate) fn expect_refine(slot: u32) {
    REFINE_SLOT.set(Some(slot));
}

/// `module` has just gained a refinement, whose block has not run yet: the
/// slots of its `refine` blocks see it from here on.
pub(crate) fn refinement_minted(module: zeo_abi::ClassId) {
    let site = REFINE_SLOT.take();
    let mut slots = USING_SLOTS
        .lock()
        .expect("the using table is never poisoned");
    if let Some(slot) = site.and_then(|s| slots.get_mut(s as usize)) {
        slot.refining = Some(module);
    }
    for slot in slots.iter_mut().filter(|s| s.refining == Some(module)) {
        slot.active = activations_of(module);
    }
}

/// `using module` in a program, run as the call it is: ruby activates for
/// `main` and for a module, and `using` is any other method elsewhere.
pub(crate) fn using_value(
    box_id: u32,
    recv: &RubyValue,
    module: &RubyValue,
    slot: u32,
) -> Result<RubyValue, Signal> {
    let name = crate::Symbol::intern("using");
    let own = match recv {
        RubyValue::Class(c) => crate::dispatch::class_method_owner(*c, name).is_some(),
        RubyValue::Object(o) => {
            !crate::dispatch::is_main_object(o)
                || crate::dispatch::object_singleton_visibility(recv, name).is_some()
        }
        _ => true,
    };
    let builtin = matches!(
        crate::dispatch::method_owner(recv.class_id(), name),
        None | Some(zeo_abi::KERNEL_CLASS | zeo_abi::MODULE_CLASS)
    );
    if own || !builtin {
        return crate::dispatch::send_value_in(box_id, recv, name, std::slice::from_ref(module), None);
    }
    using_activate(slot, module)?;
    Ok(recv.clone())
}

static USING_SLOTS: std::sync::LazyLock<std::sync::Mutex<Vec<UsingSlot>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::new()));

/// Reserve `n` consecutive activation slots for one compiled snippet.
#[must_use]
pub fn reserve_using_slots(n: u32) -> u32 {
    let mut slots = USING_SLOTS
        .lock()
        .expect("the using table is never poisoned");
    let base = slots.len();
    slots.resize(base + n as usize, UsingSlot::default());
    base as u32
}

/// Reserve slots `0..n` for a whole program's `using` sites, which number
/// themselves from zero. A program's boot runs before any snippet compiles,
/// so growing the table to `n` IS that reservation, and a snippet's own
/// [`reserve_using_slots`] takes the ids above it.
pub fn ensure_using_slots(n: u32) {
    let mut slots = USING_SLOTS
        .lock()
        .expect("the using table is never poisoned");
    if slots.len() < n as usize {
        slots.resize(n as usize, UsingSlot::default());
    }
}

/// `using M` running in a snippet: record what `M` refines.
pub fn using_activate(slot: u32, module: &RubyValue) -> Result<(), Signal> {
    let RubyValue::Class(mid) = module else {
        return Err(crate::builtins::type_error!(
            "wrong argument type {} (expected Module)",
            crate::builtins::check_type_name(module)
        ));
    };
    if crate::dispatch::class_is_module(*mid) != Some(true) {
        return Err(crate::builtins::type_error!(
            "wrong argument type Class (expected Module)"
        ));
    }
    let active = activations_of(*mid);
    let mut slots = USING_SLOTS
        .lock()
        .expect("the using table is never poisoned");
    if let Some(entry) = slots.get_mut(slot as usize) {
        entry.active = active;
    }
    Ok(())
}

/// What `using module` activates, last first: the module's own refinements,
/// then those of the modules it includes.
fn activations_of(module: zeo_abi::ClassId) -> Activations {
    crate::dispatch::ancestors_of_value(module)
        .iter()
        .flat_map(|&m| crate::dispatch::refinements_of(m))
        .filter_map(|holder| {
            let (target, singleton) = crate::dispatch::refined_class(holder)?;
            Some((target, holder, singleton))
        })
        .collect()
}

/// The refinements active at one call site: every slot the `using`s
/// covering it filled, innermost last (a later `using` wins).
#[must_use]
pub fn using_candidates(slots: &[u32]) -> Vec<(zeo_abi::ClassId, zeo_abi::ClassId, bool)> {
    let table = USING_SLOTS
        .lock()
        .expect("the using table is never poisoned");
    let mut out: Activations = Vec::new();
    for &slot in slots.iter().rev() {
        if let Some(entry) = table.get(slot as usize) {
            out.extend(entry.active.iter().copied());
        }
    }
    // A module already in use keeps its place when a second `using` names it.
    let mut at = 0;
    while at < out.len() {
        match out[at + 1..].contains(&out[at]) {
            true => drop(out.remove(at)),
            false => at += 1,
        }
    }
    out
}

/// The `SyntaxError` a snippet that does not parse raises. Both
/// evaluators must build it here, or the same unparsable source raises a
/// different exception depending on which one ran it.
#[must_use]
pub fn syntax_error(message: String) -> Signal {
    crate::builtins::syntax_error!("{}", message)
}

/// A `SyntaxError` CRuby raises while COMPILING the snippet rather than
/// while parsing it (`Invalid yield`): its backtrace is the eval's own
/// location alone, because no frame of the snippet ever ran.
#[must_use]
pub fn syntax_error_at(message: String, row: String) -> Signal {
    let signal = crate::builtins::syntax_error!("{}", message);
    if let Signal::Raise(exc) = &signal {
        crate::builtins::exception::set_backtrace_lines(exc, vec![row]);
    }
    signal
}

/// A shape zeo declines to compile. Raised rather than answered
/// approximately: the compile contract is CRuby-identical or nothing, and
/// a snippet's compile is no different from a program's.
#[must_use]
pub fn not_compiled(what: String) -> Signal {
    crate::builtins::not_impl_error!("zeo cannot compile this `eval`: {what}")
}

/// The C signature a compiled snippet's entry function has: the status
/// protocol every compiled function speaks, over the caller's cell array
/// (one `*mut Cell` per local the snippet binds, in the order the compiler
/// asked for) and a BORROWED `self`.
pub type EvalFn = unsafe extern "C" fn(
    cells: *const *mut crate::capi::procs::Cell,
    self_val: *const RubyValue,
    out: *mut RubyValue,
) -> i32;

/// Run one compiled snippet under `req`'s own frame -- the same file,
/// label and line the interpreter pushes, so a backtrace cannot tell the
/// two evaluators apart.
///
/// # Safety
/// `f` must be a live entry compiled for exactly `req` and `cells` (same
/// source, same cell order); its module must outlive the call.
pub unsafe fn call(
    req: &EvalRequest<'_>,
    f: EvalFn,
    cells: &[*mut crate::capi::procs::Cell],
) -> Result<RubyValue, Signal> {
    let _frame = crate::frames::FrameGuard::push(
        crate::frames::intern_path(req.file),
        req.label,
        req.line,
        0,
    );
    // The snippet RUNS in its box, not only resolves in it. The emitted
    // code carries `req.box_id` to every constant and global site, but a
    // `def`, an `include` or a class ivar reaches the runtime through an
    // ordinary send, and those read the ambient box -- so without this a
    // box's patch to a shared class landed in the record main reads.
    let enter = || {
        crate::boxes::in_box(req.box_id, || {
            let mut out = std::mem::MaybeUninit::<RubyValue>::uninit();
            let status = unsafe { f(cells.as_ptr(), &req.self_val, out.as_mut_ptr()) };
            if status == zeo_abi::abi::STATUS_OK {
                let v = unsafe { out.assume_init() };
                crate::capi::leakcheck::consumed(&v);
                Ok(v)
            } else {
                Err(crate::signal::take_pending()
                    .expect("a compiled eval answered STATUS_SIGNAL with an empty pending slot"))
            }
        })
    };
    // `instance_eval`'s default definee is the receiver's SINGLETON, which
    // is a run-time fact the emitted `def` asks the runtime for -- the
    // block form marks it the same way (`BasicObject#instance_eval`).
    match (req.mode, &req.self_val) {
        (EvalMode::InstanceEval, _) => {
            crate::runtime_meta::with_singleton_definee(&req.self_val, enter)
        }
        // A `class_eval` STRING is a class body, so a bare
        // `private`/`module_function` written in it is a cursor every `def`
        // after it reads -- the same body frame the BLOCK form opens.
        (EvalMode::ClassEval, RubyValue::Class(cid)) => {
            crate::runtime_meta::with_body_frame(*cid, enter)
        }
        _ => enter(),
    }
}

/// Open a `class`/`module` written inside a run-time `eval`: reuse the
/// constant if it already names one, otherwise mint it, name it and bind
/// it -- the interpreter's `eval_class_or_module` half, which both
/// evaluators must reach through one function or the same source mints two
/// different classes depending on who ran it.
///
/// `owner` is the class the bare name belongs to (the snippet's cref, or
/// the top level), or the scope `A::B` named explicitly.
pub fn class_open(
    owner: &RubyValue,
    name: &str,
    superclass: Option<&RubyValue>,
    is_module: bool,
) -> Result<RubyValue, Signal> {
    let owner_id = match owner {
        RubyValue::Class(cid) => cid.0,
        other => {
            return Err(crate::builtins::type_error!(
                "{} is not a class/module",
                other.inspect_string()
            ));
        }
    };
    let kind = if is_module { "module" } else { "class" };
    // Ruby's second line names where the constant was set, or leaves both
    // fields empty for one no source line set.
    let not_a = || {
        let at = crate::constants::const_location(owner_id, name, true)
            .map_or_else(|| ":".to_string(), |(file, line)| format!("{file}:{line}"));
        crate::builtins::type_error!(
            "{name} is not a {kind}\n{at}: previous definition of {name} was here"
        )
    };
    crate::builtins::rmodule::run_pending_autoload(owner_id, name)?;
    // A `class` keyword reopens what its owner OWNS. A name the owner only
    // inherits is a different class: `class PP < PrettyPrint` writes its own
    // `SingleLine`, whose superclass is `PrettyPrint::SingleLine`. The top
    // level is the exception, where ruby looks past `Object` as well.
    let top_level = owner_id == zeo_abi::OBJECT_CLASS.0
        || crate::boxes::box_of_surrogate_class(crate::ClassId(owner_id)).is_some();
    let bound = match top_level {
        true => crate::constants::const_get(owner_id, name),
        false => crate::constants::const_get_own(owner_id, name),
    };
    let existing = match bound {
        Some(RubyValue::Class(cid)) => Some(cid),
        // The constant is taken by something that is not a class at all --
        // ruby's own `TypeError`, raised before anything is minted.
        Some(_) => return Err(not_a()),
        None if owner_id == zeo_abi::OBJECT_CLASS.0 => crate::dispatch::class_id_by_name(name),
        // A box's top level is its SURROGATE, and past the surrogate a box
        // sees only master -- the world as it stood before the program ran.
        // So `class Array` written in a box reopens the SHARED class, and
        // the body's `def` lands in the box's own record for it; only a
        // name master never had is minted on the surrogate. The read side
        // ends its cref walk the same way (`cref_table_probe`), and without
        // this the write minted `#<Ruby::Box:1>::Array` while every later
        // read answered the builtin.
        None if crate::boxes::box_of_surrogate_class(crate::ClassId(owner_id)).is_some() => {
            crate::constants::const_get_master(name)
                .and_then(|v| match v {
                    RubyValue::Class(cid) => Some(cid),
                    _ => None,
                })
                .or_else(|| {
                    crate::dispatch::class_id_by_name(name)
                        .filter(|&cid| zeo_abi::is_core_class(zeo_abi::ClassId(cid.0)))
                })
        }
        None => None,
    };
    if let Some(cid) = existing {
        // A reopen must match the kind, and a restated superclass the
        // class's own.
        if crate::dispatch::class_is_module(cid) == Some(!is_module) {
            return Err(not_a());
        }
        if let (false, Some(RubyValue::Class(want))) = (is_module, superclass)
            && crate::runtime_meta::superclass_of(cid) != Some(*want)
        {
            return Err(crate::builtins::type_error!(
                "superclass mismatch for class {name}"
            ));
        }
        return Ok(RubyValue::Class(cid));
    }
    // A box's surrogate IS its top level, so a class minted there is named
    // bare -- `M2` written in a box is called `M2`, exactly as ruby names
    // it, and `REG_MARK_BOX_CLASS` is what keeps main from reaching it.
    let box_top = crate::boxes::box_of_surrogate_class(crate::ClassId(owner_id)).is_some();
    // The `class` KEYWORD names the class and binds its constant BEFORE
    // `inherited` fires (CRuby's `rb_define_class_id_under`) -- rss's
    // `Element.inherited` reads `klass.name`. Only `Class.new` shows the
    // hook a nil name.
    // A class minted inside a box is the BOX's, the way a compile-time one
    // carries `REG_MARK_BOX_CLASS`: the mark is what stops a write to it
    // being shadowed away from main, which reads `b::X` from box 0.
    let owning_box = crate::boxes::class_box(crate::ClassId(owner_id));
    let mark = |cid: crate::ClassId| {
        if owning_box != 0 {
            crate::boxes::mark_box_class(cid, owning_box);
        }
        if box_top {
            crate::runtime_meta::name_runtime_class_if_anonymous(cid, name);
        }
    };
    let val = if is_module {
        let val = crate::runtime_meta::runtime_module_new(None)?;
        let RubyValue::Class(cid) = val else {
            unreachable!("runtime_module_new answers a Class")
        };
        mark(cid);
        crate::constants::const_set(owner_id, name, val.clone());
        val
    } else {
        crate::runtime_meta::runtime_class_new_with(superclass.cloned(), None, |cid| {
            mark(cid);
            crate::constants::const_set(owner_id, name, RubyValue::Class(cid));
            Ok(())
        })?
    };
    Ok(val)
}

/// Run a `class`/`module` BODY written inside a run-time `eval`.
///
/// A class body is a scope of its own in CRuby -- its own cref, its own
/// locals, its own iseq -- and that is exactly what one more `eval` of it
/// is here: `class_eval` on the class the header just opened. Nothing in
/// the surrounding snippet is shared, because ruby shares nothing either,
/// and every question the body raises (where a `def` lands, what a bare
/// constant resolves against, what `@@x` owns) already has an answer on
/// this path.
pub fn class_body(
    class_val: &RubyValue,
    src: &str,
    file: &str,
    line: u32,
    label: &'static str,
    box_id: u32,
    outer_cref: &[zeo_abi::ClassId],
) -> Result<RubyValue, Signal> {
    if src.is_empty() {
        return Ok(RubyValue::Nil);
    }
    let RubyValue::Class(cid) = class_val else {
        unreachable!("the header answered a Class")
    };
    let mut chain = Vec::with_capacity(outer_cref.len() + 1);
    chain.push(*cid);
    chain.extend_from_slice(outer_cref);
    let req = EvalRequest {
        src,
        file,
        line,
        self_val: class_val.clone(),
        box_id,
        mode: EvalMode::ClassEval,
        label,
        binding: None,
        cref_chain: &chain,
    };
    compiler()?.eval(&req)
}

/// The evaluator the `zeo` library installs. A shape it declines raises --
/// there is nothing else to hand the snippet to.
/// What `Zeo::Eval.prepare` answers: the snippet's compile is cached
/// (`Ready`), running on the worker (`Compiling`), refused (`Failed` --
/// the next real eval re-parses cheaply and raises the true error), or
/// this build carries no async compiler (`Unsupported`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrepareStatus {
    Ready,
    Compiling,
    Failed,
    Unsupported,
}

pub trait EvalCompiler: Send + Sync {
    fn eval(&self, req: &EvalRequest<'_>) -> Result<RubyValue, Signal>;

    /// Begin -- or report on -- an OFF-THREAD compile of `req`'s snippet,
    /// keyed exactly as `eval` will key it, with the caller declaring the
    /// future eval site's `has_home` (a per-fiber thread-local a worker
    /// cannot see). Idempotent: poll it. The default is a compiler with no
    /// worker.
    fn prepare(&self, _req: &EvalRequest<'_>, _home: bool) -> PrepareStatus {
        PrepareStatus::Unsupported
    }
}

static COMPILER: OnceLock<&'static dyn EvalCompiler> = OnceLock::new();

/// Called by `zeo_eval_install` -- from the `zeo` binary unconditionally,
/// and from an emitted program only when its `ProgramDesc` carries the
/// installer (a program that cannot `eval` does not link the compiler at
/// all, which is what lets `-dead_strip` drop it).
pub fn install(compiler: &'static dyn EvalCompiler) {
    let _ = COMPILER.set(compiler);
}

/// The installed compiler. Absent means this binary was linked without one
/// -- which is only reachable when the compiler's own
/// `Hir::uses_runtime_eval` missed the site, since every program that can
/// eval carries the installer.
fn compiler() -> Result<&'static dyn EvalCompiler, Signal> {
    COMPILER.get().copied().ok_or_else(|| {
        crate::builtins::not_impl_error!(
            "this program was compiled without the eval compiler, so it cannot evaluate a string \
             at run time (zeo links it only into a program it can see reach `eval`)"
        )
    })
}

// ---------------------------------------------------------------------------
// The runtime's `eval` entries -- what every dispatch site funnels through
// ---------------------------------------------------------------------------

/// Which surface invoked the eval -- it decides where a `def` inside the
/// source installs (the "default definee", CRuby's `cref`):
/// - `Caller` (`Kernel#eval`): an instance method on `self`'s class (a plain
///   top-level eval's `self` is the main object, so `def` lands on `Object`).
/// - `ClassEval` (`Module#class_eval`): an instance method on `self` (a Class).
/// - `InstanceEval` (`BasicObject#instance_eval`): a singleton method on
///   `self` (a class method when `self` is itself a Class).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EvalMode {
    Caller,
    ClassEval,
    InstanceEval,
}

/// The file name a snippet reports, which is CRuby's `(eval at f.rb:14)`
/// unless the caller named one: two evals in one program tell their
/// backtraces apart by where they were EVALUATED.
fn eval_path(file: Option<&str>) -> String {
    match file {
        Some(f) => f.to_string(),
        None => match crate::frames::current_location() {
            Some((f, l)) => format!("(eval at {f}:{l})"),
            None => EVAL_FILE.to_string(),
        },
    }
}

/// What a snippet with no caller location at all reports.
pub(crate) const EVAL_FILE: &str = "(eval)";

/// The cfunc frame that shows between the caller and the snippet -- how a
/// backtrace says where an eval was ENTERED as well as where it raised.
fn entry_label(mode: EvalMode) -> &'static str {
    match mode {
        EvalMode::Caller => "Kernel#eval",
        EvalMode::InstanceEval => "BasicObject#instance_eval",
        EvalMode::ClassEval => "Module#class_eval",
    }
}

/// Evaluate `src` as a standalone chunk of Ruby with `self` bound to
/// `self_val`, resolving constants/globals against `box_id`. A parse failure
/// becomes a catchable `SyntaxError`; the value of the last statement is
/// returned (`nil` for an empty program). `mode` decides where a `def`
/// inside the source installs -- see [`EvalMode`].
pub fn eval_string_mode(
    src: &str,
    self_val: RubyValue,
    box_id: u32,
    mode: EvalMode,
) -> Result<RubyValue, Signal> {
    eval_string_located(src, self_val, box_id, mode, None, None)
}

/// [`eval_string_mode`] with `eval`'s own filename/lineno arguments --
/// what `__FILE__`/`__LINE__` and every backtrace row inside the snippet
/// report. Absent, they are `("(eval at f.rb:14)", 1)`.
pub fn eval_string_located(
    src: &str,
    self_val: RubyValue,
    box_id: u32,
    mode: EvalMode,
    file: Option<&str>,
    line: Option<u32>,
) -> Result<RubyValue, Signal> {
    eval_string_entered(src, self_val, box_id, mode, file, line, None)
}

/// Runs a FILE's source, for a `require` or `load` no compile saw.
///
/// A file shares nothing with the scope that required it. Its `self` is
/// `main`, it has no enclosing class for a constant to resolve in and no
/// method whose block a `yield` could reach, and a `return` at its own level
/// ends the file and nothing else. A backtrace calls that level
/// `<top (required)>`, with no `eval` frame under it.
pub fn load_file(src: &str, path: &str, box_id: u32) -> Result<RubyValue, Signal> {
    let _scope = FileScope::enter();
    let answer = compiler()?.eval(&EvalRequest {
        src,
        file: path,
        line: 1,
        self_val: crate::main_object(),
        box_id,
        mode: EvalMode::Caller,
        label: "<top (required)>",
        binding: None,
        cref_chain: &[],
    });
    match answer {
        Err(Signal::Return(_)) if crate::signal::return_targets_here() => Ok(RubyValue::Nil),
        other => other,
    }
}

/// The requiring scope's ambient state, set aside while a file runs and put
/// back when it ends, however it ends.
struct FileScope {
    homes: Vec<EvalHome>,
    crefs: Vec<Vec<zeo_abi::ClassId>>,
    methods: Vec<crate::signal::ProcHome>,
}

impl FileScope {
    fn enter() -> FileScope {
        let mut scope = FileScope {
            homes: Vec::new(),
            crefs: Vec::new(),
            methods: Vec::new(),
        };
        scope.swap();
        scope
    }

    /// Exchange what is held here with what is current.
    fn swap(&mut self) {
        swap_eval_homes(&mut self.homes);
        swap_cref_stack(&mut self.crefs);
        crate::signal::swap_home_stack(&mut self.methods);
    }
}

impl Drop for FileScope {
    fn drop(&mut self) {
        self.swap();
    }
}

/// A BOX's `eval`, which names itself differently everywhere a backtrace can
/// see it: the file is `eval` (not `(eval at f.rb:14)`), the snippet's own
/// scope is `<compiled>` (not the caller's), and the frame between the two
/// is `Ruby::Box#eval`. Oracle-verified in all three positions.
pub fn eval_string_in_box(
    src: &str,
    self_val: RubyValue,
    box_id: u32,
) -> Result<RubyValue, Signal> {
    tracing::debug!(
        box_id,
        surrogate = crate::boxes::surrogate_of(box_id),
        len = src.len(),
        "box eval"
    );
    eval_string_entered(
        src,
        self_val,
        box_id,
        EvalMode::Caller,
        Some(BOX_EVAL_FILE),
        Some(1),
        Some(("Ruby::Box#eval", BOX_EVAL_SCOPE)),
    )
}

use zeo_abi::BOX_EVAL_FILE;

/// What a box's snippet calls its top-level scope. The file half lives in
/// `zeo-abi` because the COMPILER names it too -- a literal `box.eval` is
/// spliced at compile time and registers the same file.
const BOX_EVAL_SCOPE: &str = "<compiled>";

fn eval_string_entered(
    src: &str,
    self_val: RubyValue,
    box_id: u32,
    mode: EvalMode,
    file: Option<&str>,
    line: Option<u32>,
    named: Option<(&'static str, &'static str)>,
) -> Result<RubyValue, Signal> {
    // The enclosing scope's label, read BEFORE the cfunc frame goes on --
    // the snippet runs in the caller's name, not the cfunc's.
    let label = match named {
        Some((_, scope)) => scope,
        None => crate::frames::current_frame_label().unwrap_or("<main>"),
    };
    let entry = named.map_or_else(|| entry_label(mode), |(e, _)| e);
    let _c = crate::frames::synthetic_c_frame(entry);
    let path = eval_path(file);
    let req = EvalRequest {
        src,
        file: &path,
        line: line.unwrap_or(1),
        self_val,
        box_id,
        mode,
        label,
        binding: None,
        cref_chain: &[],
    };
    compiler()?.eval(&req)
}

/// [`eval_string_mode`] in the default `Kernel#eval` mode -- the entry the
/// literal-splice fallback uses.
pub fn eval_string(src: &str, self_val: RubyValue, box_id: u32) -> Result<RubyValue, Signal> {
    eval_string_mode(src, self_val, box_id, EvalMode::Caller)
}

/// The dynamic-`eval` entry every dispatch site funnels through: coerce the
/// source argument to a String (Ruby raises `TypeError` for anything else,
/// even a Symbol) and evaluate it with `self` bound to `self_val`. Keeping the
/// coercion here means every caller -- `Kernel#eval`, `instance_eval`,
/// `class_eval` -- shares one definition of "what counts as evalable source".
pub fn eval_value_mode(
    src: RubyValue,
    self_val: RubyValue,
    box_id: u32,
    mode: EvalMode,
) -> Result<RubyValue, Signal> {
    eval_value_located(src, self_val, box_id, mode, None, None)
}

/// [`eval_value_mode`] carrying `eval`'s filename/lineno arguments.
pub fn eval_value_located(
    src: RubyValue,
    self_val: RubyValue,
    box_id: u32,
    mode: EvalMode,
    file: Option<&str>,
    line: Option<u32>,
) -> Result<RubyValue, Signal> {
    let code = crate::builtins::convert::to_rstr(&src)?
        .lock()
        .to_utf8_lossy()
        .into_owned();
    eval_string_located(&code, self_val, box_id, mode, file, line)
}

/// `instance_eval` and `class_eval` with a source String and no Binding of the
/// call -- what a reflective send of either reaches.
pub fn eval_method(
    recv: &RubyValue,
    args: &[RubyValue],
    mode: EvalMode,
) -> Result<RubyValue, Signal> {
    eval_method_under(recv, args, mode, None)
}

/// The compiled `recv.instance_eval(source, ...)` site, which hands over the
/// Binding of its own scope: the source reads and writes the caller's locals.
pub fn eval_method_in_scope(
    recv: &RubyValue,
    name: crate::Symbol,
    args: &[RubyValue],
    scope: &RubyValue,
    caller_class: u32,
) -> Result<RubyValue, Signal> {
    let (mode, home) = match name.name_str() {
        "instance_eval" => (EvalMode::InstanceEval, zeo_abi::BASIC_OBJECT_CLASS),
        _ => (EvalMode::ClassEval, zeo_abi::MODULE_CLASS),
    };
    let own = matches!(recv, RubyValue::Class(c)
        if crate::dispatch::class_method_owner(*c, name).is_some_and(|o| o != home))
        || crate::runtime_meta::has_singleton_class(recv)
            && crate::runtime_meta::object_has_singleton_method(recv, name);
    match crate::builtins::binding::as_binding(scope) {
        Some(b) if !own && crate::dispatch::method_owner(recv.class_id(), name) == Some(home) => {
            eval_method_under(recv, args, mode, Some(&b.child()))
        }
        _ => crate::dispatch::send_value_explicit_in(0, recv, name, args, None, caller_class),
    }
}

fn eval_method_under(
    recv: &RubyValue,
    args: &[RubyValue],
    mode: EvalMode,
    scope: Option<&RBinding>,
) -> Result<RubyValue, Signal> {
    let (src, file, line) = match args {
        [src] => (src, None, None),
        [src, file] => (src, Some(file), None),
        [src, file, line] => (src, Some(file), Some(line)),
        _ => return Err(crate::dispatch::wrong_arity(args.len(), "1..3")),
    };
    let code = source_text(src)?;
    let line = match line {
        Some(l) => crate::builtins::convert::to_index(l)? as u32,
        None => 1,
    };
    let file = match file {
        Some(f) if !f.is_nil() => Some(source_text(f)?),
        _ => None,
    };
    // Read before the cfunc's own frame goes on: the snippet runs in the
    // caller's name.
    let label = crate::frames::current_frame_label().unwrap_or("<main>");
    let _c = crate::frames::synthetic_c_frame(entry_label(mode));
    let path = eval_path(file.as_deref());
    compiler()?.eval(&EvalRequest {
        src: &code,
        file: &path,
        line,
        self_val: recv.clone(),
        box_id: scope.map_or(0, |b| b.box_id),
        mode,
        label,
        binding: scope,
        cref_chain: &[],
    })
}

fn source_text(v: &RubyValue) -> Result<String, Signal> {
    Ok(crate::builtins::convert::to_rstr(v)?
        .lock()
        .to_utf8_lossy()
        .into_owned())
}

/// [`eval_value_mode`] in the default `Kernel#eval` mode.
pub fn eval_value(src: RubyValue, self_val: RubyValue, box_id: u32) -> Result<RubyValue, Signal> {
    eval_value_mode(src, self_val, box_id, EvalMode::Caller)
}

/// The compiled `eval(*args)` site: a splat means the argument list is a
/// run-time value, so the arity `Kernel#eval` declares is checked here
/// rather than by the shape of the call. Everything else is
/// [`eval_value_in_scope`], including the caller's own frame as `scope`.
pub fn eval_value_in_scope_argv(args: &[RubyValue], scope: RubyValue) -> Result<RubyValue, Signal> {
    if args.is_empty() || args.len() > 4 {
        return Err(crate::dispatch::wrong_arity(args.len(), "1..4"));
    }
    let at = |i: usize| args.get(i).cloned().unwrap_or(RubyValue::Nil);
    eval_value_in_scope(at(0), scope, at(1), at(2), at(3))
}

/// The compiled receiver-less `eval(src[, binding[, file[, line]]])` site.
/// CRuby runs a bare `eval` -- and one given a `nil` binding -- in the
/// CALLER's own frame, so the emitter hands that frame over as `scope`,
/// materialized right at the call site; that is what lets the source read
/// and write the caller's locals. An explicit non-nil binding wins over it,
/// and must be a `Binding`.
pub fn eval_value_in_scope(
    src: RubyValue,
    scope: RubyValue,
    binding: RubyValue,
    file: RubyValue,
    line: RubyValue,
) -> Result<RubyValue, Signal> {
    let chosen = if binding.is_nil() { &scope } else { &binding };
    let Some(b) = crate::builtins::binding::as_binding(chosen) else {
        return Err(crate::builtins::wrong_arg_type(&binding, "binding"));
    };
    // Without an explicit binding the source runs in a CHILD of the caller's
    // frame: it reads and writes the caller's locals, but a name it introduces
    // is its own and dies with the call. `Binding#eval` keeps them, because
    // there the Binding IS the scope.
    let implicit;
    let b = if binding.is_nil() {
        implicit = b.child();
        &implicit
    } else {
        b
    };
    let file = match &file {
        RubyValue::Nil => None,
        v => Some(source_text(v)?),
    };
    let line = match &line {
        RubyValue::Nil => None,
        v => Some(crate::builtins::convert::to_index(v)? as u32),
    };
    eval_with_binding(&src, b, file, line, "Kernel#eval")
}

/// `Binding#eval` and `Kernel#eval(src, binding, ...)` -- the source runs in
/// the captured scope: `b`'s locals ARE the eval's locals (shared cells, so a
/// write reaches the compiled frame), `b`'s `self` is the receiver, and `b`'s
/// cref is what a constant resolves against. `file`/`line` override what
/// `__FILE__`/`__LINE__` report, as CRuby's own 3rd/4th `eval` arguments do.
pub fn eval_with_binding(
    src: &RubyValue,
    b: &RBinding,
    file: Option<String>,
    line: Option<u32>,
    caller_label: &'static str,
) -> Result<RubyValue, Signal> {
    let code = crate::builtins::convert::to_rstr(src)?
        .lock()
        .to_utf8_lossy()
        .into_owned();
    let _c = crate::frames::synthetic_c_frame(caller_label);
    let path = eval_path(file.as_deref());
    let req = EvalRequest {
        src: &code,
        file: &path,
        // The snippet's own first line, which is 1 unless the caller named
        // one -- NOT the Binding's capture line, which is where `binding`
        // was written.
        line: line.unwrap_or(1),
        self_val: b.self_val.clone(),
        box_id: b.box_id,
        mode: EvalMode::Caller,
        label: b.label,
        binding: Some(b),
        cref_chain: &[],
    };
    compiler()?.eval(&req)
}

/// `Zeo::Eval.prepare` -- the async twin of [`eval_with_binding`]: the
/// SAME request the later eval will make, handed to the compiler's
/// worker. `home` declares the future eval site's `has_home`. Answers a
/// status rather than a value; a build with no compiler says
/// `Unsupported` instead of raising, so a consumer can probe for the
/// capability. The prepared key is invalidated by any local-introducing
/// eval on `b` before the paired eval runs (an eval permanently grows a
/// binding's locals): prepare and eval in lockstep per binding.
pub fn prepare_with_binding(
    src: &RubyValue,
    b: &RBinding,
    file: Option<String>,
    line: Option<u32>,
    home: bool,
) -> Result<PrepareStatus, Signal> {
    let code = crate::builtins::convert::to_rstr(src)?
        .lock()
        .to_utf8_lossy()
        .into_owned();
    let path = eval_path(file.as_deref());
    let req = EvalRequest {
        src: &code,
        file: &path,
        line: line.unwrap_or(1),
        self_val: b.self_val.clone(),
        box_id: b.box_id,
        mode: EvalMode::Caller,
        label: b.label,
        binding: Some(b),
        cref_chain: &[],
    };
    match COMPILER.get() {
        Some(c) => Ok(c.prepare(&req, home)),
        None => Ok(PrepareStatus::Unsupported),
    }
}
