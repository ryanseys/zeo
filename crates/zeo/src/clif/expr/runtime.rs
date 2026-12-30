//! The forms that hand a whole node to the runtime: `binding`, a `def`
//! written where the emitter cannot install it, `Ractor.new` and `eval`.

use super::*;

/// `Kernel#binding` -- this frame, captured. A builtin row cannot answer it:
/// it would have to see its CALLER's locals. The emitter can, so it builds
/// the value here, from the names `binding_scope_names` promoted to cells.
///
/// `None` when the scope reports no names -- a `binding` reached through a
/// runtime-computed send, say -- and the ordinary dynamic send raises the
/// runtime's own refusal.
pub(crate) fn binding_value(fx: &mut Fx, site: NodeId) -> CResult<Option<Operand>> {
    if fx.binding_names.is_none() {
        return Ok(None);
    }
    let (file, line) = fx
        .location(site)
        .map_or((String::new(), 0), |(f, l)| (f.to_string(), l));
    Ok(Some(binding_value_at(fx, Some(site), &file, line)))
}

/// [`binding_value`] with the location supplied rather than read from a site
/// -- `TOPLEVEL_BINDING`, whose location CRuby reports as `["<main>", 0]`.
/// A scope that reports no names yields the DEGRADED form (self, no locals),
/// which is what a program that never asks for one gets.
pub(crate) fn binding_value_at(
    fx: &mut Fx,
    site: Option<NodeId>,
    file: &str,
    line: u32,
) -> Operand {
    let self_ptr = fx.self_ptr.expect("self_ptr is set in the prologue");
    binding_value_with_self(fx, site, self_ptr, file, line)
}

/// [`binding_value_at`] with `self` supplied rather than taken from the
/// context -- `obj.send(:eval, src)`, where CRuby reads the LOCALS from
/// the caller's frame but binds `self` to the receiver.
pub(crate) fn binding_value_with_self(
    fx: &mut Fx,
    site: Option<NodeId>,
    self_ptr: cranelift_codegen::ir::Value,
    file: &str,
    line: u32,
) -> Operand {
    let names = fx.binding_names.clone();
    // Only a CELL local can be shared with a binding; a name the scope
    // reports but keeps in a slot cannot be reached from one.
    let shared = names.iter().flat_map(|n| n.iter()).filter(|n| {
        matches!(
            fx.locals.get(*n),
            Some(crate::clif::ctx::Local::Cell { .. })
        )
    });
    // A required file's locals live in the scope it was spliced into, under
    // names of their own.
    let view = site.and_then(|id| fx.an.compiler.hir.local_views.get(&id));
    let (written, stored): (Vec<&str>, Vec<&str>) =
        crate::hir::visible_locals(view.map(|v| &**v), shared)
            .into_iter()
            .unzip();
    let (names_ptr, n) = crate::clif::statics::str_array(fx, &written);
    let cells_ptr = crate::clif::statics::cell_array(fx, &stored);
    let (fptr, flen) = rodata_name(fx, file);
    let line_v = fx.b.ins().iconst(types::I32, i64::from(line));
    // The binding carries THIS scope's box: a `box.eval(source)` with a
    // non-literal source lowers to a receiverless `eval` inside a
    // `BoxScope`, and the box is what makes its globals and constants the
    // BOX's rather than main's.
    let box_v = fx.box_v();
    // `u32::MAX`, not 0: `ClassId(0)` is `Object`, a cref a top-level
    // binding must not claim. A CLASS BODY has no `defining_class` -- there
    // is no `def` around it -- but its own cref is its class, which is what
    // a constant read through the binding resolves against.
    let owner = fx
        .defining_class
        .or_else(|| fx.self_is_class.then_some(fx.method_class).flatten());
    let cref = fx.cid_value(owner.map_or(u32::MAX, |c| c.0));
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    fx.call(
        "zeo_rt_binding_new",
        &[
            self_ptr, names_ptr, cells_ptr, n, fptr, flen, line_v, box_v, cref, out,
        ],
    );
    if site.is_some_and(|id| fx.an.compiler.hir.singleton_homed.contains(&id)) {
        fx.call("zeo_rt_binding_defines_on_singleton", &[out]);
    }
    fx.owned_created += 1;
    Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    }
}

