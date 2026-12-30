//! Character selectors: `tr`, `tr_s`, `delete`, `squeeze`, `count`, and the
//! sets `strip` and its twins take since ruby 4.1. The `ruby_class!` rows stay
//! in `mod.rs` and call these by bare name.
//!
//! A selector is read as codepoints of the encoding the strings COMBINE into,
//! so a range runs in that encoding's own order and a string's characters are
//! compared and copied without a detour through Unicode.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::collections::RStr;
use crate::enc::EncodingId;

type Codes = HashSet<u32, foldhash::fast::FixedState>;

/// The Error for bytes that do not spell a character where one has to be read.
pub(super) fn invalid_bytes(enc: EncodingId) -> Signal {
    arg_error!("invalid byte sequence in {}", enc.name())
}

/// The codepoint at the front of `bytes`, and its length.
#[inline]
pub(super) fn code_at(enc: EncodingId, bytes: &[u8]) -> Result<(u32, usize), Signal> {
    let c = enc.char_at(bytes);
    match c.code {
        Some(code) => Ok((code, c.len)),
        None => Err(invalid_bytes(enc)),
    }
}

/// The members of a selector in the order it lists them: escapes undone and
/// `a-z` ranges counted out.
struct Members<'a> {
    rest: &'a [u8],
    enc: EncodingId,
    /// The member to give next and the last one of a range being counted out.
    range: Option<(u32, u32)>,
    /// The latest member given. When the source of a `tr` is longer than its
    /// replacement, the replacement's last member stands in for the rest.
    last: u32,
}

impl<'a> Members<'a> {
    fn new(bytes: &'a [u8], enc: EncodingId) -> Self {
        Members {
            rest: bytes,
            enc,
            range: None,
            last: 0,
        }
    }

    /// Opens a selector, answering whether a leading `^` negates it. A lone
    /// `^` is the character itself.
    fn selector(bytes: &'a [u8], enc: EncodingId) -> (Self, bool) {
        let mut members = Members::new(bytes, enc);
        let negated = match enc.ascii_at(bytes) {
            Some((b'^', n)) if n < bytes.len() => {
                members.rest = &bytes[n..];
                true
            }
            _ => false,
        };
        (members, negated)
    }

    /// Steps over an ASCII character that something has to follow.
    fn skip(&mut self, wanted: u8) -> bool {
        match self.enc.ascii_at(self.rest) {
            Some((byte, n)) if byte == wanted && n < self.rest.len() => {
                self.rest = &self.rest[n..];
                true
            }
            _ => false,
        }
    }

    fn code(&mut self) -> Result<u32, Signal> {
        let (code, n) = code_at(self.enc, self.rest)?;
        self.rest = &self.rest[n..];
        Ok(code)
    }

    fn next(&mut self) -> Result<Option<u32>, Signal> {
        // A range passes over numbers that are no character, such as the
        // surrogates of a Unicode encoding.
        while let Some((code, max)) = self.range {
            self.range = (code < max).then_some((code + 1, max));
            if code == max || code < 0x80 || self.enc.encode_code(code).is_some() {
                self.last = code;
                return Ok(Some(code));
            }
        }
        if self.rest.is_empty() {
            return Ok(None);
        }
        self.skip(b'\\');
        let from = self.code()?;
        self.last = from;
        if self.skip(b'-') {
            let to = self.code()?;
            if from > to {
                return Err(match (u8::try_from(from), u8::try_from(to)) {
                    (Ok(a), Ok(b)) if a < 0x80 && b < 0x80 => arg_error!(
                        "invalid range \"{}-{}\" in string transliteration",
                        a as char,
                        b as char
                    ),
                    _ => arg_error!("invalid range in string transliteration"),
                });
            }
            if from < to {
                self.range = Some((from + 1, to));
            }
        }
        Ok(Some(from))
    }
}

/// The characters that every one of a list of selectors accepts.
///
/// The codepoints below 256 are a table. Above it `included` holds what the
/// plain selectors agree on and `excluded` what the negated ones rule out, and
/// `others` is the answer for a codepoint in neither. This is CRuby's
/// `tr_setup_table` to the letter, because the way it keeps the two apart
/// shows: `"あ".delete("^a", "あ")` deletes nothing.
pub(super) struct Charset {
    low: [bool; 256],
    others: bool,
    included: Option<Codes>,
    excluded: Option<Codes>,
    /// No selector has been taken in yet.
    first: bool,
}

