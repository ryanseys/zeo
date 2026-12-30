//! Reading and replacing part of a string: `[]`, `[]=`, `slice!`, `insert`,
//! `prepend`, `<<`, `byteslice`, `bytesplice` and the three justifications.
//! The `ruby_class!` rows stay in `mod.rs` and call these by bare name.
//!
//! A position is converted before the string is measured, because converting
//! it can run a `to_int` that changes the string.

use std::ops::Range;

use super::*;
use crate::RRange;
use crate::collections::RStr;
use crate::encoding::MbCodepointError;

/// The Range that `v` is, whether outright or as a subclass's instance.
pub(super) fn range_of(v: &RubyValue) -> Option<RRange> {
    match v {
        RubyValue::Range(r) => Some(r.clone()),
        RubyValue::Object(o) => match o.builtin_payload() {
            Some(RubyValue::Range(r)) => Some(r),
            _ => None,
        },
        _ => None,
    }
}

/// `rb_range_beg_len`: the start and length `range` names in something `size`
/// long, `None` when it starts outside.
fn range_span(range: &RRange, size: usize) -> Result<Option<(i64, i64)>, Signal> {
    let size = size as i64;
    let (beg, end, exclusive) = range.parts();
    let beg = beg.map_or(Ok(0), convert::to_index)?;
    let (end, exclusive) = match end {
        Some(end) => (convert::to_index(end)?, exclusive),
        None => (-1, false),
    };
    let beg = if beg < 0 { beg + size } else { beg };
    if beg < 0 || beg > size {
        return Ok(None);
    }
    let end = if end < 0 { end + size } else { end };
    let end = if exclusive {
        end
    } else {
        end.saturating_add(1)
    };
    Ok(Some((beg, (end.min(size) - beg).max(0))))
}

/// [`range_span`] for a write, which refuses a range that starts outside.
fn range_span_strict(v: &RubyValue, range: &RRange, size: usize) -> Result<(i64, i64), Signal> {
    range_span(range, size)?.ok_or_else(|| range_error!("{} out of range", v.inspect_string()))
}

/// The number of the group that `v` names in a match.
fn group_number(hit: &Hit, v: &RubyValue) -> Result<i64, Signal> {
    match v {
        RubyValue::Symbol(name) => crate::regexp::name_group_index(&hit.0, &name.name()),
        _ => match as_text(v) {
            Some(name) => crate::regexp::name_group_index(&hit.0, &name.lock().to_utf8_lossy()),
            None => convert::to_c_int(v).map(i64::from),
        },
    }
}

/// `[]` and `slice`.
pub(super) fn aref(
    s: &RStr,
    index: &RubyValue,
    len: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    if let RubyValue::Int(i) = index
        && len.is_none()
    {
        return Ok(str_or_nil(s.lock().char_at(*i)));
    }
    if let Some(re) = crate::regexp::as_regexp(index) {
        let Some(hit) = search(s, &re, 0, false)? else {
            return Ok(RubyValue::Nil);
        };
        let n = len.map_or(Ok(0), |v| group_number(&hit, v))?;
        return Ok(crate::matchdata_group(&hit.0, n));
    }
    if let Some(len) = len {
        let (start, len) = (convert::to_index(index)?, convert::to_index(len)?);
        return Ok(str_or_nil(s.lock().char_substr(start, len)));
    }
    if let Some(sub) = as_text(index) {
        return with_both(s, &sub, |buf, sub| {
            Ok(str_or_nil(find(buf, sub, 0)?.map(|_| sub.clone())))
        });
    }
    if let Some(range) = range_of(index) {
        let size = s.lock().char_len();
        let span = range_span(&range, size)?;
        return Ok(str_or_nil(
            span.and_then(|(start, len)| s.lock().char_substr(start, len)),
        ));
    }
    let index = convert::to_index(index)?;
    Ok(str_or_nil(s.lock().char_at(index)))
}

/// `rb_str_update`: puts `value` in place of `len` characters from `start`.
fn update(s: &RStr, start: i64, len: i64, value: &RubyValue) -> Result<(), Signal> {
    if len < 0 {
        return Err(index_error!("negative length {len}"));
    }
    let value = convert::to_rstr(value)?;
    edit_with(s, &value, |buf, value| {
        let enc = common_encoding(buf, value)?;
        let Some(span) = buf.char_span(start, len) else {
            return Err(index_error!("index {start} out of string"));
        };
        buf.splice(span, value.bytes(), enc);
        Ok(())
    })
}

