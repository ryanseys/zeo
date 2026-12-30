//! The multibyte CJK encodings: Shift_JIS / Windows-31J, EUC-JP, GBK, Big5.
//!
//! Two layers, deliberately separate:
//! - STRUCTURE (lead/trail byte ranges, sequence lengths) is zeo's own walk,
//!   pinned to CRuby's validity model by oracle probes -- a structurally
//!   valid sequence is a real CHARACTER even when it maps to no Unicode
//!   scalar (`"\x82z"` in Shift_JIS: `valid_encoding?` true, length 1,
//!   transcoding raises `UndefinedConversionError`).
//! - MAPPING (sequence <-> Unicode) comes from encoding_rs's WHATWG tables.
//!   For Shift_JIS that means CP932/Windows-31J mappings for BOTH rows -- a
//!   documented divergence from CRuby's strict-JIS table in the NEC/IBM
//!   extension rows (see COMPATIBILITY.md).

/// Which multibyte family an encoding row belongs to -- the structural walk
/// and the encoding_rs backend hang off this.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MbFamily {
    /// Shift_JIS / Windows-31J: 1-byte ASCII + halfwidth kana (0xA1-0xDF),
    /// 2-byte lead 0x81-0x9F / 0xE0-0xFC, trail 0x40-0x7E / 0x80-0xFC.
    Sjis,
    /// EUC-JP: 2-byte lead 0xA1-0xFE, SS2 (0x8E) + 1, SS3 (0x8F) + 2,
    /// every trail 0xA1-0xFE.
    EucJp,
    /// GBK/CP936: 2-byte lead 0x81-0xFE, trail 0x40-0x7E / 0x80-0xFE.
    Gbk,
    /// Big5: 2-byte lead 0xA1-0xFE, trail 0x40-0x7E / 0xA1-0xFE.
    Big5,
    /// EUC-KR proper: 2-byte lead 0xA1-0xFE, trail 0xA1-0xFE.
    EucKr,
    /// CP949/UHC (EUC-KR's vendor superset): 2-byte lead 0x81-0xFE, trail
    /// 0x41-0x5A / 0x61-0x7A / 0x81-0xFE. Same mapping backend as EUC-KR
    /// (encoding_rs's EUC-KR IS windows-949).
    Cp949,
    /// GB18030: GBK's 2-byte form plus the 4-byte form (lead 0x81-0xFE,
    /// then 0x30-0x39, 0x81-0xFE, 0x30-0x39).
    Gb18030,
}

impl MbFamily {
    pub(crate) fn backend(self) -> &'static encoding_rs::Encoding {
        match self {
            MbFamily::Sjis => encoding_rs::SHIFT_JIS,
            MbFamily::EucJp => encoding_rs::EUC_JP,
            MbFamily::Gbk => encoding_rs::GBK,
            MbFamily::Big5 => encoding_rs::BIG5,
            MbFamily::EucKr | MbFamily::Cp949 => encoding_rs::EUC_KR,
            MbFamily::Gb18030 => encoding_rs::GB18030,
        }
    }
}

/// One structural unit of a multibyte string.
pub(crate) struct MbUnit {
    /// Byte length (1..=4 -- GB18030's four-byte form is the widest).
    pub len: usize,
    /// Structurally valid (a real character, mapped or not). A `false` unit
    /// is always a single byte: a naked non-lead byte, an invalid trail's
    /// LEAD (the trail then re-enters the walk on its own), or a lead
    /// truncated by end-of-string.
    pub valid: bool,
    /// `valid == false` refinement for CRuby's three
    /// `InvalidByteSequenceError` message forms: a lead cut off by
    /// end-of-string is "incomplete"; a lead with a wrong NEXT byte quotes
    /// that byte ("followed by"); a naked invalid byte is plain.
    pub style: InvalidStyle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InvalidStyle {
    Plain,
    /// The invalid trail byte that followed a valid lead.
    FollowedBy(u8),
    /// A valid lead truncated by end-of-string.
    Incomplete,
}

impl MbFamily {
    /// The first byte of a character longer than one.
    fn leads(self, byte: u8) -> bool {
        match self {
            MbFamily::Sjis => matches!(byte, 0x81..=0x9F | 0xE0..=0xFC),
            MbFamily::EucJp => matches!(byte, 0x8E | 0x8F | 0xA1..=0xFE),
            MbFamily::EucKr | MbFamily::Big5 => matches!(byte, 0xA1..=0xFE),
            MbFamily::Gbk | MbFamily::Cp949 | MbFamily::Gb18030 => matches!(byte, 0x81..=0xFE),
        }
    }

