//! Runtime-class machinery: expressibility tests, synthesized
//! Struct/module classes, and the lowering of `Class.new`-minted classes,
//! reopens, and their bodies.

use super::*;

/// Whether the program ASSIGNS this constant a value anywhere already lowered
/// (`B = Box.new`, `Foo = Class.new`) -- which makes it a value-holding
/// constant rather than the name of a compile-time class. "Already lowered" is
/// the point: the assignment is lowered before any later statement that reads
/// it, which is the same "defined earlier in the file" rule
/// `Compiler::resolve_class` applies, and `Hir::const_write_values_in_scope`
/// is maintained as writes are pushed so it keeps that property.
///
/// Asked FROM THE CREF BEING LOWERED, so a same-named constant in an unrelated
/// namespace does not answer -- see `Hir::const_writes`.
pub(crate) fn const_is_assigned(hir: &Hir, name: &str) -> bool {
    !hir.const_write_values_in_scope(name).is_empty()
}

/// Whether a bare `class Name ... end` (no superclass clause) REOPENS a
/// constant holding a class minted at run time (`Name = Data.define(:x)`,
/// `Struct.new`, `Class.new`) -- the shapes that lower to `Name.class_eval {
/// body }` rather than to a fresh static class. A value constant (`C = 7`)
/// does not qualify, and a `class`-defined `Name` in the same scope keeps the
/// static path.
///
/// A bare name asks the CURRENT cref only. That is ruby's `class` statement:
/// it looks the name up in the cref's own constant table and mints there on a
/// miss, so a same-named class or Data constant in an ENCLOSING scope is
/// invisible to it. Asking the lexical chain instead sent `class Program`
/// inside `Sow::GL::Op` -- where `Program = Data.define(:vertex)` sits -- to
/// the static path because an unrelated `Sow::Program` was `class`-defined
/// two scopes out. A qualified `class A::B` keeps the lexical walk: its tables
/// key by spelling, and what `A` names is not this statement's question.
pub(crate) fn reopens_a_runtime_class(hir: &Hir, name: &str) -> bool {
    if !crate::constpath::ConstPath::parse(name).is_bare() {
        return const_holds_runtime_class(hir, name) && !const_is_class_def(hir, name);
    }
    !hir.class_defined_here(name)
        && hir
            .const_write_values_here(name)
            .iter()
            .any(|&v| value_mints_runtime_class(hir, v))
}

/// A direct local-variable write in a class body -- the one statement the
/// runtime forms cannot express at all, rather than merely having to re-spell.
/// A class body opens its OWN scope, while the block the runtime form becomes
/// closes over the enclosing one, so `y = 1` here would assign the caller's
/// `y`. Everything else (`include`, a visibility directive, `alias`, a nested
/// class) has a runtime spelling -- see `transform_runtime_class_body`.
fn writes_a_local(stmt: &Node<'_>) -> bool {
    stmt.as_local_variable_write_node().is_some()
        || stmt.as_local_variable_operator_write_node().is_some()
        || stmt.as_local_variable_and_write_node().is_some()
        || stmt.as_local_variable_or_write_node().is_some()
        || stmt.as_multi_write_node().is_some()
}

/// [`writes_a_local`] over a whole class body.
pub(crate) fn runtime_class_body_keeps_its_scope(body: Option<Node<'_>>) -> bool {
    let stmts: Vec<Node<'_>> = match body {
        None => return true,
        Some(n) => match n.as_statements_node() {
            Some(s) => s.body().iter().collect(),
            None => vec![n],
        },
    };
    !stmts.iter().any(writes_a_local)
}

/// Whether a constant of this name is assigned a value that MINTS a class at
/// RUNTIME (`Data.define`, `Struct.new`, `Class.new`) -- the only shapes a bare
/// `class Name ... end` should REOPEN (via `class_eval`) rather than define
/// fresh. Stricter than [`const_is_assigned`]: an ordinary value constant
/// (`C = 7`) is ignored, so a same-named constant in an UNRELATED lexical scope
/// (a bare `C = 7` inside `module B`, which lowers to a scope-less `ConstWrite`)
/// does not misroute a fresh nested `class C` onto the runtime-reopen path.
pub(crate) fn const_holds_runtime_class(hir: &Hir, name: &str) -> bool {
    hir.const_write_values_in_scope(name)
        .iter()
        .any(|&v| value_mints_runtime_class(hir, v))
}

/// Whether a bare superclass name is one some `const_set` may have put on the
/// enclosing class before this definition runs: `class Parser; def
/// self.inherited(sub) = sub.const_set(:Node, Class.new(Node))`, and then
/// `class Json < Parser; class Text < Node`. A class written in this very
/// scope is the nearer answer and stays static.
pub(crate) fn superclass_is_const_set(hir: &Hir, name: &str) -> bool {
    crate::constpath::ConstPath::parse(name).is_bare()
        && hir.const_set_names.contains(name)
        && !hir.class_defined_here(name)
}

/// The classes `begin` defines in its body and again, under a different
/// parent, in one of its `rescue` clauses:
///
/// ```ruby
/// begin
///   class Fixed < Test::Unit::AssertionFailedError; end
/// rescue
///   class Fixed < StandardError; end
/// end
/// ```
///
/// Which parent the class gets depends on whether the first one's file has
/// been loaded when this runs. A class compiled ahead of time has one parent,
/// so both definitions are built when they run.
pub(crate) fn rival_parents(begin: &ruby_prism::BeginNode<'_>) -> Vec<String> {
    fn classes<'pr>(
        stmts: Option<ruby_prism::StatementsNode<'pr>>,
    ) -> impl Iterator<Item = (String, String)> {
        let text = |n: &Node<'_>| String::from_utf8_lossy(n.location().as_slice()).into_owned();
        let nodes: Vec<Node<'pr>> = stmts.map_or_else(Vec::new, |s| s.body().iter().collect());
        nodes.into_iter().filter_map(move |n| {
            let class = n.as_class_node()?;
            Some((text(&class.constant_path()), text(&class.superclass()?)))
        })
    }
    let mut clause = begin.rescue_clause();
    if clause.is_none() {
        return Vec::new();
    }
    let first: Vec<(String, String)> = classes(begin.statements()).collect();
    let mut rivals = Vec::new();
    while let Some(c) = clause {
        rivals.extend(classes(c.statements()).filter_map(|(name, parent)| {
            first
                .iter()
                .any(|(n, p)| *n == name && *p != parent)
                .then_some(name)
        }));
        clause = c.subsequent();
    }
    rivals
}

/// The member list of a `Struct.new(:a, :b)` zeo can compile to a REAL class,
/// or `None` to leave it on the runtime path.
///
/// Deliberately narrow, and everything it rejects keeps today's complete
/// `rstruct::struct_new` fallback. A compiled struct is an ordinary generated
/// class whose members are hidden slots, so an accessor reaches a field
/// instead of a dynamic send into an overlay closure. What it will not take:
///
/// - `Data.define` (readers only, frozen on construct, `#with`),
/// - `keyword_init:` or any other keyword, and any block body,
/// - a computed or non-symbol member,
/// - a member whose name is not a plain lowercase identifier
///   (`Struct.new(:verbose?)`), or that is a Ruby KEYWORD (`Struct.new(:class)`,
///   which is legal and even shadows `Kernel#class`) -- the synthesized source
///   below spells members as accessor `def` names and `@name` ivars, and
///   neither can be either of those.
///
/// `ZEO_DEBUG=runtime-struct` turns the whole thing off.
/// Legal `Struct` member names that cannot be spelled as a parameter or
/// `def` name in the synthesized source. `Struct.new(:class)` is real code
/// -- it even shadows `Kernel#class`, which `issue_2975.rb` pins.
const RUBY_KEYWORDS: &[&str] = &[
    "alias", "and", "begin", "break", "case", "class", "def", "defined", "do", "else", "elsif",
    "end", "ensure", "false", "for", "if", "in", "module", "next", "nil", "not", "or", "redo",
    "rescue", "retry", "return", "self", "super", "then", "true", "undef", "unless", "until",
    "when", "while", "yield",
];

