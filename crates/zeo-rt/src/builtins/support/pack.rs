//! `Array#pack` / `String#unpack` / `String#unpack1` (CRuby pack.c) -- the
//! template-directed byte (de)serializer.
//!
//! Both directions walk the template one directive at a time and act on it
//! before reading the next, as pack.c does. That order is observable: an
//! unknown directive at the end of a template raises only after the ones
//! before it have converted their arguments, and `unpack1` stops at the first
//! value without looking at the rest.
//!
//! The two directions disagree on purpose about what a missing count means for
//! `@`, and about what `*` stands for; both rules are pack.c's and are stated
//! where each count is resolved.

use std::sync::Arc;

use num_bigint::BigInt;

use crate::builtins::integer::int_value;
use crate::builtins::{
    arg_error, convert, no_memory_error, range_error, runtime_error, type_error,
};
use crate::collections::{RStr, string_from_bytes};
use crate::encoding::{ASCII_8BIT, EncodingId, US_ASCII, UTF_8};
use crate::{RubyValue, Signal};

// ---------------------------------------------------------------------------
// The template
// ---------------------------------------------------------------------------

/// The directives `!`/`_` and `<`/`>` may follow.
const SIZED_INTS: &[u8] = b"sSiIlLqQjJ";

struct Directive {
    kind: u8,
    count: Count,
    /// `!` or `_`: widens `l`/`L` to a native `long` (8 bytes here).
    native: bool,
    /// `>` is `Some(true)`, `<` is `Some(false)`.
    big_endian: Option<bool>,
    /// `x!` and `@!` pad to this alignment and take no count.
    align: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Count {
    Fixed(usize),
    Star,
    /// No count, with more template after the directive.
    Absent,
    /// No count, and the template ends here. `unpack` reads this as 1 even for
    /// `@`, whose absent count is otherwise 0.
    AbsentAtEnd,
}

struct Template {
    bytes: Vec<u8>,
    pos: usize,
    /// The String the bytes came from: its text goes into error messages, and
    /// user code reached through a conversion may have modified it.
    fmt: RStr,
    source: (*const u8, usize),
}

impl Template {
    fn new(fmt: &RStr) -> Result<Template, Signal> {
        let g = fmt.lock();
        if !g.encoding().ascii_compatible() {
            return Err(crate::dispatch::raise_error(
                "Encoding::CompatibilityError",
                format!("ASCII incompatible encoding: {}", g.encoding().name()),
            ));
        }
        Ok(Template {
            bytes: g.bytes().to_vec(),
            pos: 0,
            fmt: fmt.clone(),
            source: extent(g.bytes()),
        })
    }

    fn check_unmodified(&self) -> Result<(), Signal> {
        if extent(self.fmt.lock().bytes()) != self.source {
            return Err(runtime_error!("format string modified"));
        }
        Ok(())
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    /// The next directive, skipping blanks and `#` comments.
    fn next(&mut self) -> Result<Option<Directive>, Signal> {
        let kind = loop {
            let Some(c) = self.peek() else {
                return Ok(None);
            };
            self.pos += 1;
            match c {
                b' ' | b'\t'..=b'\r' => {}
                b'#' => {
                    let rest = &self.bytes[self.pos..];
                    self.pos += rest
                        .iter()
                        .position(|b| *b == b'\n')
                        .map_or(rest.len(), |i| i + 1);
                }
                _ => break c,
            }
        };
        if matches!(kind, b'x' | b'@') && self.peek() == Some(b'!') {
            self.pos += 1;
            return Ok(Some(Directive {
                kind,
                count: Count::Absent,
                native: false,
                big_endian: None,
                align: Some(self.alignment()?),
            }));
        }
        let (native, big_endian) = self.modifiers(kind)?;
        let count = match self.peek() {
            None => Count::AbsentAtEnd,
            Some(b'*') => {
                self.pos += 1;
                Count::Star
            }
            Some(b'0'..=b'9') => Count::Fixed(
                self.number()
                    .filter(|n| i64::try_from(*n).is_ok())
                    .ok_or_else(|| range_error!("pack length too big"))?,
            ),
            Some(_) => Count::Absent,
        };
        Ok(Some(Directive {
            kind,
            count,
            native,
            big_endian,
            align: None,
        }))
    }

    fn modifiers(&mut self, kind: u8) -> Result<(bool, Option<bool>), Signal> {
        let (mut native, mut big_endian) = (false, None);
        while let Some(c @ (b'_' | b'!' | b'<' | b'>')) = self.peek() {
            // pack.c looks the directive up with `strchr`, which also finds the
            // NUL that ends the list. So a NUL takes modifiers, and is refused
            // later as an unknown directive.
            if kind != 0 && !SIZED_INTS.contains(&kind) {
                return Err(arg_error!(
                    "'{}' allowed only after types sSiIlLqQjJ",
                    c as char
                ));
            }
            if matches!(c, b'_' | b'!') {
                native = true;
            } else if big_endian.replace(c == b'>').is_some() {
                return Err(range_error!("Can't use both '<' and '>'"));
            }
            self.pos += 1;
        }
        Ok((native, big_endian))
    }

    /// The decimal run at the cursor, `None` when it does not fit.
    fn number(&mut self) -> Option<usize> {
        let mut n = Some(0usize);
        while let Some(c @ b'0'..=b'9') = self.peek() {
            n = n
                .and_then(|n| n.checked_mul(10))
                .and_then(|n| n.checked_add(usize::from(c - b'0')));
            self.pos += 1;
        }
        n
    }

    /// What follows `x!`/`@!`: a byte count, or a directive standing for the
    /// alignment of the type it packs.
    fn alignment(&mut self) -> Result<usize, Signal> {
        match self.peek() {
            None => Err(arg_error!("missing alignment")),
            Some(b'0'..=b'9') => match self.number() {
                None | Some(0) => Err(range_error!("invalid alignment")),
                Some(n) if i64::try_from(n).is_err() => Err(range_error!("alignment too big")),
                Some(n) => Ok(n),
            },
            Some(kind) => {
                self.pos += 1;
                let (native, big_endian) = self.modifiers(kind)?;
                if big_endian.is_some() {
                    return Err(arg_error!("endian modifier is not allowed for alignment"));
                }
                match kind {
                    b'e' | b'f' | b'F' | b'g' => Ok(4),
                    b'd' | b'D' | b'E' | b'G' | b'p' | b'P' => Ok(8),
                    _ => int_layout(kind, native)
                        .map(|(size, ..)| size)
                        .ok_or_else(|| self.unknown("alignment", kind)),
                }
            }
        }
    }

    fn unknown(&self, mode: &str, kind: u8) -> Signal {
        let name = if matches!(kind, b' '..=b'~') {
            (kind as char).to_string()
        } else {
            format!("\\x{kind:02x}")
        };
        let text = crate::enc::quote_unprintable(&self.fmt.lock());
        arg_error!("unknown {mode} directive '{name}' in '{text}'")
    }
}

fn extent(bytes: &[u8]) -> (*const u8, usize) {
    (bytes.as_ptr(), bytes.len())
}

/// `(byte width, signed, big endian by default)` of an integer directive.
/// Every platform zeo supports is a little-endian LP64 one.
fn int_layout(kind: u8, native: bool) -> Option<(usize, bool, bool)> {
    Some(match kind {
        b'c' => (1, true, false),
        b'C' => (1, false, false),
        b's' => (2, true, false),
        b'S' | b'v' => (2, false, false),
        b'n' => (2, false, true),
        b'i' => (4, true, false),
        b'I' | b'V' => (4, false, false),
        b'N' => (4, false, true),
        b'l' => (if native { 8 } else { 4 }, true, false),
        b'L' => (if native { 8 } else { 4 }, false, false),
        b'q' | b'j' => (8, true, false),
        b'Q' | b'J' => (8, false, false),
        _ => return None,
    })
}

/// `(is a double, big endian)` of a float directive.
fn float_layout(kind: u8) -> Option<(bool, bool)> {
    Some(match kind {
        b'f' | b'F' | b'e' => (false, false),
        b'g' => (false, true),
        b'd' | b'D' | b'E' => (true, false),
        b'G' => (true, true),
        _ => return None,
    })
}

/// How far `pos` is short of the next multiple of `align` counted from `base`.
/// `pos` can sit before `base`, when `X` or `@` moved back over it.
fn align_pad(pos: usize, base: usize, align: usize) -> usize {
    let rem = (pos as i64 - base as i64).rem_euclid(align as i64) as usize;
    if rem == 0 { 0 } else { align - rem }
}

// ---------------------------------------------------------------------------
// pack
// ---------------------------------------------------------------------------

/// `p`/`P` write a machine pointer, so the packed string has to keep the
/// strings it points AT alive and reachable -- CRuby hangs them off the result
/// in a hidden ivar (`str_associate`) and `unpack` reads them back. This is
/// that list; absent when the template has no `p`/`P` at all, which is what
/// makes "no associated pointer" reachable.
const ASSOCIATED: &str = "__pack_associated__";

/// The token `p`/`P` writes for one string. CRuby writes `RSTRING_PTR` and
/// matches on it; zeo writes the string's own identity, which is stable where
/// a buffer address is not and compares exactly the same way.
fn pack_token(v: &RubyValue) -> u64 {
    match v {
        RubyValue::Str(s) => Arc::as_ptr(s) as u64,
        _ => 0,
    }
}

fn associate(v: &RubyValue, list: Vec<RubyValue>) {
    crate::value::value_ivars::set(v, ASSOCIATED, RubyValue::Array(crate::array_new(list)));
}

/// The bytes being built. With `buffer:` they land after `kept` bytes of the
/// caller's string, which is left alone until the end: a program appending
/// packets to one long buffer must not pay for its whole length each time.
/// `X` and `@` can still back up into it, which lowers `kept`.
struct Output {
    kept: usize,
    tail: Vec<u8>,
}

impl Output {
    fn len(&self) -> usize {
        self.kept + self.tail.len()
    }

