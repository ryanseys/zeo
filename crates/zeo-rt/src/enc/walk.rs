//! Walking a string character by character in its own encoding.
//!
//! These are the primitives CRuby's string.c is written over
//! (`rb_enc_precise_mbclen`, `rb_enc_mbclen`, `rb_enc_codepoint_len`,
//! `rb_enc_left_char_head`), for the methods that compare or move characters
//! without needing to know which Unicode scalar one is. A codepoint here is
//! the ENCODING's number for a character: EUC-JP's `あ` is 0xA4A2, not U+3042.
//! Working in those numbers is what lets a string in any encoding, or one
//! holding broken bytes, come back out exactly as it went in.

use crate::enc::mb::{InvalidStyle, MbCodepointError, MbFamily, mb_codepoint_bytes, mb_unit};
use crate::enc::table::{EncKind, EncodingId};
use crate::enc::wide::{wide_of, wide_unit};

/// The character at the front of some bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Char {
    /// The bytes it spans. A broken byte is a character of the encoding's
    /// smallest size, so a walk always advances.
    pub len: usize,
    /// Its codepoint, `None` when the bytes do not spell a character.
    pub code: Option<u32>,
}

fn whole(len: usize, code: u32) -> Char {
    Char {
        len,
        code: Some(code),
    }
}

/// The well-formed UTF-8 sequence at the front of `bytes`, which is non-empty.
#[inline]
fn utf8_char(bytes: &[u8]) -> Char {
    const BROKEN: Char = Char { len: 1, code: None };
    let lead = bytes[0];
    if lead < 0x80 {
        return whole(1, u32::from(lead));
    }
    let trail = |i: usize| {
        bytes
            .get(i)
            .filter(|b| **b & 0xC0 == 0x80)
            .map(|b| u32::from(b & 0x3F))
    };
    match lead {
        0xC2..=0xDF => match trail(1) {
            Some(a) => whole(2, (u32::from(lead & 0x1F) << 6) | a),
            None => BROKEN,
        },
        0xE0..=0xEF => match (trail(1), trail(2)) {
            (Some(a), Some(b)) => {
                let code = (u32::from(lead & 0x0F) << 12) | (a << 6) | b;
                // Below 0x800 a shorter form exists; surrogates have none.
                if code < 0x800 || (0xD800..0xE000).contains(&code) {
                    BROKEN
                } else {
                    whole(3, code)
                }
            }
            _ => BROKEN,
        },
        0xF0..=0xF4 => match (trail(1), trail(2), trail(3)) {
            (Some(a), Some(b), Some(c)) => {
                let code = (u32::from(lead & 0x07) << 18) | (a << 12) | (b << 6) | c;
                if (0x10000..=0x10FFFF).contains(&code) {
                    whole(4, code)
                } else {
                    BROKEN
                }
            }
            _ => BROKEN,
        },
        _ => BROKEN,
    }
}

/// `gb18030_left_adjust_char_head`, the machine that reads GB18030 backwards.
/// Each row is how far back the character began if the scan ends here, and the
/// row to go to on a digit (0 for none) and on a byte that can begin a
/// character. Any other byte ends the scan.
const GB18030_BACK: [(usize, u8, u8); 23] = [
    (0, 2, 3),
    (0, 0, 4),
    (0, 0, 6),
    (0, 15, 4),
    (1, 0, 5),
    (0, 0, 4),
    (1, 8, 5),
    (1, 8, 11),
    (1, 0, 9),
    (3, 10, 13),
    (3, 0, 7),
    (3, 0, 12),
    (1, 0, 11),
    (1, 0, 14),
    (3, 0, 13),
    (0, 0, 16),
    (2, 17, 19),
    (2, 0, 18),
    (0, 15, 21),
    (0, 0, 20),
    (2, 0, 19),
    (2, 0, 22),
    (0, 0, 21),
];

fn gb18030_head(bytes: &[u8], at: usize) -> usize {
    let mut state = 0;
    for (i, byte) in bytes[..=at].iter().rev().enumerate() {
        let (_, digit, lead) = GB18030_BACK[state];
        state = usize::from(match byte {
            0x30..=0x39 if digit != 0 => digit,
            0x81..=0xFE => lead,
            // The byte itself may be a trail that nothing else can be.
            0x40..=0x7E | 0x80 if i == 0 => 1,
            _ => break,
        });
    }
    at - GB18030_BACK[state].0
}

impl EncodingId {
    /// Whether every character is exactly one byte.
    #[inline]
    pub(crate) fn is_single_byte(self) -> bool {
        matches!(
            self.kind(),
            EncKind::Ascii
                | EncKind::Latin1
                | EncKind::Binary
                | EncKind::Registered
                | EncKind::SingleByte
        )
    }