impl Charset {
    fn new() -> Self {
        Charset {
            low: [true; 256],
            others: true,
            included: None,
            excluded: None,
            first: true,
        }
    }

    /// Narrows the set to what `selector` also accepts.
    fn intersect(&mut self, selector: &[u8], enc: EncodingId) -> Result<(), Signal> {
        let (mut members, negated) = Members::selector(selector, enc);
        self.others &= negated;
        let counts = std::mem::take(&mut self.first) || self.included.is_some() || self.others;
        let mut low = [negated; 256];
        let mut high = None;
        while let Some(code) = members.next()? {
            match low.get_mut(code as usize) {
                Some(slot) => *slot = !negated,
                None if !counts => {}
                None if negated => {
                    self.excluded.get_or_insert_default().insert(code);
                }
                None => {
                    let high = high.get_or_insert_with(Codes::default);
                    if self
                        .included
                        .as_ref()
                        .is_none_or(|before| before.contains(&code))
                    {
                        high.insert(code);
                    }
                }
            }
        }
        for (slot, also) in self.low.iter_mut().zip(low) {
            *slot &= also;
        }
        if !negated {
            self.included = high;
        }
        Ok(())
    }

    #[inline]
    pub(super) fn contains(&self, code: u32) -> bool {
        if let Some(answer) = self.low.get(code as usize) {
            return *answer;
        }
        let excluded = || self.excluded.as_ref().is_some_and(|s| s.contains(&code));
        match &self.included {
            Some(included) if included.contains(&code) && !excluded() => true,
            Some(_) => self.others,
            None => self.others && !excluded(),
        }
    }
}

/// The set a method's selector arguments describe, and the encoding they and
/// the receiver are read in. The receiver is locked anew for each argument,
/// because converting the next one may run a `to_str`.
pub(super) fn charset(s: &RStr, args: &[RubyValue]) -> Result<(Charset, EncodingId), Signal> {
    charset_and(s, args, |_| ())
}

/// [`charset`], showing each selector to `each` once it is converted.
fn charset_and(
    s: &RStr,
    args: &[RubyValue],
    mut each: impl FnMut(&StrBuf),
) -> Result<(Charset, EncodingId), Signal> {
    let mut set = Charset::new();
    let mut enc = s.lock().encoding();
    for arg in args {
        let selector = convert::to_rstr(arg)?;
        with_both(s, &selector, |buf, selector| {
            each(selector);
            enc = common_encoding(buf, selector)?;
            set.intersect(selector.bytes(), enc)
        })?;
    }
    Ok((set, enc))
}

/// `delete`: the characters outside the set, or `None` when none is in it.
pub(super) fn delete(s: &RStr, args: &[RubyValue]) -> Result<Option<StrBuf>, Signal> {
    if s.lock().is_empty() {
        return Ok(None);
    }
    crate::builtins::check_arity(args.len(), 1, None)?;
    let (set, enc) = charset(s, args)?;
    let buf = s.lock();
    let bytes = buf.bytes();
    let ascii = enc.ascii_compatible();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let (code, n) = if ascii && byte < 0x80 {
            (u32::from(byte), 1)
        } else {
            code_at(enc, &bytes[at..])?
        };
        if !set.contains(code) {
            out.extend_from_slice(&bytes[at..at + n]);
        }
        at += n;
    }
    Ok((out.len() < bytes.len()).then(|| StrBuf::from_bytes(out, buf.encoding())))
}