    fn fill(&mut self, byte: u8, n: usize) -> Result<(), Signal> {
        if n > isize::MAX as usize - self.len() {
            return Err(arg_error!("argument too big"));
        }
        self.tail
            .try_reserve(n)
            .map_err(|_| no_memory_error!("failed to allocate memory"))?;
        self.tail.resize(self.tail.len() + n, byte);
        Ok(())
    }

    fn back_up(&mut self, n: usize) -> Result<(), Signal> {
        if n > self.len() {
            return Err(arg_error!("X outside of string"));
        }
        let from_tail = n.min(self.tail.len());
        self.tail.truncate(self.tail.len() - from_tail);
        self.kept -= n - from_tail;
        Ok(())
    }
}

/// The arguments, handed out in order.
struct Items<'a> {
    elems: &'a [RubyValue],
    next: usize,
    /// The `buffer:` string, which may not also be an argument.
    buffer: Option<&'a RStr>,
}

impl Items<'_> {
    fn take(&mut self) -> Result<&RubyValue, Signal> {
        let v = self
            .elems
            .get(self.next)
            .ok_or_else(|| arg_error!("too few arguments"))?;
        self.next += 1;
        Ok(v)
    }

    fn string(&self, v: &RubyValue) -> Result<RStr, Signal> {
        let s = convert::to_rstr(v)?;
        self.not_buffer(&s)?;
        Ok(s)
    }

    fn not_buffer(&self, s: &RStr) -> Result<(), Signal> {
        if self.buffer.is_some_and(|b| Arc::ptr_eq(b, s)) {
            return Err(arg_error!("cannot pack buffer object into itself"));
        }
        Ok(())
    }
}

/// `Array#pack(fmt, buffer: nil)`.
pub fn pack(
    elems: &[RubyValue],
    fmt: &RStr,
    buffer: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let mut template = Template::new(fmt)?;
    let buffer = match buffer {
        None | Some(RubyValue::Nil) => None,
        Some(v) => match v {
            RubyValue::Str(s) => {
                crate::builtins::check_frozen(v)?;
                Some(s)
            }
            other => {
                return Err(type_error!(
                    "buffer must be String, not {}",
                    crate::builtins::class_name_of(other)
                ));
            }
        },
    };
    let mut out = Output {
        kept: buffer.map_or(0, |b| b.lock().bytesize()),
        tail: Vec::new(),
    };
    let mut items = Items {
        elems,
        next: 0,
        buffer,
    };
    let mut associates: Option<Vec<RubyValue>> = None;
    let packed = pack_directives(&mut template, &mut items, &mut out, &mut associates);
    let Some(buffer) = buffer else {
        let result = RubyValue::Str(string_from_bytes(out.tail, packed?.unwrap_or(ASCII_8BIT)));
        if let Some(list) = associates {
            associate(&result, list);
        }
        return Ok(result);
    };
    // Whatever was packed before an error is in the buffer when it surfaces.
    {
        let mut g = buffer.lock();
        if out.kept < g.bytesize() {
            let enc = g.encoding();
            let kept = g.bytes()[..out.kept].to_vec();
            g.replace_bytes(kept, enc);
        }
        g.push_bytes(&out.tail);
        if let Ok(Some(enc)) = &packed {
            g.set_encoding(*enc);
        }
    }
    packed?;
    let result = RubyValue::Str(buffer.clone());
    if let Some(list) = associates {
        associate(&result, list);
    }
    Ok(result)
}

