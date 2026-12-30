//! What each `(receiver class, name)` resolves to, for the whole program.
//!
//! A [`CallSite`] remembers one class. A site that meets a second one -- a
//! tree walker's `node.left`, any `each` body over mixed objects -- used to
//! repeat the full resolution on every call: the visibility barrier's
//! ancestor walk and then the registry's. This table is what such a site
//! asks instead, and it is one probe however many classes the site sees.
//!
//! **Nothing is ever invalidated.** An answer is a pure function of the
//! frozen registry, and the callers consult the table only where a filled
//! [`CallSite`] would also be trusted: box 0, no wide gate, and a class that
//! `runtime_meta` has not marked patched. A redefinition patches the class,
//! which turns the lookup off for it, exactly as it turns the site off.
//!
//! Entries are leaked, and bounded by the table: a full window records
//! nothing and the call takes the uncached route.

use super::caches::{Cached, Vet, method_vet, resolve_cached};
use super::registry::FlatHit;
use super::*;
use std::sync::atomic::{AtomicPtr, Ordering};

/// How many consecutive slots one pair may sit in.
const WINDOW: usize = 4;

/// An insert-only map from `(class, name)` to a leaked `T`. 8 bytes of BSS a
/// slot, and a program touches only the pages it fills.
struct Table<T: 'static, const SLOTS: usize> {
    slots: [AtomicPtr<Row<T>>; SLOTS],
}

struct Row<T> {
    class: u32,
    name: Symbol,
    value: T,
}

impl<T: Send + Sync, const SLOTS: usize> Table<T, SLOTS> {
    const fn new() -> Self {
        assert!(SLOTS.is_power_of_two());
        Table {
            slots: [const { AtomicPtr::new(std::ptr::null_mut()) }; SLOTS],
        }
    }

    /// The slots `(class, name)` may sit in, in the order they fill.
    #[inline(always)]
    fn window(&self, class: u32, name: Symbol) -> impl Iterator<Item = &AtomicPtr<Row<T>>> {
        // Fibonacci hashing: class ids and symbol ids are both small and dense.
        let key = (u64::from(class) << 32) | u64::from(name.to_u32());
        let home = key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - SLOTS.trailing_zeros());
        (0..WINDOW).map(move |i| &self.slots[(home as usize + i) & (SLOTS - 1)])
    }

    #[inline(always)]
    fn find(&self, class: u32, name: Symbol) -> Option<&'static T> {
        for slot in self.window(class, name) {
            // SAFETY: a non-null slot holds a leaked, never-mutated `Row`.
            let row = unsafe { slot.load(Ordering::Acquire).as_ref() }?;
            if row.class == class && row.name == name {
                return Some(&row.value);
            }
        }
        None
    }

    /// Whether a new pair still fits.
    fn has_room(&self, class: u32, name: Symbol) -> bool {
        self.window(class, name)
            .any(|s| s.load(Ordering::Acquire).is_null())
    }

    /// Records `value`, or answers what another thread recorded first. `None`
    /// when the window is full.
    fn insert(&self, class: u32, name: Symbol, value: T) -> Option<&'static T> {
        let made = Box::into_raw(Box::new(Row { class, name, value }));
        for slot in self.window(class, name) {
            match slot.compare_exchange(
                std::ptr::null_mut(),
                made,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                // SAFETY: the slot took `made`, which is leaked from here on.
                Ok(_) => return Some(unsafe { &(*made).value }),
                Err(p) => {
                    // SAFETY: as in `find`; a failed exchange means non-null.
                    let row: &'static Row<T> = unsafe { &*p };
                    if row.class == class && row.name == name {
                        // SAFETY: no slot took `made`, so it is still ours.
                        drop(unsafe { Box::from_raw(made) });
                        return Some(&row.value);
                    }
                }
            }
        }
        // SAFETY: no slot took it.
        drop(unsafe { Box::from_raw(made) });
        None
    }
}

pub(super) struct Entry {
    /// The caller-independent half of the visibility barrier.
    pub(super) vet: Vet,
    /// `None` when no inline cache can serve the pair (a `method_missing`
    /// name, an alias of a builtin, a value subclass's payload method).
    pub(super) target: Option<Cached>,
}

static METHODS: Table<Entry, 8192> = Table::new();

/// The entry for `(class, name)`, resolving and recording it the first time.
/// `None` when it may not be recorded.
#[inline]
pub(super) fn entry(class: ClassId, name: Symbol, recv: &RubyValue) -> Option<&'static Entry> {
    match METHODS.find(class.0, name) {
        Some(e) => Some(e),
        None => record(class, name, recv),
    }
}

