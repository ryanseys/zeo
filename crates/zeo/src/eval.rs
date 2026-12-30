//! The real compiler behind a run-time `eval`.
//!
//! `zeo_rt` cannot depend on the compiler, so it declares the seam
//! (`zeo_rt::eval::EvalCompiler`) and this module reaches down into it.
//! One snippet = one front-end run + one `JITModule`, kept for the
//! process's life exactly as CRuby keeps an eval's iseq.
//!
//! **A refusal is loud.** `eval` answers `None` only for a shape this
//! compiler would lower INCORRECTLY, and the caller then raises. There is
//! no interpreter behind it, so a silent wrong answer has nowhere to hide.
//! The refusals are shapes that would COMPILE and be wrong, not shapes the
//! emitter rejects -- a rejection is already an error the caller reports.

use crate::hir::HirNode;
use std::collections::HashMap;
use std::sync::Mutex;
use zeo_rt::capi::procs::Cell;
use zeo_rt::eval::{EvalCompiler, EvalFn, EvalRequest};
use zeo_rt::{RubyValue, Signal};

/// Install this compiler as the runtime's evaluator. Called by the `zeo`
/// binary at startup, and by an emitted program whose `ProgramDesc`
/// carries the installer.
pub fn install() {
    zeo_rt::eval::install(&Jit);
    // The same compiler, reached from the load path: a file the front end
    // could not resolve at compile time is compiled where it is FOUND, by
    // the machinery an `eval` already carries.
    zeo_rt::features::install_unit_compiler(&Jit);
}

/// The installer an emitted program's `ProgramDesc.eval_install` names.
///
/// # Safety
/// Called once, from `zeo_rt_main`'s bootstrap, before any Ruby runs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_eval_install() {
    install();
}

struct Jit;

impl EvalCompiler for Jit {
    fn prepare(&self, req: &EvalRequest<'_>, home: bool) -> zeo_rt::eval::PrepareStatus {
        use zeo_rt::eval::PrepareStatus;
        let inputs = inputs_for(req, Some(home));
        let key = key_of(&inputs);
        if CACHE
            .lock()
            .expect("the eval cache is never poisoned")
            .get_or_insert_with(HashMap::default)
            .contains_key(&key)
        {
            return PrepareStatus::Ready;
        }
        {
            let mut guard = PREPARED
                .lock()
                .expect("the prepare state is never poisoned");
            let st = guard.get_or_insert_with(Default::default);
            if st.failed.contains(&key) {
                return PrepareStatus::Failed;
            }
            if st.in_flight.contains(&key) {
                return PrepareStatus::Compiling;
            }
            st.in_flight.insert(key.clone());
        }
        // The worker touches no Ruby object -- `BuildInputs` carries none by
        // construction, and everything `build` shares (the interner, the
        // reservation counters, this cache) is independently synchronized --
        // so, like the GVL preemption timer and the Linux real-main thread,
        // this spawn keeps the sole-thread claim intact: no
        // `gvl::note_thread_spawn()`, deliberately. The scan test in this
        // file holds every spawn here to that classification.
        let spawned = std::thread::Builder::new()
            .name("zeo-eval-compile".into())
            .stack_size(crate::COMPILE_STACK_SIZE)
            .spawn(move || {
                let key = key_of(&inputs);
                match build(&inputs) {
                    Ok(c) => {
                        let compiled: &'static Compiled = Box::leak(Box::new(c));
                        // CACHE first, THEN the in-flight clear: a poller
                        // must never observe "neither".
                        CACHE
                            .lock()
                            .expect("the eval cache is never poisoned")
                            .get_or_insert_with(HashMap::default)
                            .insert(key.clone(), compiled);
                        let mut guard = PREPARED
                            .lock()
                            .expect("the prepare state is never poisoned");
                        guard
                            .get_or_insert_with(Default::default)
                            .in_flight
                            .remove(&key);
                    }
                    Err(_) => {
                        let mut guard = PREPARED
                            .lock()
                            .expect("the prepare state is never poisoned");
                        let st = guard.get_or_insert_with(Default::default);
                        st.failed.insert(key.clone());
                        st.in_flight.remove(&key);
                    }
                }
            });
        match spawned {
            Ok(_) => PrepareStatus::Compiling,
            Err(_) => {
                // The key goes back so a later call can retry the spawn.
                let mut guard = PREPARED
                    .lock()
                    .expect("the prepare state is never poisoned");
                guard
                    .get_or_insert_with(Default::default)
                    .in_flight
                    .remove(&key);
                PrepareStatus::Unsupported
            }
        }
    }

