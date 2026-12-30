//! `String#%`, `Kernel#format` and `printf`: a port of sprintf.c.
//!
//! One pass over the template's bytes, writing the answer's bytes. Working on
//! bytes is what keeps the encodings right -- a literal stretch is copied as
//! it stands, an argument's String is appended whole, and only the tag of the
//! result is negotiated -- and it needs no parsed form to be quick.
//!
//! The order of the checks is ruby's, because it is visible: a template with
//! two mistakes, or one that runs out of arguments half way, reports whichever
//! ruby meets first.

use num_bigint::{BigInt, Sign};

use super::float_format::write_float;
use super::pack::to_s;
use crate::builtins::{arg_error, convert, range_error};
use crate::enc::StrBuf;
use crate::encoding::EncodingId;
use crate::{RStr, RubyValue, Signal, Symbol};

const SHARP: u8 = 1;
const MINUS: u8 = 2;
const PLUS: u8 = 4;
const ZERO: u8 = 8;
const SPACE: u8 = 16;
const WIDTH: u8 = 32;
/// A precision that counts: a negative `*` one does not.
const PRECISION: u8 = 64;
/// A precision was written, whether it counts or not.
const SAW_PRECISION: u8 = 128;

/// Which of the three ways of naming an argument the template has used. It may
/// use only one.
#[derive(Clone, Copy)]
enum Style {
    Unused,
    /// `%s`, and the number of the last argument taken.
    Unnumbered(usize),
    /// `%1$s`.
    Numbered,
    /// `%<a>s` and `%{a}`.
    Named,
}

struct Arguments<'a> {
    list: &'a [RubyValue],
    /// The Array behind `list`, for `String#%`: a `to_s` called on the way may
    /// change it, and ruby refuses to go on from there.
    array: Option<&'a crate::RArray>,
    style: Style,
    /// The number of the next unnumbered argument, from 1.
    next: usize,
    hash: Option<crate::RHash>,
}

impl Arguments<'_> {
    fn check_array(&self) -> Result<(), Signal> {
        match self.array {
            Some(a) if a.lock().len() != self.list.len() => Err(crate::dispatch::raise_error(
                "RuntimeError",
                "array modified during formatting".to_string(),
            )),
            _ => Ok(()),
        }
    }

    fn nth(&self, n: usize) -> Result<RubyValue, Signal> {
        self.check_array()?;
        self.list
            .get(n - 1)
            .cloned()
            .ok_or_else(|| arg_error!("too few arguments"))
    }

    fn unnumbered(&mut self) -> Result<RubyValue, Signal> {
        let n = self.next;
        match self.style {
            Style::Numbered => return Err(arg_error!("unnumbered({n}) mixed with numbered")),
            Style::Named => return Err(arg_error!("unnumbered({n}) mixed with named")),
            _ => {}
        }
        self.style = Style::Unnumbered(n);
        self.next += 1;
        self.nth(n)
    }

    fn numbered(&mut self, n: i32) -> Result<RubyValue, Signal> {
        match self.style {
            Style::Unnumbered(last) => {
                return Err(arg_error!("numbered({n}) after unnumbered({last})"));
            }
            Style::Named => return Err(arg_error!("numbered({n}) after named")),
            _ => {}
        }
        if n < 1 {
            return Err(arg_error!("invalid index - {n}$"));
        }
        self.style = Style::Numbered;
        self.nth(n as usize)
    }

    /// `reference` is the name in its brackets, which the messages quote.
    fn named(&mut self, name: Symbol, reference: &str) -> Result<RubyValue, Signal> {
        match self.style {
            Style::Unnumbered(last) => {
                return Err(arg_error!("named{reference} after unnumbered({last})"));
            }
            Style::Numbered => return Err(arg_error!("named{reference} after numbered")),
            _ => {}
        }
        self.style = Style::Named;
        let hash = match &self.hash {
            Some(hash) => hash,
            None => {
                let hash = match self.list {
                    [only] => convert::check_to_hash(only)?,
                    _ => None,
                };
                let Some(RubyValue::Hash(hash)) = hash else {
                    return Err(arg_error!("one hash required"));
                };
                self.hash.insert(hash)
            }
        };
        let key = RubyValue::Symbol(name);
        if let Some(found) = crate::collections::hash_lookup(hash, &key) {
            return Ok(found);
        }
        let receiver = RubyValue::Hash(hash.clone());
        let default = crate::dispatch::send_value(
            &receiver,
            Symbol::intern("default"),
            std::slice::from_ref(&key),
            None,
        )?;
        if matches!(default, RubyValue::Nil) {
            return Err(crate::dispatch::raise_error_details(
                "KeyError",
                format!("key{reference} not found"),
                &[("key", key), ("receiver", receiver)],
            ));
        }
        Ok(default)
    }
}

