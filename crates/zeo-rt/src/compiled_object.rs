//! The generic user-object the Cranelift backend allocates: where the rustc
//! backend monomorphizes one Rust struct per Ruby class (`ruby_class!` +
//! `IvarCell<N>`), CLIF programs share ONE concrete type whose per-class
//! shape lives in a [`ClassLayout`] row -- ivar names in slot order plus the
//! hidden `Struct`/`Data` member count -- installed into [`LAYOUTS`] by
//! `register_program` (or [`register_layout`] directly, in unit tests).
//! Ivar storage comes in two shapes over one implementation (same lock
//! discipline, same sole-thread fast path): layouts of 8 slots or fewer
//! ride an inline `IvarCell<N>` in the `Arc` block, and only wider
//! layouts pay [`IvarSlots`], the size-erased boxed-slice twin.

use crate::RubyValue;
use crate::dispatch::{RObj, RubyObject};
use crate::ivars::{IvarCell, IvarSlots};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use zeo_abi::ClassId;

/// One compiled class's object shape. `'static` because layouts live in
/// the program's `.rodata` (or are leaked once at registration) -- an
/// object holds a plain reference, never a count.
pub struct ClassLayout {
    /// Declared ivar names WITHOUT the `@`, in slot order (the compiler's
    /// parent-first slot layout). They start at slot [`hidden`].
    pub names: &'static [&'static str],
    /// How many hidden `Struct`/`Data` member slots come FIRST, before the
    /// named ones.
    ///
    /// First, not last, and that is the whole point: a subclass of a compiled
    /// struct inherits the member list, and putting the members after the
    /// named ivars moved them whenever the subclass declared one of its own.
    /// `Sub < Struct.new(:example)` with an `@p` then had `@p` where its
    /// ancestor's compiled `initialize` writes the member, so `super` wrote
    /// the member's value into `@p` and the member read back nil.
    pub hidden: usize,
}

impl ClassLayout {
    /// Total slot count: hidden members then named ivars.
    fn slots(&self) -> usize {
        self.names.len() + self.hidden
    }
}

/// The per-class layout table `zeo_rt_object_alloc` reads. Write-once-ish:
/// `register_program` fills it before the toplevel runs; the lock is
/// uncontended forever after.
static LAYOUTS: std::sync::RwLock<Option<crate::FMap<u32, &'static ClassLayout>>> =
    std::sync::RwLock::new(None);

/// Install one class's layout -- `register_program`'s per-`ClassDesc` step.
pub fn register_layout(id: ClassId, layout: &'static ClassLayout) {
    LAYOUTS
        .write()
        .unwrap()
        .get_or_insert_with(crate::FMap::default)
        .insert(id.0, layout);
}

/// The layout for `id`, or `None` for a class no `ClassDesc` declared
/// (a builtin, or a rustc-backend class -- neither allocates through here).
pub fn layout_of(id: ClassId) -> Option<&'static ClassLayout> {
    LAYOUTS.read().unwrap().as_ref()?.get(&id.0).copied()
}

/// The layout an instance of `id` is ALLOCATED with: its own, or -- for a
/// class minted at run time (`Class.new(Compiled)`) -- the nearest
/// compiled ancestor's. That is the rustc twin: a runtime subclass
/// inherits its parent's `__allocate`, which builds the PARENT's struct
/// and stamps the subclass's id.
pub fn alloc_layout_of(id: ClassId) -> Option<&'static ClassLayout> {
    if let Some(l) = layout_of(id) {
        return Some(l);
    }
    crate::dispatch::ancestors_of_value(id)
        .iter()
        .copied()
        .find_map(layout_of)
}

/// A compiled class's instance. The class word is atomic for the same
/// reason `ruby_class!` structs carry one: a `Ractor` move retags the husk
/// in place.
pub struct CompiledObject {
    class_id: AtomicU32,
    frozen: AtomicBool,
    layout: &'static ClassLayout,
    ivars: IvarSlots,
}

/// The small-layout twin: the same object with its ivar storage INLINE in
/// the `Arc` allocation (`IvarCell<N>`), so `.new` is one malloc instead of
/// three. `repr(C)` because emitted code reads and writes the slots itself
/// (offsets in `zeo_abi::abi::OBJ_*`). `N` is a ladder rung, not the exact slot count -- the factory
/// rounds up, every access bound-checks against the LAYOUT, and a trailing
/// never-assigned `Nil` costs nothing in `gc_visit`/`Drop`.
#[repr(C)]
struct CompiledObjN<const N: usize> {
    class_id: AtomicU32,
    frozen: AtomicBool,
    layout: &'static ClassLayout,
    ivars: IvarCell<N>,
}

