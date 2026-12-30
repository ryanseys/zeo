//! `String#split`, a port of `rb_str_split_m`. The `ruby_class!` row stays in
//! `mod.rs` and calls this by bare name.
//!
//! The fields are stretches of the receiver's own bytes. They are collected as
//! spans first and made into strings last, so that a run of empty fields at the
//! end is dropped without ever being built.

use std::ops::Range;

use memchr::memmem;

use super::*;
use crate::collections::RStr;

/// The fields found so far.
struct Fields {
    spans: Vec<Range<usize>>,
    /// The most fields wanted, when the call limits them.
    limit: Option<usize>,
    /// How many times the string has been cut. Captures add fields but are
    /// not cuts.
    cuts: usize,
}

impl Fields {
    /// Records a cut, answering whether the rest of the string is now the
    /// last field.
    fn cut(&mut self, span: Range<usize>) -> bool {
        self.spans.push(span);
        self.cuts += 1;
        self.full()
    }

    fn full(&self) -> bool {
        self.limit.is_some_and(|limit| self.cuts + 1 >= limit)
    }
}

enum Separator {
    /// Runs of whitespace, any at the front being skipped.
    Awk,
    Characters,
    Text(RStr),
    Regexp(crate::RRegexp),
}

/// A separator given as text: a lone space means [`Separator::Awk`] and
/// nothing at all means every character.
fn text_separator(text: RStr) -> Separator {
    let buf = text.lock();
    if buf.is_empty() {
        return Separator::Characters;
    }
    if buf.encoding().ascii_at(buf.bytes()) == Some((b' ', buf.bytesize())) {
        return Separator::Awk;
    }
    drop(buf);
    Separator::Text(text)
}

fn separator(arg: Option<&RubyValue>) -> Result<Separator, Signal> {
    let pattern = match arg {
        Some(v) if !v.is_nil() => pattern_arg(v)?,
        _ => match crate::globals::global_get(crate::boxes::current_box(), "$;") {
            RubyValue::Nil => return Ok(Separator::Awk),
            fs => match pattern_arg(&fs) {
                Ok(pattern) => pattern,
                Err(_) => return Err(type_error!("value of $; must be String or Regexp")),
            },
        },
    };
    match pattern {
        Pattern::Text(text) => {
            refuse_broken(&text)?;
            Ok(text_separator(text))
        }
        // `/x/` with nothing special in it is just the text, except that
        // `/ /` splits on each space.
        Pattern::Regexp(re) => match re.source.as_str() {
            "" => Ok(Separator::Characters),
            " " => Ok(Separator::Text(crate::string_new(" ".to_string()))),
            _ => Ok(Separator::Regexp(re)),
        },
    }
}

pub(super) fn split(
    recv: &RubyValue,
    s: &RStr,
    sep: Option<&RubyValue>,
    limit: Option<&RubyValue>,
    block: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let limit = match limit {
        None => 0,
        Some(v) => convert::to_c_int(v)?,
    };
    let mut fields = Fields {
        spans: Vec::new(),
        limit: usize::try_from(limit).ok().filter(|n| *n > 0),
        cuts: 0,
    };
    let buf;
    if limit == 1 {
        buf = s.lock().clone();
        if !buf.is_empty() {
            fields.spans.push(0..buf.bytesize());
        }
    } else {
        let sep = separator(sep)?;
        buf = s.lock().clone();
        let rest = match &sep {
            Separator::Awk => split_awk(&buf, &mut fields)?,
            Separator::Characters => split_characters(s, &buf, &mut fields)?,
            Separator::Text(text) => split_text(s, &buf, text, &mut fields)?,
            Separator::Regexp(re) => split_regexp(s, re, &mut fields)?,
        };
        let size = buf.bytesize();
        if size > 0 && (fields.limit.is_some() || size > rest || limit < 0) {
            fields.spans.push(rest..size);
        }
        if limit == 0 {
            let kept = fields.spans.iter().rposition(|span| !span.is_empty());
            fields.spans.truncate(kept.map_or(0, |i| i + 1));
        }
    }
    let parts = fields.spans.into_iter().map(|span| new_str(buf.part(span)));
    match block {
        None => Ok(RubyValue::Array(crate::array_new(parts.collect()))),
        Some(block) => {
            for part in parts {
                crate::dispatch::send_value(block, crate::symbol::wk::call(), &[part], None)?;
            }
            Ok(recv.clone())
        }
    }
}

fn split_awk(buf: &StrBuf, fields: &mut Fields) -> Result<usize, Signal> {
    let (bytes, enc) = (buf.bytes(), buf.encoding());
    let ascii = buf.ascii_only();
    let space = |code: u32| matches!(code, 0x09..=0x0D | 0x20);
    let (mut beg, mut at) = (0, 0);
    let mut skipping = true;
    while at < bytes.len() {
        let (code, n) = if ascii {
            (u32::from(bytes[at]), 1)
        } else {
            code_at(enc, &bytes[at..])?
        };
        match (skipping, space(code)) {
            (true, true) => beg = at + n,
            (true, false) => {
                skipping = false;
                if fields.full() {
                    break;
                }
            }
            (false, true) => {
                fields.cut(beg..at);
                skipping = true;
                beg = at + n;
            }
            (false, false) => {}
        }
        at += n;
    }
    Ok(beg)
}

fn split_characters(s: &RStr, buf: &StrBuf, fields: &mut Fields) -> Result<usize, Signal> {
    refuse_broken(s)?;
    for (at, c) in crate::enc::char_iter(buf.bytes(), buf.encoding()) {
        if fields.cut(at..at + c.len) {
            return Ok(at + c.len);
        }
    }
    Ok(buf.bytesize())
}

fn split_text(s: &RStr, buf: &StrBuf, sep: &RStr, fields: &mut Fields) -> Result<usize, Signal> {
    refuse_broken(s)?;
    let sep = sep.lock().clone();
    let enc = common_encoding(buf, &sep)?;
    let bytes = buf.bytes();
    let finder = memmem::Finder::new(sep.bytes());
    let (mut beg, mut from) = (0, 0);
    while let Some(hit) = finder.find(&bytes[from..]) {
        let at = from + hit;
        if !buf.byte_per_char() && !enc.is_boundary(bytes, at) {
            from = at + 1;
            continue;
        }
        let span = beg..at;
        beg = at + sep.bytesize();
        from = beg;
        if fields.cut(span) {
            break;
        }
    }
    Ok(beg)
}

fn split_regexp(s: &RStr, re: &crate::RRegexp, fields: &mut Fields) -> Result<usize, Signal> {
    let mut beg = 0;
    each_match(s, re, |groups| {
        let whole = groups[0].clone().expect("group 0 is the whole match");
        // An empty match where a field begins cuts nothing off.
        if whole.is_empty() && whole.start == beg {
            return Ok(true);
        }
        let full = fields.cut(beg..whole.start);
        beg = whole.end;
        fields.spans.extend(groups[1..].iter().flatten().cloned());
        Ok(!full)
    })?;
    Ok(beg)
}
