//! Escaping blocks: the `BlockFn` body, the cell plumbing, `proc_new`, and
//! the block-passing send with its catch_break landing. Parameters bind by
//! the non-lambda rule (nil-filled, extra dropped, auto-splat of a single
//! array argument) unless the block is a lambda.

use super::ctx::{Fx, Local, VALUE_SIZE};
use super::operand::{Operand, TagInfo};
use super::ownership;
use crate::analyze::captures;
use crate::diagnostics::clif::{CResult, CodegenError};
use crate::hir::{ArrayElem, HirNode, NodeId};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{
    self, AbiParam, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, UserFuncName, types,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::Module;
use zeo_abi::abi::SignalKind;

/// Whether `body` can raise a `Signal::Return` at its own level --
/// nested blocks/lambdas recurse, `def`/`class` bodies stop.
fn body_contains_return(hir: &crate::hir::Hir, body: &[NodeId]) -> bool {
    fn scan(hir: &crate::hir::Hir, id: NodeId) -> bool {
        match &hir[id] {
            HirNode::Return(_) => return true,
            HirNode::DefMethod { .. } | HirNode::ClassDef { .. } => return false,
            _ => {}
        }
        let mut found = false;
        hir[id].for_each_child(&mut |n| {
            if !found {
                found = scan(hir, n);
            }
        });
        found
    }
    body.iter().any(|&n| scan(hir, n))
}

/// Whether `body` has a `break` of its own, which ends the call the block is
/// given to. A loop inside it may be what the `break` ends instead; entering
/// the call for nothing costs little.
fn body_contains_break(hir: &crate::hir::Hir, body: &[NodeId]) -> bool {
    fn scan(hir: &crate::hir::Hir, id: NodeId) -> bool {
        let block = match &hir[id] {
            HirNode::Break(_) => return true,
            HirNode::DefMethod { .. } | HirNode::ClassDef { .. } | HirNode::Lambda { .. } => {
                return false;
            }
            HirNode::Call { block, .. }
            | HirNode::New { block, .. }
            | HirNode::SuperCall { block, .. } => *block,
            _ => None,
        };
        let mut found = false;
        hir[id].for_each_child(&mut |n| {
            found = found || (Some(n) != block && scan(hir, n));
        });
        found
    }
    body.iter().any(|&n| scan(hir, n))
}

/// Whether `body` takes a `binding` of its own -- the question
/// `captures::binding_scope_names` answers, asked here without keeping its
/// result (the block's own context recomputes it).
fn body_takes_a_binding(fx: &Fx, params: &crate::hir::Params, body: &[NodeId]) -> bool {
    let mut probe = captures::Captures::default();
    captures::binding_scope_names(&fx.an.compiler, body, params, &mut probe, false).is_some()
}

/// The names an escaping closure with `params`/`body` captures from the
/// enclosing scope, in deterministic order.
fn captured_names(
    fx: &Fx,
    site: NodeId,
    params: &crate::hir::Params,
    body: &[NodeId],
) -> CResult<Vec<String>> {
    let block = site;
    let caps = captures::block_captures(&fx.an.compiler, params, body, fx.method_class);
    // A BARE `super` inside the block forwards the ENCLOSING method's
    // parameters by name, and those reads exist only in the emitted
    // forwarding list -- there is no HIR node to walk, which is what
    // `zsuper_forwards` records. The enclosing scope already promoted them
    // to cells for exactly this (`collect_escaping_captures`).
    let zsuper_params = caps
        .zsuper_forwards
        .then_some(fx.method_params.as_ref())
        .flatten()
        .map(captures::own_param_names)
        .unwrap_or_default();
    // A `binding` taken INSIDE the block reports the enclosing scope's
    // locals too, and CLIF lifts a block to its own function -- so a name
    // the binding names has to be captured even where nothing else in the
    // body reads it.
    let binding_reach: std::collections::BTreeSet<String> =
        match body_takes_a_binding(fx, params, body) {
            true => fx
                .binding_names
                .iter()
                .flat_map(|names| names.iter())
                .cloned()
                .collect(),
            false => std::collections::BTreeSet::default(),
        };
    // Inside a run-time `eval` the enclosing scope's locals are the
    // CALLER's, and they exist in no HIR the capture analysis can see --
    // prism parsed the snippet alone, so a name the block assigns looks
    // block-local to it and the block would get an `n` of its own where
    // ruby shares the caller's. Every local the snippet's own scope holds
    // is a caller cell (that is what makes it a cell), so a name the body
    // MENTIONS and the scope holds is shared, which is ruby's rule with
    // the outer assignment supplied by the Binding instead of the source.
    let eval_reach: std::collections::BTreeSet<String> = match fx.eval_mode {
        Some(_) => {
            let own = params.bound_names();
            let mut seen = std::collections::BTreeSet::new();
            mentioned_names(&fx.an.compiler.hir, body, &mut seen);
            seen.retain(|n| !own.contains(n));
            seen
        }
        None => std::collections::BTreeSet::default(),
    };
    let mut names: Vec<String> = caps
        .locals
        .union(&zsuper_params)
        .chain(binding_reach.iter())
        .chain(eval_reach.iter())
        .filter(|n| fx.locals.contains_key(n.as_str()))
        .cloned()
        .collect();
    names.sort();
    names.dedup();
    for n in &names {
        if fx.shadowed.contains(n) {
            return fx.unsupported(
                block,
                "a block capturing a fused-loop parameter (the shadow dies with the loop)",
            );
        }
    }
    // The enclosing scope decides what is SHARED, and it decided textually:
    // ruby makes a name first assigned inside a block block-local unless the
    // outer scope assigned it EARLIER in the source, so `b = proc { x = 1 };
    // x = 5` gives the block an `x` of its own. This walk only sees which
    // names the body mentions; a name the enclosing scope hoisted as a plain
    // slot is one it found unshared, and the block declares its own.
    names.retain(|n| matches!(fx.locals.get(n), Some(Local::Cell { .. })));
    Ok(names)
}

/// Every local NAME a body mentions -- read, written, or spelled as the
/// bare vcall prism makes of a name it cannot see a declaration for.
fn mentioned_names(
    hir: &crate::hir::Hir,
    body: &[NodeId],
    out: &mut std::collections::BTreeSet<String>,
) {
    let mut stack: Vec<NodeId> = body.to_vec();
    while let Some(id) = stack.pop() {
        hir[id].for_each_child(&mut |c| stack.push(c));
        stack.extend(hir.runtime_class_reads.get(&id).into_iter().flatten());
        match &hir[id] {
            crate::hir::HirNode::LocalRead(name) => {
                out.insert(name.clone());
            }
            crate::hir::HirNode::LocalWrite(name, _) => {
                out.insert(name.clone());
            }
            crate::hir::HirNode::Call {
                receiver: None,
                name,
                args,
                kwargs,
                block,
                block_arg,
                ..
            } if args.is_empty() && kwargs.is_empty() && block.is_none() && block_arg.is_none() => {
                out.insert(name.clone());
            }
            _ => {}
        }
    }
}

/// Build the block's `RProc` into a fresh slot; the caller passes it as
/// the moved-in `blk`.
pub(crate) fn build_proc(
    fx: &mut Fx,
    site: NodeId,
    block: NodeId,
) -> CResult<(ir::StackSlot, Vec<String>)> {
    build_proc_rehomed(fx, site, block, false)
}

/// [`build_proc`] where the CALL SITE is what rebinds the block's `self`:
/// `Ractor.new`'s isolated Proc runs with the ractor itself as receiver,
/// which no flag on the block node records.
pub(crate) fn build_proc_rehomed(
    fx: &mut Fx,
    site: NodeId,
    block: NodeId,
    site_rehomes: bool,
) -> CResult<(ir::StackSlot, Vec<String>)> {
    let HirNode::Block { params, body } = &fx.an.compiler.hir[block] else {
        return fx.unsupported(block, "a non-literal block");
    };
    let (params, body) = (params.as_ref().clone(), body.clone());
    // `instance_eval`/`instance_exec` rebinds this block's `self` at run
    // time, so nothing lexical can name its class.
    let rehomed = site_rehomes
        || fx
            .an
            .compiler
            .hir
            .has_flag(block, crate::hir::NodeFlag::REHOMED_BLOCK);
    // A computed-name `define_method` block IS a method body at run time:
    // `super` inside it reads the frame stack and a bare one raises ruby's
    // define_method refusal -- the two markers the literal `DefMethod` form
    // carries (`NodeFlag::DYNAMIC_DEFINE_METHOD_BLOCK`).
    if fx
        .an
        .compiler
        .hir
        .has_flag(block, crate::hir::NodeFlag::DYNAMIC_DEFINE_METHOD_BLOCK)
    {
        return build_closure_with(
            fx,
            site,
            &params,
            &body,
            false,
            Some(MethodBody::DefineMethod),
            FrameName::Block,
            rehomed,
        );
    }
    let frame = match fx.an.compiler.hir.class_body_blocks.get(&block) {
        Some(label) => FrameName::Method(label.clone()),
        None => FrameName::Block,
    };
    build_closure_with(fx, site, &params, &body, false, None, frame, rehomed)
}

/// A lambda literal (`->() {}` and friends): the same closure machinery
/// with lambda semantics -- strict arity, no auto-splat, `return`/`break`
/// fold at the lambda's own boundary.
pub(crate) fn build_lambda(
    fx: &mut Fx,
    site: NodeId,
    params: &crate::hir::Params,
    body: &[NodeId],
) -> CResult<(ir::StackSlot, Vec<String>)> {
    build_closure(fx, site, params, body, true)
}

/// A METHOD-BODY lambda: the proc a runtime `def`/`define_method` installs.
/// Same closure machinery, one semantic difference -- a bare `yield` /
/// `block_given?` in the body reaches the block the INSTALLED METHOD is
/// called with (this fn's own `blk` parameter), never the lexically
/// enclosing method's, so no lexical block rides in the env.
pub(crate) fn build_method_body(
    fx: &mut Fx,
    site: NodeId,
    params: &crate::hir::Params,
    body: &[NodeId],
    frame: FrameName,
    kind: MethodBody,
) -> CResult<ir::StackSlot> {
    let (ss, _) = build_closure_with(fx, site, params, body, true, Some(kind), frame, false)?;
    Ok(ss)
}

/// What a closure's backtrace frame is called. Ruby names a block after the
/// scope it was WRITTEN in and counts the nesting -- `block in Foo#m`,
/// `block (2 levels) in Foo#m` -- while a real `def` creates an ordinary
/// method however it is installed, so the method IS the frame and blocks
/// inside its body count from zero again.
pub(crate) enum FrameName {
    Block,
    Method(String),
}

/// Ruby's spelling for a block nested `depth` levels under `base`.
/// The scope name a block's frame hangs off.
///
/// Ruby names the scope the block was WRITTEN in, and a `require` zeo
/// splices into its requiring file still has a scope of its own there:
/// a required file's top level is `<top (required)>`, never the
/// requiring file's `<main>`. Only that one substitution is needed --
/// a block inside a method or a class body already inherits that scope's
/// own label, in the required file as anywhere else.
fn block_base(fx: &Fx, file: Option<&str>) -> String {
    let main = fx.an.compiler.hir.entry_file_name();
    if fx.frame_label == "<main>" && file.is_some() && file != main {
        return "<top (required)>".to_string();
    }
    fx.frame_label.clone()
}

/// The bare name an ISEQ label uses, from zeo's BACKTRACE label for the same
/// scope. Ruby qualifies a method in a backtrace (`Object#m`, `C.cm`) but
/// never in `RubyVM::InstructionSequence#label`, which reports `m` and `cm`.
/// A `<...>` scope (`<main>`, `<class:C>`, `<module:M>`) is already bare, and
/// the method name itself may hold neither `#` nor `.`, so the last one is
/// always the qualifier's.
fn iseq_base(label: &str) -> &str {
    match label.starts_with('<') {
        true => label,
        false => label.rsplit_once(['#', '.']).map_or(label, |(_, n)| n),
    }
}

fn block_label(base: &str, depth: usize) -> String {
    match depth {
        0 | 1 => format!("block in {base}"),
        n => format!("block ({n} levels) in {base}"),
    }
}

/// Which runtime-install form a method-body closure came from. A real
/// `def` forwards its own parameters for a bare `super`; a literal
/// `define_method` has no parameter list to forward, and ruby refuses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MethodBody {
    Def,
    /// A `def obj.x`. A `def` inside it lands where one beside it would.
    ObjectDef,
    DefineMethod,
}