/// A `def` in EXPRESSION position -- a RUNTIME method install whose value
/// is the method-name Symbol.
///
/// Three shapes: `def self.x` is always
/// `define_singleton_method` on `self`; a real `def` installs on the
/// DEFAULT DEFINEE (the cref's, unless an `*_eval`/`Class.new` on the
/// stack replaced it -- only the runtime can say, so both candidates go);
/// a literal `define_method(:m){}` is an ordinary `Module#define_method`
/// send, which raises `NoMethodError` when `self` is no Module.
#[expect(
    clippy::too_many_arguments,
    reason = "the DefMethod node's own fields, each deciding a different part of the install"
)]
pub(super) fn runtime_def(
    fx: &mut Fx,
    id: NodeId,
    name: &str,
    params: &crate::hir::Params,
    body: &[NodeId],
    is_class_method: bool,
    visibility: crate::hir::Visibility,
    is_def: bool,
) -> CResult<Operand> {
    use cranelift_codegen::ir::types;
    // A `def`'s frame is labeled after the METHOD it creates; a
    // `define_method` body is genuinely the block ruby labels it as.
    let frame = if is_def {
        // A `class` body written in a snippet compiles as one more
        // `class_eval` whose CREF is that class, and its `def`s install
        // there -- so the frame names the class, not the `Object` the
        // snippet's own top level would give.
        let owner = match (&fx.eval_cref, fx.method_class) {
            (Some(cref), _) => Some(cref.name.clone()),
            (None, Some(c)) if c != crate::compiler::OBJECT_CLASS => {
                Some(fx.an.compiler.fq_name(c))
            }
            _ => None,
        };
        // A CLASS method's frame separator is `.`, an instance method's `#`.
        let sep = if is_class_method { '.' } else { '#' };
        let label = fx.an.compiler.hir.runtime_def_labels.get(&id);
        crate::clif::blocks::FrameName::Method(match (label, owner) {
            (Some(label), _) => label.trim_start_matches([':', '.', '#']).to_string(),
            (None, Some(owner)) => format!("{owner}{sep}{name}"),
            (None, None) => format!("Object{sep}{name}"),
        })
    } else {
        crate::clif::blocks::FrameName::Block
    };
    let kind = if is_def {
        crate::clif::blocks::MethodBody::Def
    } else {
        crate::clif::blocks::MethodBody::DefineMethod
    };
    let proc_ss = crate::clif::blocks::build_method_body(fx, id, params, body, frame, kind)?;
    let proc_addr = fx.slot_addr(proc_ss, 0);
    let sym = fx.sym_id(name);
    let self_ptr = fx.self_ptr.expect("self_ptr is set in the prologue");

    // A `def` inside a run-time `eval` installs where CRuby installs it,
    // and only the run time knows: the receiver decides, and one compiled
    // snippet may be evaluated against many. `def self.x` keeps the
    // singleton send below -- it names its own receiver.
    if let Some(mode) = fx.eval_mode
        && is_def
        && !is_class_method
    {
        let mode_v = fx.b.ins().iconst(types::I8, i64::from(mode));
        // A snippet's own body IS the class body here, so its running
        // visibility default rides along whatever the definee turns out
        // to be (`class_eval("private; def x; end")`).
        let vis = match visibility {
            crate::hir::Visibility::Private => 1,
            crate::hir::Visibility::Protected => 2,
            crate::hir::Visibility::Public => 0,
        };
        let vis = fx.b.ins().iconst(types::I8, i64::from(vis));
        let out_ss = fx.temp_slot();
        let out = fx.slot_addr(out_ss, 0);
        let status = fx.call_status(
            "zeo_rt_eval_define",
            &[mode_v, self_ptr, sym, proc_addr, vis, out],
        );
        fx.owned_consumed += 1;
        fx.fallible(status);
        fx.owned_created += 1;
        return Ok(Operand::Slot {
            ss: out_ss,
            owned: true,
            tag: TagInfo::Known(ValueTag::Symbol as u8),
        });
    }
    if is_class_method {
        let moved = Operand::Slot {
            ss: proc_ss,
            owned: true,
            tag: TagInfo::Known(ValueTag::Proc as u8),
        };
        return define_singleton(fx, self_ptr, name, moved);
    }
    if !is_def {
        // An ordinary send to `self`; the proc MOVES into the args.
        let argv =
            fx.b.create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                2 * zeo_abi::abi::VALUE_SIZE as u32,
                3,
            ));
        let a0 = fx.slot_addr(argv, 0);
        fx.call("zeo_rt_sym_value", &[sym, a0]);
        let a1 = fx.slot_addr(argv, zeo_abi::abi::VALUE_SIZE as i32);
        let moved = Operand::Slot {
            ss: proc_ss,
            owned: true,
            tag: TagInfo::Known(ValueTag::Proc as u8),
        };
        // The move retires the proc slot; the argv slot becomes the owner,
        // and since the send only BORROWS its arguments the frame pool is
        // what releases it (a raw argv slot has no other releaser).
        ownership::write_move_into(fx, &moved, a1);
        fx.owned_created += 1;
        ownership::pool_owned(fx, a1, TagInfo::Known(ValueTag::Proc as u8));
        let recv = Operand::Ptr {
            addr: self_ptr,
            owned: false,
            tag: TagInfo::Unknown,
        };
        return crate::clif::call::dynamic_send_ptr(fx, recv, "define_method", a0, 2);
    }

    // The cref's definee -- where the `def` was WRITTEN, a compile-time
    // fact; the runtime compares it with the live self to see whether an
    // `*_eval` replaced the definee.
    let cref_cid = fx
        .defining_class
        .or(fx.method_class)
        .unwrap_or(crate::compiler::OBJECT_CLASS);
    if let Some(owner) = fx.method_class
        && fx.an.compiler.hir.singleton_homed.contains(&id)
    {
        let owner = class_value(fx, owner);
        let body = Operand::Slot {
            ss: proc_ss,
            owned: true,
            tag: TagInfo::Known(ValueTag::Proc as u8),
        };
        return define_singleton(fx, owner, name, body);
    }
    let cref = class_value(fx, cref_cid);
    // Written at the TOP LEVEL a `def` is a PRIVATE instance method of
    // Object, exactly as a bare top-level `def` is.
    let top_level = fx.method_class.is_none() && !fx.in_object_def;
    // One written in a method the run time installed goes, public, on the class
    // that method was installed on.
    let place = match (fx.in_runtime_def, top_level) {
        (true, _) => zeo_abi::abi::DEF_IN_RUNTIME_DEF,
        (false, true) => zeo_abi::abi::DEF_AT_TOP_LEVEL,
        (false, false) => 0,
    };
    let place = fx.b.ins().iconst(types::I8, i64::from(place));
    // The class body's RUNNING visibility default rides along, applied by the
    // runtime to the definee it resolves -- which is not always the cref (a
    // `def` in a `Class.new` body installs on the new class).
    let body_vis = match visibility {
        crate::hir::Visibility::Private if fx.method_class.is_some() => 1,
        crate::hir::Visibility::Protected if fx.method_class.is_some() => 2,
        _ => 0,
    };
    let body_vis = fx.b.ins().iconst(types::I8, i64::from(body_vis));
    let out_ss = fx.temp_slot();
    let out = fx.slot_addr(out_ss, 0);
    let status = fx.call_status(
        "zeo_rt_define_in_default_definee",
        &[cref, self_ptr, sym, proc_addr, place, body_vis, out],
    );
    // The proc's reference moved into the runtime.
    fx.owned_consumed += 1;
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss: out_ss,
        owned: true,
        tag: TagInfo::Known(ValueTag::Symbol as u8),
    })
}

