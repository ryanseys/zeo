//! Constant reads and writes: the cref walk, receiver-scoped and
//! runtime-scoped reads, the private-constant guard, `autoload`
//! touches, and the `const_added` announcement -- plus the Class and
//! Symbol immediates they materialize.

use super::ctx::Fx;
use super::operand::{Operand, TagInfo};
use super::ownership;
use crate::diagnostics::clif::CResult;
use crate::hir::NodeId;
use cranelift_codegen::ir::{InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, types};
use zeo_abi::abi::{PAYLOAD_OFFSET, TAG_OFFSET, ValueTag};

/// A constant read: a statically-resolved class becomes a Class immediate;
/// anything else (a value constant like `ARGV`) reads through the uncached
/// runtime lookup, `NameError` on miss.
pub(crate) fn const_read(fx: &mut Fx, id: NodeId, name: &str) -> CResult<Operand> {
    let asks_run_time = fx
        .an
        .compiler
        .hir
        .has_flag(id, crate::hir::NodeFlag::RUNTIME_CONST);
    if !asks_run_time && let Some(cid) = super::boxes::resolve_class_here(fx, name) {
        return class_value_of(fx, name, cid);
    }
    // A PATH whose leaf is not a class -- `M::ALIAS` where the constant only
    // HOLDS one -- is the scope operator's question, not the bare-name cref
    // walk's: asking the walk for the whole string looks up a constant
    // literally called "M::ALIAS" and misses.
    if let Some((scope, leaf)) = name.rsplit_once("::")
        && !scope.is_empty()
    {
        return scoped_const_read(fx, id, scope, leaf);
    }
    // `::X` names the TOP LEVEL explicitly: no cref is consulted, and
    // ruby's message does not echo the `::` (`uninitialized constant
    // Nope`). Only the single-segment form reaches here -- a longer path
    // already split above, and its scope re-asks this walk.
    let top_level = name.starts_with("::");
    let name = name.strip_prefix("::").unwrap_or(name);
    // The bare-name shape: owner from the
    // compile-time claim map, then every enclosing cref scope, then the
    // top -- one runtime walk through `const_get_cref`, whose miss raises
    // the NameError with the cref-qualified message.
    // Inside a BOX the top level is the box's own SURROGATE -- both where
    // a cref-less read starts and where the chain ends. The tail past it
    // reaches the MASTER constants and stops (the flag below), never
    // main's own top-level table.
    let top = super::boxes::box_top(fx);
    let defining = if top_level {
        top
    } else {
        super::boxes::lexical_class(fx).unwrap_or(top)
    };
    let compiler = &fx.an.compiler;
    // A run-time cref answers the whole question: its own table, then the
    // top. There is no claim map to consult and no lexical parent to walk
    // -- CRuby's string `*_eval` has one cref and no nesting either.
    if let Some(cref) = fx.eval_cref.clone() {
        // The snippet's own lexical chain, then the top -- a `class` body
        // opened inside a snippet prepends its class to the chain it
        // inherited, so a constant of an ENCLOSING `class_eval` is still
        // in reach.
        let mut chain: Vec<u32> = cref.chain.iter().copied().filter(|&c| c != top.0).collect();
        chain.push(top.0);
        let qualified = format!("{}::{name}", cref.name);
        // Whether the cref's chain defines `const_missing` is a RUN-TIME
        // question in a snippet -- the class is one the running program
        // registered and this compiler has no entry for -- so the miss
        // always goes through the dispatch, whose default row raises the
        // same NameError the baked one would.
        return const_cref_call(fx, &chain, name, &qualified, Miss::Hook);
    }
    let (owner, chain) = cref_chain(compiler, defining, top, name, !asks_run_time);
    // A miss on an owner whose chain defines a USER `const_missing`
    // dispatches the hook instead of the baked raise (CRuby's protocol);
    // the runtime does it so the walk and the hook stay one call.
    let miss = match compiler.class_method_in_chain(owner, "const_missing") {
        Some(_) => Miss::Hook,
        None => Miss::Raise,
    };
    if let Some(classes) = compiler.hir.runtime_class_reads.get(&id).cloned() {
        return const_cref_call_in(fx, &classes, &chain, name, Miss::Hook);
    }
    let qualified = if defining == top {
        name.to_string()
    } else {
        format!("{}::{name}", compiler.fq_name(defining))
    };
    const_cref_call(fx, &chain, name, &qualified, miss)
}