fn build_closure(
    fx: &mut Fx,
    site: NodeId,
    params: &crate::hir::Params,
    body: &[NodeId],
    is_lambda: bool,
) -> CResult<(ir::StackSlot, Vec<String>)> {
    build_closure_with(
        fx,
        site,
        params,
        body,
        is_lambda,
        None,
        FrameName::Block,
        false,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "one closure-emission entry: the block's own shape plus the three facts only its writing site knows -- which method-body form it is, what frame ruby names it after, and whether an `*_eval` re-homes its self"
)]
fn build_closure_with(
    fx: &mut Fx,
    site: NodeId,
    params: &crate::hir::Params,
    body: &[NodeId],
    is_lambda: bool,
    method_body: Option<MethodBody>,
    frame: FrameName,
    rehomed: bool,
) -> CResult<(ir::StackSlot, Vec<String>)> {
    let names = captured_names(fx, site, params, body)?;
    let arity = super::params::proc_arity(params, is_lambda);
    // Bare `yield`/`block_given?` in the body targets the LEXICALLY
    // enclosing method's block, cloned into the env -- unless the closure
    // declares its own `&b`, which owns the channel.
    let bare_block_use = crate::analyze::scan_bare_block_use_body(&fx.an.compiler.hir, body)
        && params.block.is_none()
        && method_body.is_none();
    // A body that can reach a run-time `eval` needs the channel too: the
    // snippet's `yield`/`block_given?` mean the enclosing METHOD's block,
    // which the block re-publishes so an intervening Ruby method that can
    // eval cannot shadow it (`zeo_rt::eval::EvalHome`).
    let publishes_eval_home =
        crate::analyze::captures::body_contains_runtime_eval(&fx.an.compiler, body);
    let wants_lexical_blk = bare_block_use || publishes_eval_home;
    let lexical_blk = match (wants_lexical_blk, fx.blk_ptr, fx.eval_mode) {
        (false, _, _) => None,
        (true, Some(b), _) => Some(b),
        // A snippet's own level has no channel: the block a `yield`
        // written in one of its blocks means is the enclosing METHOD's,
        // published for the call (`zeo_rt::eval::EvalHome`).
        (true, None, Some(_)) => {
            let ss = fx.temp_slot();
            let p = fx.slot_addr(ss, 0);
            fx.call("zeo_rt_eval_home_block", &[p]);
            fx.owned_created += 1;
            ownership::pool_owned(fx, p, TagInfo::Unknown);
            Some(p)
        }
        (true, None, None) => None,
    };
    // A body with a `return` in it, or in a block inside it, captures the
    // method that ends. A lambda's end the lambda.
    let wants_home =
        !is_lambda && (publishes_eval_home || body_contains_return(&fx.an.compiler.hir, body));
    // The call this block is written at, entered here because nothing between
    // the proc and the call can raise; [`catch_break`] leaves it.
    let breaks = !is_lambda && body_contains_break(&fx.an.compiler.hir, body);
    if breaks {
        fx.call("zeo_rt_call_push", &[]);
        fx.entered_call = true;
    }
    // The frame label ruby gives this block. It is the SAME string
    // `define_block_fn` puts on the closure's backtrace frame, taken here as
    // well because `RubyVM::InstructionSequence#label` asks the Proc VALUE,
    // which carries only what its shape hands it.
    let frame_label = match &frame {
        FrameName::Method(name) => iseq_base(name).to_string(),
        FrameName::Block => {
            let here = fx.location(site).map(|(f, _)| f.to_string());
            let base = block_base(fx, here.as_deref());
            block_label(iseq_base(&base), fx.block_depth + 1)
        }
    };
    let f_id = define_block_fn(
        fx,
        site,
        params,
        body,
        &names,
        is_lambda,
        method_body,
        frame,
        rehomed,
    )?;
    let f_ref = fx.em.module.declare_func_in_func(f_id, fx.b.func);
    let ptr_ty = fx.em.ptr;
    let f_addr = fx.b.ins().func_addr(ptr_ty, f_ref);

    // The cell-pointer array the runtime copies (retaining each).
    let cells_slot = (!names.is_empty()).then(|| {
        fx.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            names.len() as u32 * 8,
            3,
        ))
    });
    for (i, name) in names.iter().enumerate() {
        let Some(&Local::Cell { ss, .. }) = fx.locals.get(name) else {
            unreachable!("checked in captured_names");
        };
        let ptr = fx.cell_ptr(ss);
        let dst = fx.slot_addr(cells_slot.expect("names non-empty"), (i * 8) as i32);
        fx.b.ins().store(MemFlagsData::trusted(), ptr, dst, 0);
    }
    let cells_ptr = match cells_slot {
        Some(ss) => fx.slot_addr(ss, 0),
        None => fx.b.ins().iconst(ptr_ty, 0),
    };
    let n_cells = fx.b.ins().iconst(ptr_ty, names.len() as i64);
    let self_ptr = fx.self_ptr.expect("self_ptr is set in the prologue");
    let null = fx.b.ins().iconst(ptr_ty, 0);
    let lex_blk = lexical_blk.unwrap_or(null);
    // PROC_LAMBDA = 1, PROC_HOME = 2, PROC_CALL = 4 (the runtime's bits).
    let flag_bits = u32::from(is_lambda) | (u32::from(wants_home) << 1) | (u32::from(breaks) << 2);
    // `Proc#parameters`, `#arity`, `#source_location`, the Ractor
    // outer-capture verdict: all compile-time constants, baked into ONE
    // `ProcShapeC` row in `zeo_proc_shapes` instead of being rebuilt and
    // handed over per creation.
    let entries = super::emit::param_entries(params, true);
    let (file, line) = fx
        .location(site)
        .map_or((String::new(), 0), |(f, l)| (f.to_string(), l));
    // `Proc#binding` -- the scope the proc was BUILT in, captured here
    // because the block's own locals do not exist until it runs. Only a
    // program that can ask pays: `uses_proc_binding` is what promoted this
    // scope's locals to cells, so without it there is nothing to capture and
    // `#binding` is left to raise CRuby's C-level-Proc `ArgumentError`.
    let binding_ptr = match fx.an.compiler.hir.uses_proc_binding() && fx.binding_names.is_some() {
        true => {
            let op = super::expr::binding_value(fx, site)?.expect("binding_names is Some");
            let p = ownership::borrow_ptr(fx, &op);
            ownership::pool_owned(fx, p, op.tag());
            p
        }
        false => null,
    };
    // `Ractor.new(&this_proc)` refuses exactly when CRuby's Proc-isolation
    // check does, and that verdict has to ride ON THE VALUE: a dynamic
    // proc's creation site and its `Ractor.new` site only meet at run time.
    // Outer = a shared cell from the enclosing scope, or a name this body
    // reads but never binds (an enclosing param/block-local); ruby reports
    // the alphabetically first. Self/ivar access is deliberately NOT
    // recorded -- ruby isolates such a proc fine, and its ivar reads fail
    // later, inside the ractor.
    let outer = outer_capture(fx, params, body);
    let shape_off = fx.em.proc_shapes_len;
    fx.em.proc_shapes.push(super::statics::ProcShapeSpec {
        offset: shape_off,
        arity,
        flags: flag_bits,
        line,
        file,
        outer,
        label: frame_label,
        params: entries,
    });
    fx.em.proc_shapes_len = shape_off
        + zeo_abi::abi::PROC_SHAPE_SIZE
        + fx.em.proc_shapes.last().expect("just pushed").params.len()
            * std::mem::size_of::<zeo_abi::abi::ParamC>();
    let shapes_gv = fx
        .em
        .module
        .declare_data_in_func(fx.em.proc_shapes_id, fx.b.func);
    let shapes_base = fx.b.ins().symbol_value(ptr_ty, shapes_gv);
    let shape_ptr = if shape_off == 0 {
        shapes_base
    } else {
        fx.b.ins().iadd_imm_u(shapes_base, shape_off as i64)
    };
    let proc_ss = fx.temp_slot();
    let proc_addr = fx.slot_addr(proc_ss, 0);
    fx.call(
        "zeo_rt_proc_new_shaped",
        &[
            f_addr,
            cells_ptr,
            n_cells,
            self_ptr,
            lex_blk,
            binding_ptr,
            shape_ptr,
            proc_addr,
        ],
    );
    // The proc is owned until a send/call consumes it (moved-in blk).
    fx.owned_created += 1;
    Ok((proc_ss, names))
}

