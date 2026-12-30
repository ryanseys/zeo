//! `String`'s search-and-replace half: the indexing engines behind
//! `[]`/`slice!`/`[]=`, `sub`/`gsub` and their replacement expansion, and
//! padding. The `ruby_class!` rows stay in `mod.rs` and call these by bare
//! name.

use super::*;

/// Wraps a `Regexp` or `String` pattern argument as a compiled Regexp --
/// `match`/`match?`'s shared coercion (a String pattern compiles literally).
pub(super) fn to_regexp(v: &RubyValue) -> Result<crate::regexp::RRegexp, Signal> {
    if let Some(re) = crate::regexp::as_regexp(v) {
        return Ok(re);
    }
    match v {
        RubyValue::Regexp(re) => Ok(re.clone()),
        RubyValue::Str(pat) => crate::regexp_new(&pat.lock().to_utf8_lossy(), false, false, false)
            .map_err(|e| regexp_error!("{e}")),
        other => Err(type_error!(
            "wrong argument type {} (expected Regexp)",
            crate::builtins::check_type_name(other)
        )),
    }
}

/// The BYTE offset a `match`/`match?` engine should start at, given an
/// optional start position (char offset, end-relative when negative).
/// `None` means the position lands outside the string -- the caller reports
/// "no match" without running the engine.
///
/// An offset, not a SLICE. A MatchData built from a slice reports its
/// offsets relative to that slice, so `.begin(0)` and `pre_match` were both
/// wrong for every positioned match; the engine takes a start offset
/// directly, which is what CRuby's `rb_reg_search(str, re, pos, 0)` uses.
pub(crate) fn match_haystack(text: &str, pos: Option<&RubyValue>) -> Result<Option<usize>, Signal> {
    let Some(v) = pos else {
        return Ok(Some(0));
    };
    let clen = text.chars().count() as i64;
    let start = match convert::to_index(v)? {
        p if p < 0 => p + clen,
        p => p,
    };
    if start < 0 || start > clen {
        return Ok(None);
    }
    Ok(Some(
        text.char_indices()
            .nth(start as usize)
            .map_or(text.len(), |(b, _)| b),
    ))
}

/// Expands the replacement-string escapes CRuby honors for a String-pattern
/// `sub`/`gsub`: `\\` -> `\`, `\&`/`\0` -> the match, `` \` `` -> the text
/// before it, `\'` -> the text after; `\1`..`\9` insert nothing (a String
/// pattern captures no groups). Any other `\X` stays literal.
pub(super) fn expand_str_replacement(
    template: &str,
    prematch: &str,
    matched: &str,
    postmatch: &str,
) -> String {
    let mut out = String::new();
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('0') | Some('&') => out.push_str(matched),
            Some(d) if d.is_ascii_digit() => {}
            Some('`') => out.push_str(prematch),
            Some('\'') => out.push_str(postmatch),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Every character boundary of `text` as `(byte_offset, Some(char))`, plus a
/// final `(text.len(), None)` for the end-of-string boundary. Drives the
/// empty-pattern `sub`/`gsub` insertion (a match at every boundary).
pub(super) fn char_boundaries(text: &str) -> impl Iterator<Item = (usize, Option<char>)> + '_ {
    text.char_indices()
        .map(|(i, c)| (i, Some(c)))
        .chain(std::iter::once((text.len(), None)))
}