/// Runs the template, and answers the encoding it settles on. That is a ladder
/// a template only moves down: US-ASCII to start with, which `m`, `M` and `u`
/// leave alone and `U` turns into UTF-8, and then `None` -- plain bytes, in
/// whatever encoding the string already has -- after any other directive.
fn pack_directives(
    template: &mut Template,
    items: &mut Items<'_>,
    out: &mut Output,
    associates: &mut Option<Vec<RubyValue>>,
) -> Result<Option<EncodingId>, Signal> {
    let base = out.kept;
    let mut enc = Some(US_ASCII);
    loop {
        template.check_unmodified()?;
        let Some(d) = template.next()? else {
            return Ok(enc);
        };
        if let Some(align) = d.align {
            let from = if d.kind == b'@' { 0 } else { base };
            out.fill(0, align_pad(out.len(), from, align))?;
            continue;
        }
        match d.kind {
            b'U' if enc == Some(US_ASCII) => enc = Some(UTF_8),
            b'U' | b'm' | b'M' | b'u' => {}
            _ => enc = None,
        }
        // `*` is every remaining argument, except where the count is not a
        // number of arguments.
        let count = match d.count {
            Count::Fixed(n) => n,
            Count::Absent | Count::AbsentAtEnd => 1,
            Count::Star => match d.kind {
                b'@' | b'X' | b'x' | b'u' => 0,
                b'P' | b'M' | b'm' => 1,
                _ => items.elems.len() - items.next,
            },
        };
        if let Some((size, _, big)) = int_layout(d.kind, d.native) {
            let big = d.big_endian.unwrap_or(big);
            out.tail
                .reserve(size * count.min(items.elems.len() - items.next));
            let push = match size {
                1 => push_run::<1>,
                2 => push_run::<2>,
                4 => push_run::<4>,
                _ => push_run::<8>,
            };
            push(&mut out.tail, items, count, big)?;
            continue;
        }
        if let Some((double, big)) = float_layout(d.kind) {
            for _ in 0..count {
                let f = to_float(items.take()?)?;
                if double {
                    push_bits(&mut out.tail, f.to_bits(), 8, big);
                } else {
                    push_bits(&mut out.tail, u64::from(to_f32(f).to_bits()), 4, big);
                }
            }
            continue;
        }
        match d.kind {
            b'a' | b'A' | b'Z' | b'b' | b'B' | b'h' | b'H' => {
                let v = items.take()?.clone();
                let s = match v {
                    RubyValue::Nil => None,
                    v => Some(items.string(&v)?),
                };
                let g = s.as_ref().map(|s| s.lock());
                let bytes = g.as_ref().map_or(&[][..], |g| g.bytes());
                let star = d.count == Count::Star;
                let len = if star { bytes.len() } else { count };
                match d.kind {
                    b'b' | b'B' => pack_bits(out, bytes, d.kind == b'B', len)?,
                    b'h' | b'H' => pack_hex(out, bytes, d.kind == b'H', len)?,
                    _ => {
                        let have = len.min(bytes.len());
                        out.tail.extend_from_slice(&bytes[..have]);
                        let pad = if d.kind == b'A' { b' ' } else { 0 };
                        out.fill(pad, len - have + usize::from(star && d.kind == b'Z'))?;
                    }
                }
            }
            b'x' => out.fill(0, count)?,
            b'X' => out.back_up(count)?,
            b'@' => {
                let len = out.len();
                if count >= len {
                    out.fill(0, count - len)?;
                } else {
                    out.back_up(len - count)?;
                }
            }
            b'%' => return Err(arg_error!("% is not supported")),
            b'U' => {
                for _ in 0..count {
                    let code = convert::to_index(&convert::to_int(items.take()?)?)?;
                    push_utf8(&mut out.tail, code)?;
                }
            }
            b'r' | b'R' => {
                for _ in 0..count {
                    let v = convert::to_int(items.take()?)?;
                    if d.kind == b'R' && is_negative(&v) {
                        return Err(arg_error!("can't encode negative numbers in ULEB128"));
                    }
                    push_leb128(&mut out.tail, &v, d.kind == b'r');
                }
            }
            b'w' => {
                for _ in 0..count {
                    let v = convert::to_int(items.take()?)?;
                    if is_negative(&v) {
                        return Err(arg_error!("can't compress negative numbers"));
                    }
                    let start = out.tail.len();
                    push_leb128(&mut out.tail, &v, false);
                    // BER is the same groups with the most significant first,
                    // so the continuation bits move with their positions.
                    let groups = &mut out.tail[start..];
                    groups.reverse();
                    let last = groups.len() - 1;
                    for (i, g) in groups.iter_mut().enumerate() {
                        *g = (*g & 0x7f) | if i < last { 0x80 } else { 0 };
                    }
                }
            }
            b'm' | b'u' => {
                let v = items.take()?.clone();
                let s = items.string(&v)?;
                let g = s.lock();
                // The count is the input bytes per line, in whole groups of
                // three. `m0` is RFC 4648: one run and no newline.
                let line = match count {
                    0 if d.kind == b'm' => {
                        base64_encode(&mut out.tail, g.bytes());
                        continue;
                    }
                    0..=2 => 45,
                    64.. if d.kind == b'u' => 63,
                    n => n / 3 * 3,
                };
                for chunk in g.bytes().chunks(line) {
                    if d.kind == b'm' {
                        base64_encode(&mut out.tail, chunk);
                        out.tail.push(b'\n');
                    } else {
                        uu_encode_line(&mut out.tail, chunk);
                    }
                }
            }
            b'M' => {
                let s = to_s(items.take()?)?;
                items.not_buffer(&s)?;
                let g = s.lock();
                qpencode(
                    &mut out.tail,
                    g.bytes(),
                    if count <= 1 { 72 } else { count },
                );
            }
            b'p' | b'P' => {
                let mut n = count;
                if d.kind == b'P' {
                    // The count is a width the string must have, and exactly
                    // one pointer is written.
                    let v = items.take()?.clone();
                    items.next -= 1;
                    if !v.is_nil() {
                        let have = items.string(&v)?.lock().bytesize();
                        if have < count {
                            return Err(arg_error!("too short buffer for P({have} for {count})"));
                        }
                    }
                    n = 1;
                }
                for _ in 0..n {
                    let v = match items.take()?.clone() {
                        RubyValue::Nil => RubyValue::Nil,
                        v => RubyValue::Str(items.string(&v)?),
                    };
                    push_bits(&mut out.tail, pack_token(&v), 8, false);
                    let list = associates.get_or_insert_default();
                    if !v.is_nil() {
                        list.push(v);
                    }
                }
            }
            other => return Err(template.unknown("pack", other)),
        }
    }
}

/// `rb_obj_as_string`, keeping the bytes `to_s` answered with.
pub(super) fn to_s(v: &RubyValue) -> Result<RStr, Signal> {
    if let RubyValue::Str(s) = v {
        return Ok(s.clone());
    }
    let answer = match crate::dispatch::send_value(v, crate::Symbol::intern("to_s"), &[], None)? {
        RubyValue::Object(o) => o.builtin_payload(),
        plain => Some(plain),
    };
    match answer {
        Some(RubyValue::Str(s)) => Ok(s),
        _ => Ok(crate::string_new(crate::value::value_object_repr(v))),
    }
}

/// The low 64 bits of an argument as a two's-complement Integer. The value is
/// an exact Integer first, so one too wide for the directive wraps.
fn low_bits(v: &RubyValue) -> Result<u64, Signal> {
    Ok(match v {
        RubyValue::Int(n) => *n as u64,
        RubyValue::BigInt(b) => low_u64(b),
        RubyValue::Float(f) => return low_bits(&crate::builtins::float::float_to_integer(*f)?),
        other => match convert::to_int(other)? {
            RubyValue::Int(n) => n as u64,
            RubyValue::BigInt(b) => low_u64(&b),
            _ => unreachable!("to_int post-checks its answer"),
        },
    })
}

fn low_u64(b: &BigInt) -> u64 {
    let low = b.iter_u64_digits().next().unwrap_or(0);
    if b.sign() == num_bigint::Sign::Minus {
        low.wrapping_neg()
    } else {
        low
    }
}

fn is_negative(v: &RubyValue) -> bool {
    match v {
        RubyValue::Int(n) => *n < 0,
        RubyValue::BigInt(b) => b.sign() == num_bigint::Sign::Minus,
        _ => false,
    }
}

/// `rb_to_float`: a Numeric converts, through its own `to_f` when it is not a
/// built-in one. Nothing else does, even if it answers `to_f`.
fn to_float(v: &RubyValue) -> Result<f64, Signal> {
    match v {
        RubyValue::Float(f) => Ok(*f),
        RubyValue::Int(_) | RubyValue::BigInt(_) | RubyValue::Rational(_) => {
            Ok(crate::builtins::numeric::num_to_f64_unchecked(v))
        }
        v if crate::dispatch::is_a(v.class_id(), zeo_abi::NUMERIC_CLASS) => {
            match convert::convert(v, "Float", "to_f")? {
                RubyValue::Float(f) => Ok(f),
                _ => unreachable!("convert post-checks its answer"),
            }
        }
        other => Err(type_error!(
            "can't convert {} into Float",
            crate::builtins::convert_name_of(other)
        )),
    }
}