/// The scopes a bare `name` read in `defining` is looked up in: the class the
/// claim map says owns it, each scope around that one, then the top.
fn cref_chain(
    compiler: &crate::compiler::Compiler,
    defining: crate::compiler::ClassId,
    top: crate::compiler::ClassId,
    name: &str,
    claimed: bool,
) -> (crate::compiler::ClassId, Vec<u32>) {
    let owner = compiler
        .class_opt(defining)
        .and_then(|c| c.const_owners.get(name))
        .filter(|_| claimed)
        .copied()
        .unwrap_or(defining);
    let mut chain: Vec<u32> = vec![owner.0];
    let mut at = compiler.class_opt(owner).and_then(|c| c.cref_parent);
    while let Some(cid) = at {
        if cid != owner && cid != top {
            chain.push(cid.0);
        }
        at = compiler.class_opt(cid).and_then(|c| c.cref_parent);
    }
    if owner != top {
        chain.push(top.0);
    }
    (owner, chain)
}

/// The read half of a bare `NAME ||= value`: the search [`const_read`] makes,
/// answering nil where that one raises. `X ||= 1` in a module writes nothing
/// when a scope around it has an `X`.
pub(crate) fn const_read_or_nil(fx: &mut Fx, id: NodeId, name: &str) -> CResult<Operand> {
    if let Some(classes) = fx.an.compiler.hir.runtime_class_reads.get(&id).cloned() {
        return own_const_read(fx, &classes, name, true);
    }
    let top = super::boxes::box_top(fx);
    let defining = super::boxes::lexical_class(fx).unwrap_or(top);
    let (_, chain) = cref_chain(&fx.an.compiler, defining, top, name, true);
    const_cref_call(fx, &chain, name, name, Miss::Nil)
}

/// What a cref walk that finds nothing does.
#[derive(Clone, Copy)]
enum Miss {
    Raise,
    /// Ask the owner's `const_missing`.
    Hook,
    Nil,
}

impl Miss {
    /// The flag of `zeo_rt_const_get_cref` that asks for it.
    fn flag(self) -> u8 {
        match self {
            Miss::Raise => 0,
            Miss::Hook => 1,
            Miss::Nil => 4,
        }
    }
}

/// The cref walk itself: ids in `.rodata`, the name, and the qualified
/// spelling the NameError carries on a miss.
fn const_cref_call(
    fx: &mut Fx,
    chain: &[u32],
    name: &str,
    qualified: &str,
    miss: Miss,
) -> CResult<Operand> {
    // A bare `Thing` written inside `module Demo` names `Demo::Thing`, and
    // that may be an `autoload` target whose unit has not run. The walk
    // below cannot miss to ask -- a cref hit is what it is looking for --
    // so every scope it is about to consult gets its touch first.
    for &scope in chain {
        emit_named_autoload_touch(fx, crate::compiler::ClassId(scope), name);
    }
    let (ids_ptr, n_ids) = fx.cid_array(chain);
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    let (qptr, qlen) = super::expr::rodata_name(fx, qualified);
    let flags = miss.flag() | if fx.box_id == 0 { 0u8 } else { 2 };
    let hook_v = fx.b.ins().iconst(types::I8, i64::from(flags));
    // Which box, not merely whether. The `flags` bit above says a box is
    // reading; the read also has to reach that box's OWN record for a shared
    // owner (its `Object`), which needs the id.
    let box_v = fx.box_v();
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    // Per-site epoch-validated cache: a hit is two atomic loads and a
    // clone; the locked walk runs only until the site fills (and again
    // after any constant write, which bumps the epoch).
    let site = fx.const_site_ptr();
    let status = fx.call_status(
        "zeo_rt_const_get_cref_cached",
        &[
            site, ids_ptr, n_ids, nptr, nlen, qptr, qlen, hook_v, box_v, out,
        ],
    );
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}

/// [`const_cref_call`] in the body of a class the run time builds: `classes`
/// answer it and those around it, the innermost scopes of the walk.
fn const_cref_call_in(
    fx: &mut Fx,
    classes: &[NodeId],
    chain: &[u32],
    name: &str,
    miss: Miss,
) -> CResult<Operand> {
    let classes_ptr = class_values(fx, classes)?;
    let n_classes = fx.b.ins().iconst(fx.em.ptr, classes.len() as i64);
    for &scope in chain {
        emit_named_autoload_touch(fx, crate::compiler::ClassId(scope), name);
    }
    let (ids_ptr, n_ids) = fx.cid_array(chain);
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    // Whether the class has a `const_missing` is a run-time question too.
    let flags = miss.flag() | if fx.box_id == 0 { 0u8 } else { 2 };
    let flags_v = fx.b.ins().iconst(types::I8, i64::from(flags));
    let box_v = fx.box_v();
    let site = fx.const_site_ptr();
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status(
        "zeo_rt_const_get_cref_in",
        &[
            classes_ptr,
            n_classes,
            site,
            ids_ptr,
            n_ids,
            nptr,
            nlen,
            flags_v,
            box_v,
            out,
        ],
    );
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}

