//! `Binding` -- a compiled frame's scope, made into a value.
//!
//! A `Binding` is the one place an AOT compiler has to give ground: every
//! other Ruby local lives as a Rust stack slot, but a scope that calls
//! `binding` hands its locals out to code that isn't compiled yet, so those
//! slots must be addressable by NAME and shared by REFERENCE. The compiler
//! answers exactly that and no more (`analyze::captures::binding_scope_names`):
//! a scope containing a `binding` call gives EVERY one of its own locals the
//! `Arc<Mutex<RubyValue>>` cell storage class an escaping block's captures
//! already use, then hands the `(name, cell)` list to [`binding_new`]. Nothing
//! else in the program pays for it.
//!
//! Because the cells are shared, not snapshotted, mutation flows both ways --
//! `b.local_variable_set(:x, 5)` is visible to the compiled scope, and a later
//! `x = 6` there is visible through `b`, exactly as CRuby's frame-sharing
//! `Binding` behaves.
//!
//! [`BindingScope`] is two-tiered because CRuby's is: `dup` copies the Binding
//! but not its environment (writes through the copy reach the original's
//! locals), while a local ADDED to the copy stays on the copy. The `frame`
//! tier is the shared original; `added` is this Binding's own, newest-first --
//! which is also the order `local_variables` reports them in.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use zeo_abi::ClassId;
use zeo_macros::ruby_class;

use crate::builtins::{inherited_row, name_error};
use crate::dispatch::{RObj, RubyObject};
use crate::signal::Signal;
use crate::symbol::Symbol;
use crate::value::RubyValue;

/// One local variable's storage -- the very cell the compiled scope reads
/// and writes (`analyze::captures` decides which locals get one).
pub type LocalCell = Arc<Mutex<RubyValue>>;

/// The one constructor for a captured local. A cell is the only storage a
/// cycle can run through that is not an object graph -- `x = nil; f = -> { x
/// }; x = f` closes through one -- so the allocation registry records it
/// like any other node.
pub fn new_cell(v: RubyValue) -> LocalCell {
    let c: LocalCell = Arc::new(Mutex::new(v));
    crate::gc::record_cell(&c);
    c
}

/// The variable environment behind a `Binding` -- see the module docs for
/// the two-tier split.
pub struct BindingScope {
    /// Locals this Binding added after capture, newest first.
    added: Mutex<Vec<(String, LocalCell)>>,
    /// The captured frame's own slots, in declaration order, shared with
    /// every `dup` and with the compiled scope itself.
    frame: Arc<Vec<(String, LocalCell)>>,
}

impl BindingScope {
    pub(crate) fn new(frame: Vec<(String, LocalCell)>) -> BindingScope {
        BindingScope {
            added: Mutex::new(Vec::new()),
            frame: Arc::new(frame),
        }
    }

