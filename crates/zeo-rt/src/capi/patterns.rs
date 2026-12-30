//! `case/in` pattern matching: the deconstruct protocol, the element and
//! key accessors a lowered pattern reads through, and the failure
//! recorders whose messages `NoMatchingPatternError` renders.
//!
//! The control flow itself is emitted (a chain of checks with one failure
//! landing per pattern); everything here is a thin wrapper over the
//! runtime's own pattern helpers, so the two cannot drift.

use super::dispatch::status_out;
use crate::builtins::type_error;
use crate::{RubyValue, Symbol};
use zeo_abi::ClassId;

/// `#deconstruct`'s array-pattern protocol: what the value answers to it, or
/// a plain Array itself. A value that says it has no `deconstruct` simply does
/// not match, and why is recorded.
///
/// `cache` is null, or holds what an earlier branch of the same `case` got:
/// `nil` for not asked yet, `false` for no such method, or the Array.
///
/// # Safety
/// `v` is a live value, `cache` is null or one too, `out` is a fresh slot and
/// `matched` a byte to write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_deconstruct(
    v: *const RubyValue,
    cache: *const RubyValue,
    out: *mut RubyValue,
    matched: *mut u8,
) -> i32 {
    // SAFETY: the caller's contract.
    let (recv, cache, matched) = unsafe { (&*v, cache.as_ref(), &mut *matched) };
    *matched = 0;
    let deconstruct = || {
        let answer = match cache {
            Some(RubyValue::Bool(false)) => None,
            Some(answer @ RubyValue::Array(_)) => Some(answer.clone()),
            _ => {
                let plain = matches!(recv, RubyValue::Array(_));
                let name = Symbol::intern("deconstruct");
                crate::dispatch::deconstruct(recv, plain, name, Vec::new)?
            }
        };
        match answer {
            Some(RubyValue::Array(a)) => {
                *matched = 1;
                Ok(RubyValue::Array(a))
            }
            // CRuby raises rather than going on to the next `in` clause.
            Some(_) => Err(type_error!("deconstruct must return Array")),
            None => {
                crate::builtins::exception::pattern_fail_deconstruct(recv, false);
                Ok(RubyValue::Nil)
            }
        }
    };
    status_out(deconstruct, out)
}

/// [`zeo_rt_pat_deconstruct`]'s hash twin (`#deconstruct_keys`), which no
/// branch shares.
///
/// `keys`/`n_keys` are the keys the pattern NAMES, as interned symbol
/// ids; a null pointer is CRuby's `nil`, which it passes for a pattern
/// that can take everything (one with a `**rest`, `**nil`, or no keys at
/// all). The argument is the whole reason the protocol takes one: an
/// implementation that builds only what was asked for cannot tell the two
/// cases apart otherwise, and one that BRANCHES on nil takes the wrong
/// branch.
///
/// # Safety
/// `v` is a live value, `keys` is null or holds `n_keys` ids, `out` is a fresh
/// slot and `matched` a byte to write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_deconstruct_keys(
    v: *const RubyValue,
    keys: *const u32,
    n_keys: usize,
    out: *mut RubyValue,
    matched: *mut u8,
) -> i32 {
    // SAFETY: the caller's contract.
    let (recv, keys, matched) = unsafe {
        let keys = (!keys.is_null()).then(|| std::slice::from_raw_parts(keys, n_keys));
        (&*v, keys, &mut *matched)
    };
    *matched = 0;
    let named = || {
        let symbols = |ids: &[u32]| {
            let symbol = |&id| RubyValue::Symbol(Symbol::from_u32(id));
            RubyValue::Array(crate::array_new(ids.iter().map(symbol).collect()))
        };
        vec![keys.map_or(RubyValue::Nil, symbols)]
    };
    let deconstruct = || {
        let plain = matches!(recv, RubyValue::Hash(_));
        let name = Symbol::intern("deconstruct_keys");
        match crate::dispatch::deconstruct(recv, plain, name, named)? {
            Some(RubyValue::Hash(h)) => {
                *matched = 1;
                Ok(RubyValue::Hash(h))
            }
            Some(_) => Err(type_error!("deconstruct_keys must return Hash")),
            None => {
                crate::builtins::exception::pattern_fail_deconstruct(recv, true);
                Ok(RubyValue::Nil)
            }
        }
    };
    status_out(deconstruct, out)
}

/// The deconstructed array's length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_array_len(v: *const RubyValue) -> usize {
    unsafe { &*v }.as_array_ref().lock().len()
}

/// One element of the deconstructed array, cloned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_array_get(v: *const RubyValue, i: usize, out: *mut RubyValue) {
    let arr = unsafe { &*v }.as_array_ref();
    let elem = arr.lock().get(i).cloned().unwrap_or(RubyValue::Nil);
    super::leakcheck::created(&elem);
    unsafe { out.write(elem) };
}