    /// The size of the smallest character.
    #[inline]
    pub(crate) fn min_char_len(self) -> usize {
        wide_of(self.kind()).map_or(1, |w| w.width)
    }

    /// The character at the front of `bytes`, which must not be empty.
    #[inline]
    pub(crate) fn char_at(self, bytes: &[u8]) -> Char {
        let byte = bytes[0];
        match self.kind() {
            EncKind::Utf8 => utf8_char(bytes),
            EncKind::Ascii => Char {
                len: 1,
                code: (byte < 0x80).then_some(u32::from(byte)),
            },
            EncKind::Latin1 | EncKind::Binary | EncKind::Registered | EncKind::SingleByte => {
                whole(1, u32::from(byte))
            }
            EncKind::MultiByte(family) => {
                let unit = mb_unit(family, bytes);
                let code = bytes[..unit.len]
                    .iter()
                    .fold(0, |n, b| (n << 8) | u32::from(*b));
                Char {
                    len: unit.len,
                    code: unit.valid.then_some(code),
                }
            }
            EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => {
                let wide = wide_of(self.kind()).expect("a wide kind");
                let unit = wide_unit(wide, bytes);
                Char {
                    len: unit.len,
                    code: unit.scalar.map(u32::from),
                }
            }
        }
    }

    /// The ASCII character at the front of `bytes`, `None` for any other one.
    #[inline]
    pub(crate) fn ascii_at(self, bytes: &[u8]) -> Option<(u8, usize)> {
        let byte = *bytes.first()?;
        if self.min_char_len() == 1 {
            return (byte < 0x80).then_some((byte, 1));
        }
        let c = self.char_at(bytes);
        let code = c.code.filter(|c| *c < 0x80)?;
        Some((code as u8, c.len))
    }

    /// The bytes of `code`, `None` when this encoding has no such character.
    pub(crate) fn encode_code(self, code: u32) -> Option<Vec<u8>> {
        encode_codepoint(i64::from(code), self).ok()
    }

    /// Whether `bytes` begins a character and ends before it does.
    pub(crate) fn needs_more(self, bytes: &[u8]) -> bool {
        match self.kind() {
            EncKind::Utf8 => std::str::from_utf8(&bytes[..bytes.len().min(4)])
                .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none()),
            EncKind::MultiByte(family) => mb_unit(family, bytes).style == InvalidStyle::Incomplete,
            EncKind::Utf16 { be: true } => match bytes {
                [a] => !(0xDC..0xE0).contains(a),
                [a, _] => (0xD8..0xDC).contains(a),
                [a, _, c] => (0xD8..0xDC).contains(a) && (0xDC..0xE0).contains(c),
                _ => false,
            },
            EncKind::Utf16 { be: false } => match bytes {
                [_] => true,
                [_, b] | [_, b, _] => (0xD8..0xDC).contains(b),
                _ => false,
            },
            EncKind::Utf32 { .. } => bytes.len() < 4,
            _ => false,
        }
    }

    /// The start of the character that the byte at `at` belongs to.
    pub(crate) fn char_head(self, bytes: &[u8], at: usize) -> usize {
        if at >= bytes.len() || self.is_single_byte() {
            // The end is always between two characters, except to the
            // encodings Onigmo aligns before it looks there.
            return match self.kind() {
                EncKind::Utf16 { be: false } => at & !1,
                EncKind::Utf32 { .. } => at & !3,
                _ => at,
            };
        }
        match self.kind() {
            // Back over trail bytes with no limit, as CRuby does: in a broken
            // string a run of them belongs to whatever precedes it.
            EncKind::Utf8 => {
                let lead = bytes[..=at].iter().rposition(|b| b & 0xC0 != 0x80);
                lead.unwrap_or(0)
            }
            // The low half of a pair steps back onto the high half.
            EncKind::Utf16 { be } => {
                let unit = at & !1;
                let high = |i: usize| {
                    let byte = bytes.get(if be { i } else { i + 1 });
                    byte.is_some_and(|b| (0xD8..0xDC).contains(b))
                };
                let low = bytes
                    .get(if be { unit } else { unit + 1 })
                    .is_some_and(|b| (0xDC..0xE0).contains(b));
                if low && unit >= 2 && high(unit - 2) {
                    unit - 2
                } else {
                    unit
                }
            }
            EncKind::Utf32 { .. } => at & !3,
            // Trail bytes run back to one that cannot start a character or
            // to where the run begins, and the rest of the way is by twos:
            // Onigmo's own steps, which settle what a broken string holds.
            EncKind::MultiByte(family) if family != MbFamily::Gb18030 => {
                let head = family.run_start(bytes, at);
                let rest = &bytes[head..];
                let first = match self.needs_more(rest) {
                    true => rest.len(),
                    false => self.char_at(rest).len,
                };
                match at.checked_sub(head + first) {
                    None => head,
                    Some(beyond) => head + first + (beyond & !1),
                }
            }
            _ => gb18030_head(bytes, at),
        }
    }

    /// The start of the character that ends just before `at`.
    pub(crate) fn prev_char(self, bytes: &[u8], at: usize) -> Option<usize> {
        (at > 0).then(|| self.char_head(bytes, at - 1))
    }

    /// Whether `at` is between two characters.
    pub(crate) fn is_boundary(self, bytes: &[u8], at: usize) -> bool {
        self.char_head(bytes, at) == at
    }
}

