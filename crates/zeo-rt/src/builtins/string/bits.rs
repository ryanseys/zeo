//! The bit-addressing half of `String`, new in ruby 4.1: `bit_get`, `bit_set`,
//! `bit_put`, `bit_count` and the rest of the family, and the four `bitwise_*`
//! operators. The `ruby_class!` rows stay in `mod.rs` and call these by bare
//! name.
//!
//! A string is read as a run of bits numbered from its first byte. Bytes are
//! always counted left to right; `lsb_first:` only says which end of each byte
//! is bit zero, so the MSB-first reading of a position is the same byte with
//! the low three bits of the offset mirrored.
//!
//! Every function converts all of its arguments before it reads the string's
//! length. A `to_int` is the caller's code and may resize the receiver, so a
//! bounds check made earlier would be checking a string that no longer exists.

use num_bigint::{BigInt, Sign};
use num_traits::{Signed, ToPrimitive};

use super::*;
use crate::collections::RStr;

/// How a mutation treats the bits under its mask.
#[derive(Clone, Copy)]
pub(super) enum Mutation {
    Set,
    Clear,
    Flip,
}

impl Mutation {
    fn apply(self, byte: &mut u8, mask: u8) {
        match self {
            Mutation::Set => *byte |= mask,
            Mutation::Clear => *byte &= !mask,
            Mutation::Flip => *byte ^= mask,
        }
    }
}

/// The part of the string a call names, before the string has been measured.
enum Region<'a> {
    /// `offset, length`.
    Span(u64, u64),
    /// A Range, whose `None` end runs to the end of the string. The value
    /// itself is kept for the error message.
    Range(&'a RubyValue, u64, Option<u64>),
}

/// A position or a length as an Integer: the fixnum form when it is one, since
/// ruby quotes a fixnum in its errors and never expands a bignum into them.
enum Count {
    Small(i64),
    Big(BigInt),
}

fn count_arg(v: &RubyValue) -> Result<Count, Signal> {
    match convert::to_int(v)? {
        RubyValue::Int(n) => Ok(Count::Small(n)),
        RubyValue::BigInt(n) => Ok(Count::Big(BigInt::clone(&n))),
        _ => unreachable!("to_int answers an Integer"),
    }
}

/// The offset `v` names. `range` is the Range it is an endpoint of, which
/// changes how the error is worded.
fn offset_arg(v: &RubyValue, range: Option<&RubyValue>) -> Result<u64, Signal> {
    let what = if range.is_some() { "range" } else { "offset" };
    match count_arg(v)? {
        Count::Small(n) => u64::try_from(n).map_err(|_| match range {
            Some(range) => range_out_of_string(range),
            None => index_error!("bit offset {n} out of string"),
        }),
        Count::Big(n) if n.is_negative() => Err(index_error!("bit {what} out of string")),
        Count::Big(n) => n
            .to_u64()
            .ok_or_else(|| arg_error!("bit {what} out of representable range")),
    }
}

fn length_arg(v: &RubyValue) -> Result<u64, Signal> {
    match count_arg(v)? {
        Count::Small(n) => u64::try_from(n).map_err(|_| arg_error!("negative bit length {n}")),
        Count::Big(n) if n.is_negative() => Err(arg_error!("negative bit length")),
        Count::Big(n) => n
            .to_u64()
            .ok_or_else(|| arg_error!("bit length out of representable range")),
    }
}

/// The IndexError for a Range that leaves the string. The Range is quoted only
/// when both ends are numbers an offset could hold, so that a huge bignum is
/// not written out in full.
fn range_out_of_string(range: &RubyValue) -> Signal {
    let shown = |v: Option<&RubyValue>| match v {
        None | Some(RubyValue::Nil | RubyValue::Int(_)) => true,
        Some(RubyValue::BigInt(n)) => n.to_u64().is_some(),
        Some(_) => false,
    };
    let quoted = range_of(range).is_some_and(|r| {
        let (beg, end, _) = r.parts();
        shown(beg) && shown(end)
    });
    if quoted {
        index_error!("bit range {} out of string", range.inspect_string())
    } else {
        index_error!("bit range out of string")
    }
}