/// The answer so far.
struct Output {
    bytes: Vec<u8>,
    encoding: EncodingId,
    /// Whether every byte is ASCII, which is what lets an argument bring its
    /// own encoding.
    ascii: bool,
}

impl Output {
    fn fill(&mut self, byte: u8, count: i64) {
        if count > 0 {
            self.bytes.resize(self.bytes.len() + count as usize, byte);
        }
    }

    /// Opens a gap of `count` bytes at `at`.
    fn insert(&mut self, at: usize, byte: u8, count: usize) {
        let end = self.bytes.len();
        self.bytes.resize(end + count, byte);
        self.bytes.copy_within(at..end, at + count);
        self.bytes[at..at + count].fill(byte);
    }

    /// `rb_enc_check` of the answer against `s`: the answer takes the encoding
    /// the two share.
    fn adopt(&mut self, s: &StrBuf) -> Result<(), Signal> {
        let theirs = s.encoding();
        if theirs == self.encoding || s.is_empty() {
            return Ok(());
        }
        let compatible = self.encoding.ascii_compatible() && theirs.ascii_compatible();
        if compatible && s.ascii_only() {
            return Ok(());
        }
        if self.bytes.is_empty() || (compatible && self.ascii) {
            self.encoding = theirs;
            return Ok(());
        }
        Err(crate::dispatch::raise_error(
            "Encoding::CompatibilityError",
            format!(
                "incompatible character encodings: {} and {}",
                self.encoding.inspect_name(),
                theirs.inspect_name()
            ),
        ))
    }

    /// Writes `s`, cut to `precision` characters and padded to `width` of them.
    fn string(&mut self, s: &StrBuf, flags: u8, width: i32, precision: i32) -> Result<(), Signal> {
        self.adopt(s)?;
        self.ascii &= s.ascii_only();
        let mut bytes = s.bytes();
        let mut pad = 0;
        if flags & (PRECISION | WIDTH) != 0 {
            let mut length = s.char_len();
            if flags & PRECISION != 0 && (precision as usize) < length {
                length = precision as usize;
                bytes = &bytes[..char_offset(s, length)];
            }
            if flags & WIDTH != 0 {
                pad = i64::from(width) - length as i64;
            }
        }
        if flags & MINUS == 0 {
            self.fill(b' ', pad);
        }
        self.bytes.extend_from_slice(bytes);
        if flags & MINUS != 0 {
            self.fill(b' ', pad);
        }
        Ok(())
    }
}

/// Where the `n`th character starts; there are more than `n`.
fn char_offset(s: &StrBuf, n: usize) -> usize {
    if s.ascii_only() {
        return n;
    }
    match s.as_str() {
        Some(text) => text.char_indices().nth(n).map_or(text.len(), |(i, _)| i),
        None => s.char_ranges()[n].start,
    }
}

/// The template and how far into it the pass has come.
struct Template {
    text: StrBuf,
    at: usize,
}

impl Template {
    /// The byte under the cursor; past the end, the NUL that ends every ruby
    /// string and that no directive accepts.
    fn byte(&self) -> u8 {
        self.text.bytes().get(self.at).copied().unwrap_or(0)
    }

    /// The digits under the cursor. A template may not end with them.
    fn number(&mut self, what: &str) -> Result<i32, Signal> {
        let mut n = 0i32;
        while let digit @ b'0'..=b'9' = self.byte() {
            n = n
                .checked_mul(10)
                .and_then(|n| n.checked_add(i32::from(digit - b'0')))
                .ok_or_else(|| arg_error!("{what} too big"))?;
            self.at += 1;
        }
        if self.at >= self.text.bytesize() {
            return Err(arg_error!("malformed format string - %*[0-9]"));
        }
        Ok(n)
    }