pub(crate) fn as_compiled_struct(value: &Node<'_>) -> Option<Vec<String>> {
    if crate::debug_flags::debug(crate::debug_flags::DebugFlag::RuntimeStruct) {
        return None;
    }
    let call = value.as_call_node()?;
    if String::from_utf8_lossy(call.name().as_slice()) != "new" || call.block().is_some() {
        return None;
    }
    let recv = call.receiver()?;
    if String::from_utf8_lossy(recv.as_constant_read_node()?.name().as_slice()) != "Struct" {
        return None;
    }
    let mut members = Vec::new();
    for arg in call.arguments()?.arguments().iter() {
        let name = String::from_utf8_lossy(arg.as_symbol_node()?.unescaped()).into_owned();
        let mut chars = name.chars();
        let plain = chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !plain || RUBY_KEYWORDS.contains(&name.as_str()) || members.contains(&name) {
            return None;
        }
        members.push(name);
    }
    (!members.is_empty()).then_some(members)
}

/// `NAME = Struct.new(:a, :b)` as an ordinary `class NAME < Struct` with an
/// accessor per member -- so the member is a field, and accessor
/// devirtualization applies to reading it.
///
/// The class body is SOURCE handed to `parse_and_lower_into`, the same route
/// `synthesize_ffi_struct` takes, rather than hand-built HIR: the accessors,
/// the constructor and its nil-filling defaults are exactly what an ordinary
/// `attr_accessor` and `def initialize` already lower to, and going through
/// the parser is what keeps them that way.
///
/// The `@member` slots are recorded as HIDDEN, which is what makes
/// `instance_variables` answer `[]` and `instance_variable_get(:@a)` answer
/// `nil`, as CRuby does. Everything else in the protocol -- `to_a`, `[]`, `==`,
/// `each`, `dig`, `inspect`, `Marshal` -- comes from `Struct`'s own shared
/// table, reached by MRO, and works unchanged because it asks for members by
/// INDEX.
pub(crate) fn synthesize_struct_class(
    hir: &mut Hir,
    name: &str,
    members: &[String],
) -> PResult<NodeId> {
    let accessors = members
        .iter()
        .map(|m| format!(":{m}"))
        .collect::<Vec<_>>()
        .join(", ");
    // NO synthesized `initialize`. `Struct#initialize` is a native row over
    // `rstruct::bind_members` -- the one semantic kernel -- and the class
    // inherits it.
    //
    // Not spelled here as Ruby, whatever a compiled body would gain: such a
    // body counts its own arguments with `args.size` and reaches nine more
    // user-visible sends besides, so ANY program that patches one of them
    // breaks every Struct and Data construction: `module M; def size = super
    // * 10; end; class Array; prepend M; end` makes `Struct.new(:a).new(1)`
    // raise `struct size differs`. CRuby's `rb_struct_initialize` is C and
    // reads `argc`, which no monkeypatch can reach.
    // The `def` is still needed: a compiled class's method table is FLATTENED
    // from ancestors that carry a user `Scope`, and `Struct#initialize` is a
    // native row -- an omitted `initialize` resolved all the way to
    // `BasicObject#initialize`, which refused its arguments.
    //
    // The body is one call into the runtime kernel, with the call SHAPE
    // already split by the calling convention. A `super` would not do: the
    // native `initialize` reads the shape off a kw-marked trailing hash, and
    // the mark does not survive the fused `Klass.new` path.
    let src = format!(
        "class {name} < Struct\n  attr_accessor {accessors}\n  \
         def initialize(*args, **kw)\n    __zeo_struct_init(args, kw)\n  end\nend\n"
    );
    // The offsets `parse_and_lower_into` produces index `src`, not the file
    // being lowered, so the class would claim a position it never occupied --
    // one that reads as EARLIER than everything above it. Re-stamp it with the
    // `NAME = Struct.new(...)` the user actually wrote, which is where ruby
    // reports the class as declared and where `const_added` announces it.
    let written_at = hir.current_span();
    let nodes = parse_and_lower_into(hir, &src)?;
    let [class_def] = nodes[..] else {
        return Err(crate::diagnostics::lower::LowerError::syntax(
            "a synthesized struct class must lower to exactly one ClassDef",
        ));
    };
    hir.set_span(class_def, written_at);
    // A member is not an instance variable: `@a` in a method of the struct
    // is its own ivar, and reads nil until assigned. The accessors reach the
    // member through a slot named with a NUL first, which no `@name` can
    // spell; `clif::classes` strips it back off for the member list.
    let slots: Vec<String> = members.iter().map(|m| format!("\0{m}")).collect();
    hir.struct_members.insert(class_def, slots);
    name_struct_writer_parameters(hir, class_def);
    hide_member_slots(hir, class_def, members);
    Ok(class_def)
}

/// Renames the accessors' `@member` reads and writes to the member slots
/// [`synthesize_struct_class`] names.
fn hide_member_slots(hir: &mut Hir, class_def: NodeId, members: &[String]) {
    let HirNode::ClassDef { body, .. } = hir[class_def].clone() else {
        return;
    };
    for stmt in body {
        let HirNode::DefMethod { body, .. } = hir[stmt].clone() else {
            continue;
        };
        for node in body {
            match &mut hir[node] {
                HirNode::IvarRead(name) | HirNode::IvarWrite(name, _) if members.contains(name) => {
                    *name = format!("\0{name}");
                }
                _ => {}
            }
        }
    }
}

/// Ruby names a Struct WRITER's parameter `_`, where an `attr_accessor`
/// writer names nothing. Both spell the same generated accessor here, so the
/// struct half renames its slot after lowering -- which keeps the
/// `ATTR_GENERATED` mark, and with it the frame elision on every struct write.
fn name_struct_writer_parameters(hir: &mut Hir, class_def: NodeId) {
    let HirNode::ClassDef { body, .. } = hir[class_def].clone() else {
        return;
    };
    for stmt in body {
        let HirNode::DefMethod { name, params, .. } = &hir[stmt] else {
            continue;
        };
        if !name.ends_with('=') || params.required.len() != 1 {
            continue;
        }
        let old = params.required[0].clone();
        let HirNode::DefMethod { params, body, .. } = &mut hir[stmt] else {
            continue;
        };
        params.required[0] = "_".to_string();
        let body = body.clone();
        for node in body {
            if let HirNode::IvarWrite(_, value) = hir[node].clone()
                && let HirNode::LocalRead(read) = &mut hir[value]
                && *read == old
            {
                *read = "_".to_string();
            }
        }
    }
}