/// `VALUE_to_float`: every NaN packs as the one quiet NaN, and a double past
/// the single range is an infinity even where rounding would have saved it.
fn to_f32(d: f64) -> f32 {
    if d.is_nan() {
        f32::NAN
    } else if d < -f64::from(f32::MAX) {
        f32::NEG_INFINITY
    } else if d <= f64::from(f32::MAX) {
        d as f32
    } else {
        f32::INFINITY
    }
}

/// `count` Integers of `SIZE` bytes, the size fixed while compiling because a
/// long run is several times quicker for it.
fn push_run<const SIZE: usize>(
    out: &mut Vec<u8>,
    items: &mut Items<'_>,
    count: usize,
    big: bool,
) -> Result<(), Signal> {
    for _ in 0..count {
        let bits = match items.take()? {
            RubyValue::Int(n) => *n as u64,
            v => low_bits(v)?,
        };
        push_bits(out, bits, SIZE, big);
    }
    Ok(())
}

#[inline(always)]
fn push_bits(out: &mut Vec<u8>, bits: u64, size: usize, big: bool) {
    if big {
        out.extend_from_slice(&bits.to_be_bytes()[8 - size..]);
    } else {
        out.extend_from_slice(&bits.to_le_bytes()[..size]);
    }
}

/// `rb_uv_to_utf8`: UTF-8 as first defined, up to six bytes and 31 bits, with
/// surrogates written like any other number.
fn push_utf8(out: &mut Vec<u8>, code: i64) -> Result<(), Signal> {
    let Ok(uv @ 0..=0x7fff_ffff) = u32::try_from(code) else {
        return Err(range_error!("pack(U): value out of range"));
    };
    let (extra, lead) = match uv {
        0..=0x7f => (0, 0),
        0x80..=0x7ff => (1, 0xc0),
        0x800..=0xffff => (2, 0xe0),
        0x1_0000..=0x1f_ffff => (3, 0xf0),
        0x20_0000..=0x3ff_ffff => (4, 0xf8),
        _ => (5, 0xfc),
    };
    out.push(lead | (uv >> (6 * extra)) as u8);
    for i in (0..extra).rev() {
        out.push(0x80 | ((uv >> (6 * i)) & 0x3f) as u8);
    }
    Ok(())
}

/// LEB128: 7-bit groups, least significant first, with the high bit set on all
/// but the last. The width is that of the MAGNITUDE, plus a sign group when
/// the magnitude fills its top one -- so -64 takes two bytes where the
/// shortest encoding is one, as pack.c has it.
fn push_leb128(out: &mut Vec<u8>, v: &RubyValue, signed: bool) {
    let (bits, small) = match v {
        RubyValue::Int(n) => (64 - n.unsigned_abs().leading_zeros() as usize, Some(*n)),
        RubyValue::BigInt(b) => (b.bits() as usize, None),
        _ => unreachable!("to_int post-checks its answer"),
    };
    let groups =
        bits.div_ceil(7).max(1) + usize::from(signed && bits > 0 && bits.is_multiple_of(7));
    if let Some(n) = small {
        for i in 0..groups {
            let group = (n >> (7 * i).min(63)) as u8 & 0x7f;
            out.push(group | if i + 1 < groups { 0x80 } else { 0 });
        }
        return;
    }
    let RubyValue::BigInt(b) = v else {
        unreachable!("the small case returned")
    };
    let wide = b.to_signed_bytes_le();
    let ext = if b.sign() == num_bigint::Sign::Minus {
        0xff
    } else {
        0
    };
    let byte = |i: usize| u16::from(wide.get(i).copied().unwrap_or(ext));
    for i in 0..groups {
        let (at, shift) = (7 * i / 8, 7 * i % 8);
        let group = ((byte(at) | byte(at + 1) << 8) >> shift) as u8 & 0x7f;
        out.push(group | if i + 1 < groups { 0x80 } else { 0 });
    }
}

/// `b`/`B`: the low bit of each character. A count past the end adds half a
/// zero byte per missing character, which is pack.c's arithmetic and not a
/// byte per eight.
fn pack_bits(out: &mut Output, s: &[u8], high_first: bool, len: usize) -> Result<(), Signal> {
    let have = len.min(s.len());
    for chunk in s[..have].chunks(8) {
        let mut byte = 0u8;
        for (i, c) in chunk.iter().enumerate() {
            byte |= (c & 1) << if high_first { 7 - i } else { i };
        }
        out.tail.push(byte);
    }
    if len > have {
        out.fill(0, (len - have).div_ceil(2))?;
    }
    Ok(())
}

/// `h`/`H`: one nibble per character. A letter past `f` still counts, by
/// pack.c's arithmetic on its low four bits.
fn pack_hex(out: &mut Output, s: &[u8], high_first: bool, len: usize) -> Result<(), Signal> {
    let nibble = |c: u8| {
        if c.is_ascii_alphabetic() {
            (c & 15).wrapping_add(9) & 15
        } else {
            c & 15
        }
    };
    let have = len.min(s.len());
    for pair in s[..have].chunks(2) {
        let (a, b) = (nibble(pair[0]), pair.get(1).map_or(0, |c| nibble(*c)));
        out.tail
            .push(if high_first { a << 4 | b } else { b << 4 | a });
    }
    out.fill(0, len.div_ceil(2) - have.div_ceil(2))
}

// ---------------------------------------------------------------------------
// unpack
// ---------------------------------------------------------------------------

/// Where unpacked values go.
pub enum Mode {
    /// `unpack`: an Array of them all.
    Array,
    /// `unpack { |v| }`: each one is yielded, and the answer is nil.
    Block(crate::RProc),
    /// `unpack1`: the first one, and nothing after it is even parsed.
    First,
}

/// `Ok` to go on, `Err(None)` when `unpack1` has its answer.
type Step = Result<(), Option<Signal>>;

struct Sink<'a> {
    mode: Mode,
    values: Vec<RubyValue>,
    source: &'a RStr,
    extent: (*const u8, usize),
}

impl Sink<'_> {
    fn push(&mut self, template: &Template, v: RubyValue) -> Step {
        match &self.mode {
            Mode::Array => self.values.push(v),
            Mode::First => {
                self.values.push(v);
                return Err(None);
            }
            Mode::Block(p) => {
                p.call(&[v])?;
                if extent(self.source.lock().bytes()) != self.extent {
                    return Err(runtime_error!("string modified").into());
                }
                template.check_unmodified()?;
            }
        }
        Ok(())
    }

    /// The nils `unpack` answers for values the string was too short for.
    /// Neither `unpack1` nor the block form reports them.
    fn missing(&mut self, n: usize) -> Step {
        if matches!(self.mode, Mode::Array) {
            self.values
                .try_reserve(n)
                .map_err(|_| no_memory_error!("failed to allocate memory"))?;
            self.values.resize(self.values.len() + n, RubyValue::Nil);
        }
        Ok(())
    }
}

