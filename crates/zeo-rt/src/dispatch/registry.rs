//! The class registry: `ClassEntry` (per-class method/ancestry tables),
//! `FlatHit` (one flattened dispatch answer), `ClassRegistry` itself, and
//! the process-wide `REGISTRY` install. Everything else in `dispatch`
//! queries what lives here.

use super::*;
use crate::builtins::Side;

pub(super) struct ClassEntry {
    /// The Ruby-visible, fully-qualified name (`"Store::Item"`) -- what
    /// `Class#name`/`#to_s`/`puts Widget` print, and what `NoMethodError`
    /// messages cite (retiring the class-id-in-the-message
    /// approximation).
    pub(super) name: String,
    pub(super) is_module: bool,
    /// A `refine Target do ... end` holder: a module in every respect except
    /// that its own `.class` answers `Refinement`, which is how a refined
    /// `Method#owner` identifies itself. Carries `(refining module, refined
    /// target)` -- what `Module#refinements` and `Refinement#target` answer,
    /// and what renders the `#<refinement:String@M>` name. Marked after
    /// registration, since only the compiler knows which modules a `refine`
    /// block minted.
    pub(super) refinement_of: Option<(ClassId, ClassId)>,
    /// The holder refines the target's SINGLETON class (`refine
    /// Range.singleton_class`), which no class id stands for here.
    pub(super) refines_singleton: bool,
    /// The full, already-linearized MRO (this class first, then prepends/
    /// includes/superclass in resolution order) -- computed at COMPILE time
    /// by `zeo::analyze::mro::compute_ancestors` and baked in as a
    /// literal list by `ruby_class!`'s generated `__register`. Method
    /// dispatch itself never needs to walk this (every reachable method is
    /// already MATERIALIZED directly onto this class), but `is_a`/rescue-by-
    /// class matching does.
    pub(super) ancestors: Vec<ClassId>,
    /// The modules this class's BODY `extend`ed (`module M; extend self; end`,
    /// `class C; extend Forwardable; end`). Deliberately absent from
    /// `ancestors`, which linearizes instance-method resolution: an extended
    /// module joins the class's SINGLETON chain instead, so it answers
    /// `C.is_a?(M)` and shows up in `C.singleton_class.ancestors` while
    /// leaving `C.new.is_a?(M)` false. The per-OBJECT form of the same fact
    /// lives in `runtime_meta`'s identity-keyed map; this half is compile-time
    /// known, so it is baked in beside the ancestry it deliberately is not
    /// part of.
    pub(super) extends: Vec<ClassId>,
    pub(super) methods: FMap<Symbol, MethodImpl>,
    /// Methods added by reopening a BUILTIN class -- keyed off
    /// the receiver's `class_id()` with no ancestor walk needed (the only
    /// reopenable builtins are leaf value classes; Object/module reopens are
    /// rejected at zeo compile time). Empty for every user class, whose
    /// methods live in `methods` above. Keyed `(box_id, name)`: a builtin
    /// reopened INSIDE a `Ruby::Box` registers its methods under that box's
    /// id, and dispatch probes `(caller's box, name)` then `(0, name)` -- the
    /// AOT translation of CRuby's `cme->def->box` stamping, root reopens
    /// visible everywhere.
    ///
    /// KNOWN DIVERGENCE (box-only, bundler-irrelevant): this `(box_id, name)`
    /// dimension covers INSTANCE methods on a reopened builtin. A per-box
    /// SINGLETON method (`class String; def self.count; end` inside a box) and
    /// a per-box CLASS VARIABLE / class-ivar on a shared builtin are keyed by
    /// `ClassId` alone (see `cvars`/`civars`), which for a shared builtin is
    /// the same id in every box -- so, unlike CRuby, they are not isolated
    /// per box. Per-box state on distinct USER classes (their own `ClassId`
    /// per box) and per-box instance-method monkeypatches both work.
    pub(super) value_methods: FMap<(u32, Symbol), ValueImpl>,
    /// Just the NAMES in `value_methods`, box dimension collapsed.
    /// `defines_own` and `own_method_visibility` ask "does this class
    /// reopen this name at all", which the keyed map can only answer by
    /// scanning every row -- and `String`/`Array` carry ~200 each, once
    /// per ancestor of every MRO walk. Maintained solely by
    /// `define_value_method`, the one insertion point.
    pub(super) own_value_names: FSet<Symbol>,
    /// The `value_methods` rows this class did NOT define -- a REOPENED
    /// BUILTIN registers its whole FLATTENED table (`String.prepend(Loud)`
    /// puts `Loud#upcase` on `String`), and `super` must not find one of
    /// those at the position it is resuming from or a prepended method's
    /// `super` finds itself and recurses forever. `own_impls` is the object
    /// channel's answer to the same question; this is the value channel's.
    ///
    /// Only the foreign names are recorded, not the own ones: on a reopened
    /// builtin the flattened winner is almost always the class's own def, so
    /// the set is empty for every class that mixes nothing in.
    pub(super) foreign_value_names: FSet<Symbol>,
    /// This class's OWN method implementations -- what `super` resolution
    /// walks. `methods` above is the FLATTENED instance-dispatch set (an
    /// entry's winner can be a prepended module's or an ancestor's copy),
    /// which is exactly wrong for `super`: resuming an MRO walk needs each
    /// position's own contribution, or a prepended method's `super` finds
    /// itself again. Filled three ways: `promote_own_impl` (the common
    /// case -- the flattened winner IS the own def), `define_method_own`
    /// (native exception sets), and `define_super_target_value` (a
    /// dynamic-self bridge for an own def shadowed in its own class's
    /// flattened table).
    pub(super) own_impls: FMap<Symbol, MethodImpl>,
    /// The names in `methods`/`value_methods` that Ruby considers PRIVATE
    /// (`private def x`, and every top-level `def` -- which is a private
    /// method of Object). Dispatch itself ignores this (an implicit-self
    /// call and `send` both reach privates, and codegen enforces the
    /// explicit-receiver rule statically where it can); it exists so
    /// `respond_to?` can skip them, matching CRuby's "the default ignores
    /// private methods" rule. Kernel's own C-implemented privates
    /// (`puts`/`p`/...) aren't here -- they have no registry entry at all
    /// and are special-cased in `responds_to`.
    pub(super) private_methods: FSet<Symbol>,
    /// The names in `methods`/`value_methods` this class marks PROTECTED
    /// (`protected def x`, a bare `protected` section, `protected :x`). Parallel
    /// to `private_methods`; a name in neither set is public. Materialization
    /// stamps the mark onto every descendant that inherits the method, so this
    /// set is authoritative for the class itself (no ancestor walk needed to
    /// answer "is THIS class's `name` protected"). Consumed by the
    /// `protected_*` reflection and the `*_method_defined?` family.
    pub(super) protected_methods: FSet<Symbol>,
    /// Visibility re-declared here for a method this class only INHERITS and
    /// has no row for: `public :raise` over Kernel's, `private :puts` in a
    /// module. CRuby plants a `VM_METHOD_TYPE_ZSUPER` entry for one
    /// (`rb_export_method`). A user method re-scoped in a subclass has a
    /// flattened row, and its mark lives in the two sets above.
    pub(super) inherited_vis: FMap<Symbol, MethodVisibility>,
    /// The class methods this class marks private (`true`) or public again
    /// (`false`), written here or inherited: `private_class_method :x`,
    /// `private_class_method def self.x`, `public_class_method :x`. Kept apart
    /// from `private_methods` because `Foo.bar` and `Foo#bar` are different
    /// methods that share a name.
    pub(super) class_method_marks: FMap<Symbol, bool>,
    /// Names this class's body `undef`'d. Mirrors CRuby, where `undef`
    /// inserts an "undefined" method entry that TERMINATES the lookup
    /// rather than deleting anything -- so an inherited name stops
    /// resolving here while staying live on the ancestor that defined it.
    ///
    /// Dispatch itself needs no check: `mro::materialize_methods` already
    /// refuses to materialize an undef'd name onto this class, and dispatch
    /// only ever reads this class's own table. `respond_to?` is the one
    /// consumer, because it WALKS the ancestors and would otherwise find
    /// the ancestor's still-live definition.
    pub(super) undefined_methods: FSet<Symbol>,
    /// `new -> old` NAME indirections for aliases of INHERITED BUILTIN
    /// methods (`alias_method :raise!, :raise`): the source has no user
    /// `Scope` to clone a body from -- it lives in the static builtin
    /// tables -- so the alias is recorded as a name rewrite instead. The
    /// send miss paths consult this via `alias_target` (closest ancestor
    /// first, so subclasses inherit it through the ordinary MRO walk) and
    /// re-dispatch under `old`. Entries are TERMINAL: the compiler resolves
    /// an alias-of-an-alias before emitting `register_alias`, and
    /// `validate_alias_source` raises `NameError` for a source that
    /// resolves nowhere (real Ruby's timing -- the class body executing).
    pub(super) aliases: FMap<(u32, Symbol), Symbol>,
    /// This class's own CLASS methods (`def self.x`, `class << self`,
    /// `extend`) -- reached when a `RubyValue::Class` receiver is sent to
    /// dynamically (`handler.run(...)`, where `handler` holds a class), the
    /// one path where the callee isn't statically known and so can't be a
    /// direct `Foo::__cm_run(...)` call.
    ///
    /// `ValueMethodFn`-shaped like `value_methods`, but with a DROPPED
    /// receiver rather than a passed one (`params::RecvMode`): the emitted
    /// class-method free function takes no receiver parameter.
    ///
    /// No ancestor walk on lookup, for the same reason `methods` needs
    /// none: `analyze::mro::materialize_class_methods` already copies every
    /// inherited class method onto each subclass at compile time, so a hit
    /// here is always this exact class's own entry. That is also what keeps
    /// class-level `@x` storage correct through this path -- each copy
    /// carries its own class id (see `civars`' docs).
    /// Keyed `(box_id, name)`, for the reason `value_methods` above is: a
    /// class reopened INSIDE a `Ruby::Box` registers its rows under that
    /// box, and main must not see them. The instance channel had this axis
    /// from the start and the class channel did not, which is exactly how a
    /// box's `def self.x` on a shared class reached main.
    pub(super) class_methods: FMap<(u32, Symbol), ValueImpl>,
    /// [`ClassEntry::aliases`]'s singleton-side twin: `new -> old` name
    /// indirections for an alias written inside `class << self` whose source is
    /// a builtin class method rather than a user `def self.x`.
    ///
    /// `class << self; alias [] new; end` is the whole reason -- the
    /// `Klass[...]` constructor shorthand, which rack, rack-test, pry, coderay,
    /// sprockets, warden and omniauth all write. Its source is `Class#new`, a
    /// row in the static builtin class-method table with no `Scope` to clone,
    /// so it records as a rewrite exactly as the instance side does.
    ///
    /// Separate from `aliases` because the two tables are consulted with
    /// different receivers: `aliases` answers for INSTANCES of this class,
    /// this one for the class OBJECT itself.
    pub(super) class_aliases: FMap<(u32, Symbol), Symbol>,
    /// Per-POSITION singleton-chain super targets, keyed `(module id,
    /// name)`: one emitted copy of every `extend`ed module's method (winner
    /// AND shadowed -- the flattened `class_methods` above keeps only
    /// winners, which is exactly wrong for `super` the same way `methods`
    /// is vs `own_impls`). `call_singleton_super_target` probes this before
    /// the module's generic bridge, so a sibling-extend chain (`extend A`
    /// then `extend B`, each `super`ing to the next) resolves every hop
    /// with the RECEIVER's context.
    pub(super) singleton_super_targets: FMap<(u32, Symbol), ValueImpl>,
    /// The names DEFINED DIRECTLY on this class (not materialized from an
    /// ancestor) -- what `instance_methods(false)` needs, since `methods`
    /// above holds the flattened, fully-materialized set (dispatch's own
    /// requirement -- see `ancestors`' docs). Populated by codegen's
    /// `mark_own` beside `mark_private`. Empty means "unknown/none recorded",
    /// in which case reflection falls back to the materialized set.
    pub(super) own_methods: FSet<Symbol>,
    /// `own_methods`' class-method twin: the names whose `def self.x` is
    /// written HERE, as opposed to materialized down from an ancestor. Only
    /// reflection needs the distinction -- `Cache.method(:open).owner` has to
    /// answer `Store` even though materialization gave `Cache` a copy.
    pub(super) own_class_methods: FSet<Symbol>,
    pub(super) constructor: Option<ConstructorFn>,
    /// The no-`initialize` allocator backing `Class#allocate` -- registered by
    /// `ruby_class!`'s `__register` beside the constructor. `None` for
    /// modules/builtins.
    pub(super) allocator: Option<AllocatorFn>,
    /// Box-0 VALUE-receiver dispatch, flattened: exactly what the per-send
    /// ancestor walk (reopen row, then builtin table, per ancestor) would
    /// find, memoized the first time a dynamic send asks. Lives inside the
    /// frozen registry and is consulted only while `runtime_meta` is dormant
    /// and the caller is box 0, so there is NOTHING to invalidate:
    /// post-install definitions all go through the overlay, whose `is_live`
    /// gate is probed ahead of this on every tier. A GATED name is the one
    /// thing that could go stale here; it is mapped to `None`, which sends the
    /// caller to the ordinary walk (see [`gated_names`]).
    pub(super) flat_value: OnceLock<crate::FMap<Symbol, Option<FlatHit>>>,
    /// The class-receiver twin (`File.read`, `Math.sqrt`): the frozen
    /// `class_methods` rows over the builtin class-method table, flattened.
    /// Frozen-layer-only like `flat_value`, and BOX 0's rows only: it is
    /// filled once and shared, so a box's own `def self.x` must not enter it
    /// (a boxed caller takes the ordinary walk instead). The runtime overlay
    /// is still probed ahead of it when live. The label rides along for BUILTIN rows
    /// (`'File.read'` -- see [`FlatHit::frame_label`]); user `def self.x`
    /// rows push their own compiled frames and carry `None`. A gated name maps
    /// to an outer `None`, exactly as in `flat_value`.
    pub(super) flat_class: OnceLock<crate::FMap<Symbol, Option<FlatClassHit>>>,
}

