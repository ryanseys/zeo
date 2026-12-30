//! The implicit-conversion protocol -- CRuby's `rb_convert_type` /
//! `rb_check_convert_type` family, implemented ONCE. A builtin that needs "an
//! Integer-ish argument" must accept not just `Integer` but any object whose
//! class answers `to_int` (same for `to_str`/`to_ary`/`to_hash`), raising
//! CRuby's exact `TypeError` shapes when the protocol fails:
//!
//! - method absent (strict form): `no implicit conversion of X into Y`
//!   (`nil`/`true`/`false` spell their value, not their class -- see
//!   [`crate::builtins::convert_name_of`]);
//! - method present but answering the wrong type:
//!   `can't convert X to Y (X#meth gives Z)`.
//!
//! The `check_*` variants are `rb_check_convert_type`: an absent method (or a
//! `nil` answer) is `Ok(None)` instead of a raise -- the caller's "duck or
//! fall through" probe -- while a present-but-wrong-typed answer still
//! raises (a lying `to_x` is a bug worth surfacing, CRuby's own rule).
//!
//! The one home for implicit conversion; no class module carries its own
//! coerce helpers. NOTE the numeric tower's `X can't be coerced into Y`
//! operator errors are a DIFFERENT protocol (`coerce`, `numeric.rs`) and
//! live there.

use crate::builtins::{convert_name_of, type_error};
use crate::dispatch::{check_send, responds_to_value, send_value};
use crate::{ClassId, RubyValue, Signal, Symbol};

/// The class behind a conversion target name -- the types this protocol
/// covers. `target` is the name used in the error messages, so the mapping is
/// by that name.
fn target_class(target: &str) -> Option<ClassId> {
    Some(match target {
        "Integer" => zeo_abi::INTEGER_CLASS,
        "String" => zeo_abi::STRING_CLASS,
        "Array" => zeo_abi::ARRAY_CLASS,
        "Hash" => zeo_abi::HASH_CLASS,
        "Float" => zeo_abi::FLOAT_CLASS,
        "Regexp" => zeo_abi::REGEXP_CLASS,
        "Rational" => zeo_abi::RATIONAL_CLASS,
        _ => return None,
    })
}

/// Does `v` already satisfy `target` without conversion? CRuby asks this of
/// the underlying TYPE (`T_STRING`, `T_ARRAY`, ...), which a subclass
/// instance shares -- so `String.try_convert(Name.new("ada"))` answers the
/// `Name` itself rather than routing through `to_str`. A value-builtin
/// subclass is an object wrapping a payload, so ask it which builtin it is
/// rooted at; everything else answers for itself.
fn is_already(v: &RubyValue, target: &str) -> bool {
    let Some(target) = target_class(target) else {
        return false;
    };
    match v {
        RubyValue::Object(o) => o.builtin_root() == Some(target),
        other => other.class_id() == target,
    }
}

/// `rb_convert_type`: `v` itself when already a `target`, else the result of
/// `v.meth` -- absent method raises the strict "no implicit conversion"
/// TypeError, wrong-typed answer the "gives Z" TypeError.
pub fn convert(v: &RubyValue, target: &str, meth: &str) -> Result<RubyValue, Signal> {
    if is_already(v, target) {
        return Ok(payload_of(v.clone()));
    }
    match try_convert(v, target, meth)? {
        Some(converted) => Ok(converted),
        // `convert_type` words the refusal by the method: only the implicit
        // conversions are missed as such.
        None if matches!(
            meth,
            "to_int" | "to_ary" | "to_str" | "to_sym" | "to_hash" | "to_proc" | "to_io"
        ) =>
        {
            Err(crate::builtins::no_implicit(v, target))
        }
        None => Err(type_error!(
            "can't convert {} into {target}",
            crate::builtins::convert_name_of(v)
        )),
    }
}

/// `NUM2DBL`: any real number as a double. A user `Numeric` answers through
/// its own `to_f`; nothing outside `Numeric` is taken for one, however it
/// answers `to_f`.
pub fn to_float(v: &RubyValue) -> Result<f64, Signal> {
    match v {
        RubyValue::Int(_) | RubyValue::BigInt(_) | RubyValue::Float(_) | RubyValue::Rational(_) => {
            Ok(crate::builtins::numeric::num_to_f64_unchecked(v))
        }
        RubyValue::Object(_) | RubyValue::Complex(_)
            if crate::dispatch::is_a_value(v, zeo_abi::NUMERIC_CLASS) =>
        {
            match convert(v, "Float", "to_f")? {
                RubyValue::Float(f) => Ok(f),
                other => to_float(&other),
            }
        }
        other => Err(type_error!(
            "can't convert {} into Float",
            crate::builtins::convert_name_of(other)
        )),
    }
}