/// `Name = Module.new` -- the block body, or `None` for the bodyless form --
/// when the module that call mints is, observably, the module
/// `module Name ... end` would define. `None` leaves it on the runtime path.
///
/// The two spellings are NOT interchangeable in general, and the whole
/// difference is the cref. `Module.new`'s block opens none: `Module.nesting`
/// answers `[]` inside it, `X = 1` writes `Object::X`, a nested `class Inner`
/// defines `Object::Inner`, and a `def` written there looks constants up from
/// the ENCLOSING scope -- so `Module.new { include Wrap; def r = FROM_WRAP }`
/// raises NameError where the keyword form answers. A `module` body opens a
/// cref, and every one of those reads differently.
///
/// Every way that difference shows is a CONSTANT, so the accepted set is the
/// bodies that name none: `def`, `attr_*`, a visibility directive, `alias`,
/// `alias_method` and `define_method`, and nothing else. Under that
/// restriction the two spellings define the same module method for method,
/// which is what lets a later `include Name` be a static MRO edge instead of a
/// runtime splice no compiled ancestry can see.
///
/// The bodyless `Readers = Module.new` (rspec-core writes exactly that) is the
/// degenerate case: no body, so nothing to observe a cref with at all.
pub(crate) fn as_synthesized_module<'pr>(value: &Node<'pr>) -> Option<Option<Node<'pr>>> {
    let call = value.as_call_node()?;
    if String::from_utf8_lossy(call.name().as_slice()) != "new" || call.arguments().is_some() {
        return None;
    }
    let recv = call.receiver()?;
    if constant_path_name(&recv).ok()?.trim_start_matches("::") != "Module" {
        return None;
    }
    let Some(block) = call.block() else {
        return Some(None);
    };
    // `Module.new(&builder)` passes a proc whose body zeo cannot see here, and
    // `Module.new { |m| ... }` binds the module to a parameter -- neither is a
    // body this can read.
    let block = block.as_block_node()?;
    if block.parameters().is_some() {
        return None;
    }
    module_body_is_definitions_only(block.body()).then(|| block.body())
}

/// The statement whitelist [`as_synthesized_module`] accepts: definitions, and
/// the directives that only name a method. A `def`'s own body is NOT checked
/// here -- it can still read a constant, which the caller rejects after
/// lowering, where the arena makes the question exact.
fn module_body_is_definitions_only(body: Option<Node<'_>>) -> bool {
    let stmts: Vec<Node<'_>> = match body {
        None => return true,
        Some(n) => match n.as_statements_node() {
            Some(s) => s.body().iter().collect(),
            None => vec![n],
        },
    };
    stmts.iter().all(|stmt| {
        if stmt.as_def_node().is_some() || stmt.as_alias_method_node().is_some() {
            return true;
        }
        // `attr_reader :x` / `private` and friends are receiverless calls, not
        // node kinds of their own. `include`/`extend`/`prepend` are deliberately
        // absent: an ancestor joins a real module's constant lookup and joins
        // nothing at all in a block.
        let Some(call) = stmt.as_call_node() else {
            return false;
        };
        if call.receiver().is_some() {
            return false;
        }
        matches!(
            String::from_utf8_lossy(call.name().as_slice()).as_ref(),
            "attr_reader"
                | "attr_writer"
                | "attr_accessor"
                | "private"
                | "public"
                | "protected"
                | "module_function"
                | "alias_method"
                | "define_method"
        )
    })
}

/// `Name = Module.new { <definitions> }` as the `module Name ... end` it is
/// equivalent to -- see [`as_synthesized_module`] for why the equivalence holds
/// only for a body that names no constant.
///
/// The body is lowered before that last condition can be checked: whether a
/// `def` in it reads a constant is a question about its whole subtree, and the
/// arena answers it exactly where a prism walk would have to re-derive it. A
/// rejected lowering leaves its nodes unreferenced, which costs only arena
/// space -- the value is lowered again as an ordinary block, and the three
/// whole-arena scans that exist all key on `ConstWrite`, which this body cannot
/// contain.
pub(crate) fn synthesize_module(
    result: &ParseResult,
    hir: &mut Hir,
    name: &str,
    body: Option<Node<'_>>,
) -> PResult<Option<NodeId>> {
    let lowered = lower_class_body(result, hir, body, None, Some(name))?;
    if lowered.iter().any(|&id| names_a_constant(hir, id)) {
        return Ok(None);
    }
    let def = hir.push(HirNode::ClassDef {
        name: name.to_string(),
        superclass: None,
        body: lowered,
        is_module: true,
    });
    // The `module` keyword answers with its body's last statement; the
    // assignment this replaces answers with the module. They are the same
    // statement only when the value is discarded, so name the module again.
    let value = hir.push(HirNode::ClassRef(name.to_string()));
    Ok(Some(hir.push(HirNode::Seq(vec![def, value]))))
}

/// Whether this subtree names a constant anywhere -- including as the receiver
/// of `Module.nesting`, the one construct that reads the cref itself rather
/// than a name through it.
fn names_a_constant(hir: &Hir, id: NodeId) -> bool {
    let names = matches!(
        hir[id],
        HirNode::ClassRef(_)
            | HirNode::New { .. }
            | HirNode::ConstWrite { .. }
            | HirNode::DynConstRead { .. }
            | HirNode::DynConstWrite { .. }
            | HirNode::ClassDef { .. }
            | HirNode::Include(_)
            | HirNode::Extend(_)
            | HirNode::Prepend(_)
            | HirNode::ClassMethodPrepend(_)
            | HirNode::ConstantVisibility { .. }
            | HirNode::Using(_)
            | HirNode::Refine { .. }
    );
    if names {
        return true;
    }
    // `for_each_child` rather than a hand-rolled walk, for the reason
    // `rescope_body_constants` gives: it is the exhaustive one, and a missed
    // variant here is a silent divergence rather than a compile error.
    let mut found = false;
    hir[id].for_each_child(&mut |c| {
        if !found {
            found = names_a_constant(hir, c);
        }
    });
    found
}

/// Whether `value` is a `Data.define(...)` / `Struct.new(...)` / `Class.new(...)`
/// call -- an expression that produces a class object at runtime.
fn value_mints_runtime_class(hir: &Hir, value: NodeId) -> bool {
    let HirNode::Call {
        receiver: Some(r),
        name,
        ..
    } = &hir[value]
    else {
        return false;
    };
    let HirNode::ClassRef(recv) = &hir[*r] else {
        return false;
    };
    let recv = recv.strip_prefix("::").unwrap_or(recv);
    matches!(
        (recv, name.as_str()),
        ("Data", "define") | ("Struct", "new") | ("Class", "new") | ("Module", "new")
    )
}

/// Whether an already-lowered `class`/`module` DEFINES this name HERE, making
/// it a compile-time class even if some later statement also assigns the
/// constant.
///
/// "Here" is the whole point: the question is asked of a name as one site
/// spells it, and an arena-wide scan for a `ClassDef` of that name answers for
/// every OTHER site too. citrus writes `module Citrus; class Error <
/// StandardError`, toml-rb writes `module TomlRB; Error =
/// Class.new(StandardError); class ValueOverwriteError < Error` -- and with
/// both compiled in, the scan said toml-rb's `Error` names a compile-time
/// class, which put its subclass on the static path where nothing defines
/// `TomlRB::Error` at all.
pub(crate) fn const_is_class_def(hir: &Hir, name: &str) -> bool {
    hir.class_defined_in_scope(name)
}

/// A class body's statement list -- like `lower_statement_list`, but
/// recognizes a handful of zero-receiver call shapes at this exact position
/// (mirroring `lower_node`'s own `define_method`/`loop` desugars) that a
/// strict 1-statement-to-1-node map can't express: `attr_reader`/
/// `attr_writer`/`attr_accessor` each expand into MULTIPLE synthesized
/// `DefMethod`s from one statement, and `private`/`public`/`protected` expand
/// into NONE.
/// `class Name < <expression>` -- a subclass of a class that does not exist
/// until run time (`Struct.new(:x, :y)`, `Class.new`, a class held in a
/// variable). `analyze::register_class` can only link a subclass to a parent
/// it already knows statically, so this desugars to the runtime form zeo
/// already supports end to end: `Name = Class.new(<expression>) { <body> }`.
///
/// The one place the desugar is NOT a faithful rewrite is local-variable
/// scope: a class body opens a FRESH scope, while the block body it becomes
/// closes over the enclosing one, so `y = 1` in the body would assign the
/// caller's `y` instead of a new one. A `def` in the body is unaffected (its
/// own body already resolves in a fresh scope -- verified against the
/// oracle), so only a direct local write is rejected, rather than left to
/// diverge silently.
pub(crate) fn lower_runtime_class(
    result: &ParseResult,
    hir: &mut Hir,
    name: &str,
    superclass: Option<&Node<'_>>,
    body: Option<Node<'_>>,
) -> PResult<NodeId> {
    let block = lower_runtime_class_body(result, hir, name, false, body)?;
    let class = open_constant(result, hir, name, superclass, false)?;
    Ok(send(hir, class, "class_eval", Vec::new(), Some(block)))
}