    fn eval(&self, req: &EvalRequest<'_>) -> Result<RubyValue, Signal> {
        match compiled_for(req) {
            Ok(c) => run(req, c),
            // Source prism refuses is the PROGRAM's error, not a compiler
            // limit: `eval("1 +")` raises a catchable `SyntaxError`.
            Err(Refusal::Syntax(msg)) => Err(zeo_rt::eval::syntax_error(msg)),
            Err(Refusal::SyntaxAt(msg, row)) => Err(zeo_rt::eval::syntax_error_at(msg, row)),
            // A shape zeo declines. It raises rather than answering
            // approximately -- CRuby-identical or nothing, which is the
            // same contract a program's compile has.
            Err(Refusal::NotCompiled(why)) => Err(zeo_rt::eval::not_compiled(why)),
        }
    }
}

impl zeo_rt::features::UnitCompiler for Jit {
    fn load(&self, source: &str, path: &str, box_id: u32) -> Result<RubyValue, Signal> {
        // A file loaded at RUN time is one more top-level scope: its `def`s
        // land on `Object`, its classes mint, its constants belong to the
        // box's top level, and its own `require`s come straight back to the
        // load path. That is exactly what the eval seam already does for a
        // snippet whose `self` is main -- the only difference is the NAME,
        // which is the file's own, so `__FILE__` and every backtrace row
        // inside it say where the code really is.
        zeo_rt::eval::eval_string_located(
            source,
            zeo_rt::main_object(),
            box_id,
            zeo_rt::eval::EvalMode::Caller,
            Some(path),
            Some(1),
        )
    }
}

/// Why a snippet did not run through this compiler.
enum Refusal {
    /// The source does not parse -- the snippet's own `SyntaxError`.
    Syntax(String),
    /// The source parses but does not COMPILE where it was called from
    /// (`Invalid yield`): a `SyntaxError` whose backtrace is the eval's
    /// own location, because no frame of the snippet ever ran.
    SyntaxAt(String, String),
    /// A shape zeo declines: a `NotImplementedError` naming it.
    NotCompiled(String),
}

impl From<String> for Refusal {
    fn from(why: String) -> Refusal {
        Refusal::NotCompiled(why)
    }
}

/// A codegen refusal's text as the raised `NotImplementedError` carries
/// it: the location the error's span points at re-appended as
/// ` ({file}:{line})`. The emitter does not write the location into the
/// message -- it travels as a span -- so the one boundary that turns the
/// error into a Ruby exception adds it here, where the compiler's file
/// table is still alive.
fn located_message(
    err: crate::diagnostics::clif::CodegenError,
    analyzed: &crate::analyze::Analyzed,
) -> String {
    let at = err
        .span
        .and_then(|s| {
            let f = analyzed.compiler.hir.files.get(s.file.0 as usize)?;
            let upto = (s.start as usize).min(f.source.len());
            Some(format!(" ({}:{})", f.name, f.line_at(upto as u32)))
        })
        .unwrap_or_default();
    format!("{}{at}", err.message)
}