/// `lsb_first:`, which must be exactly `true` or `false`.
pub(super) fn lsb_first_flag(v: Option<RubyValue>) -> Result<bool, Signal> {
    match v {
        None => Ok(true),
        Some(RubyValue::Bool(b)) => Ok(b),
        Some(other) => Err(arg_error!(
            "expected true or false as lsb_first: {}",
            other.inspect_string()
        )),
    }
}

/// The region a call's `(offset, length)` or `(range)` names, or `None` for
/// the lone offset, whose meaning is each method's own.
fn region_arg<'a>(
    target: &'a RubyValue,
    length: Option<&RubyValue>,
) -> Result<Option<Region<'a>>, Signal> {
    let Some(range) = range_of(target) else {
        return Ok(match length {
            Some(length) => {
                let beg = offset_arg(target, None)?;
                Some(Region::Span(beg, length_arg(length)?))
            }
            None => None,
        });
    };
    if length.is_some() {
        return Err(arg_error!("bit length not allowed with a Range"));
    }
    let (beg, end, exclusive) = range.parts();
    let present = |v: Option<&RubyValue>| v.filter(|v| !v.is_nil()).cloned();
    let beg = match present(beg) {
        Some(v) => offset_arg(&v, Some(target))?,
        None => 0,
    };
    let end = match present(end) {
        Some(v) => {
            let end = offset_arg(&v, Some(target))?;
            Some(if exclusive {
                end
            } else {
                end.saturating_add(1)
            })
        }
        None => None,
    };
    Ok(Some(Region::Range(target, beg, end)))
}

impl Region<'_> {
    /// The region as `(first bit, length)` in a string of `total` bits, or
    /// `None` when it begins past the end. The length is NOT clamped.
    fn resolve(&self, total: u64) -> Option<(u64, u64)> {
        let (beg, len) = match *self {
            Region::Span(beg, len) => (beg, len),
            Region::Range(_, beg, end) => {
                let end = end.unwrap_or(total);
                (beg, end.saturating_sub(beg))
            }
        };
        (beg <= total).then_some((beg, len))
    }

    /// [`Region::resolve`] for a write, which refuses a region it cannot fill
    /// rather than shrinking it.
    fn resolve_for_write(&self, total: u64) -> Result<(u64, u64), Signal> {
        match self.resolve(total) {
            Some((beg, len)) if len <= total - beg => Ok((beg, len)),
            resolved => Err(match *self {
                Region::Range(range, ..) => range_out_of_string(range),
                Region::Span(beg, len) if resolved.is_some() => {
                    index_error!("bit offset {beg} with length {len} out of string")
                }
                Region::Span(beg, _) => index_error!("bit offset {beg} out of string"),
            }),
        }
    }
}

fn bit_size(bytes: &[u8]) -> u64 {
    (bytes.len() as u64).saturating_mul(8)
}

/// The mask of the bits numbered `lo..=hi` within one byte.
fn byte_mask(lo: u32, hi: u32, lsb_first: bool) -> u8 {
    if lsb_first {
        (0xFF >> (7 - hi)) & (0xFF << lo)
    } else {
        (0xFF >> lo) & (0xFF << (7 - hi))
    }
}

/// The bytes a region covers: each one's index and the first and last bit
/// numbers of the region that fall in it.
fn covered(beg: u64, len: u64) -> impl Iterator<Item = Part> {
    let last = beg + len - 1;
    let (first_byte, last_byte) = ((beg / 8) as usize, (last / 8) as usize);
    (first_byte..=last_byte).map(move |i| {
        let lo = if i == first_byte { (beg % 8) as u32 } else { 0 };
        let hi = if i == last_byte { (last % 8) as u32 } else { 7 };
        (i, lo, hi)
    })
}

/// A byte and the first and last of its bits that count.
type Part = (usize, u32, u32);