/// `squeeze`: each run of one character in the set as a single one, or `None`
/// when there is no such run. No selector squeezes every character.
pub(super) fn squeeze(s: &RStr, args: &[RubyValue]) -> Result<Option<StrBuf>, Signal> {
    let mut by_byte = true;
    let (set, enc) = charset_and(s, args, |selector| by_byte &= selector.byte_per_char())?;
    let buf = s.lock();
    by_byte &= buf.byte_per_char();
    let bytes = buf.bytes();
    let ascii = enc.ascii_compatible();
    let mut out = Vec::with_capacity(bytes.len());
    let mut before = None;
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let (code, n) = if by_byte || (ascii && byte < 0x80) {
            (u32::from(byte), 1)
        } else {
            code_at(enc, &bytes[at..])?
        };
        if before != Some(code) || !set.contains(code) {
            out.extend_from_slice(&bytes[at..at + n]);
            before = Some(code);
        }
        at += n;
    }
    Ok((out.len() < bytes.len()).then(|| StrBuf::from_bytes(out, buf.encoding())))
}

pub(super) fn count(s: &RStr, args: &[RubyValue]) -> Result<i64, Signal> {
    crate::builtins::check_arity(args.len(), 1, None)?;
    let (set, enc) = charset(s, args)?;
    let buf = s.lock();
    let bytes = buf.bytes();
    let ascii = enc.ascii_compatible();
    let mut n = 0;
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let (code, len) = if ascii && byte < 0x80 {
            (u32::from(byte), 1)
        } else {
            code_at(enc, &bytes[at..])?
        };
        n += i64::from(set.contains(code));
        at += len;
    }
    Ok(n)
}

/// In place of a codepoint: the character is left alone.
const STAYS: u32 = u32::MAX;

/// What a `tr` does to each character.
struct Translation {
    /// Codepoints below 256, each with what it becomes or [`STAYS`].
    low: [u32; 256],
    /// The highest codepoint any of `low` becomes.
    highest: u32,
    high: HashMap<u32, u32, foldhash::fast::FixedState>,
    /// The source was negated: its members are left alone and every other
    /// character becomes this one. A member is then marked in `kept`.
    negated: Option<u32>,
    kept: Codes,
}

impl Translation {
    fn new(source: &[u8], replacement: &[u8], enc: EncodingId) -> Result<Self, Signal> {
        let (mut from, negated) = Members::selector(source, enc);
        let mut to = Members::new(replacement, enc);
        let mut t = Translation {
            low: [STAYS; 256],
            highest: 0,
            high: HashMap::default(),
            negated: None,
            kept: Codes::default(),
        };
        if negated {
            let mut low = [false; 256];
            while let Some(code) = from.next()? {
                match low.get_mut(code as usize) {
                    Some(kept) => *kept = true,
                    None => {
                        t.kept.insert(code);
                    }
                }
            }
            while to.next()?.is_some() {}
            t.low = low.map(|kept| if kept { STAYS } else { to.last });
            t.highest = to.last;
            t.negated = Some(to.last);
            return Ok(t);
        }
        while let Some(code) = from.next()? {
            // Past its end the replacement keeps giving its last member.
            let into = to.next()?.unwrap_or(to.last);
            match t.low.get_mut(code as usize) {
                Some(slot) => {
                    *slot = into;
                    t.highest = t.highest.max(into);
                }
                None => {
                    t.high.insert(code, into);
                }
            }
        }
        Ok(t)
    }

    #[inline]
    fn of(&self, code: u32) -> Option<u32> {
        match self.low.get(code as usize) {
            Some(into) => (*into != STAYS).then_some(*into),
            None => match self.negated {
                Some(into) => (!self.kept.contains(&code)).then_some(into),
                None => self.high.get(&code).copied(),
            },
        }
    }
}