/// The bytes of the character `cp` numbers in `enc`, for `Integer#chr` and
/// `String#<<`. A number that is no character is refused in one of CRuby's two
/// ways, and which one depends on the encoding: UTF-8 calls what lies past
/// U+10FFFF out of range, UTF-16 and UTF-32 call it invalid.
pub(crate) fn encode_codepoint(cp: i64, enc: EncodingId) -> Result<Vec<u8>, MbCodepointError> {
    let cp = u32::try_from(cp).map_err(|_| MbCodepointError::OutOfRange)?;
    let invalid = MbCodepointError::InvalidCodepoint;
    match enc.kind() {
        EncKind::Utf8 => match char::from_u32(cp) {
            Some(c) => Ok(c.to_string().into_bytes()),
            // The last two numbers stand for the bytes FE and FF in Onigmo.
            None if cp > 0x10_FFFF && cp < 0xFFFF_FFFE => Err(MbCodepointError::OutOfRange),
            None => Err(invalid),
        },
        EncKind::Ascii if cp > 0x7F => Err(invalid),
        EncKind::Ascii
        | EncKind::Latin1
        | EncKind::Binary
        | EncKind::Registered
        | EncKind::SingleByte => u8::try_from(cp).map(|byte| vec![byte]).map_err(|_| invalid),
        EncKind::MultiByte(family) => mb_codepoint_bytes(family, cp),
        EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => {
            let c = char::from_u32(cp).ok_or(invalid)?;
            Ok(crate::enc::encode_scalar(enc, c).expect("wide encodings represent every scalar"))
        }
    }
}

/// Every character of `bytes` with the offset it starts at.
pub(crate) struct CharIter<'a> {
    bytes: &'a [u8],
    enc: EncodingId,
    at: usize,
}

impl Iterator for CharIter<'_> {
    type Item = (usize, Char);

    #[inline]
    fn next(&mut self) -> Option<(usize, Char)> {
        if self.at >= self.bytes.len() {
            return None;
        }
        let c = self.enc.char_at(&self.bytes[self.at..]);
        let at = self.at;
        self.at += c.len;
        Some((at, c))
    }
}

/// The number of UTF-8 characters that BEGIN in eight bytes.
#[inline]
fn leads(word: [u8; 8]) -> usize {
    let word = u64::from_ne_bytes(word);
    let trails = (word >> 7) & !(word >> 6) & 0x0101_0101_0101_0101;
    8 - trails.count_ones() as usize
}

fn is_lead(byte: u8) -> bool {
    byte & 0xC0 != 0x80
}

/// The number of characters in sound UTF-8.
pub(crate) fn utf8_len(bytes: &[u8]) -> usize {
    let (words, rest) = bytes.as_chunks::<8>();
    words.iter().map(|w| leads(*w)).sum::<usize>() + rest.iter().filter(|b| is_lead(**b)).count()
}

/// The offset `n` characters into sound UTF-8, or how many are missing.
pub(crate) fn utf8_offset(bytes: &[u8], mut n: usize) -> Result<usize, usize> {
    let (words, _) = bytes.as_chunks::<8>();
    let mut at = 0;
    for word in words {
        let here = leads(*word);
        if here > n {
            break;
        }
        n -= here;
        at += 8;
    }
    for (i, byte) in bytes[at..].iter().enumerate() {
        if is_lead(*byte) {
            if n == 0 {
                return Ok(at + i);
            }
            n -= 1;
        }
    }
    if n == 0 { Ok(bytes.len()) } else { Err(n) }
}

pub(crate) fn char_iter(bytes: &[u8], enc: EncodingId) -> CharIter<'_> {
    CharIter { bytes, enc, at: 0 }
}