/// The method name and body of a `def obj.x`, from the arguments of the call
/// it was lowered to. `None` for a `define_singleton_method` the program wrote.
pub(super) fn singleton_def(hir: &crate::hir::Hir, args: &[ArrayElem]) -> Option<(String, NodeId)> {
    let [ArrayElem::Single(_), ArrayElem::Single(body)] = args else {
        return None;
    };
    let name = hir.singleton_def_names.get(body)?;
    Some((name.clone(), *body))
}

/// `def recv.name`, installed without a send: `recv` may have no
/// `define_singleton_method`, or one of its own.
pub(super) fn install_singleton_def(
    fx: &mut Fx,
    recv: NodeId,
    name: &str,
    body: NodeId,
) -> CResult<Operand> {
    let recv = pooled_ptr(fx, recv)?;
    let body = super::lower_expr(fx, body)?;
    define_singleton(fx, recv, name, body)
}

/// The address of a value that is class `cid`.
fn class_value(fx: &mut Fx, cid: crate::compiler::ClassId) -> cranelift_codegen::ir::Value {
    use cranelift_codegen::ir::{InstBuilder, MemFlagsData, types};
    let ss = fx.temp_slot();
    let at = fx.slot_addr(ss, 0);
    let fl = MemFlagsData::trusted();
    let z = fx.b.ins().iconst(types::I64, 0);
    for off in [0, 8, 16] {
        fx.b.ins().store(fl, z, at, off);
    }
    let tag =
        fx.b.ins()
            .iconst(types::I64, i64::from(ValueTag::Class as u8));
    fx.b.ins().store(fl, tag, at, TAG_OFFSET as i32);
    let cid = fx.cid_value(cid.0);
    fx.b.ins()
        .store(fl, cid, at, zeo_abi::abi::PAYLOAD_OFFSET as i32);
    at
}