/// Whether the pair is recorded with a target a site can call.
#[cfg(test)]
pub(super) fn remembered(class: ClassId, name: Symbol) -> bool {
    METHODS
        .find(class.0, name)
        .is_some_and(|e| e.target.is_some())
}

#[cold]
#[inline(never)]
fn record(class: ClassId, name: Symbol, recv: &RubyValue) -> Option<&'static Entry> {
    // A unit's rows answer nothing until its file runs, and revealing them
    // patches no class -- so what the name resolves to is not settled yet.
    if REGISTRY.get().is_none()
        || concealed::names_pending(name)
        || !METHODS.has_room(class.0, name)
    {
        return None;
    }
    let made = Entry {
        vet: method_vet(class, name),
        target: resolve_cached(class, name, recv),
    };
    METHODS.insert(class.0, name, made)
}

/// The builtin `Module`/`Class`/`Kernel` rows CLASS receivers reach, keyed by
/// the class itself: `Integer === x`, `klass.name`.
///
/// A class value answers from its own singleton side first, and proving that
/// nothing there has the name is a dozen probes -- its own rows, its extended
/// modules, a payload root's, every builtin ancestor's. `when Num` asks all of
/// them for `===`, on every pass, to arrive at `Module#===`.
///
/// Consulted only where [`class_side_settled`] holds.
pub(super) struct Fallthrough {
    pub(super) hit: FlatHit,
    /// Any caller may write `klass.name`.
    pub(super) public: bool,
    /// The row is `Module#===` itself, which is `is_a?` the other way round.
    asks_is_a: bool,
}

/// Whether `class === x` is known to be [`crate::dispatch::is_a_value`]: the
/// walk was made once, and nothing since can have changed what it found.
#[inline(always)]
pub(crate) fn case_eq_is_is_a(class: ClassId) -> bool {
    class_fallthrough(crate::runtime_meta::gates(), 0, class, crate::symbol::wk::case_eq())
        .is_some_and(|row| row.asks_is_a)
}

static CLASS_FALLTHROUGH: Table<Fallthrough, 1024> = Table::new();

/// Whether nothing defined at run time can change what `class` answers when a
/// message is sent to the class itself.
///
/// Its singleton side is a fact about `class`: every writer of a class method,
/// a run-time `extend` or a singleton prepend patches the class it wrote to and
/// all that inherit from it, and a class body's own `extend` is recorded apart.
/// Past that the answer is an instance method of `Class` or `Module`, which a
/// definition on either -- or on `Object`, or on a module mixed into one --
/// patches in the same way.
#[inline(always)]
pub(super) fn class_side_settled(gates: u16, class: ClassId) -> bool {
    use crate::runtime_meta::{class_maybe_extended, gates_cache_off};
    gates == 0
        || !(gates_cache_off(gates, class)
            || class_maybe_extended(class)
            || gates_cache_off(gates, zeo_abi::CLASS_CLASS)
            || gates_cache_off(gates, zeo_abi::MODULE_CLASS))
}

#[inline(always)]
pub(super) fn class_fallthrough(
    gates: u16,
    box_id: u32,
    class: ClassId,
    name: Symbol,
) -> Option<&'static Fallthrough> {
    match box_id == 0 && class_side_settled(gates, class) {
        true => CLASS_FALLTHROUGH.find(class.0, name),
        false => None,
    }
}

/// Remembers that the walk for `class.name` came to `hit`, the instance row
/// of `Class` or `Module`. The caller has asked [`class_side_settled`].
#[cold]
#[inline(never)]
pub(super) fn record_class_fallthrough(recv: &RubyValue, name: Symbol, hit: &FlatHit) {
    let RubyValue::Class(class) = *recv else {
        return;
    };
    // A `require` can still give one of these classes a row of this name.
    let may_grow = || {
        registry::gated_names(ancestors_of_value(class), crate::builtins::Side::Class)
            .any(|n| n == name)
    };
    if CLASS_FALLTHROUGH.has_room(class.0, name) && !concealed::names_pending(name) && !may_grow() {
        let public = !class_method_is_private(class, name)
            && matches!(method_vet(recv.class_id(), name), Vet::Public);
        let asks_is_a = hit.builtin
            && hit.owner == zeo_abi::MODULE_CLASS
            && name == crate::symbol::wk::case_eq();
        CLASS_FALLTHROUGH.insert(
            class.0,
            name,
            Fallthrough {
                hit: *hit,
                public,
                asks_is_a,
            },
        );
    }
}
