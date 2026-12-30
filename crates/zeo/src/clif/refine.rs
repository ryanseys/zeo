//! Calls routed through the refinements active at them.
//!
//! A refined site gives up its static dispatch: whether the refinement
//! applies depends on the receiver's RUNTIME class, so the whole call goes
//! through one runtime entry that tries the refined bodies and then falls
//! back to an ordinary send. That is a real cost, paid only where a `using`
//! and a refined name actually meet -- which is a handful of sites in the
//! rare program that refines at all.

use crate::diagnostics::clif::CResult;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{InstBuilder, MemFlagsData, types};

use crate::compiler::ClassId;
use crate::hir::{ArrayElem, HirNode, KwArg, NodeId};

use super::ctx::Fx;
use super::operand::{Operand, TagInfo};
use super::ownership;

/// The `(target, holder, singleton)` triples this site must hand the
/// runtime: the refinements a `using` activates over the site's span,
/// narrowed to those that actually define `name`. Empty for every other
/// site, which is nearly all of them.
pub(crate) fn candidates(fx: &Fx, site: NodeId, name: &str) -> Vec<(ClassId, ClassId, bool)> {
    fx.an
        .compiler
        .refinements_active_at(site)
        .into_iter()
        .filter(|&(_, holder, _)| fx.an.compiler.refinement_defines(holder, name))
        .collect()
}

/// The refined lowering for one `HirNode::Call`, or `None` when no
/// refinement covers it.
pub(crate) fn refined_call(fx: &mut Fx, site: NodeId) -> CResult<Option<Operand>> {
    let HirNode::Call {
        receiver,
        name,
        args,
        kwargs,
        block,
        block_arg,
        safe,
    } = &fx.an.compiler.hir[site]
    else {
        return Ok(None);
    };
    if name == "refine"
        && let Some(slots) = fx.an.compiler.using_slots.get(&site).copied()
    {
        let slot = i64::from(fx.using_base + slots.module);
        let slot = fx.b.ins().iconst(types::I32, slot);
        fx.call("zeo_rt_refine_slot_set", &[slot]);
        return Ok(None);
    }
    if let Some(slots) = fx.an.compiler.using_slots.get(&site).copied()
        && let [ArrayElem::Single(module)] = args.as_slice()
    {
        return run_time_using(fx, *module, slots).map(Some);
    }
    let (receiver, name, args, kwargs, block, block_arg, safe) = (
        *receiver,
        name.clone(),
        args.clone(),
        kwargs.clone(),
        *block,
        *block_arg,
        *safe,
    );
    // The three shapes that name a method at RUNTIME. Real ruby honours a
    // refinement through every one of them (only `Module#instance_methods`
    // stays blind), so at a site any `using` covers they hand the WHOLE
    // active set to the runtime -- which name is being asked about is not a
    // compile-time fact, and neither is whether the receiver's own chain
    // shadows the entry.
    let active = fx.an.compiler.refinements_active_at(site);
    let reflect_slots = fx.an.compiler.eval_activations_at(site);
    if !(active.is_empty() && reflect_slots.is_empty())
        && let Some(entry) = reflect_entry(&name, &args, &kwargs, block, block_arg)
    {
        let set = if reflect_slots.is_empty() {
            Cands::Static(&active)
        } else {
            Cands::Slots(&reflect_slots)
        };
        return lower_reflect(fx, site, receiver, entry, &args, block, set).map(Some);
    }
    // Where a covering `using` is decided at run time -- in a SNIPPET always
    // -- the candidates are too: the module is a value, and what it refines
    // lives in the running program's registry. The site carries the ACTIVATION
    // SLOTS the `using`s covering it filled instead.
    let slots = match fx.an.compiler.can_be_refined(&name) {
        true => reflect_slots,
        false => Vec::new(),
    };
    let cands = candidates(fx, site, &name);
    let symbol_block = block_arg.is_some_and(|b| refines_symbol(fx, b));
    if cands.is_empty() && slots.is_empty() && !symbol_block {
        return Ok(None);
    }
    let set = if slots.is_empty() {
        Cands::Static(&cands)
    } else {
        Cands::Slots(&slots)
    };
    // An EXPLICIT receiver runs the visibility check the refined entry
    // makes: a `private def` inside a `refine` block refuses one.
    let explicit = receiver.is_some_and(|r| !matches!(fx.an.compiler.hir[r], HirNode::SelfRef));
    let recv_ptr = match receiver {
        Some(r) => {
            let op = super::expr::lower_expr(fx, r)?;
            let p = ownership::borrow_ptr(fx, &op);
            if op.owned() {
                ownership::pool_owned(fx, p, op.tag());
            }
            p
        }
        None => fx.self_ptr.expect("self_ptr is set in the prologue"),
    };
    if !safe {
        return lower(
            fx, site, recv_ptr, explicit, &name, &args, &kwargs, block, block_arg, set,
        )
        .map(Some);
    }
    // `recv&.m` where a `using` covers `m`: the nil test is the only
    // difference. A nil receiver answers nil and evaluates neither the
    // arguments nor the block, so the whole refined call sits in the
    // non-nil branch -- the shape `expr`'s ordinary safe-navigation arm
    // uses.
    let ss = fx.temp_slot();
    let dst = fx.slot_addr(ss, 0);
    let b_nil = fx.b.create_block();
    let b_call = fx.b.create_block();
    let join = fx.b.create_block();
    let tv = fx.b.ins().load(
        types::I8,
        MemFlagsData::trusted(),
        recv_ptr,
        zeo_abi::abi::TAG_OFFSET as i32,
    );
    let is_nil = fx.b.ins().icmp_imm_u(IntCC::Equal, tv, 0);
    fx.b.ins().brif(is_nil, b_nil, &[], b_call, &[]);
    fx.b.switch_to_block(b_nil);
    ownership::write_move_into(fx, &Operand::Nil, dst);
    fx.b.ins().jump(join, &[]);
    fx.b.switch_to_block(b_call);
    let res = lower(
        fx, site, recv_ptr, explicit, &name, &args, &kwargs, block, block_arg, set,
    )?;
    ownership::write_move_into(fx, &res, dst);
    fx.b.ins().jump(join, &[]);
    fx.b.switch_to_block(join);
    fx.owned_created += 1;
    Ok(Some(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    }))
}

