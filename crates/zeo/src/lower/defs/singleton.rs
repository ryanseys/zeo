//! The `class << self` desugar: singleton-class bodies retargeted onto
//! the enclosing class (the mentions_self rule), singleton item mapping,
//! and the self-site rewrites.

use super::*;

/// `class << obj; body; end` where no compile-time class is `obj`'s singleton:
/// `obj.singleton_class.class_eval { body }`, with the body treated as the
/// class body it is. See [`class_body_block`].
pub(crate) fn lower_singleton_class(
    result: &ruby_prism::ParseResult,
    hir: &mut Hir,
    singleton: &ruby_prism::SingletonClassNode<'_>,
) -> PResult<NodeId> {
    let recv = lower_node(result, hir, &singleton.expression())?;
    let owner = match &hir[recv] {
        HirNode::SelfRef => ".".to_string(),
        HirNode::ClassRef(name) => format!("{name}."),
        _ => String::new(),
    };
    let class = singleton_class_of(hir, recv);
    // A `class << self` in here names obj's singleton, not the enclosing
    // class's surrogate, so this ends any run of those.
    let body = hir.end_singleton_body(|hir| {
        hir.in_runtime_class_body(|hir| lower_class_body(result, hir, singleton.body(), None, None))
    })?;
    home_defs_on_singleton(hir, &body);
    let frame = FrameNames::of_singleton(&owner);
    let block = class_body_block(hir, body, frame, BodyClass::Unnamed)?;
    Ok(hir.push(HirNode::Call {
        receiver: Some(class),
        name: "class_eval".to_string(),
        args: vec![],
        kwargs: vec![],
        block: Some(block),
        block_arg: None,
        safe: false,
    }))
}

/// `class << self` written inside a run-time `eval`: the surrogate `ClassDef`
/// the emitter runs as one more `class_eval` against `self.singleton_class`
/// (`clif::eval::eval_class_def`). `None` for a body with no statements to
/// slice, which falls back on the desugar.
///
/// A snippet has no compile-time class to home a constant or a nested class
/// on -- that is what the whole-program path's surrogate is -- so the desugar
/// hoisted both onto the enclosing module and `M.constants` reported names
/// ruby does not. Handing the body back to the compiler as SOURCE, with the
/// singleton as its cref, answers every such question the way the class-body
/// path already answers it for `class Foo` in a snippet.
///
/// The lowered statements are never emitted; the body's own text is what runs.
pub(crate) fn eval_singleton_body(
    result: &ruby_prism::ParseResult,
    hir: &mut Hir,
    node: &Node<'_>,
    singleton: &ruby_prism::SingletonClassNode<'_>,
) -> PResult<Option<NodeId>> {
    let body = lower_class_body(result, hir, singleton.body(), None, None)?;
    if body.is_empty() {
        return Ok(None);
    }
    hir.push_span(crate::lower::span_of(hir, node));
    let def = hir.push(HirNode::ClassDef {
        name: SINGLETON_SURROGATE.to_string(),
        superclass: None,
        body,
        is_module: false,
    });
    hir.pop_span();
    super::record_body_text(
        hir,
        def,
        &singleton.expression(),
        singleton.body(),
        &singleton.end_keyword_loc(),
    );
    Ok(Some(def))
}

/// Maps each lowered `class << self` body node onto the ENCLOSING class (the
/// `self`-receiver singleton path in `lower_class_body_stmt`): a `def` is
/// retagged as a class method, an `include` becomes an `extend`, a constant
/// passes through, a conditional guarding definitions keeps its runtime `if`
/// with each branch mapped the same way. Recursive so a nested
/// `if defined?(Ractor); def register_scanner ...` (erb/compiler.rb) composes;
/// the branch that runs at load time defines the class method, and
/// `analyze::register_conditional_defs` makes the names visible to compile-time
/// reflection either way.
/// Whether `id`'s subtree ever consults `self` -- an explicit `self`, or a
/// receiver-less call, which sends to it. Statements that do are the only ones
/// a `class << self` body cannot simply hand to the enclosing class body:
/// `self` there is the class, not its singleton.
///
/// The walk STOPS at a definition boundary. A `def`'s body binds `self` to
/// whatever receives the call, not to the `self` in scope where the `def` was
/// written, so what it consults says nothing about where the enclosing
/// statement can run. `m = Module.new do def x; connection; end end` is the
/// shape: `connection` is the module's business, and the assignment itself is
/// self-free. A block that is NOT a method body does capture the enclosing
/// `self`, and is still walked.
fn mentions_self(hir: &Hir, id: NodeId) -> bool {
    let mut stack = vec![id];
    while let Some(n) = stack.pop() {
        match &hir[n] {
            HirNode::SelfRef | HirNode::Call { receiver: None, .. } => return true,
            HirNode::DefMethod { .. }
            | HirNode::Lambda {
                method_body: true, ..
            } => continue,
            _ => {}
        }
        hir[n].for_each_child(&mut |child| stack.push(child));
    }
    false
}