/// `String#unpack(fmt, offset: 0)` and `String#unpack1`.
pub fn unpack(
    recv: &RubyValue,
    source: &RStr,
    fmt: &RStr,
    offset: Option<&RubyValue>,
    mode: Mode,
) -> Result<RubyValue, Signal> {
    let offset = match offset {
        None => 0,
        Some(RubyValue::Nil) => {
            return Err(crate::builtins::no_implicit(&RubyValue::Nil, "Integer"));
        }
        Some(v) => convert::to_index(v)?,
    };
    let mut template = Template::new(fmt)?;
    let first = matches!(mode, Mode::First);
    let block = matches!(mode, Mode::Block(_));
    // A block can lock the string, and so can looking up a `p` pointer or
    // quoting a template that IS the string. Only those need a copy;
    // everything else reads it in place, so walking a large string with
    // `unpack1(..., offset:)` stays cheap.
    let copied = block
        || Arc::ptr_eq(source, fmt)
        || template.bytes.iter().any(|c| matches!(c, b'p' | b'P'));
    let guard = source.lock();
    let mut sink = Sink {
        mode,
        values: Vec::new(),
        source,
        extent: extent(guard.bytes()),
    };
    let done = if copied {
        let bytes = guard.bytes().to_vec();
        drop(guard);
        unpack_directives(recv, &bytes, offset, &mut template, &mut sink)
    } else {
        unpack_directives(recv, guard.bytes(), offset, &mut template, &mut sink)
    };
    if let Err(Some(e)) = done {
        return Err(e);
    }
    Ok(if first {
        sink.values.pop().unwrap_or(RubyValue::Nil)
    } else if block {
        RubyValue::Nil
    } else {
        RubyValue::Array(crate::array_new(sink.values))
    })
}

fn unpack_directives(
    recv: &RubyValue,
    bytes: &[u8],
    offset: i64,
    template: &mut Template,
    sink: &mut Sink<'_>,
) -> Step {
    let end = bytes.len();
    let start = if offset < 0 {
        offset + end as i64
    } else {
        offset
    };
    let start = usize::try_from(start)
        .ok()
        .filter(|s| *s <= end)
        .ok_or_else(|| arg_error!("offset outside of string"))?;
    let mut pos = start;
    let binary = |b: Vec<u8>| RubyValue::Str(string_from_bytes(b, ASCII_8BIT));
    while let Some(d) = template.next()? {
        let left = end - pos;
        if let Some(align) = d.align {
            let from = if d.kind == b'@' { 0 } else { start };
            let pad = align_pad(pos, from, align);
            if pad > left {
                return Err(arg_error!("{} outside of string", d.kind as char).into());
            }
            pos += pad;
            continue;
        }
        // `*` is every remaining byte, which each directive then cuts down to
        // the values that many bytes can hold.
        let star = d.count == Count::Star;
        let count = match d.count {
            Count::Fixed(n) => n,
            Count::Star => left,
            Count::AbsentAtEnd => 1,
            Count::Absent => usize::from(d.kind != b'@'),
        };
        if let Some((size, signed, big)) = int_layout(d.kind, d.native) {
            let big = d.big_endian.unwrap_or(big);
            let n = count.min(left / size);
            let run = &bytes[pos..pos + n * size];
            if matches!(sink.mode, Mode::Array) {
                // A size known while compiling makes a long run several times
                // quicker to read.
                match size {
                    1 => read_run::<1>(&mut sink.values, run, big, signed),
                    2 => read_run::<2>(&mut sink.values, run, big, signed),
                    4 => read_run::<4>(&mut sink.values, run, big, signed),
                    _ => read_run::<8>(&mut sink.values, run, big, signed),
                }
            } else {
                for bytes in run.chunks_exact(size) {
                    sink.push(template, read_int(bytes, big, signed))?;
                }
            }
            pos += run.len();
            if !star {
                sink.missing(count - n)?;
            }
            continue;
        }
        if let Some((double, big)) = float_layout(d.kind) {
            let size = if double { 8 } else { 4 };
            let n = count.min(left / size);
            for _ in 0..n {
                let bits = read_bits(&bytes[pos..pos + size], big);
                let f = if double {
                    f64::from_bits(bits)
                } else {
                    f64::from(f32::from_bits(bits as u32))
                };
                sink.push(template, RubyValue::Float(f))?;
                pos += size;
            }
            if !star {
                sink.missing(count - n)?;
            }
            continue;
        }
        match d.kind {
            b'%' => return Err(arg_error!("% is not supported").into()),
            b'a' | b'A' | b'Z' => {
                let len = count.min(left);
                let field = &bytes[pos..pos + len];
                let (keep, used) = match d.kind {
                    b'a' => (len, len),
                    b'A' => (
                        field
                            .iter()
                            .rposition(|b| !matches!(b, b' ' | 0))
                            .map_or(0, |i| i + 1),
                        len,
                    ),
                    // `Z*` stops after the first NUL; a width is consumed whole.
                    _ => match field.iter().position(|b| *b == 0) {
                        Some(nul) => (nul, if star { nul + 1 } else { len }),
                        None => (len, len),
                    },
                };
                sink.push(template, binary(field[..keep].to_vec()))?;
                pos += used;
            }
            b'b' | b'B' | b'h' | b'H' => {
                let (per_byte, width) = if matches!(d.kind, b'b' | b'B') {
                    (8, 1)
                } else {
                    (2, 4)
                };
                let high_first = d.kind.is_ascii_uppercase();
                let len = if star {
                    left * per_byte
                } else {
                    count.min(left * per_byte)
                };
                let mut digits = Vec::with_capacity(len);
                for i in 0..len {
                    let at = i % per_byte;
                    let at = if high_first { per_byte - 1 - at } else { at };
                    let digit = bytes[pos + i / per_byte] >> (at * width) & ((1 << width) - 1);
                    digits.push(b"0123456789abcdef"[usize::from(digit)]);
                }
                sink.push(
                    template,
                    RubyValue::Str(string_from_bytes(digits, US_ASCII)),
                )?;
                pos += len.div_ceil(per_byte);
            }
            b'U' => {
                for _ in 0..count.min(left) {
                    if pos >= end {
                        break;
                    }
                    let (uv, used) = read_utf8(&bytes[pos..])?;
                    pos += used;
                    sink.push(template, RubyValue::Int(i64::from(uv)))?;
                }
            }
            b'u' => {
                let v = binary(uu_decode(bytes, &mut pos));
                sink.push(template, v)?;
            }
            b'm' => {
                let v = binary(if count == 0 {
                    base64_decode_strict(bytes, &mut pos)?
                } else {
                    base64_decode(bytes, &mut pos)
                });
                sink.push(template, v)?;
            }
            b'M' => {
                let v = binary(qpdecode(bytes, &mut pos));
                sink.push(template, v)?;
            }
            // Offsets count from the start of the string, not from `offset:`.
            b'@' => {
                if count > end {
                    return Err(arg_error!("@ outside of string").into());
                }
                pos = count;
            }
            b'X' => {
                if count > pos {
                    return Err(arg_error!("X outside of string").into());
                }
                pos -= count;
            }
            b'x' => {
                if count > left {
                    return Err(arg_error!("x outside of string").into());
                }
                pos += count;
            }
            b'^' => sink.push(template, RubyValue::Int(pos as i64))?,
            // A pointer resolves back to the STRING OBJECT it was taken from,
            // found in the source string's association list -- so `p`'s answer
            // keeps that string's own encoding, and a pointer no list explains
            // is an error rather than junk.
            b'p' | b'P' => {
                let n = if d.kind == b'P' { 1 } else { count };
                for _ in 0..n.min(left / 8) {
                    let token = read_bits(&bytes[pos..pos + 8], false);
                    pos += 8;
                    let mut v = RubyValue::Nil;
                    if token != 0 {
                        let list = match crate::value::value_ivars::get(recv, ASSOCIATED) {
                            Some(RubyValue::Array(a)) => a.lock().to_vec(),
                            _ => return Err(arg_error!("no associated pointer").into()),
                        };
                        v = list
                            .iter()
                            .find(|v| pack_token(v) == token)
                            .cloned()
                            .ok_or_else(|| arg_error!("non associated pointer"))?;
                        // `P` with a width shorter than the string answers a
                        // fresh prefix rather than the string itself.
                        if d.kind == b'P'
                            && let RubyValue::Str(s) = &v
                        {
                            let prefix = {
                                let g = s.lock();
                                (count < g.bytesize()).then(|| g.bytes()[..count].to_vec())
                            };
                            if let Some(prefix) = prefix {
                                v = binary(prefix);
                                associate(&v, list);
                            }
                        }
                    }
                    sink.push(template, v)?;
                }
            }
            b'r' | b'R' | b'w' => {
                let mut wanted = count;
                while wanted > 0 {
                    let Some(len) = bytes[pos..].iter().position(|b| b & 0x80 == 0) else {
                        break;
                    };
                    let groups = &bytes[pos..=pos + len];
                    let v = match d.kind {
                        b'w' => read_groups(groups.iter(), false),
                        _ => read_groups(groups.iter().rev(), d.kind == b'r'),
                    };
                    pos += len + 1;
                    wanted -= 1;
                    sink.push(template, v)?;
                }
                // An unterminated value uses up the rest of the string.
                if wanted > 0 {
                    pos = end;
                }
                // Unlike the fixed-width directives, `r` and `R` report a
                // missing value to `unpack1` and to a block too.
                if d.kind != b'w' && !star {
                    for _ in 0..wanted {
                        sink.push(template, RubyValue::Nil)?;
                    }
                }
            }
            other => return Err(template.unknown("unpack", other).into()),
        }
    }
    Ok(())
}

