//! `unicode_normalize` and `grapheme_clusters`: what Unicode says about a
//! sequence of characters, for the encodings that hold Unicode's.

use super::*;
use crate::collections::RStr;
use crate::enc::{EncKind, EncodingId, GB18030, US_ASCII, UTF_8};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// The string in the form `form` names, `:nfc` when there is none.
pub(super) fn normalized(recv: &RubyValue, form: Option<&RubyValue>) -> Result<RubyValue, Signal> {
    let s = recv_str!(recv);
    let enc = s.lock().encoding();
    if enc == US_ASCII {
        return Ok(recv.clone());
    }
    if enc != UTF_8 {
        if !(is_wide(enc) || enc == GB18030) {
            return Err(crate::dispatch::raise_error(
                "Encoding::CompatibilityError",
                format!("Unicode Normalization not appropriate for {}", enc.name()),
            ));
        }
        let encode = |v: &RubyValue, enc| {
            let enc = crate::builtins::encoding::encoding_value(enc);
            crate::dispatch::send_value(v, crate::Symbol::intern("encode"), &[enc], None)
        };
        return encode(&normalized(&encode(recv, UTF_8)?, form)?, enc);
    }
    let form = match form {
        None => crate::Symbol::intern("nfc"),
        Some(RubyValue::Symbol(form)) => *form,
        Some(other) => return Err(no_such_form(other.to_display_string())),
    };
    if !matches!(form.name_str(), "nfc" | "nfd" | "nfkc" | "nfkd") {
        return Err(no_such_form(form.name()));
    }
    guard_valid(recv)?;
    let buf = s.lock();
    let text = std::str::from_utf8(buf.bytes()).expect("a sound UTF-8 string");
    let text: String = match form.name_str() {
        "nfc" => text.nfc().collect(),
        "nfd" => text.nfd().collect(),
        "nfkc" => text.nfkc().collect(),
        _ => text.nfkd().collect(),
    };
    Ok(str_value(text))
}

fn no_such_form(form: String) -> Signal {
    arg_error!("Invalid normalization form {form}.")
}

fn is_wide(enc: EncodingId) -> bool {
    !enc.is_dummy() && matches!(enc.kind(), EncKind::Utf16 { .. } | EncKind::Utf32 { .. })
}

/// The extended grapheme clusters of UAX #29. An encoding without Unicode's
/// characters has none longer than a character of its own, and what is no
/// character at all is one by itself.
pub(super) fn grapheme_clusters(s: &RStr) -> Vec<RubyValue> {
    let buf = s.lock();
    let (bytes, enc) = (buf.bytes(), buf.encoding());
    if buf.ascii_only() && !bytes.contains(&b'\r') || !(enc == UTF_8 || is_wide(enc)) {
        drop(buf);
        return char_values(s);
    }
    // A control character is a cluster by itself wherever it stands, which is
    // what makes it a fair stand-in for bytes that are no character.
    let (mut text, mut ends, mut at) = (String::new(), Vec::new(), 0);
    while at < bytes.len() {
        let c = enc.char_at(&bytes[at..]);
        text.push(c.code.and_then(char::from_u32).unwrap_or('\0'));
        at += c.len;
        ends.push(at);
    }
    let (mut ends, mut from) = (ends.into_iter(), 0);
    text.graphemes(true)
        .map(|cluster| {
            let to = ends
                .nth(cluster.chars().count() - 1)
                .expect("an end per character");
            let part = buf.part(from..to);
            from = to;
            new_str(part)
        })
        .collect()
}