/// Puts `value` in place of a stretch of bytes found by a search. Converting
/// the value may have shortened the string since.
fn update_found(s: &RStr, span: Range<usize>, value: &RubyValue) -> Result<(), Signal> {
    let value = convert::to_rstr(value)?;
    edit_with(s, &value, |buf, value| {
        if span.end > buf.bytesize() {
            return Err(crate::builtins::runtime_error!("string modified"));
        }
        let enc = common_encoding(buf, value)?;
        buf.splice(span, value.bytes(), enc);
        Ok(())
    })
}

/// `[]=`, which answers the value it was given.
pub(super) fn aset(
    recv: &RubyValue,
    index: &RubyValue,
    second: &RubyValue,
    third: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    guard_str_frozen(recv)?;
    let s = recv_str!(recv);
    let value = third.unwrap_or(second);
    if let Some(re) = crate::regexp::as_regexp(index) {
        let Some(hit) = search(s, &re, 0, false)? else {
            return Err(index_error!("regexp not matched"));
        };
        let n = third.map_or(Ok(0), |_| group_number(&hit, second))?;
        let groups = hit.0.groups.len() as i64;
        if n >= groups || n + groups <= 0 {
            return Err(index_error!("index {n} out of regexp"));
        }
        let n = if n < 0 { n + groups } else { n };
        let Some(span) = hit.span(n as usize) else {
            return Err(index_error!("regexp group {n} not matched"));
        };
        update_found(s, span, value)?;
    } else if third.is_some() {
        update(
            s,
            convert::to_index(index)?,
            convert::to_index(second)?,
            value,
        )?;
    } else if let Some(sub) = as_text(index) {
        let found = with_both(s, &sub, |buf, sub| {
            Ok::<_, Signal>(find(buf, sub, 0)?.map(|at| at..at + sub.bytesize()))
        })?;
        let Some(span) = found else {
            return Err(index_error!("string not matched"));
        };
        update_found(s, span, value)?;
    } else if let Some(range) = range_of(index) {
        let size = s.lock().char_len();
        let (start, len) = range_span_strict(index, &range, size)?;
        update(s, start, len, value)?;
    } else {
        update(s, convert::to_index(index)?, 1, value)?;
    }
    Ok(value.clone())
}

/// `slice!`: takes out what `[]` would answer.
pub(super) fn slice_bang(
    recv: &RubyValue,
    index: &RubyValue,
    len: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    guard_str_frozen(recv)?;
    let s = recv_str!(recv);
    let mut text = None;
    let span = if let Some(re) = crate::regexp::as_regexp(index) {
        let Some(hit) = search(s, &re, 0, false)? else {
            return Ok(RubyValue::Nil);
        };
        let n = len.map_or(Ok(0), |v| group_number(&hit, v))?;
        let groups = hit.0.groups.len() as i64;
        // A negative number counts back over the groups and never reaches the
        // whole match.
        let n = if n < 0 {
            Some(n + groups).filter(|n| *n > 0)
        } else {
            Some(n)
        };
        n.and_then(|n| hit.span(n as usize))
    } else if let Some(len) = len {
        let (start, len) = (convert::to_index(index)?, convert::to_index(len)?);
        s.lock().char_span(start, len)
    } else if let Some(sub) = as_text(index) {
        let found = with_both(s, &sub, |buf, sub| {
            Ok::<_, Signal>(find(buf, sub, 0)?.map(|at| (at..at + sub.bytesize(), sub.clone())))
        })?;
        found.map(|(span, sub)| {
            text = Some(sub);
            span
        })
    } else if let Some(range) = range_of(index) {
        let size = s.lock().char_len();
        range_span(&range, size)?.and_then(|(start, len)| s.lock().char_span(start, len))
    } else {
        let index = convert::to_index(index)?;
        s.lock().char_span(index, 1).filter(|span| !span.is_empty())
    };
    let Some(span) = span else {
        return Ok(RubyValue::Nil);
    };
    // Converting the index can freeze the string.
    guard_str_frozen(recv)?;
    let mut buf = s.lock();
    let size = buf.bytesize();
    let span = span.start.min(size)..span.end.min(size);
    let taken = text.unwrap_or_else(|| buf.part(span.clone()));
    let enc = buf.encoding();
    if !span.is_empty() {
        buf.splice(span, b"", enc);
    }
    Ok(new_str(taken))
}

pub(super) fn insert(
    recv: &RubyValue,
    index: &RubyValue,
    value: &RubyValue,
) -> Result<RubyValue, Signal> {
    let s = recv_str!(recv);
    let at = convert::to_index(index)?;
    guard_str_frozen(recv)?;
    match at {
        -1 => append(s, &convert::to_rstr(value)?)?,
        // A negative position is where the inserted text will END.
        at if at < 0 => update(s, at + 1, 0, value)?,
        at => update(s, at, 0, value)?,
    }
    Ok(recv.clone())
}