fn define_singleton(
    fx: &mut Fx,
    recv: cranelift_codegen::ir::Value,
    name: &str,
    body: Operand,
) -> CResult<Operand> {
    let sym = fx.sym_id(name);
    let tag = body.tag();
    let body_ptr = ownership::borrow_ptr(fx, &body);
    if body.owned() {
        ownership::pool_owned(fx, body_ptr, tag);
    }
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status("zeo_rt_define_singleton", &[recv, sym, body_ptr, out]);
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Known(ValueTag::Symbol as u8),
    })
}

/// The singleton class a `class << recv` opens.
pub(super) fn singleton_class_read(fx: &mut Fx, recv: NodeId) -> CResult<Operand> {
    let recv = pooled_ptr(fx, recv)?;
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status("zeo_rt_singleton_class", &[recv, out]);
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Known(ValueTag::Class as u8),
    })
}

/// See [`crate::hir::Hir::class_reopens`].
pub(super) fn reopen_class(
    fx: &mut Fx,
    owner: NodeId,
    name: &str,
    superclass: Option<NodeId>,
    is_module: bool,
) -> CResult<Operand> {
    let owner = pooled_ptr(fx, owner)?;
    let superclass = match superclass {
        Some(superclass) => pooled_ptr(fx, superclass)?,
        None => fx.b.ins().iconst(fx.em.ptr, 0),
    };
    let (nptr, nlen) = rodata_name(fx, name);
    let is_module = fx.b.ins().iconst(types::I8, i64::from(is_module));
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status(
        "zeo_rt_eval_class_open",
        &[owner, nptr, nlen, superclass, is_module, out],
    );
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Known(ValueTag::Class as u8),
    })
}

/// The value of `id`, which the frame's pool keeps while it is borrowed.
fn pooled_ptr(fx: &mut Fx, id: NodeId) -> CResult<cranelift_codegen::ir::Value> {
    let op = super::lower_expr(fx, id)?;
    let tag = op.tag();
    let ptr = ownership::borrow_ptr(fx, &op);
    if op.owned() {
        ownership::pool_owned(fx, ptr, tag);
    }
    Ok(ptr)
}