/// The refinements covering the literal symbol `node` that define a method of
/// its name, as `&:name` has to ask for them.
fn symbol_candidates(fx: &Fx, node: NodeId) -> Option<(String, OwnedCands)> {
    let HirNode::SymbolLit(name) = &fx.an.compiler.hir[node] else {
        return None;
    };
    let slots = fx.an.compiler.eval_activations_at(node);
    if !slots.is_empty() && fx.an.compiler.can_be_refined(name) {
        return Some((name.clone(), OwnedCands::Slots(slots)));
    }
    let cands = candidates(fx, node, name);
    (!cands.is_empty()).then(|| (name.clone(), OwnedCands::Static(cands)))
}

enum OwnedCands {
    Static(Vec<(ClassId, ClassId, bool)>),
    Slots(Vec<u32>),
}

fn refines_symbol(fx: &Fx, node: NodeId) -> bool {
    symbol_candidates(fx, node).is_some()
}

/// The Proc `&:name` makes where a `using` covers it, or `None` where the
/// ordinary conversion is right.
pub(crate) fn symbol_proc(fx: &mut Fx, node: NodeId) -> Option<cranelift_codegen::ir::Value> {
    let (name, cands) = symbol_candidates(fx, node)?;
    let (cands, slots) = match &cands {
        OwnedCands::Static(c) => (Cands::Static(c), 0),
        OwnedCands::Slots(s) => (Cands::Slots(s), 1),
    };
    let (ids, n_ids) = cands.table(fx);
    let sym = fx.sym_id(&name);
    let slots = fx.b.ins().iconst(types::I8, slots);
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    fx.call("zeo_rt_refined_sym_proc", &[sym, ids, n_ids, slots, out]);
    Some(out)
}

