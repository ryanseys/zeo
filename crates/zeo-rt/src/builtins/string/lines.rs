//! Where a string's lines and records end: `chomp`, `chop`, `lines` and
//! `each_line`. The `ruby_class!` rows stay in `mod.rs` and call these by bare
//! name.

use super::*;
use crate::collections::RStr;
use crate::enc::EncodingId;

/// The record separator a call leaves out: `$/`, or `None` while that is still
/// ruby's own newline.
fn assigned_separator() -> Option<RubyValue> {
    if !crate::globals::record_separator_assigned() {
        return None;
    }
    let rs = crate::globals::global_get(crate::boxes::current_box(), "$/");
    let newline = matches!(&rs, RubyValue::Str(s) if s.lock().bytes() == b"\n");
    (!newline).then_some(rs)
}

/// The ASCII character that ends at byte `end`, and where it begins.
fn ascii_before(bytes: &[u8], enc: EncodingId, end: usize) -> Option<(u8, usize)> {
    let at = enc.prev_char(bytes, end)?;
    enc.ascii_at(&bytes[at..end]).map(|(byte, _)| (byte, at))
}

/// Steps back over `wanted`, if it is what ends at `end`.
fn step_back(bytes: &[u8], enc: EncodingId, end: usize, wanted: u8) -> Option<usize> {
    let (byte, at) = ascii_before(bytes, enc, end)?;
    (byte == wanted).then_some(at)
}

/// `step_back` by a character of the smallest size, as `chomp` goes: a stray
/// byte at the end of a UTF-32 string goes along with the newline before it.
fn chomp_back(bytes: &[u8], enc: EncodingId, end: usize, wanted: u8) -> Option<usize> {
    let at = end.checked_sub(enc.min_char_len())?;
    if enc.min_char_len() == 1 {
        return (bytes[at] == wanted).then_some(at);
    }
    let at = enc.char_head(bytes, at);
    let (byte, _) = enc.ascii_at(&bytes[at..end])?;
    (byte == wanted).then_some(at)
}

/// The length without one line ending: `\n`, `\r\n` or `\r`.
fn without_newline(bytes: &[u8], enc: EncodingId) -> usize {
    let end = bytes.len();
    // In most encodings these bytes are always these characters.
    if enc.ascii_compatible() {
        return match bytes {
            [.., b'\r', b'\n'] => end - 2,
            [.., b'\n'] => end - 1,
            [.., b'\r'] => end - 1,
            _ => end,
        };
    }
    let end = chomp_back(bytes, enc, end, b'\n').unwrap_or(end);
    chomp_back(bytes, enc, end, b'\r').unwrap_or(end)
}

/// How many bytes `chomp` leaves. The outer `None` argument is a call without
/// one; `chomp(nil)` leaves the string alone.
pub(super) fn chomped_len(s: &RStr, arg: Option<&RubyValue>) -> Result<usize, Signal> {
    let assigned = match arg {
        None => assigned_separator(),
        Some(_) => None,
    };
    let sep = match arg.or(assigned.as_ref()) {
        None => {
            let buf = s.lock();
            return Ok(without_newline(buf.bytes(), buf.encoding()));
        }
        Some(RubyValue::Nil) => return Ok(s.lock().bytesize()),
        Some(v) => convert::to_rstr(v)?,
    };
    with_both(s, &sep, |buf, sep| {
        let (bytes, enc) = (buf.bytes(), buf.encoding());
        if sep.is_empty() {
            let mut end = bytes.len();
            while let Some(at) = chomp_back(bytes, enc, end, b'\n') {
                end = chomp_back(bytes, enc, at, b'\r').unwrap_or(at);
            }
            return Ok(end);
        }
        if sep.bytesize() > bytes.len() {
            return Ok(bytes.len());
        }
        if is_newline(sep) {
            return Ok(without_newline(bytes, enc));
        }
        common_encoding(buf, sep)?;
        let at = bytes.len() - sep.bytesize();
        let ends = sep.valid_encoding()
            && bytes[at..] == *sep.bytes()
            && (buf.byte_per_char() || enc.is_boundary(bytes, at));
        Ok(if ends { at } else { bytes.len() })
    })
}

/// Whether a separator is just the newline character of its encoding.
fn is_newline(sep: &StrBuf) -> bool {
    sep.encoding().ascii_at(sep.bytes()) == Some((b'\n', sep.bytesize()))
}

/// How many bytes `chop` leaves: all but the last character, `\r\n` being one.
pub(super) fn chopped_len(buf: &StrBuf) -> usize {
    let (bytes, enc) = (buf.bytes(), buf.encoding());
    let Some(at) = enc.prev_char(bytes, bytes.len()) else {
        return 0;
    };
    if enc.ascii_at(&bytes[at..]).is_some_and(|(b, _)| b == b'\n') {
        return step_back(bytes, enc, at, b'\r').unwrap_or(at);
    }
    at
}