    /// The last byte of a character longer than one.
    fn trails(self, byte: u8) -> bool {
        match self {
            MbFamily::Sjis => matches!(byte, 0x40..=0x7E | 0x80..=0xFC),
            MbFamily::EucJp | MbFamily::EucKr => matches!(byte, 0xA1..=0xFE),
            MbFamily::Big5 => matches!(byte, 0x40..=0x7E | 0xA1..=0xFE),
            MbFamily::Gbk => matches!(byte, 0x40..=0x7E | 0x80..=0xFE),
            MbFamily::Cp949 => matches!(byte, 0x41..=0x5A | 0x61..=0x7A | 0x81..=0xFE),
            MbFamily::Gb18030 => matches!(byte, 0x30..=0x39 | 0x40..=0x7E | 0x80..=0xFE),
        }
    }

    /// Where the bytes up to `at` that can only be read from their front
    /// begin.
    pub(crate) fn run_start(self, bytes: &[u8], at: usize) -> usize {
        // The two EUCs keep trail bytes apart from single ones, so any byte
        // outside that range begins a character.
        if matches!(self, MbFamily::EucJp | MbFamily::EucKr) {
            return bytes[..=at].iter().rposition(|b| !self.trails(*b)).unwrap_or(0);
        }
        if !self.trails(bytes[at]) {
            return at;
        }
        bytes[..at].iter().rposition(|b| !self.leads(*b)).map_or(0, |i| i + 1)
    }
}

fn ok(len: usize) -> MbUnit {
    MbUnit {
        len,
        valid: true,
        style: InvalidStyle::Plain,
    }
}
fn bad(style: InvalidStyle) -> MbUnit {
    MbUnit {
        len: 1,
        valid: false,
        style,
    }
}

/// Classifies the sequence starting at `bytes[0]` (non-empty).
pub(crate) fn mb_unit(family: MbFamily, bytes: &[u8]) -> MbUnit {
    let b = bytes[0];
    if b < 0x80 {
        return ok(1);
    }
    // `need` more bytes, each one a trail.
    let follow = |need: usize| -> MbUnit {
        let there = &bytes[1..bytes.len().min(need + 1)];
        match there.iter().find(|t| !family.trails(**t)) {
            Some(t) => bad(InvalidStyle::FollowedBy(*t)),
            None if there.len() < need => bad(InvalidStyle::Incomplete),
            None => ok(need + 1),
        }
    };
    match (family, b) {
        // Halfwidth kana, and a byte the two code pages have to themselves.
        (MbFamily::Sjis, 0xA1..=0xDF) | (MbFamily::Cp949 | MbFamily::Gbk, 0x80) => ok(1),
        (MbFamily::EucJp, 0x8F) => follow(2),
        // The 4-byte form shows in the SECOND byte: a digit never trails the
        // 2-byte form.
        (MbFamily::Gb18030, 0x81..=0xFE) if matches!(bytes.get(1), Some(0x30..=0x39)) => {
            match (bytes.get(2), bytes.get(3)) {
                (Some(0x81..=0xFE), Some(0x30..=0x39)) => ok(4),
                (Some(0x81..=0xFE) | None, None) => bad(InvalidStyle::Incomplete),
                (third, _) => bad(InvalidStyle::FollowedBy(third.copied().unwrap_or_default())),
            }
        }
        _ if family.leads(b) => follow(1),
        _ => bad(InvalidStyle::Plain),
    }
}

/// The byte range of every structural unit, with its validity -- the
/// multibyte analogue of the UTF-8 walk in `StrBuf::char_ranges`.
pub(crate) fn mb_ranges(family: MbFamily, bytes: &[u8]) -> Vec<(std::ops::Range<usize>, bool)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let unit = mb_unit(family, &bytes[i..]);
        out.push((i..i + unit.len, unit.valid));
        i += unit.len;
    }
    out
}