/// One compiled snippet: the entry's address, and the locals it wants a
/// cell for, in the order its entry loads them.
struct Compiled {
    entry: usize,
    cells: Vec<String>,
    /// The regexp-literal sites this snippet minted, as `(base, count)`.
    /// Ruby parses an eval's source again on every eval, so its literals are
    /// new objects each time; the compile is cached here, so [`run`] clears
    /// these sites instead.
    regexp_sites: (u32, u32),
    /// What ruby warns about each time it parses this source.
    warnings: Vec<String>,
}

/// Everything `build` reads, owned and `Send`: captured ON THE CALLER, so
/// the per-fiber thread-locals (`has_home`, the caller cref) and the
/// binding-derived names are read where they are true, and a worker can
/// compile without them. Carrying no `RubyValue` is the invariant that
/// keeps the worker off every sole-thread fast path.
struct BuildInputs {
    src: String,
    file: String,
    line: u32,
    label: &'static str,
    box_id: u32,
    mode: u8,
    scope_names: Vec<String>,
    cref_chain: Vec<u32>,
    cref_name: Option<String>,
    has_binding: bool,
    has_home: bool,
    loaded_features: Vec<String>,
}

/// The compile inputs as the caller sees them. `home_override` is
/// `Zeo::Eval.prepare` declaring the FUTURE eval site's `has_home`; the
/// real eval reads this thread's own.
fn inputs_for(req: &EvalRequest<'_>, home_override: Option<bool>) -> BuildInputs {
    let (chain, name) = zeo_rt::eval::cref_of(req);
    BuildInputs {
        src: req.src.to_string(),
        file: req.file.to_string(),
        line: req.line,
        label: req.label,
        box_id: req.box_id,
        mode: mode_byte(req.mode),
        // The names the caller's scope already carries: a snippet that only
        // READS one of them arrives as a vcall (prism parsed it alone), so
        // the cell has to exist whether or not the source assigns it.
        scope_names: req.binding.map(|b| b.local_names()).unwrap_or_default(),
        cref_chain: chain.iter().map(|c| c.0).collect(),
        cref_name: name,
        has_binding: req.binding.is_some(),
        // Whether a `yield` written here is legal at all -- a compile-time
        // question in CRuby, and a property of the CALLER, so the same
        // source compiled from a method and from the top level are two
        // different compiles.
        has_home: home_override.unwrap_or_else(zeo_rt::eval::has_home),
        // A `require` of a file the program already loaded must splice
        // nothing. Only a source that can require pays for the snapshot.
        loaded_features: if req.src.contains("require") || req.src.contains("autoload") {
            zeo_rt::eval::loaded_features(req.box_id)
        } else {
            Vec::new()
        },
    }
}

/// Keyed by everything the lowering depends on. The cell list is part of
/// it because the entry loads its locals BY INDEX: the same source under a
/// Binding with different names is a different function. `file`/`line`/
/// `label` are baked into the artifact (`__FILE__`, backtrace rows, the
/// frame label), so they key it too. The loaded features decide which
/// `require`s splice, so they key it as well.
type Key = (
    String,
    u32,
    Vec<String>,
    u8,
    Vec<u32>,
    bool,
    String,
    u32,
    &'static str,
    Vec<String>,
);

fn key_of(i: &BuildInputs) -> Key {
    (
        i.src.clone(),
        i.box_id,
        i.scope_names.clone(),
        i.mode,
        i.cref_chain.clone(),
        i.has_home,
        i.file.clone(),
        i.line,
        i.label,
        i.loaded_features.clone(),
    )
}

static CACHE: Mutex<Option<HashMap<Key, &'static Compiled>>> = Mutex::new(None);

/// What `Zeo::Eval.prepare` tracks beside the cache: the keys a worker is
/// compiling, and the keys whose compile REFUSED (the paired eval then
/// re-parses cheaply and raises the true error).
#[derive(Default)]
struct PrepareState {
    in_flight: std::collections::HashSet<Key>,
    failed: std::collections::HashSet<Key>,
}

static PREPARED: Mutex<Option<PrepareState>> = Mutex::new(None);