/// Which box's rows answer for `id`, asked by a caller running in `box_id`.
///
/// Two cases, and CRuby draws the same line with one mechanism (a class
/// carries its box in its classext, and a box's write copies the classext):
///
///   - a class the box DEFINED (`class Thrower` inside a box) is that box's
///     class outright. Its rows are its own for every caller, which is what
///     makes `box::Thrower.go` work from main.
///   - a SHARED class the box merely reopened (`class Array` inside a box)
///     answers its patch only to code running in that box, and main keeps
///     the pristine rows.
fn effective_box(id: ClassId, box_id: u32) -> u32 {
    match crate::boxes::class_box(id) {
        0 => box_id,
        owner => owner,
    }
}

/// The names `ancestors` declare behind a `gated` marker on `side`: the ones
/// a fill-once map must leave to the ordinary walk.
///
/// A class with gated rows grows its table part-way through the program --
/// `require "io/console"` adds 34 rows to `IO` -- while the flat map is a
/// `OnceLock` filled by the first dynamic send, so a row absent at that moment
/// would stay undefined at every call site for the rest of the run. Only the
/// gated NAMES can change, though, and only they are held back. `Kernel` is
/// gated for the one row `BigDecimal`, and every class inherits `Kernel`:
/// refusing the whole chain would leave no value method flattened, and so none
/// cached at its call site.
///
/// A name is held back whichever ancestor answers it today, because an arming
/// gate on a more-derived ancestor shadows a row further up.
pub(super) fn gated_names(ancestors: &[ClassId], side: Side) -> impl Iterator<Item = Symbol> {
    ancestors
        .iter()
        .flat_map(move |&a| crate::builtins::gate::gated_rows(a, side))
        .map(Symbol::intern)
}