/// Whether [`refined_call`] answers the call at `site`, so that nothing may
/// fold it first.
pub(crate) fn covers(fx: &Fx, site: NodeId, name: &str) -> bool {
    let compiler = &fx.an.compiler;
    let symbol_block = match &compiler.hir[site] {
        HirNode::Call {
            block_arg: Some(b), ..
        } => refines_symbol(fx, *b),
        _ => false,
    };
    symbol_block
        || compiler.using_slots.contains_key(&site)
        || !compiler.refinements_active_at(site).is_empty()
        || !compiler.eval_activations_at(site).is_empty()
            && (compiler.can_be_refined(name)
                || matches!(
                    name,
                    "send" | "__send__" | "public_send" | "respond_to?" | "method"
                ))
}

/// A `using` that is a call: `self` decides what it means, and which of the
/// site's two slots it fills.
fn run_time_using(
    fx: &mut Fx,
    module: NodeId,
    slots: crate::compiler::UsingSlots,
) -> CResult<Operand> {
    if fx.em.pkg.is_some() {
        return Err(crate::diagnostics::clif::CodegenError::unsupported(
            "a `using` that only the run time can decide, inside a package",
            None,
        ));
    }
    let op = super::expr::lower_expr(fx, module)?;
    let module = ownership::borrow_ptr(fx, &op);
    if op.owned() {
        ownership::pool_owned(fx, module, op.tag());
    }
    let recv = fx.self_ptr.expect("self_ptr is set in the prologue");
    let [on_module, on_main] = [slots.module, slots.main]
        .map(|s| i64::from(fx.using_base + s))
        .map(|s| fx.b.ins().iconst(types::I32, s));
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status(
        "zeo_rt_using_send",
        &[recv, module, on_module, on_main, out],
    );
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}

/// Before a program's first statement: reserve its slots, and fill the ones
/// whose activation was decided at compile time.
pub(crate) fn reserve_slots(fx: &mut Fx) {
    let known: Vec<(u32, ClassId)> = fx
        .an
        .compiler
        .eval_activations
        .iter()
        .enumerate()
        .filter_map(|(i, a)| Some((i as u32, a.module?)))
        .collect();
    let n = fx.an.compiler.eval_activations.len();
    if n == 0 {
        return;
    }
    let n = fx.b.ins().iconst(types::I32, n as i64);
    fx.call("zeo_rt_using_slots_ensure", &[n]);
    for (slot, module) in known {
        let slot = fx.b.ins().iconst(types::I32, i64::from(slot));
        let module = fx.cid_value(module.0);
        fx.call("zeo_rt_using_slot_fill", &[slot, module]);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one refined-call entry: the call's whole written shape plus the candidate set the site's `using` decided"
)]
fn lower(
    fx: &mut Fx,
    site: NodeId,
    recv_ptr: cranelift_codegen::ir::Value,
    explicit: bool,
    name: &str,
    args: &[ArrayElem],
    kwargs: &[KwArg],
    block: Option<NodeId>,
    block_arg: Option<NodeId>,
    cands: Cands<'_>,
) -> CResult<Operand> {
    // A splat's element count is a run-time number, so those arguments go
    // over as an Array and the runtime flattens them. Everything else stays
    // on the flat argv, which needs no allocation.
    let splatted = args.iter().any(|a| matches!(a, ArrayElem::Splat(_)));
    let argv = if splatted {
        super::call::build_array(fx, args)?
    } else {
        super::call::build_argv_before(fx, site, args, kwargs)?
    };
    let kw = if kwargs.is_empty() {
        fx.b.ins().iconst(fx.em.ptr, 0)
    } else {
        super::call::build_hash(fx, kwargs)?
    };
    let blk = match (block, block_arg) {
        (None, None) => None,
        (Some(b), None) => Some(super::blocks::literal_block_ptr(fx, site, b)?),
        (None, Some(ba)) => Some(super::blocks::block_arg_ptr(fx, ba)?),
        (Some(_), Some(_)) => {
            return fx.unsupported(site, "a literal block beside a `&` block argument");
        }
    };
    let (ids_ptr, n_ids) = cands.table(fx);
    let sym = fx.sym_id(name);
    let zero_box = fx.box_v();
    let blk_ptr = blk.unwrap_or_else(|| fx.b.ins().iconst(fx.em.ptr, 0));
    let explicit_v = fx.b.ins().iconst(types::I8, i64::from(u8::from(explicit)));
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = if splatted {
        let spread =
            fx.b.ins()
                .iconst(types::I8, super::call::spread_of(args, kwargs));
        fx.call(
            cands.args_entry(),
            &[
                zero_box, recv_ptr, sym, argv, spread, kw, blk_ptr, ids_ptr, n_ids, explicit_v, out,
            ],
        )
    } else {
        let argc = fx.b.ins().iconst(fx.em.ptr, args.len() as i64);
        fx.call(
            cands.entry(),
            &[
                zero_box, recv_ptr, sym, argv, argc, kw, blk_ptr, ids_ptr, n_ids, explicit_v, out,
            ],
        )
    }
    .expect("a refined send returns a status");
    if blk.is_some() {
        super::blocks::catch_break(fx, status, out);
    } else {
        fx.fallible(status);
    }
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}