/// `rb_check_convert_type`: like [`convert`], but an absent method or a `nil`
/// answer is `Ok(None)` -- only a present-and-lying `meth` raises.
pub fn check_convert(v: &RubyValue, target: &str, meth: &str) -> Result<Option<RubyValue>, Signal> {
    if is_already(v, target) {
        return Ok(Some(payload_of(v.clone())));
    }
    try_convert(v, target, meth)
}

/// The same probe as [`check_convert`], but the answer keeps the class it came
/// with -- what the USER-facing `Klass.try_convert(obj)` hands back.
///
/// CRuby's `rb_check_convert_type` returns the very object it was given (its
/// type check is on `T_STRING`/`T_ARRAY`/..., which a subclass instance
/// satisfies), so `String.try_convert(Name.new("ada"))` is that `Name`, the
/// same object. Every OTHER caller of this protocol is a builtin that wants
/// the payload it can operate on, which is why [`check_convert`] unwraps and
/// this doesn't.
pub fn try_convert_value(
    v: &RubyValue,
    target: &str,
    meth: &str,
) -> Result<Option<RubyValue>, Signal> {
    if is_already(v, target) {
        return Ok(Some(v.clone()));
    }
    try_convert_raw(v, target, meth)
}

/// The builtin value behind a value SUBCLASS (`class FormData < String`).
///
/// CRuby needs no such step -- a String subclass IS a String to every C
/// entry point. Here the subclass is an `Object` wrapping its payload, and
/// every caller of the conversion protocol is asking for the builtin
/// representation, so this is where the wrapper comes off.
fn payload_of(v: RubyValue) -> RubyValue {
    match &v {
        RubyValue::Object(o) => o.builtin_payload().unwrap_or(v),
        _ => v,
    }
}

/// The shared probe, unwrapped for a builtin caller. `Ok(None)` = no method /
/// nil answer.
fn try_convert(v: &RubyValue, target: &str, meth: &str) -> Result<Option<RubyValue>, Signal> {
    Ok(try_convert_raw(v, target, meth)?.map(payload_of))
}

/// CRuby's `rb_respond_to`, which asks a `respond_to?` the object defines for
/// itself before it looks at any method table.
pub(crate) fn respond_to(recv: &RubyValue, name: Symbol) -> Result<bool, Signal> {
    let asks = crate::symbol::wk::respond_to();
    if matches!(recv, RubyValue::Object(_)) && responds_to_value(recv, asks, false) {
        return Ok(send_value(recv, asks, &[RubyValue::Symbol(name)], None)?.truthy());
    }
    Ok(responds_to_value(recv, name, false))
}

/// Call `meth` if the receiver's class answers it, type-checking a non-nil
/// result and handing it back as it came -- a `to_str` answering a String
/// SUBCLASS satisfies the check and stays that subclass.
fn try_convert_raw(v: &RubyValue, target: &str, meth: &str) -> Result<Option<RubyValue>, Signal> {
    let Some(answer) = check_send(v, Symbol::intern(meth), &[])? else {
        return Ok(None);
    };
    if matches!(answer, RubyValue::Nil) {
        return Ok(None);
    }
    if !is_already(&answer, target) {
        return Err(type_error!(
            "can't convert {0} to {target} ({0}#{meth} gives {1})",
            convert_name_of(v),
            crate::builtins::class_name_of(&answer)
        ));
    }
    Ok(Some(answer))
}

/// `to_int` protocol, strict: the argument as an Integer value.
pub fn to_int(v: &RubyValue) -> Result<RubyValue, Signal> {
    convert(v, "Integer", "to_int")
}

pub fn check_to_int(v: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    check_convert(v, "Integer", "to_int")
}

/// `to_str` protocol, strict: the argument as a String value.
pub fn to_str(v: &RubyValue) -> Result<RubyValue, Signal> {
    convert(v, "String", "to_str")
}

pub fn check_to_str(v: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    check_convert(v, "String", "to_str")
}

/// `rb_to_id`: a NAME argument -- of a method, a variable, a constant -- as a
/// `Symbol`. A Symbol is itself, a String is interned, and anything else gets
/// one chance to answer `to_str`. The refusal INSPECTS the value rather than
/// naming its class: `1 is not a symbol nor a string`.
pub fn to_id(v: &RubyValue) -> Result<Symbol, Signal> {
    if let RubyValue::Symbol(s) = v {
        return Ok(*s);
    }
    let Some(RubyValue::Str(s)) = check_to_str(v)? else {
        return Err(type_error!(
            "{} is not a symbol nor a string",
            v.inspect_string()
        ));
    };
    // The lock drops before the message is built: `inspect_string` takes it
    // again, and it is not reentrant.
    let (valid, enc) = {
        let s = s.lock();
        (s.valid_encoding(), s.encoding())
    };
    if !valid {
        return Err(crate::dispatch::raise_error(
            "EncodingError",
            format!(
                "invalid symbol in encoding {} :{}",
                enc.name(),
                RubyValue::Str(s).inspect_string()
            ),
        ));
    }
    let s = s.lock();
    Ok(Symbol::intern_bytes(s.bytes(), enc))
}