    fn cell(&self, name: &str) -> Option<LocalCell> {
        if let Some((_, c)) = self.added.lock().iter().find(|(n, _)| n == name) {
            return Some(Arc::clone(c));
        }
        self.frame
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, c)| Arc::clone(c))
    }

    pub(crate) fn get(&self, name: &str) -> Option<RubyValue> {
        self.cell(name).map(|c| c.lock().clone())
    }

    pub(crate) fn defined(&self, name: &str) -> bool {
        self.cell(name).is_some()
    }

    /// Write `name`, adding it to this Binding alone when the captured frame
    /// has no such slot (CRuby grows the Binding's own env, and a compiled
    /// scope has no room to grow).
    pub(crate) fn set(&self, name: &str, value: RubyValue) {
        if let Some(cell) = self.cell(name) {
            *cell.lock() = value;
            return;
        }
        self.added
            .lock()
            .insert(0, (name.to_string(), Arc::new(Mutex::new(value))));
    }

    /// The cell `name` names, CREATING it (nil) on this Binding's own layer
    /// when the captured frame has none -- what a compiled `eval` binds its
    /// locals to. Ruby declares an eval's locals when it parses the snippet,
    /// so a name the source only writes under an `if` still exists; the
    /// interpreter's [`set`] adds the same cell at its first write.
    pub(crate) fn cell_or_add(&self, name: &str) -> LocalCell {
        if let Some(c) = self.cell(name) {
            return c;
        }
        let cell: LocalCell = new_cell(RubyValue::Nil);
        self.added
            .lock()
            .insert(0, (name.to_string(), Arc::clone(&cell)));
        cell
    }

    /// Every name in scope, `local_variables` order: this Binding's own
    /// additions newest-first, then the frame's own declaration order.
    fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = self.added.lock().iter().map(|(n, _)| n.clone()).collect();
        out.extend(self.frame.iter().map(|(n, _)| n.clone()));
        out.retain(|n| implicit_param(n).is_none());
        out
    }

    /// The implicit parameters of the block this Binding was taken in, as
    /// written.
    fn implicit_names(&self) -> Vec<&str> {
        let written = self.frame.iter().filter_map(|(n, _)| implicit_param(n));
        written.collect()
    }

    /// A CHILD of this scope: the same cells, so a write to a local that
    /// already exists still reaches the frame, but with its own layer for
    /// names the code introduces. That layer is CRuby's bare `eval`, whose new
    /// locals die with the call -- unlike `Binding#eval`, which runs in the
    /// Binding itself and keeps them.
    pub(crate) fn child(&self) -> Arc<BindingScope> {
        Arc::new(BindingScope {
            added: Mutex::new(Vec::new()),
            frame: self.dup_frame(),
        })
    }

    /// The frame a `dup` inherits: this scope's whole current contents, cells
    /// and all, so a write through the copy still reaches the original --
    /// while the copy's `added` starts empty.
    fn dup_frame(&self) -> Arc<Vec<(String, LocalCell)>> {
        let added = self.added.lock();
        if added.is_empty() {
            return Arc::clone(&self.frame);
        }
        let mut merged: Vec<(String, LocalCell)> = added.clone();
        merged.extend(self.frame.iter().cloned());
        Arc::new(merged)
    }
}

/// The name a program writes for the implicit block parameter stored under
/// `slot`: `_1` is its own, and `it` has a slot no program can name, because an
/// ordinary local may be called `it`.
fn implicit_param(slot: &str) -> Option<&str> {
    match slot.as_bytes() {
        [b'_', b'1'..=b'9'] => Some(slot),
        _ if slot == zeo_abi::IT_SLOT => Some("it"),
        _ => None,
    }
}

/// `name`, for the methods that take an ordinary local.
fn ordinary_local(name: &RubyValue) -> Result<String, Signal> {
    let name = var_name(name)?;
    match implicit_param(&name) {
        Some(_) => Err(name_error!(
            "numbered parameter '{name}' is not a local variable"
        )),
        None => Ok(name),
    }
}

/// The slot of the implicit parameter `name`, for the methods that take one.
fn implicit_slot(name: &RubyValue) -> Result<String, Signal> {
    let name = var_name(name)?;
    match name.as_str() {
        "it" => Ok(zeo_abi::IT_SLOT.to_string()),
        n if implicit_param(n).is_some() => Ok(name),
        _ => Err(name_error!("'{name}' is not an implicit parameter")),
    }
}

pub struct RBinding {
    /// What `self` means inside this scope -- `Binding#receiver`, and the
    /// receiver an implicit-self call in `Binding#eval` dispatches on.
    pub self_val: RubyValue,
    pub scope: Arc<BindingScope>,
    /// `Binding#source_location` -- where the `binding` call itself sits.
    pub file: String,
    pub line: u32,
    /// The frame LABEL of the scope this Binding was captured in
    /// (`Class#m`, `block in Class#m`, `<main>`). An `eval` under the Binding
    /// runs in the CAPTURED scope's name, not the caller's, so a raise inside
    /// `eval("...", b, "f.rb", 1)` reports `f.rb:1:in '<main>'` however deep
    /// the eval site is.
    pub label: &'static str,
    /// The defining box, for constant/global resolution in `#eval`.
    pub box_id: u32,
    /// The lexical class enclosing the capture -- CRuby's cref, which is what
    /// makes `binding.eval("K")` inside `module M` find `M::K`. `None` at the
    /// top level.
    pub cref: Option<ClassId>,
    /// Whether a `def` evaluated here lands on the singleton class of
    /// `self_val`: the scope is a method written under `class << self`.
    pub(crate) defines_on_singleton: AtomicBool,
    pub(crate) frozen: AtomicBool,
}

