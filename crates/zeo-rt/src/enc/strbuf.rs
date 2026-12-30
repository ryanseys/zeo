//! [`StrBuf`]: a Ruby string's payload -- raw bytes plus the encoding that
//! says how to read them, with the lazily-computed coderange cache.

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;

use crate::enc::coderange::{CodeRange, compute_coderange};
use crate::enc::table::{EncKind, EncodingId, UTF_8};
use crate::enc::walk::{char_iter, utf8_len, utf8_offset};

/// A Ruby string's contents: raw `bytes` interpreted through `enc`, with a
/// lazily-computed `coderange` cache. The `Cell` is sound because every
/// `StrBuf` lives behind the `Freezable` mutex (see `collections::RStr`), so
/// the interior mutation is never concurrent.
pub struct StrBuf {
    bytes: Bytes,
    enc: EncodingId,
    coderange: Cell<CodeRange>,
}

/// The byte storage, copy-on-write: a string built from a program's
/// `.rodata` literal BORROWS it (`Ro`) until the first mutation promotes
/// it to its own `Vec` (`Owned`). The field is private to this module and
/// every `&mut` path goes through [`Bytes::owned`], so a mutation that
/// misses the promotion is a compile error, not a bug.
///
/// `Deref<Target = [u8]>` keeps every read site spelling `self.bytes[..]`
/// / `.len()` / `.get(i)` unchanged.
#[derive(Clone)]
enum Bytes {
    /// Borrowed program bytes. `'static` holds for AOT `.rodata` by
    /// construction, and for JIT/eval literals through the
    /// `EvalProgram` process-lifetime contract (compiled units are never
    /// unloaded).
    Ro(&'static [u8]),
    Owned(Vec<u8>),
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            Bytes::Ro(b) => b,
            Bytes::Owned(v) => v,
        }
    }
}

impl Bytes {
    /// The writable `Vec`, promoting a read-only borrow by copying it --
    /// the COW seam every mutator below goes through.
    #[inline(always)]
    fn owned(&mut self) -> &mut Vec<u8> {
        if !matches!(self, Bytes::Owned(_)) {
            self.promote();
        }
        match self {
            Bytes::Owned(v) => v,
            Bytes::Ro(_) => unreachable!("just promoted"),
        }
    }

    #[cold]
    #[inline(never)]
    fn promote(&mut self) {
        if let Bytes::Ro(b) = self {
            *self = Bytes::Owned(b.to_vec());
        }
    }
}

/// [`StrBuf::chars`]'s iterator: a plain borrow of the bytes whenever they
/// are directly readable as UTF-8 ([`StrBuf::as_str`]), and the converted
/// `Vec<char>` only where a conversion actually happens.
#[derive(Clone)]
pub enum Chars<'a> {
    Borrowed(std::str::Chars<'a>),
    Owned(std::vec::IntoIter<char>),
}

impl Iterator for Chars<'_> {
    type Item = char;

    #[inline]
    fn next(&mut self) -> Option<char> {
        match self {
            Chars::Borrowed(i) => i.next(),
            Chars::Owned(i) => i.next(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Chars::Borrowed(i) => i.size_hint(),
            Chars::Owned(i) => i.size_hint(),
        }
    }
}

impl DoubleEndedIterator for Chars<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<char> {
        match self {
            Chars::Borrowed(i) => i.next_back(),
            Chars::Owned(i) => i.next_back(),
        }
    }
}

impl StrBuf {
    /// The everyday constructor: a UTF-8 `String` (Ruby's default script
    /// encoding). Keeps `collections::string_new`'s signature unchanged so
    /// no codegen emission site has to move.
    pub fn from_utf8(s: String) -> StrBuf {
        StrBuf {
            bytes: Bytes::Owned(s.into_bytes()),
            enc: UTF_8,
            coderange: Cell::new(CodeRange::Unknown),
        }
    }