    /// `*` or `*1$`: a width or precision that is itself an argument.
    fn star(&mut self, args: &mut Arguments, what: &str) -> Result<i32, Signal> {
        self.at += 1;
        let after = self.at;
        let n = self.number(what)?;
        let value = if self.byte() == b'$' {
            self.at += 1;
            args.numbered(n)?
        } else {
            self.at = after;
            args.unnumbered()?
        };
        to_c_int(&value)
    }

    /// The reference under the cursor, brackets and all; the cursor moves to
    /// its closing one.
    fn reference(&mut self) -> Result<std::ops::Range<usize>, Signal> {
        let start = self.at;
        let close = if self.byte() == b'<' { b'>' } else { b'}' };
        let rest = &self.text.bytes()[start..];
        // A closing bracket may also be the second byte of a character.
        let found = match self.text.encoding().kind() {
            crate::encoding::EncKind::MultiByte(_) if !self.text.ascii_only() => {
                let rest = StrBuf::from_bytes(rest.to_vec(), self.text.encoding());
                let found = rest
                    .char_ranges()
                    .into_iter()
                    .find(|r| rest.bytes()[r.start] == close);
                found.map(|r| r.start)
            }
            _ => rest.iter().position(|b| *b == close),
        };
        let Some(length) = found else {
            return Err(arg_error!("malformed name - unmatched parenthesis"));
        };
        self.at += length;
        Ok(start..self.at + 1)
    }
}

/// `NUM2INT`.
fn to_c_int(v: &RubyValue) -> Result<i32, Signal> {
    let n = convert::to_index(v)?;
    i32::try_from(n).map_err(|_| {
        let size = if n < 0 { "small" } else { "big" };
        range_error!("integer {n} too {size} to convert to 'int'")
    })
}

fn check_flag(flags: u8) -> Result<(), Signal> {
    if flags & WIDTH != 0 {
        return Err(arg_error!("flag after width"));
    }
    if flags & SAW_PRECISION != 0 {
        return Err(arg_error!("flag after precision"));
    }
    Ok(())
}

fn check_width(flags: u8) -> Result<(), Signal> {
    if flags & WIDTH != 0 {
        return Err(arg_error!("width given twice"));
    }
    if flags & SAW_PRECISION != 0 {
        return Err(arg_error!("width after precision"));
    }
    Ok(())
}

/// Formats `args` by `template`. `array` is the Array the arguments came from,
/// where there is one.
pub fn sprintf(
    template: &RStr,
    args: &[RubyValue],
    array: Option<&crate::RArray>,
) -> Result<RStr, Signal> {
    // A copy, since a conversion may run ruby code that changes the original.
    let text = template.lock().clone();
    if !text.encoding().ascii_compatible() {
        return Err(crate::dispatch::raise_error(
            "Encoding::CompatibilityError",
            format!("ASCII incompatible encoding: {}", text.encoding().name()),
        ));
    }
    let plain = text.ascii_only();
    let mut out = Output {
        bytes: Vec::with_capacity(text.bytesize() + 32),
        encoding: text.encoding(),
        ascii: true,
    };
    let mut template = Template { text, at: 0 };
    let mut args = Arguments {
        list: args,
        array,
        style: Style::Unused,
        next: 1,
        hash: None,
    };
    loop {
        let rest = &template.text.bytes()[template.at..];
        let literal = rest.iter().position(|b| *b == b'%');
        if literal.is_some_and(|n| n + 1 == rest.len()) {
            return Err(arg_error!(
                "incomplete format specifier; use %% (double %) instead"
            ));
        }
        let literal_bytes = &rest[..literal.unwrap_or(rest.len())];
        out.bytes.extend_from_slice(literal_bytes);
        out.ascii &= plain || literal_bytes.is_ascii();
        let Some(length) = literal else { break };
        template.at += length + 1;
        directive(&mut template, &mut args, &mut out)?;
        template.at += 1;
    }
    args.check_array()?;
    if matches!(args.style, Style::Unused | Style::Unnumbered(_))
        && args.next <= args.list.len()
        && !matches!(args.list, [RubyValue::Hash(_)])
        && matches!(
            crate::globals::global_get(0, "$VERBOSE"),
            RubyValue::Bool(true)
        )
    {
        crate::builtins::warning::rb_warn("too many arguments for format string");
    }
    Ok(crate::string_from_bytes(out.bytes, out.encoding))
}