/// The block body as a `BlockFn`: env cells become (unowned) cell locals,
/// params bind through `zeo_rt_bind_block_params` (ruby's lenient block
/// rules, full shape), `next` is the ok-exit, `break` arms the Break
/// signal, `redo` re-enters at the binding head.
#[expect(
    clippy::too_many_arguments,
    reason = "one closure-emission entry: the block's own shape, its capture list, and the two method-body distinctions each say something different"
)]
fn define_block_fn(
    fx: &mut Fx,
    site: NodeId,
    params: &crate::hir::Params,
    body: &[NodeId],
    captured: &[String],
    is_lambda: bool,
    method_body: Option<MethodBody>,
    frame: FrameName,
    rehomed: bool,
) -> CResult<cranelift_module::FuncId> {
    let params = params.clone();
    let body = body.to_vec();
    let layout = super::params::layout_of(&params)?;
    let auto_splat = !is_lambda && super::params::auto_splats(&params);
    // The block's OWN file, not the program's first. A block compiled out
    // of a spliced `require` that named the requiring file is not just
    // cosmetic: a library filters its own frames out of a backtrace by
    // PATH (minitest's is `%r{lib/minitest}`), so a frame wearing the test
    // file's name survives the filter and shows up in the report.
    let (line, file) = {
        let loc = fx.location(site);
        (
            loc.map_or(0, |(_, l)| l),
            loc.map(|(f, _)| f.to_string())
                .or_else(|| fx.an.compiler.hir.entry_file_name().map(str::to_string)),
        )
    };
    let (label, base, depth) = match frame {
        FrameName::Method(name) => (name.clone(), name, 0),
        FrameName::Block => {
            let depth = fx.block_depth + 1;
            let base = block_base(fx, file.as_deref());
            (block_label(&base, depth), base, depth)
        }
    };

    // A fresh function; the enclosing Fx lends its Emitter.
    let em = &mut *fx.em;
    let an = fx.an;
    let method_class = fx.method_class;
    let self_is_dynamic = fx.self_is_dynamic;
    // A NATIVE-BACKED owner has no compiled slot layout, so its ivars are
    // name-keyed -- and a block written in one of its methods reads the same
    // storage (`@items` inside `synchronize { }` answered nil).
    let dyn_ivars = fx.dyn_ivars;
    // A body written inside a run-time `eval` keeps the snippet's own
    // scope facts: the constants it reads resolve against the eval's cref
    // (`class_eval("def m = HOST_C")` reads the CLASS's constant), a `def`
    // it contains installs the way the eval's own would, and a bare name
    // that is one of the caller's locals is still that local.
    let (eval_cref, eval_mode, flip_flop_base, using_base) = (
        fx.eval_cref.clone(),
        fx.eval_mode,
        fx.flip_flop_base,
        fx.using_base,
    );
    // A `super` written inside a block targets the ENCLOSING method (ruby:
    // blocks have no `super` of their own), so the block fn carries that
    // method's identity -- its defining class, name and parameter list.
    let enclosing = (
        fx.defining_class,
        fx.method_name.clone(),
        fx.method_params.clone(),
        fx.self_is_class,
    );

    let desc_id = super::statics::define_param_desc(
        em,
        &super::params::ParamDescSpec {
            params: &params,
            name: "block",
            file: file.as_deref(),
            label: &label,
            line,
            end_line: line,
        },
    )?;

    let mut sig = em.module.make_signature();
    for _ in 0..6 {
        sig.params.push(AbiParam::new(em.ptr));
    }
    sig.returns.push(AbiParam::new(types::I32));
    let idx = em.next_fn_index();
    let f_id = em
        .module
        .declare_function(
            &format!("zeo_blk_{idx}"),
            cranelift_module::Linkage::Local,
            &sig,
        )
        .map_err(|e| CodegenError::internal(format!("declaring a block fn: {e}")))?;

    let mut func = ir::Function::with_name_signature(UserFuncName::user(2, idx), sig);
    let cfg = em.module.target_config();
    let mut fbc = FunctionBuilderContext::new();
    let b = FunctionBuilder::new(&mut func, &mut fbc);
    let mut bfx = Fx::new(em, an, b, |em, b| {
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let rodata_gv = em.module.declare_data_in_func(em.rodata_id, b.func);
        let syms_gv = em.module.declare_data_in_func(em.syms_id, b.func);
        let rodata = b.ins().symbol_value(em.ptr, rodata_gv);
        let syms = b.ins().symbol_value(em.ptr, syms_gv);
        (rodata, syms)
    });
    let entry = bfx.b.current_block().expect("entry is current");
    let ep: Vec<ir::Value> = bfx.b.block_params(entry).to_vec();
    let (env, self_p, argv, argc, blk, out) = (ep[0], ep[1], ep[2], ep[3], ep[4], ep[5]);
    bfx.self_ptr = Some(self_p);
    bfx.method_class = method_class;
    bfx.dyn_ivars = dyn_ivars;
    bfx.in_runtime_def = method_body.map_or(fx.in_runtime_def, |kind| kind == MethodBody::Def);
    bfx.in_object_def = fx.in_object_def || method_body == Some(MethodBody::ObjectDef);
    match method_body {
        // A RUNTIME-installed method is a scope of its own: its defining
        // class is minted at run time, so a `super` inside it reads the
        // frame stack, and a BARE one forwards ITS OWN parameters.
        Some(kind) => {
            bfx.method_params = Some(params.clone());
            bfx.runtime_method_body = true;
            bfx.define_method_body = kind == MethodBody::DefineMethod;
            bfx.self_is_dynamic = true;
        }
        None => {
            (
                bfx.defining_class,
                bfx.method_name,
                bfx.method_params,
                bfx.self_is_class,
            ) = enclosing;
        }
    }
    bfx.eval_cref = eval_cref;
    bfx.flip_flop_base = flip_flop_base;
    bfx.using_base = using_base;
    bfx.eval_mode = eval_mode;
    bfx.frame_label = base;
    bfx.block_depth = depth;
    // A re-homed block (`recv.instance_eval { }`) runs under a `self` only
    // the run time knows, and so does every block written inside one.
    bfx.self_is_dynamic =
        bfx.self_is_dynamic || rehomed || (method_body.is_none() && self_is_dynamic);
    // Bare `yield`/`block_given?` targets the env's lexical block (the
    // enclosing method's) -- unless this closure declares its own `&b`,
    // which owns the channel and takes the CALL-SITE block.
    // A method body's bare `yield` reaches the block the INSTALLED method
    // is called with -- this fn's own `blk` -- so it binds even without a
    // declared `&b`.
    bfx.blk_ptr = (params.block.is_some() || method_body.is_some()).then_some(blk);

    // Env cells -> unowned cell locals.
    let fl = MemFlagsData::trusted();
    let cells_off = std::mem::offset_of!(zeo_rt::capi::ProcEnv, cells) as i32;
    let ptr_ty = bfx.em.ptr;
    let cells_base = bfx.b.ins().load(ptr_ty, fl, env, cells_off);
    // A body that can reach a run-time `eval` inherits the channel for the
    // same reason a bare `yield` does -- and so that a block nested inside
    // it inherits one too.
    if params.block.is_none()
        && method_body.is_none()
        && (crate::analyze::scan_bare_block_use_body(&an.compiler.hir, &body)
            || crate::analyze::captures::body_contains_runtime_eval(&an.compiler, &body))
    {
        let lex_off = std::mem::offset_of!(zeo_rt::capi::ProcEnv, lexical_blk) as i32;
        let lex = bfx.b.ins().load(ptr_ty, fl, env, lex_off);
        bfx.blk_ptr = Some(lex);
    }
    for (i, name) in captured.iter().enumerate() {
        let cellp = bfx.b.ins().load(ptr_ty, fl, cells_base, (i * 8) as i32);
        let ss = bfx.new_cell_slot();
        let dst = bfx.slot_addr(ss, 0);
        bfx.b.ins().store(fl, cellp, dst, 0);
        bfx.locals
            .insert(name.clone(), Local::Cell { ss, owned: false });
    }

    // Storage for every name the block binds -- params (all kinds, `&b`
    // and destructured names included), body locals, block-locals -- as
    // owned cells when a NESTED block captures them, plain slots
    // otherwise. Created once, before the redo loop.
    // ...and as cells for every name a `binding` taken in the block would
    // report, which is the only storage a binding can share.
    let mut body_caps =
        captures::collect_escaping_captures(&an.compiler, &body, &params, method_class);
    // What a `binding` in this body sees: the block's OWN names first, then
    // the enclosing scope's -- CRuby's innermost-scope-first
    // `local_variables` order.
    bfx.binding_names =
        captures::binding_scope_names(&an.compiler, &body, &params, &mut body_caps, false).map(
            |own| {
                let mut names = (*own).clone();
                for n in fx.binding_names.iter().flat_map(|outer| outer.iter()) {
                    if !names.contains(n) && !crate::hir::is_implicit_param(n) {
                        names.push(n.clone());
                    }
                }
                std::rc::Rc::new(names)
            },
        );
    let body_captured = body_caps.locals;
    let mut names: Vec<String> = params.bound_names();
    {
        let mut locals = crate::analyze::local_storage::Locals::default();
        for &stmt in &body {
            crate::analyze::local_storage::collect_locals(&an.compiler, stmt, &mut locals);
        }
        for id in params.default_ids() {
            crate::analyze::local_storage::collect_locals(&an.compiler, id, &mut locals);
        }
        names.extend(locals.names().iter().cloned());
    }
    for name in names {
        if bfx.locals.contains_key(&name) {
            continue;
        }
        if body_captured.contains(&name) {
            let null = bfx.b.ins().iconst(ptr_ty, 0);
            let cellp = bfx.call_status("zeo_rt_cell_new", &[null]);
            let ss = bfx.new_cell_slot();
            let dst = bfx.slot_addr(ss, 0);
            bfx.b.ins().store(fl, cellp, dst, 0);
            bfx.locals.insert(name, Local::Cell { ss, owned: true });
        } else {
            let ss = bfx.new_value_slot();
            bfx.locals.insert(name, Local::Slot(ss));
        }
    }

    // Frame push and interrupt checkpoint fused into one call when a frame
    // exists -- this prologue runs per block CALL.
    if let Some(file) = &file {
        let off = bfx.em.intern_rodata(file.as_bytes());
        let label_off = bfx.em.intern_rodata(label.as_bytes());
        let file_ptr = bfx.rod(off);
        let file_len = bfx.b.ins().iconst(ptr_ty, file.len() as i64);
        let label_ptr = bfx.rod(label_off);
        let label_len = bfx.b.ins().iconst(ptr_ty, label.len() as i64);
        let line_v = bfx.b.ins().iconst(types::I32, i64::from(line));
        super::frames::emit_frame_enter(
            &mut bfx,
            &[file_ptr, file_len, label_ptr, label_len, line_v, line_v],
            None,
        );
    } else {
        bfx.check_ints();
    }
    // What a run-time `eval` written in this body reads for `yield` and
    // `block_given?`: a `def` body installed at run time owns its own
    // channel; every other block means the enclosing method's, which the
    // env carries. No `super` target rides along -- a block has no
    // parameter list to forward.
    let publishes_eval_home =
        crate::analyze::captures::body_contains_runtime_eval(&an.compiler, &body);
    if publishes_eval_home {
        let home_blk = match (method_body.is_some(), bfx.blk_ptr) {
            (true, Some(b)) => b,
            _ => {
                let lex_off = std::mem::offset_of!(zeo_rt::capi::ProcEnv, lexical_blk) as i32;
                bfx.b.ins().load(ptr_ty, fl, env, lex_off)
            }
        };
        let null = bfx.b.ins().iconst(ptr_ty, 0);
        let zero8 = bfx.b.ins().iconst(types::I8, 0);
        let zero32 = bfx.b.ins().iconst(types::I32, 0);
        bfx.call(
            "zeo_rt_eval_home_push",
            &[home_blk, null, zero8, null, zero32, zero32],
        );
    }
    // Where a `return` in the blocks inside this body lands: a lambda is an
    // activation of its own, as a method is; a block's are its own home's.
    let nested_return =
        publishes_eval_home || captures::body_contains_escaping_return(&an.compiler, &body);
    let catches_return =
        is_lambda && (nested_return || captures::body_contains_begin(&an.compiler, &body));
    let enters_home = catches_return || nested_return;
    if catches_return {
        bfx.call("zeo_rt_home_push", &[]);
    } else if enters_home {
        bfx.call("zeo_rt_home_enter", &[env]);
    }
    // The caller-cref half of the same publication: a string `*_eval`
    // written in this block resolves constants against the block's OWN
    // lexical chain, wherever the proc is eventually called from.
    let publishes_cref = publishes_eval_home && !super::boxes::cref_chain(&bfx).is_empty();
    if publishes_cref {
        super::boxes::emit_cref_push(&mut bfx);
    }

    // A required-only 0/1-name NON-LAMBDA block binds inline: ruby's
    // lenient rules reduce to "args[0], or nil when the yield brought
    // nothing" (a single required name never auto-splats), and a proc
    // raises no arity error -- so the runtime binder has nothing left to
    // decide. Everything else takes the full call below.
    let simple_bind = !is_lambda
        && params.required.len() <= 1
        && params.optional.is_empty()
        && params.rest.is_none()
        && !params.implicit_rest
        && params.post.is_empty()
        && params.keywords.is_empty()
        && params.keyword_rest.is_none()
        && !params.no_keywords
        && params.block.is_none()
        && params.destructures.is_empty();
    if simple_bind {
        if let Some(name) = params.required.first().cloned() {
            let has = bfx.b.ins().icmp_imm_u(IntCC::NotEqual, argc, 0);
            let take = bfx.b.create_block();
            let none = bfx.b.create_block();
            let join = bfx.b.create_block();
            bfx.b.ins().brif(has, take, &[], none, &[]);
            bfx.b.switch_to_block(take);
            super::params::settle_kwargs(bfx.em, &mut bfx.b, argv, 1);
            let op = Operand::Ptr {
                addr: argv,
                owned: false,
                tag: TagInfo::Unknown,
            };
            ownership::write_local(&mut bfx, &name, &op);
            bfx.b.ins().jump(join, &[]);
            bfx.b.switch_to_block(none);
            ownership::write_local(&mut bfx, &name, &Operand::Nil);
            bfx.b.ins().jump(join, &[]);
            bfx.b.switch_to_block(join);
        }
    } else {
        let n_slots = layout.n_slots;
        let slots_ss = (n_slots > 0).then(|| {
            bfx.b.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                n_slots as u32 * VALUE_SIZE,
                3,
            ))
        });
        let present_ss =
            bfx.b
                .create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let slots_ptr = match slots_ss {
            Some(ss) => bfx.slot_addr(ss, 0),
            None => bfx.b.ins().iconst(ptr_ty, 0),
        };
        let present_ptr = bfx.slot_addr(present_ss, 0);
        let desc_gv = bfx.em.module.declare_data_in_func(desc_id, bfx.b.func);
        let desc_ptr = bfx.b.ins().symbol_value(ptr_ty, desc_gv);
        // BLOCK_BIND_AUTO_SPLAT = 1, BLOCK_BIND_LAMBDA = 2 (the runtime's bits).
        let bind_flags = u8::from(auto_splat) | (u8::from(is_lambda) << 1);
        let flags_v = bfx.b.ins().iconst(types::I8, i64::from(bind_flags));
        let status = bfx.call_status(
            "zeo_rt_bind_block_params",
            &[desc_ptr, flags_v, argv, argc, slots_ptr, present_ptr],
        );
        bfx.fallible(status);
        for s in 0..n_slots {
            let ss = slots_ss.expect("n_slots > 0 when slots exist");
            let addr = bfx.slot_addr(ss, s as i32 * 24);
            bfx.owned_created += 1;
            ownership::pool_owned(&mut bfx, addr, TagInfo::Unknown);
        }
        let present = (n_slots > 0).then(|| bfx.b.ins().load(types::I64, fl, present_ptr, 0));

        // Copy the bound slots into their locals, in declared order; absent
        // optionals run their defaults (user code, frame already up).
        {
            let mut bound: std::collections::HashSet<String> = std::collections::HashSet::new();
            let mut s = 0usize;
            let slot_addr = |bfx: &mut Fx, s: usize| {
                bfx.slot_addr(slots_ss.expect("slots exist"), s as i32 * 24)
            };
            let always = |bfx: &mut Fx,
                          bound: &mut std::collections::HashSet<String>,
                          name: &str,
                          s: usize| {
                if !bound.insert(name.to_string()) {
                    return;
                }
                let addr = slot_addr(bfx, s);
                let op = Operand::Ptr {
                    addr,
                    owned: false,
                    tag: TagInfo::Unknown,
                };
                ownership::write_local(bfx, name, &op);
            };
            let optional = |bfx: &mut Fx,
                            bound: &mut std::collections::HashSet<String>,
                            name: &str,
                            default: NodeId,
                            s: usize|
             -> CResult<()> {
                let duplicate = !bound.insert(name.to_string());
                let p = present.expect("optionals imply slots");
                let bit = bfx.b.ins().band_imm_u(p, (1u64 << s) as i64);
                let got = bfx.b.ins().icmp_imm_u(IntCC::NotEqual, bit, 0);
                let given = bfx.b.create_block();
                let absent = bfx.b.create_block();
                let join = bfx.b.create_block();
                bfx.b.ins().brif(got, given, &[], absent, &[]);
                bfx.b.switch_to_block(given);
                if !duplicate {
                    let addr = slot_addr(bfx, s);
                    let op = Operand::Ptr {
                        addr,
                        owned: false,
                        tag: TagInfo::Unknown,
                    };
                    ownership::write_local(bfx, name, &op);
                }
                bfx.b.ins().jump(join, &[]);
                bfx.b.switch_to_block(absent);
                let op = super::expr::lower_expr(bfx, default)?;
                ownership::write_local(bfx, name, &op);
                bfx.b.ins().jump(join, &[]);
                bfx.b.switch_to_block(join);
                Ok(())
            };
            for name in &params.required {
                always(&mut bfx, &mut bound, name, s);
                s += 1;
            }
            for (name, default) in &params.optional {
                optional(&mut bfx, &mut bound, name, *default, s)?;
                s += 1;
            }
            if let Some(Some(name)) = &params.rest {
                always(&mut bfx, &mut bound, name, s);
                s += 1;
            } else if matches!(params.rest, Some(None)) {
                // anonymous `*`: no slot
            }
            for name in &params.post {
                always(&mut bfx, &mut bound, name, s);
                s += 1;
            }
            for kw in &params.keywords {
                match kw {
                    crate::hir::KeywordParam::Required(name) => {
                        always(&mut bfx, &mut bound, name, s)
                    }
                    crate::hir::KeywordParam::Optional(name, default) => {
                        optional(&mut bfx, &mut bound, name, *default, s)?;
                    }
                }
                s += 1;
            }
            if let Some(Some(name)) = &params.keyword_rest {
                always(&mut bfx, &mut bound, name, s);
                s += 1;
            }
            debug_assert_eq!(s, n_slots);
        }
    }
    // Destructured params replay as multi-assignments.
    for (read, group) in &params.destructures {
        let op = super::expr::lower_expr(&mut bfx, *read)?;
        let tag = op.tag();
        let ptr = ownership::borrow_ptr(&mut bfx, &op);
        if op.owned() {
            ownership::pool_owned(&mut bfx, ptr, tag);
        }
        super::multi::lower_multi_group(&mut bfx, *read, group, ptr)?;
    }
    // Block-locals (and implicit ones): fresh nil EVERY invocation --
    // and every `redo` iteration (they sit inside the loop). A CAPTURED
    // name is not one of them: inside a run-time `eval` prism marked a
    // name block-local only because it could not see the caller's
    // declaration, and nil-filling the shared cell would erase the value
    // the block was supposed to add to.
    for name in params
        .block_locals
        .iter()
        .chain(&params.implicit_block_locals)
    {
        if captured.contains(name) {
            continue;
        }
        ownership::write_local(&mut bfx, name, &Operand::Nil);
    }
    // `&b`: nil when the block was called blockless, else the call-site
    // block.
    if let Some(Some(bname)) = &params.block {
        ownership::write_local(&mut bfx, bname, &Operand::Nil);
        let got = bfx.b.ins().icmp_imm_u(IntCC::NotEqual, blk, 0);
        let yes = bfx.b.create_block();
        let join = bfx.b.create_block();
        bfx.b.ins().brif(got, yes, &[], join, &[]);
        bfx.b.switch_to_block(yes);
        let op = Operand::Ptr {
            addr: blk,
            owned: false,
            tag: TagInfo::Unknown,
        };
        ownership::write_local(&mut bfx, bname, &op);
        bfx.b.ins().jump(join, &[]);
        bfx.b.switch_to_block(join);
    }

    // `redo` re-enters the BODY, past every binding -- ruby does not
    // re-yield, so the parameters and block-locals keep the values the body
    // gave them (`|a; b|`'s `b` survives a redo too, probe-verified). A
    // label at the binding HEAD would re-bind both and discard whatever the
    // body had assigned.
    let redo_head = bfx.b.create_block();
    bfx.b.ins().jump(redo_head, &[]);
    bfx.b.switch_to_block(redo_head);
    bfx.block_redo = Some(redo_head);

    let ret_ok = bfx.b.create_block();
    bfx.block_next = Some((out, ret_ok));
    if is_lambda {
        // `return` inside a lambda terminates the LAMBDA call (a closure
        // boundary, like a method).
        bfx.ret = Some((super::operand::Dest::Mem(out), ret_ok));
    }
    super::stmt::lower_value_body_into(&mut bfx, &body, out)?;
    bfx.b.ins().jump(ret_ok, &[]);

    let has_frame = file.is_some();
    let epilogue = |bfx: &mut Fx, status: i64| {
        let local_slots: Vec<Local> = bfx.locals.values().copied().collect();
        for l in local_slots {
            match l {
                Local::Slot(ss) => {
                    let addr = bfx.slot_addr(ss, 0);
                    bfx.call("zeo_rt_release", &[addr]);
                }
                Local::Cell { owned: false, .. } | Local::Borrowed(_) | Local::Int(_) => {}
                Local::Cell { ss, owned: true } => {
                    let ptr = bfx.cell_ptr(ss);
                    bfx.call("zeo_rt_cell_release", &[ptr]);
                }
            }
        }
        // The call-site block was MOVED in (`call_block_fn` hands over its
        // reference), so this fn owns it -- exactly as a compiled method
        // body owns the blk its trampoline passes. `&b` took its own
        // retained copy; this releases ours. A null channel is skipped.
        let got = bfx.b.ins().icmp_imm_u(IntCC::NotEqual, blk, 0);
        let rel = bfx.b.create_block();
        let cont = bfx.b.create_block();
        bfx.b.ins().brif(got, rel, &[], cont, &[]);
        bfx.b.switch_to_block(rel);
        bfx.call("zeo_rt_release", &[blk]);
        bfx.b.ins().jump(cont, &[]);
        bfx.b.switch_to_block(cont);
        if has_frame {
            super::frames::emit_frame_pop(bfx);
        }
        if enters_home {
            bfx.call("zeo_rt_home_pop", &[]);
        }
        if publishes_eval_home {
            bfx.call("zeo_rt_eval_home_pop", &[]);
        }
        if publishes_cref {
            bfx.call("zeo_rt_cref_pop", &[]);
        }
        let code = bfx.b.ins().iconst(types::I32, status);
        bfx.b.ins().return_(&[code]);
    };
    bfx.b.switch_to_block(ret_ok);
    epilogue(&mut bfx, 0);
    let land = bfx.land;
    bfx.b.switch_to_block(land);
    if catches_return {
        // A `return` that a block inside the lambda, or an `ensure`, carried
        // here ends the lambda with its value.
        let normal = bfx.b.create_block();
        fold_return(&mut bfx, out, ret_ok, normal);
        bfx.b.switch_to_block(normal);
        epilogue(&mut bfx, 1);
    } else {
        epilogue(&mut bfx, 1);
    }

    bfx.drain_slot_inits();
    super::verify::check(&bfx, &label)?;
    let Fx { mut b, .. } = bfx;
    b.seal_all_blocks();
    b.finalize(cfg);
    em.record_clif(f_id, &label, &func);
    em.define(f_id, func, &label, false)?;
    Ok(f_id)
}