/// [`to_id`] for a table keyed on text.
pub fn to_id_text(v: &RubyValue) -> Result<String, Signal> {
    to_id(v).map(|s| s.name())
}

/// `to_r`, the first half of CRuby's `num_exact`. Not a `to_*` COERCION
/// protocol like the others -- `to_r` is public and lossy on a String -- so
/// there is no strict `to_r` beside it; every caller has to decide what a
/// miss means.
pub fn check_to_r(v: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    check_convert(v, "Rational", "to_r")
}

/// `to_time`, the protocol `time_timespec` accepts a non-numeric argument
/// through. `None` when the value does not answer it.
pub fn check_to_time(v: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    check_convert(v, "Time", "to_time")
}

pub fn to_ary(v: &RubyValue) -> Result<RubyValue, Signal> {
    convert(v, "Array", "to_ary")
}

pub fn check_to_ary(v: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    check_convert(v, "Array", "to_ary")
}

pub fn to_hash(v: &RubyValue) -> Result<RubyValue, Signal> {
    convert(v, "Hash", "to_hash")
}

pub fn check_to_hash(v: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    check_convert(v, "Hash", "to_hash")
}

/// `rb_check_to_array`, the splat's own protocol: `to_a` rather than `to_ary`.
pub fn check_to_a(v: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    check_convert(v, "Array", "to_a")
}

/// `NUM2INT`: [`to_index`], then the 32-bit range a C `int` parameter (a digit
/// count, a radix) has.
pub fn to_int32(v: &RubyValue) -> Result<i64, Signal> {
    let n = to_index(v)?;
    if i32::try_from(n).is_err() {
        let side = if n > 0 { "big" } else { "small" };
        return Err(crate::builtins::range_error!(
            "integer {n} too {side} to convert to 'int'"
        ));
    }
    Ok(n)
}

/// `rb_num2long` over the protocol: an integer-argument site's value as
/// `i64`, with CRuby's exact acceptance set and error shapes (all
/// oracle-verified):
///
/// - `Int` passes through; `Float` TRUNCATES (`"x" * 2.9 == "xx"`), with
///   out-of-`i64`-range/NaN/Inf raising `RangeError: float <%g> out of
///   range of integer`;
/// - `nil` has its own special TypeError: `no implicit conversion from nil
///   to integer` (lowercase -- a different shape than the generic one);
/// - anything else goes through `to_int`, ducks accepted, absent method
///   raising the generic `no implicit conversion of X into Integer`;
/// - bignum-range answers raise `RangeError: bignum too big to convert
///   into 'long'`.
pub fn to_index(v: &RubyValue) -> Result<i64, Signal> {
    match v {
        RubyValue::Int(i) => Ok(*i),
        RubyValue::Float(f) => float_to_long(*f),
        RubyValue::BigInt(_) => Err(bignum_range_error()),
        RubyValue::Nil => Err(type_error!("no implicit conversion from nil to integer")),
        other => match to_int(other)? {
            RubyValue::Int(i) => Ok(i),
            RubyValue::BigInt(_) => Err(bignum_range_error()),
            _ => unreachable!("to_int post-checks its answer"),
        },
    }
}

fn bignum_range_error() -> Signal {
    crate::builtins::range_error!("bignum too big to convert into 'long'")
}

/// `NUM2INT`.
pub fn to_c_int(v: &RubyValue) -> Result<i32, Signal> {
    let n = to_index(v)?;
    i32::try_from(n).map_err(|_| {
        let size = if n < 0 { "small" } else { "big" };
        crate::builtins::range_error!("integer {n} too {size} to convert to 'int'")
    })
}

/// CRuby's `NUM2LONG` on a Float: truncate when the value fits `i64`
/// (`[-2^63, 2^63)` -- both bounds exact as doubles), else the RangeError.
fn float_to_long(f: f64) -> Result<i64, Signal> {
    const TWO_63: f64 = 9_223_372_036_854_775_808.0;
    if f.is_finite() && (-TWO_63..TWO_63).contains(&f) {
        Ok(f.trunc() as i64)
    } else {
        Err(crate::builtins::range_error!(
            "float {} out of range of integer",
            fmt_g(f)
        ))
    }
}