/// One directive, from the byte after its `%` to its last byte, where it
/// leaves the cursor.
fn directive(
    template: &mut Template,
    args: &mut Arguments,
    out: &mut Output,
) -> Result<(), Signal> {
    let mut flags = 0u8;
    let mut width = -1i32;
    let mut precision = -1i32;
    let mut value: Option<RubyValue> = None;
    let mut name: Option<Symbol> = None;
    loop {
        let byte = template.byte();
        match byte {
            b' ' | b'#' | b'+' | b'-' | b'0' => {
                check_flag(flags)?;
                flags |= match byte {
                    b' ' => SPACE,
                    b'#' => SHARP,
                    b'+' => PLUS,
                    b'-' => MINUS,
                    _ => ZERO,
                };
                template.at += 1;
            }
            b'1'..=b'9' => {
                let n = template.number("width")?;
                if template.byte() == b'$' {
                    if value.is_some() {
                        return Err(arg_error!("value given twice - {n}$"));
                    }
                    value = Some(args.numbered(n)?);
                    template.at += 1;
                } else {
                    check_width(flags)?;
                    width = n;
                    flags |= WIDTH;
                }
            }
            b'<' | b'{' => {
                let range = template.reference()?;
                let bytes = &template.text.bytes()[range];
                let encoding = template.text.encoding();
                let shown = StrBuf::from_bytes(bytes.to_vec(), encoding);
                let shown = shown.to_utf8_lossy();
                if let Some(first) = name {
                    return Err(arg_error!("named{shown} after <{}>", first.name_str()));
                }
                let symbol = Symbol::intern_bytes(&bytes[1..bytes.len() - 1], encoding);
                name = Some(symbol);
                value = Some(args.named(symbol, &shown)?);
                if byte == b'{' {
                    let value = value.take().expect("just set");
                    return out.string(&to_s(&value)?.lock(), flags, width, precision);
                }
                template.at += 1;
            }
            b'*' => {
                check_width(flags)?;
                flags |= WIDTH;
                width = template.star(args, "width")?;
                if width < 0 {
                    flags |= MINUS;
                    width = width
                        .checked_neg()
                        .ok_or_else(|| arg_error!("width too big"))?;
                }
            }
            b'.' => {
                if flags & SAW_PRECISION != 0 {
                    return Err(arg_error!("precision given twice"));
                }
                flags |= PRECISION | SAW_PRECISION;
                template.at += 1;
                if template.byte() == b'*' {
                    precision = template.star(args, "precision")?;
                    if precision < 0 {
                        flags &= !PRECISION;
                        precision = -1;
                    }
                } else {
                    precision = template.number("precision")?;
                }
            }
            b'%' => {
                if flags != 0 {
                    return Err(arg_error!("invalid format character - %"));
                }
                out.bytes.push(b'%');
                return Ok(());
            }
            b'c' | b's' | b'p' | b'd' | b'i' | b'u' | b'o' | b'x' | b'X' | b'b' | b'B' | b'f'
            | b'g' | b'G' | b'e' | b'E' | b'a' | b'A' => {
                let value = match value {
                    Some(value) => value,
                    None => args.unnumbered()?,
                };
                return match byte {
                    b'c' => character(out, &value, flags, width),
                    b's' => out.string(&to_s(&value)?.lock(), flags, width, precision),
                    b'p' => {
                        let shown = StrBuf::from_utf8(value.try_inspect_string()?);
                        out.string(&shown, flags, width, precision)
                    }
                    b'f' => fixed(out, &value, flags, width, precision),
                    b'g' | b'G' | b'e' | b'E' | b'a' | b'A' => {
                        float(out, &value, byte, flags, width, precision)
                    }
                    _ => integer(out, &value, byte, flags, width, precision),
                };
            }
            b' '..=b'~' => {
                return Err(arg_error!("malformed format string - %{}", byte as char));
            }
            _ => return Err(arg_error!("malformed format string")),
        }
    }
}