/// Which refinements a site asks about: the set a whole-program compile
/// resolved, or -- in a snippet -- the activation slots a `using` fills
/// when it runs.
#[derive(Clone, Copy)]
enum Cands<'a> {
    Static(&'a [(ClassId, ClassId, bool)]),
    Slots(&'a [u32]),
}

impl Cands<'_> {
    fn entry(self) -> &'static str {
        match self {
            Cands::Static(_) => "zeo_rt_refined_send_in",
            Cands::Slots(_) => "zeo_rt_eval_refined_send",
        }
    }

    /// [`Cands::entry`] for a call whose arguments are a runtime-built Array.
    fn args_entry(self) -> &'static str {
        match self {
            Cands::Static(_) => "zeo_rt_refined_send_args_in",
            Cands::Slots(_) => "zeo_rt_eval_refined_send_args",
        }
    }

    fn reflect_entry(self) -> &'static str {
        match self {
            Cands::Static(_) => "zeo_rt_reflect_dispatch_in",
            Cands::Slots(_) => "zeo_rt_eval_reflect_dispatch",
        }
    }

    fn table(self, fx: &mut Fx) -> (cranelift_codegen::ir::Value, cranelift_codegen::ir::Value) {
        match self {
            Cands::Static(cands) => candidate_table(fx, cands),
            Cands::Slots(slots) => {
                let base = fx.using_base;
                let bytes: Vec<u8> = slots
                    .iter()
                    .flat_map(|s| (base + s).to_le_bytes())
                    .collect();
                let off = fx.em.intern_rodata_aligned(&bytes, 4);
                let ptr = fx.rod(off);
                let n = fx.b.ins().iconst(fx.em.ptr, slots.len() as i64);
                (ptr, n)
            }
        }
    }
}