    /// Raw bytes tagged with an explicit encoding -- how `String#b`,
    /// `force_encoding`, IO reads, and `\xNN`-bearing literals build strings.
    pub fn from_bytes(bytes: Vec<u8>, enc: EncodingId) -> StrBuf {
        StrBuf {
            bytes: Bytes::Owned(bytes),
            enc,
            coderange: Cell::new(CodeRange::Unknown),
        }
    }

    /// A read-only borrow of program bytes -- the non-frozen string
    /// LITERAL's constructor. No copy until the first mutation promotes
    /// (see [`Bytes`]); a literal that is never mutated never allocates
    /// its bytes at all.
    pub fn from_static(bytes: &'static [u8], enc: EncodingId) -> StrBuf {
        StrBuf {
            bytes: Bytes::Ro(bytes),
            enc,
            coderange: Cell::new(CodeRange::Unknown),
        }
    }

    pub fn encoding(&self) -> EncodingId {
        self.enc
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The bytes, writable IN PLACE -- the length cannot change, so no
    /// caller can invalidate a window someone else holds.
    ///
    /// The coderange cache is dropped, because a byte write can turn a
    /// 7-bit string into a broken one and nothing else here would notice.
    /// `IO::Buffer.for` is the only caller: CRuby's buffer really aliases
    /// its string's storage, and this is what lets zeo's share one too.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        self.coderange.set(CodeRange::Unknown);
        self.bytes.owned().as_mut_slice()
    }

    pub fn bytesize(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    #[inline]
    pub fn coderange(&self) -> CodeRange {
        match self.coderange.get() {
            CodeRange::Unknown => self.scan_coderange(),
            known => known,
        }
    }

    #[inline(never)]
    fn scan_coderange(&self) -> CodeRange {
        let found = compute_coderange(&self.bytes, self.enc);
        self.coderange.set(found);
        found
    }

    pub fn ascii_only(&self) -> bool {
        self.coderange() == CodeRange::SevenBit
    }

    pub fn valid_encoding(&self) -> bool {
        self.coderange() != CodeRange::Broken
    }

    /// Retags the bytes without touching them (`String#force_encoding`) --
    /// only the interpretation changes, so the coderange is invalidated.
    pub fn set_encoding(&mut self, enc: EncodingId) {
        self.enc = enc;
        self.coderange.set(CodeRange::Unknown);
    }

    /// An always-succeeding UTF-8 rendering for display/`to_s`-style
    /// contexts. Honors the encoding: Latin-1 high bytes become their real
    /// codepoints (`0xE9` -> `é`); UTF-8/ASCII pass through; anything
    /// undecodable is replaced with U+FFFD.
    pub fn to_utf8_lossy(&self) -> Cow<'_, str> {
        match self.enc.kind() {
            EncKind::Utf8 | EncKind::Ascii => String::from_utf8_lossy(&self.bytes),
            EncKind::Latin1 | EncKind::Binary | EncKind::Registered => {
                if self.ascii_only() {
                    // Reuse the borrow when it's plain ASCII.
                    String::from_utf8_lossy(&self.bytes)
                } else {
                    Cow::Owned(self.bytes.iter().map(|b| *b as char).collect())
                }
            }
            EncKind::SingleByte => {
                if self.ascii_only() {
                    String::from_utf8_lossy(&self.bytes)
                } else {
                    let table = self.enc.single_byte_table();
                    Cow::Owned(
                        self.bytes
                            .iter()
                            .map(|b| table.decode(*b).unwrap_or('\u{FFFD}'))
                            .collect(),
                    )
                }
            }
            EncKind::MultiByte(family) => {
                if self.ascii_only() {
                    String::from_utf8_lossy(&self.bytes)
                } else {
                    let mut out = String::with_capacity(self.bytes.len());
                    for (r, valid) in crate::enc::mb::mb_ranges(family, &self.bytes) {
                        let seq = &self.bytes[r];
                        match valid
                            .then(|| crate::enc::mb::mb_decode_seq(family, seq))
                            .flatten()
                        {
                            Some(c) => out.push(c),
                            None => out.push('\u{FFFD}'),
                        }
                    }
                    Cow::Owned(out)
                }
            }
            EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => {
                let w = crate::enc::wide::wide_of(self.enc.kind()).expect("wide kind");
                Cow::Owned(
                    crate::enc::wide::wide_ranges(w, &self.bytes)
                        .into_iter()
                        .map(|(_, scalar, _)| scalar.unwrap_or('\u{FFFD}'))
                        .collect(),
                )
            }
        }
    }