/// `%c`: a String's first character, or the one an Integer numbers.
fn character(out: &mut Output, value: &RubyValue, flags: u8, width: i32) -> Result<(), Signal> {
    if let Some(RubyValue::Str(s)) = convert::check_to_str(value)? {
        return out.string(&s.lock(), flags | PRECISION, width, 1);
    }
    let code = to_c_int(value)?;
    let invalid = || arg_error!("invalid character");
    if code < 0 {
        return Err(invalid());
    }
    if out.encoding == crate::encoding::US_ASCII || out.encoding == crate::encoding::ASCII_8BIT {
        if code > 0xff {
            return Err(range_error!("{code} out of char range"));
        }
        if code > 0x7f {
            out.encoding = crate::encoding::ASCII_8BIT;
        }
    }
    let bytes = match code {
        // A surrogate is no character, but ruby writes its three bytes anyway.
        0xd800..=0xdfff if out.encoding == crate::encoding::UTF_8 => {
            let low = |shift: u32| 0x80 | (code >> shift) as u8 & 0x3f;
            vec![0xed, low(6), low(0)]
        }
        _ => crate::builtins::integer::encode_codepoint(i64::from(code), out.encoding)
            .map_err(|_| invalid())?,
    };
    let pad = i64::from(width) - 1;
    if flags & MINUS == 0 {
        out.fill(b' ', pad);
    }
    out.ascii &= bytes.is_ascii();
    out.bytes.extend_from_slice(&bytes);
    if flags & MINUS != 0 {
        out.fill(b' ', pad);
    }
    Ok(())
}

/// The sign to write, if any.
fn sign(negative: bool, flags: u8) -> Option<u8> {
    if negative {
        Some(b'-')
    } else if flags & PLUS != 0 {
        Some(b'+')
    } else if flags & SPACE != 0 {
        Some(b' ')
    } else {
        None
    }
}

const DIGITS: &[u8; 16] = b"0123456789abcdef";

/// `rb_Integer`, over every type a directive converts.
fn to_integer(value: &RubyValue) -> Result<RubyValue, Signal> {
    match value {
        RubyValue::Int(_) | RubyValue::BigInt(_) => Ok(value.clone()),
        RubyValue::Float(f) => crate::builtins::float::float_to_integer(*f),
        other => crate::builtins::kernel::integer_impl(std::slice::from_ref(other)),
    }
}

/// The digits of a machine integer, from the end of `buf` backwards. `shift`
/// is the digit's size in bits, or 0 for decimal.
fn small_digits(mut n: u64, shift: u32, buf: &mut [u8; 64]) -> &[u8] {
    let mut at = buf.len();
    loop {
        at -= 1;
        if shift == 0 {
            buf[at] = b'0' + (n % 10) as u8;
            n /= 10;
        } else {
            buf[at] = DIGITS[(n & ((1 << shift) - 1)) as usize];
            n >>= shift;
        }
        if n == 0 {
            return &buf[at..];
        }
    }
}

/// How many digits of `shift` bits show a negative number of `bits` bits and
/// magnitude a power of two or not: enough for the first to be all ones, and
/// no more.
fn complement_digits(bits: u64, power_of_two: bool, shift: u32) -> u64 {
    let shift = u64::from(shift);
    let digits = bits.div_ceil(shift);
    let spare = digits * shift - bits;
    digits + u64::from(!(power_of_two && spare == shift - 1))
}