/// `File.read`'s flattened answer: the function and its backtrace label.
pub(super) type FlatClassHit = (ValueImpl, Option<&'static str>);

/// One flattened dispatch answer: the function, which ancestor supplied it,
/// and whether it came from a builtin table (a value-subclass payload
/// rewraps only builtin hits at its payload root -- reopen rows always run
/// against the boxed receiver, mirroring the walk).
#[derive(Clone, Copy)]
pub(super) struct FlatHit {
    pub(super) f: ValueImpl,
    pub(super) owner: ClassId,
    pub(super) builtin: bool,
    /// The `'Owner#name'` backtrace frame this row shows while it runs --
    /// CRuby names the C frames a raise passes through, so every builtin hit
    /// pushes one (see [`crate::frames::synthetic_c_frame`]). `None` for
    /// reopen rows (compiled bodies push their own real frames) and for the
    /// [`NOFRAME`] set.
    pub(super) frame_label: Option<&'static str>,
}

/// The frozen per-class table, DENSE by class id: compile-time ids are
/// allocated contiguously from zero, so a bounds-checked Vec probe
/// stands in for a hash walk on every uncached dispatch op.
/// Runtime-minted ids (>= `RUNTIME_CLASS_ID_BASE`) never enter the
/// frozen registry (the overlay owns them), so the vec never grows
/// toward the runtime band -- `insert` asserts it. The accessors keep
/// a map's call shapes (`get(&id)`, `contains_key`, ...) for the ~80
/// probe sites; iteration yields ids BY VALUE and in id
/// order, which the sorted-output sites rely on.
#[derive(Default)]
pub(super) struct Entries {
    slots: Vec<Option<ClassEntry>>,
    /// The lazily-materialized `Errno::*` block -- ~107 near-identical
    /// exception classes that were ~62% of boot registry work. Boot
    /// records only the block's shape here; the first TOUCH of an errno
    /// id (a raise, a rescue match, reflection) builds its entry through
    /// the real registration path. Index `i` holds id `errno_base + i`.
    /// A pre-materialization MUTATION (`get_mut`) moves the entry into
    /// `slots`, which every reader checks first, so the dense slot
    /// shadows the cell from then on.
    errno: Box<[std::sync::OnceLock<ClassEntry>]>,
    errno_base: u32,
}

impl ClassEntry {
    /// Whether this class holds a row for instance method `name`, its own or
    /// one materialization flattened in. The mark sets speak for a row.
    fn has_row(&self, name: Symbol) -> bool {
        self.own_methods.contains(&name)
            || self.methods.contains_key(&name)
            || self.own_value_names.contains(&name)
    }
}

impl Entries {
    #[inline(always)]
    pub(super) fn get(&self, id: &u32) -> Option<&ClassEntry> {
        if let Some(e) = self.slots.get(*id as usize).and_then(|e| e.as_ref()) {
            return Some(e);
        }
        self.errno_get(*id)
    }

    /// The dense-slot miss tail: an errno id materializes on first touch;
    /// anything else (a runtime-minted id, an unregistered id) is a miss.
    fn errno_get(&self, id: u32) -> Option<&ClassEntry> {
        let i = id.checked_sub(self.errno_base)? as usize;
        let cell = self.errno.get(i)?;
        Some(cell.get_or_init(|| materialize_errno(id)))
    }

    pub(super) fn get_mut(&mut self, id: &u32) -> Option<&mut ClassEntry> {
        let at = *id as usize;
        // An errno id mutated before (or after) its first read shadows
        // its lazy cell into the dense slot; `take` moves an initialized
        // cell so no stale twin survives.
        if self.slots.get(at).is_none_or(|e| e.is_none())
            && let Some(i) = id.checked_sub(self.errno_base).map(|i| i as usize)
            && i < self.errno.len()
        {
            let e = self.errno[i]
                .take()
                .unwrap_or_else(|| materialize_errno(*id));
            if at >= self.slots.len() {
                self.slots.resize_with(at + 1, || None);
            }
            self.slots[at] = Some(e);
        }
        self.slots.get_mut(at).and_then(|e| e.as_mut())
    }

    #[inline(always)]
    pub(super) fn contains_key(&self, id: &u32) -> bool {
        // Existence never materializes: an errno id in range IS registered.
        self.slots.get(*id as usize).is_some_and(|e| e.is_some())
            || id
                .checked_sub(self.errno_base)
                .is_some_and(|i| (i as usize) < self.errno.len())
    }

    pub(super) fn insert(&mut self, id: u32, e: ClassEntry) {
        debug_assert!(
            id < zeo_abi::RUNTIME_CLASS_ID_BASE,
            "runtime-minted ids never enter the frozen registry"
        );
        let at = id as usize;
        if at >= self.slots.len() {
            self.slots.resize_with(at + 1, || None);
        }
        self.slots[at] = Some(e);
    }

    /// Record the deferred errno block's shape -- see the field docs.
    pub(super) fn set_errno_block(&mut self, base: u32, n: usize) {
        debug_assert!(self.errno.is_empty(), "one errno block per registry");
        self.errno_base = base;
        self.errno = (0..n).map(|_| std::sync::OnceLock::new()).collect();
    }

    /// Every entry, the deferred errno block INCLUDED -- enumeration
    /// (subclass listings, class-id walks) must see the whole hierarchy,
    /// so any still-lazy errno entry materializes first. Cold surfaces
    /// only; a boot-path walk belongs on [`Entries::iter_eager`].
    pub(super) fn iter(&self) -> impl Iterator<Item = (u32, &ClassEntry)> + '_ {
        for i in 0..self.errno.len() {
            let id = self.errno_base + i as u32;
            if self.slots.get(id as usize).is_some_and(|e| e.is_some()) {
                continue; // shadowed into the dense slots by a mutation
            }
            let _ = self.errno[i].get_or_init(|| materialize_errno(id));
        }
        self.iter_eager().chain(
            self.errno
                .iter()
                .enumerate()
                .filter_map(move |(i, c)| c.get().map(|e| (self.errno_base + i as u32, e))),
        )
    }

    /// Only the entries that already exist -- skips any errno entry still
    /// deferred (each is provably identical to the template until touched,
    /// so a scan for something no template row has may skip them). The
    /// boot-path install scan uses this; materializing 107 classes there
    /// would undo the deferral.
    pub(super) fn iter_eager(&self) -> impl Iterator<Item = (u32, &ClassEntry)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|e| (i as u32, e)))
    }
}

/// Build one errno class's entry through the REAL registration path
/// (`register_exception_subclass` against a scratch registry), so the lazy
/// copy can never drift from what an eager boot would have installed.
fn materialize_errno(id: u32) -> ClassEntry {
    let mut scratch = ClassRegistry::default();
    crate::builtins::exception::register_errno_class(&mut scratch, ClassId(id));
    scratch.entries.slots[id as usize]
        .take()
        .expect("register_errno_class installs the entry")
}

#[derive(Default)]
pub struct ClassRegistry {
    pub(super) entries: Entries,
    /// Fully-qualified class NAME -> id, so the runtime can construct an
    /// exception by name (`raise_error("ArgumentError", ...)`) without the
    /// generated program installing a name->constructor factory. Populated by
    /// `register` alongside `entries`. See `construct_exception`.
    pub(super) by_name: FMap<String, u32>,
    /// `(class, name)` -> `(ivar slot, is-writer)` for attr-GENERATED
    /// accessors (`REG_ACCESSOR_SLOT` rows). Registration data the value
    /// CallSite's fill consults to cache the slot instead of the
    /// trampoline; the method tables still carry the trampoline, and a
    /// name this misses just keeps it.
    pub(super) accessor_slots: FMap<(u32, Symbol), (u32, bool)>,
}

impl ClassRegistry {
    pub fn new() -> ClassRegistry {
        ClassRegistry::default()
    }

    /// One `REG_ACCESSOR_SLOT` row -- see [`ClassRegistry::accessor_slots`].
    pub fn register_accessor_slot(&mut self, id: ClassId, name: Symbol, slot: u32, writer: bool) {
        self.accessor_slots.insert((id.0, name), (slot, writer));
    }

    /// The cached-slot answer for `(id, name)`, when the resolved method
    /// is a generated accessor of `id` ITSELF (a subclass id misses and
    /// keeps the trampoline -- slower, never wrong).
    pub(super) fn accessor_slot(&self, id: ClassId, name: Symbol) -> Option<(u32, bool)> {
        self.accessor_slots.get(&(id.0, name)).copied()
    }