    /// The bytes as `&str`, when they can be read as UTF-8 with no
    /// conversion at all: a UTF-8/US-ASCII string whose content is valid, or
    /// any encoding whose content is 7-bit. The answer comes off the cached
    /// coderange, so asking is O(1) after the first coderange computation.
    pub fn as_str(&self) -> Option<&str> {
        let direct = match self.enc.kind() {
            EncKind::Utf8 => self.valid_encoding(),
            _ => self.ascii_only(),
        };
        if !direct {
            return None;
        }
        debug_assert!(std::str::from_utf8(&self.bytes).is_ok());
        // SAFETY: the coderange just vouched for the bytes -- `Valid` under
        // UTF-8 is well-formed UTF-8, and `SevenBit` under any encoding is
        // pure ASCII, which is well-formed UTF-8 too.
        Some(unsafe { std::str::from_utf8_unchecked(&self.bytes) })
    }

    /// The characters of the string in order -- encoding-aware, mirroring
    /// `str::chars()` so `.chars().count()`/`.map()`/`.collect()` call sites
    /// keep working. Invalid sequences surface as U+FFFD so callers never
    /// panic. Borrows straight off the bytes whenever [`StrBuf::as_str`]
    /// answers -- the everyday UTF-8 case allocated a `Vec<char>` per call
    /// here, on every `each_char`/`chars`-driven loop.
    pub fn chars(&self) -> Chars<'_> {
        match self.as_str() {
            Some(s) => Chars::Borrowed(s.chars()),
            None => Chars::Owned(self.to_utf8_lossy().chars().collect::<Vec<_>>().into_iter()),
        }
    }

    /// The characters as an indexable `Vec` -- for random access and splice
    /// (`String#[]`/`[]=`), where an iterator won't do.
    pub fn char_vec(&self) -> Vec<char> {
        self.to_utf8_lossy().chars().collect()
    }

    /// The BYTE RANGE of each character, in order. A malformed byte counts as
    /// a character of its own. For one position, ask [`StrBuf::char_offset`]
    /// or [`StrBuf::char_span`], which build no list.
    pub fn char_ranges(&self) -> Vec<Range<usize>> {
        char_iter(&self.bytes, self.enc)
            .map(|(at, c)| at..at + c.len)
            .collect()
    }

    /// Whether a character index IS a byte index here, so indexing and slicing
    /// need no boundary scan at all: true for every single-byte encoding, and
    /// for the multibyte ones whenever the content is 7-bit.
    ///
    /// `char_ranges` walks the WHOLE string, so a loop doing `s[i]` over
    /// `s.length` was quadratic -- `bm_template` spent a quarter of its time
    /// there. The coderange this consults is computed once and cached.
    #[inline]
    pub(crate) fn byte_per_char(&self) -> bool {
        // The usual answer, without asking the encoding: a string in one that is
        // not ASCII-compatible is never 7-bit.
        self.coderange.get() == CodeRange::SevenBit || self.is_byte_per_char()
    }

    fn is_byte_per_char(&self) -> bool {
        match self.enc.kind() {
            EncKind::Ascii
            | EncKind::Latin1
            | EncKind::Binary
            | EncKind::Registered
            | EncKind::SingleByte => true,
            EncKind::Utf8 | EncKind::MultiByte(_) => self.ascii_only(),
            EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => false,
        }
    }

    /// The byte offset `n` characters on from byte `from`, or how many
    /// characters short of that the string ends.
    fn advance(&self, from: usize, n: usize) -> Result<usize, usize> {
        let rest = &self.bytes[from..];
        if self.byte_per_char() {
            return match n.checked_sub(rest.len()) {
                None | Some(0) => Ok(from + n),
                Some(short) => Err(short),
            };
        }
        if self.enc.kind() == EncKind::Utf8 && self.valid_encoding() {
            return utf8_offset(rest, n).map(|at| from + at);
        }
        let mut at = 0;
        for left in (1..=n).rev() {
            if at == rest.len() {
                return Err(left);
            }
            at += self.enc.char_at(&rest[at..]).len;
        }
        Ok(from + at)
    }

    /// The byte offset character `n` starts at -- the length for the one just
    /// past the last, `None` beyond that.
    pub(crate) fn char_offset(&self, n: usize) -> Option<usize> {
        self.advance(0, n).ok()
    }

    /// The bytes of the `len` characters from character `start`, which counts
    /// from the end when negative. `len` is cut to what there is; `None` means
    /// the start is outside the string.
    pub(crate) fn char_span(&self, start: i64, len: i64) -> Option<Range<usize>> {
        let len = usize::try_from(len).ok()?;
        if self.byte_per_char() {
            let size = self.bytes.len();
            let from = match start {
                0.. => usize::try_from(start).ok().filter(|&n| n <= size)?,
                _ => size.checked_sub(usize::try_from(start.unsigned_abs()).ok()?)?,
            };
            return Some(from..from + len.min(size - from));
        }
        let from = match usize::try_from(start) {
            Ok(n) => self.char_offset(n)?,
            Err(_) => {
                let back = usize::try_from(start.unsigned_abs()).ok()?;
                // Near the end of a sound string it is quicker to walk back
                // than to count all of it.
                if back < self.bytes.len() / 32 && self.valid_encoding() {
                    let mut at = self.bytes.len();
                    for _ in 0..back {
                        at = self.enc.prev_char(&self.bytes, at)?;
                    }
                    at
                } else {
                    self.char_offset(self.char_len().checked_sub(back)?)?
                }
            }
        };
        let to = self.advance(from, len).unwrap_or(self.bytes.len());
        Some(from..to)
    }

    /// The number of characters before byte `at`.
    pub(crate) fn chars_before(&self, at: usize) -> usize {
        let head = &self.bytes[..at];
        if self.byte_per_char() {
            return at;
        }
        if self.enc.kind() == EncKind::Utf8 && self.valid_encoding() {
            return utf8_len(head);
        }
        char_iter(head, self.enc).count()
    }

    /// A stretch of the bytes as a string of its own, same encoding.
    pub(crate) fn part(&self, range: Range<usize>) -> StrBuf {
        let part = StrBuf::from_bytes(self.bytes[range].to_vec(), self.enc);
        if self.coderange.get() == CodeRange::SevenBit {
            part.coderange.set(CodeRange::SevenBit);
        }
        part
    }

    /// The `i`-th character (negative counts from the end) as its OWN
    /// same-encoding string, or `None` when out of range.
    pub fn char_at(&self, i: i64) -> Option<StrBuf> {
        let span = self.char_span(i, 1)?;
        (!span.is_empty()).then(|| self.part(span))
    }

    /// The substring of `len` characters starting at char `start` (negative
    /// counts from the end), same encoding -- `None` when `start` is out of
    /// range. Clamps `len` to the end.
    pub fn char_substr(&self, start: i64, len: i64) -> Option<StrBuf> {
        self.char_span(start, len).map(|span| self.part(span))
    }

    /// The string reversed by CHARACTER (multibyte-safe), same encoding.
    pub fn reversed(&self) -> StrBuf {
        let mut bytes = Vec::with_capacity(self.bytes.len());
        if self.byte_per_char() {
            bytes.extend(self.bytes.iter().rev());
        } else if let Some(text) = self.sound_utf8() {
            let mut end = text.len();
            for (at, _) in text.char_indices().rev() {
                bytes.extend_from_slice(&self.bytes[at..end]);
                end = at;
            }
        } else {
            for r in self.char_ranges().into_iter().rev() {
                bytes.extend_from_slice(&self.bytes[r]);
            }
        }
        StrBuf::from_bytes(bytes, self.enc)
    }

    /// The text of a UTF-8 string that is sound.
    fn sound_utf8(&self) -> Option<&str> {
        let utf8 = self.enc == UTF_8 && self.valid_encoding();
        utf8.then(|| std::str::from_utf8(&self.bytes).ok()).flatten()
    }

    pub fn char_len(&self) -> usize {
        if self.byte_per_char() {
            return self.bytes.len();
        }
        self.chars_before(self.bytes.len())
    }

    /// The string's whole content replaced by a splice: `with`'s bytes in
    /// place of `range`, under the encoding the two agree on.
    pub(crate) fn splice(&mut self, range: Range<usize>, with: &[u8], enc: EncodingId) {
        self.bytes.owned().splice(range, with.iter().copied());
        self.enc = enc;
        self.coderange.set(CodeRange::Unknown);
    }

    /// The string cut down to one stretch of itself.
    pub(crate) fn keep(&mut self, range: Range<usize>) {
        let bytes = self.bytes.owned();
        bytes.truncate(range.end);
        bytes.drain(..range.start);
        if self.coderange.get() != CodeRange::SevenBit {
            self.coderange.set(CodeRange::Unknown);
        }
    }

    /// Appends `other`'s raw bytes under CRuby's concatenation-compatibility
    /// rule (see `compat_concat_enc`), adopting the negotiated encoding.
    /// `Err(IncompatibleEncodings)` is the incompatible case, receiver left
    /// untouched -- the caller raises `Encoding::CompatibilityError` (this
    /// crate keeps `Signal` out of the encoding layer).
    pub fn push_buf(&mut self, other: &StrBuf) -> Result<(), IncompatibleEncodings> {
        let enc = compat_concat_enc(self, other).ok_or(IncompatibleEncodings)?;
        // Joining strings that are sound in one encoding gives a sound string,
        // so a coderange already known here stays known: a loop that appends
        // and then indexes must not scan the whole string on every turn.
        let coderange = match self.coderange.get() {
            CodeRange::SevenBit => other.coderange(),
            CodeRange::Valid if enc == self.enc && other.valid_encoding() => CodeRange::Valid,
            _ => CodeRange::Unknown,
        };
        self.bytes.owned().extend_from_slice(other.bytes());
        self.enc = enc;
        self.coderange.set(coderange);
        Ok(())
    }

    /// Appends valid UTF-8 text; resets the coderange cache.
    pub fn push_str(&mut self, s: &str) {
        self.bytes.owned().extend_from_slice(s.as_bytes());
        self.coderange.set(CodeRange::Unknown);
    }

    /// Appends raw bytes; resets the coderange cache.
    pub fn push_bytes(&mut self, b: &[u8]) {
        self.bytes.owned().extend_from_slice(b);
        self.coderange.set(CodeRange::Unknown);
    }

    /// Replaces the contents with fresh UTF-8 text, keeping the current
    /// encoding tag (the common `*guard = new_string` mutation).
    pub fn replace_utf8(&mut self, s: String) {
        self.bytes = Bytes::Owned(s.into_bytes());
        self.coderange.set(CodeRange::Unknown);
    }

    /// Replaces both the bytes and the encoding (`String#encode!`, IO
    /// re-tagging).
    pub fn replace_bytes(&mut self, bytes: Vec<u8>, enc: EncodingId) {
        self.bytes = Bytes::Owned(bytes);
        self.enc = enc;
        self.coderange.set(CodeRange::Unknown);
    }

    /// `push_buf`'s decision as a dry run: the encoding a concatenation of
    /// `self` and `other` would produce, `None` for the incompatible pair.
    pub fn concat_enc_with(&self, other: &StrBuf) -> Option<EncodingId> {
        compat_concat_enc(self, other)
    }

    /// The `(bytes, encoding-tag)` a Hash key / `eql?` comparison uses.
    /// Ruby's rule: two strings are the same key iff their bytes match AND
    /// they're encoding-compatible -- and an ASCII-only string is compatible
    /// with EVERY encoding, as an empty one does. So an ascii-only string gets the shared tag `0`
    /// (encoding-agnostic), and any other string gets `enc + 1`, making
    /// `"abc"` one key across encodings while `"caf\xe9"` in UTF-8 vs
    /// Latin-1 are distinct keys.
    pub fn hash_key_tag(&self) -> u8 {
        if self.is_empty() || self.ascii_only() { 0 } else { self.enc.0 + 1 }
    }

    /// One byte, or `None` past the end (`String#getbyte`).
    pub fn getbyte(&self, i: usize) -> Option<u8> {
        self.bytes.get(i).copied()
    }

    /// Sets one byte in place (`String#setbyte`); resets the coderange.
    pub fn setbyte(&mut self, i: usize, b: u8) {
        self.bytes.owned()[i] = b;
        self.coderange.set(CodeRange::Unknown);
    }
}