/// A Float as CRuby's out-of-range messages render it, `%-.10g`: 10 significant
/// digits, trailing zeros trimmed, `e+NN`/`e-NN` exponent form -- with CRuby's
/// capitalized specials (`NaN`, `Inf`, `-Inf`). Only consulted for
/// out-of-integer-range values, which always take the exponent form.
pub fn fmt_g(f: f64) -> String {
    const SIGNIFICANT: usize = 10;
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Inf" } else { "-Inf" }.to_string();
    }
    // `{:.<n-1>e}` gives `n` significant digits; then trim the mantissa's
    // trailing zeros and normalize the exponent to `e+NN` (Rust writes `e300`).
    let s = format!("{f:.*e}", SIGNIFICANT - 1);
    let (mantissa, exp) = s.split_once('e').expect("{:e} always has an exponent");
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    let (sign, digits) = match exp.strip_prefix('-') {
        Some(d) => ('-', d),
        None => ('+', exp),
    };
    format!("{mantissa}e{sign}{digits:0>2}")
}

/// [`to_str`] unwrapped to the string handle -- what `arg_str!` call sites
/// consume (they go straight to `.lock()`).
pub fn to_rstr(v: &RubyValue) -> Result<crate::collections::RStr, Signal> {
    match to_str(v)? {
        RubyValue::Str(s) => Ok(s),
        _ => unreachable!("to_str post-checks its answer"),
    }
}

/// [`to_ary`] unwrapped to the array handle.
pub fn to_rary(v: &RubyValue) -> Result<crate::collections::RArray, Signal> {
    match to_ary(v)? {
        RubyValue::Array(a) => Ok(a),
        _ => unreachable!("to_ary post-checks its answer"),
    }
}

/// [`to_hash`] unwrapped to the hash handle.
pub fn to_rhash(v: &RubyValue) -> Result<crate::collections::RHash, Signal> {
    match to_hash(v)? {
        RubyValue::Hash(h) => Ok(h),
        _ => unreachable!("to_hash post-checks its answer"),
    }
}

// Deliberately no registry-less unit tests: every interesting path (duck
// types, the two TypeError shapes, nil answers) dispatches through the live
// class registry, so coverage lives in the corpus (`test/`), where a
// real program exercises the protocol end-to-end.

#[cfg(test)]
mod tests {
    use super::*;
    use crate::string_new;

    /// The one dispatch-free path: an argument already of the target type
    /// passes through without consulting the registry at all.
    #[test]
    fn already_target_passes_through() {
        assert!(matches!(
            to_int(&RubyValue::Int(3)).unwrap(),
            RubyValue::Int(3)
        ));
        assert!(matches!(to_index(&RubyValue::Int(7)).unwrap(), 7));
        let s = RubyValue::Str(string_new("x".into()));
        assert!(matches!(to_str(&s).unwrap(), RubyValue::Str(_)));
    }

    /// The identity door, on the paths that need no registry: an argument
    /// already of the target type comes back untouched, `Regexp` included --
    /// the target the table gained when `Regexp.try_convert` started honouring
    /// `to_regexp`.
    #[test]
    fn try_convert_value_hands_back_an_already_target() {
        let s = RubyValue::Str(string_new("x".into()));
        let out = try_convert_value(&s, "String", "to_str").unwrap().unwrap();
        assert!(
            matches!((&s, &out), (RubyValue::Str(a), RubyValue::Str(b)) if std::sync::Arc::ptr_eq(a, b))
        );

        let re = RubyValue::Regexp(crate::regexp_new("ab+", false, false, false).unwrap());
        let out = try_convert_value(&re, "Regexp", "to_regexp")
            .unwrap()
            .unwrap();
        assert!(matches!(out, RubyValue::Regexp(_)));
    }

    /// NUM2LONG's Float acceptance: truncation inside `[-2^63, 2^63)`.
    #[test]
    fn floats_truncate_at_integer_sites() {
        assert_eq!(to_index(&RubyValue::Float(2.9)).unwrap(), 2);
        assert_eq!(to_index(&RubyValue::Float(-2.9)).unwrap(), -2);
        assert_eq!(
            to_index(&RubyValue::Float(-9_223_372_036_854_775_808.0)).unwrap(),
            i64::MIN
        );
    }

    /// The `%g` rendering CRuby's float RangeError uses, oracle shapes.
    #[test]
    fn fmt_g_matches_cruby_error_rendering() {
        assert_eq!(fmt_g(1e300), "1e+300");
        assert_eq!(fmt_g(1.5e300), "1.5e+300");
        assert_eq!(fmt_g(2e19), "2e+19");
        assert_eq!(fmt_g(9.3e18), "9.3e+18");
        assert_eq!(fmt_g(1.23456789012345e300), "1.23456789e+300");
        assert_eq!(fmt_g(f64::NAN), "NaN");
        assert_eq!(fmt_g(f64::NEG_INFINITY), "-Inf");
    }
}