/// Whether a definition of `name` is one some `remove_const` may take away.
pub(super) fn is_removable(hir: &Hir, name: &str) -> bool {
    let base = crate::constpath::ConstPath::parse(name).base();
    hir.removed_const_names.contains(base) && !zeo_abi::BUILTINS.iter().any(|b| b.name == name)
}

/// The class or module a definition of `name` opens. Whether the constant holds
/// one when this definition runs is the run time's to say, and so is which.
fn open_constant(
    result: &ParseResult,
    hir: &mut Hir,
    name: &str,
    superclass: Option<&Node<'_>>,
    is_module: bool,
) -> PResult<NodeId> {
    let path = crate::constpath::ConstPath::parse(name);
    let base = path.base();
    // `class NS::Item < ...` writes `Item` inside `NS`.
    let owner = match path.scope() {
        Some(scope) => HirNode::ClassRef(scope.to_string()),
        None if path.is_top_anchored()
            || (!hir.is_in_runtime_class_body() && hir.writes_at_top_level(base)) =>
        {
            HirNode::ClassRef("Object".to_string())
        }
        None => HirNode::SelfRef,
    };
    let parent = |hir: &mut Hir| {
        let Some(superclass) = superclass else {
            return Ok(None);
        };
        let parent = lower_node(result, hir, superclass)?;
        if let HirNode::ClassRef(name) = &hir[parent]
            && superclass_is_const_set(hir, &name.clone())
        {
            hir.set_flag(parent, crate::hir::NodeFlag::RUNTIME_CONST);
        }
        Ok(Some(parent))
    };
    let scope = path.scope().map(str::to_string);
    let scope = scope.or_else(|| path.is_top_anchored().then(|| "Object".to_string()));
    let write = |hir: &mut Hir, value| match scope {
        None if hir.is_in_runtime_class_body() => HirNode::DynConstWrite {
            scope: hir.push(HirNode::SelfRef),
            name: base.to_string(),
            value,
        },
        scope => HirNode::ConstWrite {
            scope,
            name: base.to_string(),
            value,
        },
    };
    open_class(hir, owner, base, parent, is_module, write)
}

/// `owner.const_defined?(:C, false) ? reopen : write(Class.new(Super))`, where
/// `reopen` answers what `C` holds, once it is a class of that `Super`.
fn open_class(
    hir: &mut Hir,
    owner: HirNode,
    base: &str,
    parent: impl Fn(&mut Hir) -> PResult<Option<NodeId>>,
    is_module: bool,
    write: impl FnOnce(&mut Hir, NodeId) -> HirNode,
) -> PResult<NodeId> {
    let restated = parent(hir)?.map(ArrayElem::Single).into_iter().collect();
    let reopened = hir.push(owner.clone());
    let reopen = send(hir, reopened, base, restated, None);
    hir.class_reopens.insert(reopen, is_module);

    let (builder, args) = if is_module {
        ("Module", Vec::new())
    } else {
        let parent = match parent(hir)? {
            Some(parent) => parent,
            None => hir.push(HirNode::ClassRef("Object".to_string())),
        };
        ("Class", vec![ArrayElem::Single(parent)])
    };
    let builder = hir.push(HirNode::ClassRef(builder.to_string()));
    let new_class = send(hir, builder, "new", args, None);
    let write = write(hir, new_class);
    let write = hir.push(write);

    let owner = hir.push(owner);
    let own_only = hir.push(HirNode::BoolLit(false));
    let args = vec![
        ArrayElem::Single(sym_lit(hir, base.to_string())),
        ArrayElem::Single(own_only),
    ];
    let is_defined = send(hir, owner, "const_defined?", args, None);
    Ok(hir.push(HirNode::If {
        cond: is_defined,
        then_body: vec![reopen],
        else_body: vec![write],
    }))
}

fn send(
    hir: &mut Hir,
    receiver: NodeId,
    name: &str,
    args: Vec<ArrayElem>,
    block: Option<NodeId>,
) -> NodeId {
    hir.push(HirNode::Call {
        receiver: Some(receiver),
        name: name.to_string(),
        args,
        kwargs: Vec::new(),
        block,
        block_arg: None,
        safe: false,
    })
}

/// `module NS::Inner` under a runtime-minted `NS` -- the module twin of
/// [`lower_runtime_class`].
pub(super) fn lower_runtime_module(
    result: &ParseResult,
    hir: &mut Hir,
    name: &str,
    body: Option<Node<'_>>,
) -> PResult<NodeId> {
    let block = lower_runtime_class_body(result, hir, name, true, body)?;
    let module = open_constant(result, hir, name, None, true)?;
    Ok(send(hir, module, "class_eval", Vec::new(), Some(block)))
}

/// Whether a definition's NAMESPACE is a constant that mints its class at
/// runtime -- `class SecretKeys::Encryptor` under `class SecretKeys <
/// DelegateClass(Hash)`, or `class Kanshi::Collector` under `Kanshi =
/// Class.new`.
///
/// Only the IMMEDIATE prefix is asked, and only when nothing also `class`-
/// defines it: a namespace some other statement opens statically stays on the
/// static path, where nesting, `include` and visibility all still work.
pub(super) fn runtime_scoped_definition(hir: &Hir, name: &str) -> bool {
    let Some(prefix) = crate::constpath::ConstPath::parse(name).scope() else {
        return false;
    };
    const_holds_runtime_class(hir, prefix) && !const_is_class_def(hir, prefix)
}

/// `class D ... end` REOPENING a constant that holds a runtime class
/// (`D = Data.define(:x)`) -- lowered to `D.class_eval { <body> }`, which
/// installs onto the existing class. The static path would instead register a
/// brand-new, memberless class `D`, so a generated `Data`/`Struct` reader
/// could not resolve inside the reopened body.
pub(crate) fn lower_runtime_class_reopen(
    result: &ParseResult,
    hir: &mut Hir,
    name: &str,
    body: Option<Node<'_>>,
) -> PResult<NodeId> {
    let block = lower_runtime_class_body(result, hir, name, false, body)?;
    let target = hir.push(HirNode::ClassRef(name.to_string()));
    Ok(send(hir, target, "class_eval", Vec::new(), Some(block)))
}

/// The `(namespace expression, leaf)` of a definition whose NAMESPACE is a
/// runtime VALUE rather than a constant path -- `None` for every ordinary
/// name, which is what keeps `Foo::Bar` on the static path.
///
/// Four shapes in the corpus, all the same thing said differently:
///
/// - `class self::Task`, written inside a hook block (`included do ... end`),
///   where `self` is whichever class is being extended -- dk-dumpdb gives
///   every including script its own `Task` subclass this way;
/// - `module Wires.current_network::Namespace` and
///   `class parent::Pagination` (a local), where the namespace is computed;
/// - `module Num[16]::Trigonometry`, an index;
/// - JRuby's lowercase java packages, `class org::jrubyparser::ast::CallNode`
///   -- `org::jrubyparser` parses as a CALL, not a constant path, so this is
///   the same shape. CRuby compiles that file and raises `NameError` on `org`
///   when the definition runs, which is exactly what lowering the namespace as
///   an expression produces.
pub(super) fn runtime_scoped_definition_name<'a>(path: &Node<'a>) -> Option<(Node<'a>, String)> {
    let cp = path.as_constant_path_node()?;
    let parent = cp.parent()?;
    // `Foo::Bar` / `A::B::C` name a compile-time namespace; only a namespace
    // no constant path can spell belongs here.
    if parent.as_constant_read_node().is_some() || parent.as_constant_path_node().is_some() {
        return None;
    }
    Some((
        parent,
        String::from_utf8_lossy(cp.name()?.as_slice()).into_owned(),
    ))
}