/// `tr`, and `tr_s` when `squeeze`: the translated string, or `None` when no
/// character matched. An empty replacement deletes instead.
pub(super) fn tr(
    s: &RStr,
    source: &RubyValue,
    replacement: &RubyValue,
    squeeze: bool,
) -> Result<Option<StrBuf>, Signal> {
    let source_str = convert::to_rstr(source)?;
    let replacement = convert::to_rstr(replacement)?;
    if s.lock().is_empty() {
        return Ok(None);
    }
    if replacement.lock().is_empty() {
        return delete(s, &[RubyValue::Str(source_str)]);
    }
    let from_enc = with_both(s, &source_str, common_encoding)?;
    let to_enc = with_both(s, &replacement, common_encoding)?;
    let enc = if from_enc == to_enc {
        from_enc
    } else {
        with_both(&source_str, &replacement, common_encoding)?
    };
    let translation = with_both(&source_str, &replacement, |source, replacement| {
        Translation::new(source.bytes(), replacement.bytes(), enc)
    })?;

    let buf = s.lock();
    let bytes = buf.bytes();
    // The everyday case: one byte in, one byte out. Nothing is decoded then,
    // so a broken US-ASCII string is not refused.
    let by_byte = enc.is_single_byte() || (buf.byte_per_char() && translation.high.is_empty());
    if !squeeze && by_byte {
        let one_byte =
            |into: &u32| *into == STAYS || enc.encode_code(*into).is_some_and(|c| c.len() == 1);
        if enc.is_single_byte()
            || translation.highest < 0x80 && enc.ascii_compatible()
            || translation.low.iter().all(one_byte)
        {
            let mut changed = false;
            let out = bytes.iter().map(|b| match translation.low[*b as usize] {
                STAYS => *b,
                into => {
                    changed = true;
                    into as u8
                }
            });
            let out: Vec<u8> = out.collect();
            return Ok(changed.then(|| StrBuf::from_bytes(out, enc)));
        }
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut before = None;
    let mut at = 0;
    let put = |code: u32, out: &mut Vec<u8>| -> Result<(), Signal> {
        if code < 0x80 && enc.ascii_compatible() {
            out.push(code as u8);
            return Ok(());
        }
        let Some(bytes) = enc.encode_code(code) else {
            return Err(arg_error!("invalid character in {}", enc.name()));
        };
        out.extend_from_slice(&bytes);
        Ok(())
    };
    // A negated `tr_s` whose members are all below 256 leaves what is above
    // alone, as it does in CRuby. `tr` replaces it.
    let ascii = from_enc.ascii_compatible();
    let low_only = squeeze && translation.negated.is_some() && translation.kept.is_empty();
    while at < bytes.len() {
        let (code, n) = match bytes[at] {
            byte @ ..0x80 if ascii => (u32::from(byte), 1),
            _ => code_at(from_enc, &bytes[at..])?,
        };
        let into = if low_only && code > 0xFF {
            None
        } else {
            translation.of(code)
        };
        match into {
            Some(into) => {
                changed = true;
                if !squeeze || before != Some(into) {
                    put(into, &mut out)?;
                }
                before = Some(into);
            }
            None => {
                if enc == from_enc {
                    out.extend_from_slice(&bytes[at..at + n]);
                } else {
                    let start = out.len();
                    put(code, &mut out)?;
                    // CRuby counts a string whose characters read otherwise
                    // in the new encoding as changed. Its `tr_s` has moved on
                    // by then and compares against the NEXT character.
                    let read = if squeeze { at + n } else { at };
                    let mut there = bytes[read..].iter().copied().chain(std::iter::repeat(0));
                    changed |= out[start..].iter().any(|b| Some(*b) != there.next());
                }
                before = None;
            }
        }
        at += n;
    }
    Ok(changed.then(|| StrBuf::from_bytes(out, enc)))
}

/// `tr(pairs)`: each character that is a key becomes the key's whole value.
pub(super) fn tr_pairs(s: &RStr, pairs: &RubyValue) -> Result<Option<StrBuf>, Signal> {
    let husk = match pairs {
        RubyValue::Object(o) => o.builtin_payload(),
        _ => None,
    };
    let RubyValue::Hash(pairs) = husk.as_ref().unwrap_or(pairs) else {
        return Err(type_error!(
            "wrong argument type {} (expected Hash)",
            crate::builtins::check_type_name(pairs)
        ));
    };
    refuse_broken(s)?;
    let entries: Vec<(RubyValue, RubyValue)> = pairs
        .lock()
        .iter()
        .map(|(_, (k, v))| (k.clone(), v.clone()))
        .collect();
    if entries.is_empty() || s.lock().is_empty() {
        return Ok(None);
    }
    let entries: Vec<(RStr, RStr)> = entries
        .iter()
        .map(|(k, v)| Ok((convert::to_rstr(k)?, convert::to_rstr(v)?)))
        .collect::<Result<_, Signal>>()?;
    refuse_broken(s)?;

    // Every string joins the encoding the ones before it agreed on.
    let mut agreed = s.lock().clone();
    let mut map: HashMap<u32, Vec<u8>, foldhash::fast::FixedState> = HashMap::default();
    for (key, value) in &entries {
        refuse_broken(key)?;
        refuse_broken(value)?;
        if key.lock().char_len() != 1 {
            return Err(arg_error!("keys must be of size 1"));
        }
        for part in [key, value] {
            let part = part.lock();
            if agreed.push_buf(&part).is_err() {
                return Err(concat_incompat(&agreed, &part));
            }
        }
    }
    let enc = agreed.encoding();
    for (key, value) in &entries {
        let (code, _) = code_at(enc, key.lock().bytes())?;
        map.insert(code, value.lock().bytes().to_vec());
    }

    let buf = s.lock();
    let bytes = buf.bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut at = 0;
    while at < bytes.len() {
        let (code, n) = code_at(enc, &bytes[at..])?;
        match map.get(&code) {
            Some(value) => {
                changed = true;
                out.extend_from_slice(value);
            }
            None => out.extend_from_slice(&bytes[at..at + n]),
        }
        at += n;
    }
    Ok(changed.then(|| StrBuf::from_bytes(out, enc)))
}

/// Whether `strip` removes a character when it was given no selectors: ASCII
/// whitespace and NUL.
fn is_blank(code: u32) -> bool {
    matches!(code, 0 | 0x09..=0x0D | 0x20)
}

/// Which ends a `strip` works on.
#[derive(Clone, Copy)]
pub(super) struct Ends {
    pub left: bool,
    pub right: bool,
}

/// `strip`, `lstrip` and `rstrip`: what is left of the string, or `None` when
/// nothing comes off.
pub(super) fn strip(s: &RStr, args: &[RubyValue], ends: Ends) -> Result<Option<StrBuf>, Signal> {
    let set = match args {
        [] => None,
        _ => Some(charset(s, args)?.0),
    };
    if set.is_none() {
        let buf = s.lock();
        // A blank byte at either end of such a string is a whole character.
        if buf.ascii_only() || buf.encoding() == crate::enc::UTF_8 && buf.valid_encoding() {
            let bytes = buf.bytes();
            let stays = |b: &u8| !is_blank(u32::from(*b));
            let start = if ends.left {
                bytes.iter().position(stays)
            } else {
                Some(0)
            };
            let start = start.unwrap_or(bytes.len());
            let end = if ends.right {
                bytes.iter().rposition(stays).map_or(0, |at| at + 1)
            } else {
                bytes.len()
            };
            let end = end.max(start);
            let whole = start == 0 && end == bytes.len();
            return Ok((!whole).then(|| buf.part(start..end)));
        }
    }
    let goes = |code: u32| {
        set.as_ref()
            .map_or_else(|| is_blank(code), |set| set.contains(code))
    };
    let buf = s.lock();
    let (bytes, enc) = (buf.bytes(), buf.encoding());
    // With no selectors a byte of a single-byte encoding is never refused, not
    // even one US-ASCII has no character for.
    let read = |at: usize| match &set {
        None if enc.is_single_byte() => Ok((u32::from(bytes[at]), 1)),
        _ => code_at(enc, &bytes[at..]),
    };
    let mut start = 0;
    if ends.left {
        while start < bytes.len() {
            let (code, n) = read(start)?;
            if !goes(code) {
                break;
            }
            start += n;
        }
    }
    let mut end = bytes.len();
    if ends.right {
        // The backward scan has to find where characters begin, so unlike the
        // forward one it needs the whole string to be sound.
        let refused = if enc.is_dummy() {
            Some(format!(
                "incompatible encoding with this operation: {}",
                enc.name()
            ))
        } else if !buf.valid_encoding() {
            Some(format!("invalid byte sequence in {}", enc.name()))
        } else {
            None
        };
        if let Some(message) = refused {
            return Err(crate::dispatch::raise_error(
                "Encoding::CompatibilityError",
                message,
            ));
        }
        while end > start {
            let head = enc.prev_char(bytes, end).unwrap_or(0);
            let (code, _) = read(head)?;
            if !goes(code) {
                break;
            }
            end = head;
        }
    }
    let whole = start == 0 && end == bytes.len();
    Ok((!whole).then(|| buf.part(start..end)))
}