fn integer(
    out: &mut Output,
    value: &RubyValue,
    conversion: u8,
    flags: u8,
    width: i32,
    precision: i32,
) -> Result<(), Signal> {
    let value = to_integer(value)?;
    let (shift, mut prefix): (u32, &[u8]) = match conversion {
        b'o' => (3, b"0"),
        b'x' => (4, b"0x"),
        b'X' => (4, b"0X"),
        b'b' => (1, b"0b"),
        b'B' => (1, b"0B"),
        _ => (0, b""),
    };
    if flags & SHARP == 0 {
        prefix = b"";
    }
    let negative = match &value {
        RubyValue::Int(n) => *n < 0,
        RubyValue::BigInt(n) => n.sign() == Sign::Minus,
        _ => unreachable!("to_integer answers an Integer"),
    };
    // Without a sign to write, a negative number shows its two's complement,
    // the endless leading digits as "..".
    let signed = shift == 0 || flags & (PLUS | SPACE) != 0;
    let dots = negative && !signed;
    let sign = if signed { sign(negative, flags) } else { None };

    let mut small = [0u8; 64];
    let large;
    let mut digits: &[u8] = match &value {
        RubyValue::Int(n) if dots => {
            let magnitude = n.unsigned_abs();
            let bits = u64::from(64 - magnitude.leading_zeros());
            let count = complement_digits(bits, magnitude.is_power_of_two(), shift);
            let start = small.len() - count as usize;
            let mut rest = *n;
            for digit in small[start..].iter_mut().rev() {
                *digit = DIGITS[(rest & ((1 << shift) - 1)) as usize];
                rest >>= shift;
            }
            &small[start..]
        }
        RubyValue::Int(n) => small_digits(n.unsigned_abs(), shift, &mut small),
        RubyValue::BigInt(n) => {
            let radix = if shift == 0 { 10 } else { 1 << shift };
            large = if dots {
                let magnitude = n.magnitude();
                let single = magnitude.trailing_zeros() == Some(magnitude.bits() - 1);
                let count = complement_digits(magnitude.bits(), single, shift);
                (BigInt::from(1) << (count * u64::from(shift))) + &**n
            } else {
                BigInt::from(n.magnitude().clone())
            }
            .to_str_radix(radix)
            .into_bytes();
            &large
        }
        _ => unreachable!("to_integer answers an Integer"),
    };

    let mut width = i64::from(width) - i64::from(sign.is_some());
    let mut precision = i64::from(precision);
    if dots {
        width -= 2;
        precision -= 2;
    }
    let zero = digits == b"0";
    if prefix == b"0" {
        // Octal's prefix is a digit: it shows only where the number would not
        // already start with one.
        if dots {
            prefix = b"";
        } else if zero {
            digits = b"";
            if flags & PRECISION != 0 {
                precision -= 1;
            }
        } else if flags & PRECISION != 0 && precision > digits.len() as i64 {
            prefix = b"";
        }
    } else if zero {
        prefix = b"";
    }
    width -= prefix.len() as i64;
    if flags & (ZERO | MINUS | PRECISION) == ZERO {
        precision = width;
        width = 0;
    } else {
        if precision < digits.len() as i64 {
            if prefix.is_empty() && precision == 0 && digits == b"0" {
                digits = b"";
            }
            precision = digits.len() as i64;
        }
        width -= precision;
    }

    if flags & MINUS == 0 {
        out.fill(b' ', width);
    }
    out.bytes.extend(sign);
    out.bytes.extend_from_slice(prefix);
    if dots {
        out.bytes.extend_from_slice(b"..");
    }
    let missing = precision - digits.len() as i64;
    if dots {
        let filler = match conversion {
            b'x' => b'f',
            b'X' => b'F',
            b'o' => b'7',
            _ => b'1',
        };
        out.fill(filler, missing);
    } else if flags & (MINUS | PRECISION) != MINUS {
        out.fill(b'0', missing);
    }
    let start = out.bytes.len();
    out.bytes.extend_from_slice(digits);
    if conversion == b'X' {
        out.bytes[start..].make_ascii_uppercase();
    }
    if flags & MINUS != 0 {
        out.fill(b' ', width);
    }
    Ok(())
}

/// `%f`: an Integer and a Rational keep every digit they have; anything else
/// is a Float.
fn fixed(
    out: &mut Output,
    value: &RubyValue,
    flags: u8,
    width: i32,
    precision: i32,
) -> Result<(), Signal> {
    let places = if flags & PRECISION != 0 {
        precision as usize
    } else {
        6
    };
    // The digits, the last `scaled` of them after the point.
    let (negative, digits, scaled) = match value {
        RubyValue::Int(n) => (*n < 0, n.unsigned_abs().to_string(), 0),
        RubyValue::BigInt(n) => (n.sign() == Sign::Minus, n.magnitude().to_string(), 0),
        RubyValue::Rational(r) => {
            let (num, den) = (r.num.magnitude(), r.den.magnitude());
            let ten = num_bigint::BigUint::from(10u32);
            let power =
                ten.pow(u32::try_from(places).map_err(|_| arg_error!("precision too big"))?);
            let scaled = (num * power + den / 2u32) / den;
            (r.num.sign() == Sign::Minus, scaled.to_string(), places)
        }
        other => return float(out, other, b'f', flags, width, precision),
    };
    let start = out.bytes.len();
    out.bytes.extend(sign(negative, flags));
    let number = out.bytes.len();
    let (whole, decimals) = digits.split_at(digits.len().saturating_sub(scaled));
    out.bytes.extend_from_slice(if whole.is_empty() {
        b"0"
    } else {
        whole.as_bytes()
    });
    if places > 0 {
        out.bytes.push(b'.');
        out.fill(b'0', places as i64 - decimals.len() as i64);
        out.bytes.extend_from_slice(decimals.as_bytes());
    }
    pad(out, start, number, flags, width);
    Ok(())
}

