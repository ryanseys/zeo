//! `Queue`'s method rows. Every queue call dispatches through these rows,
//! which wrap `crate::thread`'s `queue_push`/`queue_pop`/... primitives
//! with CRuby's exact contract -- `push` to a closed queue is a
//! `ClosedQueueError`, `pop` blocks until an element arrives, a closed
//! empty queue pops `nil`.
//! `Queue` has a dedicated `RubyValue::Queue` variant (like
//! Thread/Fiber), unwrapped with `as_queue_unchecked`. `SizedQueue` (a
//! sibling file) inherits every instance row here through the ancestry walk,
//! since `SizedQueue < Queue`, and adds the bound (`max`/`max=`) that only a
//! bounded queue answers.
use crate::RubyValue;
use crate::thread::{
    Patience, WaitFailure, queue_close, queue_closed, queue_len, queue_pop, queue_push,
};
use zeo_macros::ruby_class;

/// The `(non_block = false, timeout: nil)` tail `#pop` and `SizedQueue#push`
/// share. `lead` is how many positionals come before it.
///
/// The declared `params` promised these forms while the Rust list took NO
/// arguments, so the guard raised `wrong number of arguments (given 1,
/// expected 0)` for `pop(true)` -- the declared-arity drift the macro cannot
/// catch, because `params` overrides only the REPORTED arity.
fn patience(args: &[RubyValue], lead: usize) -> Result<Patience, crate::Signal> {
    let (options, positional) = crate::builtins::peel_keywords(args, lead);
    crate::builtins::check_arity(positional.len(), lead, Some(lead + 1))?;
    let non_block = positional.get(lead).is_some_and(RubyValue::truthy);
    crate::builtins::kw_check_unknown(options, &["timeout"])?;
    let timeout = crate::builtins::kw_take(options, "timeout").filter(|v| !v.is_nil());
    match timeout {
        // The two options are mutually exclusive, and ruby says so rather
        // than picking one.
        Some(_) if non_block => Err(crate::builtins::arg_error!(
            "can't set a timeout if non_block is enabled"
        )),
        Some(v) => Ok(match crate::builtins::thread::float_seconds(&v)? {
            Some(deadline) => Patience::Until(deadline),
            None => Patience::Forever,
        }),
        None if non_block => Ok(Patience::None),
        None => Ok(Patience::Forever),
    }
}

/// `SizedQueue#push(object, non_block = false, timeout: nil)`.
pub(crate) fn sized_push(
    recv: &RubyValue,
    args: &[RubyValue],
) -> Result<RubyValue, crate::Signal> {
    let patience = patience(args, 1)?;
    match queue_push(&pushable(recv)?, args[0].clone(), patience) {
        Ok(true) => Ok(recv.clone()),
        Ok(false) => Ok(RubyValue::Nil),
        Err(why) => Err(why.signal()),
    }
}

/// The receiver of a push. Closure is asked BEFORE seeding, which is ruby's
/// order: pushing to a closed blank is `ClosedQueueError`, not `not
/// initialized`.
fn pushable(recv: &RubyValue) -> Result<crate::thread::RQueue, crate::Signal> {
    match queue_closed(&recv.as_queue_unchecked()) {
        true => Ok(recv.as_queue_unchecked()),
        false => live_queue(recv),
    }
}

fn queue_allocate() -> RubyValue {
    crate::thread::queue_uninit(false)
}

/// The receiver of a row that MOVES elements, or ruby's refusal for a queue
/// `allocate` built and no `initialize` has seeded. `closed?`, `close` and
/// `num_waiting` answer on a blank, so they take `as_queue_unchecked`.
///
/// Not cosmetic: `SizedQueue.allocate`'s bound is 0, so an unguarded `push`
/// back-pressures on room that can never arrive and the program deadlocks
/// where ruby raises.
pub(crate) fn live_queue(recv: &RubyValue) -> Result<crate::thread::RQueue, crate::Signal> {
    let q = recv.as_queue_unchecked();
    match crate::thread::queue_is_initialized(&q) {
        true => Ok(q),
        false => Err(crate::builtins::type_error!(
            "{} not initialized",
            recv.try_inspect_string()?
        )),
    }
}

