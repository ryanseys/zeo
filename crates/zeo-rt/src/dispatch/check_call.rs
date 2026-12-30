//! `rb_check_funcall`: call a method if the receiver has it, and say so when
//! it does not. Every implicit conversion ruby performs (`to_a` for a splat,
//! `to_ary` for a destructuring, `to_str`, `to_proc`, ...) asks through this
//! one protocol, and three things about it are visible to a program:
//!
//! - a user-written `respond_to?` is ASKED, with `true` for the private
//!   names, and a falsy answer ends the question there;
//! - a method defined on the object itself counts as much as one its class
//!   defines, whatever its visibility;
//! - an object with neither the method nor a refusal from
//!   `respond_to_missing?` still gets its user-written `method_missing`, and
//!   only the `NoMethodError` that comes back for an unclaimed name means
//!   "absent".

use std::sync::atomic::{AtomicU64, Ordering};

use super::send_value::{class_defines_user_hook, user_hook};
use super::{is_a, responds_to_or_missing, responds_to_value, send_value};
use crate::symbol::wk;
use crate::{RubyValue, Signal, Symbol};

/// `recv.name(*args)`, or `None` when `recv` has no such method.
pub fn check_send(
    recv: &RubyValue,
    name: Symbol,
    args: &[RubyValue],
) -> Result<Option<RubyValue>, Signal> {
    let key = settled_key(recv, name);
    if key.is_some_and(known_absent) {
        return Ok(None);
    }
    // An immediate has no per-object hooks, and answering for it here keeps
    // `each { |a, b| }` over Integers at the one probe it always cost.
    let hooked = !matches!(
        recv,
        RubyValue::Int(_)
            | RubyValue::Float(_)
            | RubyValue::Symbol(_)
            | RubyValue::Bool(_)
            | RubyValue::Nil
    );
    let asked = hooked && defines_hook(recv, wk::respond_to());
    if asked {
        let q = [RubyValue::Symbol(name), RubyValue::Bool(true)];
        if !send_value(recv, wk::respond_to(), &q, None)?.truthy() {
            return Ok(None);
        }
    }
    if responds_to_value(recv, name, true) {
        return send_value(recv, name, args, None).map(Some);
    }
    if !hooked || !defines_hook(recv, wk::method_missing()) {
        if let Some(key) = key
            && !asked
        {
            remember_absent(key);
        }
        return Ok(None);
    }
    let claims = defines_hook(recv, wk::respond_to_missing());
    if claims && !responds_to_or_missing(recv, name, true)? {
        return Ok(None);
    }
    match send_value(recv, name, args, None) {
        Err(Signal::Raise(e))
            if !asked && !claims && is_a(e.class_id(), zeo_abi::NO_METHOD_ERROR_CLASS) =>
        {
            Ok(None)
        }
        answer => answer.map(Some),
    }
}

/// `recv.respond_to?(name)`, by the program's own `respond_to?` if it wrote
/// one.
fn asks_respond_to(recv: &RubyValue, name: Symbol) -> Result<bool, Signal> {
    if defines_hook(recv, wk::respond_to()) {
        let args = [RubyValue::Symbol(name)];
        return Ok(send_value(recv, wk::respond_to(), &args, None)?.truthy());
    }
    responds_to_or_missing(recv, name, false)
}

/// What a pattern takes apart: `recv` itself where `name` is the built-in
/// method of an Array or a Hash (`plain`), otherwise what `recv.name(*args)`
/// answers, or `None` when `recv` says it has no such method.
pub(crate) fn deconstruct(
    recv: &RubyValue,
    plain: bool,
    name: Symbol,
    args: impl FnOnce() -> Vec<RubyValue>,
) -> Result<Option<RubyValue>, Signal> {
    let gates = crate::runtime_meta::gates();
    if plain
        && (!crate::runtime_meta::gates_cache_off(gates, recv.class_id())
            || !(user_hook(recv, name) || defines_hook(recv, wk::respond_to())))
    {
        return Ok(Some(recv.clone()));
    }
    if !asks_respond_to(recv, name)? {
        return Ok(None);
    }
    let answer = send_value(recv, name, &args(), None)?;
    // An instance of a subclass of Array or Hash wraps the plain one.
    let wrapped = match &answer {
        RubyValue::Object(o) => o.builtin_payload(),
        _ => None,
    };
    Ok(Some(wrapped.unwrap_or(answer)))
}

/// The `(class, name)` pairs known to have neither the method nor a hook, so
/// that `each { |a, b| }` over Strings does not walk the ancestry three times
/// for each element. One slot per hash, last writer wins.
static ABSENT: [AtomicU64; ABSENT_SLOTS] = [const { AtomicU64::new(0) }; ABSENT_SLOTS];
const ABSENT_SLOTS: usize = 256;

/// The pair as one word, or `None` where the class alone does not answer: a
/// class object has methods of its own, and a class something was defined on
/// at run time -- a singleton on any instance included -- is answered live,
/// by the rule every inline cache follows. So is a name some class defines at
/// a line not reached yet.
fn settled_key(recv: &RubyValue, name: Symbol) -> Option<u64> {
    if matches!(recv, RubyValue::Class(_)) || super::concealed::name_is_pending(name) {
        return None;
    }
    let class = recv.class_id();
    let gates = crate::runtime_meta::gates();
    (!crate::runtime_meta::gates_cache_off(gates, class))
        .then(|| (u64::from(class.0) + 1) << 32 | u64::from(name.to_u32()))
}

fn absent_slot(key: u64) -> &'static AtomicU64 {
    &ABSENT[(key ^ (key >> 32).wrapping_mul(31)) as usize % ABSENT_SLOTS]
}

fn known_absent(key: u64) -> bool {
    absent_slot(key).load(Ordering::Relaxed) == key
}

fn remember_absent(key: u64) {
    absent_slot(key).store(key, Ordering::Relaxed);
}

fn defines_hook(recv: &RubyValue, hook: Symbol) -> bool {
    match recv {
        RubyValue::Class(cid) => class_defines_user_hook(*cid, hook),
        _ => user_hook(recv, hook),
    }
}
