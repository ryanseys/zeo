//! `ConditionVariable` (CRuby `Thread::ConditionVariable`, exposed top-level
//! as `ConditionVariable` -- matching how `Mutex`/`Queue` are already
//! simplified from `Thread::*`): a list of parked threads and nothing else.
//!
//! `#wait(mutex, timeout=nil)` is `mutex.sleep(timeout)` with the caller on
//! that list. It joins the list while it still holds the mutex, so a
//! `#signal` sent the moment the mutex opens finds it there -- the classic
//! no-lost-wakeup guarantee.

use crate::RubyValue;
use crate::builtins::type_error;
use crate::concurrency::scheduler::deliver_unblocks;
use crate::dispatch::{RObj, RubyObject};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use zeo_abi::CONDITION_VARIABLE_CLASS;
use zeo_macros::ruby_class;

pub struct RConditionVariable {
    waiters: Arc<parking_lot::Mutex<crate::thread::WaitList>>,
    frozen: AtomicBool,
}

impl RConditionVariable {
    fn new() -> RConditionVariable {
        RConditionVariable {
            waiters: Arc::default(),
            frozen: AtomicBool::new(false),
        }
    }
}

impl RubyObject for RConditionVariable {
    fn class_id(&self) -> crate::ClassId {
        CONDITION_VARIABLE_CLASS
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
        // A dup is a fresh, independent condition variable (waiters/native
        // state never carry over) -- CRuby dups these to a clean object too.
        let cv = RConditionVariable::new();
        if copy_frozen {
            cv.set_frozen();
        }
        Arc::new(cv)
    }
}

/// A fresh `ConditionVariable` value.
fn new_cv() -> RubyValue {
    RubyValue::Object(Arc::new(RConditionVariable::new()))
}

/// The `RConditionVariable` behind a receiver -- the table only dispatches on one.
fn cv_of(recv: &RubyValue) -> &RConditionVariable {
    match recv {
        RubyValue::Object(o) => o
            .as_any()
            .downcast_ref::<RConditionVariable>()
            .expect("the ConditionVariable table only dispatches on CV receivers"),
        _ => unreachable!("the ConditionVariable table only dispatches on CV receivers"),
    }
}

ruby_class! {
    ConditionVariable = zeo_abi::CONDITION_VARIABLE_CLASS < zeo_abi::OBJECT_CLASS;

    // Nothing to initialize: a condition variable with no waiters IS the
    // blank, which is why ruby lets `allocate` answer a usable one.
    allocate new_cv;

    def self."new" cfunc inherits (_recv) {
        Ok(new_cv())
    }

    // `wait(mutex, timeout=nil)` -- release `mutex`, park until signaled or
    // `timeout` seconds elapse, re-acquire `mutex`. Answers what the mutex's
    // own `#sleep` answers, which is how CRuby writes it: any object with a
    // `#sleep` will do, and one that is not a Mutex is simply sent it.
    def "wait" params "mutex, timeout = nil"(recv, arg1, arg2?) {
        let waiters = cv_of(recv).waiters.clone();
        let timeout = arg2.filter(|v| !v.is_nil());
        let RubyValue::Mutex(rm) = arg1 else {
            let w = waiters.lock().enter(|| arg1.clone());
            let slept = crate::dispatch::send_value(
                arg1,
                crate::Symbol::intern("sleep"),
                &[arg2.cloned().unwrap_or(RubyValue::Nil)],
                None,
            );
            waiters.lock().leave(&w);
            return slept;
        };
        let deadline = match timeout {
            Some(v) => crate::builtins::thread::time_interval(v)?,
            None => None,
        };
        let began = std::time::Instant::now();
        let mut enlisted = None;
        let woken = crate::thread::mutex_sleep(rm, deadline, timeout, |w| {
            waiters.lock().add(w.clone());
            enlisted = Some(w.clone());
        });
        if let Some(w) = &enlisted {
            let mut list = waiters.lock();
            let signalled = !list.leave(w) && w.was_woken();
            // Killed or raised at after a signal had picked it: the signal
            // belongs to the next in line.
            if signalled && woken.is_err() {
                list.wake_one();
                drop(list);
                let _ = deliver_unblocks();
            }
        }
        Ok(match woken? {
            true => RubyValue::Int(began.elapsed().as_secs_f64().round() as i64),
            false => RubyValue::Nil,
        })
    }
    // Wake at most one waiter; returns self.
    // Re-init is a permitted no-op, like Mutex's.
    private def "initialize"(_recv) {
        Ok(RubyValue::Nil)
    }
    def "signal"(recv) {
        cv_of(recv).waiters.lock().wake_one();
        deliver_unblocks()?;
        Ok(recv.clone())
    }
    // Wake all waiters; returns self.
    def "broadcast"(recv) {
        cv_of(recv).waiters.lock().wake_all();
        deliver_unblocks()?;
        Ok(recv.clone())
    }
    // A condition variable owns a condvar and its parked waiters, none of
    // which survives a round trip, so CRuby refuses to dump one.
    def "marshal_dump"(recv) {
        Err(type_error!("can't dump {}", crate::builtins::class_name_of(recv)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ConditionVariable`'s `ruby_class!`-generated instance methods are
    /// reachable only through the dispatch table (their Rust fn names are
    /// mangled), so the tests call them through the registered lookup.
    fn imethod(name: &str) -> crate::builtins::BuiltinMethodFn {
        let tbl = crate::builtins::registered_table(CONDITION_VARIABLE_CLASS)
            .expect("ConditionVariable is a registered builtin table")
            .instance
            .as_ref()
            .expect("ConditionVariable has instance methods");
        (tbl.lookup)(name).unwrap_or_else(|| panic!("ConditionVariable#{name} is defined"))
    }

    #[test]
    fn new_produces_a_condition_variable_object() {
        let cv = new_cv();
        assert!(matches!(&cv, RubyValue::Object(o) if o.class_id() == CONDITION_VARIABLE_CLASS));
    }

    #[test]
    fn signal_and_broadcast_return_self_and_dont_block_without_waiters() {
        let cv = new_cv();
        // Signaling/broadcasting a waiter-less CV is a no-op that returns self.
        let r = imethod("signal")(&cv, &[], None).unwrap();
        assert!(matches!(&r, RubyValue::Object(o) if o.class_id() == CONDITION_VARIABLE_CLASS));
        let r = imethod("broadcast")(&cv, &[], None).unwrap();
        assert!(matches!(&r, RubyValue::Object(o) if o.class_id() == CONDITION_VARIABLE_CLASS));
    }

    #[test]
    fn dup_is_a_fresh_independent_object() {
        let RubyValue::Object(o) = new_cv() else {
            unreachable!("new_cv builds an Object")
        };
        let dup = o.dup_object(false);
        assert_eq!(dup.class_id(), CONDITION_VARIABLE_CLASS);
        assert!(!Arc::ptr_eq(
            &(o.as_any_rc().downcast::<RConditionVariable>().unwrap()),
            &(dup.as_any_rc().downcast::<RConditionVariable>().unwrap())
        ));
    }
}
