//! `ThreadGroup`. A thread carries its group (`ThreadData`), so `#list` is a
//! walk over the live threads and a group holds nothing but its own two flags.
//! A group that is enclosed or frozen lets no thread in or out.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::builtins::{thread_error, type_error};
use crate::dispatch::{RObj, RubyObject};
use crate::value::RubyValue;
use zeo_abi::{ClassId, THREAD_GROUP_CLASS};
use zeo_macros::ruby_class;

#[derive(Default)]
pub struct RThreadGroup {
    /// `#enclose`/`#enclosed?`.
    enclosed: AtomicBool,
    frozen: AtomicBool,
}

impl RubyObject for RThreadGroup {
    fn class_id(&self) -> ClassId {
        THREAD_GROUP_CLASS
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
        self.frozen.store(true, Ordering::Relaxed);
    }
    fn ivar_values(&self) -> Vec<RubyValue> {
        Vec::new()
    }
    fn dup_object(&self, _copy_frozen: bool) -> RObj {
        Arc::new(RThreadGroup::default())
    }
}

/// `ThreadGroup::Default` -- ONE shared instance, so `t.group.equal?(
/// ThreadGroup::Default)` holds like it does in CRuby.
pub fn default_group() -> RubyValue {
    static DEFAULT: std::sync::OnceLock<RubyValue> = std::sync::OnceLock::new();
    DEFAULT
        .get_or_init(|| RubyValue::Object(Arc::new(RThreadGroup::default())))
        .clone()
}

/// A fresh, unenclosed group -- what `ThreadGroup.allocate` answers. NOT
/// [`default_group`], whose whole point is being the one shared instance:
/// `ThreadGroup.allocate.equal?(ThreadGroup::Default)` is false in ruby.
fn thread_group_allocate() -> RubyValue {
    RubyValue::Object(Arc::new(RThreadGroup::default()))
}

/// The payload behind a `ThreadGroup` receiver -- the table only dispatches on
/// one, so the downcast cannot fail.
fn group_of(recv: &RubyValue) -> Result<&RThreadGroup, crate::Signal> {
    match recv {
        RubyValue::Object(o) => o
            .as_any()
            .downcast_ref::<RThreadGroup>()
            .ok_or_else(|| type_error!("not a ThreadGroup")),
        _ => Err(type_error!("not a ThreadGroup")),
    }
}

/// A thread may not move `way` a closed group.
fn refuse_closed(group: &RubyValue, way: &str) -> Result<(), crate::Signal> {
    let g = group_of(group)?;
    let state = match (g.is_frozen(), g.enclosed.load(Ordering::Relaxed)) {
        (true, _) => "frozen",
        (_, true) => "enclosed",
        _ => return Ok(()),
    };
    Err(thread_error!("can't move {way} the {state} thread group"))
}

ruby_class! {
    ThreadGroup = zeo_abi::THREAD_GROUP_CLASS < zeo_abi::OBJECT_CLASS;

    allocate thread_group_allocate;

    // `ThreadGroup::Default` -- the one shared group every thread reports.
    const Default = default_group();

    // `Class#new`'s C shape: variadic, since it forwards to `initialize`.
    def self."new" cfunc inherits (_recv, *_args, &_block) {
        Ok(RubyValue::Object(Arc::new(RThreadGroup::default())))
    }

    def "enclose"(recv) {
        group_of(recv)?.enclosed.store(true, Ordering::Relaxed);
        Ok(recv.clone())
    }
    def "enclosed?"(recv) {
        Ok(RubyValue::Bool(group_of(recv)?.enclosed.load(Ordering::Relaxed)))
    }
    // A non-Thread argument is CRuby's TypeError, with its odd internal
    // "VM/thread" phrasing kept verbatim (oracle-verified).
    def "add"(recv, arg) {
        let RubyValue::Thread(t) = arg else {
            return Err(type_error!(
                "wrong argument type {} (expected VM/thread)",
                crate::builtins::check_type_name(arg)
            ));
        };
        refuse_closed(recv, "to")?;
        if let Some(from) = crate::thread::thread_group(t) {
            refuse_closed(&from, "from")?;
        }
        crate::thread::thread_set_group(t, recv.clone());
        Ok(recv.clone())
    }
    def "list"(recv) {
        let same = |g: &RubyValue| matches!((recv, g),
            (RubyValue::Object(a), RubyValue::Object(b)) if Arc::ptr_eq(a, b));
        let members = crate::thread::thread_list()
            .into_iter()
            .filter(|t| match t {
                RubyValue::Thread(t) => crate::thread::thread_group(t).is_some_and(|g| same(&g)),
                _ => false,
            })
            .collect();
        Ok(RubyValue::Array(crate::array_new(members)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ThreadGroup`'s `ruby_class!`-generated instance methods are reachable
    /// only through the dispatch table (their Rust fn names are mangled), so
    /// the tests call them the way real dispatch does -- through the registered
    /// instance-method `lookup`.
    fn imethod(name: &str) -> crate::builtins::BuiltinMethodFn {
        let tbl = crate::builtins::registered_table(THREAD_GROUP_CLASS)
            .expect("ThreadGroup is a registered builtin table")
            .instance
            .as_ref()
            .expect("ThreadGroup has instance methods");
        (tbl.lookup)(name).unwrap_or_else(|| panic!("ThreadGroup#{name} is defined"))
    }

    #[test]
    fn a_group_starts_open_and_add_refuses_what_is_not_a_thread() {
        let g = default_group();
        assert!(matches!(
            imethod("enclosed?")(&g, &[], None).unwrap(),
            RubyValue::Bool(false)
        ));
        // A non-Thread argument is a TypeError (registry-less here, so it
        // panics rather than returning Err).
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            imethod("add")(&g, &[RubyValue::Int(1)], None)
        }));
        assert!(r.is_err() || r.unwrap().is_err());
    }

    #[test]
    fn default_group_is_one_shared_instance() {
        // `t.group.equal?(ThreadGroup::Default)` relies on identity.
        let a = default_group();
        let b = default_group();
        let (RubyValue::Object(oa), RubyValue::Object(ob)) = (&a, &b) else {
            panic!("default_group is an Object")
        };
        assert!(Arc::ptr_eq(oa, ob));
    }
}
