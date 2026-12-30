//! `String#succ` and the walk `upto` and a String range make with it, ports of
//! string.c's `str_succ` and `rb_str_upto_each`.
//!
//! Which character follows another is a question about the string's own
//! encoding: the next one that takes as many bytes, in the order those bytes
//! sort. A character with no such follower wraps and carries, as `9` and `z`
//! do.

use super::*;
use crate::enc::{Alnum, EncKind, EncodingId, MbFamily};

/// The bytes each place of a character may hold, for the characters longer
/// than two bytes: stepping through those one number at a time would try
/// millions that are no character.
fn places(family: MbFamily, len: usize) -> Option<&'static [(u8, u8)]> {
    match (family, len) {
        (MbFamily::EucJp, 3) => Some(&[(0x8F, 0x8F), (0xA1, 0xFE), (0xA1, 0xFE)]),
        (MbFamily::Gb18030, 4) => Some(&[(0x81, 0xFE), (0x30, 0x39), (0x81, 0xFE), (0x30, 0x39)]),
        _ => None,
    }
}

fn whole(enc: EncodingId, bytes: &[u8]) -> bool {
    let c = enc.char_at(bytes);
    c.code.is_some() && c.len == bytes.len()
}

/// Turns the character `c` into the next one of its length, or the previous
/// one. `false` when there is none, and `c` is then as it was.
fn step(enc: EncodingId, c: &mut [u8], up: bool) -> bool {
    let EncKind::MultiByte(family) = enc.kind() else {
        let Some(code) = enc.char_at(c).code else {
            return false;
        };
        let near = |code: u32| {
            if up {
                code.checked_add(1)
            } else {
                code.checked_sub(1)
            }
        };
        let next = match near(code) {
            // UTF-8 has nothing where the surrogates are and passes over them;
            // to UTF-16 and UTF-32 they are an end.
            Some(0xD800) if enc.kind() == EncKind::Utf8 => Some(0xE000),
            Some(0xDFFF) if enc.kind() == EncKind::Utf8 => Some(0xD7FF),
            next => next,
        };
        let bytes = next.and_then(|code| enc.encode_code(code));
        return match bytes.filter(|bytes| bytes.len() == c.len()) {
            Some(bytes) => {
                c.copy_from_slice(&bytes);
                true
            }
            None => false,
        };
    };
    if let Some(places) = places(family, c.len()) {
        let last = |(low, high): (u8, u8)| if up { high } else { low };
        let Some(at) = (0..c.len()).rfind(|i| c[*i] != last(places[*i])) else {
            return false;
        };
        c[at] = if up { c[at] + 1 } else { c[at] - 1 };
        for (byte, (low, high)) in c.iter_mut().zip(places).skip(at + 1) {
            *byte = if up { *low } else { *high };
        }
        return true;
    }
    let mut number = c.iter().fold(0, |n, byte| (n << 8) | u32::from(*byte));
    let width = 4 - c.len();
    loop {
        let next = if up {
            number.checked_add(1)
        } else {
            number.checked_sub(1)
        };
        let Some(next) = next.filter(|n| n.to_be_bytes()[..width].iter().all(|b| *b == 0)) else {
            return false;
        };
        number = next;
        let bytes = number.to_be_bytes();
        if whole(enc, &bytes[width..]) {
            c.copy_from_slice(&bytes[width..]);
            return true;
        }
    }
}

/// Turns `c` into the first character of its length, which is where one with
/// nothing after it wraps to.
fn restart(enc: EncodingId, c: &mut [u8]) {
    match enc.kind() {
        // These stay where they are.
        EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => {}
        EncKind::Utf8 if c.len() > 1 => {
            let first: &[u8] = match c.len() {
                2 => b"\xC2\x80",
                3 => b"\xE0\xA0\x80",
                _ => b"\xF0\x90\x80\x80",
            };
            c.copy_from_slice(first);
        }
        EncKind::MultiByte(family) if c.len() > 1 => match places(family, c.len()) {
            Some(places) => {
                for (byte, (low, _)) in c.iter_mut().zip(places) {
                    *byte = *low;
                }
            }
            None => {
                c.fill(0);
                step(enc, c, true);
            }
        },
        _ => c.fill(0),
    }
}