/// A read of a constant that `classes`, the class bodies the run time builds
/// around it, write themselves: no class the compiler knows of that name is it.
/// `lenient` answers nil for a constant that is not there.
pub(crate) fn own_const_read(
    fx: &mut Fx,
    classes: &[NodeId],
    name: &str,
    lenient: bool,
) -> CResult<Operand> {
    let chain = chain_around(fx, name);
    let miss = if lenient { Miss::Nil } else { Miss::Hook };
    const_cref_call_in(fx, classes, &chain, name, miss)
}

/// Whether a constant read at `id` in a class body the run time builds finds
/// one: `None` for a read anywhere else.
pub(crate) fn const_defined_in(
    fx: &mut Fx,
    id: NodeId,
    name: &str,
) -> CResult<Option<cranelift_codegen::ir::Value>> {
    let Some(classes) = fx.an.compiler.hir.runtime_class_reads.get(&id).cloned() else {
        return Ok(None);
    };
    let classes_ptr = class_values(fx, &classes)?;
    let n_classes = fx.b.ins().iconst(fx.em.ptr, classes.len() as i64);
    let chain = chain_around(fx, name);
    let (ids_ptr, n_ids) = fx.cid_array(&chain);
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    let box_v = fx.box_v();
    let args = [classes_ptr, n_classes, ids_ptr, n_ids, nptr, nlen, box_v];
    Ok(Some(fx.call_status("zeo_rt_const_defined_cref_in", &args)))
}

/// The scopes a bare `name` searches after the classes the run time builds.
fn chain_around(fx: &Fx, name: &str) -> Vec<u32> {
    let top = super::boxes::box_top(fx);
    match &fx.eval_cref {
        Some(cref) => {
            let around = cref.chain.iter().copied().filter(|&c| c != top.0);
            around.chain([top.0]).collect()
        }
        None => {
            let defining = super::boxes::lexical_class(fx).unwrap_or(top);
            cref_chain(&fx.an.compiler, defining, top, name, false).1
        }
    }
}

/// An array of pointers to the values of `classes`.
pub(super) fn class_values(
    fx: &mut Fx,
    classes: &[NodeId],
) -> CResult<cranelift_codegen::ir::Value> {
    let width = fx.em.ptr.bytes();
    let size = width * classes.len() as u32;
    let ss =
        fx.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3));
    for (i, &class) in classes.iter().enumerate() {
        let op = super::expr::lower_expr(fx, class)?;
        let ptr = ownership::borrow_ptr(fx, &op);
        if op.owned() {
            ownership::pool_owned(fx, ptr, op.tag());
        }
        fx.b.ins()
            .stack_store(fx.em.ptr, ptr, ss, (width * i as u32) as i32);
    }
    Ok(fx.b.ins().stack_addr(fx.em.ptr, ss, 0))
}

/// A constant read by PATH: `Foo::Bar` splits and takes the scoped read,
/// a bare name the cref walk. What a rescue clause's unresolved class
/// name needs -- ruby evaluates a clause's class expression only while
/// MATCHING, so a name that resolves to nothing here may still hold one
/// then (`ALIAS = Base`, `Foo = Class.new`).
pub(crate) fn const_path_read(fx: &mut Fx, id: NodeId, path: &str) -> CResult<Operand> {
    match crate::hir::split_const_path(path) {
        (Some(scope), leaf) if !scope.is_empty() => scoped_const_read(fx, id, scope, leaf),
        (_, leaf) => const_read(fx, id, leaf),
    }
}