/// A region split for the loops that treat whole bytes alike: the one or two
/// bytes at its ends, which may be partial, and the run between them.
fn split_ends(beg: u64, len: u64) -> ([Option<Part>; 2], std::ops::Range<usize>) {
    let last = beg + len - 1;
    let (first_byte, last_byte) = ((beg / 8) as usize, (last / 8) as usize);
    let (lo, hi) = ((beg % 8) as u32, (last % 8) as u32);
    if first_byte == last_byte {
        return ([Some((first_byte, lo, hi)), None], 0..0);
    }
    (
        [Some((first_byte, lo, 7)), Some((last_byte, 0, hi))],
        first_byte + 1..last_byte,
    )
}

/// The number of set bits, a word at a time.
fn ones(bytes: &[u8]) -> u64 {
    let (words, rest) = bytes.as_chunks::<8>();
    let words = words
        .iter()
        .map(|w| u64::from(u64::from_ne_bytes(*w).count_ones()));
    words.sum::<u64>() + rest.iter().map(|b| u64::from(b.count_ones())).sum::<u64>()
}

/// The first byte that is not `skip`, a word at a time.
fn first_other(bytes: &[u8], skip: u8) -> Option<usize> {
    let (words, _) = bytes.as_chunks::<8>();
    let same = words.iter().take_while(|w| **w == [skip; 8]).count() * 8;
    bytes[same..]
        .iter()
        .position(|b| *b != skip)
        .map(|i| same + i)
}

fn integer(n: u64) -> RubyValue {
    crate::builtins::integer::int_value(BigInt::from(n))
}

/// The bit at `offset`, `None` past the end.
fn bit_at(bytes: &[u8], offset: u64, lsb_first: bool) -> Option<bool> {
    let byte = *bytes.get(usize::try_from(offset / 8).ok()?)?;
    let bit = (offset % 8) as u32;
    Some(byte & byte_mask(bit, bit, lsb_first) != 0)
}

pub(super) fn bit_get(
    s: &RStr,
    target: &RubyValue,
    length: Option<&RubyValue>,
    lsb_first: bool,
) -> Result<RubyValue, Signal> {
    let Some(region) = region_arg(target, length)? else {
        let offset = offset_arg(target, None)?;
        return Ok(match bit_at(s.lock().bytes(), offset, lsb_first) {
            Some(bit) => RubyValue::Int(i64::from(bit)),
            None => RubyValue::Nil,
        });
    };
    let buf = s.lock();
    let bytes = buf.bytes();
    let total = bit_size(bytes);
    // A read that does not fit is nil rather than a shorter number: the number
    // alone could not say that bits are missing from it.
    match region.resolve(total) {
        Some((beg, len)) if len <= total - beg => Ok(read_bits(bytes, beg, len, lsb_first)),
        _ => Ok(RubyValue::Nil),
    }
}

/// The region as an Integer whose least significant bit is the region's first
/// bit counting LSB-first, or its last one counting MSB-first.
fn read_bits(bytes: &[u8], beg: u64, len: u64, lsb_first: bool) -> RubyValue {
    if len == 0 {
        return RubyValue::Int(0);
    }
    let mut out = vec![0u8; len.div_ceil(8) as usize];
    let mut done = 0u64;
    for (i, lo, hi) in covered(beg, len) {
        let n = hi - lo + 1;
        let low_bit = if lsb_first { lo } else { 7 - hi };
        let chunk = (bytes[i] & byte_mask(lo, hi, lsb_first)) >> low_bit;
        let shift = if lsb_first {
            done
        } else {
            len - done - u64::from(n)
        };
        let (at, off) = ((shift / 8) as usize, (shift % 8) as u32);
        out[at] |= chunk << off;
        if off + n > 8 {
            out[at + 1] |= chunk >> (8 - off);
        }
        done += u64::from(n);
    }
    crate::builtins::integer::int_value(BigInt::from_bytes_le(Sign::Plus, &out))
}

pub(super) fn bit_set_p(
    s: &RStr,
    offset: &RubyValue,
    lsb_first: bool,
) -> Result<RubyValue, Signal> {
    let offset = offset_arg(offset, None)?;
    Ok(match bit_at(s.lock().bytes(), offset, lsb_first) {
        Some(bit) => RubyValue::Bool(bit),
        None => RubyValue::Nil,
    })
}