/// What came of moving a letter or a digit on.
enum Moved {
    /// It is neither.
    Not,
    Done,
    /// It wrapped to the first of its kind, and this goes in front of it if no
    /// character further left takes the carry.
    Wrapped(Vec<u8>),
}

/// Moves `c` to the next letter or digit of its kind.
fn advance(enc: EncodingId, c: &mut [u8]) -> Moved {
    if let [byte] = c
        && byte.is_ascii()
    {
        let (first, carry) = match byte {
            b'0'..=b'8' | b'a'..=b'y' | b'A'..=b'Y' => {
                *byte += 1;
                return Moved::Done;
            }
            b'9' => (b'0', b'1'),
            b'z' => (b'a', b'a'),
            b'Z' => (b'A', b'A'),
            _ => return Moved::Not,
        };
        *byte = first;
        return Moved::Wrapped(vec![carry]);
    }
    let kind_of = |c: &[u8]| enc.char_at(c).code.and_then(|code| enc.alnum(code));
    let Some(kind) = kind_of(c) else {
        return Moved::Not;
    };
    let before = c.to_vec();
    // One stranger may sit between two of a kind, as U+03A2 does between the
    // Greek capitals.
    for _ in 0..2 {
        if step(enc, c, true) && kind_of(c) == Some(kind) {
            return Moved::Done;
        }
    }
    c.copy_from_slice(&before);
    let mut first = before.clone();
    while step(enc, c, false) && kind_of(c) == Some(kind) {
        first.copy_from_slice(c);
    }
    c.copy_from_slice(&first);
    if first == before {
        return Moved::Not;
    }
    if kind == Alnum::Digit {
        step(enc, &mut first, true);
    }
    Moved::Wrapped(first)
}

/// `String#succ`: the rightmost letter or digit moves on, carrying to the next
/// one on its left when it wraps. A string with neither moves its last
/// character on instead.
pub(crate) fn succ(buf: &StrBuf) -> StrBuf {
    let enc = buf.encoding();
    let mut bytes = buf.bytes().to_vec();
    if let Some((at, carry)) = carry(enc, &mut bytes) {
        bytes.splice(at..at, carry);
    }
    StrBuf::from_bytes(bytes, enc)
}

/// Does `succ`'s work in place, answering what is left to put in and where
/// when every character that could take the carry wrapped.
fn carry(enc: EncodingId, bytes: &mut [u8]) -> Option<(usize, Vec<u8>)> {
    if bytes.is_empty() {
        return None;
    }
    let mut left = None;
    let mut stranger = false;
    let mut end = bytes.len();
    while let Some(at) = enc.prev_char(bytes, end) {
        // Past something else, a number does not carry into a word nor a word
        // into a number: "1.9" becomes "2.0" but "a-9" becomes "a-10".
        if stranger && let Some((last, _)) = left {
            let (last, here): (u8, u8) = (bytes[last], bytes[at]);
            if last.is_ascii_alphabetic() && here.is_ascii_digit()
                || last.is_ascii_digit() && here.is_ascii_alphabetic()
            {
                break;
            }
        }
        end = at;
        let c = enc.char_at(&bytes[at..]);
        if c.code.is_none() {
            continue;
        }
        match advance(enc, &mut bytes[at..at + c.len]) {
            Moved::Done => return None,
            Moved::Not => stranger = true,
            Moved::Wrapped(carry) => {
                stranger = false;
                left = Some((at, carry));
            }
        }
    }
    if left.is_some() {
        return left;
    }

    let mut left = (0, vec![1]);
    let mut end = bytes.len();
    while let Some(at) = enc.prev_char(bytes, end) {
        end = at;
        let c = enc.char_at(&bytes[at..]);
        if c.code.is_none() {
            continue;
        }
        let c = &mut bytes[at..at + c.len];
        if step(enc, c, true) {
            return None;
        }
        restart(enc, c);
        left.0 = at;
        if !enc.ascii_compatible() {
            left.1 = c.to_vec();
        }
    }
    Some(left)
}