fn float(
    out: &mut Output,
    value: &RubyValue,
    conversion: u8,
    flags: u8,
    width: i32,
    precision: i32,
) -> Result<(), Signal> {
    let f = match value {
        RubyValue::Float(f) => *f,
        other => match crate::builtins::kernel::float_impl(std::slice::from_ref(other))? {
            RubyValue::Float(f) => f,
            _ => unreachable!("float_impl answers a Float"),
        },
    };
    let start = out.bytes.len();
    out.bytes
        .extend(sign(f.is_sign_negative() && !f.is_nan(), flags));
    if !f.is_finite() {
        out.bytes
            .extend_from_slice(if f.is_nan() { b"NaN" } else { b"Inf" });
        pad(out, start, start, flags & !ZERO, width);
        return Ok(());
    }
    match conversion {
        b'a' => out.bytes.extend_from_slice(b"0x"),
        b'A' => out.bytes.extend_from_slice(b"0X"),
        _ => {}
    }
    let number = out.bytes.len();
    let precision = (flags & PRECISION != 0).then_some(precision as usize);
    write_float(&mut out.bytes, f, conversion, precision, flags & SHARP != 0);
    pad(out, start, number, flags, width);
    Ok(())
}

/// Pads what was written since `start` to `width`; zeros go in at `number`,
/// after the sign and the prefix.
fn pad(out: &mut Output, start: usize, number: usize, flags: u8, width: i32) {
    let missing = i64::from(width) - (out.bytes.len() - start) as i64;
    if missing <= 0 {
        return;
    }
    if flags & MINUS != 0 {
        out.fill(b' ', missing);
    } else if flags & ZERO != 0 {
        out.insert(number, b'0', missing as usize);
    } else {
        out.insert(start, b' ', missing as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::str_value;

    fn format(template: &str, args: &[RubyValue]) -> String {
        let template = crate::string_new(template.to_string());
        let out = sprintf(&template, args, None).unwrap();
        out.lock().to_utf8_lossy().into_owned()
    }

    #[test]
    fn every_kind_of_directive() {
        let args = [
            RubyValue::Float(2.5),
            RubyValue::Int(255),
            RubyValue::Int(8),
            RubyValue::Int(5),
            RubyValue::Float(12345.678),
            RubyValue::Float(0.00001),
        ];
        assert_eq!(
            format("%05.1f|%x|%o|%b|%e|%g|%%", &args),
            "002.5|ff|10|101|1.234568e+04|1e-05|%"
        );
    }

    #[test]
    fn a_negative_radix_number_shows_its_twos_complement() {
        assert_eq!(format("%x", &[RubyValue::Int(-5)]), "..fb");
        assert_eq!(
            format("%o", &[RubyValue::Int(i64::MIN)]),
            "..7000000000000000000000"
        );
        assert_eq!(
            format("%x", &[RubyValue::Int(i64::MIN)]),
            "..f8000000000000000"
        );
        assert_eq!(format("%#010x", &[RubyValue::Int(-1)]), "0x..ffffff");
        assert_eq!(format("%+b", &[RubyValue::Int(-5)]), "-101");
    }

    #[test]
    fn widths_count_characters() {
        assert_eq!(
            format(
                "%4s|%-4s|%.1s",
                &[str_value("é"), str_value("é"), str_value("éa"),]
            ),
            "   é|é   |é"
        );
    }
}