/// An explicit `Scope::NAME` read whose scope resolves at compile time:
/// the scope operator's own search on the scope class, ruby's
/// as-written miss message (`Object::` prints bare -- it is where a
/// lookup ENDS, not a qualifier).
/// `private_constant` is a runtime FLAG, not a compile-time fact -- a later
/// `M.public_constant :S` restores the name -- so the guard is emitted where
/// the compiler saw the directive, and asks. The flag lives on the
/// constant's OWNER, which the claim map may redirect to.
fn emit_private_constant_guard(fx: &mut Fx, scope_cid: crate::compiler::ClassId, name: &str) {
    let compiler = &fx.an.compiler;
    let owner_cid = compiler
        .class(scope_cid)
        .const_owners
        .get(name)
        .copied()
        .unwrap_or(scope_cid);
    // A directive named the constant somewhere (privacy is positional, so
    // WHICH one last ran is the run time's answer), or nothing static can
    // see one and the run time is the only place the answer lives.
    let info = compiler.class(owner_cid);
    if !info.const_visibility_names.contains(name)
        && !info.private_constants.contains(name)
        && !compiler.hir.constant_privacy_is_runtime()
    {
        return;
    }
    let path = format!("{}::{name}", compiler.fq_name(owner_cid));
    let owner_v = fx.cid_value(owner_cid.0);
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    let private = fx.call_status("zeo_rt_const_private", &[owner_v, nptr, nlen]);
    let hidden = fx.b.create_block();
    let go = fx.b.create_block();
    fx.b.ins().brif(private, hidden, &[], go, &[]);
    fx.b.switch_to_block(hidden);
    let owner_v = fx.cid_value(owner_cid.0);
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    let (pptr, plen) = super::expr::rodata_name(fx, &path);
    let st = fx.call_status(
        "zeo_rt_raise_private_constant",
        &[owner_v, nptr, nlen, pptr, plen],
    );
    fx.fallible(st);
    fx.b.ins().jump(go, &[]);
    fx.b.switch_to_block(go);
}

pub(super) fn scoped_const_read(
    fx: &mut Fx,
    id: NodeId,
    scope: &str,
    name: &str,
) -> CResult<Operand> {
    // The private guard comes FIRST: a private constant naming a nested
    // class would otherwise fold to a Class immediate below and never ask
    // (`M::Hidden` answered the class where ruby raises).
    if let Some(scope_cid) = super::boxes::resolve_class_here(fx, scope) {
        // The SCOPE can itself be an `autoload` target, and reading THROUGH
        // it is a read of it -- CRuby runs the target before it looks the
        // leaf up. Only `class_value_of` touched, so `Holder::Composed`
        // alone ran the unit and `Holder::Composed::MARK` raised
        // `uninitialized constant` for a constant the unit assigns.
        class_read_for_effect(fx, scope, scope_cid)?;
        emit_private_constant_guard(fx, scope_cid, name);
    }
    // `Scope::NAME` naming a nested class/module is a Class immediate.
    let path = format!("{scope}::{name}");
    if let Some(cid) = super::boxes::resolve_class_here(fx, &path) {
        return class_value_of(fx, &path, cid);
    }
    // A top-level anchor `::Name` lowers with scope "Object", where the
    // name may be an ordinary top-level class.
    if scope == "Object"
        && let Some(cid) = fx.an.compiler.resolve_class(name, &[], 0)
    {
        return class_value_of(fx, name, cid);
    }
    let Some(scope_cid) = super::boxes::resolve_class_here(fx, scope) else {
        return runtime_scope_const_read(fx, id, scope, name);
    };
    let compiler = &fx.an.compiler;
    // In a snippet the scope's class methods are the running program's,
    // which this compiler cannot see -- so the run time decides.
    let hook = fx.eval_mode.is_some()
        || compiler
            .class_method_in_chain(scope_cid, "const_missing")
            .is_some();
    let qualified = if scope == "Object" {
        name.to_string()
    } else {
        format!("{scope}::{name}")
    };
    // The path named an `autoload` target the compiler could NOT resolve to
    // a class id -- its class lives in a lazily-compiled unit. The fold
    // above never ran, so `class_value_of`'s touch never ran either, and
    // without one here the read reaches the runtime lookup with the unit
    // still unrun and raises `uninitialized constant`.
    //
    // UNCONDITIONAL, and that is the point: the `autoload` may have been
    // seen by a DIFFERENT compilation of this program (a file reached only
    // through a run-time `$LOAD_PATH` is compiled as its own unit, with its
    // own name set), so this compile's set proves nothing. The runtime knows
    // precisely -- it looks the exact `(owner, name)` pair up -- and the call
    // is one relaxed load when no autoload is pending anywhere. This arm is a
    // full run-time constant lookup already.
    let owner_touch = fx.cid_value(scope_cid.0);
    let (tnptr, tnlen) = super::expr::rodata_name(fx, name);
    let st = fx.call_status("zeo_rt_autoload_touch", &[owner_touch, tnptr, tnlen]);
    fx.fallible(st);
    let owner_v = fx.cid_value(scope_cid.0);
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    let (qptr, qlen) = super::expr::rodata_name(fx, &qualified);
    let hook_v = fx.b.ins().iconst(types::I8, i64::from(hook));
    let fxbox = fx.box_v();
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status(
        "zeo_rt_const_get_scoped",
        &[owner_v, nptr, nlen, qptr, qlen, hook_v, fxbox, out],
    );
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}