/// The walk from `beg` to `end` that `String#upto` and a String or Symbol
/// range's `each` share, because CRuby has one: `("y".."ab").to_a` is empty
/// (`"y" > "a"` by bytes, whatever the lengths) while `("9".."11").to_a` counts.
///
/// - two ASCII characters step through the codepoints between them;
/// - two strings of digits count as Integers, padded to `beg`'s width;
/// - anything else walks by `succ` for as long as it is no longer than `end`.
pub(crate) fn upto_each(
    beg: &StrBuf,
    end: &StrBuf,
    exclusive: bool,
    f: &mut dyn FnMut(StrBuf) -> Result<(), Signal>,
) -> Result<(), Signal> {
    let enc = common_encoding(beg, end)?;
    if beg.ascii_only() && end.ascii_only() {
        if let ([from], [to]) = (beg.bytes(), end.bytes()) {
            let to = if exclusive {
                to.checked_sub(1)
            } else {
                Some(*to)
            };
            for byte in to.into_iter().flat_map(|to| *from..=to) {
                f(StrBuf::from_bytes(vec![byte], enc))?;
            }
            return Ok(());
        }
        let digits = |s: &StrBuf| !s.is_empty() && s.bytes().iter().all(u8::is_ascii_digit);
        if digits(beg) && digits(end) {
            return count(beg, end, exclusive, f);
        }
    }
    let order = beg.bytes().cmp(end.bytes());
    let past = order.is_gt() || (exclusive && order.is_eq());
    if past {
        return Ok(());
    }
    let after_end = succ(end);
    let mut current = beg.clone();
    while current != after_end {
        let next = (exclusive || current != *end).then(|| succ(&current));
        f(current)?;
        let Some(next) = next else { break };
        if (exclusive && next == *end) || next.bytesize() > end.bytesize() || next.is_empty() {
            break;
        }
        current = next;
    }
    Ok(())
}

fn count(
    beg: &StrBuf,
    end: &StrBuf,
    exclusive: bool,
    f: &mut dyn FnMut(StrBuf) -> Result<(), Signal>,
) -> Result<(), Signal> {
    let ascii = crate::encoding::US_ASCII;
    let width = beg.bytesize();
    let number = |s: &StrBuf| {
        num_bigint::BigInt::parse_bytes(s.bytes(), 10).expect("a string of ASCII digits")
    };
    let (mut n, end) = (number(beg), number(end));
    if let (Ok(from), Ok(to)) = (i64::try_from(&n), i64::try_from(&end)) {
        let to = if exclusive { to - 1 } else { to };
        for n in from..=to {
            f(StrBuf::from_bytes(
                format!("{n:0width$}").into_bytes(),
                ascii,
            ))?;
        }
        return Ok(());
    }
    while n < end || (!exclusive && n == end) {
        f(StrBuf::from_bytes(
            format!("{n:0>width$}").into_bytes(),
            crate::encoding::UTF_8,
        ))?;
        n += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn succ_carries_like_cruby() {
        let next =
            |s: &str| succ(&StrBuf::from_bytes(s.into(), crate::encoding::UTF_8)).to_string();
        assert_eq!(next("az"), "ba");
        assert_eq!(next("zz"), "aaa");
        assert_eq!(next("a9"), "b0");
        assert_eq!(next("Zz"), "AAa");
        assert_eq!(next("99"), "100");
        assert_eq!(next("a-9"), "a-10");
        assert_eq!(next("é"), "ê");
    }
}