/// `class <expr>::Task < Super ... end` -> `<expr>::Task = Class.new(Super) {
/// body }`, and the `module` half -> `Module.new { body }`. The runtime
/// namespace is what makes the static path impossible: the constant lands on
/// whatever the expression answers when the definition RUNS, so there is no
/// compile-time class to register. Same desugar the runtime-superclass form
/// takes (`lower_runtime_class`), and the same body treatment with it.
pub(super) fn lower_scoped_definition(
    result: &ParseResult,
    hir: &mut Hir,
    scope: NodeId,
    leaf: String,
    body: Option<Node<'_>>,
    superclass: Option<NodeId>,
) -> PResult<NodeId> {
    let is_module = superclass.is_none();
    let body =
        hir.in_runtime_class_body(|hir| lower_class_body(result, hir, body, None, Some(&leaf)))?;
    let frame = FrameNames::of_class(&leaf, is_module, leaf.clone());
    let block = class_body_block(hir, body, frame, BodyClass::Unnamed)?;
    let (builder, args) = match superclass {
        Some(parent) => ("Class", vec![ArrayElem::Single(parent)]),
        None => ("Module", Vec::new()),
    };
    let builder = hir.push(HirNode::ClassRef(builder.to_string()));
    let value = send(hir, builder, "new", args, None);
    let class = hir.push(HirNode::DynConstWrite {
        scope,
        name: leaf,
        value,
    });
    Ok(send(hir, class, "class_eval", Vec::new(), Some(block)))
}

/// The shared body half of the two runtime-class desugars: lowers the class
/// body and wraps it as the block those forms pass. See `lower_runtime_class`
/// for why a local write in the body is rejected rather than diverging.
fn lower_runtime_class_body(
    result: &ParseResult,
    hir: &mut Hir,
    name: &str,
    is_module: bool,
    body: Option<Node<'_>>,
) -> PResult<NodeId> {
    // A runtime class body EMITS as an ordinary block, but it IS a class body
    // in ruby, so it opens a cref. That is what makes `@@v` legal here rather
    // than "class variable access from toplevel" -- and it puts the body's
    // cvars on the same storage the `def`s in it resolve against, which a
    // reflective `class_variable_set` on the built class would NOT have done
    // (two tables, and `Adapter.stopping?` and
    // `Adapter.class_variable_get(:@@stopping)` then disagreed).
    let body =
        hir.in_runtime_class_body(|hir| lower_class_body(result, hir, body, None, Some(name)))?;
    let frame = FrameNames::of_class(name, is_module, hir.cref_path(name));
    let class = match hir.is_in_runtime_class_body() {
        true => BodyClass::Unnamed,
        false => BodyClass::Named(name),
    };
    class_body_block(hir, body, frame, class)
}

/// What a backtrace calls a class body and the methods it defines.
pub(super) struct FrameNames {
    body: String,
    /// What stands before a method's own name. `::Inner#` and `.` are still to
    /// follow the name of the class around this one.
    owner: String,
}

impl FrameNames {
    fn of_class(name: &str, is_module: bool, path: String) -> FrameNames {
        let base = crate::constpath::ConstPath::parse(name).base();
        let body = match is_module {
            true => format!("<module:{base}>"),
            false => format!("<class:{base}>"),
        };
        FrameNames {
            body,
            owner: format!("{path}#"),
        }
    }

    /// `class << object`, where `owner` is what a method of `object` is called
    /// by: nothing, for an object that is no class.
    pub(super) fn of_singleton(owner: &str) -> FrameNames {
        FrameNames {
            body: "singleton class".to_string(),
            owner: owner.to_string(),
        }
    }

    /// Names the methods defined under `id`, one node of this body.
    fn label_methods(&self, hir: &mut Hir, id: NodeId) {
        let path = self.owner.trim_end_matches(['#', '.']);
        match &hir[id] {
            HirNode::DefMethod {
                name,
                is_class_method,
                is_def: true,
                ..
            } => {
                let label = match (is_class_method, hir.runtime_def_labels.get(&id)) {
                    (_, Some(inner)) if inner.starts_with(['.', '#', ':']) => {
                        format!("{path}{inner}")
                    }
                    (_, Some(_)) => return,
                    (true, None) => format!("{path}.{name}"),
                    (false, None) => format!("{}{name}", self.owner),
                };
                hir.runtime_def_labels.insert(id, label);
            }
            _ => {
                let mut children = Vec::new();
                hir[id].for_each_child(&mut |child| children.push(child));
                for child in children {
                    self.label_methods(hir, child);
                }
            }
        }
    }
}

/// How a `def` in a runtime class body names the class it is written in. The
/// body itself, and any class body in it, reads a local the block opens with.
#[derive(Clone, Copy)]
pub(super) enum BodyClass<'a> {
    /// By the constant that holds it, which a site can cache.
    Named(&'a str),
    /// By that local, as the body does.
    Unnamed,
}

/// The block that runs `body` as the body of a class only the run time knows,
/// with that class for its `self`.
pub(super) fn class_body_block(
    hir: &mut Hir,
    body: Vec<NodeId>,
    frame: FrameNames,
    class: BodyClass<'_>,
) -> PResult<NodeId> {
    // A block SHARES the enclosing local scope, where a class body has its own.
    // Renaming what the body assigns restores that: sidekiq's adapter binds a
    // `callback` lambda in the body and reads it from two nested blocks, which
    // would otherwise have collided with (or been shadowed by) an enclosing
    // `callback`. See `rename::isolate_runtime_class_locals`.
    //
    // The block's own node numbers it, so it has to exist before a nested body
    // asks for its number.
    let seq = hir.nodes().len();
    let block = hir.push(HirNode::NilLit);
    crate::rename::isolate_runtime_class_locals(hir, &body, seq);
    // A statement that only the static class path can emit (`include`, a
    // visibility directive, `alias`, a nested class) would reach codegen's
    // "top-level-only node in expression position" panic. Rewrite each into its
    // runtime spelling -- a self-send the runtime class receiver serves -- so
    // the class builds at runtime. See `transform_runtime_class_body`.
    let mut body = transform_runtime_class_body(hir, body)?;
    for &id in &body {
        frame.label_methods(hir, id);
    }
    let local = format!("{}{seq}", crate::hir::CREF_LOCAL);
    if rescope_body_constants(hir, &local, class, &body) {
        let me = hir.push(HirNode::SelfRef);
        body.insert(0, hir.push(HirNode::LocalWrite(local, me)));
    }
    hir[block] = HirNode::Block {
        params: Box::default(),
        body,
    };
    // Lowering marks the blocks the source writes that run under another
    // `self`; see `NodeFlag::REHOMED_BLOCK`.
    hir.set_flag(block, crate::hir::NodeFlag::REHOMED_BLOCK);
    hir.class_body_blocks.insert(block, frame.body);
    Ok(block)
}

