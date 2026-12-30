//! `to_i`, `hex`, `oct` and `to_f`: the number a string starts with.
//!
//! None of them refuses what follows the number, or that there is none; the
//! strict parses are `Kernel#Integer`'s and `Kernel#Float`'s own.

use super::*;
use crate::builtins::integer::int_value;
use crate::collections::RStr;
use num_bigint::BigInt;

/// Which digits [`leading_int`] reads, and which prefixes it takes for a hint.
#[derive(Clone, Copy)]
pub(super) enum Radix {
    /// This one, with or without its own prefix.
    Exactly(u32),
    /// What the prefix says, a bare `0` included, or else this one.
    Hinted(u32),
}

/// Reads the bytes of `s`, refusing a string that is not written in ASCII's
/// digits.
pub(super) fn with_ascii<T>(s: &RStr, read: impl FnOnce(&[u8]) -> T) -> Result<T, Signal> {
    let buf = s.lock();
    let enc = buf.encoding();
    if enc.ascii_compatible() {
        return Ok(read(buf.bytes()));
    }
    drop(buf);
    Err(crate::dispatch::raise_error(
        "Encoding::CompatibilityError",
        format!("ASCII incompatible encoding: {}", enc.name()),
    ))
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t'..=b'\r')
}

/// What follows the leading whitespace and sign, and whether that was a minus.
fn signed(bytes: &[u8]) -> (bool, &[u8]) {
    let start = bytes
        .iter()
        .position(|b| !is_space(*b))
        .unwrap_or(bytes.len());
    match &bytes[start..] {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        rest => (false, rest),
    }
}

/// The digits at the front of `bytes` without the single underscores between
/// them, and how many bytes they took up.
fn digits(bytes: &[u8], base: u32, out: &mut Vec<u8>) -> usize {
    let is_digit = |b: Option<&u8>| b.is_some_and(|b| (*b as char).is_digit(base));
    let mut at = 0;
    while is_digit(bytes.get(at)) {
        out.push(bytes[at]);
        at += 1;
        if bytes.get(at) == Some(&b'_') && is_digit(bytes.get(at + 1)) {
            at += 1;
        }
    }
    at
}

pub(super) fn leading_int(bytes: &[u8], radix: Radix) -> RubyValue {
    let (negative, rest) = signed(bytes);
    let prefix = match rest {
        [b'0', b'x' | b'X', ..] => 16,
        [b'0', b'b' | b'B', ..] => 2,
        [b'0', b'o' | b'O', ..] => 8,
        [b'0', b'd' | b'D', ..] => 10,
        _ => 0,
    };
    let (base, rest) = match radix {
        Radix::Exactly(base) if base == prefix => (base, &rest[2..]),
        Radix::Exactly(base) => (base, rest),
        Radix::Hinted(_) if prefix != 0 => (prefix, &rest[2..]),
        Radix::Hinted(_) if rest.first() == Some(&b'0') => (8, rest),
        Radix::Hinted(base) => (base, rest),
    };
    let mut text = Vec::new();
    digits(rest, base, &mut text);
    // Twelve digits of any base up to 36 are less than 2 ** 63.
    if text.len() <= 12 {
        let value = text.iter().fold(0, |value, digit| {
            value * i64::from(base) + (*digit as char).to_digit(base).map_or(0, i64::from)
        });
        return RubyValue::Int(if negative { -value } else { value });
    }
    let value = BigInt::parse_bytes(&text, base).unwrap_or_default();
    int_value(if negative { -value } else { value })
}

/// `3`, `3.5`, `.5` and `3.e5`, each with or without an exponent.
pub(super) fn leading_float(bytes: &[u8]) -> f64 {
    let (negative, rest) = signed(bytes);
    let sign = if negative { -1.0 } else { 1.0 };
    if let [b'0', b'x' | b'X', hex @ ..] = rest {
        // Ruby looks for this prefix, to answer 0.0, where the sign would be:
        // one that follows a sign gets by and is read for what it says.
        let unsigned = bytes.iter().find(|b| !is_space(**b)) == Some(&b'0');
        return match hex_float(hex) {
            Some(value) if !unsigned => sign * value,
            _ => 0.0,
        };
    }
    let mut text = Vec::with_capacity(rest.len().min(32));
    let mut at = digits(rest, 10, &mut text);
    let whole = text.len();
    if rest.get(at) == Some(&b'.') {
        text.push(b'.');
        at += 1 + digits(&rest[at + 1..], 10, &mut text);
    }
    if text.len() <= 1 && whole == 0 {
        return 0.0;
    }
    if let Some(power) = exponent(&rest[at..], b'e') {
        text.push(b'e');
        text.extend(power);
    }
    let text = std::str::from_utf8(&text).expect("only digits and signs");
    sign * text
        .parse::<f64>()
        .expect("digits, a point and an exponent")
}

/// The sign and digits of the exponent at the front of `bytes`, if there is
/// one.
fn exponent(bytes: &[u8], letter: u8) -> Option<Vec<u8>> {
    let (first, rest) = bytes.split_first()?;
    let mut power = Vec::new();
    let rest = match rest {
        _ if first.to_ascii_lowercase() != letter => return None,
        [sign @ (b'-' | b'+'), rest @ ..] => {
            power.push(*sign);
            rest
        }
        rest => rest,
    };
    (digits(rest, 10, &mut power) > 0).then_some(power)
}

/// `1f.8p3`, after its prefix. A `p` without its digits spoils the number.
fn hex_float(bytes: &[u8]) -> Option<f64> {
    let mut text = Vec::new();
    let mut at = digits(bytes, 16, &mut text);
    let whole = text.len();
    if bytes.get(at) == Some(&b'.') {
        at += 1 + digits(&bytes[at + 1..], 16, &mut text);
    }
    let value = text.iter().fold(0.0, |value, digit| {
        value * 16.0 + (*digit as char).to_digit(16).map_or(0.0, f64::from)
    });
    let power: i32 = match bytes.get(at) {
        Some(b'p' | b'P') => String::from_utf8(exponent(&bytes[at..], b'p')?)
            .ok()?
            .parse()
            .ok()?,
        _ => 0,
    };
    let fraction = 4 * (text.len() - whole) as i32;
    (!text.is_empty()).then(|| value * 2f64.powi(power.saturating_sub(fraction)))
}