/// `bit_set`, `bit_clear` and `bit_flip`.
pub(super) fn bit_mutate(
    recv: &RubyValue,
    target: &RubyValue,
    length: Option<&RubyValue>,
    lsb_first: bool,
    mutation: Mutation,
) -> Result<RubyValue, Signal> {
    let region = match region_arg(target, length)? {
        Some(region) => region,
        None => Region::Span(offset_arg(target, None)?, 1),
    };
    let one_bit = length.is_none() && matches!(region, Region::Span(..));
    guard_str_frozen(recv)?;
    let mut buf = recv_str!(recv).lock();
    let total = bit_size(buf.bytes());
    let (beg, len) = writable(&region, total, one_bit)?;
    if len == 0 {
        return Ok(recv.clone());
    }
    let bytes = buf.bytes_mut();
    let (ends, middle) = split_ends(beg, len);
    for (i, lo, hi) in ends.into_iter().flatten() {
        mutation.apply(&mut bytes[i], byte_mask(lo, hi, lsb_first));
    }
    for byte in &mut bytes[middle] {
        mutation.apply(byte, 0xFF);
    }
    drop(buf);
    Ok(recv.clone())
}

/// Where a write lands. The one-bit form names only its offset when it misses,
/// since the caller gave no length to quote.
fn writable(region: &Region<'_>, total: u64, one_bit: bool) -> Result<(u64, u64), Signal> {
    match *region {
        Region::Span(beg, _) if one_bit && beg >= total => {
            Err(index_error!("bit offset {beg} out of string"))
        }
        _ => region.resolve_for_write(total),
    }
}

/// `bit_put(offset, value)`, `(offset, length, value)` and `(range, value)`.
pub(super) fn bit_put(
    recv: &RubyValue,
    target: &RubyValue,
    length: Option<&RubyValue>,
    value: &RubyValue,
    lsb_first: bool,
) -> Result<RubyValue, Signal> {
    let region = match region_arg(target, length)? {
        Some(region) => region,
        None => Region::Span(offset_arg(target, None)?, 1),
    };
    let one_bit = length.is_none() && matches!(region, Region::Span(..));
    let value = count_arg(value)?;
    guard_str_frozen(recv)?;
    let mut buf = recv_str!(recv).lock();
    let (beg, len) = writable(&region, bit_size(buf.bytes()), one_bit)?;
    let bits = match &value {
        Count::Small(n) => BigInt::from(*n),
        Count::Big(n) => n.clone(),
    };
    // Refused before anything is written, so a failed put changes nothing.
    if bits.is_negative() || bits.bits() > len {
        return Err(match value {
            Count::Small(n) => range_error!("{n} out of {len}-bit range"),
            Count::Big(_) => range_error!("bignum out of {len}-bit range"),
        });
    }
    if len == 0 {
        return Ok(recv.clone());
    }
    let mut source = bits.to_bytes_le().1;
    source.resize(len.div_ceil(8) as usize + 1, 0);
    let bytes = buf.bytes_mut();
    let mut done = 0u64;
    for (i, lo, hi) in covered(beg, len) {
        let n = hi - lo + 1;
        let shift = if lsb_first {
            done
        } else {
            len - done - u64::from(n)
        };
        let (at, off) = ((shift / 8) as usize, (shift % 8) as u32);
        let chunk = u16::from_le_bytes([source[at], source[at + 1]]) >> off;
        let mask = byte_mask(lo, hi, lsb_first);
        let low_bit = if lsb_first { lo } else { 7 - hi };
        bytes[i] = (bytes[i] & !mask) | (((chunk as u8) << low_bit) & mask);
        done += u64::from(n);
    }
    drop(buf);
    Ok(recv.clone())
}

pub(super) fn bit_count(
    s: &RStr,
    target: Option<&RubyValue>,
    length: Option<&RubyValue>,
    lsb_first: bool,
) -> Result<RubyValue, Signal> {
    let Some(target) = target else {
        return Ok(integer(ones(s.lock().bytes())));
    };
    let Some(region) = region_arg(target, length)? else {
        return Err(arg_error!("no bit length given"));
    };
    let buf = s.lock();
    let bytes = buf.bytes();
    let total = bit_size(bytes);
    let Some((beg, len)) = clamped(&region, total) else {
        return Ok(RubyValue::Int(0));
    };
    let (ends, middle) = split_ends(beg, len);
    let at_ends = ends
        .into_iter()
        .flatten()
        .map(|(i, lo, hi)| u64::from((bytes[i] & byte_mask(lo, hi, lsb_first)).count_ones()));
    Ok(integer(at_ends.sum::<u64>() + ones(&bytes[middle])))
}

