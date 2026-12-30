//! Where one character ends in a run of bytes that may stop mid-character --
//! `rb_enc_precise_mbclen`, for a reader that can fetch more.

use crate::encoding::{EncKind, EncodingId};

/// What the bytes at a position begin with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CharAt {
    /// A character of this many bytes.
    Found(usize),
    /// The start of one, cut short.
    Partial,
    /// Bytes no character begins with; this many stand for one broken one.
    Broken(usize),
}

pub(super) fn char_at(bytes: &[u8], enc: EncodingId) -> CharAt {
    let Some(&lead) = bytes.first() else {
        return CharAt::Partial;
    };
    match enc.kind() {
        EncKind::Ascii if lead >= 0x80 => CharAt::Broken(1),
        EncKind::Ascii
        | EncKind::Latin1
        | EncKind::Binary
        | EncKind::Registered
        | EncKind::SingleByte => CharAt::Found(1),
        EncKind::Utf8 => utf8_at(bytes, lead),
        EncKind::MultiByte(family) => {
            use crate::enc::mb::InvalidStyle;
            let unit = crate::enc::mb::mb_unit(family, bytes);
            match unit.style {
                _ if unit.valid => CharAt::Found(unit.len),
                InvalidStyle::Incomplete => CharAt::Partial,
                _ => CharAt::Broken(1),
            }
        }
        EncKind::Utf16 { be } => {
            let unit = |at: usize| {
                let pair = bytes.get(at..at + 2)?;
                let pair = [pair[0], pair[1]];
                Some(match be {
                    true => u16::from_be_bytes(pair),
                    false => u16::from_le_bytes(pair),
                })
            };
            match (unit(0), unit(2)) {
                (None, _) | (Some(0xD800..=0xDBFF), None) => CharAt::Partial,
                (Some(0xD800..=0xDBFF), Some(0xDC00..=0xDFFF)) => CharAt::Found(4),
                (Some(0xD800..=0xDFFF), _) => CharAt::Broken(2),
                (Some(_), _) => CharAt::Found(2),
            }
        }
        EncKind::Utf32 { be } => {
            let Some(four) = bytes.first_chunk::<4>() else {
                return CharAt::Partial;
            };
            let scalar = match be {
                true => u32::from_be_bytes(*four),
                false => u32::from_le_bytes(*four),
            };
            match char::from_u32(scalar) {
                Some(_) => CharAt::Found(4),
                None => CharAt::Broken(4),
            }
        }
    }
}

fn utf8_at(bytes: &[u8], lead: u8) -> CharAt {
    // The second byte's range is what rules out surrogates, overlong forms
    // and anything past U+10FFFF.
    let (len, second) = match lead {
        0x00..=0x7F => return CharAt::Found(1),
        0xC2..=0xDF => (2, 0x80..=0xBF),
        0xE0 => (3, 0xA0..=0xBF),
        0xED => (3, 0x80..=0x9F),
        0xE1..=0xEF => (3, 0x80..=0xBF),
        0xF0 => (4, 0x90..=0xBF),
        0xF1..=0xF3 => (4, 0x80..=0xBF),
        0xF4 => (4, 0x80..=0x8F),
        _ => return CharAt::Broken(1),
    };
    for (at, b) in bytes.iter().enumerate().take(len).skip(1) {
        let fits = match at {
            1 => second.contains(b),
            _ => (0x80..=0xBF).contains(b),
        };
        if !fits {
            return CharAt::Broken(1);
        }
    }
    match bytes.len() >= len {
        true => CharAt::Found(len),
        false => CharAt::Partial,
    }
}

/// How many bytes the encoding's smallest character takes.
pub(super) fn min_len(enc: EncodingId) -> usize {
    match enc.kind() {
        EncKind::Utf16 { .. } => 2,
        EncKind::Utf32 { .. } => 4,
        _ => 1,
    }
}

/// Whether a character starts at `at`, in a run that starts on one.
pub(super) fn starts_char(run: &[u8], at: usize, enc: EncodingId) -> bool {
    match enc.kind() {
        EncKind::Utf8 => !run
            .get(at)
            .is_some_and(|b| (0x80..=0xBF).contains(b) && inside_utf8(run, at)),
        EncKind::MultiByte(_) => {
            let mut i = 0;
            while i < at {
                i += width(&run[i..], enc);
            }
            i == at
        }
        _ => at.is_multiple_of(min_len(enc)),
    }
}

/// Whether the continuation byte at `at` belongs to a character before it.
fn inside_utf8(run: &[u8], at: usize) -> bool {
    (1..=3.min(at)).any(
        |back| match char_at(&run[at - back..], crate::encoding::UTF_8) {
            CharAt::Found(n) => n > back,
            _ => false,
        },
    )
}

fn width(bytes: &[u8], enc: EncodingId) -> usize {
    match char_at(bytes, enc) {
        CharAt::Found(n) | CharAt::Broken(n) => n,
        CharAt::Partial => bytes.len().max(1),
    }
}

/// Whether `run` ends in the middle of a character.
pub(super) fn ends_partial(run: &[u8], enc: EncodingId) -> bool {
    match enc.kind() {
        EncKind::Utf8 => (1..=3.min(run.len()))
            .any(|back| char_at(&run[run.len() - back..], enc) == CharAt::Partial),
        EncKind::MultiByte(_) | EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => {
            let mut i = 0;
            while i < run.len() {
                if char_at(&run[i..], enc) == CharAt::Partial {
                    return true;
                }
                i += width(&run[i..], enc);
            }
            false
        }
        _ => false,
    }
}

/// The code point of one whole character.
pub(super) fn codepoint(bytes: &[u8], enc: EncodingId) -> i64 {
    match enc.char_at(bytes).code {
        Some(code) => i64::from(code),
        None => bytes
            .iter()
            .fold(0, |code, byte| (code << 8) | i64::from(*byte)),
    }
}