fn read_run<const SIZE: usize>(values: &mut Vec<RubyValue>, run: &[u8], big: bool, signed: bool) {
    let (numbers, _) = run.as_chunks::<SIZE>();
    values.extend(numbers.iter().map(|n| read_int(n, big, signed)));
}

/// Up to eight bytes as an unsigned number.
#[inline(always)]
fn read_bits(bytes: &[u8], big: bool) -> u64 {
    let mut buf = [0u8; 8];
    if big {
        buf[8 - bytes.len()..].copy_from_slice(bytes);
        u64::from_be_bytes(buf)
    } else {
        buf[..bytes.len()].copy_from_slice(bytes);
        u64::from_le_bytes(buf)
    }
}

#[inline(always)]
fn read_int(bytes: &[u8], big: bool, signed: bool) -> RubyValue {
    let bits = read_bits(bytes, big);
    if signed {
        let unused = 64 - 8 * bytes.len();
        RubyValue::Int((bits << unused) as i64 >> unused)
    } else {
        i64::try_from(bits).map_or_else(|_| int_value(BigInt::from(bits)), RubyValue::Int)
    }
}

/// 7-bit groups, most significant first, as an Integer of any size.
fn read_groups<'a>(groups: impl ExactSizeIterator<Item = &'a u8>, signed: bool) -> RubyValue {
    let width = 7 * groups.len();
    if width < 64 {
        let bits = groups.fold(0u64, |n, g| n << 7 | u64::from(g & 0x7f));
        let unused = 64 - width;
        return RubyValue::Int(if signed {
            (bits << unused) as i64 >> unused
        } else {
            bits as i64
        });
    }
    let groups: Vec<u8> = groups.map(|g| g & 0x7f).collect();
    let mut n = BigInt::from_radix_be(num_bigint::Sign::Plus, &groups, 128)
        .expect("seven-bit groups are base-128 digits");
    if signed && groups[0] & 0x40 != 0 {
        n -= BigInt::from(1) << width;
    }
    int_value(n)
}

/// `utf8_to_uv`: one character of UTF-8 as first defined, up to six bytes.
fn read_utf8(bytes: &[u8]) -> Result<(u32, usize), Signal> {
    let malformed = || arg_error!("malformed UTF-8 character");
    let lead = bytes[0];
    let len = match lead.leading_ones() as usize {
        0 => return Ok((u32::from(lead), 1)),
        n @ 2..=6 => n,
        _ => return Err(malformed()),
    };
    if len > bytes.len() {
        return Err(arg_error!(
            "malformed UTF-8 character (expected {len} bytes, given {} bytes)",
            bytes.len()
        ));
    }
    let mut uv = u32::from(lead) & (0x7f >> len);
    for b in &bytes[1..len] {
        if b & 0xc0 != 0x80 {
            return Err(malformed());
        }
        uv = uv << 6 | u32::from(b & 0x3f);
    }
    // The least value each length may carry.
    if uv < [0x80, 0x800, 0x1_0000, 0x20_0000, 0x400_0000][len - 2] {
        return Err(arg_error!("redundant UTF-8 sequence"));
    }
    Ok((uv, len))
}

// ---------------------------------------------------------------------------
// Base64 (`m`)
// ---------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The sextet each byte stands for, or `NOT_B64`.
const B64_VALUES: [u8; 256] = {
    let mut table = [NOT_B64; 256];
    let mut i = 0;
    while i < 64 {
        table[B64[i] as usize] = i as u8;
        i += 1;
    }
    table
};
const NOT_B64: u8 = 0xff;

/// One unbroken run, `=`-padding a short final group.
fn base64_encode(out: &mut Vec<u8>, data: &[u8]) {
    out.reserve(data.len().div_ceil(3) * 4 + 1);
    for chunk in data.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = byte(0) << 16 | byte(1) << 8 | byte(2);
        let sextet = |shift: u32| B64[(n >> shift) as usize & 63];
        out.extend_from_slice(&[
            sextet(18),
            sextet(12),
            if chunk.len() > 1 { sextet(6) } else { b'=' },
            if chunk.len() > 2 { sextet(0) } else { b'=' },
        ]);
    }
}

/// `m`: anything outside the alphabet is skipped, and an `=` after the second
/// character of a group ends the text -- which leaves the cursor on it.
fn base64_decode(bytes: &[u8], pos: &mut usize) -> Vec<u8> {
    let mut out = Vec::with_capacity((bytes.len() - *pos) / 4 * 3 + 3);
    let mut group = [0u8; 4];
    let mut have = 0;
    while let Some(&c) = bytes.get(*pos) {
        let v = B64_VALUES[usize::from(c)];
        if v == NOT_B64 {
            if c == b'=' && have >= 2 {
                break;
            }
            *pos += 1;
            continue;
        }
        *pos += 1;
        group[have] = v;
        have += 1;
        if have == 4 {
            push_base64_group(&mut out, group, 3);
            have = 0;
        }
    }
    if have >= 2 {
        push_base64_group(&mut out, group, have - 1);
    }
    out
}

/// `m0`: RFC 4648, with nothing but the alphabet, whole groups, and padding
/// whose spare bits are zero.
fn base64_decode_strict(bytes: &[u8], pos: &mut usize) -> Result<Vec<u8>, Signal> {
    let invalid = || arg_error!("invalid base64");
    let text = &bytes[*pos..];
    if !text.len().is_multiple_of(4) {
        return Err(invalid());
    }
    let padding = text
        .iter()
        .rev()
        .take(2)
        .take_while(|c| **c == b'=')
        .count();
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let digits = &text[..text.len() - padding];
    for chunk in digits.chunks(4) {
        let mut group = [0u8; 4];
        for (slot, c) in group.iter_mut().zip(chunk) {
            *slot = B64_VALUES[usize::from(*c)];
            if *slot == NOT_B64 {
                return Err(invalid());
            }
        }
        let spare = match chunk.len() {
            2 => group[1] & 0xf,
            3 => group[2] & 0x3,
            _ => 0,
        };
        if spare != 0 {
            return Err(invalid());
        }
        push_base64_group(&mut out, group, chunk.len() - 1);
    }
    // pack.c leaves the cursor on the padding.
    *pos += digits.len();
    Ok(out)
}

