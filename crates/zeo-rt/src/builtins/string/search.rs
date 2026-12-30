//! Finding one string, or a pattern, in another: `index` and its three twins,
//! `include?`, `start_with?`, `end_with?`, the two partitions and the affixes
//! `delete_prefix`/`delete_suffix` take off. The `ruby_class!` rows stay in
//! `mod.rs` and call these by bare name.
//!
//! Everything here compares bytes. A hit counts only where a character begins,
//! because the tail of one character can spell another in Shift_JIS, or half
//! of one in UTF-16.

use std::ops::Range;
use std::sync::Arc;

use memchr::memmem;

use super::*;
use crate::collections::RStr;
use crate::enc::EncodingId;
use std::borrow::Cow;

/// A new String over `buf`.
pub(super) fn new_str(buf: StrBuf) -> RubyValue {
    RubyValue::Str(crate::string_wrap(buf))
}

pub(super) fn str_or_nil(buf: Option<StrBuf>) -> RubyValue {
    buf.map_or(RubyValue::Nil, new_str)
}

/// The String that `v` is, whether it is one outright or a subclass's.
pub(super) fn as_text(v: &RubyValue) -> Option<RStr> {
    match v {
        RubyValue::Str(s) => Some(s.clone()),
        RubyValue::Object(o) => match o.builtin_payload() {
            Some(RubyValue::Str(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

/// The String an argument is or converts to. One that is a String outright is
/// borrowed, which spares a short comparison the count of another owner.
pub(super) fn str_arg(v: &RubyValue) -> Result<Cow<'_, RStr>, Signal> {
    match v {
        RubyValue::Str(s) => Ok(Cow::Borrowed(s)),
        _ => convert::to_rstr(v).map(Cow::Owned),
    }
}

/// [`str_arg`], or `None` for what does not convert.
pub(super) fn str_arg_if_any(v: &RubyValue) -> Result<Option<Cow<'_, RStr>>, Signal> {
    if let RubyValue::Str(s) = v {
        return Ok(Some(Cow::Borrowed(s)));
    }
    Ok(match convert::check_to_str(v)? {
        Some(RubyValue::Str(s)) => Some(Cow::Owned(s)),
        _ => None,
    })
}

/// Reads two strings that may be the same one. The locks are not reentrant,
/// so one string is locked once; two are locked in address order, so that
/// threads which name them the other way round cannot deadlock.
pub(super) fn with_both<T>(a: &RStr, b: &RStr, f: impl FnOnce(&StrBuf, &StrBuf) -> T) -> T {
    if Arc::ptr_eq(a, b) {
        let both = a.lock();
        return f(&both, &both);
    }
    if Arc::as_ptr(a) < Arc::as_ptr(b) {
        let (a, b) = (a.lock(), b.lock());
        f(&a, &b)
    } else {
        let b = b.lock();
        let a = a.lock();
        f(&a, &b)
    }
}

/// [`with_both`] to change the first string by the second. A string changed by
/// itself is given a copy of what it was.
pub(super) fn edit_with<T>(s: &RStr, by: &RStr, f: impl FnOnce(&mut StrBuf, &StrBuf) -> T) -> T {
    if Arc::ptr_eq(s, by) {
        let mut s = s.lock();
        let before = s.clone();
        return f(&mut s, &before);
    }
    if Arc::as_ptr(s) < Arc::as_ptr(by) {
        let mut s = s.lock();
        let by = by.lock();
        f(&mut s, &by)
    } else {
        let by = by.lock();
        let mut s = s.lock();
        f(&mut s, &by)
    }
}

/// `rb_enc_check`: the encoding two strings can be read in together.
pub(super) fn common_encoding(a: &StrBuf, b: &StrBuf) -> Result<EncodingId, Signal> {
    crate::encoding::compat_concat_enc(a, b).ok_or_else(|| concat_incompat(a, b))
}

/// The ArgumentError for a string that does not decode.
pub(super) fn refuse_broken(s: &RStr) -> Result<(), Signal> {
    let s = s.lock();
    if s.valid_encoding() {
        return Ok(());
    }
    Err(arg_error!(
        "invalid byte sequence in {}",
        s.encoding().name()
    ))
}

/// Whether byte `at` begins a character of `buf`, which is read as `enc`.
fn begins(buf: &StrBuf, enc: EncodingId, at: usize) -> bool {
    buf.byte_per_char() || enc.is_boundary(buf.bytes(), at)
}

/// Where `sub`, which is not empty, first occurs in `bytes`. The general
/// search studies `sub` first, which only a long string repays.
fn locate(bytes: &[u8], sub: &[u8]) -> Option<usize> {
    if bytes.len() > 128 {
        return memmem::find(bytes, sub);
    }
    let last = bytes.len().checked_sub(sub.len())?;
    let mut from = 0;
    while from <= last {
        let at = from + memchr::memchr(sub[0], &bytes[from..=last])?;
        if bytes[at..].starts_with(sub) {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

/// The byte offset where `sub` first occurs at or after byte `from`.
pub(super) fn find(buf: &StrBuf, sub: &StrBuf, from: usize) -> Result<Option<usize>, Signal> {
    let enc = common_encoding(buf, sub)?;
    // Part of a character is nowhere to be found, even in a string that has it.
    if !sub.valid_encoding() || from > buf.bytesize() {
        return Ok(None);
    }
    if sub.is_empty() {
        return Ok(Some(from));
    }
    let bytes = buf.bytes();
    let mut from = from;
    while let Some(hit) = locate(&bytes[from..], sub.bytes()) {
        let at = from + hit;
        if begins(buf, enc, at) {
            return Ok(Some(at));
        }
        from = at + 1;
    }
    Ok(None)
}

/// The byte offset where `sub` last occurs at or before byte `upto`.
pub(super) fn rfind(buf: &StrBuf, sub: &StrBuf, upto: usize) -> Result<Option<usize>, Signal> {
    let enc = common_encoding(buf, sub)?;
    if !sub.valid_encoding() {
        return Ok(None);
    }
    if sub.is_empty() {
        return Ok(Some(upto));
    }
    let bytes = buf.bytes();
    let Some(last) = bytes.len().checked_sub(sub.bytesize()) else {
        return Ok(None);
    };
    let mut end = upto.min(last) + sub.bytesize();
    while let Some(at) = memmem::rfind(&bytes[..end], sub.bytes()) {
        if begins(buf, enc, at) {
            return Ok(Some(at));
        }
        end = at + sub.bytesize() - 1;
    }
    Ok(None)
}

/// A pattern's match, with its groups as spans of the string's own bytes.
pub(super) struct Hit(pub crate::RMatchData);

impl Hit {
    /// Where group `n` matched, `None` for one that took no part.
    pub(super) fn span(&self, n: usize) -> Option<Range<usize>> {
        let (from, to) = self.0.groups.get(n).copied().flatten()?;
        let at = |i| crate::regexp::subject_byte_offset(&self.0.haystack, i, self.0.enc);
        Some(at(from)..at(to))
    }

    pub(super) fn whole(&self) -> Range<usize> {
        self.span(0).expect("group 0 is the whole match")
    }
}

/// `rb_reg_search`: the first match at or after byte `at`, or with `backward`
/// the last one at or before it. `$~` is set either way.
pub(super) fn search(
    s: &RStr,
    re: &crate::RRegexp,
    at: usize,
    backward: bool,
) -> Result<Option<Hit>, Signal> {
    refuse_broken(s)?;
    let (text, enc) = {
        let s = s.lock();
        (s.to_utf8_lossy().into_owned(), s.encoding())
    };
    let Some(at) = crate::regexp::subject_text_offset(&text, at, enc) else {
        crate::lastmatch::set_last_match(None);
        return Ok(None);
    };
    let found = if backward {
        crate::regexp::regexp_rmatch_at(re, &text, at, enc)?
    } else {
        crate::regexp::regexp_match_at(re, &text, at, enc)?
    };
    Ok(match found {
        RubyValue::MatchData(m) => Some(Hit(m)),
        _ => None,
    })
}

/// Hands every match in the string to `f`, left to right, as the spans of its
/// groups; `f` answers whether to go on. `$~` is nil afterwards, as it is
/// after any search that fails.
pub(super) fn each_match(
    s: &RStr,
    re: &crate::RRegexp,
    mut f: impl FnMut(&[Option<Range<usize>>]) -> Result<bool, Signal>,
) -> Result<(), Signal> {
    refuse_broken(s)?;
    let (text, enc) = {
        let s = s.lock();
        (s.to_utf8_lossy().into_owned(), s.encoding())
    };
    let mut at = 0;
    while at <= text.len() {
        let Some(groups) = crate::regexp::regexp_spans_at(re, &text, at, enc)? else {
            break;
        };
        let (from, to) = groups[0].expect("group 0 is the whole match");
        let raw = |i| crate::regexp::subject_byte_offset(&text, i, enc);
        let spans: Vec<_> = groups
            .iter()
            .map(|g| g.map(|(a, b)| raw(a)..raw(b)))
            .collect();
        if !f(&spans)? {
            break;
        }
        // An empty match is stepped past, or it would be found again.
        at = to;
        if from == to {
            at += text[to..].chars().next().map_or(1, char::len_utf8);
        }
    }
    crate::lastmatch::set_last_match(None);
    Ok(())
}

/// How an `index` counts its positions, and which way it looks.
#[derive(Clone, Copy)]
pub(super) struct Seek {
    pub bytes: bool,
    pub backward: bool,
}

/// `index`, `rindex`, `byteindex` and `byterindex`.
pub(super) fn index(
    s: &RStr,
    pattern: &RubyValue,
    start: Option<&RubyValue>,
    seek: Seek,
) -> Result<RubyValue, Signal> {
    let re = crate::regexp::as_regexp(pattern);
    let at = match start {
        None if seek.backward => {
            let buf = s.lock();
            if seek.bytes {
                on_boundary(&buf, buf.bytesize())?;
            }
            buf.bytesize()
        }
        None => 0,
        Some(v) => {
            let start = convert::to_index(v)?;
            let buf = s.lock();
            let size = if seek.bytes {
                buf.bytesize()
            } else {
                buf.char_len()
            };
            let from = if start < 0 {
                start + size as i64
            } else {
                start
            };
            let from = usize::try_from(from)
                .ok()
                .filter(|n| seek.backward || *n <= size);
            let Some(from) = from.map(|n| n.min(size)) else {
                if re.is_some() {
                    crate::lastmatch::set_last_match(None);
                }
                return Ok(RubyValue::Nil);
            };
            if seek.bytes {
                on_boundary(&buf, from)?;
                from
            } else {
                buf.char_offset(from)
                    .expect("a character count within the string")
            }
        }
    };
    let hit = match re {
        Some(re) => search(s, &re, at, seek.backward)?.map(|hit| hit.whole().start),
        None => {
            let sub = convert::to_rstr(pattern)?;
            with_both(s, &sub, |buf, sub| {
                if seek.backward {
                    rfind(buf, sub, at)
                } else {
                    find(buf, sub, at)
                }
            })?
        }
    };
    Ok(match hit {
        None => RubyValue::Nil,
        Some(at) if seek.bytes => RubyValue::Int(at as i64),
        Some(at) => RubyValue::Int(s.lock().chars_before(at) as i64),
    })
}

/// Refuses a byte offset that falls inside a character.
pub(super) fn on_boundary(buf: &StrBuf, at: usize) -> Result<(), Signal> {
    if begins(buf, buf.encoding(), at) {
        return Ok(());
    }
    Err(index_error!(
        "offset {at} does not land on character boundary"
    ))
}

/// A pattern argument: a Regexp, or a String to be found literally.
pub(super) enum Pattern {
    Regexp(crate::RRegexp),
    Text(RStr),
}

/// `get_pat_quoted`.
pub(super) fn pattern_arg(v: &RubyValue) -> Result<Pattern, Signal> {
    if let Some(re) = crate::regexp::as_regexp(v) {
        return Ok(Pattern::Regexp(re));
    }
    match convert::check_to_str(v)? {
        Some(RubyValue::Str(s)) => Ok(Pattern::Text(s)),
        _ => Err(type_error!(
            "wrong argument type {} (expected Regexp)",
            crate::builtins::check_type_name(v)
        )),
    }
}

/// `partition`, or `rpartition` when `backward`: what is before the separator,
/// the separator, and what is after it.
pub(super) fn partition(s: &RStr, sep: &RubyValue, backward: bool) -> Result<RubyValue, Signal> {
    let at = |s: &RStr| if backward { s.lock().bytesize() } else { 0 };
    let hit = match pattern_arg(sep)? {
        Pattern::Regexp(re) => search(s, &re, at(s), backward)?.map(|hit| {
            let span = hit.whole();
            let sep = new_str(s.lock().part(span.clone()));
            (span, sep)
        }),
        Pattern::Text(text) => {
            let upto = at(s);
            let hit = with_both(s, &text, |buf, sub| {
                let at = if backward {
                    rfind(buf, sub, upto)?
                } else {
                    find(buf, sub, 0)?
                };
                Ok::<_, Signal>(at.map(|at| at..at + sub.bytesize()))
            })?;
            hit.map(|span| (span, RubyValue::Str(text)))
        }
    };
    let buf = s.lock();
    let size = buf.bytesize();
    let parts = match hit {
        Some((span, sep)) => [
            new_str(buf.part(0..span.start)),
            sep,
            new_str(buf.part(span.end..size)),
        ],
        None => {
            let empty = || new_str(buf.part(0..0));
            let whole = new_str(buf.clone());
            if backward {
                [empty(), empty(), whole]
            } else {
                [whole, empty(), empty()]
            }
        }
    };
    Ok(RubyValue::Array(crate::array_new(parts.to_vec())))
}

pub(super) fn start_with(s: &RStr, args: &[RubyValue]) -> Result<bool, Signal> {
    for arg in args {
        if let Some(re) = crate::regexp::as_regexp(arg) {
            refuse_broken(s)?;
            let (text, enc) = {
                let s = s.lock();
                (s.to_utf8_lossy().into_owned(), s.encoding())
            };
            if crate::regexp::regexp_match_here(&re, &text, enc)? {
                return Ok(true);
            }
            continue;
        }
        let prefix = convert::to_rstr(arg)?;
        let starts = with_both(s, &prefix, |buf, prefix| {
            let enc = common_encoding(buf, prefix)?;
            let starts = buf.bytes().starts_with(prefix.bytes());
            let whole = prefix.is_empty() || enc.is_boundary(buf.bytes(), prefix.bytesize());
            Ok::<_, Signal>(starts && whole)
        })?;
        if starts {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn end_with(s: &RStr, args: &[RubyValue]) -> Result<bool, Signal> {
    for arg in args {
        let suffix = convert::to_rstr(arg)?;
        let ends = with_both(s, &suffix, |buf, suffix| {
            let enc = common_encoding(buf, suffix)?;
            Ok::<_, Signal>(ends_at(buf, suffix, enc).is_some())
        })?;
        if ends {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Where `suffix` begins, if it ends `buf` as whole characters.
fn ends_at(buf: &StrBuf, suffix: &StrBuf, enc: EncodingId) -> Option<usize> {
    let at = buf.bytesize().checked_sub(suffix.bytesize())?;
    let ends = suffix.is_empty() || (buf.bytes()[at..] == *suffix.bytes() && begins(buf, enc, at));
    ends.then_some(at)
}

/// What `delete_prefix` leaves, `None` when the string does not begin so.
pub(super) fn after_prefix(s: &RStr, arg: &RubyValue) -> Result<Option<Range<usize>>, Signal> {
    let prefix = convert::to_rstr(arg)?;
    with_both(s, &prefix, |buf, prefix| {
        let broken = !prefix.valid_encoding();
        let mut enc = buf.encoding();
        if !broken || !enc.ascii_compatible() || !prefix.encoding().ascii_compatible() {
            enc = common_encoding(buf, prefix)?;
        }
        let n = prefix.bytesize();
        if n == 0 || !buf.bytes().starts_with(prefix.bytes()) {
            return Ok(None);
        }
        // A broken prefix comes off a broken string only, and only whole.
        if broken && (buf.valid_encoding() || !begins(buf, enc, n)) {
            return Ok(None);
        }
        Ok(Some(n..buf.bytesize()))
    })
}

/// What `delete_suffix` leaves, `None` when the string does not end so.
pub(super) fn before_suffix(s: &RStr, arg: &RubyValue) -> Result<Option<Range<usize>>, Signal> {
    let suffix = convert::to_rstr(arg)?;
    with_both(s, &suffix, |buf, suffix| {
        if !suffix.valid_encoding() {
            return Ok(None);
        }
        let enc = common_encoding(buf, suffix)?;
        if suffix.is_empty() {
            return Ok(None);
        }
        Ok(ends_at(buf, suffix, enc).map(|at| 0..at))
    })
}