/// `Ractor.new(*args, name: ...) { |*p| }` / `Ractor.new(&proc)`. The
/// block is an ordinary escaping Proc carrying its own isolation verdict
/// (`RProc::with_outer_capture`), which `zeo_rt_ractor_new` reads and
/// refuses on at exactly the moment CRuby's own Proc-isolation check does.
pub(super) fn ractor_new(fx: &mut Fx, id: NodeId) -> CResult<Option<Operand>> {
    let HirNode::Call {
        receiver: Some(recv),
        name,
        args,
        kwargs,
        block,
        block_arg,
        safe: false,
    } = &fx.an.compiler.hir[id]
    else {
        return Ok(None);
    };
    if name != "new" {
        return Ok(None);
    }
    let target = match &fx.an.compiler.hir[*recv] {
        HirNode::ClassRef(n) => n.as_str(),
        HirNode::QualifiedConstRead(scope, n) if scope == "Object" => n.as_str(),
        _ => return Ok(None),
    };
    if crate::clif::boxes::resolve_class_here(fx, target) != Some(zeo_abi::RACTOR_CLASS) {
        return Ok(None);
    }
    let (args, kwargs, block, block_arg) = (args.clone(), kwargs.clone(), *block, *block_arg);
    let mut name_node = None;
    for kw in &kwargs {
        match kw {
            crate::hir::KwArg::Pair(k, v) if matches!(&fx.an.compiler.hir[*k], HirNode::SymbolLit(s) if s == "name") =>
            {
                name_node = Some(*v);
            }
            _ => {
                return fx
                    .unsupported(id, "a `Ractor.new` keyword other than `name:`")
                    .map(Some);
            }
        }
    }
    let null = fx.b.ins().iconst(fx.em.ptr, 0);
    let splatted = args.iter().any(|a| matches!(a, ArrayElem::Splat(_)));
    let (argv, argc, list) = if splatted {
        (null, 0, crate::clif::call::build_array(fx, &args)?)
    } else {
        let argv = crate::clif::call::build_argv(fx, id, &args)?;
        (argv, args.len() as i64, null)
    };
    let name_ptr = match name_node {
        Some(v) => {
            let op = lower_expr(fx, v)?;
            let p = ownership::borrow_ptr(fx, &op);
            if op.owned() {
                ownership::pool_owned(fx, p, op.tag());
            }
            p
        }
        None => fx.b.ins().iconst(fx.em.ptr, 0),
    };
    let blk = match (block, block_arg) {
        (Some(b), _) => crate::clif::blocks::literal_block_ptr_rehomed(fx, id, b, true)?,
        (None, Some(ba)) => crate::clif::blocks::block_arg_ptr(fx, ba)?,
        (None, None) => fx.b.ins().iconst(fx.em.ptr, 0),
    };
    // The literal block's own site, for `#inspect`'s `#<Ractor:#2 file:4>`
    // slot. A dynamic proc passes nothing: `ractor_new` reads the current
    // frame, which IS the `Ractor.new` call site -- CRuby's slot for that
    // shape.
    let (file, line) = match block.and_then(|b| fx.location(b)) {
        Some((f, l)) => (format!("{f}:{l}"), 1),
        None => (String::new(), 0),
    };
    let off = fx.em.intern_rodata(file.as_bytes());
    let loc_ptr = fx.rod(off);
    let loc_len =
        fx.b.ins()
            .iconst(fx.em.ptr, if line == 0 { 0 } else { file.len() as i64 });
    let argc = fx.b.ins().iconst(fx.em.ptr, argc);
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status(
        "zeo_rt_ractor_new",
        &[blk, argv, argc, list, name_ptr, loc_ptr, loc_len, out],
    );
    crate::clif::blocks::catch_break(fx, status, out);
    fx.owned_created += 1;
    Ok(Some(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    }))
}