fn push_base64_group(out: &mut Vec<u8>, [a, b, c, d]: [u8; 4], n: usize) {
    out.extend_from_slice(&[a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d][..n]);
}

// ---------------------------------------------------------------------------
// Quoted-printable (`M`) and uuencode (`u`) -- ports of pack.c's `qpencode`
// and `encodes`/uudecode.
// ---------------------------------------------------------------------------

const HEX: &[u8; 16] = b"0123456789ABCDEF";
/// The 6-bit -> character table CRuby's uuencode uses (value 0 is a backtick,
/// not a space).
const UU: &[u8; 64] = b"`!\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_";

fn qpencode(out: &mut Vec<u8>, s: &[u8], len: usize) {
    let mut n = 0usize;
    let mut prev: i32 = -1;
    for &c in s {
        if c > 126 || (c < 32 && c != b'\n' && c != b'\t') || c == b'=' {
            out.push(b'=');
            out.push(HEX[(c >> 4) as usize]);
            out.push(HEX[(c & 0x0f) as usize]);
            n += 3;
            prev = -1;
        } else if c == b'\n' {
            if prev == b' ' as i32 || prev == b'\t' as i32 {
                out.push(b'=');
                out.push(c);
            }
            out.push(c);
            n = 0;
            prev = c as i32;
        } else {
            out.push(c);
            n += 1;
            prev = c as i32;
        }
        if n > len {
            out.push(b'=');
            out.push(b'\n');
            n = 0;
            prev = b'\n' as i32;
        }
    }
    if n > 0 {
        out.push(b'=');
        out.push(b'\n');
    }
}

/// A malformed escape ends the decoding, and what is left goes in as it stands
/// from that `=` on.
fn qpdecode(bytes: &[u8], pos: &mut usize) -> Vec<u8> {
    let mut buf = Vec::with_capacity(bytes.len() - *pos);
    let mut done = *pos;
    while let Some(&c) = bytes.get(*pos) {
        if c == b'=' {
            *pos += 1;
            if bytes[*pos..].starts_with(b"\r\n") {
                *pos += 1;
            }
            let Some(&c1) = bytes.get(*pos) else { break };
            if c1 != b'\n' {
                let Some(c1) = hex2num(c1) else { break };
                *pos += 1;
                let Some(&c2) = bytes.get(*pos) else { break };
                let Some(c2) = hex2num(c2) else { break };
                buf.push(c1 << 4 | c2);
            }
        } else {
            buf.push(c);
        }
        *pos += 1;
        done = *pos;
    }
    buf.extend_from_slice(&bytes[done..]);
    buf
}