/// A dynamic send carrying a literal block: build the proc, pass it moved,
/// and catch a Break -- the Break value IS the send's value (see
/// [`catch_break`]).
/// [`block_send`] with the receiver ALREADY lowered -- what a `Foo.new
/// { .. }` needs, whose receiver is a Class immediate rather than a HIR
/// node.
pub(crate) fn block_send_op(
    fx: &mut Fx,
    site: NodeId,
    recv: Operand,
    name: &str,
    args: &[ArrayElem],
    block: NodeId,
) -> CResult<Operand> {
    send_with_block_ptr_ops(
        fx,
        site,
        Some(recv),
        name,
        args,
        BlockChannel::Literal(block),
        false,
    )
}

/// The block a call site opens, held UNBUILT until the call is ready.
///
/// A literal block's proc is MOVED to the callee, so nothing between the
/// proc's creation and the call may raise. An unwind in that window leaks
/// the proc: the frame epilogue cannot release the slot, because on every
/// other path the callee has already taken the value out of it. Keeping
/// the block unbuilt until the receiver and the arguments are lowered is
/// what keeps the window empty -- and it is ruby's own order, which makes
/// the block last.
#[derive(Clone, Copy)]
pub(crate) enum BlockChannel {
    /// The site writes no block.
    None,
    /// `{ .. }` / `do .. end`.
    Literal(NodeId),
    /// A pointer built elsewhere -- a `&expr` conversion, or a forwarded
    /// block. Whoever built it books the move.
    Ready(ir::Value),
}