/// The `chomp:` of `lines` and `each_line`.
pub(super) fn chomp_flag(opts: Option<&RubyValue>) -> bool {
    match opts {
        Some(RubyValue::Hash(h)) => {
            crate::hash_get(h, &RubyValue::Symbol(crate::Symbol::intern("chomp"))).truthy()
        }
        _ => false,
    }
}

/// `lines` and `each_line`: hands each line to `give`, in order.
pub(super) fn each_line(
    recv: &RubyValue,
    s: &RStr,
    sep: Option<&RubyValue>,
    chomp: bool,
    give: &mut dyn FnMut(RubyValue) -> Result<(), Signal>,
) -> Result<(), Signal> {
    let assigned = match sep {
        None => assigned_separator(),
        Some(_) => None,
    };
    let sep = sep.or(assigned.as_ref());
    if matches!(sep, Some(RubyValue::Nil)) {
        return give(recv.clone());
    }
    // The lines are those of the string as it is now, whatever the block does.
    let buf = s.lock().clone();
    if buf.is_empty() {
        return Ok(());
    }
    let newline = StrBuf::from_static(b"\n", crate::encoding::US_ASCII);
    let (sep, enc) = match sep {
        // `$/` in the string's own encoding, which may spell it in two or
        // four bytes.
        None => match buf.encoding().encode_code(u32::from(b'\n')) {
            Some(bytes) => (StrBuf::from_bytes(bytes, buf.encoding()), buf.encoding()),
            None => (newline, buf.encoding()),
        },
        Some(v) => {
            let sep = convert::to_rstr(v)?.lock().clone();
            let enc = common_encoding(&buf, &sep)?;
            (sep, enc)
        }
    };
    if sep.is_empty() {
        return each_paragraph(&buf, enc, chomp, give);
    }
    let bytes = buf.bytes();
    let by_newline = is_newline(&sep);
    let finder = memchr::memmem::Finder::new(sep.bytes());
    let (mut start, mut from) = (0, 0);
    while let Some(hit) = finder.find(&bytes[from..]) {
        let at = from + hit;
        if !buf.byte_per_char() && !enc.is_boundary(bytes, at) {
            from = at + 1;
            continue;
        }
        let next = at + sep.bytesize();
        let end = match (chomp, by_newline) {
            (false, _) => next,
            (true, false) => at,
            (true, true) => {
                step_back(&bytes[start..], enc, at - start, b'\r').map_or(at, |i| start + i)
            }
        };
        give(new_str(buf.part(start..end)))?;
        start = next;
        from = next;
    }
    if start < bytes.len() {
        give(new_str(buf.part(start..bytes.len())))?;
    }
    Ok(())
}

/// An empty separator splits on runs of empty lines. Each paragraph keeps the
/// newlines up to and with its first empty line; the rest of the run is lost.
fn each_paragraph(
    buf: &StrBuf,
    enc: EncodingId,
    chomp: bool,
    give: &mut dyn FnMut(RubyValue) -> Result<(), Signal>,
) -> Result<(), Signal> {
    let bytes = buf.bytes();
    // A line ending at `at`, `\r\n` or `\n`, and where it stops.
    let ending = |at: usize| {
        let (byte, n) = enc.ascii_at(&bytes[at..])?;
        match byte {
            b'\n' => Some(at + n),
            b'\r' => match enc.ascii_at(&bytes[at + n..]) {
                Some((b'\n', m)) => Some(at + n + m),
                _ => None,
            },
            _ => None,
        }
    };
    let mut at = 0;
    loop {
        // The first paragraph keeps the empty lines the string opens with.
        while at > 0
            && at < bytes.len()
            && let Some(next) = ending(at)
        {
            at = next;
        }
        if at >= bytes.len() {
            return Ok(());
        }
        let start = at;
        let mut last_eol = None;
        let mut empty_line = None;
        while at < bytes.len() {
            match ending(at) {
                Some(next) if last_eol.is_some_and(|(_, end)| end == at) => {
                    empty_line = Some(next);
                    break;
                }
                Some(next) => {
                    last_eol = Some((at, next));
                    at = next;
                }
                None => at += enc.char_at(&bytes[at..]).len,
            }
        }
        let end = match (empty_line, last_eol) {
            (Some(_), Some((eol, _))) if chomp => eol,
            (Some(next), _) => next,
            _ => bytes.len(),
        };
        give(new_str(buf.part(start..end)))?;
        at = empty_line.unwrap_or(bytes.len());
    }
}

/// Every line of `text`, each keeping its newline -- what `ARGF` reads from a
/// whole file.
pub(crate) fn split_lines(text: &str) -> Vec<RubyValue> {
    text.split_inclusive('\n')
        .map(|line| RubyValue::Str(crate::string_new(line.to_string())))
        .collect()
}