/// `arr[from...to]` as a NEW Array -- what `*rest` binds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_array_slice(
    v: *const RubyValue,
    from: usize,
    to: usize,
    out: *mut RubyValue,
) {
    let arr = unsafe { &*v }.as_array_ref();
    let slice: Vec<RubyValue> = {
        let guard = arr.lock();
        let hi = to.min(guard.len());
        let lo = from.min(hi);
        guard[lo..hi].to_vec()
    };
    let value = RubyValue::Array(crate::value::collections::array_new(slice));
    super::leakcheck::created(&value);
    unsafe { out.write(value) };
}

/// Whether the deconstructed hash holds `key` (a Symbol id).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_hash_has_key(v: *const RubyValue, key: u32) -> u8 {
    let h = unsafe { &*v }.as_hash_unchecked();
    u8::from(crate::value::collections::hash_has_key(
        &h,
        &RubyValue::Symbol(Symbol::from_u32(key)),
    ))
}

/// One value out of the deconstructed hash, cloned (`nil` when absent --
/// the caller checked presence first).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_hash_get(v: *const RubyValue, key: u32, out: *mut RubyValue) {
    let h = unsafe { &*v }.as_hash_unchecked();
    let value = crate::value::collections::hash_get(&h, &RubyValue::Symbol(Symbol::from_u32(key)));
    super::leakcheck::created(&value);
    unsafe { out.write(value) };
}

/// The deconstructed hash's entry count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_hash_len(v: *const RubyValue) -> usize {
    let h = unsafe { &*v }.as_hash_unchecked();
    usize::try_from(crate::value::collections::hash_len(&h)).unwrap_or(0)
}

/// Everything the pattern did NOT name, as a new Hash -- `**rest`'s value
/// and the `**nil` failure record's subject.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_hash_except(
    v: *const RubyValue,
    keys: *const u32,
    n: usize,
    out: *mut RubyValue,
) {
    let h = unsafe { &*v }.as_hash_unchecked();
    let ids = if n == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(keys, n) }
    };
    let names: Vec<String> = ids
        .iter()
        .map(|&k| Symbol::from_u32(k).name().to_string())
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let rest = RubyValue::Hash(crate::value::collections::hash_except_keys(&h, &refs));
    super::leakcheck::created(&rest);
    unsafe { out.write(rest) };
}

/// `is_a?` over the linearized ancestry -- a class-check pattern's test for
/// a class the emitter resolved statically.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_is_a(v: *const RubyValue, cid: u32) -> u8 {
    u8::from(crate::dispatch::is_a_value(unsafe { &*v }, ClassId(cid)))
}

/// `P === v does not return true` -- the sentence every leaf pattern with a
/// nameable left-hand side records when it rejects.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_fail_case_eq(pat: *const RubyValue, matchee: *const RubyValue) {
    crate::builtins::exception::pattern_fail_case_eq(unsafe { &*pat }, unsafe { &*matchee });
}

/// An array pattern's length mismatch (`open` = the pattern has a `*`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_fail_length(
    matchee: *const RubyValue,
    expected: usize,
    open: u8,
) {
    crate::builtins::exception::pattern_fail_length(unsafe { &*matchee }, expected, open != 0);
}

/// `in {}` / `**nil` leftovers (`rest` = the `**nil`-with-keys wording).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_fail_not_empty(matchee: *const RubyValue, rest: u8) {
    crate::builtins::exception::pattern_fail_not_empty(unsafe { &*matchee }, rest != 0);
}

/// A find pattern that scanned every window without a match.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_fail_find(matchee: *const RubyValue) {
    crate::builtins::exception::pattern_fail_find(unsafe { &*matchee });
}

/// The pattern matched and the guard rejected -- its own reason.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_fail_guard() {
    crate::builtins::exception::pattern_fail_guard();
}

/// A hash pattern's MISSING key -- `NoMatchingPatternKeyError`'s subject,
/// kept apart from a present key whose value did not match.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_key_miss_record(key: u32, matchee: *const RubyValue) {
    crate::builtins::exception::pattern_key_miss_record(
        &RubyValue::Symbol(Symbol::from_u32(key)),
        unsafe { &*matchee },
    );
}

/// Clears any recorded key miss before a `case/in` whose raise arm will
/// read one (the single-clause shape).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_key_miss_clear() {
    crate::builtins::exception::pattern_key_miss_clear();
}

/// `NoMatchingPatternError` with the detailed reason a single-clause
/// `case/in` (or `expr => pattern`) reports.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_match_error(subject: *const RubyValue) -> i32 {
    crate::signal::set_pending(crate::builtins::exception::pattern_match_error(unsafe {
        &*subject
    }));
    zeo_abi::abi::STATUS_SIGNAL
}

/// The bare form: with several `in` clauses ruby names only the subject --
/// no single failing sub-test describes a match that had branches to try.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zeo_rt_pat_match_error_bare(subject: *const RubyValue) -> i32 {
    crate::signal::set_pending(crate::builtins::exception::pattern_match_error_bare(
        unsafe { &*subject },
    ));
    zeo_abi::abi::STATUS_SIGNAL
}