/// A scope that is no compile-time class may still be a RUNTIME constant
/// holding one (`Line = Struct.new(..)`, a class under a computed
/// superclass), so the path resolves at run time: read the scope by its
/// own rules -- recursively, so `K::C::P` reports a missing HEAD exactly
/// as a bare miss does -- then the leaf on the class it names.
fn runtime_scope_const_read(fx: &mut Fx, id: NodeId, scope: &str, name: &str) -> CResult<Operand> {
    // A TOP-ANCHORED scope (`::Tilt::Template`) splits with an empty head;
    // that is the anchor, not a namespace to look `Tilt` up in.
    let (head, leaf) = crate::hir::split_const_path(scope);
    let leaf = leaf.to_string();
    let scope_op = match head.filter(|h| !h.is_empty()) {
        Some(h) => {
            let h = h.to_string();
            scoped_const_read(fx, id, &h, &leaf)?
        }
        None => const_read(fx, id, &leaf)?,
    };
    // `Object` is never NAMED as the scope: ruby reports `Object::X` as a
    // bare miss, since a top-level constant lives on Object anyway.
    let qualified = if scope == "Object" {
        name.to_string()
    } else {
        format!("{scope}::{name}")
    };
    let sptr = ownership::borrow_ptr(fx, &scope_op);
    if scope_op.owned() {
        ownership::pool_owned(fx, sptr, scope_op.tag());
    }
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    let (qptr, qlen) = super::expr::rodata_name(fx, &qualified);
    // The scope is a VALUE here, so the touch is too. This is the arm an
    // autoload target compiled as a unit actually lands on: neither the
    // scope nor the leaf is a compile-time class, so both id-keyed touches
    // above are unreachable and the read raised with the unit unrun.
    let st = fx.call_status("zeo_rt_autoload_touch_value", &[sptr, nptr, nlen]);
    fx.fallible(st);
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status(
        "zeo_rt_const_get_on_value",
        &[sptr, nptr, nlen, qptr, qlen, out],
    );
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}

/// [`emit_autoload_touch`]'s name-keyed half: the touch for `owner::leaf`
/// when a literal `autoload` named that path and the compiler resolved it
/// to no class id at all.
///
/// The id-keyed form can only fire for a constant the compiler already
/// found, which is exactly the case that needs it LEAST -- a compiled-in
/// class is in the tables from startup. An autoload whose target is
/// compiled as its own UNIT registers nothing until the unit runs, so the
/// read has only the written name to go on.
fn emit_named_autoload_touch(fx: &mut Fx, owner: crate::compiler::ClassId, leaf: &str) {
    if fx.an.compiler.hir.loader.autoload_consts.is_empty() {
        return;
    }
    if !fx.an.compiler.hir.loader.autoload_consts.contains(leaf) {
        return;
    }
    let owner_v = fx.cid_value(owner.0);
    let (nptr, nlen) = super::expr::rodata_name(fx, leaf);
    let st = fx.call_status("zeo_rt_autoload_touch", &[owner_v, nptr, nlen]);
    fx.fallible(st);
}