    /// Mirrors declaring a class's place in the hierarchy -- called once per
    /// class from that class's generated `__register` (or directly from
    /// generated `main()` for modules/builtins, which have no struct), with
    /// `ancestors` already fully linearized at zeo compile time.
    /// Defer the `ERRNO_CLASSES` block: every name resolves eagerly
    /// (raise-by-name, the `Errno::` constants), but the ~107
    /// near-identical entries materialize on first touch through
    /// [`Entries::get`]. `rows` must be the contiguous id block.
    pub fn defer_errno_block(&mut self, rows: &[(ClassId, &'static str)]) {
        let Some(&(ClassId(base), _)) = rows.first() else {
            return;
        };
        for (i, (id, name)) in rows.iter().enumerate() {
            debug_assert_eq!(id.0, base + i as u32, "errno block must be contiguous");
            self.by_name.insert((*name).to_string(), id.0);
        }
        self.entries.set_errno_block(base, rows.len());
    }

    pub fn register(
        &mut self,
        id: ClassId,
        name: &str,
        is_module: bool,
        ancestors: Vec<ClassId>,
        constructor: Option<ConstructorFn>,
    ) {
        self.by_name.insert(name.to_string(), id.0);
        super::note_chain(&ancestors);
        self.entries.insert(
            id.0,
            ClassEntry {
                name: name.to_string(),
                is_module,
                refinement_of: None,
                refines_singleton: false,
                ancestors,
                extends: Vec::new(),
                methods: FMap::default(),
                own_impls: FMap::default(),
                value_methods: FMap::default(),
                foreign_value_names: FSet::default(),
                own_value_names: FSet::default(),
                private_methods: FSet::default(),
                inherited_vis: FMap::default(),
                protected_methods: FSet::default(),
                class_method_marks: FMap::default(),
                undefined_methods: FSet::default(),
                aliases: FMap::default(),
                class_methods: FMap::default(),
                class_aliases: FMap::default(),
                singleton_super_targets: FMap::default(),
                own_methods: FSet::default(),
                own_class_methods: FSet::default(),
                constructor,
                allocator: None,
                flat_value: OnceLock::new(),
                flat_class: OnceLock::new(),
            },
        );
    }

    /// The flattened box-0 value-dispatch answer for `(id, name)`, building
    /// `id`'s map on first use. Outer `None` means `id` has no registry
    /// entry at all -- the caller must run the ordinary walk; inner `None`
    /// is a genuine miss (proceed to the alias/method_missing tail).
    ///
    /// A gated name answers the outer `None` too -- see [`gated_names`].
    pub(super) fn flat_value_hit(&self, id: ClassId, name: Symbol) -> Option<Option<FlatHit>> {
        let entry = self.entries.get(&id.0)?;
        let map = entry.flat_value.get_or_init(|| {
            let mut map: crate::FMap<Symbol, Option<FlatHit>> =
                gated_names(&entry.ancestors, Side::Instance)
                    .map(|n| (n, None))
                    .collect();
            // A name `undef`'d part-way up the chain must not be flattened in
            // from ABOVE that point -- `Complex` undefines `positive?`, so the
            // `Numeric` row behind it may never reach this table. Collected as
            // the walk descends, so an undef blocks its own ancestor's rows and
            // every one after it, and never the more-derived rows already in.
            let mut blocked: FSet<Symbol> = FSet::default();
            for &anc in entry.ancestors.iter() {
                // Reopen rows first, then the builtin table -- the walk's own
                // per-ancestor order; `or_insert`-style first-wins across
                // ancestors is the walk's most-derived-first rule.
                if let Some(anc_entry) = self.entries.get(&anc.0) {
                    blocked.extend(anc_entry.undefined_methods.iter().copied());
                    for (&(b, sym), &f) in &anc_entry.value_methods {
                        if b == 0 && !blocked.contains(&sym) {
                            map.entry(sym).or_insert(Some(FlatHit {
                                f,
                                owner: anc,
                                builtin: false,
                                frame_label: None,
                            }));
                        }
                    }
                }
                if let Some(lookup) = crate::builtins::class_table(anc) {
                    for &n in crate::builtins::gate::dispatch_names(anc, Side::Instance) {
                        let sym = Symbol::intern(n);
                        if blocked.contains(&sym) {
                            continue;
                        }
                        if let Some(f) = lookup(n) {
                            map.entry(sym).or_insert(Some(FlatHit {
                                f: ValueImpl::Rust(f),
                                owner: anc,
                                builtin: true,
                                frame_label: c_frame_label(anc, sym, '#'),
                            }));
                        }
                    }
                }
            }
            map
        });
        let hit = map
            .get(&name)
            .copied()
            .map_or(Some(None), |h| h.map(Some))?;
        // The flattened winner may be a row whose UNIT has not run. The map
        // is fill-once, so it cannot be filtered as it is built -- answering
        // "cannot say" instead sends the caller down the real walk, which
        // skips the concealed position and finds whatever ancestor genuinely
        // defines the name.
        if let Some(h) = hit
            && super::concealed::is_concealed(h.owner.0, name, false)
        {
            return None;
        }
        Some(hit)
    }

    /// `flat_value_hit`'s class-receiver twin: user `def self.x` rows over
    /// the builtin class-method table for `id` itself (no ancestry -- the
    /// walk the caller falls back to covers Class/Module).
    pub(super) fn flat_class_hit(&self, id: ClassId, name: Symbol) -> Option<FlatClassHit> {
        let entry = self.entries.get(&id.0)?;
        // See `flat_value_hit`: this map is keyed on `id` alone, so one
        // question answers for the whole of it.
        if super::concealed::is_concealed(id.0, name, true) {
            return None;
        }
        let map = entry.flat_class.get_or_init(|| {
            let mut map: crate::FMap<Symbol, Option<FlatClassHit>> =
                gated_names(std::slice::from_ref(&id), Side::Class)
                    .map(|n| (n, None))
                    .collect();
            // The rows every caller may see: the shared ones, plus -- when
            // the CLASS itself belongs to a box -- that box's, which for such
            // a class are the only ones it has. `box::Thrower.go` called from
            // main is exactly this, and a strict `bx == 0` filter answered
            // NoMethodError for a class's own method.
            //
            // What must NOT enter is a box's patch of a SHARED class
            // (`class Array` inside a box): that class's own box is 0, so
            // its `(N, name)` rows are filtered out here and a boxed caller
            // reads them through the ordinary walk instead.
            let owner_box = crate::boxes::class_box(id);
            for (&(bx, sym), &f) in &entry.class_methods {
                if bx == 0 || bx == owner_box {
                    map.entry(sym).or_insert(Some((f, None)));
                }
            }
            if let Some(lookup) = crate::builtins::class_method_table(id) {
                for &n in crate::builtins::gate::dispatch_names(id, Side::Class) {
                    if let Some(f) = lookup(n) {
                        let sym = Symbol::intern(n);
                        map.entry(sym)
                            .or_insert(Some((ValueImpl::Rust(f), c_frame_label(id, sym, '.'))));
                    }
                }
            }
            map
        });
        map.get(&name).copied().flatten()
    }

    /// Registers the no-`initialize` allocator backing `Class#allocate` --
    /// called once per user class from its generated `__register`, right after
    /// `register`. See `ClassEntry::allocator`.
    pub fn define_allocator(&mut self, id: ClassId, f: AllocatorFn) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.allocator = Some(f);
        }
    }

    /// Builds a fresh uninitialized instance of `id` via its registered
    /// allocator (`Class#allocate`), or `None` if the class registered none
    /// (a module/builtin). Does NOT run `initialize`.
    pub fn allocate_instance(&self, id: ClassId) -> Option<RubyValue> {
        let alloc = self.entries.get(&id.0).and_then(|e| e.allocator)?;
        Some(RubyValue::Object(alloc(id)))
    }

    /// Build an exception instance from a class NAME + message. Every built-in
    /// exception class registers its constructor `ConstructorFn` through
    /// `register_exceptions`, so the runtime constructs the object itself:
    /// allocate the struct and run `initialize(msg)` through the SAME trampoline
    /// `SomeError.new(msg)` uses. An unknown name is a zeo-rt bug (a `raise_error`
    /// site naming a class no exception defines). `Exception#initialize` only
    /// assigns `@message` and cannot signal, so a `Signal` here is a bug.
    ///
    /// `msg` is the WHOLE message, which matters for the `SystemCallError`
    /// family: their `initialize` composes one out of `strerror` plus its
    /// argument, and a raise site here has already composed the line CRuby
    /// prints ("No such file or directory @ rb_sysopen - /nope"). CRuby splits
    /// the same way -- `rb_syserr_fail_str` never runs `syserr_initialize`.
    pub fn construct_exception(&self, class_name: &str, msg: String) -> RubyValue {
        let id = self.by_name.get(class_name).copied();
        let ctor = id
            .and_then(|id| self.entries.get(&id))
            .and_then(|entry| entry.constructor);
        match (id, ctor) {
            (Some(id), Some(ctor)) => {
                let exc = ctor(
                    ClassId(id),
                    &[RubyValue::Str(crate::string_new(msg.clone()))],
                    None,
                )
                .expect("Exception#initialize can't signal");
                if class_name == "SystemCallError" || class_name.starts_with("Errno::") {
                    crate::builtins::exception::set_verbatim_message(&exc, msg);
                }
                exc
            }
            // No such class registered: a `raise_error` site naming a class no
            // exception defines (a zeo-rt bug), or a partial test registry.
            // Panic with the full message -- the same uncatchable fallback the
            // old registry-less `raise_error` used, so the real error still
            // surfaces rather than being masked by an "unknown class" note.
            _ => panic!("{class_name}: {msg}"),
        }
    }

    /// [`construct_exception`](Self::construct_exception) addressed by id --
    /// no by-name probe. The `SystemCallError`/`Errno::*` verbatim-message
    /// rule keys off the entry's REGISTERED name, so an id-addressed
    /// `SystemCallError` behaves exactly as the by-name channel. The panic
    /// fallback names the class from the ABI table, matching the by-name
    /// channel's `Class: msg` text.
    pub fn construct_exception_id(&self, id: ClassId, msg: String) -> RubyValue {
        match self.entries.get(&id.0) {
            Some(entry) if entry.constructor.is_some() => {
                let ctor = entry.constructor.expect("guarded by the arm");
                let exc = ctor(id, &[RubyValue::Str(crate::string_new(msg.clone()))], None)
                    .expect("Exception#initialize can't signal");
                if entry.name == "SystemCallError" || entry.name.starts_with("Errno::") {
                    crate::builtins::exception::set_verbatim_message(&exc, msg);
                }
                exc
            }
            _ => panic!("{}: {msg}", super::errors::exception_class_label(id)),
        }
    }

