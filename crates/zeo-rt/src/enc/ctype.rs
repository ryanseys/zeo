//! Which of an encoding's characters are letters and digits.
//!
//! `String#succ` asks this about a CODEPOINT of the encoding, not about the
//! Unicode character it stands for, and the two answers differ: CRuby calls no
//! character of a multibyte CJK encoding a letter outside ASCII, and knows none
//! at all in the DOS and Macintosh code pages. The single-byte tables here are
//! what ruby 4.1.0's `[[:alpha:]]` answers for each byte.

use crate::enc::table::{EncKind, EncodingId};

/// Which bytes from 0x80 up are letters, bit 0 being 0x80.
const LETTERS: &[(&str, u128)] = &[
    ("ISO-8859-1", 0xff7fffff_ff7fffff_04200400_00000000),
    ("ISO-8859-2", 0x7f7fffff_ff7fffff_de6ade6a_00000000),
    ("ISO-8859-3", 0x7f7efff7_ff7efff7_9e629e42_00000000),
    ("ISO-8859-4", 0x7f7fffff_ff7fffff_fe6a5e6e_00000000),
    ("ISO-8859-5", 0xdffeffff_ffffffff_ffffdffe_00000000),
    ("ISO-8859-6", 0x0007ffff_07fffffe_00000000_00000000),
    ("ISO-8859-7", 0x7fffffff_fffbffff_d7400000_00000000),
    ("ISO-8859-8", 0x07ffffff_00000000_00200000_00000000),
    ("ISO-8859-9", 0xff7fffff_ff7fffff_04200400_00000000),
    ("ISO-8859-10", 0xffffffff_ffffffff_df7edf7e_00000000),
    ("ISO-8859-11", 0x0fffffff_87ffffff_fffffffe_00000000),
    ("ISO-8859-13", 0x7f7fffff_ff7fffff_85208500_00000000),
    ("ISO-8859-14", 0xffffffff_ffffffff_ffbf9d76_00000000),
    ("ISO-8859-15", 0xff7fffff_ff7fffff_75300540_00000000),
    ("ISO-8859-16", 0xffffffff_ffffffff_f71cd54e_00000000),
    ("KOI8-R", 0xffffffff_ffffffff_00080008_00000000),
    ("KOI8-U", 0xffffffff_ffffffff_20d820d8_00000000),
    ("Windows-1250", 0x7f7fffff_ff7fffff_d6288428_f400f400),
    ("Windows-1251", 0xffffffff_ffffffff_f53c852e_f401f40b),
    ("Windows-1252", 0xff7fffff_ff7fffff_04200400_d4005400),
    ("Windows-1253", 0x7fffffff_fffbffff_d7200004_00000000),
    ("Windows-1254", 0xff7fffff_ff7fffff_04200400_94001400),
    ("Windows-1257", 0x7f7fffff_ff7fffff_85208500_00000000),
    ("Windows-1256", 0x0007ffff_07fffffe_00000000_00000000),
    ("Windows-1255", 0x07ffffff_00000000_00200000_00000000),
    ("TIS-620", 0x0fffffff_87ffffff_fffffffe_00000000),
    ("Windows-874", 0x0fffffff_87ffffff_fffffffe_00000000),
];

/// Where each run of ten decimal digits begins (Unicode 18's `Nd`).
const ZEROS: &[u32] = &[
    0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66,
    0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
    0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
    0x104A0, 0x10D30, 0x10D40, 0x11066, 0x110F0, 0x11136, 0x111D0, 0x112F0, 0x11450, 0x114D0,
    0x11650, 0x116C0, 0x116D0, 0x116DA, 0x11730, 0x118E0, 0x11950, 0x11BF0, 0x11C50, 0x11D50,
    0x11DA0, 0x11DE0, 0x11F50, 0x16130, 0x16A60, 0x16AC0, 0x16B50, 0x16D70, 0x1CCF0, 0x1D7CE,
    0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6, 0x1E140, 0x1E2F0, 0x1E4F0, 0x1E5F1, 0x1E950, 0x1FBF0,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Alnum {
    Digit,
    Letter,
}

impl EncodingId {
    /// Whether the character `code` is a digit or a letter, `None` for
    /// anything else.
    pub(crate) fn alnum(self, code: u32) -> Option<Alnum> {
        if let Ok(byte) = u8::try_from(code)
            && byte.is_ascii()
        {
            return match byte {
                b'0'..=b'9' => Some(Alnum::Digit),
                b'a'..=b'z' | b'A'..=b'Z' => Some(Alnum::Letter),
                _ => None,
            };
        }
        match self.kind() {
            EncKind::Utf8 | EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => {
                let c = char::from_u32(code)?;
                let run = ZEROS.partition_point(|zero| *zero <= code);
                if code - ZEROS[run - 1] < 10 {
                    return Some(Alnum::Digit);
                }
                c.is_alphabetic().then_some(Alnum::Letter)
            }
            EncKind::Latin1 | EncKind::SingleByte => {
                let bit = code.checked_sub(0x80).filter(|bit| *bit < 128)?;
                let (_, letters) = LETTERS.iter().find(|(name, _)| *name == self.name())?;
                (letters >> bit & 1 == 1).then_some(Alnum::Letter)
            }
            _ => None,
        }
    }
}