impl<const N: usize> CompiledObjN<N> {
    /// Every instance becomes an [`RObj`] here and nowhere else: a second
    /// coercion site may name a second copy of the vtable, and an object
    /// carrying one would miss emitted code's shape test forever.
    #[inline(never)]
    fn erase(self) -> RObj {
        std::sync::Arc::new(self)
    }

    fn shape() -> usize {
        static NONE: ClassLayout = ClassLayout {
            names: &[],
            hidden: 0,
        };
        let v = RubyValue::Object(
            Self {
                class_id: AtomicU32::new(0),
                frozen: AtomicBool::new(false),
                layout: &NONE,
                ivars: IvarCell::new(),
            }
            .erase(),
        );
        // SAFETY: an Object value is tag, data pointer, vtable -- the
        // `emitted_offsets_match_a_real_object` test below.
        unsafe { (&raw const v).cast::<usize>().add(2).read() }
    }
}

/// The vtable word of each [`zeo_abi::abi::IVAR_RUNGS`] storage size, for
/// the thread header.
pub(crate) fn inline_shapes() -> [usize; zeo_abi::abi::IVAR_RUNGS.len()] {
    static SHAPES: std::sync::OnceLock<[usize; zeo_abi::abi::IVAR_RUNGS.len()]> =
        std::sync::OnceLock::new();
    *SHAPES.get_or_init(|| {
        [
            CompiledObjN::<0>::shape(),
            CompiledObjN::<1>::shape(),
            CompiledObjN::<2>::shape(),
            CompiledObjN::<3>::shape(),
            CompiledObjN::<4>::shape(),
            CompiledObjN::<6>::shape(),
            CompiledObjN::<8>::shape(),
        ]
    })
}

impl CompiledObject {
    fn erase(self) -> RObj {
        std::sync::Arc::new(self)
    }

    /// A fresh instance of `id`: every slot `Nil`/unassigned, unfrozen.
    /// Small layouts get an inline-storage [`CompiledObjN`]; only a class
    /// with more than 8 slots pays the size-erased boxed-slice shape.
    pub fn alloc(id: ClassId, layout: &'static ClassLayout) -> RObj {
        fn small<const N: usize>(id: ClassId, layout: &'static ClassLayout) -> RObj {
            let o = CompiledObjN::<N> {
                class_id: AtomicU32::new(id.0),
                frozen: AtomicBool::new(false),
                layout,
                ivars: IvarCell::new(),
            }
            .erase();
            crate::gc::record_object(&o);
            o
        }
        // The arms are `zeo_abi::abi::ivar_rung`'s answers.
        match layout.slots() {
            0 => small::<0>(id, layout),
            1 => small::<1>(id, layout),
            2 => small::<2>(id, layout),
            3 => small::<3>(id, layout),
            4 => small::<4>(id, layout),
            5 | 6 => small::<6>(id, layout),
            7 | 8 => small::<8>(id, layout),
            n => {
                let o: RObj = std::sync::Arc::new(CompiledObject {
                    class_id: AtomicU32::new(id.0),
                    frozen: AtomicBool::new(false),
                    layout,
                    ivars: IvarSlots::with_len(n),
                });
                crate::gc::record_object(&o);
                o
            }
        }
    }
}