    /// Records `name` as DEFINED DIRECTLY on `id` (not inherited) -- emitted by
    /// codegen for each of the class's own `def`s, beside `mark_private`. See
    /// `ClassEntry::own_methods`.
    pub fn mark_own(&mut self, id: ClassId, name: Symbol) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.own_methods.insert(name);
        }
    }

    /// [`mark_own`](Self::mark_own) for a `def self.x` -- see
    /// `ClassEntry::own_class_methods`.
    pub fn mark_own_class_method(&mut self, id: ClassId, name: Symbol) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.own_class_methods.insert(name);
        }
    }

    /// [`mark_own`](Self::mark_own), one call per class instead of one per
    /// method -- what codegen emits for a class's whole `def` list.
    pub fn mark_own_rows(&mut self, id: ClassId, names: &[&str]) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.own_methods
                .extend(names.iter().map(|n| Symbol::intern(n)));
        }
    }

    /// Records that `id` is the holder `module`'s `refine target` block
    /// minted -- see [`ClassEntry::refinement_of`].
    pub fn mark_refinement(&mut self, id: ClassId, module: ClassId, target: ClassId) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.refinement_of = Some((module, target));
        }
    }

    /// See [`ClassEntry::refines_singleton`].
    pub fn mark_refines_singleton(&mut self, id: ClassId) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.refines_singleton = true;
        }
    }

    /// [`mark_own_class_method`](Self::mark_own_class_method)'s batch form.
    /// Record the modules `id`'s class body `extend`ed -- see
    /// [`ClassEntry::extends`]. Emitted only for a class that extends
    /// something, so the common program registers nothing.
    pub fn register_extends(&mut self, id: ClassId, mods: Vec<ClassId>) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.extends = mods;
        }
    }

    pub fn mark_own_class_method_rows(&mut self, id: ClassId, names: &[&str]) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.own_class_methods
                .extend(names.iter().map(|n| Symbol::intern(n)));
        }
    }

    /// [`define_value_method`](Self::define_value_method)'s batch form --
    /// the program's one `__VM_ROWS` static, applied after every `register`
    /// (each row's entry must exist; row order preserves last-wins).
    pub fn define_value_rows(&mut self, rows: &[(u32, u32, &str, ValueMethodFn)]) {
        for &(id, box_id, name, f) in rows {
            self.define_value_method(ClassId(id), box_id, Symbol::intern(name), f);
        }
    }

    /// The `__VM_FOREIGN` batch: which of the rows `define_value_rows` just
    /// installed came from an ancestor rather than this class -- see
    /// [`ClassEntry::foreign_value_names`].
    pub fn mark_foreign_value_rows(&mut self, rows: &[(u32, &str)]) {
        for &(id, name) in rows {
            if let Some(e) = self.entries.get_mut(&id) {
                e.foreign_value_names.insert(Symbol::intern(name));
            }
        }
    }

    /// [`define_class_method`](Self::define_class_method)'s batch form
    /// (`__CM_ROWS`).
    pub fn define_class_rows(&mut self, rows: &[(u32, &str, ValueMethodFn)]) {
        for &(id, name, f) in rows {
            self.define_class_method(ClassId(id), Symbol::intern(name), f);
        }
    }

    /// The `mark_private`/`mark_protected`/`mark_public` batch form
    /// (`__VIS_ROWS`; verb 0/1/2 respectively), plus the CLASS-method pair
    /// (`private_class_method`/`public_class_method`, verb 3/4). Rows apply IN
    /// ORDER: a later `public :m` promotion must clear an earlier
    /// private/protected stamp, and vice versa.
    pub fn mark_visibility_rows(&mut self, rows: &[(u32, &str, u8)]) {
        for &(id, name, verb) in rows {
            let sym = Symbol::intern(name);
            if verb < 3 {
                self.mark_inherited_visibility(ClassId(id), sym, verb);
            }
            match verb {
                0 => self.mark_private(ClassId(id), sym),
                1 => self.mark_protected(ClassId(id), sym),
                3 => self.mark_class_method_private(ClassId(id), sym),
                4 => self.mark_class_method_public(ClassId(id), sym),
                _ => self.mark_public(ClassId(id), sym),
            }
        }
    }

    /// The [`ClassEntry::inherited_vis`] half of a 0/1/2 row: a mark whose
    /// name has no row here to carry it.
    fn mark_inherited_visibility(&mut self, id: ClassId, name: Symbol, verb: u8) {
        let Some(e) = self.entries.get_mut(&id.0) else {
            return;
        };
        if e.has_row(name) {
            return;
        }
        let vis = match verb {
            0 => MethodVisibility::Private,
            1 => MethodVisibility::Protected,
            _ => MethodVisibility::Public,
        };
        e.inherited_vis.insert(name, vis);
    }

    /// The [`ClassEntry::inherited_vis`] mark `id` carries for `name`.
    pub(super) fn inherited_visibility(
        &self,
        id: ClassId,
        name: Symbol,
    ) -> Option<MethodVisibility> {
        self.entries.get(&id.0)?.inherited_vis.get(&name).copied()
    }

    /// Records `name` as a PRIVATE class method of `id` -- what
    /// `private_class_method` marks. See `ClassEntry::class_method_marks`.
    pub fn mark_class_method_private(&mut self, id: ClassId, name: Symbol) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.class_method_marks.insert(name, true);
        }
    }

    /// `public_class_method`'s half, which a subclass writes over the mark it
    /// inherits.
    pub fn mark_class_method_public(&mut self, id: ClassId, name: Symbol) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.class_method_marks.insert(name, false);
        }
    }

    /// Records `name` as PRIVATE on `id` -- emitted by codegen right after
    /// the method's own registration, for each `def` whose resolved
    /// visibility is private. See `ClassEntry::private_methods`.
    pub fn mark_private(&mut self, id: ClassId, name: Symbol) {
        self.entries
            .get_mut(&id.0)
            .expect("class must be registered before marking its methods private")
            .private_methods
            .insert(name);
    }

    pub(super) fn is_private(&self, id: ClassId, name: Symbol) -> bool {
        self.entries
            .get(&id.0)
            .is_some_and(|e| e.private_methods.contains(&name))
    }

    pub(super) fn is_protected(&self, id: ClassId, name: Symbol) -> bool {
        self.entries
            .get(&id.0)
            .is_some_and(|e| e.protected_methods.contains(&name))
    }

    /// Records `name` as PROTECTED on `id` -- emitted by codegen beside
    /// `mark_private` for each `def` whose resolved visibility is protected.
    /// See `ClassEntry::protected_methods`.
    pub fn mark_protected(&mut self, id: ClassId, name: Symbol) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.protected_methods.insert(name);
        }
    }

    /// Restores `name` to PUBLIC on `id` -- clears any private/protected mark.
    /// Emitted for a `public :m` that promotes an inherited private/protected
    /// method (materialization first stamps it with the ancestor's visibility;
    /// this override wins). See `ClassEntry::visibility_overrides` in zeo.
    pub fn mark_public(&mut self, id: ClassId, name: Symbol) {
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.private_methods.remove(&name);
            e.protected_methods.remove(&name);
        }
    }

    /// The visibility `id` records for `name` IF it defines or materializes it
    /// (an own `def`, a builtin reopen, or an inherited method flattened in),
    /// else `None`. Answers only THIS class's table -- the MRO walk is the
    /// caller's (`instance_method_visibility`).
    pub(super) fn own_method_visibility(
        &self,
        id: ClassId,
        name: Symbol,
    ) -> Option<MethodVisibility> {
        let e = self.entries.get(&id.0)?;
        // A row whose UNIT has not run is not a method yet, and its
        // visibility is not this class's answer -- the walk must carry on to
        // the builtin table behind it. Without this a unit nobody required
        // made `Module#method_added` read as a public user method, so
        // `private_method_defined?(:method_added)` was false.
        if !e.has_row(name) || super::concealed::is_concealed(id.0, name, false) {
            return e.inherited_vis.get(&name).copied();
        }
        Some(if e.protected_methods.contains(&name) {
            MethodVisibility::Protected
        } else if e.private_methods.contains(&name) {
            MethodVisibility::Private
        } else {
            MethodVisibility::Public
        })
    }

    /// Registers a builtin-reopen method -- called from generated `main()`
    /// right after the builtin's own `register`, one call per `def` in a
    /// `class String ... end` reopen. `box_id` is the box the reopen was
    /// written in (0 for the root program; a box's overlay methods register
    /// under its id and are visible only from that box's code). See
    /// `ValueMethodFn`'s docs for the precedence contract.
    pub fn define_value_method(
        &mut self,
        id: ClassId,
        box_id: u32,
        name: Symbol,
        f: ValueMethodFn,
    ) {
        let entry = self.entries.get_mut(&id.0).unwrap_or_else(|| {
            panic!(
                "class {} must be registered before defining `{}` on it",
                id.0,
                name.name()
            )
        });
        entry
            .value_methods
            .insert((box_id, name), ValueImpl::Rust(f));
        entry.own_value_names.insert(name);
    }

    /// [`define_value_method`](Self::define_value_method)'s C twin: a
    /// Cranelift-compiled reopen/top-level row (`VmRow`).
    pub fn define_value_method_c(
        &mut self,
        id: ClassId,
        box_id: u32,
        name: Symbol,
        f: crate::capi::ValueFn,
    ) {
        let entry = self.entries.get_mut(&id.0).unwrap_or_else(|| {
            panic!(
                "class {} must be registered before defining `{}` on it",
                id.0,
                name.name()
            )
        });
        entry.value_methods.insert((box_id, name), ValueImpl::C(f));
        entry.own_value_names.insert(name);
    }

    /// Files an object-channel row on the VALUE channel too when `id` is a
    /// subclass of `Proc`, `Thread` or `Fiber`.
    ///
    /// Their instances are the native value itself, which
    /// dispatch looks up as bare values, so a method on the object channel
    /// alone would be listed by `instance_methods` and never answer. The row
    /// is not noted in `own_value_names`: `methods` already says who owns it.
    pub fn mirror_native_value_row(&mut self, id: ClassId, name: Symbol, f: crate::capi::ValueFn) {
        if let Some(entry) = self.entries.get_mut(&id.0)
            && !entry.is_module
            && entry
                .ancestors
                .iter()
                .any(|a| zeo_abi::is_bare_value_root(*a))
        {
            entry.value_methods.insert((0, name), ValueImpl::C(f));
        }
    }

    /// Replace an ALREADY-REGISTERED class's linearized ancestry -- the
    /// compile-time answer for a BOOTSTRAP class (the built-in exception tree)
    /// whose chain a reachable `C.prepend(M)` / `C.include(M)` changed. Those
    /// classes register once in `with_core`, so codegen has no `register` call
    /// of its own to carry the new chain, and re-registering would reinstall
    /// the native method set over the program's own deltas.
    pub fn set_ancestors(&mut self, id: ClassId, ancestors: Vec<ClassId>) {
        super::note_chain(&ancestors);
        if let Some(e) = self.entries.get_mut(&id.0) {
            e.ancestors = ancestors;
        }
    }

    /// Records an `undef name` -- see `ClassEntry::undefined_methods`.
    pub fn mark_undefined(&mut self, id: ClassId, name: Symbol) {
        self.entries
            .get_mut(&id.0)
            .expect("class must be registered before undefining methods on it")
            .undefined_methods
            .insert(name);
    }

    /// Records an alias of an inherited BUILTIN method (see
    /// `ClassEntry::aliases`) -- emitted by codegen next to the class's
    /// registration. Pure data here; `validate_alias_source` (run as the
    /// aliasing body finishes) is what raises `NameError` for a source that
    /// resolves nowhere.
    /// The NEW names `id`'s own builtin-alias rows define -- what reflection
    /// has to list, since an alias is a name indirection here rather than a
    /// copied method entry. Empty for an unregistered or aliasless id.
    /// An alias takes the visibility of what it aliases, so each new name
    /// comes back with its SOURCE beside it -- reflection has to know which
    /// row to ask about.
    pub(super) fn alias_rows(&self, id: ClassId) -> Vec<(Symbol, Symbol)> {
        let effective = effective_box(id, crate::boxes::current_box());
        self.entries
            .get(&id.0)
            .map(|e| {
                e.aliases
                    .iter()
                    .filter(|((bx, _), _)| *bx == 0 || *bx == effective)
                    .map(|(&(_, n), &o)| (n, o))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Installs `new` on `id` from the first ancestor ABOVE `id` that supplies
    /// `old` -- a compiled row, a registered value row, or a native builtin
    /// table entry. `false` when nothing above it does, and the caller records
    /// the ordinary name indirection instead.
    ///
    /// Only for the main box: `methods` is the table an object receiver reads
    /// and it carries no box axis, so a boxed alias keeps the indirection.
    fn bind_alias_above(&mut self, id: ClassId, box_id: u32, new: &str, old: &str) -> bool {
        if box_id != 0 {
            return false;
        }
        let (Some(entry), old_sym) = (self.entries.get(&id.0), Symbol::intern(old)) else {
            return false;
        };
        // The class's OWN native row comes first: a builtin's `def` registers
        // a value row that SHADOWS the native table rather than replacing it,
        // so `class Array; alias_method :was_first, :first; end` then
        // `def first` must keep the native body. Only the class's compiled
        // rows are skipped, which is what a later `def` writes.
        let mut chain = vec![id];
        chain.extend(entry.ancestors.iter().skip_while(|&&a| a != id).skip(1));
        let found = chain.into_iter().find_map(|anc| {
            let e = self.entries.get(&anc.0);
            let native = crate::builtins::class_table(anc)
                .and_then(|t| t(old))
                .map(super::ValueImpl::Rust);
            if anc == id {
                return native.map(|v| (None, Some(v)));
            }
            let compiled = e.and_then(|e| e.methods.get(&old_sym)).cloned();
            let value = e
                .and_then(|e| e.value_methods.get(&(0, old_sym)).copied())
                .or(native);
            (compiled.is_some() || value.is_some()).then_some((compiled, value))
        });
        let Some((compiled, value)) = found else {
            return false;
        };
        let Some(m) = compiled.or_else(|| value.map(super::lookup::value_fn_impl)) else {
            return false;
        };
        let new_sym = Symbol::intern(new);
        let entry = self
            .entries
            .get_mut(&id.0)
            .expect("the entry was just read above");
        // Both channels: an object receiver reads `methods`, a bare Array or
        // String reads `value_methods`, and the aliasing class may be either
        // kind. A value row also has to exist for the reflection surface,
        // which asks the value channel for a builtin.
        entry.methods.insert(new_sym, m);
        if let Some(v) = value {
            entry.value_methods.insert((box_id, new_sym), v);
        }
        entry.own_methods.insert(new_sym);
        true
    }

    /// `eager` binds the ancestor's body ONCE instead of recording the name.
    /// The aliasing class writes `old` itself further down the program, and a
    /// name indirection resolves live -- so it would follow that later `def`,
    /// which ruby's `rb_alias` does not. Falls back to the indirection when
    /// nothing above the class supplies `old`, so the `NameError` timing that
    /// `validate_alias_source` owns is unchanged.
    pub fn register_alias(&mut self, id: ClassId, box_id: u32, new: &str, old: &str, eager: bool) {
        if eager && self.bind_alias_above(id, box_id, new, old) {
            return;
        }
        let Some(entry) = self.entries.get_mut(&id.0) else {
            // NEVER an `expect`. This runs from `zeo_rt_main`, across an
            // `extern "C"` boundary that cannot unwind, so a panic here
            // aborts the process rather than raising. A box's
            // `class << self; alias_method ...; end` reaches this arm.
            tracing::warn!(
                class = id.0,
                box_id,
                new,
                old,
                "alias on an unregistered class"
            );
            return;
        };
        entry
            .aliases
            .insert((box_id, Symbol::intern(new)), Symbol::intern(old));
    }

    /// Whether `id`'s own body `undef`'d `name` -- the lookup TERMINATOR
    /// `respond_to?`'s ancestor walk consults.
    pub(super) fn is_undefined(&self, id: ClassId, name: Symbol) -> bool {
        self.entries
            .get(&id.0)
            .is_some_and(|e| e.undefined_methods.contains(&name))
    }

    /// [`Registry::register_alias`]'s singleton-side twin -- see
    /// `ClassEntry::class_aliases`.
    pub fn register_class_alias(&mut self, id: ClassId, box_id: u32, new: &str, old: &str) {
        let Some(entry) = self.entries.get_mut(&id.0) else {
            tracing::warn!(
                class = id.0,
                box_id,
                new,
                old,
                "class alias on an unregistered class"
            );
            return;
        };
        entry
            .class_aliases
            .insert((box_id, Symbol::intern(new)), Symbol::intern(old));
    }

    /// The alias indirection `box_id` sees for `id`, by the same rule the
    /// method tables use: the box's own, then the shared one.
    pub(super) fn alias_target(
        &self,
        id: ClassId,
        box_id: u32,
        name: Symbol,
        class_side: bool,
    ) -> Option<Symbol> {
        let entry = self.entries.get(&id.0)?;
        let table = match class_side {
            true => &entry.class_aliases,
            false => &entry.aliases,
        };
        let effective = effective_box(id, box_id);
        if effective != 0
            && let Some(&old) = table.get(&(effective, name))
        {
            return Some(old);
        }
        table.get(&(0, name)).copied()
    }

    /// Registers one `def self.x` for dynamic dispatch -- see
    /// `ClassEntry::class_methods`' docs.
    pub fn define_class_method(&mut self, id: ClassId, name: Symbol, f: ValueMethodFn) {
        self.entries
            .get_mut(&id.0)
            .expect("class must be registered before defining class methods on it")
            .class_methods
            .insert((0, name), ValueImpl::Rust(f));
    }

    /// [`define_class_method`](Self::define_class_method)'s C twin: a
    /// Cranelift-compiled `def self.x` row (`CmRow`). `box_id` is the box the
    /// definition was WRITTEN in, so a box's reopen of a shared class stays
    /// its own -- the class-method twin of `define_value_method_c`.
    pub fn define_class_method_c(
        &mut self,
        id: ClassId,
        box_id: u32,
        name: Symbol,
        f: crate::capi::ValueFn,
    ) {
        self.entries
            .get_mut(&id.0)
            .unwrap_or_else(|| {
                panic!(
                    "class {} must be registered before defining class method {name:?} on it",
                    id.0
                )
            })
            .class_methods
            .insert((box_id, name), ValueImpl::C(f));
    }

    /// Registers one `extend`ed-module method copy as a singleton-chain
    /// super target on the EXTENDING class -- see
    /// `ClassEntry::singleton_super_targets`.
    pub fn define_singleton_super_target(
        &mut self,
        id: ClassId,
        module: ClassId,
        name: Symbol,
        f: ValueMethodFn,
    ) {
        self.entries
            .get_mut(&id.0)
            .expect("class must be registered before defining class methods on it")
            .singleton_super_targets
            .insert((module.0, name), ValueImpl::Rust(f));
    }

    /// [`define_singleton_super_target`](Self::define_singleton_super_target)'s
    /// C twin: a Cranelift-compiled trampoline as the `(module, name)` copy.
    pub fn define_singleton_super_target_c(
        &mut self,
        id: ClassId,
        module: ClassId,
        name: Symbol,
        f: crate::capi::ValueFn,
    ) {
        self.entries
            .get_mut(&id.0)
            .expect("class must be registered before defining class methods on it")
            .singleton_super_targets
            .insert((module.0, name), ValueImpl::C(f));
    }

    /// The runtime-mutable path `define_method`/`define_singleton_method`
    /// actually go through: a real `HashMap` insert, no compile-time
    /// literal-name restriction (contrast zeo's `walk_scope`, which can
    /// only register a `define_method` as a scope if the name is a literal).
    pub fn define_method(&mut self, id: ClassId, name: Symbol, f: MethodFn) {
        self.entries
            .get_mut(&id.0)
            .expect("class must be registered before defining methods on it")
            .methods
            .insert(name, MethodImpl::from_fn(f));
    }

    /// [`define_method`](Self::define_method)'s C twin: a Cranelift-compiled
    /// object-channel row (`ObjRow` -- the CLIF `ruby_class! dispatch{}`
    /// equivalent), registered as [`MethodImpl::CValue`].
    pub fn define_method_c(&mut self, id: ClassId, name: Symbol, f: crate::capi::ValueFn) {
        self.entries
            .get_mut(&id.0)
            .expect("class must be registered before defining methods on it")
            .methods
            .insert(name, MethodImpl::CValue(f));
    }

    /// [`define_super_target_value`](Self::define_super_target_value)'s C
    /// twin: a CLIF trampoline is already receiver-generic, so it serves
    /// as the own-`super`-target row directly.
    pub fn define_super_target_value_c(
        &mut self,
        id: ClassId,
        name: Symbol,
        f: crate::capi::ValueFn,
    ) {
        self.entries
            .get_mut(&id.0)
            .expect("class must be registered before defining methods on it")
            .own_impls
            .insert(name, MethodImpl::CValue(f));
    }

    /// `define_method` that ALSO records the row as this class's own
    /// `super` target -- the native exception method sets use this (every
    /// exception id carries the natives, so a `super` walk finds them at
    /// the first ancestor, behaviorally identical to CRuby finding them on
    /// `Exception`).
    pub fn define_method_own(&mut self, id: ClassId, name: Symbol, f: MethodFn) {
        let e = self
            .entries
            .get_mut(&id.0)
            .expect("class must be registered before defining methods on it");
        e.methods.insert(name, MethodImpl::from_fn(f));
        e.own_impls.insert(name, MethodImpl::from_fn(f));
    }

    /// Copies the flattened `methods` row for `name` into `own_impls` --
    /// emitted by codegen for each method a class defines DIRECTLY whose
    /// flattened winner is that own definition (everything except a
    /// prepend-shadowed own def), after all registration/delta rows landed.
    pub fn promote_own_impl(&mut self, id: ClassId, name: Symbol) {
        if let Some(e) = self.entries.get_mut(&id.0)
            && let Some(m) = e.methods.get(&name).cloned()
        {
            e.own_impls.insert(name, m);
        }
    }

    /// Registers a dynamic-self free function as an own `super` target --
    /// the bridge shape for an own def SHADOWED in its own class's
    /// flattened table (its body exists only as a `RubyValue`-self fn).
    pub fn define_super_target_value(&mut self, id: ClassId, name: Symbol, f: ValueMethodFn) {
        let e = self
            .entries
            .get_mut(&id.0)
            .expect("class must be registered before defining methods on it");
        e.own_impls.insert(
            name,
            MethodImpl::Dynamic(Arc::new(
                move |recv: &RObj, args: &[RubyValue], block: Option<RubyValue>| {
                    f(&RubyValue::Object(recv.clone()), args, block)
                },
            )),
        );
    }

    /// This class's OWN contribution to an MRO walk -- see
    /// `ClassEntry::own_impls`.
    pub(super) fn super_target(&self, id: ClassId, name: Symbol) -> Option<&MethodImpl> {
        self.entries.get(&id.0)?.own_impls.get(&name)
    }

    pub(super) fn lookup(&self, id: ClassId, name: Symbol) -> Option<&MethodImpl> {
        if super::concealed::is_concealed(id.0, name, false) {
            return None;
        }
        self.entries.get(&id.0)?.methods.get(&name)
    }

    /// `lookup` with CRuby's real resolution shape behind it: the flat
    /// materialized probe first (the hot path -- compile-time
    /// materialization flattens every reachable method onto each class, so
    /// this hit rate is ~100%), then a genuine ANCESTOR WALK over the
    /// registry entries as insurance for any row materialization missed.
    /// An `undef`'d name TERMINATES the walk at the class that undefined
    /// it (CRuby inserts a lookup-stopping "undefined" entry, it never
    /// deletes) -- checked per ancestor, so an ancestor's undef shadows a
    /// definition above it while the receiver's own materialized set stays
    /// authoritative below it. This is the dispatch shape `Ruby::Box`'s
    /// per-box overlays extend later (the walk gains a box dimension).
    pub(super) fn lookup_mro(&self, id: ClassId, name: Symbol) -> Option<&MethodImpl> {
        // A RUNTIME `undef_method` (`undef :m if <cond>`) tombstones the name in
        // the overlay, which this frozen table was built too early to know
        // about. Each position is checked there first so a tombstone terminates
        // the walk exactly as a compile-time `undef` does -- gated on
        // `is_live`, so the ordinary lock-free path is untouched.
        let overlay_live = crate::runtime_meta::is_live();
        let tombstoned =
            |cid: ClassId| overlay_live && crate::runtime_meta::overlay_is_undefined(cid, name);
        // `remove_method`'s tombstone SKIPS a position instead of ending the
        // walk. It has to be consulted here too, because this table is
        // FLATTENED: a class that removed its own definition still carries the
        // inherited copy materialization put in its row, and answering from it
        // would undo the removal.
        let removed =
            |cid: ClassId| overlay_live && crate::runtime_meta::overlay_is_removed(cid, name);
        if tombstoned(id) {
            return None;
        }
        // A position that has no object-channel row but DOES have a VALUE one
        // (a builtin REOPEN, and every method of a namespace-slot builtin whose
        // body is Ruby -- `WeakRef`) ends this walk: answering from further up
        // would step over the nearer definition. The caller's own per-ancestor
        // walk probes both channels and resolves it. Gated on the entry having
        // any value rows at all, which no ordinary user class does.
        let shadowed =
            |e: &ClassEntry| !e.own_value_names.is_empty() && e.own_value_names.contains(&name);
        // A row a compiled-in UNIT wrote, whose file has not run: the
        // position contributes nothing at all, so the walk carries past it
        // to the ancestor that really defines the name -- which is what
        // ruby's walk finds while the `require` is still ahead.
        let hidden = |cid: ClassId| super::concealed::is_concealed(cid.0, name, false);
        if let Some(e) = self
            .entries
            .get(&id.0)
            .filter(|_| !removed(id) && !hidden(id))
        {
            if let Some(m) = e.methods.get(&name) {
                // The flattened row may have come from an ANCESTOR that a
                // runtime `undef_method` has since retired -- `module M; def
                // doomed; end; end` mixed into a class, then `M.undef_method
                // :doomed`. Materialization copied the body onto every
                // includer, so the tombstone sits somewhere this probe never
                // looks. Only when the overlay is live, and only up to the
                // position that really defines the name: a nearer own
                // definition still wins, as it does in ruby.
                if overlay_live && self.retired_before_owner(id, name) {
                    return None;
                }
                return Some(m);
            }
            if e.undefined_methods.contains(&name) || shadowed(e) {
                return None;
            }
        }
        for &anc in self.ancestors_of(id).iter().skip(1) {
            if tombstoned(anc) {
                return None;
            }
            if removed(anc) || hidden(anc) {
                continue;
            }
            let Some(e) = self.entries.get(&anc.0) else {
                continue;
            };
            if let Some(m) = e.methods.get(&name) {
                return Some(m);
            }
            if e.undefined_methods.contains(&name) || shadowed(e) {
                return None;
            }
        }
        None
    }

    /// Whether `name` is defined DIRECTLY on `id` (a `def` here, or a builtin
    /// reopen), as opposed to materialized in from an ancestor. This is the
    /// signal `Method#owner` needs: materialization copies an inherited method
    /// onto every descendant's `methods` table, so `lookup` can't tell where it
    /// originated, but `own_methods`/`value_methods` record only local defs.
    /// Whether an `undef_method` tombstone sits between `id` and the position
    /// that actually defines `name` -- see the flattened-row check in
    /// [`Registry::lookup_mro`].
    pub(super) fn retired_before_owner(&self, id: ClassId, name: Symbol) -> bool {
        for &anc in self.ancestors_of(id) {
            if crate::runtime_meta::overlay_is_undefined(anc, name) {
                return true;
            }
            // A REMOVED name means this ancestor defines nothing here any
            // more, so the search for the owner carries past it.
            if crate::runtime_meta::overlay_is_removed(anc, name) {
                continue;
            }
            if self.defines_own(anc, name) {
                return false;
            }
        }
        false
    }

    pub(crate) fn defines_own(&self, id: ClassId, name: Symbol) -> bool {
        let Some(e) = self.entries.get(&id.0) else {
            return false;
        };
        // A FOREIGN value row is one this class only inherited -- a `module
        // Kernel` reopen flattens its rows onto every class in the chain, and
        // each one registers a row of its own so dispatch is one probe. That
        // makes the row present here but not OWNED, which is what `#owner`,
        // `instance_methods(false)` and the `super` walk each ask.
        (e.own_methods.contains(&name) || e.own_value_names.contains(&name))
            && !e.foreign_value_names.contains(&name)
            && !super::concealed::is_concealed(id.0, name, false)
    }

    /// This class's registered instance-method names, each tagged private/not,
    /// excluding `undef`'d names -- the registry half of `instance_methods`/
    /// `methods` reflection. `own_only` narrows the user-method set to those
    /// DEFINED DIRECTLY on the class (for `instance_methods(false)`); builtin
    /// reopens (`value_methods`) are always own. When `own_only` is set but the
    /// class recorded no own-set (e.g. a builtin with no reopens), nothing is
    /// dropped only because there is nothing to drop.
    pub(super) fn own_instance_method_names(
        &self,
        id: ClassId,
        own_only: bool,
    ) -> Vec<(Symbol, MethodVisibility)> {
        let Some(e) = self.entries.get(&id.0) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let consider = |name: Symbol,
                        seen: &mut HashSet<Symbol>,
                        out: &mut Vec<(Symbol, MethodVisibility)>| {
            // A row whose unit has not run is not a method yet, and
            // `instance_methods`/`respond_to?` must not report one.
            if e.undefined_methods.contains(&name)
                || super::concealed::is_concealed(id.0, name, false)
                || !seen.insert(name)
            {
                return;
            }
            let vis = if e.protected_methods.contains(&name) {
                MethodVisibility::Protected
            } else if e.private_methods.contains(&name) {
                MethodVisibility::Private
            } else {
                MethodVisibility::Public
            };
            out.push((name, vis));
        };
        // `own_methods` is the authoritative "defined directly here" set --
        // and the ONLY reliable source for a MODULE, whose instance methods
        // live on its includers rather than its own `methods` map.
        for &name in &e.own_methods {
            consider(name, &mut seen, &mut out);
        }
        // A builtin reopen's rows are own to the reopened class -- except a
        // FOREIGN one, which a `module Comparable` reopen flattened onto this
        // class so dispatch is one probe. `instance_methods(false)` asks the
        // same question `#owner` does, so both read the same mark.
        for (_, name) in e.value_methods.keys() {
            if own_only && e.foreign_value_names.contains(name) {
                continue;
            }
            // A row [`mirror_native_value_row`](Self::mirror_native_value_row)
            // copied here: `own_methods`, read above, is what owns it.
            if own_only && !e.own_value_names.contains(name) && e.methods.contains_key(name) {
                continue;
            }
            consider(*name, &mut seen, &mut out);
        }
        for (&name, &vis) in &e.inherited_vis {
            if seen.insert(name) {
                out.push((name, vis));
            }
        }
        if !own_only {
            // The materialized set adds the inherited methods flattened onto a
            // concrete class at compile time.
            for name in e.methods.keys().copied() {
                consider(name, &mut seen, &mut out);
            }
        }
        out
    }

    /// This class's OWN `def self.x` names -- the registry half of
    /// `SomeClass.singleton_methods`/`.methods`. `own_only` narrows to the
    /// names written HERE (`singleton_methods(false)`); the wide form is the
    /// materialized map, which already carries every inherited class method.
    pub(super) fn own_class_method_names(&self, id: ClassId, own_only: bool) -> Vec<Symbol> {
        let Some(e) = self.entries.get(&id.0) else {
            return Vec::new();
        };
        match own_only {
            // `own_class_methods` is a name set with no box axis, so a name
            // only a BOX defined would be reported to main. Keep the names
            // this caller can actually resolve, which is the same question
            // asked once rather than a second table to keep in step.
            true => {
                let box_id = crate::boxes::current_box();
                e.own_class_methods
                    .iter()
                    .copied()
                    .filter(|&n| self.lookup_class_method(id, box_id, n).is_some())
                    .collect()
            }
            // Only the rows this caller may SEE, or `singleton_methods` and
            // `methods` report a box's `def self.x` to main.
            false => {
                let effective = effective_box(id, crate::boxes::current_box());
                e.class_methods
                    .keys()
                    .filter(|(bx, _)| *bx == 0 || *bx == effective)
                    .map(|&(_, sym)| sym)
                    .filter(|&sym| !super::concealed::is_concealed(id.0, sym, true))
                    .collect()
            }
        }
    }

    /// Whether `id`'s `def self.<name>` is written HERE rather than
    /// materialized down from an ancestor -- the distinction the flattened
    /// `class_methods` map cannot make. An empty own-set means this class
    /// wrote none, which is exactly what a subclass that only INHERITS class
    /// methods looks like.
    pub(super) fn class_method_is_own(&self, id: ClassId, name: Symbol) -> bool {
        self.entries
            .get(&id.0)
            .is_some_and(|e| e.own_class_methods.contains(&name))
    }

    /// The `(caller's box, name)` probe with the root fallback -- CRuby's
    /// def->box resolution rule: a box's own patch wins inside the box,
    /// root patches are visible everywhere, and nothing else is.
    /// One class-method row, the box's own before main's. Same rule as
    /// [`lookup_value_method`](Self::lookup_value_method): a box sees its own
    /// definition, then falls back to the shared one, and box 0 sees only
    /// the shared one.
    pub(super) fn lookup_class_method(
        &self,
        id: ClassId,
        box_id: u32,
        name: Symbol,
    ) -> Option<ValueImpl> {
        // A per-box builtin overlay registers no entry, and its rows live on
        // the root it patches -- so every class-method question normalizes
        // here rather than at each caller. `remove_method` inside a box's
        // `class << self` asked about the overlay id and was told the method
        // did not exist.
        let id = ClassId(crate::boxes::overlay_root(id.0));
        if super::concealed::is_concealed(id.0, name, true) {
            return None;
        }
        let entry = self.entries.get(&id.0)?;
        let effective = effective_box(id, box_id);
        if effective != 0
            && let Some(f) = entry.class_methods.get(&(effective, name))
        {
            return Some(*f);
        }
        entry.class_methods.get(&(0, name)).copied()
    }

    pub(super) fn lookup_value_method(
        &self,
        id: ClassId,
        box_id: u32,
        name: Symbol,
    ) -> Option<ValueImpl> {
        if super::concealed::is_concealed(id.0, name, false) {
            return None;
        }
        let entry = self.entries.get(&id.0)?;
        if box_id != 0
            && let Some(f) = entry.value_methods.get(&(box_id, name))
        {
            return Some(*f);
        }
        entry.value_methods.get(&(0, name)).copied()
    }

    pub(super) fn ancestors_of(&self, id: ClassId) -> &[ClassId] {
        self.entries.get(&id.0).map_or(&[], |e| &e.ancestors)
    }
}

/// The class registry is installed exactly once, from generated `main()`,
/// before any `Thread`/`Ractor` spawns anything -- a `OnceLock`
/// (not a `thread_local!`) gives
/// lock-free reads forever after that single write, and is itself the
/// correct semantic choice regardless of concurrency: classes/methods are
/// genuinely process-wide-shared in real Ruby, not per-thread state.
pub(super) static REGISTRY: OnceLock<ClassRegistry> = OnceLock::new();

pub(super) fn registry() -> &'static ClassRegistry {
    REGISTRY
        .get()
        .expect("class registry not installed -- install_class_registry must run first")
}

/// Whether an instance method `name` is registered directly on class `id` (its
/// flat, materialized `methods` table) -- the value-subclass constructor uses
/// this to decide whether to run a user `initialize` or seed the payload from
/// the args directly.
pub fn has_instance_method(id: ClassId, name: Symbol) -> bool {
    registry().lookup(id, name).is_some()
}

/// Class ids carrying a box-0 `to_s`/`inspect` builtin reopen, precomputed at
/// install: `display_with`/`inspect_with` probe the registry per RENDERED
/// VALUE to honor `class Integer; def to_s`-style overrides, and almost every
/// program has none -- this set makes that probe a lock-free contains check.
static DISPLAY_REOPENS: OnceLock<crate::FSet<u32>> = OnceLock::new();

/// Whether `id` might carry a display-affecting reopen. `true` before the
/// registry is installed (unit tests run registry-less), so the probe is
/// never skipped when it could matter.
pub(crate) fn has_display_reopen(id: ClassId) -> bool {
    match DISPLAY_REOPENS.get() {
        Some(set) => set.contains(&id.0),
        None => true,
    }
}

/// Called once from generated `main()`, after every class's `__register` has
/// populated the registry passed in.
pub fn install_class_registry(registry: ClassRegistry) {
    let to_s = crate::symbol::wk::to_s();
    let inspect = crate::symbol::wk::inspect();
    let mut reopens = crate::FSet::default();
    // `iter_eager`: a deferred errno entry has no value_methods (no
    // template row is one), so the reopen scan may skip the lazy block --
    // a full iter here would materialize all 107 at every boot.
    for (id, entry) in registry.entries.iter_eager() {
        if entry
            .value_methods
            .keys()
            .any(|&(b, s)| b == 0 && (s == to_s || s == inspect))
        {
            reopens.insert(id);
        }
    }
    let _ = DISPLAY_REOPENS.set(reopens);
    REGISTRY
        .set(registry)
        .unwrap_or_else(|_| panic!("class registry installed twice"));
}