/// The part of a region that exists, `None` when none of it does.
fn clamped(region: &Region<'_>, total: u64) -> Option<(u64, u64)> {
    let (beg, len) = region.resolve(total)?;
    let len = len.min(total - beg);
    (len > 0).then_some((beg, len))
}

pub(super) fn bit_index(
    s: &RStr,
    bit: &RubyValue,
    target: Option<&RubyValue>,
    length: Option<&RubyValue>,
    lsb_first: bool,
) -> Result<RubyValue, Signal> {
    let wanted = match count_arg(bit)? {
        Count::Small(0) => false,
        Count::Small(1) => true,
        Count::Small(n) => return Err(arg_error!("expected 0 or 1 as bit: {n}")),
        Count::Big(_) => return Err(arg_error!("expected 0 or 1 as bit")),
    };
    let region = match target {
        None => Region::Span(0, u64::MAX),
        Some(target) => match region_arg(target, length)? {
            Some(region) => region,
            None => Region::Span(offset_arg(target, None)?, u64::MAX),
        },
    };
    let buf = s.lock();
    let bytes = buf.bytes();
    let Some((beg, len)) = clamped(&region, bit_size(bytes)) else {
        return Ok(RubyValue::Nil);
    };
    let skip = if wanted { 0x00 } else { 0xFF };
    let found = |i: usize, lo: u32, hi: u32| {
        let matching = (bytes[i] ^ skip) & byte_mask(lo, hi, lsb_first);
        let bit = if lsb_first {
            matching.trailing_zeros()
        } else {
            matching.leading_zeros()
        };
        (matching != 0).then(|| i as u64 * 8 + u64::from(bit))
    };
    let ([first, last], middle) = split_ends(beg, len);
    let start = middle.start;
    let hit = first
        .and_then(|(i, lo, hi)| found(i, lo, hi))
        .or_else(|| first_other(&bytes[middle], skip).and_then(|i| found(start + i, 0, 7)))
        .or_else(|| last.and_then(|(i, lo, hi)| found(i, lo, hi)));
    Ok(hit.map_or(RubyValue::Nil, integer))
}

/// The other operand's bytes, once it is known to be as long as the receiver.
fn same_length(s: &RStr, other: &RubyValue) -> Result<Vec<u8>, Signal> {
    let other = convert::to_rstr(other)?.lock().bytes().to_vec();
    let len = s.lock().bytesize();
    if len != other.len() {
        return Err(arg_error!(
            "operands must have the same length ({len} vs {})",
            other.len()
        ));
    }
    Ok(other)
}

/// `bitwise_and`, `bitwise_or` and `bitwise_xor`. The result is bytes, not
/// text, so it is BINARY whatever the operands were.
pub(super) fn bitwise(
    s: &RStr,
    other: &RubyValue,
    op: fn(u8, u8) -> u8,
) -> Result<RubyValue, Signal> {
    let mut out = same_length(s, other)?;
    for (o, b) in out.iter_mut().zip(s.lock().bytes()) {
        *o = op(*b, *o);
    }
    Ok(RubyValue::Str(crate::string_from_bytes(
        out,
        crate::encoding::ASCII_8BIT,
    )))
}

/// The `!` forms, which keep the receiver and its encoding.
pub(super) fn bitwise_bang(
    recv: &RubyValue,
    other: &RubyValue,
    op: fn(u8, u8) -> u8,
) -> Result<RubyValue, Signal> {
    let s = recv_str!(recv);
    let other = &convert::to_str(other)?;
    guard_str_frozen(recv)?;
    let other = same_length(s, other)?;
    for (b, o) in s.lock().bytes_mut().iter_mut().zip(other) {
        *b = op(*b, o);
    }
    Ok(recv.clone())
}