impl BlockChannel {
    /// Whether the callee is handed a block at all. A `&expr` that
    /// converts to nil still opens the channel: the send needs the
    /// `break` landing either way.
    pub(crate) fn is_open(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Build the proc, last. The answer is the callee's `blk` argument --
    /// a null pointer when the site writes no block.
    pub(crate) fn open(self, fx: &mut Fx, site: NodeId) -> CResult<ir::Value> {
        match self {
            Self::None => Ok(fx.b.ins().iconst(fx.em.ptr, 0)),
            Self::Literal(block) => literal_block_ptr(fx, site, block),
            Self::Ready(ptr) => Ok(ptr),
        }
    }
}

/// The block channel a literal `{ .. }`/`do .. end` opens: the proc is
/// built here and MOVED to the callee, error path included.
pub(crate) fn literal_block_ptr(fx: &mut Fx, site: NodeId, block: NodeId) -> CResult<ir::Value> {
    literal_block_ptr_rehomed(fx, site, block, false)
}

/// [`literal_block_ptr`] for a site that rebinds the block's `self` --
/// see [`build_proc_rehomed`].
pub(crate) fn literal_block_ptr_rehomed(
    fx: &mut Fx,
    site: NodeId,
    block: NodeId,
    site_rehomes: bool,
) -> CResult<ir::Value> {
    let (proc_ss, _names) = build_proc_rehomed(fx, site, block, site_rehomes)?;
    let blk_ptr = fx.slot_addr(proc_ss, 0);
    fx.owned_consumed += 1;
    Ok(blk_ptr)
}

/// The block channel a `&expr` argument opens: `nil` is "no block" (a
/// null blk), anything else converts through `to_proc` and moves to the
/// callee.
pub(crate) fn block_arg_ptr(fx: &mut Fx, block_arg: NodeId) -> CResult<ir::Value> {
    if let Some(proc) = super::refine::symbol_proc(fx, block_arg) {
        fx.owned_created += 1;
        fx.owned_consumed += 1; // moved to the callee
        return Ok(proc);
    }
    let op = super::expr::lower_expr(fx, block_arg)?;
    let vp = ownership::borrow_ptr(fx, &op);
    if op.owned() {
        ownership::pool_owned(fx, vp, op.tag());
    }
    let conv_ss = fx.temp_slot();
    let conv = fx.slot_addr(conv_ss, 0);
    let status = fx.call_status("zeo_rt_block_arg_to_proc", &[vp, conv]);
    fx.fallible(status);
    let fl = MemFlagsData::trusted();
    let tag =
        fx.b.ins()
            .load(types::I8, fl, conv, zeo_abi::abi::TAG_OFFSET as i32);
    let is_nil = fx.b.ins().icmp_imm_u(IntCC::Equal, tag, 0);
    let null = fx.b.ins().iconst(fx.em.ptr, 0);
    let blk_ptr = fx.b.ins().select(is_nil, null, conv);
    fx.owned_created += 1;
    fx.owned_consumed += 1; // moved to the callee, or an immediate nil
    Ok(blk_ptr)
}

pub(crate) fn block_send(
    fx: &mut Fx,
    site: NodeId,
    recv: Option<NodeId>,
    name: &str,
    args: &[ArrayElem],
    block: NodeId,
) -> CResult<Operand> {
    send_with_block_ptr(fx, site, recv, name, args, BlockChannel::Literal(block))
}

/// A call site's `&expr` block argument: convert (Proc through, Symbol to
/// proc, nil to "no block", `to_proc` duck-typing), then the same
/// block-passing send. The converted value moves to the callee when it is
/// a Proc; a nil conversion is an immediate and needs nothing.
pub(crate) fn block_arg_send(
    fx: &mut Fx,
    site: NodeId,
    recv: Option<NodeId>,
    name: &str,
    args: &[ArrayElem],
    block_arg: NodeId,
) -> CResult<Operand> {
    // The receiver evaluates FIRST (ruby's order), then the block arg.
    let bypass = super::expr::bypasses_visibility(fx, recv);
    let recv_op = match recv {
        Some(r) => Some(super::expr::lower_expr(fx, r)?),
        None => None,
    };
    let blk_ptr = block_arg_ptr(fx, block_arg)?;
    send_with_block_ptr_ops(
        fx,
        site,
        recv_op,
        name,
        args,
        BlockChannel::Ready(blk_ptr),
        bypass,
    )
}

/// [`block_send`]'s tail with the receiver already lowered.
fn send_with_block_ptr(
    fx: &mut Fx,
    site: NodeId,
    recv: Option<NodeId>,
    name: &str,
    args: &[ArrayElem],
    blk: BlockChannel,
) -> CResult<Operand> {
    let bypass = super::expr::bypasses_visibility(fx, recv);
    let recv_op = match recv {
        Some(r) => Some(super::expr::lower_expr(fx, r)?),
        None => None,
    };
    send_with_block_ptr_ops(fx, site, recv_op, name, args, blk, bypass)
}

pub(crate) fn send_with_block_ptr_ops(
    fx: &mut Fx,
    site: NodeId,
    recv: Option<Operand>,
    name: &str,
    args: &[ArrayElem],
    blk: BlockChannel,
    bypass: bool,
) -> CResult<Operand> {
    let recv_ptr = match recv {
        Some(recv_op) => {
            let p = ownership::borrow_ptr(fx, &recv_op);
            if recv_op.owned() {
                ownership::pool_owned(fx, p, recv_op.tag());
            }
            (p, true)
        }
        None => (fx.self_ptr.expect("self_ptr is set in the prologue"), false),
    };
    // A splatted list builds its Array in the runtime, so it takes the
    // args entry with the block on the same channel.
    if args.iter().any(|a| matches!(a, ArrayElem::Splat(_))) {
        let recv = recv_ptr.1.then_some(Operand::Ptr {
            addr: recv_ptr.0,
            owned: false,
            tag: TagInfo::Unknown,
        });
        return super::call::splat_send(
            fx,
            site,
            super::call::Recv::maybe(recv, bypass),
            name,
            args,
            &[],
            blk,
        );
    }
    let argv_ptr = super::call::build_argv(fx, site, args)?;
    let blk_ptr = blk.open(fx, site)?;
    let sym = fx.sym_id(name);
    let zero_box = fx.box_v();
    let argc_v = fx.b.ins().iconst(fx.em.ptr, args.len() as i64);
    let ss = fx.temp_slot();
    let out = fx.slot_addr(ss, 0);
    // Same caching rule as a blockless send (see `call::static_caller`):
    // the site's caller class is a per-site constant, so a body whose
    // `self` only the run time knows keeps the uncached entry. An implicit
    // receiver caches under FCALL.
    let explicit = recv_ptr.1;
    let cacheable = if explicit {
        super::call::static_caller(fx, bypass)
    } else {
        Some(super::call::FCALL)
    };
    let status = match cacheable {
        Some(caller) => {
            let cache = fx.callsite_ptr(caller);
            fx.call(
                "zeo_rt_send_value_cached",
                &[
                    cache, zero_box, recv_ptr.0, sym, argv_ptr, argc_v, blk_ptr, out,
                ],
            )
        }
        None => {
            // A dynamic caller still gets the receiver-keyed cache with
            // the split vet -- `dynamic_send_argv`'s (None, None) arm.
            let cache = fx.dyn_site_ptr();
            let caller = super::call::caller_class(fx, bypass);
            fx.call(
                "zeo_rt_send_value_dyn_cached",
                &[
                    cache, zero_box, recv_ptr.0, sym, argv_ptr, argc_v, blk_ptr, caller, out,
                ],
            )
        }
    }
    .expect("send returns a status");
    catch_break(fx, status, out);
    fx.owned_created += 1;
    Ok(Operand::Slot {
        ss,
        owned: true,
        tag: TagInfo::Unknown,
    })
}

/// The landing of a send that was given a block: a `break` in the block ends
/// the send with its value, and everything else propagates. Only a literal
/// block with a `break` in it entered the call.
pub(crate) fn catch_break(fx: &mut Fx, status: ir::Value, out: ir::Value) {
    if !std::mem::take(&mut fx.entered_call) {
        fx.fallible(status);
        return;
    }
    let done = fx.b.create_block();
    let returned = fx.b.create_block();
    let signalled = fx.b.create_block();
    fx.b.ins().brif(status, signalled, &[], returned, &[]);
    fx.b.switch_to_block(signalled);
    let broke = fx.call_status("zeo_rt_call_land", &[out]);
    fx.b.ins().brif(broke, done, &[], fx.land, &[]);
    fx.b.switch_to_block(returned);
    fx.call("zeo_rt_home_pop", &[]);
    fx.b.ins().jump(done, &[]);
    fx.b.switch_to_block(done);
}

/// The catch of an activation that entered a home of its own: a
/// `Signal::Return` aimed at it -- asked before the home pops -- becomes its
/// value and goes to `ret_ok`; anything else goes to `normal`.
pub(super) fn fold_return(fx: &mut Fx, out: ir::Value, ret_ok: ir::Block, normal: ir::Block) {
    let kind = fx.call_status("zeo_rt_signal_kind", &[]);
    let is_ret =
        fx.b.ins()
            .icmp_imm_u(IntCC::Equal, kind, i64::from(SignalKind::Return as u8));
    let ask = fx.b.create_block();
    fx.b.ins().brif(is_ret, ask, &[], normal, &[]);
    fx.b.switch_to_block(ask);
    let mine = fx.call_status("zeo_rt_return_targets_here", &[]);
    let fold = fx.b.create_block();
    fx.b.ins().brif(mine, fold, &[], normal, &[]);
    fx.b.switch_to_block(fold);
    fx.call("zeo_rt_signal_take", &[out]);
    fx.b.ins().jump(ret_ok, &[]);
}

/// The name a `Ractor.new` isolation check reports for this block, or the
/// empty string when it isolates cleanly. See the call site's note.
fn outer_capture(fx: &Fx, params: &crate::hir::Params, body: &[NodeId]) -> String {
    let caps = captures::block_captures(&fx.an.compiler, params, body, fx.method_class);
    let mut names: Vec<&String> = caps
        .locals
        .iter()
        .filter(|n| {
            matches!(fx.locals.get(n.as_str()), Some(Local::Cell { .. }))
                || !caps.assigned.contains(n.as_str())
        })
        .collect();
    names.sort();
    names.first().map_or_else(String::new, |n| (*n).clone())
}