/// Points the constants read in a runtime class body at the class it builds.
///
/// A bare constant lowers to a `ClassRef` that codegen resolves against the
/// LEXICALLY-enclosing class, and a runtime class body is a block whose
/// enclosing class is whatever surrounds it -- `Object` at the top level. So
/// `class Kw < expr; KW = 1; def read = KW; end` looked on Object.
///
/// Only the `class` KEYWORD spellings reach here, and all open a real cref.
/// `Class.new do NAME = v end` is a plain block: its cref is the enclosing one,
/// so ruby writes `Object::NAME` there and no rewrite is owed.
///
/// A class body in this one was rewritten first, so what it defines itself is
/// no longer spelled as a bare name, and its reads list its own class first.
///
/// Answers whether anything reads the class through `local`.
fn rescope_body_constants(
    hir: &mut Hir,
    local: &str,
    class: BodyClass<'_>,
    body: &[NodeId],
) -> bool {
    // `for_each_child` rather than a hand-rolled walk: it is the exhaustive
    // one, and a missed variant here is a silently unresolved constant.
    fn walk(hir: &Hir, id: NodeId, own_def: bool, nested: bool, out: &mut Vec<Site>) {
        out.push(Site {
            id,
            own_def,
            nested,
        });
        let nested = nested || hir.class_body_blocks.contains_key(&id);
        let own_def = own_def || (!nested && matches!(hir[id], HirNode::DefMethod { .. }));
        hir[id].for_each_child(&mut |c| walk(hir, c, own_def, nested, out));
    }

    let mut sites = Vec::new();
    for &id in body {
        walk(hir, id, false, false, &mut sites);
    }
    // `rescue Boom` spells its classes as names, which have no node to
    // re-point. The clause also matches against VALUES, so a name moves there.
    for at in 0..sites.len() {
        let site = sites[at];
        let HirNode::Begin { rescues, .. } = &mut hir[site.id] else {
            continue;
        };
        let mut rescues = std::mem::take(rescues);
        for clause in &mut rescues {
            for class in std::mem::take(&mut clause.classes) {
                // What a bare `rescue` lowers to, and the one name nothing
                // shadows in practice: it keeps its compile-time match.
                if class == "StandardError" || !crate::constpath::ConstPath::parse(&class).is_bare()
                {
                    clause.classes.push(class);
                    continue;
                }
                let id = hir.push(HirNode::ClassRef(class));
                clause.splats.push(id);
                sites.push(Site { id, ..site });
            }
        }
        if let HirNode::Begin { rescues: slot, .. } = &mut hir[site.id] {
            *slot = rescues;
        }
    }
    // A `NAME = value` in the middle of an expression, which
    // `transform_runtime_class_body` leaves, writes to the body's class too.
    let mut uses_local = false;
    for site in &sites {
        let HirNode::ConstWrite {
            scope: None,
            name,
            value,
        } = &hir[site.id]
        else {
            continue;
        };
        let (name, value) = (name.clone(), *value);
        let scope = hir.push(HirNode::LocalRead(local.to_string()));
        hir[site.id] = HirNode::DynConstWrite { scope, name, value };
        uses_local = true;
    }
    // What the body defines, as `transform_runtime_class_body` left it: a
    // `NAME = value` and a nested `class Inner` both become a `DynConstWrite`
    // against the body's class. A hand-written `self::NAME = v` is the same
    // statement said out loud, and belongs in the set for the same reason.
    let defined: std::collections::HashSet<String> = sites
        .iter()
        .filter(|site| !site.nested)
        .filter_map(|site| match &hir[site.id] {
            HirNode::DynConstWrite { scope, name, .. }
                if match &hir[*scope] {
                    HirNode::SelfRef => true,
                    HirNode::LocalRead(name) => name == local,
                    _ => false,
                } =>
            {
                Some(name.clone())
            }
            _ => None,
        })
        .collect();
    for site in sites {
        let id = site.id;
        // A bare constant is a `ClassRef`, but `Inner.new(...)` keeps its own
        // `New` node with the class as a plain string -- a nested `class Inner`
        // is read that way far more often than as a bare value, so both spell
        // the same rewrite.
        let name = match &hir[id] {
            HirNode::ClassRef(n) | HirNode::New { class_name: n, .. } => Some(n.clone()),
            HirNode::ConstReadOrNil(None, _) => None,
            HirNode::QualifiedConstRead(scope, n) => Some(format!("{scope}::{n}")),
            HirNode::ConstWrite {
                scope: Some(scope),
                name: n,
                ..
            } => Some(format!("{scope}::{n}")),
            HirNode::Call {
                receiver: Some(r),
                name,
                args,
                ..
            } if name == "nesting"
                && args.is_empty()
                && matches!(&hir[*r], HirNode::ClassRef(n) if n == "Module") =>
            {
                None
            }
            _ => continue,
        };
        // `Inner::Deep` finds `Inner` as a bare name does. A path the body
        // defines no part of is left to resolve as it would anywhere.
        let mut path = name.iter().flat_map(|name| name.split("::"));
        let head = path.next().unwrap_or_default().to_string();
        let tail: Vec<String> = path.map(str::to_string).collect();
        let defines = defined.contains(&head);
        if !tail.is_empty() && !defines {
            continue;
        }
        let class = match class {
            BodyClass::Named(name) if site.own_def => HirNode::ClassRef(name.to_string()),
            _ => {
                uses_local = true;
                HirNode::LocalRead(local.to_string())
            }
        };
        let class = hir.push(class);
        if !defines {
            hir.runtime_class_reads.entry(id).or_default().push(class);
            continue;
        }
        // `lone` is a bare name, which the class answers whatever its
        // visibility; the rest of a path goes through the scope operator.
        let lone = tail.is_empty();
        let read_in = |scope, name| HirNode::DynConstRead {
            scope,
            name,
            lenient: false,
        };
        let mut read = read_in(class, head);
        for (at, name) in tail.into_iter().enumerate() {
            let scope = hir.push(read);
            if at == 0 {
                hir.runtime_class_reads.insert(scope, vec![class]);
            }
            read = read_in(scope, name);
        }
        hir.runtime_class_reads.remove(&id);
        // Taken out of the arena rather than cloned: a `New`'s arguments move
        // straight into the `Call` that replaces it, and `KwArg` is not `Clone`.
        hir[id] = match std::mem::replace(&mut hir[id], HirNode::NilLit) {
            HirNode::New {
                args,
                kwargs,
                block,
                ..
            } => {
                let receiver = hir.push(read);
                if lone {
                    hir.runtime_class_reads.insert(receiver, vec![class]);
                }
                HirNode::Call {
                    receiver: Some(receiver),
                    name: "new".to_string(),
                    args: args.into_iter().map(ArrayElem::Single).collect(),
                    kwargs,
                    block,
                    block_arg: None,
                    safe: false,
                }
            }
            HirNode::ConstWrite { value, .. } => {
                let HirNode::DynConstRead { scope, name, .. } = read else {
                    unreachable!("`read` was built as a read of a scope");
                };
                HirNode::DynConstWrite { scope, name, value }
            }
            _ => {
                if lone {
                    hir.runtime_class_reads.insert(id, vec![class]);
                }
                read
            }
        };
    }
    uses_local
}

/// A node of a runtime class body, for [`rescope_body_constants`].
#[derive(Clone, Copy)]
struct Site {
    id: NodeId,
    /// It is in a method the body itself defines.
    own_def: bool,
    /// It is in the body of another class inside this one.
    nested: bool,
}

