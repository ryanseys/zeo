//! `using M`, wherever it is written.
//!
//! A `using` of a named module straight in a file, class or module body is
//! decided at compile time: [`HirNode::Using`], whose covered calls carry the
//! refinements themselves. Every other `using` is the private method call ruby
//! makes, and what it activates is known only once it has run. Both kinds leave
//! a [`UsingSite`] behind, so `analyze::usings` can give a call the slots its
//! activation fills.

use ruby_prism::{Node, ParseResult};

use super::{constant_path_name, lower_class_body};
use crate::hir::{ArrayElem, FileId, Hir, HirNode, NodeId};
use crate::lower::{PResult, lower_node, span_of};

/// Where one `using` is written, and how far it reaches.
#[derive(Clone, Copy)]
pub(crate) struct UsingSite {
    pub node: NodeId,
    pub file: FileId,
    /// Just past the `using` itself: its own argument is not covered.
    pub start: u32,
    /// The end of what it covers when `self` is a module: the block that
    /// module evaluates, or the enclosing class body.
    pub module_end: u32,
    /// The end of what it covers when `self` is `main`: always the file's.
    /// `None` inside a class body, where `self` is never `main`.
    pub main_end: Option<u32>,
}

/// The nodes enclosing one `using`, as far as its scope depends on them.
struct Position {
    /// Written straight in a file, class or module body, or in an `if` there.
    in_body: bool,
    /// Inside an `if` of that body.
    guarded: bool,
    module_end: u32,
    main_end: Option<u32>,
}

/// The methods that evaluate their block with a new `self`, and so give a
/// `using` in it a scope of its own.
fn evaluates_its_block(name: &[u8]) -> bool {
    matches!(
        name,
        b"new"
            | b"class_eval"
            | b"class_exec"
            | b"module_eval"
            | b"module_exec"
            | b"instance_eval"
            | b"instance_exec"
    )
}

fn position_of(result: &ParseResult, using: &Node<'_>) -> Position {
    struct Ancestors<'pr> {
        at: (usize, usize),
        stack: Vec<Node<'pr>>,
        found: Vec<Node<'pr>>,
    }
    impl<'pr> ruby_prism::Visit<'pr> for Ancestors<'pr> {
        fn visit_branch_node_enter(&mut self, node: Node<'pr>) {
            let loc = node.location();
            if self.found.is_empty()
                && (loc.start_offset(), loc.end_offset()) == self.at
                && node.as_call_node().is_some()
            {
                self.found = std::mem::take(&mut self.stack);
            }
            self.stack.push(node);
        }
        fn visit_branch_node_leave(&mut self) {
            self.stack.pop();
        }
    }
    let loc = using.location();
    let mut walk = Ancestors {
        at: (loc.start_offset(), loc.end_offset()),
        stack: Vec::new(),
        found: Vec::new(),
    };
    ruby_prism::Visit::visit(&mut walk, &result.node());

    let (mut in_body, mut guarded) = (true, false);
    let (mut inner_block, mut eval_block, mut class_end) = (None, None, None);
    let mut above = walk.found.iter().rev().peekable();
    // Whether the node just below the one looked at is a statement list: an
    // `if` guards its branches, while a `using` in its condition is a value.
    let mut from_list = false;
    while let Some(node) = above.next() {
        let end = node.location().end_offset() as u32;
        if node.as_class_node().is_some()
            || node.as_module_node().is_some()
            || node.as_singleton_class_node().is_some()
        {
            class_end = Some(end);
            break;
        }
        if node.as_if_node().is_some() || node.as_unless_node().is_some() {
            guarded = true;
            in_body &= from_list;
        } else if node.as_block_node().is_some() || node.as_lambda_node().is_some() {
            in_body = false;
            inner_block.get_or_insert(end);
            if eval_block.is_none()
                && above
                    .peek()
                    .and_then(|n| n.as_call_node())
                    .is_some_and(|c| evaluates_its_block(c.name().as_slice()))
            {
                eval_block = Some(end);
            }
        } else if node.as_statements_node().is_none()
            && node.as_else_node().is_none()
            && node.as_program_node().is_none()
        {
            in_body = false;
        }
        from_list = node.as_statements_node().is_some() || node.as_else_node().is_some();
    }
    Position {
        in_body,
        guarded,
        module_end: eval_block.or(class_end).or(inner_block).unwrap_or(u32::MAX),
        main_end: class_end.is_none().then_some(u32::MAX),
    }
}