/// Runs the `autoload` target `cid`'s constant still owes, before the read
/// resolves. Emitted only for a constant a literal `autoload` named, and the
/// runtime call itself is one relaxed load when nothing is pending.
pub(super) fn autoload_touch(fx: &mut Fx, cid: crate::compiler::ClassId) {
    // A class DEFINED IN A UNIT is registered from program start while its
    // body has not run, so a read of it must ask even when THIS compile
    // never saw the `autoload` that names it -- a unit is compiled by its
    // own compiler, with its own name set. rubygems is the case:
    // specification.rb's unit reads `Gem::Requirement`, whose `autoload`
    // lives in rubygems.rb.
    //
    // Narrow by construction: `unit` is `None` for every class in a program
    // that compiles no units at all, so nothing is emitted there.
    let in_unit = fx
        .an
        .compiler
        .class_opt(cid)
        .is_some_and(|c| c.unit.is_some());
    if fx.an.compiler.hir.loader.autoload_consts.is_empty() && !in_unit {
        return;
    }
    // Every PREFIX, outermost first. `autoload :OpenSSL, "openssl"` names the
    // namespace, and net/http reads `OpenSSL::SSL::SSLContext` -- so keying
    // only on the whole path never fired, and the read found a class whose
    // unit had not run.
    // The path is the class's OWN lexical chain, walked by id. Spelling each
    // owner and resolving the text from here instead asks the reader's cref:
    // inside `module Kramdown::Converter`, which has a `Kramdown` of its own,
    // `Kramdown::Utils` found nothing and `Configurable`'s target never ran.
    let mut path = vec![cid];
    while let Some(parent) = fx
        .an
        .compiler
        .class(*path.last().expect("seeded"))
        .lexical_parent
    {
        path.push(parent);
    }
    path.reverse();
    for (i, &segment) in path.iter().enumerate() {
        let class = fx.an.compiler.class(segment);
        let leaf = class.name.clone();
        // The LAST segment IS `cid`, so a unit-defined class asks for its own
        // name even when this compile never saw the declaration.
        let named = fx.an.compiler.hir.loader.autoload_consts.contains(&leaf);
        if !named && !(in_unit && segment == cid) {
            continue;
        }
        let owner = match i {
            0 => crate::compiler::OBJECT_CLASS,
            _ => path[i - 1],
        };
        // The one line worth keeping at `--log-level debug`: whether a read
        // ASKS for its autoload is the first question a "constant that should
        // exist does not" investigation has, and it is invisible otherwise.
        tracing::debug!(class = segment.0, owner = owner.0, %leaf, "clif: autoload touch emitted");
        let owner_v = fx.cid_value(owner.0);
        let (nptr, nlen) = super::expr::rodata_name(fx, &leaf);
        let st = fx.call_status("zeo_rt_autoload_touch", &[owner_v, nptr, nlen]);
        fx.fallible(st);
    }
}

/// Reads the class at `path` for what the read DOES, and drops the value:
/// runs an `autoload` it owes, hands a class whose file has not run yet to
/// its scope's `const_missing`, and raises the `NameError` when neither
/// brings it into being.
///
/// For the reads a compile-time answer would otherwise swallow. `A::B::C`
/// reads `A::B` before it asks it for `C`, and `B` can be registered from
/// startup while the file that defines it is still unrun. coderay's
/// `Encoders::Terminal::TOKEN_COLORS` is the case: `Terminal` comes from
/// `Encoders.const_missing`, which requires the file.
///
/// Outermost scope first, which is ruby's order and what names the segment
/// that is really missing.
pub(super) fn class_read_for_effect(
    fx: &mut Fx,
    path: &str,
    cid: crate::compiler::ClassId,
) -> CResult<()> {
    if let (Some(scope), _) = crate::hir::split_const_path(path)
        && !scope.is_empty()
        && let Some(scope_cid) = super::boxes::resolve_class_here(fx, scope)
    {
        class_read_for_effect(fx, scope, scope_cid)?;
    }
    if !fx.an.compiler.constant_is_positional(cid) {
        autoload_touch(fx, cid);
        return Ok(());
    }
    let read = class_value_of(fx, path, cid)?;
    ownership::discard(fx, read);
    Ok(())
}