impl Clone for StrBuf {
    fn clone(&self) -> StrBuf {
        StrBuf {
            bytes: self.bytes.clone(),
            enc: self.enc,
            coderange: Cell::new(self.coderange.get()),
        }
    }
}

/// CRuby's `rb_enc_compatible` for CONCATENATION. Equal encodings are
/// trivially compatible. An EMPTY side defers to the other (right first, so
/// two empties keep the left's encoding) -- the only door through which a
/// non-ASCII-compatible encoding (UTF-16/32) mixes with anything else;
/// otherwise two ASCII-compatible sides negotiate: a 7-bit (`ascii_only`)
/// side adopts the OTHER side's encoding, right side checked first so the
/// LEFT wins when both are 7-bit. All oracle-verified: `usascii + "y"` is
/// US-ASCII, `"y" + usascii` is UTF-8, `"abc" + binary_high` is BINARY,
/// `utf16 + ""` is UTF-16LE, `empty_utf16 + "abc"` is UTF-8, and
/// `utf16_nonempty + "b"` is the `Encoding::CompatibilityError` (`None`).
pub fn compat_concat_enc(left: &StrBuf, right: &StrBuf) -> Option<EncodingId> {
    if left.enc == right.enc {
        return Some(left.enc);
    }
    if right.is_empty() {
        return Some(left.enc);
    }
    if left.is_empty() {
        // An ASCII-COMPATIBLE empty receiver keeps its own encoding when the
        // addition is 7-bit (`"".b << "abc"` stays BINARY); it adopts the
        // right's only when the right actually needs it. The right's own
        // ascii-compatibility matters too: a UTF-16 `"ab"` is all 7-bit
        // BYTES, and ruby still hands its encoding over.
        if left.enc.ascii_compatible() && right.enc.ascii_compatible() && right.ascii_only() {
            return Some(left.enc);
        }
        return Some(right.enc);
    }
    if !left.enc.ascii_compatible() || !right.enc.ascii_compatible() {
        return None;
    }
    if right.ascii_only() {
        Some(left.enc)
    } else if left.ascii_only() {
        Some(right.enc)
    } else {
        None
    }
}

/// `push_buf`'s refusal marker: the two buffers' encodings can't legally
/// concatenate (two differently-encoded non-7-bit strings). Carries no data
/// -- the caller re-reads both encodings for the error message.
#[derive(Debug)]
pub struct IncompatibleEncodings;

impl std::fmt::Debug for StrBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.to_utf8_lossy())
    }
}

/// `Display` renders the (lossy) text -- so `format!("{}", buf)` and the many
/// interpolation sites keep working through the swap.
impl std::fmt::Display for StrBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_utf8_lossy())
    }
}

/// String equality, CRuby's rule: same bytes AND encoding-compatible. Two
/// ASCII-only strings are compatible across encodings (both tag `0`), so
/// `"abc"` in UTF-8 equals `"abc"` in Latin-1; two high-byte strings match
/// only within the same encoding. For all-UTF-8 programs this reduces to
/// plain byte equality, so nothing observable changes from the pre-encoding
/// world.
impl PartialEq for StrBuf {
    fn eq(&self, other: &StrBuf) -> bool {
        self.bytes[..] == other.bytes[..] && self.hash_key_tag() == other.hash_key_tag()
    }
}
impl Eq for StrBuf {}