/// `using M` in any position: `Some(nodes)` once the shape matched -- no
/// receiver, one plain argument, no block. Anything else answers `None` and
/// stays whatever call it is.
pub(crate) fn lower_using(
    result: &ParseResult,
    hir: &mut Hir,
    node: &Node<'_>,
    name: &str,
    call: &ruby_prism::CallNode<'_>,
) -> PResult<Option<Vec<NodeId>>> {
    // A `using` inside a `def` activates nothing: ruby raises "main.using
    // is permitted only at toplevel" when the method runs. So it stays the
    // ordinary receiverless send, which the runtime's own `Module#using`
    // answers with exactly that.
    if name != "using"
        || call.receiver().is_some()
        || call.block().is_some()
        || hir.is_in_def_body()
    {
        return Ok(None);
    }
    let arg_list: Vec<_> = call
        .arguments()
        .map(|a| a.arguments().iter().collect())
        .unwrap_or_default();
    let [arg] = arg_list.as_slice() else {
        return Ok(None);
    };
    if arg.as_splat_node().is_some()
        || arg.as_keyword_hash_node().is_some()
        || arg.as_forwarding_arguments_node().is_some()
    {
        return Ok(None);
    }
    let span = span_of(hir, node);
    let at = position_of(result, node);
    let push = |hir: &mut Hir, node: HirNode| {
        hir.push_span(span);
        let id = hir.push(node);
        hir.pop_span();
        id
    };
    let mut before = None;
    let using = if at.in_body
        && let Ok(module) = constant_path_name(arg)
    {
        push(hir, HirNode::Using(module))
    } else if at.in_body
        && !at.guarded
        && let Some(block) = module_new_block(arg)
    {
        // `using Module.new { refine C do ... end }` -- irb's shape. The
        // anonymous module becomes an ordinary compile-time module under an
        // unwritable `#using:`-prefixed name (the refinement-holder
        // convention: claims no constant, `Module#name` stays nil), so the
        // compile-time activation applies unchanged.
        let anon = format!("#using:{}", span.start);
        let body = lower_class_body(result, hir, block.body(), None, Some(&anon))?;
        before = Some(push(
            hir,
            HirNode::ClassDef {
                name: anon.clone(),
                superclass: None,
                body,
                is_module: true,
            },
        ));
        push(hir, HirNode::Using(anon))
    } else {
        let module = lower_node(result, hir, arg)?;
        push(hir, using_send(module))
    };
    if let Some(span) = span.known() {
        hir.using_sites.push(UsingSite {
            node: using,
            file: span.file,
            start: span.end,
            module_end: at.module_end,
            main_end: at.main_end,
        });
    }
    Ok(Some(before.into_iter().chain([using]).collect()))
}

/// The block of a literal `Module.new { ... }`.
fn module_new_block<'pr>(arg: &Node<'pr>) -> Option<ruby_prism::BlockNode<'pr>> {
    let call = arg.as_call_node()?;
    let receiver = call.receiver()?.as_constant_read_node()?;
    if call.name().as_slice() != b"new" || receiver.name().as_slice() != b"Module" {
        return None;
    }
    call.block()?.as_block_node()
}

fn using_send(module: NodeId) -> HirNode {
    HirNode::Call {
        receiver: None,
        name: "using".to_string(),
        args: vec![ArrayElem::Single(module)],
        kwargs: Vec::new(),
        block: None,
        block_arg: None,
        safe: false,
    }
}

/// Turn a [`HirNode::Using`] into the call ruby makes, for a place where only
/// the run time can tell whether it activates anything, or what.
pub(crate) fn send_using_at_run_time(hir: &mut Hir, using: NodeId) {
    let HirNode::Using(module) = &hir[using] else {
        return;
    };
    let module = HirNode::ClassRef(module.clone());
    hir.push_span(hir.span(using).unwrap_or(crate::hir::Span::SYNTH));
    let module = hir.push(module);
    hir.pop_span();
    hir[using] = using_send(module);
}