/// Whether the arguments or the block of the call `id` consult `self`. They
/// stand under the singleton class too, so naming a receiver for the call
/// itself is not enough for such a one.
fn operands_mention_self(hir: &Hir, id: NodeId) -> bool {
    let receiver = match &hir[id] {
        HirNode::Call { receiver, .. } => *receiver,
        _ => None,
    };
    let mut found = false;
    hir[id].for_each_child(&mut |child| {
        found |= Some(child) != receiver && mentions_self(hir, child);
    });
    found
}

/// Whether anything under `id` sends to an IMPLICIT self -- a receiverless
/// call. Those are the mentions that need `self` REBOUND rather than merely
/// evaluated, which for a call nested inside a block zeo cannot do.
///
/// Stops where `mentions_self` stops, and for the same reason.
fn has_implicit_self_send(hir: &Hir, id: NodeId) -> bool {
    let mut stack = vec![id];
    while let Some(n) = stack.pop() {
        match &hir[n] {
            HirNode::Call { receiver: None, .. } => return true,
            HirNode::DefMethod { .. }
            | HirNode::Lambda {
                method_body: true, ..
            } => continue,
            _ => {}
        }
        hir[n].for_each_child(&mut |child| stack.push(child));
    }
    false
}

/// Rewrites every `self` these statements EVALUATE into `self.singleton_class`
/// -- the object `self` actually denotes inside `class << self`.
///
/// This is the whole fix for a statement that consults `self` only by naming
/// it: `Mongoid.deprecate(self, :from_hash)` needs the singleton class as an
/// ARGUMENT, not as a receiver, so there is nothing to retarget and no
/// compile-time singleton class required -- 99 corpus rows behind that one
/// line. `self.default_params = {}` is the same shape through an attribute
/// assignment, which lowers to a `Seq` around a temporary and so never
/// matched the plain `self`-receiver arm.
///
/// Stops at a definition boundary for the reason `mentions_self` does: a
/// `self` inside a `def` is that method's future RECEIVER, not the singleton
/// class (oracle: `class << self; def who = self; end` makes `Foo.who` answer
/// `Foo`, not `#<Class:Foo>`).
fn retarget_self_to_singleton(hir: &mut Hir, id: NodeId) {
    // In place, so every parent's `NodeId` still points at the right node: the
    // `self` BECOMES the `singleton_class` call, over a fresh receiver.
    for site in evaluated_self_sites(hir, id) {
        let me = hir.push(HirNode::SelfRef);
        hir[site] = singleton_class_node(me);
        hir.singleton_reads.insert(site);
    }
}

/// Records what `method`, a `def` of a `class << self` body, holds that asks
/// where a `def` lands. See [`Hir::singleton_homed`].
fn home_on_singleton(hir: &mut Hir, method: NodeId) {
    let mut stack = Vec::new();
    hir[method].for_each_child(&mut |child| stack.push(child));
    while let Some(n) = stack.pop() {
        let asks = match &hir[n] {
            HirNode::ClassDef { .. } => continue,
            HirNode::DefMethod {
                is_class_method, ..
            } => !is_class_method,
            HirNode::Call {
                receiver: None,
                name,
                ..
            } => name == "eval" || name == "binding",
            _ => false,
        };
        if asks {
            hir.singleton_homed.insert(n);
        }
        hir[n].for_each_child(&mut |child| stack.push(child));
    }
}