/// The candidate set as one 4-aligned `u32` triple array. An ordinary
/// compile bakes it in `.rodata`; a package compile materializes the two
/// class-id words through [`Fx::cid_value`] into a stack slot (rodata
/// cannot be translated at merge -- the `Fx::cid_array` rule), with the
/// singleton flag stored plain.
fn candidate_table(
    fx: &mut Fx,
    cands: &[(ClassId, ClassId, bool)],
) -> (cranelift_codegen::ir::Value, cranelift_codegen::ir::Value) {
    use cranelift_codegen::ir::{StackSlotData, StackSlotKind};
    if matches!(fx.em.id_mode, super::module::IdMode::Packaged { .. }) {
        let slot = fx.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            (cands.len().max(1) * 12) as u32,
            2,
        ));
        for (i, &(target, holder, singleton)) in cands.iter().enumerate() {
            let t = fx.cid_value(target.0);
            fx.b.ins().stack_store(fx.em.ptr, t, slot, (i * 12) as i32);
            let h = fx.cid_value(holder.0);
            fx.b.ins()
                .stack_store(fx.em.ptr, h, slot, (i * 12 + 4) as i32);
            let s = fx.b.ins().iconst(types::I32, i64::from(singleton));
            fx.b.ins()
                .stack_store(fx.em.ptr, s, slot, (i * 12 + 8) as i32);
        }
        let ptr = fx.b.ins().stack_addr(fx.em.ptr, slot, 0);
        let n = fx.b.ins().iconst(fx.em.ptr, cands.len() as i64);
        return (ptr, n);
    }
    let mut bytes = Vec::with_capacity(cands.len() * 12);
    for &(target, holder, singleton) in cands {
        bytes.extend_from_slice(&target.0.to_le_bytes());
        bytes.extend_from_slice(&holder.0.to_le_bytes());
        bytes.extend_from_slice(&u32::from(singleton).to_le_bytes());
    }
    let off = fx.em.intern_rodata_aligned(&bytes, 4);
    let ptr = fx.rod(off);
    let n = fx.b.ins().iconst(fx.em.ptr, cands.len() as i64);
    (ptr, n)
}

/// The `zeo_abi::abi::REFLECT_*` entry a written name and argument shape
/// asks for, or `None` when the site is an ordinary call.
fn reflect_entry(
    name: &str,
    args: &[ArrayElem],
    kwargs: &[KwArg],
    block: Option<NodeId>,
    block_arg: Option<NodeId>,
) -> Option<u8> {
    use zeo_abi::abi::{REFLECT_METHOD, REFLECT_PUBLIC_SEND, REFLECT_RESPOND_TO, REFLECT_SEND};
    if !kwargs.is_empty()
        || block_arg.is_some()
        || args.is_empty()
        || args.iter().any(|a| matches!(a, ArrayElem::Splat(_)))
    {
        return None;
    }
    let no_block = block.is_none();
    Some(match name {
        "send" | "__send__" => REFLECT_SEND,
        "public_send" => REFLECT_PUBLIC_SEND,
        "respond_to?" if args.len() <= 2 && no_block => REFLECT_RESPOND_TO,
        "method" if args.len() == 1 && no_block => REFLECT_METHOD,
        _ => return None,
    })
}

fn lower_reflect(
    fx: &mut Fx,
    site: NodeId,
    receiver: Option<NodeId>,
    entry: u8,
    args: &[ArrayElem],
    block: Option<NodeId>,
    active: Cands<'_>,
) -> CResult<Operand> {
    let recv_ptr = match receiver {
        Some(r) => {
            let op = super::expr::lower_expr(fx, r)?;
            let p = ownership::borrow_ptr(fx, &op);
            if op.owned() {
                ownership::pool_owned(fx, p, op.tag());
            }
            p
        }
        None => fx.self_ptr.expect("self_ptr is set in the prologue"),
    };
    let argv = super::call::build_argv(fx, site, args)?;
    let blk = match block {
        Some(b) => Some(super::blocks::literal_block_ptr(fx, site, b)?),
        None => None,
    };
    let (ids_ptr, n_ids) = active.table(fx);
    let zero_box = fx.box_v();
    let entry_v = fx.b.ins().iconst(types::I8, i64::from(entry));
    let argc = fx.b.ins().iconst(fx.em.ptr, args.len() as i64);
    let blk_ptr = blk.unwrap_or_else(|| fx.b.ins().iconst(fx.em.ptr, 0));
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status(
        active.reflect_entry(),
        &[
            zero_box, recv_ptr, entry_v, argv, argc, blk_ptr, ids_ptr, n_ids, out,
        ],
    );
    if blk.is_some() {
        super::blocks::catch_break(fx, status, out);
    } else {
        fx.fallible(status);
    }
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}