/// The Class-immediate materialization for an already-resolved id.
fn class_value_of(fx: &mut Fx, name: &str, cid: crate::compiler::ClassId) -> CResult<Operand> {
    // A bare name written inside a class may be an `autoload` of that class
    // (or an enclosing one) naming a GATED builtin: ruby's cref walk reaches
    // the autoload before the top-level constant, and running it is what
    // opens the gate. Each enclosing scope's own registration is asked,
    // innermost first.
    if !name.contains("::") {
        scope_autoload_touches(fx, name);
    }
    // A constant a literal `autoload` names: the READ is what runs the
    // target, and a compiled-in unit's classes are registered from startup,
    // so nothing misses and no hook can carry it. Gate the fold instead.
    autoload_touch(fx, cid);
    // Registered but not PROMISED: whether a runtime-conditional class's
    // constant exists is settled by the guarded body having run, so the
    // reference asks -- `NameError` until `reveal_class` fires there.
    if fx.an.compiler.constant_is_positional(cid) {
        // Ruby names a missing constant by the CREF the read is written
        // in, not by the class's own home: `Later` read inside `module
        // Holder` misses as `Holder::Later`. The same rule the cref walk's
        // own `qualified` follows. A path as written names itself.
        let written = name.trim_start_matches("::");
        let top = super::boxes::box_top(fx);
        let scope = super::boxes::lexical_class(fx).unwrap_or(top);
        let fq = if name.starts_with("::") || written.contains("::") || scope == top {
            written.to_string()
        } else {
            format!("{}::{written}", fx.an.compiler.fq_name(scope))
        };
        let owner = fx
            .an
            .compiler
            .class(cid)
            .lexical_parent
            .unwrap_or(crate::compiler::OBJECT_CLASS);
        let ss = fx.temp_slot();
        let dst = fx.slot_addr(ss, 0);
        let cid_v = fx.cid_value(cid.0);
        let (nptr, nlen) = super::expr::rodata_name(fx, &fq);
        let owner_v = fx.cid_value(owner.0);
        let st = fx.call_status(
            "zeo_rt_conditional_class_ref",
            &[cid_v, nptr, nlen, owner_v, dst],
        );
        fx.fallible(st);
        return Ok(Operand::Slot {
            ss,
            owned: false,
            tag: TagInfo::Known(ValueTag::Class as u8),
        });
    }
    Ok(class_immediate(fx, cid))
}

/// The named `autoload` touches a bare `name` read owes the scopes it is
/// written in: the lexical class, then each class it is nested in, up to but
/// not including the top level (whose touch [`autoload_touch`] makes).
pub(super) fn scope_autoload_touches(fx: &mut Fx, name: &str) {
    let top = super::boxes::box_top(fx);
    let mut at = super::boxes::lexical_class(fx);
    while let Some(cid) = at
        && cid != top
    {
        emit_named_autoload_touch(fx, cid, name);
        at = fx.an.compiler.class_opt(cid).and_then(|c| c.cref_parent);
    }
}

/// A Symbol value for `name`, interned by `zeo_unit_init` -- two inline
/// stores, like `class_immediate` (the tag byte and the `u32` id).
pub(crate) fn symbol_value(fx: &mut Fx, name: &str) -> CResult<Operand> {
    let sym = fx.sym_id(name);
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let fl = MemFlagsData::trusted();
    let z = fx.b.ins().iconst(types::I64, 0);
    for off in [0, 8, 16] {
        fx.b.ins().store(fl, z, out, off);
    }
    let tag =
        fx.b.ins()
            .iconst(types::I64, i64::from(ValueTag::Symbol as u8));
    fx.b.ins().store(fl, tag, out, TAG_OFFSET as i32);
    fx.b.ins().store(fl, sym, out, PAYLOAD_OFFSET as i32);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Known(ValueTag::Symbol as u8),
    })
}

/// A `RubyValue::Class(cid)` written into a fresh temp slot -- an
/// immediate, so unowned (no retain, nothing to release).
pub(crate) fn class_immediate(fx: &mut Fx, cid: crate::compiler::ClassId) -> Operand {
    let ss = fx.temp_slot();
    let dst = fx.slot_addr(ss, 0);
    let fl = MemFlagsData::trusted();
    let z = fx.b.ins().iconst(types::I64, 0);
    for off in [0, 8, 16] {
        fx.b.ins().store(fl, z, dst, off);
    }
    let tag =
        fx.b.ins()
            .iconst(types::I64, i64::from(ValueTag::Class as u8));
    fx.b.ins().store(fl, tag, dst, TAG_OFFSET as i32);
    let cid_v = fx.cid_value(cid.0);
    fx.b.ins().store(fl, cid_v, dst, PAYLOAD_OFFSET as i32);
    Operand::Slot {
        ss,
        owned: false,
        tag: TagInfo::Class(cid.0),
    }
}