/// [`home_on_singleton`] for every method a `class << obj` body defines.
fn home_defs_on_singleton(hir: &mut Hir, body: &[NodeId]) {
    for &id in body {
        match &hir[id] {
            HirNode::DefMethod {
                is_class_method: false,
                ..
            } => home_on_singleton(hir, id),
            HirNode::If {
                then_body,
                else_body,
                ..
            } => {
                let branches = [then_body.clone(), else_body.clone()].concat();
                home_defs_on_singleton(hir, &branches);
            }
            _ => {}
        }
    }
}

/// Every `self` under `id` that is EVALUATED here -- the sites
/// [`retarget_self_to_singleton`] and its `class << obj` counterpart rewrite.
/// Stops at a definition boundary for the reason `mentions_self` does.
fn evaluated_self_sites(hir: &Hir, id: NodeId) -> Vec<NodeId> {
    let mut stack = vec![id];
    let mut sites = Vec::new();
    while let Some(n) = stack.pop() {
        match &hir[n] {
            HirNode::SelfRef => {
                sites.push(n);
                continue;
            }
            HirNode::DefMethod { .. }
            | HirNode::Lambda {
                method_body: true, ..
            } => continue,
            _ => {}
        }
        hir[n].for_each_child(&mut |child| stack.push(child));
    }
    sites
}

/// Whether `id` reads or writes an ivar at THIS level -- the statements
/// [`retarget_ivars_to_singleton`] has to rewrite.
fn names_an_ivar(hir: &Hir, id: NodeId) -> bool {
    !evaluated_ivar_sites(hir, id).is_empty()
}

/// Rewrites every ivar under `id` onto `recv.singleton_class`, in place.
///
/// An `@x` named in a `class << X` body belongs to X's SINGLETON CLASS, which
/// is a different object from X -- so the `attr_accessor` written beside it
/// does NOT read what the body wrote (oracle-verified). Every ivar form is
/// mapped, not only the two bare statement forms: otherwise `@echo = @seen`
/// reads the wrong object and `@n += 1` raises on nil.
///
/// `build_recv` mints a fresh receiver per site, the same rule (and the same
/// side-effecting-receiver caveat) as every other rebinding here.
fn retarget_ivars_to_singleton(
    hir: &mut Hir,
    id: NodeId,
    mut build_recv: impl FnMut(&mut Hir) -> NodeId,
) {
    for site in evaluated_ivar_sites(hir, id) {
        let recv = build_recv(hir);
        let singleton = singleton_class_of(hir, recv);
        // `IvarRead`/`IvarWrite` carry the BARE name; the reflection methods
        // want the sigil.
        let (verb, name, args) = match &hir[site] {
            HirNode::IvarRead(name) => ("instance_variable_get", name.clone(), None),
            HirNode::IvarWrite(name, value) => {
                ("instance_variable_set", name.clone(), Some(*value))
            }
            _ => unreachable!("evaluated_ivar_sites yields only ivar nodes"),
        };
        let sym = hir.push(HirNode::SymbolLit(format!("@{name}")));
        let mut call_args = vec![ArrayElem::Single(sym)];
        call_args.extend(args.map(ArrayElem::Single));
        hir[site] = HirNode::Call {
            receiver: Some(singleton),
            name: verb.to_string(),
            args: call_args,
            kwargs: vec![],
            block: None,
            block_arg: None,
            safe: false,
        };
    }
}

/// Every ivar node under `id` that is READ OR WRITTEN here. Stops at a
/// definition boundary for the reason [`evaluated_self_sites`] does: a `def`
/// body's ivars belong to whatever `self` it runs against.
fn evaluated_ivar_sites(hir: &Hir, id: NodeId) -> Vec<NodeId> {
    let mut stack = vec![id];
    let mut sites = Vec::new();
    while let Some(n) = stack.pop() {
        match &hir[n] {
            HirNode::IvarRead(_) | HirNode::IvarWrite(..) => sites.push(n),
            HirNode::DefMethod { .. }
            | HirNode::Lambda {
                method_body: true, ..
            } => continue,
            _ => {}
        }
        hir[n].for_each_child(&mut |child| stack.push(child));
    }
    sites
}