impl RubyObject for RBinding {
    fn class_id(&self) -> ClassId {
        zeo_abi::BINDING_CLASS
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_rc(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
    fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::Relaxed)
    }
    fn set_frozen(&self) {
        self.frozen.store(true, Ordering::Relaxed)
    }
    fn ivar_values(&self) -> Vec<RubyValue> {
        Vec::new()
    }
    fn dup_object(&self, copy_frozen: bool) -> RObj {
        let d = RBinding {
            self_val: self.self_val.clone(),
            scope: Arc::new(BindingScope {
                added: Mutex::new(Vec::new()),
                frame: self.scope.dup_frame(),
            }),
            file: self.file.clone(),
            line: self.line,
            label: self.label,
            box_id: self.box_id,
            cref: self.cref,
            defines_on_singleton: AtomicBool::new(
                self.defines_on_singleton.load(Ordering::Relaxed),
            ),
            frozen: AtomicBool::new(false),
        };
        if copy_frozen {
            d.set_frozen();
        }
        Arc::new(d)
    }
}

/// The compiled scope's own `binding` call: `locals` is that scope's every
/// local, in `local_variables` order, each one the live cell the generated
/// code keeps reading and writing.
pub fn binding_new(
    self_val: RubyValue,
    locals: Vec<(&'static str, LocalCell)>,
    file: &'static str,
    line: u32,
    box_id: u32,
    cref: u32,
) -> RubyValue {
    binding_value(
        self_val,
        Arc::new(BindingScope::new(
            locals
                .into_iter()
                .map(|(n, c)| (n.to_string(), c))
                .collect(),
        )),
        file.to_string(),
        line,
        // Read HERE, inside the scope being captured, so it is that scope's
        // own label and not the label of wherever the Binding is later used.
        crate::frames::current_frame_label().unwrap_or("<main>"),
        box_id,
        // `u32::MAX` is codegen's "no enclosing class" marker: `ClassId(0)` is
        // `Object`, a real cref a top-level binding must NOT claim.
        (cref != u32::MAX).then_some(ClassId(cref)),
    )
}

pub(crate) fn binding_value(
    self_val: RubyValue,
    scope: Arc<BindingScope>,
    file: String,
    line: u32,
    label: &'static str,
    box_id: u32,
    cref: Option<ClassId>,
) -> RubyValue {
    RubyValue::Object(Arc::new(RBinding {
        self_val,
        scope,
        file,
        line,
        label,
        box_id,
        cref,
        defines_on_singleton: AtomicBool::new(false),
        frozen: AtomicBool::new(false),
    }))
}

/// A new Binding object over the SAME environment -- what `Proc#binding`
/// answers, since CRuby hands back a distinct object each call while the two
/// still name one scope. A non-Binding argument can't arise (the only caller
/// passes what codegen stored) and is returned unchanged.
pub(crate) fn rebind(v: &RubyValue) -> RubyValue {
    let Some(b) = as_binding(v) else {
        return v.clone();
    };
    binding_value(
        b.self_val.clone(),
        Arc::clone(&b.scope),
        b.file.clone(),
        b.line,
        b.label,
        b.box_id,
        b.cref,
    )
}

impl RBinding {
    /// Every local this Binding sees, `local_variables` order -- what a
    /// compiled `eval` under it must bind before it runs (`zeo::eval`).
    pub fn local_names(&self) -> Vec<String> {
        self.scope.names()
    }

    /// The cell `name` names, created on this Binding when it has none,
    /// as ONE more owner of it. A compiled `eval` entry loads one per
    /// local, so a write through it reaches the compiled frame the Binding
    /// captured; the caller hands the reference back with
    /// `zeo_rt_cell_release`.
    pub fn local_cell_ptr(&self, name: &str) -> *mut crate::capi::procs::Cell {
        Arc::into_raw(self.scope.cell_or_add(name)).cast_mut()
    }
}

pub(crate) fn as_binding(v: &RubyValue) -> Option<&RBinding> {
    match v {
        RubyValue::Object(o) => o.as_any().downcast_ref::<RBinding>(),
        _ => None,
    }
}

fn recv_binding(recv: &RubyValue) -> &RBinding {
    as_binding(recv).expect("the Binding table only dispatches on Binding receivers")
}

/// A `Symbol`-or-`String` variable name, CRuby's coercion for every
/// `local_variable_*` argument.
fn var_name(v: &RubyValue) -> Result<String, Signal> {
    crate::builtins::convert::to_id_text(v)
}

fn inspect_of(recv: &RubyValue) -> String {
    let addr = match recv {
        RubyValue::Object(o) => Arc::as_ptr(o) as *const () as usize,
        _ => 0,
    };
    format!("#<Binding:0x{addr:016x}>")
}

ruby_class! {
    Binding = zeo_abi::BINDING_CLASS < zeo_abi::OBJECT_CLASS;

    def "receiver"(recv) {
        Ok(recv_binding(recv).self_val.clone())
    }
    def "source_location"(recv) {
        let b = recv_binding(recv);
        Ok(RubyValue::Array(crate::array_new(vec![
            RubyValue::Str(crate::string_new(b.file.clone())),
            RubyValue::Int(b.line as i64),
        ])))
    }
    def "local_variables"(recv) {
        let names = recv_binding(recv).scope.names();
        Ok(RubyValue::Array(crate::array_new(
            names.iter().map(|n| RubyValue::Symbol(Symbol::intern(n))).collect(),
        )))
    }
    // The implicit block parameters (`it`, `_1`..`_9`), which are not locals:
    // the frame keeps them, and every other method here passes them over.
    def "implicit_parameters"(recv) {
        let names = recv_binding(recv).scope.implicit_names();
        Ok(RubyValue::Array(crate::array_new(
            names.iter().map(|n| RubyValue::Symbol(Symbol::intern(n))).collect(),
        )))
    }
    def "implicit_parameter_defined?"(recv, name) {
        let slot = implicit_slot(name)?;
        Ok(RubyValue::Bool(recv_binding(recv).scope.defined(&slot)))
    }
    def "implicit_parameter_get"(recv, name) {
        recv_binding(recv).scope.get(&implicit_slot(name)?).ok_or_else(|| {
            name_error!(
                "implicit parameter '{}' is not defined for {}",
                var_name(name).unwrap_or_default(),
                inspect_of(recv)
            )
        })
    }
    // `Binding#irb` opens an IRB session on this scope. zeo ships no irb, and
    // a `require` for it is the LoadError a caller can rescue.
    def "irb" params "*, **, &" cfunc (_recv, *_args, &_block) {
        Err(crate::builtins::load_error!("cannot load such file -- irb"))
    }
    def "local_variable_defined?"(recv, arg) {
        Ok(RubyValue::Bool(recv_binding(recv).scope.defined(&ordinary_local(arg)?)))
    }
    def "local_variable_get"(recv, arg) {
        let name = ordinary_local(arg)?;
        recv_binding(recv).scope.get(&name).ok_or_else(|| {
            name_error!("local variable '{name}' is not defined for {}", inspect_of(recv))
        })
    }
    def "local_variable_set"(recv, arg1, arg2) {
        let name = ordinary_local(arg1)?;
        recv_binding(recv).scope.set(&name, (*arg2).clone());
        Ok((*arg2).clone())
    }
    // `eval(src, file = "(eval)", line = 1)` -- the source runs in THIS
    // scope: its locals, its `self`, its lexical constants.
    def "eval" arity -1 (recv, arg1, arg2?, arg3?) {
        let file = match arg2 {
            Some(v) => Some(crate::builtins::convert::to_rstr(v)?.lock().to_utf8_lossy().into_owned()),
            None => None,
        };
        let line = match arg3 {
            Some(v) => Some(crate::builtins::convert::to_index(v)? as u32),
            None => None,
        };
        crate::eval::eval_with_binding(arg1, recv_binding(recv), file, line, "Binding#eval")
    }
    def "inspect" | "to_s" inherits (recv) {
        Ok(RubyValue::Str(crate::string_new(inspect_of(recv))))
    }

    // ---- rows ruby OWNS on this class while the body lives on an ancestor.
    // Each calls the very row it would otherwise have inherited, so `.owner`
    // and `instance_methods(false)` agree and there is still only one body.
    def "clone"(recv) { inherited_row!(kernel, "clone", recv, __args, None) }
    def "dup"(recv) { inherited_row!(kernel, "dup", recv, __args, None) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::send_value;

    // Each test runs in its own nextest process -- see the crate README for
    // the with_core() bootstrap pattern.
    fn install_core() {
        crate::dispatch::install_class_registry(crate::dispatch::ClassRegistry::with_core());
    }

    fn call(recv: &RubyValue, name: &str, args: &[RubyValue]) -> Result<RubyValue, Signal> {
        send_value(recv, Symbol::intern(name), args, None)
    }

    fn sym(name: &str) -> RubyValue {
        RubyValue::Symbol(Symbol::intern(name))
    }

    /// A binding over one local `x`, handing the shared cell back too --
    /// the shape a compiled scope's own `binding` call builds.
    fn binding_with_x(value: RubyValue) -> (RubyValue, LocalCell) {
        let cell = new_cell(value);
        let b = binding_new(
            RubyValue::Nil,
            vec![("x", Arc::clone(&cell))],
            "test.rb",
            3,
            0,
            u32::MAX,
        );
        (b, cell)
    }

    #[test]
    fn a_local_reads_and_writes_through_the_shared_cell() {
        install_core();
        let (b, cell) = binding_with_x(RubyValue::Int(1));

        assert!(matches!(
            call(&b, "local_variable_get", &[sym("x")]),
            Ok(RubyValue::Int(1))
        ));
        // A write through the Binding reaches the frame's own cell...
        call(&b, "local_variable_set", &[sym("x"), RubyValue::Int(5)]).unwrap();
        assert!(matches!(*cell.lock(), RubyValue::Int(5)));
        // ...and a frame-side write is visible through the Binding.
        *cell.lock() = RubyValue::Int(9);
        assert!(matches!(
            call(&b, "local_variable_get", &[sym("x")]),
            Ok(RubyValue::Int(9))
        ));
    }

    #[test]
    fn a_new_name_lands_on_the_bindings_own_layer() {
        install_core();
        let (b, _cell) = binding_with_x(RubyValue::Int(1));

        assert!(matches!(
            call(&b, "local_variable_defined?", &[sym("y")]),
            Ok(RubyValue::Bool(false))
        ));
        call(&b, "local_variable_set", &[sym("y"), RubyValue::Int(2)]).unwrap();
        assert!(matches!(
            call(&b, "local_variable_get", &[sym("y")]),
            Ok(RubyValue::Int(2))
        ));
        // `local_variables` order: the Binding's own additions first, then
        // the frame's declaration order.
        let Ok(RubyValue::Array(names)) = call(&b, "local_variables", &[]) else {
            panic!("local_variables answers an Array");
        };
        let names = names.lock().to_vec();
        assert!(matches!(&names[0], RubyValue::Symbol(s) if *s == Symbol::intern("y")));
        assert!(matches!(&names[1], RubyValue::Symbol(s) if *s == Symbol::intern("x")));
    }

    #[test]
    fn a_missing_local_raises_name_error() {
        install_core();
        let (b, _cell) = binding_with_x(RubyValue::Int(1));

        let err = call(&b, "local_variable_get", &[sym("missing")]);
        let Err(Signal::Raise(exc)) = err else {
            panic!("expected a NameError raise");
        };
        assert_eq!(
            exc.as_object_unchecked().class_id(),
            zeo_abi::NAME_ERROR_CLASS
        );
    }

    #[test]
    fn receiver_and_source_location_report_the_capture() {
        install_core();
        let cell = new_cell(RubyValue::Nil);
        let this = RubyValue::Int(7);
        let b = binding_new(this, vec![("x", cell)], "test.rb", 3, 0, u32::MAX);

        assert!(matches!(call(&b, "receiver", &[]), Ok(RubyValue::Int(7))));
        let Ok(RubyValue::Array(loc)) = call(&b, "source_location", &[]) else {
            panic!("source_location answers an Array");
        };
        let loc = loc.lock().to_vec();
        assert!(matches!(&loc[0], RubyValue::Str(s) if s.lock().to_utf8_lossy() == "test.rb"));
        assert!(matches!(loc[1], RubyValue::Int(3)));
    }
}