/// `owner.const_added(:name)` -- ruby announces a constant the moment it
/// becomes readable. Emits nothing unless the owner's chain answers the
/// hook by this point in the file (`Module`'s own default is a no-op), so
/// a program without one is unchanged.
pub(crate) fn const_added_send(
    fx: &mut Fx,
    owner: u32,
    name: &str,
    at: Option<NodeId>,
) -> CResult<()> {
    // A snippet's owner may be a RUN-TIME class the fresh compiler has no
    // entry for at all -- the announcement is unconditional there, and the
    // runtime's own dispatch decides whether a hook answers it.
    if fx.eval_cref.is_some() && owner as usize >= fx.an.compiler.classes.len() {
        return const_added_announce(fx, owner, name);
    }
    // A `class Module; def const_added` reopen answers for every module,
    // and no per-class scan can see it -- `Compiler::global_def_hooks`.
    if !fx.an.compiler.global_def_hooks.contains("const_added")
        && !crate::analyze::def_hooks::hook_answers(
            &fx.an.compiler,
            zeo_abi::ClassId(owner),
            "const_added",
            at,
        )
    {
        return Ok(());
    }
    const_added_announce(fx, owner, name)
}

/// [`const_added_send`] with the hook check already made by the caller.
pub(crate) fn const_added_announce(fx: &mut Fx, owner: u32, name: &str) -> CResult<()> {
    let recv = class_immediate(fx, crate::compiler::ClassId(owner));
    let recv_ptr = ownership::borrow_ptr(fx, &recv);
    let arg = symbol_value(fx, name)?;
    let argv = ownership::borrow_ptr(fx, &arg);
    if arg.owned() {
        ownership::pool_owned(fx, argv, arg.tag());
    }
    let sym = fx.sym_id("const_added");
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let zero_box = fx.box_v();
    let argc = fx.b.ins().iconst(fx.em.ptr, 1);
    let null = fx.b.ins().iconst(fx.em.ptr, 0);
    let status = fx.call_status(
        "zeo_rt_send_value_in",
        &[zero_box, recv_ptr, sym, argv, argc, null, out],
    );
    fx.fallible(status);
    fx.owned_created += 1;
    ownership::discard(
        fx,
        Operand::Slot {
            ss,
            owned: true,
            tag: TagInfo::Unknown,
        },
    );
    Ok(())
}

/// `Scope::NAME = v` where `Scope` is no compile-time class -- see
/// [`runtime_scope_const_read`], whose scope half this shares. The write
/// goes through the scope VALUE, so a runtime-minted namespace binds its
/// nested name exactly where ruby does.
pub(super) fn runtime_scope_const_write(
    fx: &mut Fx,
    id: NodeId,
    scope: &str,
    name: &str,
    value: NodeId,
) -> CResult<Operand> {
    let sptr = runtime_scope_ptr(fx, id, scope)?;
    let op = super::expr::lower_expr(fx, value)?;
    let vptr = ownership::borrow_ptr(fx, &op);
    if op.owned() {
        ownership::pool_owned(fx, vptr, op.tag());
    }
    Ok(scope_const_set(fx, sptr, name, vptr))
}

/// The scope half of a runtime-scope write: the namespace's value, borrowed.
fn runtime_scope_ptr(
    fx: &mut Fx,
    id: NodeId,
    scope: &str,
) -> CResult<cranelift_codegen::ir::Value> {
    let (head, leaf) = crate::hir::split_const_path(scope);
    let leaf = leaf.to_string();
    let scope_op = match head.filter(|h| !h.is_empty()) {
        Some(h) => {
            let h = h.to_string();
            scoped_const_read(fx, id, &h, &leaf)?
        }
        None => const_read(fx, id, &leaf)?,
    };
    let sptr = ownership::borrow_ptr(fx, &scope_op);
    if scope_op.owned() {
        ownership::pool_owned(fx, sptr, scope_op.tag());
    }
    Ok(sptr)
}

fn scope_const_set(
    fx: &mut Fx,
    sptr: cranelift_codegen::ir::Value,
    name: &str,
    vptr: cranelift_codegen::ir::Value,
) -> Operand {
    let (nptr, nlen) = super::expr::rodata_name(fx, name);
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status("zeo_rt_scope_const_set", &[sptr, nptr, nlen, vptr, out]);
    fx.fallible(status);
    fx.owned_created += 1;
    Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    }
}

/// [`runtime_scope_const_write`] for a value already in hand -- one target of
/// a multiple assignment. `vptr` stays the caller's.
pub(super) fn runtime_scope_const_store(
    fx: &mut Fx,
    id: NodeId,
    scope: &str,
    name: &str,
    vptr: cranelift_codegen::ir::Value,
) -> CResult<()> {
    let sptr = runtime_scope_ptr(fx, id, scope)?;
    let stored = scope_const_set(fx, sptr, name, vptr);
    ownership::discard(fx, stored);
    Ok(())
}