/// The singleton class of `recv`, which every singleton rebinding is built from.
fn singleton_class_of(hir: &mut Hir, recv: NodeId) -> NodeId {
    let read = hir.push(singleton_class_node(recv));
    hir.singleton_reads.insert(read);
    read
}

/// [`singleton_class_of`] for a node that already has its id. The caller
/// records it in [`Hir::singleton_reads`].
fn singleton_class_node(recv: NodeId) -> HirNode {
    HirNode::Call {
        receiver: Some(recv),
        name: "singleton_class".to_string(),
        args: vec![],
        kwargs: vec![],
        block: None,
        block_arg: None,
        safe: false,
    }
}

/// The names of an all-literal-symbol argument list (`:a, :b`), or `None` when
/// any argument is computed -- a directive zeo can only serve at run time.
fn literal_symbol_args(hir: &Hir, args: &[ArrayElem]) -> Option<Vec<String>> {
    if args.is_empty() {
        return None;
    }
    args.iter()
        .map(|a| match a {
            ArrayElem::Single(id) => match &hir[*id] {
                HirNode::SymbolLit(s) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn define_singleton_method_call(
    hir: &mut Hir,
    recv: NodeId,
    name: String,
    params: Params,
    body: Vec<NodeId>,
) -> NodeId {
    let lambda = hir.push(HirNode::Lambda {
        params: Box::new(params),
        body,
        method_body: true,
    });
    // This lambda IS a `def`'s body, so ruby labels its frame after the
    // method rather than as a block. See `Hir::singleton_def_names`.
    hir.singleton_def_names.insert(lambda, name.clone());
    let sym = hir.push(HirNode::SymbolLit(name));
    hir.push(HirNode::Call {
        receiver: Some(recv),
        name: "define_singleton_method".to_string(),
        args: vec![ArrayElem::Single(sym), ArrayElem::Single(lambda)],
        kwargs: vec![],
        block: None,
        block_arg: None,
        safe: false,
    })
}

fn own_singleton_class(hir: &mut Hir) -> NodeId {
    let me = hir.push(HirNode::SelfRef);
    let recv = singleton_class_of(hir, me);
    // Ruby writes these calls with NO receiver at all -- this one exists only
    // because zeo rebinds the statement rather than re-homing `self`. Record
    // it so the visibility checks keep treating the call as the FCALL it is;
    // otherwise a `private` singleton method called by its own body's DSL
    // (lita's `define_deprecated_class_method`) raises NoMethodError.
    hir.mark_implicit_self_receiver(recv);
    recv
}

pub(super) fn map_class_self_items(
    hir: &mut Hir,
    ids: &[NodeId],
    out: &mut Vec<NodeId>,
) -> PResult<()> {
    // Classify without holding the `&hir[id]` borrow across the mutations below.
    enum Item {
        Method,
        ClassAlias,
        Passthrough,
        Extend(String),
        ClassPrepend(String),
        ClassUndef(Vec<String>),
        ClassVisibility(String, crate::hir::Visibility),
        ExtendSingleton(String),
        /// A statement naming an ivar ANYWHERE under it -- see
        /// `retarget_ivars_to_singleton`.
        SingletonIvars,
        /// A `def self.x` written in the singleton body -- a method of the
        /// singleton's OWN singleton. See the `DefMethod` arm below.
        MetaMethod(String, Params, Vec<NodeId>),
        SingletonSelf,
        SelfSend,
        /// Runs unchanged once every `self` it names is rewritten to
        /// `self.singleton_class` -- see `retarget_self_to_singleton`.
        RetargetSelf,
        /// Runs as a statement of the SINGLETON's own class body, which is
        /// where ruby runs it -- see the `SingletonBody` arm.
        SingletonBody,
        Cond(NodeId, Vec<NodeId>, Vec<NodeId>),
        Guarded(
            Vec<NodeId>,
            Vec<crate::hir::RescueClause>,
            Option<Vec<NodeId>>,
            Option<Vec<NodeId>>,
        ),
    }
    for &id in ids {
        let item = match &hir[id] {
            // A `def self.x` HERE is one level further up: it defines a method
            // on `#<Class:#<Class:K>>`, reached as `K.singleton_class.x`.
            // Retagging it like a plain `def` put it one level too LOW, which
            // answered `K.x` -- where ruby raises NoMethodError -- and left
            // `K.singleton_class.x` undefined. The singleton class is an
            // ordinary object at run time, so the def is a per-object
            // singleton method ON it, exactly as `class << obj` spells one.
            HirNode::DefMethod {
                name,
                params,
                body,
                is_class_method: true,
                ..
            } => Item::MetaMethod(name.clone(), (**params).clone(), body.clone()),
            HirNode::DefMethod { .. } => Item::Method,
            // `alias new old` here aliases a SINGLETON method (`class <<
            // self; alias split shellsplit`) -- retag it so analyze/mro
            // resolve it against `own_class_methods`. A same-body target
            // was already cloned as a class-method `DefMethod` by
            // `push_alias` (it preserves `is_class_method`); only a
            // cross-body/inherited source reaches here as an `AliasMethod`.
            HirNode::AliasMethod { .. } => Item::ClassAlias,
            HirNode::ConstWrite { .. } => Item::Passthrough,
            // A `class`/`module` written here belongs to the SINGLETON class
            // (`IRB::Color`'s `class << self; class ColorizeVisitor <
            // Prism::Visitor`). It passes through unchanged and the caller
            // wraps it in the surrogate reopen, exactly as it wraps a
            // constant -- `homes_on_the_singleton` names the pair. The
            // singleton methods beside it still reach it by bare name (the
            // surrogate is their lexical home), and `M::ColorizeVisitor`
            // raises, which is what ruby answers.
            HirNode::ClassDef { .. } => Item::Passthrough,
            // A `@@x` inside `class << self` belongs to the ENCLOSING class,
            // not the singleton: cvar lookup walks past singleton crefs (see
            // `Hir::cvar_is_toplevel`), so passing the node through to the
            // class body is both the simplest and the correct mapping.
            HirNode::ClassVarWrite(..) | HirNode::ClassVarRead(_) => Item::Passthrough,
            HirNode::Include(m) => Item::Extend(m.clone()),
            // `extend M` here mixes M into the singleton's OWN singleton, one
            // level further out than any compile-time ancestry zeo models. It
            // is written for its macros (`extend Forwardable` so the
            // `def_delegators` beside it resolves), so it becomes the runtime
            // `self.singleton_class.extend(M)` real Ruby performs, and the
            // macro call lands on the same receiver.
            HirNode::Extend(m) => Item::ExtendSingleton(m.clone()),
            // `prepend M` here mixes M into the SINGLETON class, so its
            // instance methods become the enclosing class's class methods
            // ahead of its own `def self.x` -- google-protobuf's
            // `TypeSafety`, debug's `ForkInterceptor`. The singleton half of
            // `Include`'s mapping just above, and the exact equivalent of the
            // `C.singleton_class.prepend(M)` call form.
            HirNode::Prepend(m) => Item::ClassPrepend(m.clone()),
            // `undef :m` / `undef_method :m` here retires a CLASS method,
            // inherited ones included (optparse's `undef_method :options`).
            HirNode::Undef(names) => Item::ClassUndef(names.clone()),
            // `private :m` naming a method this body does NOT define is the
            // singleton half of `MethodVisibility` -- i.e. exactly
            // `private_class_method :m` on the enclosing class. (A name the
            // body DOES define was already marked in place on its `DefMethod`,
            // which the retag above carries to the class-method side.)
            HirNode::MethodVisibility { name, visibility } => {
                Item::ClassVisibility(name.clone(), *visibility)
            }
            // A conditional guarding class-method defs (erb/compiler.rb's
            // `class << self; if defined?(Ractor); def register_scanner ...`):
            // map each branch the same way and KEEP the runtime `if`, so the
            // branch that executes at load time defines the class method.
            HirNode::If {
                cond,
                then_body,
                else_body,
            } => Item::Cond(*cond, then_body.clone(), else_body.clone()),
            // A `begin/rescue` guarding class-method definitions -- securerandom
            // picks its `gen_random` implementation this way (`begin;
            // Random.urandom(1); alias gen_random gen_random_urandom; rescue
            // RuntimeError; require "openssl"; ...`). Map every clause the same
            // way and keep the runtime control flow, exactly as the `if` above.
            HirNode::Begin {
                body,
                rescues,
                else_body,
                ensure_body,
            } => Item::Guarded(
                body.clone(),
                rescues.clone(),
                else_body.clone(),
                ensure_body.clone(),
            ),
            // An `@x = v` here writes an ivar of the SINGLETON class, which is
            // a DIFFERENT object from the class -- so the `attr_accessor`
            // written beside it does not read what this wrote (oracle-verified:
            // `class << self; @slack = "x"; attr_accessor :slack; end` leaves
            // `Foo.slack` nil). Writing it on `self.singleton_class` keeps both
            // halves of that: the accessor still answers nil, and a direct
            // `Foo.singleton_class.instance_variable_get(:@slack)` answers what
            // was written.
            _ if names_an_ivar(hir, id) => Item::SingletonIvars,
            // `private_constant :X` names a constant of the SINGLETON class,
            // and zeo hoists such a constant into the enclosing class (the
            // `ConstWrite` passthrough above). Passing the directive through
            // WITH it keeps the pair together: `Foo::X` then raises NameError,
            // which is what real Ruby answers too -- there the constant never
            // lived on `Foo` at all. csv's `class << self; ON_WINDOWS = ...;
            // private_constant :ON_WINDOWS`.
            HirNode::ConstantVisibility { .. } => Item::Passthrough,
            // Any other call runs with the SINGLETON class as `self` -- the
            // DSL half of `class << self; extend Forwardable; def_delegators
            // :@config, :timeout`, where the macro defines instance methods of
            // the singleton, i.e. class methods of the enclosing class. Rebind
            // it onto `self.singleton_class` so it reaches the receiver real
            // Ruby gives it, exactly as `desugar_singleton_items` does for the
            // per-object `class << obj` form. Dropping these silently defined
            // nothing at all (fileutils' `public(*METHODS)`, memoist's
            // `memoize`, `Gem::Deprecate`'s `deprecate`).
            // `undef_method :m` is the `undef` keyword by another name, and the
            // corpus writes it far more often (optparse, rspec-mocks). Taking
            // it at compile time is what actually retires the CLASS method: as
            // a runtime send it would only tombstone the singleton, which
            // statically-resolved `Foo.m` call sites never consult.
            HirNode::Call {
                receiver: None,
                name,
                args,
                kwargs,
                block: None,
                block_arg: None,
                ..
            } if name == "undef_method"
                && kwargs.is_empty()
                && let Some(names) = literal_symbol_args(hir, args) =>
            {
                Item::ClassUndef(names)
            }
            HirNode::Call { receiver: None, .. } if !operands_mention_self(hir, id) => {
                Item::SelfSend
            }
            // An explicit `self` receiver is the singleton class here too.
            HirNode::Call {
                receiver: Some(r), ..
            } if matches!(hir[*r], HirNode::SelfRef) && !operands_mention_self(hir, id) => {
                Item::SelfSend
            }
            // A call on any OTHER receiver doesn't depend on `self` at all
            // (backports' `class << self; attr_accessor :warned;
            // Backports.warned = {}`), so it runs unchanged at this position --
            // PROVIDED nothing under it reaches for `self` either. An argument
            // or a nested receiver can (`Foo.bar(baz)`, treetop's
            // `included_modules - Object.included_modules`), and passing one of
            // those through unchanged would retarget it at the enclosing class
            // and answer silently wrong.
            HirNode::Call { .. } if !mentions_self(hir, id) => Item::Passthrough,
            // `class << self; self; end` -- the idiom whose VALUE is the
            // singleton class (`SINGLETON = class << self; self; end`).
            HirNode::SelfRef => Item::SingletonSelf,
            // Anything else runs unchanged IF it never consults `self`: it
            // then means the same thing in the enclosing class body, at the
            // same position. backports' `Backports.warned = {}` is this --
            // an attribute assignment, which lowering expands into a `Seq`
            // around a temporary. A statement that DOES reach for `self`
            // would silently retarget the enclosing class, so it is rejected.
            _ if !mentions_self(hir, id) => Item::Passthrough,
            // It consults `self`, but only by NAMING it -- there is no
            // receiverless send anywhere under it, so nothing needs a receiver
            // rebound and no compile-time singleton class is required. The
            // `self` just has to evaluate to the right object, and
            // `self.singleton_class` in the enclosing class body IS that
            // object. `Mongoid.deprecate(self, :from_hash)` is 99 corpus rows
            // of exactly this.
            _ if !has_implicit_self_send(hir, id) => Item::RetargetSelf,
            // It sends to an implicit `self` somewhere zeo cannot rewrite a
            // receiver -- inside a block, whose body runs with the singleton
            // as `self`. Run the statement where ruby runs it instead.
            _ => Item::SingletonBody,
        };
        match item {
            Item::Method => {
                hir.set_method_is_class_method(id);
                home_on_singleton(hir, id);
                out.push(id);
            }
            Item::ClassAlias => {
                hir.set_alias_is_class_method(id);
                out.push(id);
            }
            Item::MetaMethod(mname, params, body) => {
                let recv = own_singleton_class(hir);
                out.push(define_singleton_method_call(hir, recv, mname, params, body));
            }
            Item::Passthrough => out.push(id),
            Item::Extend(m) => out.push(hir.push(HirNode::Extend(m))),
            Item::ClassPrepend(m) => out.push(hir.push(HirNode::ClassMethodPrepend(m))),
            Item::ClassUndef(names) => out.push(hir.push(HirNode::ClassMethodUndef(names))),
            Item::ClassVisibility(name, visibility) => {
                out.push(hir.push(HirNode::ClassMethodVisibility { name, visibility }))
            }
            Item::ExtendSingleton(m) => {
                let singleton = own_singleton_class(hir);
                let module = hir.push(HirNode::ClassRef(m));
                out.push(hir.push(HirNode::Call {
                    receiver: Some(singleton),
                    name: "extend".to_string(),
                    args: vec![ArrayElem::Single(module)],
                    kwargs: vec![],
                    block: None,
                    block_arg: None,
                    safe: false,
                }));
            }
            Item::SingletonIvars => {
                retarget_ivars_to_singleton(hir, id, |hir| hir.push(HirNode::SelfRef));
                out.push(id);
            }
            Item::SingletonSelf => {
                let singleton = own_singleton_class(hir);
                out.push(singleton);
            }
            Item::Guarded(body, rescues, else_body, ensure_body) => {
                let mut mapped_body = Vec::with_capacity(body.len());
                map_class_self_items(hir, &body, &mut mapped_body)?;
                let mut mapped_rescues = Vec::with_capacity(rescues.len());
                for r in rescues {
                    let mut rbody = Vec::with_capacity(r.body.len());
                    map_class_self_items(hir, &r.body, &mut rbody)?;
                    mapped_rescues.push(crate::hir::RescueClause { body: rbody, ..r });
                }
                let map_opt = |hir: &mut Hir, b: Option<Vec<NodeId>>| -> PResult<_> {
                    b.map(|b| {
                        let mut out = Vec::with_capacity(b.len());
                        map_class_self_items(hir, &b, &mut out)?;
                        Ok(out)
                    })
                    .transpose()
                };
                let else_body = map_opt(hir, else_body)?;
                let ensure_body = map_opt(hir, ensure_body)?;
                out.push(hir.push(HirNode::Begin {
                    body: mapped_body,
                    rescues: mapped_rescues,
                    else_body,
                    ensure_body,
                }));
            }
            Item::SelfSend => {
                let singleton = own_singleton_class(hir);
                if let HirNode::Call { receiver, .. } = &mut hir[id] {
                    *receiver = Some(singleton);
                }
                out.push(id);
            }
            Item::RetargetSelf => {
                retarget_self_to_singleton(hir, id);
                out.push(id);
            }
            // The statement becomes the body of a REOPEN of the singleton's
            // own class, spliced in AT ITS POSITION.
            //
            // This is CRuby's structure rather than a workaround for it:
            // `NODE_SCLASS` compiles to `NEW_CHILD_ISEQ(..., ISEQ_TYPE_CLASS)`,
            // a child iseq whose `self` is the singleton class object, so a
            // block created inside sees that `self` for free. A zeo class body
            // already runs with `self` bound to its own class, and
            // `zeo_rt::register_singleton_surrogate` already makes this
            // particular class BE `Foo.singleton_class` at run time -- so
            // `define_method` inside it installs an instance method of the
            // singleton, i.e. a class method of `Foo`, which is exactly what
            // ruby does.
            //
            // In place, one reopen per statement, rather than collected into
            // one body at the front: a singleton body's statements run in
            // SOURCE order, and `singleton_method_added` fires for a
            // `define_method`'d name exactly as for a `def` -- so the
            // interleaving is observable, not cosmetic. Oracle-pinned in
            // `test/gaps/a_singleton_body_statement_that_defines_methods_at_runtime.rb`.
            Item::SingletonBody => {
                // Carry the statement's own span onto the reopen: a class body
                // takes its backtrace frame from its definition node's
                // location, so a span-less one is emitted with NO frame at all
                // and the singleton's frame goes missing from every backtrace
                // raised inside it.
                let span = hir.span(id).unwrap_or(crate::hir::Span::SYNTH);
                hir.push_span(span);
                let def = hir.push(HirNode::ClassDef {
                    name: SINGLETON_SURROGATE.to_string(),
                    superclass: None,
                    body: vec![id],
                    is_module: false,
                });
                hir.pop_span();
                out.push(def);
            }
            Item::Cond(cond, then_body, else_body) => match eval_static_class_self_guard(hir, cond)
            {
                // A statically-decidable version/`defined?` guard: register ONLY
                // the taken branch's class methods, exactly the branch real Ruby
                // runs. (A runtime `if` would leave BOTH branches registered and
                // static dispatch would resolve to the last-wins body -- wrong
                // when the branches differ, e.g. erb's Ractor vs non-Ractor
                // `register_scanner`.)
                Some(true) => map_class_self_items(hir, &then_body, out)?,
                Some(false) => map_class_self_items(hir, &else_body, out)?,
                // Runtime-dependent guard: keep the `if` and map each branch
                // (best-effort -- the guard genuinely can't be decided here).
                None => {
                    let mut then_out = Vec::with_capacity(then_body.len());
                    map_class_self_items(hir, &then_body, &mut then_out)?;
                    let mut else_out = Vec::with_capacity(else_body.len());
                    map_class_self_items(hir, &else_body, &mut else_out)?;
                    out.push(hir.push(HirNode::If {
                        cond,
                        then_body: then_out,
                        else_body: else_out,
                    }));
                }
            },
        }
    }
    Ok(())
}

/// Marks every `DefMethod` in a constant-bearing `class << self` body
/// (recursing into kept conditional branches) -- see
/// `NodeFlag::SINGLETON_BODY_DEF`.
pub(super) fn tag_singleton_body_defs(hir: &mut Hir, ids: &[NodeId]) {
    for &id in ids {
        match &hir[id] {
            HirNode::DefMethod { .. } => {
                hir.set_flag(id, crate::hir::NodeFlag::SINGLETON_BODY_DEF);
            }
            HirNode::If {
                then_body,
                else_body,
                ..
            } => {
                let (t, e) = (then_body.clone(), else_body.clone());
                tag_singleton_body_defs(hir, &t);
                tag_singleton_body_defs(hir, &e);
            }
            _ => {}
        }
    }
}

/// The Ruby version zeo targets -- kept in lockstep with `zeo_rt::bootstrap`'s
/// `VERSION` (the value of the runtime `RUBY_VERSION` constant). Mirrors the
/// loader's hardcoded `RUBY_ENGINE`: zeo compiles to one fixed target, so a
/// `RUBY_VERSION`-gated definition is statically decidable.
pub(super) const TARGET_RUBY_VERSION: &str = "4.0.6";

/// Toplevel constants zeo's runtime ALWAYS defines, so `defined?(C)` is
/// statically true. Used to pick the live branch of a feature-probe like
/// erb/compiler.rb's `if defined?(Ractor)`. Extend as more `defined?`-gated
/// definitions surface in the require graph.
pub(super) const ALWAYS_DEFINED_CONSTS: &[&str] = &["Ractor"];