fn hex2num(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

fn uu_encode_line(out: &mut Vec<u8>, s: &[u8]) {
    out.push(s.len() as u8 + b' ');
    let mut i = 0;
    while i + 3 <= s.len() {
        let (a, b, c) = (s[i], s[i + 1], s[i + 2]);
        out.push(UU[(a >> 2) as usize & 0o77]);
        out.push(UU[(((a << 4) & 0o60) | ((b >> 4) & 0o17)) as usize & 0o77]);
        out.push(UU[(((b << 2) & 0o74) | ((c >> 6) & 0o3)) as usize & 0o77]);
        out.push(UU[(c & 0o77) as usize]);
        i += 3;
    }
    match s.len() - i {
        2 => {
            let (a, b) = (s[i], s[i + 1]);
            out.push(UU[(a >> 2) as usize & 0o77]);
            out.push(UU[(((a << 4) & 0o60) | ((b >> 4) & 0o17)) as usize & 0o77]);
            out.push(UU[((b << 2) & 0o74) as usize & 0o77]);
            out.push(b'`');
        }
        1 => {
            let a = s[i];
            out.push(UU[(a >> 2) as usize & 0o77]);
            out.push(UU[((a << 4) & 0o60) as usize & 0o77]);
            out.push(b'`');
            out.push(b'`');
        }
        _ => {}
    }
    out.push(b'\n');
}

fn uu_decode(src: &[u8], pos: &mut usize) -> Vec<u8> {
    // A uuencode sextet: a printable char in `' '..'a'` carries `(c - ' ') & 077`.
    fn sextet(src: &[u8], i: &mut usize) -> u8 {
        match src.get(*i) {
            Some(c @ b' '..b'a') => {
                *i += 1;
                (c - b' ') & 0o77
            }
            _ => 0,
        }
    }
    let i = pos;
    // A length byte can promise more than the text holds, so the answer is
    // capped at what the whole of it could encode.
    let left = src.len() - *i;
    let room = left / 4 * 3 + left % 4 * 3 / 4;
    let mut buf = Vec::with_capacity(room);
    while let Some(c @ b'!'..b'a') = src.get(*i) {
        *i += 1;
        let mut len = usize::from((c - b' ') & 0o77).min(room - buf.len());
        while len > 0 {
            let [a, b, c, d] = std::array::from_fn(|_| sextet(src, i));
            let n = len.min(3);
            buf.extend_from_slice(&[a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d][..n]);
            len -= n;
        }
        // Skip an optional checksum byte then the line terminator.
        if !matches!(src.get(*i), None | Some(b'\r' | b'\n')) {
            *i += 1;
        }
        if src.get(*i) == Some(&b'\r') {
            *i += 1;
        }
        if src.get(*i) == Some(&b'\n') {
            *i += 1;
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two directions over plain bytes, for templates that dispatch nothing.
    fn pack(elems: &[RubyValue], fmt: &str) -> Result<(Vec<u8>, ()), Signal> {
        match super::pack(elems, &crate::string_new(fmt.to_string()), None)? {
            RubyValue::Str(s) => Ok((s.lock().bytes().to_vec(), ())),
            _ => unreachable!("pack answers a String"),
        }
    }
    fn unpack(bytes: &[u8], fmt: &str, offset: Option<i64>) -> Result<Vec<RubyValue>, Signal> {
        let s = string_from_bytes(bytes.to_vec(), ASCII_8BIT);
        let recv = RubyValue::Str(s.clone());
        let fmt = crate::string_new(fmt.to_string());
        let offset = offset.map(RubyValue::Int);
        match super::unpack(&recv, &s, &fmt, offset.as_ref(), Mode::Array)? {
            RubyValue::Array(a) => Ok(a.lock().to_vec()),
            _ => unreachable!("unpack answers an Array"),
        }
    }

    fn ints(vs: &[i64]) -> Vec<RubyValue> {
        vs.iter().map(|v| RubyValue::Int(*v)).collect()
    }
    fn str_val(s: &str) -> RubyValue {
        RubyValue::Str(crate::string_new(s.to_string()))
    }
    /// `RubyValue` isn't `PartialEq`; project unpack results to a comparable
    /// `(i64, bytes)`-ish form for assertions.
    fn i64s(vs: &[RubyValue]) -> Vec<i64> {
        vs.iter()
            .map(|v| match v {
                RubyValue::Int(n) => *n,
                _ => panic!("expected Int"),
            })
            .collect()
    }
    fn strs(vs: &[RubyValue]) -> Vec<String> {
        vs.iter()
            .map(|v| match v {
                RubyValue::Str(s) => s.lock().to_utf8_lossy().into_owned(),
                _ => panic!("expected Str"),
            })
            .collect()
    }

    #[test]
    fn pack_integers_with_endianness() {
        assert_eq!(pack(&ints(&[65, 66, 67]), "C*").unwrap().0, b"ABC");
        assert_eq!(
            pack(&ints(&[1, 2]), "nN").unwrap().0,
            vec![0, 1, 0, 0, 0, 2]
        );
        assert_eq!(
            pack(&ints(&[1, 2]), "vV").unwrap().0,
            vec![1, 0, 2, 0, 0, 0]
        );
        assert_eq!(pack(&ints(&[-1]), "c").unwrap().0, vec![255]);
        assert_eq!(pack(&ints(&[258]), "S>").unwrap().0, vec![1, 2]);
    }

    #[test]
    fn unpack_integers() {
        assert_eq!(
            i64s(&unpack(b"hello", "C*", None).unwrap()),
            [104, 101, 108, 108, 111]
        );
        assert_eq!(i64s(&unpack(&[1, 2, 3, 4], "N", None).unwrap()), [16909060]);
        assert_eq!(i64s(&unpack(&[255], "c", None).unwrap()), [-1]);
    }

    #[test]
    fn pack_and_unpack_strings() {
        assert_eq!(
            pack(&[str_val("abc")], "a5").unwrap().0,
            vec![97, 98, 99, 0, 0]
        );
        assert_eq!(
            pack(&[str_val("abc")], "A5").unwrap().0,
            vec![97, 98, 99, 32, 32]
        );
        assert_eq!(
            pack(&[str_val("abc")], "Z*").unwrap().0,
            vec![97, 98, 99, 0]
        );
        assert_eq!(strs(&unpack(b"abc\0\0", "A5", None).unwrap()), ["abc"]);
        assert_eq!(strs(&unpack(b"abc\0de", "Z*", None).unwrap()), ["abc"]);
    }

    #[test]
    fn hex_and_ber_and_base64() {
        assert_eq!(pack(&[str_val("ff01")], "H*").unwrap().0, vec![255, 1]);
        assert_eq!(strs(&unpack(&[255, 1], "H*", None).unwrap()), ["ff01"]);
        assert_eq!(pack(&ints(&[300]), "w").unwrap().0, vec![130, 44]);
        assert_eq!(i64s(&unpack(&[130, 44], "w", None).unwrap()), [300]);
        assert_eq!(
            pack(&[str_val("hello world")], "m").unwrap().0,
            b"aGVsbG8gd29ybGQ=\n"
        );
        assert_eq!(strs(&unpack(b"aGVsbG8=\n", "m", None).unwrap()), ["hello"]);
    }

    #[test]
    fn utf8_codepoints() {
        assert_eq!(
            pack(&ints(&[0x3042]), "U").unwrap().0,
            "\u{3042}".as_bytes()
        );
        assert_eq!(
            i64s(&unpack("\u{3042}".as_bytes(), "U*", None).unwrap()),
            [0x3042]
        );
    }

    fn floats(vs: &[f64]) -> Vec<RubyValue> {
        vs.iter().map(|v| RubyValue::Float(*v)).collect()
    }
    fn f64s(vs: &[RubyValue]) -> Vec<f64> {
        vs.iter()
            .map(|v| match v {
                RubyValue::Float(f) => *f,
                _ => panic!("expected Float"),
            })
            .collect()
    }

    #[test]
    fn float_directives_endianness_and_width() {
        // `1.5` little-endian double vs `G` big-endian double.
        assert_eq!(
            pack(&floats(&[1.5]), "D").unwrap().0,
            vec![0, 0, 0, 0, 0, 0, 248, 63]
        );
        assert_eq!(
            pack(&floats(&[1.5]), "G").unwrap().0,
            vec![63, 248, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(pack(&floats(&[1.5]), "F").unwrap().0, vec![0, 0, 192, 63]);
        assert_eq!(
            f64s(&unpack(&pack(&floats(&[3.5]), "d").unwrap().0, "d", None).unwrap()),
            [3.5]
        );
        assert_eq!(
            f64s(&unpack(&pack(&floats(&[2.0, 3.0]), "E*").unwrap().0, "E*", None).unwrap()),
            [2.0, 3.0]
        );
    }

    #[test]
    fn base64_m0_has_no_wrapping_or_trailing_newline() {
        // `m0` (RFC 4648): one unbroken run, `=` padding, no newline.
        assert_eq!(pack(&[str_val("hi")], "m0").unwrap().0, b"aGk=");
        assert_eq!(pack(&[str_val("")], "m0").unwrap().0, b"");
        // Bare `m`: 45 bytes/line, each ending in `\n`; empty stays empty.
        assert_eq!(pack(&[str_val("hi")], "m").unwrap().0, b"aGk=\n");
        assert_eq!(pack(&[str_val("")], "m").unwrap().0, b"");
        // A NUL byte survives (byte length, not C strlen).
        assert_eq!(pack(&[str_val("a\0b")], "m0").unwrap().0, b"YQBi");
    }

    #[test]
    fn integer_directive_truncates_and_wraps_a_float() {
        // Truncate toward zero for the small case.
        assert_eq!(pack(&floats(&[1.5]), "C*").unwrap().0, vec![1]);
        assert_eq!(pack(&floats(&[-3.75]), "c").unwrap().0, vec![253]); // -3 as u8
        // A value past i64 wraps modulo 2**64 (coerced through an exact Integer).
        assert_eq!(
            pack(&floats(&[2.0e19]), "Q").unwrap().0,
            1553255926290448384u64.to_le_bytes()
        );
        // 1e300 is a multiple of 2**64, so its low 64 bits are zero.
        assert_eq!(pack(&floats(&[1.0e300]), "Q").unwrap().0, vec![0; 8]);
        // (NaN/Infinity raising FloatDomainError needs the runtime exception
        // machinery, so that path is exercised by the e2e test, not here.)
    }

    #[test]
    fn native_size_modifiers() {
        assert_eq!(pack(&ints(&[1]), "l!").unwrap().0.len(), 8);
        assert_eq!(pack(&ints(&[1]), "l_").unwrap().0.len(), 8);
        assert_eq!(pack(&ints(&[1]), "i").unwrap().0.len(), 4);
        assert_eq!(pack(&ints(&[1]), "j").unwrap().0.len(), 8);
        assert_eq!(pack(&ints(&[1]), "s!").unwrap().0.len(), 2);
    }

    #[test]
    fn quoted_printable_and_uuencode() {
        assert_eq!(
            pack(&[str_val("hello world")], "M").unwrap().0,
            b"hello world=\n"
        );
        assert_eq!(pack(&[str_val("a=b c")], "M").unwrap().0, b"a=3Db c=\n");
        let decoded = unpack(b"caf=C3=A9=\n", "M", None).unwrap();
        let RubyValue::Str(s) = &decoded[0] else {
            panic!("expected Str")
        };
        assert_eq!(s.lock().bytes(), &[99, 97, 102, 0xC3, 0xA9]);
        // uuencode round-trips over arbitrary bytes, including a partial line.
        for s in ["", "x", "ab", "abc", "hello world foo bar"] {
            let packed = pack(&[str_val(s)], "u").unwrap().0;
            assert_eq!(strs(&unpack(&packed, "u", None).unwrap())[0], s);
        }
    }
}