/// Decodes ONE structurally valid sequence through the encoding_rs backend:
/// `Some(c)` for a mapped character, `None` for a valid-but-unmapped one
/// (`:undef` territory).
pub(crate) fn mb_decode_seq(family: MbFamily, seq: &[u8]) -> Option<char> {
    // `decode_without_bom_handling`: plain `decode` sniffs for BOMs and
    // could switch encodings on adversarial byte patterns.
    let (text, had_errors) = family.backend().decode_without_bom_handling(seq);
    if had_errors {
        return None;
    }
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        // A halfwidth-kana or similar decoding to more than one scalar
        // doesn't occur for these families; treat it as unmapped if it ever
        // does.
        _ => None,
    }
}

/// Encodes one scalar into the family's bytes, `None` when unrepresentable.
///
/// The DELTA is consulted before the backend, in CRuby's order: a denied
/// scalar is refused however encoding_rs maps it, then an allowed one takes
/// the bytes CRuby gives, then the backend answers. See
/// `enc::mb_encode_delta` for why the two disagree at all.
pub(crate) fn mb_encode_char(family: MbFamily, c: char) -> Option<Vec<u8>> {
    if let Some((deny, allow)) = encode_delta(family) {
        if deny.binary_search(&c).is_ok() {
            return None;
        }
        if let Ok(i) = allow.binary_search_by_key(&c, |(k, _)| *k) {
            return Some(allow[i].1.to_vec());
        }
    }
    let mut buf = [0u8; 4];
    let s: &str = c.encode_utf8(&mut buf);
    let (bytes, _, had_errors) = family.backend().encode(s);
    // The backend for EUC-KR is CP949's, which has more characters.
    if had_errors || !mb_unit(family, &bytes).valid {
        None
    } else {
        Some(bytes.into_owned())
    }
}

/// The `(deny, allow)` delta for the two families whose WHATWG encode table
/// disagrees with CRuby's. The vendor rows riding a family's walk share its
/// delta, exactly as they share its backend.
type EncodeDelta = (&'static [char], &'static [(char, &'static [u8])]);
fn encode_delta(family: MbFamily) -> Option<EncodeDelta> {
    use crate::enc::mb_encode_delta as d;
    match family {
        MbFamily::Big5 => Some((d::BIG5_DENY, d::BIG5_ALLOW)),
        MbFamily::EucJp => Some((d::EUC_JP_DENY, d::EUC_JP_ALLOW)),
        _ => None,
    }
}

/// Why `mb_codepoint_bytes` refused -- maps to CRuby's two `RangeError`
/// messages (`N out of char range` vs `invalid codepoint 0xNNNN in ENC`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MbCodepointError {
    OutOfRange,
    InvalidCodepoint,
}

/// `Integer#chr(enc)` / `String#<<(Integer)` for a multibyte encoding: the
/// codepoint IS the character's byte sequence read as a big-endian number
/// (CRuby's model -- `0x82A0.chr(Shift_JIS)` is the two bytes 82 A0).
/// A value too long for the family is `OutOfRange`; any other that is no
/// character is `InvalidCodepoint`.
pub fn mb_codepoint_bytes(family: MbFamily, cp: u32) -> Result<Vec<u8>, MbCodepointError> {
    if cp <= 0x7F {
        return Ok(vec![cp as u8]);
    }
    let mut bytes: Vec<u8> = cp
        .to_be_bytes()
        .into_iter()
        .skip_while(|b| *b == 0)
        .collect();
    if bytes.is_empty() {
        bytes.push(0);
    }
    let longest = match family {
        MbFamily::Gb18030 => 4,
        MbFamily::EucJp => 3,
        _ => 2,
    };
    if bytes.len() > longest {
        return Err(MbCodepointError::OutOfRange);
    }
    let unit = mb_unit(family, &bytes);
    if unit.valid && unit.len == bytes.len() {
        Ok(bytes)
    } else {
        Err(MbCodepointError::InvalidCodepoint)
    }
}