pub(super) fn prepend(recv: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    guard_str_frozen(recv)?;
    let s = recv_str!(recv);
    match args {
        [] => {}
        [only] => update(s, 0, 0, only)?,
        _ => {
            let front = crate::string_wrap(StrBuf::from_bytes(Vec::new(), s.lock().encoding()));
            for arg in args {
                append(&front, &convert::to_rstr(arg)?)?;
            }
            update(s, 0, 0, &RubyValue::Str(front))?;
        }
    }
    Ok(recv.clone())
}

/// `<<` and `concat`. Several arguments are joined first and appended as one,
/// so that the string given itself twice gets what it was both times.
pub(super) fn concat(recv: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    guard_str_frozen(recv)?;
    let s = recv_str!(recv);
    match args {
        [] => {}
        [only] => append_arg(s, only)?,
        _ => {
            let tail = crate::string_wrap(StrBuf::from_bytes(Vec::new(), s.lock().encoding()));
            for arg in args {
                append_arg(&tail, arg)?;
            }
            append(s, &tail)?;
        }
    }
    Ok(recv.clone())
}

fn append_arg(s: &RStr, arg: &RubyValue) -> Result<(), Signal> {
    match arg {
        RubyValue::Int(code) => append_code(s, *code),
        RubyValue::BigInt(_) => Err(range_error!("bignum out of char range")),
        RubyValue::Str(tail) => append(s, tail),
        _ => append(s, &convert::to_rstr(arg)?),
    }
}

fn append(s: &RStr, tail: &RStr) -> Result<(), Signal> {
    edit_with(s, tail, |buf, tail| {
        buf.push_buf(tail).map_err(|_| concat_incompat(buf, tail))
    })
}

/// Appends the character `code` numbers in the string's encoding.
fn append_code(s: &RStr, code: i64) -> Result<(), Signal> {
    let out_of_range = || range_error!("{code} out of char range");
    let number = u32::try_from(code).map_err(|_| out_of_range())?;
    let mut buf = s.lock();
    let enc = buf.encoding();
    if number < 0x80 && enc.ascii_compatible() {
        buf.push_bytes(&[number as u8]);
        return Ok(());
    }
    // US-ASCII has no such character, so the string becomes BINARY, unless it
    // was broken already.
    if enc == crate::encoding::US_ASCII || enc == crate::encoding::ASCII_8BIT {
        let byte = u8::try_from(number).map_err(|_| out_of_range())?;
        let sound = buf.valid_encoding();
        buf.push_bytes(&[byte]);
        if sound {
            buf.set_encoding(crate::encoding::ASCII_8BIT);
        }
        return Ok(());
    }
    let bytes = crate::encoding::encode_codepoint(code, enc).map_err(|e| match e {
        MbCodepointError::OutOfRange => out_of_range(),
        MbCodepointError::InvalidCodepoint => {
            range_error!("invalid codepoint 0x{code:X} in {}", enc.name())
        }
    })?;
    buf.push_bytes(&bytes);
    Ok(())
}

/// The bytes a `(start, length)` names, `None` when it starts outside.
fn byte_span(size: usize, start: i64, len: i64) -> Option<Range<usize>> {
    let size = size as i64;
    let start = if start < 0 { start + size } else { start };
    if start < 0 || start > size || len < 0 {
        return None;
    }
    Some(start as usize..start.saturating_add(len).min(size) as usize)
}

pub(super) fn byteslice(
    s: &RStr,
    index: &RubyValue,
    len: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let (start, len) = if let Some(len) = len {
        (convert::to_index(index)?, convert::to_index(len)?)
    } else if let Some(range) = range_of(index) {
        let size = s.lock().bytesize();
        match range_span(&range, size)? {
            Some(span) => span,
            None => return Ok(RubyValue::Nil),
        }
    } else {
        let index = convert::to_index(index)?;
        let buf = s.lock();
        let span = byte_span(buf.bytesize(), index, 1).filter(|span| !span.is_empty());
        return Ok(str_or_nil(span.map(|span| buf.part(span))));
    };
    let buf = s.lock();
    let span = byte_span(buf.bytesize(), start, len);
    Ok(str_or_nil(span.map(|span| buf.part(span))))
}

/// A stretch of bytes to be written or read whole, refused when it is outside
/// the string or cuts through a character.
fn checked_span(buf: &StrBuf, (start, len): (i64, i64)) -> Result<Range<usize>, Signal> {
    if len < 0 {
        return Err(index_error!("negative length {len}"));
    }
    let Some(span) = byte_span(buf.bytesize(), start, len) else {
        return Err(index_error!("index {start} out of string"));
    };
    on_boundary(buf, span.start)?;
    on_boundary(buf, span.end)?;
    Ok(span)
}