/// One `RubyObject` body for both storage shapes -- the two structs are
/// field-for-field identical and every `ivars` method is shared through
/// `IvarCellCore`, so the impls must not be allowed to drift.
macro_rules! compiled_object_impl {
    ($({$($gen:tt)*})? $t:ty) => {
        impl$(<$($gen)*>)? RubyObject for $t {
            fn class_id(&self) -> ClassId {
                ClassId(self.class_id.load(Ordering::Relaxed))
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }

            fn as_any_rc(
                self: std::sync::Arc<Self>,
            ) -> std::sync::Arc<dyn std::any::Any + Send + Sync> {
                self
            }

            fn is_frozen(&self) -> bool {
                self.frozen.load(Ordering::Relaxed)
            }

            fn set_frozen(&self) {
                self.frozen.store(true, Ordering::Relaxed);
            }

            fn gc_visit(&self, out: &mut Vec<RubyValue>, take: bool) {
                self.ivars.gc_visit(out, take);
            }

            fn ivar_values(&self) -> Vec<RubyValue> {
                self.ivars
                    .values(self.layout.hidden, self.layout.names.len())
            }

            fn ivar_pairs(&self) -> Vec<(String, RubyValue)> {
                self.ivars.pairs(self.layout.hidden, self.layout.names)
            }

            fn ivar_get_named(&self, name: &str) -> Option<RubyValue> {
                self.ivars
                    .get_named(self.layout.hidden, self.layout.names, name)
            }

            fn ivar_set_named(&self, name: &str, v: RubyValue) -> bool {
                self.ivars
                    .set_named(self.layout.hidden, self.layout.names, name, v);
                true
            }

            fn ivar_remove_named(&self, name: &str) -> Option<RubyValue> {
                self.ivars
                    .remove_named(self.layout.hidden, self.layout.names, name)
            }

            fn hidden_ivar_get(&self, i: usize) -> Option<RubyValue> {
                (i < self.layout.hidden).then(|| self.ivars.get(i))
            }

            fn hidden_ivar_set(&self, i: usize, v: RubyValue) -> bool {
                if i >= self.layout.hidden {
                    return false;
                }
                self.ivars.set(i, v);
                true
            }

            fn ivar_slot_get(&self, slot: usize) -> Option<RubyValue> {
                if slot >= self.layout.slots() {
                    return Some(RubyValue::Nil);
                }
                Some(self.ivars.get(slot))
            }

            fn has_ivar_slots(&self) -> bool {
                true
            }

            fn ivar_slot_set(&self, slot: usize, value: RubyValue) -> Result<(), RubyValue> {
                if slot < self.layout.slots() {
                    self.ivars.set(slot, value);
                }
                Ok(())
            }

            fn take_linked_ivars(&self, out: &mut Vec<RubyValue>) {
                self.ivars.take_linked(out);
            }

            fn dup_object(&self, copy_frozen: bool) -> RObj {
                let copy = Self {
                    class_id: AtomicU32::new(self.class_id.load(Ordering::Relaxed)),
                    frozen: AtomicBool::new(copy_frozen && self.is_frozen()),
                    layout: self.layout,
                    ivars: self.ivars.duplicate(),
                }
                .erase();
                crate::gc::record_object(&copy);
                copy
            }

            fn retag_moved(&self) -> bool {
                self.class_id
                    .store(zeo_abi::RACTOR_MOVED_OBJECT_CLASS.0, Ordering::Relaxed);
                true
            }
        }
    };
}

compiled_object_impl!(CompiledObject);
compiled_object_impl!({const N: usize} CompiledObjN<N>);

#[cfg(test)]
mod tests {
    use super::*;
    use zeo_abi::abi;

    static NAMES: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];

    /// Emitted code reads and writes these objects by raw offset. Drive a
    /// real one of every size through the runtime and look at the bytes.
    #[test]
    fn emitted_offsets_match_a_real_object() {
        let shapes = inline_shapes();
        for n in 1..=8 {
            let layout: &'static ClassLayout = Box::leak(Box::new(ClassLayout {
                names: &NAMES[..n],
                hidden: 0,
            }));
            let rung = abi::ivar_rung(n).expect("8 slots or fewer are inline");
            let o = CompiledObject::alloc(ClassId(77), layout);
            let last = n - 1;
            for o in [o.dup_object(false), o] {
                o.ivar_slot_set(last, RubyValue::Int(41))
                    .expect("a slot the layout has");
                let v = RubyValue::Object(o.clone());
                let words = (&raw const v).cast::<usize>();
                // SAFETY: the layout under test, inside a live allocation.
                unsafe {
                    assert_eq!(words.add(2).read(), shapes[rung], "shape of {n} slots");
                    let base = words.add(1).read() as *const u8;
                    let stamp = base.add(abi::OBJ_IVAR_STAMPS);
                    assert_eq!(stamp.add(last).read(), 1);
                    if n > 1 {
                        assert_eq!(stamp.read(), 0, "slot 0 was never assigned");
                    }
                    let slot = base.add(abi::obj_ivar_slots(rung) + last * abi::VALUE_SIZE);
                    assert_eq!(slot.read(), abi::ValueTag::Int as u8);
                    assert_eq!(slot.add(8).cast::<i64>().read(), 41);
                    assert_eq!(base.add(abi::OBJ_CLASS_ID).cast::<u32>().read(), 77);
                    assert_eq!(base.add(abi::OBJ_FROZEN).read(), 0);
                    o.set_frozen();
                    assert_eq!(base.add(abi::OBJ_FROZEN).read(), 1);
                }
            }
        }
        assert_eq!(abi::ivar_rung(9), None);
    }
}