/// Rewrites the static-only nodes a lowered class body can hold into the
/// runtime self-sends a `Class.new { ... }`/`class_eval { ... }` block serves,
/// so a class with a DYNAMIC superclass (`class Tempfile < DelegateClass(File)`)
/// or a runtime reopen can carry the same bodies a statically-registered class
/// can. `def`/`ConstWrite`/`class << self`'s class-method `def`s pass through
/// untouched (codegen already emits those in block position). A nested class/
/// module is desugared to a runtime `Const = Class.new(Super) { body }` (its
/// body transformed the same way, recursively).
///
/// This is the COMPILE path: the rewritten sends resolve at runtime through the
/// class/module builtins (`include`/`alias_method`/visibility/...). A construct
/// with no runtime builtin still lowers (it becomes a self-send that raises
/// NoMethodError only if actually executed) -- acceptable for a runtime class
/// on an otherwise-unreachable path, and never worse than the previous hard
/// compile error.
pub(super) fn transform_runtime_class_body(
    hir: &mut Hir,
    body: Vec<NodeId>,
) -> PResult<Vec<NodeId>> {
    // Classify without holding the `&hir[id]` borrow across the node-building
    // mutations below (each rewrite pushes fresh nodes).
    enum Rewrite {
        Nested(String, Option<String>, Vec<NodeId>, bool),
        Cond(NodeId, Vec<NodeId>, Vec<NodeId>),
        Directive,
        /// Keep the node, and follow it with the visibility send its `def`
        /// absorbed at lowering time. The `bool` is `is_class_method`: a
        /// `def self.x` is marked on the SINGLETON, like every other
        /// class-method directive.
        KeepAndScope(String, Visibility, bool),
        /// A bare `NAME = value`, re-pointed at the class this body is
        /// building.
        Const(String, NodeId),
        Keep,
    }
    let mut out = Vec::with_capacity(body.len());
    for id in body {
        let rewrite = match &hir[id] {
            HirNode::ClassDef {
                name,
                superclass,
                body,
                is_module,
            } => Rewrite::Nested(name.clone(), superclass.clone(), body.clone(), *is_module),
            // A conditional guarding definitions (`if RUBY_VERSION < "3.2";
            // module PathAttr; ...; end`, tempfile): transform each branch the
            // same way and KEEP the runtime `if`, so the conditional still
            // decides at runtime which definitions execute.
            HirNode::If {
                cond,
                then_body,
                else_body,
            } => Rewrite::Cond(*cond, then_body.clone(), else_body.clone()),
            node if node.is_class_body_directive() => Rewrite::Directive,
            HirNode::Using(_) => {
                super::send_using_at_run_time(hir, id);
                Rewrite::Keep
            }
            // A bare `NAME = value` resolves its OWNER from the enclosing
            // cref at compile time, and a runtime class body is emitted as a
            // block, whose cref is whatever encloses it -- `Object` at the top
            // level. So `class Sub < expr; OPEN = 1; end` wrote `Object::OPEN`
            // and `Sub::OPEN` was a NameError. Re-point it at the class the
            // body is building, which is the block's `self`.
            //
            // An explicit `Foo::BAR = v` passes through: it names its own
            // owner and never meant this one.
            HirNode::ConstWrite {
                scope: None,
                name,
                value,
            } => Rewrite::Const(name.clone(), *value),
            // `private :m` naming a method the SAME body defines is retagged
            // onto the `def` at lowering time, so no `MethodVisibility` node
            // survives for the directive rewrite to find. On the static path
            // that is enough -- the visibility rides the `Scope` into the
            // emitted dispatch row. Here the `def` becomes a RUNTIME
            // definition, which carries no visibility of its own, so the mark
            // has to be re-spoken as the send the class body serves.
            //
            // Only the same-body case needs this. `private :inherited_name`
            // leaves a real `MethodVisibility` and rewrites like any other
            // directive.
            HirNode::DefMethod {
                name,
                visibility,
                is_class_method,
                ..
            } if *visibility != Visibility::Public => {
                Rewrite::KeepAndScope(name.clone(), *visibility, *is_class_method)
            }
            _ => Rewrite::Keep,
        };
        let node = match rewrite {
            Rewrite::Nested(name, superclass, inner, is_module) => {
                runtime_nested_class(hir, name, superclass, inner, is_module)?
            }
            Rewrite::Cond(cond, then_body, else_body) => {
                let then_body = transform_runtime_class_body(hir, then_body)?;
                let else_body = transform_runtime_class_body(hir, else_body)?;
                hir.push(HirNode::If {
                    cond,
                    then_body,
                    else_body,
                })
            }
            // `is_class_body_directive` says this node cannot stand in block
            // position, so the shared table owes it a spelling. A `None` here
            // means the two have drifted, and codegen would report it far from
            // its cause ("top-level-only node in expression position").
            Rewrite::Directive => runtime_directive_spelling(hir, id)?.ok_or(
                "a class-body directive has no runtime spelling -- add it to \
                 `runtime_directive_spelling` alongside `is_class_body_directive`",
            )?,
            // The `def` runs first, then the mark -- ruby's own order, and the
            // only one that works: `private :m` names a method that has to
            // already exist.
            Rewrite::KeepAndScope(name, visibility, is_class_method) => {
                out.push(id);
                let vis = visibility_name(visibility);
                if is_class_method {
                    // `private`/`public`/`protected` are private methods of
                    // Module, so the singleton form goes through `send` -- the
                    // same spelling `runtime_directive_spelling` uses for a
                    // `ClassMethodVisibility` naming an inherited method.
                    let args = vec![sym_lit(hir, vis.to_string()), sym_lit(hir, name)];
                    runtime_singleton_send(hir, "send", args)
                } else {
                    let args = vec![sym_lit(hir, name)];
                    runtime_self_send(hir, vis, args)
                }
            }
            Rewrite::Const(name, value) => {
                let scope = hir.push(HirNode::SelfRef);
                hir.push(HirNode::DynConstWrite { scope, name, value })
            }
            Rewrite::Keep => id,
        };
        out.push(node);
    }
    Ok(out)
}

/// A receiver-less (implicit-`self`) runtime call node -- the class body block's
/// `self` is the runtime class, so this dispatches to its class/module builtin.
/// The directives inside a class-body `if` whose condition analyze could not
/// decide, rewritten to the runtime self-send the enclosing class body serves
/// (`self` there IS the class). Without this they reach codegen as directives in
/// EXPRESSION position -- "a definition-level construct used as a VALUE".
///
/// `def`s and nested `class`es are deliberately left alone: a conditional `def`
/// already has its own registration (`analyze::register_conditional_defs`) and
/// its own runtime `define_method` emission, and a nested class its own site.
/// Only the directives with no expression form of their own are rewritten.
///
/// ruby_parser closes with `if ENV["RP_LINENO_DEBUG"] then class RubyLexer;
/// alias old_lineno= lineno=; ...` -- a debug hook whose guard is a real
/// runtime question.
pub(crate) fn transform_conditional_class_body(hir: &mut Hir, body: &[NodeId]) -> Vec<NodeId> {
    let mut out = Vec::with_capacity(body.len());
    for &id in body {
        let nested = match &hir[id] {
            HirNode::If {
                cond,
                then_body,
                else_body,
            } => Some((*cond, then_body.clone(), else_body.clone())),
            _ => None,
        };
        out.push(match nested {
            Some((cond, then_body, else_body)) => {
                let then_body = transform_conditional_class_body(hir, &then_body);
                let else_body = transform_conditional_class_body(hir, &else_body);
                let rebuilt = hir.push(HirNode::If {
                    cond,
                    then_body,
                    else_body,
                });
                // The rewrite mints a NEW node, so a hoisted-guard mark on the
                // old one would be lost -- and losing it leaves the condition
                // inside the class-body function, reading locals that live
                // outside it.
                if hir.has_flag(id, crate::hir::NodeFlag::HOISTED_CLASS_GUARD) {
                    hir.set_flag(rebuilt, crate::hir::NodeFlag::HOISTED_CLASS_GUARD);
                }
                rebuilt
            }
            // A directive with no spelling stays put rather than failing the
            // compile: unlike the runtime-class path, the class here is real and
            // statically laid out, so a `refine` in the branch is analyze's to
            // answer, not this rewrite's.
            None => runtime_directive_spelling(hir, id)
                .ok()
                .flatten()
                .unwrap_or(id),
        });
    }
    out
}