ruby_class! {
    Queue = zeo_abi::QUEUE_CLASS < zeo_abi::OBJECT_CLASS;

    // An empty, open, unbounded queue that no `initialize` has seeded. Ruby's
    // blank refuses every one of them until `initialize` runs, and
    // `live_queue` is that refusal.
    allocate queue_allocate;

    def self."new" cfunc inherits (_recv, *args) {
        // The optional Enumerable seeds the queue, and its type check lives
        // in `initialize`. Taking no arguments here reported an arity error
        // for `Queue.new(1)` where ruby reports the conversion.
        let q = queue_allocate();
        crate::builtins::inherited_row!(queue, "initialize", &q, args, None)?;
        Ok(q)
    }

    // `push`/`<<`/`enq` enqueue one value and return self; pushing to a
    // closed queue is a `ClosedQueueError`.
    def "push" | "<<" | "enq" (recv, other) {
        let q = pushable(recv)?;
        queue_push(&q, (*other).clone(), Patience::Forever).map_err(WaitFailure::signal)?;
        Ok(RubyValue::Queue(q))
    }
    // `pop`/`shift`/`deq` -- block (yielding) while empty and open; a closed
    // empty queue pops `nil`.
    def "pop" params "non_block = nil, timeout: nil"
        | "shift" params "non_block = nil, timeout: nil"
        | "deq" params "non_block = nil, timeout: nil" cfunc (recv, *args) {
        let q = live_queue(recv)?;
        let popped = queue_pop(&q, patience(args, 0)?).map_err(WaitFailure::signal)?;
        Ok(popped.unwrap_or(RubyValue::Nil))
    }
    def "close"(recv) {
        let q = recv.as_queue_unchecked();
        queue_close(&q);
        Ok(RubyValue::Queue(q))
    }
    def "closed?"(recv) {
        Ok(RubyValue::Bool(queue_closed(&recv.as_queue_unchecked())))
    }
    def "length" | "size" (recv) {
        Ok(RubyValue::Int(queue_len(&live_queue(recv)?)))
    }
    def "empty?"(recv) {
        Ok(RubyValue::Bool(queue_len(&live_queue(recv)?) == 0))
    }
    // `clear` drops every queued element and releases any back-pressured
    // pusher; it answers the queue, as every Ruby `clear` does.
    def "clear"(recv) {
        let q = live_queue(recv)?;
        crate::thread::queue_clear(&q);
        Ok(RubyValue::Queue(q))
    }
    // Seeds from an optional enumerable like `Queue.new(items)`; a queue is
    // initialized once.
    private def "initialize" cfunc (recv, *args) {
        let q = recv.as_queue_unchecked();
        if crate::thread::queue_is_initialized(&q) {
            return Err(crate::builtins::runtime_error!("cannot initialize twice"));
        }
        crate::thread::queue_mark_initialized(&q);
        crate::thread::queue_clear(&q);
        if let Some(src) = args.first()
            && !src.is_nil()
        {
            // Only `#to_a` counts here, not `#to_ary` (`rb_convert_type`'s
            // caller in `queue_initialize` spells it out).
            let items = match src {
                RubyValue::Array(items) => items.clone(),
                other => {
                    let to_a = crate::Symbol::intern("to_a");
                    if !crate::dispatch::responds_to_value(other, to_a, true) {
                        return Err(crate::builtins::type_error!(
                            "can't convert {} into Array",
                            crate::builtins::convert_name_of(other)
                        ));
                    }
                    match crate::dispatch::send_value(other, to_a, &[], None)? {
                        RubyValue::Array(items) => items,
                        got => {
                            return Err(crate::builtins::type_error!(
                                "can't convert {c} into Array ({c}#to_a gives {})",
                                crate::builtins::class_name_of(&got),
                                c = crate::builtins::class_name_of(other)
                            ));
                        }
                    }
                }
            };
            let items = items.lock().to_vec();
            for v in items {
                queue_push(&q, v, Patience::Forever).map_err(WaitFailure::signal)?;
            }
        }
        Ok(recv.clone())
    }
    def "num_waiting"(recv) {
        Ok(RubyValue::Int(crate::thread::queue_num_waiting(&recv.as_queue_unchecked())))
    }
    // A Queue owns a condvar and a parked-thread count, neither of which
    // survives a round trip, so CRuby refuses to dump one. Same for its
    // sibling `ConditionVariable`.
    def "marshal_dump"(recv) {
        Err(crate::builtins::type_error!(
            "can't dump {}", crate::builtins::class_name_of(recv)))
    }

    // ---- rows ruby OWNS on this class while the body lives on an ancestor.
    // Each calls the very row it would otherwise have inherited, so `.owner`
    // and `instance_methods(false)` agree and there is still only one body.
    // Ruby gives this one a body only to refuse: a frozen queue could not be
    // pushed to.
    def "freeze"(recv) {
        Err(crate::builtins::type_error!("cannot freeze {}", recv.try_inspect_string()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::queue_new;

    /// The `ruby_class!`-generated methods are reachable only through the
    /// dispatch tables (their Rust fn names are mangled), so the tests call
    /// them the way real dispatch does -- through Queue's registered lookups.
    fn imethod(name: &str) -> crate::builtins::BuiltinMethodFn {
        let tbl = crate::builtins::registered_table(zeo_abi::QUEUE_CLASS)
            .expect("Queue is a registered builtin table")
            .instance
            .as_ref()
            .expect("Queue has instance methods");
        (tbl.lookup)(name).unwrap_or_else(|| panic!("Queue#{name} is defined"))
    }

    #[test]
    fn the_table_covers_the_dynamic_queue_surface() {
        let t = crate::builtins::registered_table(zeo_abi::QUEUE_CLASS).unwrap();
        let inst = t.instance.as_ref().unwrap();
        assert!((inst.lookup)("push").is_some());
        assert!((inst.lookup)("<<").is_some());
        assert!((inst.lookup)("pop").is_some());
        assert!((inst.lookup)("nope").is_none());
        assert!((t.class.as_ref().unwrap().lookup)("new").is_some());
    }

    #[test]
    fn push_len_pop_empty_round_trip() {
        let q = queue_new();
        assert_eq!(
            imethod("empty?")(&q, &[], None).unwrap().inspect_string(),
            "true"
        );
        imethod("push")(&q, &[RubyValue::Int(1)], None).unwrap();
        imethod("push")(&q, &[RubyValue::Int(2)], None).unwrap();
        assert_eq!(
            imethod("length")(&q, &[], None).unwrap().inspect_string(),
            "2"
        );
        assert_eq!(imethod("pop")(&q, &[], None).unwrap().inspect_string(), "1");
        assert_eq!(imethod("pop")(&q, &[], None).unwrap().inspect_string(), "2");
        assert_eq!(
            imethod("empty?")(&q, &[], None).unwrap().inspect_string(),
            "true"
        );
    }

    #[test]
    fn closed_empty_queue_pops_nil() {
        let q = queue_new();
        imethod("close")(&q, &[], None).unwrap();
        assert_eq!(
            imethod("closed?")(&q, &[], None).unwrap().inspect_string(),
            "true"
        );
        assert_eq!(
            imethod("pop")(&q, &[], None).unwrap().inspect_string(),
            "nil"
        );
    }
}