/// A RUNTIME `eval` -- the source is not a literal, so it goes to the eval
/// VM carrying THIS scope. CRuby evaluates a bare `eval` (or one given a
/// `nil` binding) in the caller's own frame, so the site materializes a
/// Binding of itself and hands it over; an explicit binding argument wins.
/// `send(:eval, ..)` is the reflective spelling of the same private
/// `Kernel#eval`, which reads its LOCALS from the caller's frame either
/// way and takes `self` from the receiver.
///
/// Every form reaches here, a literal string included: an `eval` is a
/// run-time compile, never a lower-time splice.
pub(super) fn runtime_eval(
    fx: &mut Fx,
    id: NodeId,
    receiver: Option<NodeId>,
    name: &str,
    args: &[crate::hir::ArrayElem],
) -> CResult<Option<Operand>> {
    let ids: Option<Vec<NodeId>> = args
        .iter()
        .map(|a| match a {
            crate::hir::ArrayElem::Single(n) => Some(*n),
            crate::hir::ArrayElem::Splat(_) => None,
        })
        .collect();
    // A splat means the argument LIST is a run-time value: the same site,
    // with the arity check moved into the runtime entry. Only the bare
    // spelling takes it -- `send(*args)` does not say it is an eval at all.
    let splatted = ids.is_none() && receiver.is_none() && name == "eval";
    let ids = ids.unwrap_or_default();
    let sent = !splatted && crate::analyze::captures::is_sent_eval(&fx.an.compiler, name, &ids);
    let bare = receiver.is_none() && name == "eval" && (1..=4).contains(&ids.len());
    if !(bare || sent || splatted) {
        return Ok(None);
    }
    // A class that defines its OWN `eval` shadows `Kernel#eval` for a
    // receiverless call in its instance methods -- ruby's ordinary method
    // resolution, so resolve the sibling instead of the VM.
    if bare
        && let Some(owner) = fx.method_class
        && fx.an.compiler.method_in_chain(owner, "eval").is_some()
    {
        return Ok(None);
    }
    // The Binding of THIS scope. Without cell storage there is nothing to
    // share, so the eval could not read a caller local anyway; the scope
    // that can reach one was deoptimized by `binding_scope_names`.
    let self_op = match receiver {
        Some(r) => Some(lower_expr(fx, r)?),
        None => None,
    };
    let scope = match self_op {
        Some(op) => {
            let p = ownership::borrow_ptr(fx, &op);
            if op.owned() {
                ownership::pool_owned(fx, p, op.tag());
            }
            binding_value_with_self(fx, Some(id), p, "(eval)", 0)
        }
        None => binding_value_at(fx, Some(id), "(eval)", 0),
    };
    let scope_ptr = ownership::borrow_ptr(fx, &scope);
    ownership::pool_owned(fx, scope_ptr, scope.tag());
    if splatted {
        let args_ptr = crate::clif::call::build_array(fx, args)?;
        let ss = fx.temp_slot();
        let out = fx.slot_addr(ss, 0);
        let status = fx.call_status(
            "zeo_rt_eval_value_in_scope_argv",
            &[args_ptr, scope_ptr, out],
        );
        fx.fallible(status);
        fx.owned_created += 1;
        return Ok(Some(Operand::Slot {
            ss,
            owned: true,
            tag: TagInfo::Unknown,
        }));
    }
    let rest = &ids[usize::from(sent)..];
    let mut ptrs = Vec::with_capacity(4);
    for &a in rest.iter().take(4) {
        let op = lower_expr(fx, a)?;
        let p = ownership::borrow_ptr(fx, &op);
        if op.owned() {
            ownership::pool_owned(fx, p, op.tag());
        }
        ptrs.push(p);
    }
    while ptrs.len() < 4 {
        ptrs.push(fx.b.ins().iconst(fx.em.ptr, 0));
    }
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    let status = fx.call_status(
        "zeo_rt_eval_value_in_scope",
        &[ptrs[0], scope_ptr, ptrs[1], ptrs[2], ptrs[3], out],
    );
    fx.fallible(status);
    fx.owned_created += 1;
    Ok(Some(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    }))
}