/// The runtime spelling of one class-body DIRECTIVE: the self-send a block
/// whose `self` is the class serves, standing in for a layout the compiler
/// would otherwise have baked. `None` means the node already stands on its own
/// in block position (a `def`, a nested `class`, an ordinary statement), and
/// the caller decides what to do with it.
///
/// ONE table, read by both callers -- a class whose superclass is only known at
/// runtime ([`transform_runtime_class_body`]) and an undecidable class-body
/// `if` ([`transform_conditional_class_body`]). They kept two tables between
/// them, and both drifted from [`HirNode::is_class_body_directive`]: three gems
/// (danger, gitlab-labkit, activeadmin_settings_cached) reached codegen through
/// a directive neither had a row for.
pub(crate) fn runtime_directive_spelling(hir: &mut Hir, id: NodeId) -> PResult<Option<NodeId>> {
    /// Classified without holding the `&hir[id]` borrow across the node-building
    /// mutations below (each rewrite pushes fresh nodes).
    enum Rewrite {
        /// A send taking a module REFERENCE (`include M`).
        Mixin(&'static str, String),
        /// A send whose arguments are all symbols (`private :x`,
        /// `undef_method :a, :b`, `alias_method :new, :old`).
        Syms(&'static str, Vec<String>),
        /// Either of the above, but to the class's SINGLETON class -- the
        /// `class << self` half, where a class's own methods live.
        SingletonMixin(&'static str, String),
        SingletonSyms(&'static str, Vec<String>),
    }
    let rewrite = match &hir[id] {
        HirNode::Include(m) => Rewrite::Mixin("include", m.clone()),
        HirNode::Extend(m) => Rewrite::Mixin("extend", m.clone()),
        HirNode::Prepend(m) => Rewrite::Mixin("prepend", m.clone()),
        HirNode::ClassMethodPrepend(m) => Rewrite::SingletonMixin("prepend", m.clone()),
        HirNode::AliasMethod {
            new_name, old_name, ..
        } => Rewrite::Syms("alias_method", vec![new_name.clone(), old_name.clone()]),
        HirNode::MethodVisibility { name, visibility } => {
            Rewrite::Syms(visibility_name(*visibility), vec![name.clone()])
        }
        // `private`/`public`/`protected` are PRIVATE methods of Module, so the
        // singleton form has to go through `send` -- which is also the only
        // spelling that covers `protected`, ruby having no
        // `protected_class_method` to match its two siblings.
        HirNode::ClassMethodVisibility { name, visibility } => Rewrite::SingletonSyms(
            "send",
            vec![visibility_name(*visibility).to_string(), name.clone()],
        ),
        HirNode::ConstantVisibility { names, private } => Rewrite::Syms(
            if *private {
                "private_constant"
            } else {
                "public_constant"
            },
            names.clone(),
        ),
        HirNode::ModuleFunction(name) => Rewrite::Syms("module_function", vec![name.clone()]),
        HirNode::Undef(names) => Rewrite::Syms("undef_method", names.clone()),
        HirNode::ClassMethodUndef(names) => Rewrite::SingletonSyms("undef_method", names.clone()),
        // The one directive with no self-send that reproduces it: a refinement
        // is activated LEXICALLY by `using`, over the text that follows it, and
        // only the static path lays that out. A runtime `refine` send would
        // build the module and activate it nowhere.
        HirNode::Refine { target, .. } => {
            return Err(format!(
                "`refine {target}` inside a class built at runtime isn't supported (zeo \
                 limitation) -- a refinement activates lexically, which needs the enclosing \
                 class laid out at compile time"
            )
            .into());
        }
        _ => return Ok(None),
    };
    Ok(Some(match rewrite {
        Rewrite::Mixin(method, m) => {
            let arg = class_ref(hir, &m);
            runtime_self_send(hir, method, vec![arg])
        }
        Rewrite::SingletonMixin(method, m) => {
            let arg = class_ref(hir, &m);
            runtime_singleton_send(hir, method, vec![arg])
        }
        Rewrite::Syms(method, names) => {
            let args = names.into_iter().map(|n| sym_lit(hir, n)).collect();
            runtime_self_send(hir, method, args)
        }
        Rewrite::SingletonSyms(method, names) => {
            let args = names.into_iter().map(|n| sym_lit(hir, n)).collect();
            runtime_singleton_send(hir, method, args)
        }
    }))
}

fn runtime_self_send(hir: &mut Hir, name: &str, args: Vec<NodeId>) -> NodeId {
    hir.push(HirNode::Call {
        receiver: None,
        name: name.to_string(),
        args: args.into_iter().map(ArrayElem::Single).collect(),
        kwargs: Vec::new(),
        block: None,
        block_arg: None,
        safe: false,
    })
}

/// `singleton_class.<name>(args)` -- the same dispatch one level up. A class
/// body's `self` is the class, so its CLASS methods are its singleton class's
/// instance methods, which is where the `class << self` directives have to land.
fn runtime_singleton_send(hir: &mut Hir, name: &str, args: Vec<NodeId>) -> NodeId {
    let singleton = runtime_self_send(hir, "singleton_class", Vec::new());
    hir.push(HirNode::Call {
        receiver: Some(singleton),
        name: name.to_string(),
        args: args.into_iter().map(ArrayElem::Single).collect(),
        kwargs: Vec::new(),
        block: None,
        block_arg: None,
        safe: false,
    })
}

fn class_ref(hir: &mut Hir, name: &str) -> NodeId {
    hir.push(HirNode::ClassRef(name.to_string()))
}

fn sym_lit(hir: &mut Hir, name: String) -> NodeId {
    hir.push(HirNode::SymbolLit(name))
}

fn visibility_name(v: Visibility) -> &'static str {
    match v {
        Visibility::Private => "private",
        Visibility::Protected => "protected",
        Visibility::Public => "public",
    }
}

/// A nested `class C < S; body; end` (or `module`) inside a runtime class body,
/// rebuilt as a runtime `C = Class.new(S) { body }` / `C = Module.new { body }`
/// const-assignment -- an ordinary expression that lives in block position. The
/// nested body is transformed the same way, so nesting composes.
pub(super) fn runtime_nested_class(
    hir: &mut Hir,
    name: String,
    superclass: Option<String>,
    body: Vec<NodeId>,
    is_module: bool,
) -> PResult<NodeId> {
    let within = match name.strip_prefix("::") {
        Some(absolute) => absolute.to_string(),
        None => format!("::{name}"),
    };
    let frame = FrameNames::of_class(&name, is_module, within);
    let block = class_body_block(hir, body, frame, BodyClass::Unnamed)?;
    let path = crate::constpath::ConstPath::parse(&name);
    let parent = |hir: &mut Hir| Ok(superclass.as_ref().map(|name| class_ref(hir, name)));
    // An unscoped nested name belongs to whichever class this body is building
    // -- `class Sub < expr; class Inner; end; end` defines `Sub::Inner`.
    let owner = match (path.scope(), path.is_top_anchored()) {
        (Some(scope), _) => HirNode::ClassRef(scope.to_string()),
        (None, true) => HirNode::ClassRef("Object".to_string()),
        (None, false) => HirNode::SelfRef,
    };
    let base = path.base().to_string();
    let write = |hir: &mut Hir, value| match owner.clone() {
        HirNode::ClassRef(scope) => HirNode::ConstWrite {
            scope: Some(scope),
            name: base.clone(),
            value,
        },
        owner => HirNode::DynConstWrite {
            scope: hir.push(owner),
            name: base.clone(),
            value,
        },
    };
    let class = open_class(hir, owner.clone(), &base, parent, is_module, write)?;
    Ok(send(hir, class, "class_eval", Vec::new(), Some(block)))
}