/// `bytesplice`, in its four forms: `(range, str)`, `(range, str, str_range)`,
/// `(start, length, str)` and `(start, length, str, str_start, str_length)`.
pub(super) fn bytesplice(recv: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    guard_str_frozen(recv)?;
    if args.len() == 4 {
        return Err(arg_error!(
            "wrong number of arguments (given 4, expected 2, 3, or 5)"
        ));
    }
    let s = recv_str!(recv);
    let size_of = |s: &RStr| s.lock().bytesize();
    let ranged = |v: &RubyValue, size: usize| match range_of(v) {
        Some(range) => range_span_strict(v, &range, size),
        None => Err(type_error!(
            "wrong argument type {} (expected Range)",
            crate::builtins::check_type_name(v)
        )),
    };
    let by_range = !matches!(args[0], RubyValue::Int(_) | RubyValue::BigInt(_));
    let (to, value, from) = if args.len() == 2 || (args.len() == 3 && by_range) {
        let to = ranged(&args[0], size_of(s))?;
        let value = convert::to_rstr(&args[1])?;
        let from = match args.get(2) {
            Some(v) => ranged(v, size_of(&value))?,
            None => (0, i64::MAX),
        };
        (to, value, from)
    } else {
        let to = (convert::to_index(&args[0])?, convert::to_index(&args[1])?);
        let value = convert::to_rstr(&args[2])?;
        let from = match args {
            [_, _, _, start, len] => (convert::to_index(start)?, convert::to_index(len)?),
            _ => (0, i64::MAX),
        };
        (to, value, from)
    };
    // Converting an argument can freeze the string.
    guard_str_frozen(recv)?;
    edit_with(s, &value, |buf, value| {
        let to = checked_span(buf, to)?;
        let from = checked_span(value, from)?;
        let enc = if buf.encoding() == value.encoding() {
            buf.encoding()
        } else {
            common_encoding(buf, value)?
        };
        buf.splice(to, &value.bytes()[from], enc);
        Ok::<_, Signal>(())
    })?;
    Ok(recv.clone())
}

/// Which side of the text a justification pads.
#[derive(Clone, Copy)]
pub(super) enum Pad {
    Left,
    Right,
    Both,
}

/// `ljust`, `rjust` and `center`.
pub(super) fn justify(
    s: &RStr,
    width: &RubyValue,
    pad: Option<&RubyValue>,
    side: Pad,
) -> Result<RubyValue, Signal> {
    let width = convert::to_index(width)?;
    let (pad, enc) = match pad {
        Some(v) => {
            let pad = convert::to_rstr(v)?;
            // Checked even when no padding turns out to be needed.
            let enc = with_both(s, &pad, common_encoding)?;
            let pad = pad.lock().clone();
            if pad.is_empty() {
                return Err(arg_error!("zero width padding"));
            }
            (pad, enc)
        }
        None => {
            let enc = s.lock().encoding();
            let space = match enc.is_dummy() {
                true => None,
                false => enc.encode_code(u32::from(b' ')),
            };
            let space = space.unwrap_or_else(|| b" ".to_vec());
            (StrBuf::from_bytes(space, enc), enc)
        }
    };
    let buf = s.lock();
    let missing = width.saturating_sub(buf.char_len() as i64);
    let Some(missing) = usize::try_from(missing).ok().filter(|n| *n > 0) else {
        return Ok(new_str(buf.clone()));
    };
    let left = match side {
        Pad::Left => missing,
        Pad::Right => 0,
        Pad::Both => missing / 2,
    };
    let pad_chars = pad.char_len();
    let size = (missing / pad_chars + 2)
        .checked_mul(pad.bytesize())
        .and_then(|n| n.checked_add(buf.bytesize()));
    match size {
        None => return Err(arg_error!("argument too big")),
        Some(n) if n > MAX_STRING_SIZE => return Err(arg_error!("string size too big")),
        Some(_) => {}
    }
    let mut out = Vec::with_capacity(size.unwrap_or_default());
    let fill = |out: &mut Vec<u8>, n: usize| {
        for _ in 0..n / pad_chars {
            out.extend_from_slice(pad.bytes());
        }
        let part = pad.char_offset(n % pad_chars).unwrap_or(0);
        out.extend_from_slice(&pad.bytes()[..part]);
    };
    fill(&mut out, left);
    out.extend_from_slice(buf.bytes());
    fill(&mut out, missing - left);
    Ok(new_str(StrBuf::from_bytes(out, enc)))
}