/// `sub`/`gsub`'s shared core: String or Regexp pattern, String
/// replacement or block.
pub(super) fn sub_gsub(
    recv: &RubyValue,
    args: &[RubyValue],
    block: Option<RubyValue>,
    global: bool,
) -> Result<RubyValue, Signal> {
    // The engine works on the decoded text; `enc` carries the receiver's
    // encoding across so every result below is rebuilt in it rather than
    // being retagged UTF-8.
    let (text, enc) = match recv {
        RubyValue::Str(s) => {
            let g = s.lock();
            (g.to_utf8_lossy().into_owned(), g.encoding())
        }
        _ => unreachable!("String table row dispatched on a non-String receiver"),
    };
    let block_proc = match &block {
        Some(RubyValue::Proc(p)) => Some(p.clone()),
        _ => None,
    };
    if block_proc.is_some() {
        crate::builtins::check_arity(args.len(), 1, Some(1))?;
    } else if global && args.len() == 1 {
        // Blockless `gsub(pattern)` is an Enumerator over the matched
        // substrings (iterating it with a block performs the substitution,
        // `rb_enumeratorize`'s re-invoke rule). `sub` has no such form --
        // it keeps the 2-arg ArgumentError below (oracle-verified).
        return Ok(crate::builtins::enumerator::enumerator_for(
            recv, "gsub", args,
        ));
    } else {
        crate::builtins::check_arity(args.len(), 2, Some(2))?;
    }
    // Pattern: a Regexp as-is; anything else through the `to_str` probe (a
    // literal pattern); a non-convertible pattern is CRuby's
    // "wrong argument type X (expected Regexp)" (oracle-verified, no
    // method-name suffix).
    let pattern_arg = match &args[0] {
        re @ RubyValue::Regexp(_) => re.clone(),
        // A `class MyRe < Regexp` husk IS the pattern; `to_str` would not find
        // it, since ruby has no Regexp conversion protocol.
        husk if crate::regexp::husk_payload(husk).is_some() => {
            crate::regexp::husk_payload(husk).expect("just probed")
        }
        other => match convert::check_to_str(other)? {
            Some(s) => s,
            None => {
                return Err(type_error!(
                    "wrong argument type {} (expected Regexp)",
                    crate::builtins::check_type_name(other)
                ));
            }
        },
    };
    // A STRING pattern has to be encoding-compatible with the receiver --
    // CRuby's `rb_enc_check`, the same test `+` makes. Without it the
    // pattern's bytes were reinterpreted under the receiver's encoding and
    // could MATCH, so a substitution happened where ruby raises.
    if let RubyValue::Str(pat) = &pattern_arg {
        let recv_str = recv_str!(recv);
        let (a, b) = (recv_str.lock(), pat.lock());
        if crate::encoding::compat_concat_enc(&a, &b).is_none() {
            let (left, right) = (a.encoding(), b.encoding());
            drop((a, b));
            return Err(crate::dispatch::raise_error(
                "Encoding::CompatibilityError",
                format!(
                    "incompatible character encodings: {} and {}",
                    left.inspect_name(),
                    right.inspect_name()
                ),
            ));
        }
    }
    // Re-encoded at the single exit rather than per arm: the Regexp arms hand
    // back whatever the engine built, and it works in decoded UTF-8. The
    // String arms already build in `enc`, and re-encoding those is a no-op.
    let result = match (&pattern_arg, block_proc) {
        (RubyValue::Regexp(re), None) => match &args[1] {
            // A Hash replacement maps each matched substring to `hash[match]`,
            // exactly a block that looks the match up -- so it rides the
            // existing block-substitution path. Through `[]`, not a raw table
            // read: a miss takes the hash's DEFAULT (or its default_proc), and
            // only a hash with neither yields the empty string.
            RubyValue::Hash(h) => {
                let table = RubyValue::Hash(h.clone());
                let p = crate::RProc::new(move |a: &[RubyValue]| {
                    crate::dispatch::send_value(
                        &table,
                        crate::Symbol::intern("[]"),
                        std::slice::from_ref(&a[0]),
                        None,
                    )
                });
                if global {
                    crate::regexp_gsub_block(re, &text, enc, &p)
                } else {
                    crate::regexp_sub_block(re, &text, enc, &p)
                }
            }
            other => {
                let replacement = convert::to_rstr(other)?.lock().to_utf8_lossy().into_owned();
                if global {
                    crate::regexp_gsub(re, &text, &replacement, enc)
                } else {
                    crate::regexp_sub(re, &text, &replacement, enc)
                }
            }
        },
        (RubyValue::Regexp(re), Some(p)) => {
            if global {
                crate::regexp_gsub_block(re, &text, enc, &p)
            } else {
                crate::regexp_sub_block(re, &text, enc, &p)
            }
        }
        (RubyValue::Str(pattern), None) => {
            let pattern = pattern.lock().to_utf8_lossy().into_owned();
            // A String pattern matches literally, so its "matched substring" is
            // always the pattern itself. A Hash replacement looks that up (a
            // default-aware) and is inserted literally.
            if let RubyValue::Hash(h) = &args[1] {
                let key = str_value_in(enc, &pattern);
                // Through `[]`, so a miss takes the hash's DEFAULT rather than
                // stringifying nil to the empty string.
                let replacement = crate::dispatch::send_value(
                    &RubyValue::Hash(h.clone()),
                    crate::Symbol::intern("[]"),
                    std::slice::from_ref(&key),
                    None,
                )?
                .to_display_string();
                return Ok(str_value_in(
                    enc,
                    &if global {
                        text.replace(&pattern, &replacement)
                    } else {
                        text.replacen(&pattern, &replacement, 1)
                    },
                ));
            }
            // A String replacement still processes replacement escapes (`\\`,
            // `\&`/`\0`, `\``, `\'`) per match, exactly like the Regexp form;
            // `\1`..`\9` insert nothing (a String pattern has no groups).
            let template = arg_str!(args, 1).lock().to_utf8_lossy().into_owned();
            // An empty pattern matches (emptily) at every character boundary and
            // at the end: gsub inserts the replacement before each char and at
            // the end (`"hi".gsub("", "-") == "-h-i-"`); sub only at the start.
            if pattern.is_empty() {
                let mut out = String::new();
                for (k, (pos, ch)) in char_boundaries(&text).enumerate() {
                    if global || k == 0 {
                        out.push_str(&expand_str_replacement(
                            &template,
                            &text[..pos],
                            "",
                            &text[pos..],
                        ));
                    }
                    if let Some(ch) = ch {
                        out.push(ch);
                    }
                }
                return Ok(str_value_in(enc, &out));
            }
            let mut out = String::new();
            let mut rest = text.as_str();
            let mut consumed = 0usize;
            loop {
                match rest.find(&pattern) {
                    Some(pos) if !pattern.is_empty() => {
                        out.push_str(&rest[..pos]);
                        let mstart = consumed + pos;
                        let mend = mstart + pattern.len();
                        out.push_str(&expand_str_replacement(
                            &template,
                            &text[..mstart],
                            &pattern,
                            &text[mend..],
                        ));
                        rest = &rest[pos + pattern.len()..];
                        consumed = mend;
                        if !global {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            out.push_str(rest);
            Ok(str_value_in(enc, &out))
        }
        (RubyValue::Str(pattern), Some(p)) => {
            let pattern = pattern.lock().to_utf8_lossy().into_owned();
            if pattern.is_empty() {
                let mut out = String::new();
                for (k, (_, ch)) in char_boundaries(&text).enumerate() {
                    if global || k == 0 {
                        let replaced = p.call(&[str_value_in(enc, "")])?;
                        out.push_str(&replaced.to_display_string());
                    }
                    if let Some(ch) = ch {
                        out.push(ch);
                    }
                }
                return Ok(str_value_in(enc, &out));
            }
            let mut out = String::new();
            let mut rest = text.as_str();
            loop {
                match rest.find(&pattern) {
                    Some(pos) if !pattern.is_empty() => {
                        out.push_str(&rest[..pos]);
                        let replaced = p.call(&[str_value_in(enc, &pattern)])?;
                        out.push_str(&replaced.to_display_string());
                        rest = &rest[pos + pattern.len()..];
                        if !global {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            out.push_str(rest);
            Ok(str_value_in(enc, &out))
        }
        (_, _) => unreachable!("sub/gsub pattern normalized to Str/Regexp above"),
    };
    result.map(|v| reencode_strs(&v, enc))
}
