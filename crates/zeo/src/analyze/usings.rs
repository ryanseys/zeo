//! `using` calls the run time decides, and the slots they fill.
//!
//! A compile-time `using` rewrites the calls it covers and runs nothing. A
//! `using` in a block, in an `if` nothing here can decide, or of a module the
//! program builds as it runs is a real call instead: it fills an ACTIVATION
//! SLOT when it runs, and the calls it covers read the slot. Where both kinds
//! meet in one file, the compile-time ones take slots too, filled before the
//! first statement, so that one covered call has one ordered list to ask.

use crate::compiler::{ClassId, Compiler, EvalActivation, FSet, UsingSlots};
use crate::hir::{ArrayElem, Hir, HirNode, NodeId, Span, StrPart};
use crate::lower::defs::send_using_at_run_time;

/// Turn every `using` inside an undecided `if` into the call it is.
pub(super) fn send_guarded_usings(compiler: &mut Compiler, stmt: NodeId) {
    match &compiler.hir[stmt] {
        HirNode::Using(_) => send_using_at_run_time(&mut compiler.hir, stmt),
        HirNode::If {
            then_body,
            else_body,
            ..
        } => {
            for s in [then_body.clone(), else_body.clone()].concat() {
                send_guarded_usings(compiler, s);
            }
        }
        HirNode::Seq(parts) => {
            for s in parts.clone() {
                send_guarded_usings(compiler, s);
            }
        }
        _ => {}
    }
}

/// Every `refine` that is a real call, and where it is written.
fn run_time_refines(hir: &Hir) -> Vec<(NodeId, Span)> {
    hir.iter_with_ids()
        .filter(|(_, node)| {
            matches!(node, HirNode::Call { receiver: None, name, block, block_arg, .. }
                if name == "refine" && (block.is_some() || block_arg.is_some()))
        })
        .filter_map(|(id, _)| Some((id, hir.span(id)?.known()?)))
        .collect()
}

/// Whether the body of `module` calls `refine` as it runs, so that only the run
/// time knows its refinements.
pub(super) fn refines_at_run_time(compiler: &mut Compiler, module: ClassId) -> bool {
    let hir = &compiler.hir;
    let calls = compiler
        .run_time_refines
        .get_or_insert_with(|| run_time_refines(hir));
    !calls.is_empty()
        && compiler
            .class_body_sites
            .iter()
            .filter(|site| site.class == module)
            .filter_map(|site| hir.span(site.def_node?)?.known())
            .any(|body| {
                calls
                    .iter()
                    .any(|(_, c)| c.file == body.file && body.start <= c.start && c.end <= body.end)
            })
}

/// Give every run-time `using` its slots, in source order.
pub(super) fn resolve(compiler: &mut Compiler) {
    let sites = std::mem::take(&mut compiler.hir.using_sites);
    let mut dynamic = FSet::default();
    for site in &sites {
        if !matches!(compiler.hir[site.node], HirNode::Call { .. }) {
            continue;
        }
        dynamic.insert(site.file);
        let ends = [Some(site.module_end), site.main_end];
        // One scope for either `self` needs one slot.
        let one = ends[1] == ends[0];
        for (end, main) in ends.into_iter().zip([false, true]) {
            if let Some(end) = end
                && !(main && one)
            {
                compiler.eval_activations.push(EvalActivation {
                    marker: site.node,
                    file: site.file,
                    start: site.start,
                    end,
                    main,
                    module: None,
                });
            }
        }
    }
    // A refinement is active in the block that writes it. A package has no
    // slots: its own `using` of such a module is refused already.
    if compiler.hir.pkg_build.is_none() {
        for (node, span) in run_time_refines(&compiler.hir) {
            let HirNode::Call { block: Some(_), .. } = &compiler.hir[node] else {
                continue;
            };
            dynamic.insert(span.file);
            compiler.eval_activations.push(EvalActivation {
                marker: node,
                file: span.file,
                // Past the call itself, whose method is `Module`'s.
                start: span.start + 1,
                end: span.end,
                main: false,
                module: None,
            });
        }
    }
    if dynamic.is_empty() {
        return;
    }
    for a in &compiler.activations {
        // A snippet's own `using` always runs, and has its slot already.
        if !compiler.hir.mode.is_eval() && dynamic.contains(&a.file) {
            compiler.eval_activations.push(EvalActivation {
                marker: a.marker,
                file: a.file,
                start: a.start,
                end: a.end,
                main: false,
                module: Some(a.module),
            });
        }
    }
    compiler
        .eval_activations
        .sort_by_key(|a| (a.file.0, a.start));
    for (i, a) in compiler.eval_activations.iter().enumerate() {
        if a.module.is_none() {
            let slots = compiler.using_slots.entry(a.marker).or_insert(UsingSlots {
                module: i as u32,
                main: i as u32,
            });
            // Pushed after the module's, and the sort is stable.
            if a.main {
                slots.main = i as u32;
            }
        }
    }
    if !compiler.hir.mode.is_eval() {
        compiler.refinable_names = refinable_names(compiler);
    }
}

/// Every name this program can give a refined method, or `None` when it
/// computes one. A `using` the run time decides covers the rest of its file,
/// and this is what keeps the other calls in it as fast as they were.
fn refinable_names(compiler: &Compiler) -> Option<FSet<String>> {
    let literal = |arg: &ArrayElem| match arg {
        ArrayElem::Single(id) => match &compiler.hir[*id] {
            HirNode::SymbolLit(s) => Some(s.clone()),
            HirNode::StringLit(parts) => match parts.as_slice() {
                [StrPart::Lit(s)] => Some(s.clone()),
                _ => None,
            },
            _ => None,
        },
        ArrayElem::Splat(_) => None,
    };
    let mut names = FSet::default();
    for node in compiler.hir.iter() {
        match node {
            HirNode::DefMethod { name, .. } => {
                names.insert(name.clone());
            }
            HirNode::AliasMethod { new_name, .. } => {
                names.insert(new_name.clone());
            }
            HirNode::Call {
                name, args, block, ..
            } => match name.as_str() {
                "define_method" | "alias_method" => {
                    names.insert(literal(args.first()?)?);
                }
                "attr" | "attr_reader" | "attr_writer" | "attr_accessor" => {
                    for a in args {
                        let n = literal(a)?;
                        names.insert(format!("{n}="));
                        names.insert(n);
                    }
                }
                "eval" | "class_eval" | "module_eval" | "instance_eval"
                    if block.is_none() && !args.is_empty() =>
                {
                    return None;
                }
                // A file the run time loads can refine anything.
                "require" | "require_relative" | "load" if !args.is_empty() => return None,
                _ => {}
            },
            _ => {}
        }
    }
    Some(names)
}