fn compiled_for(req: &EvalRequest<'_>) -> Result<&'static Compiled, Refusal> {
    let inputs = inputs_for(req, None);
    let key = key_of(&inputs);
    if let Some(&c) = CACHE
        .lock()
        .expect("the eval cache is never poisoned")
        .get_or_insert_with(HashMap::default)
        .get(&key)
    {
        return Ok(c);
    }
    let compiled: &'static Compiled = Box::leak(Box::new(build(&inputs)?));
    CACHE
        .lock()
        .expect("the eval cache is never poisoned")
        .get_or_insert_with(HashMap::default)
        .insert(key, compiled);
    Ok(compiled)
}

/// `EvalMode` as the byte the emitter and `zeo_rt_eval_define` speak.
fn mode_byte(mode: zeo_rt::eval::EvalMode) -> u8 {
    match mode {
        zeo_rt::eval::EvalMode::Caller => 0,
        zeo_rt::eval::EvalMode::ClassEval => 1,
        zeo_rt::eval::EvalMode::InstanceEval => 2,
    }
}

fn build(inputs: &BuildInputs) -> Result<Compiled, Refusal> {
    // The cref is a RUN-TIME class, so it travels as its id: the fresh
    // compiler below has no entry for it, and every static fold stands
    // down for that reason (`Fx::eval_cref`). `Object` needs none of it --
    // its table IS the top level, which a snippet already searches.
    // Captured into `inputs` on the CALLER -- a worker's thread-locals are
    // empty, and reading them here silently changed the compile.
    let name = inputs.cref_name.clone();
    // `Object`'s table IS the top level, which every search ends at anyway.
    let chain: Vec<u32> = inputs
        .cref_chain
        .iter()
        .copied()
        .filter(|&c| c != zeo_abi::OBJECT_CLASS.0)
        .collect();
    let cref = match (chain.is_empty(), name) {
        (true, None) => None,
        // No chain, but a NAME: `instance_eval` on a class resolves in its
        // SINGLETON, which owns no constants -- the miss is the answer,
        // and CRuby spells the miss `#<Class:X>::NAME`.
        (_, Some(name)) => Some(std::rc::Rc::new(crate::clif::ctx::EvalCref { chain, name })),
        (false, None) => return Err("the cref is a class with no name".to_string().into()),
    };
    // `__FILE__` and every frame the snippet raises from name the file the
    // CALLER gave (`(eval at f.rb:14)` when it gave none) and count from
    // the line it gave, so the snippet is lowered under both.
    let opts = crate::CompileOptions {
        file_name: Some(std::path::PathBuf::from(&inputs.file)),
        line_offset: inputs.line as i32 - 1,
        mode: crate::CompileMode::Eval {
            cref: cref.is_some(),
        },
        loaded_features: inputs
            .loaded_features
            .iter()
            .map(std::path::PathBuf::from)
            .collect(),
        ..crate::CompileOptions::default()
    };
    let mut analyzed =
        crate::analyze_snippet(&inputs.src, &opts).map_err(|e| match e.syntax_message() {
            Some(msg) => Refusal::Syntax(msg.to_string()),
            None => Refusal::NotCompiled(e.to_string()),
        })?;
    // A box's top-level constants and definitions live on its SURROGATE
    // class, and a whole-program compile mints one per `Ruby::Box.new` it
    // sees. This compile saw none -- it is one snippet -- so the emitter's
    // `box_top()` would find no surrogate for the box the eval runs in and
    // fall back on `Object`, which is main's top level. The RUN TIME knows
    // the id, and a class id is the one thing both sides always agree on,
    // so the fresh compiler is told it here.
    if inputs.box_id != 0 {
        match zeo_rt::boxes::surrogate_of(inputs.box_id) {
            0 => {
                return Err(format!("a box (id {}) with no surrogate class", inputs.box_id).into());
            }
            cid => analyzed
                .compiler
                .adopt_box_surrogate(inputs.box_id, crate::compiler::ClassId(cid)),
        }
    }
    refusals(&analyzed)?;
    if !inputs.has_home {
        invalid_yield(&analyzed)?;
    }

    // The snippet's own locals join the caller's: under a Binding every
    // one of them is a cell, so a name the source introduces lands in the
    // Binding (CRuby declares an eval's locals when it parses it) and a
    // name it assigns reaches the frame the Binding captured.
    let mut cells: Vec<String> = Vec::new();
    if inputs.has_binding {
        cells.extend(inputs.scope_names.iter().cloned());
        let mut locals = crate::analyze::local_storage::Locals::default();
        for &stmt in &analyzed.main_statements {
            crate::analyze::local_storage::collect_locals(&analyzed.compiler, stmt, &mut locals);
        }
        for name in locals.names() {
            if !cells.contains(name) {
                cells.push(name.clone());
            }
        }
    }
    let spec = crate::clif::eval::EvalSpec {
        cells: &cells,
        box_id: inputs.box_id,
        label: inputs.label,
        cref,
        mode: inputs.mode,
        flip_flop_base: match analyzed.compiler.hir.flip_flops {
            0 => 0,
            n => zeo_rt::eval::reserve_flip_flops(n),
        },
        using_base: match analyzed.compiler.eval_activations.len() {
            0 => 0,
            n => zeo_rt::eval::reserve_using_slots(n as u32),
        },
    };
    let warnings = analyzed.compiler.hir.warnings.iter();
    let warnings = warnings
        .map(crate::diagnostics::CompileWarning::row)
        .collect();
    let site_base = zeo_rt::capi::literals::peek_eval_sites();
    let program = crate::clif::eval::compile(&analyzed, &spec)
        .map_err(|e| Refusal::NotCompiled(located_message(e, &analyzed)))?;
    let regexp_sites = (
        site_base,
        zeo_rt::capi::literals::peek_eval_sites() - site_base,
    );
    if let Some(init) = program.unit_init {
        // SAFETY: `unit_init` is the finalized address of a function the
        // emitter declared `extern "C" fn()`, in JIT memory the compiled
        // program keeps alive for as long as it is registered.
        let init: unsafe extern "C" fn() = unsafe { std::mem::transmute(init) };
        // SAFETY: the unit initializer takes no arguments and the program
        // that owns its code is registered for the whole call.
        unsafe { init() };
    }
    let entry = program.entry as usize;
    // The module owns the code the entry lives in, and the entry outlives
    // this call by construction -- a Proc built inside the snippet can be
    // called at any later point.
    std::mem::forget(program);
    Ok(Compiled {
        entry,
        cells,
        regexp_sites,
        warnings,
    })
}

/// The shapes that would lower without complaint and be WRONG in a
/// snippet, because their lowering reads a decision only a whole-program
/// compile makes. Each is a widening this compiler owes.
fn refusals(analyzed: &crate::analyze::Analyzed) -> Result<(), String> {
    scope_refusals(analyzed)
}

/// A `yield` at the snippet's own level, where the `eval` was called from
/// a scope that can never have a block: CRuby compiles the snippet before
/// it runs a statement of it and refuses with `Invalid yield`, which is a
/// catchable `SyntaxError` naming the yield's own place. The walk stops at
/// a `def` -- one written in the snippet has a block channel of its own.
fn invalid_yield(analyzed: &crate::analyze::Analyzed) -> Result<(), Refusal> {
    let hir = &analyzed.compiler.hir;
    let under_a_def = def_bodies(hir);
    let mut stack: Vec<crate::hir::NodeId> = analyzed.main_statements.clone();
    while let Some(id) = stack.pop() {
        // `defined?(yield)` asks a question rather than yielding, and
        // CRuby answers it with nil rather than refusing the compile.
        if matches!(
            hir[id],
            HirNode::DefMethod { is_def: true, .. } | HirNode::Defined(_)
        ) || under_a_def.contains(&id)
        {
            continue;
        }
        hir[id].for_each_child(&mut |c| stack.push(c));
        if matches!(hir[id], HirNode::Yield(_)) {
            let (file, line) = crate::analyze::source::source_location(&analyzed.compiler, id)
                .unwrap_or(("(eval)", 1));
            return Err(Refusal::SyntaxAt(
                format!("{file}:{line}: Invalid yield"),
                file.to_string(),
            ));
        }
    }
    Ok(())
}

/// Every node UNDER a `def`, transitively.
///
/// A `def` opens a block channel, so a `yield` beneath one is fine however
/// the walk reaches it -- and the walk does not always reach it through the
/// `DefMethod`. A `class << self` body in a snippet lowers to BOTH a
/// `DefMethod` and the `define_method`-shaped `Lambda` that installs it at
/// run time, sharing one body; the walk arrives through the `Lambda`, where
/// guarding the `DefMethod` node alone never fires. That is bundler's shape:
/// `time.rb`'s `class << self; def strptime(...) ... yield(year) ...` made
/// `require "bundler/setup"` refuse the whole file.
///
/// Marking the descendants rather than the direct children matters: a `yield`
/// inside an `if` inside the `def` is not a child of the `DefMethod`.
///
/// `is_def` is the whole discrimination. A literal `define_method(:x) { ... }`
/// desugars into a `DefMethod` too, and its body is a BLOCK -- ruby refuses a
/// `yield` there (oracle-verified, both plainly and inside `class << self`).
fn def_bodies(hir: &crate::hir::Hir) -> crate::compiler::FSet<crate::hir::NodeId> {
    let mut stack: Vec<crate::hir::NodeId> = Vec::new();
    for (id, node) in hir.iter_with_ids() {
        if matches!(node, HirNode::DefMethod { is_def: true, .. }) {
            hir[id].for_each_child(&mut |c| stack.push(c));
        }
    }
    let mut seen = crate::compiler::FSet::default();
    while let Some(id) = stack.pop() {
        if seen.insert(id) {
            hir[id].for_each_child(&mut |c| stack.push(c));
        }
    }
    seen
}

/// The shapes that are wrong ANYWHERE in a snippet, `def` bodies
/// included: their lowering reads a decision only a whole-program compile
/// makes. Each is a widening this compiler owes.
fn scope_refusals(analyzed: &crate::analyze::Analyzed) -> Result<(), String> {
    let compiler = &analyzed.compiler;
    // `CompileMode::Eval` registers nothing, so nothing can be hoisted
    // past the walk below -- but a compile that DID register would emit
    // rows this snippet has no tables for, and the method would simply
    // vanish. Cheap to assert, and the assertion is the contract.
    debug_assert!(
        compiler.classes[0]
            .methods
            .iter()
            .all(|e| compiler.scope(e.def).native_default),
        "an eval snippet registered a method"
    );
    let hir = &compiler.hir;
    // `super`, `yield` and `return` all need a home the SNIPPET does not
    // have -- but a `def` written inside it does have one, and the
    // emitter's run-time-installed body already carries it (it reads the
    // defining class off the method-frame stack). So they are refused at
    // the snippet's own level and allowed inside a `def` there: this walk
    // stops at one.
    let mut refused = None;
    let mut stack: Vec<crate::hir::NodeId> = analyzed.main_statements.clone();
    while let Some(id) = stack.pop() {
        if refused.is_some() {
            break;
        }
        if matches!(hir[id], HirNode::DefMethod { .. }) {
            continue;
        }
        hir[id].for_each_child(&mut |c| stack.push(c));
        refused = match &hir[id] {
            // Registration: `CompileMode::Eval` leaves these unregistered,
            // and only a `def` has a run-time install path already (the
            // emitter's own arm for a `def` written where analyze could
            // not register one). Nothing else has one.
            // Analyze registers nothing in a snippet, so neither of these
            // can be synthesized here -- they are refused because a
            // silently wrong answer is the alternative, not because the
            // shape is expected.
            HirNode::MethodRedefine { .. } => Some("a redefinition analyze resolved"),
            HirNode::DefHook { .. } => Some("a definition hook analyze spliced"),
            HirNode::ClassMethodPrepend { .. } => Some("a singleton `prepend`"),
            // Compile-time-only surfaces. An `FFI::Library` declaration is
            // NOT one of them any more: `lower::defs`' `is_ffi` gate is off
            // in a snippet, so the directives stay ordinary calls and
            // `FFI::Library`'s own rows attach at run time.
            HirNode::BoxScope { .. } | HirNode::BoxHandle(..) => Some("a `Ruby::Box`"),
            _ => None,
        };
    }
    match refused {
        Some(what) => Err(format!("the source has {what}")),
        None => Ok(()),
    }
}

fn run(req: &EvalRequest<'_>, c: &Compiled) -> Result<RubyValue, Signal> {
    // Each eval parses its source again in ruby, so a literal in it is a new
    // object and a `/o` literal builds again. This snippet's compile is
    // cached, so its literal sites start empty here instead.
    zeo_rt::emit_eval_warnings(&c.warnings);
    zeo_rt::capi::literals::forget_regexp_sites(c.regexp_sites.0, c.regexp_sites.1);
    // One reference per cell, handed back below: the Binding owns them.
    let cells: Vec<*mut Cell> = match req.binding {
        Some(b) => c.cells.iter().map(|n| b.local_cell_ptr(n)).collect(),
        None => Vec::new(),
    };
    // SAFETY: `entry` is the finalized address of the snippet's entry
    // function, emitted with exactly `EvalFn`'s signature, in JIT memory
    // that lives as long as the `Compiled` that holds it.
    let f: EvalFn = unsafe { std::mem::transmute(c.entry) };
    // SAFETY: `f` is that entry, and `cells` holds one live cell handle per
    // captured local, as `call` requires.
    let answer = unsafe { zeo_rt::eval::call(req, f, &cells) };
    for cell in cells {
        // SAFETY: each handle was claimed above and is released once.
        unsafe { zeo_rt::capi::procs::zeo_rt_cell_release(cell) };
    }
    answer
}

#[cfg(test)]
mod tests {
    /// Every worker spawn in this file must carry the sole-thread
    /// classification argument -- the mirror of zeo-rt's
    /// `every_ruby_thread_spawn_is_marked`, which does not scan this crate.
    #[test]
    fn the_compile_worker_spawn_is_classified() {
        let src = include_str!("eval.rs");
        let lines: Vec<&str> = src.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if line.contains("thread::Builder::new()") && !line.contains("line.contains") {
                let classified = lines[i.saturating_sub(12)..i]
                    .iter()
                    .any(|l| l.contains("sole-thread claim"));
                assert!(
                    classified,
                    "an eval worker spawn without its sole-thread classification (line {})",
                    i + 1
                );
            }
        }
    }

    /// `prepare` and the real eval key through ONE road (`inputs_for` +
    /// `key_of`); the sole declared difference is `has_home`, which the
    /// caller passes for the future site.
    #[test]
    fn prepare_and_eval_share_one_key_road() {
        let req = zeo_rt::eval::EvalRequest {
            src: "1 + 1",
            file: "f.rb",
            line: 1,
            self_val: zeo_rt::RubyValue::Nil,
            box_id: 0,
            mode: zeo_rt::eval::EvalMode::Caller,
            label: "<main>",
            binding: None,
            cref_chain: &[],
        };
        let prepared = super::key_of(&super::inputs_for(&req, Some(false)));
        let evaled = super::key_of(&super::inputs_for(&req, None));
        assert_eq!(prepared, evaled);
    }
}
