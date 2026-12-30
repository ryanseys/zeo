//! `scrub`: the string with each broken run of bytes replaced.
//!
//! Walked rather than transcoded: a transcode re-encodes every sound
//! character on the way, so one its table does not map would be replaced too,
//! and a block has nowhere to go through it.

use super::*;
use crate::collections::RStr;
use crate::enc::{EncKind, EncodingId, MbFamily};

/// What stands in for broken bytes unless the call says: U+FFFD in a Unicode
/// encoding, `?` in any other.
fn default_replacement(enc: EncodingId) -> Vec<u8> {
    let unicode = matches!(
        enc.kind(),
        EncKind::Utf8 | EncKind::Utf16 { .. } | EncKind::Utf32 { .. }
    );
    let code = if unicode { 0xFFFD } else { u32::from(b'?') };
    enc.encode_code(code).unwrap_or_else(|| b"?".to_vec())
}

/// The bytes of a replacement, which has to be sound in `enc` itself.
fn replacement(v: &RubyValue, enc: EncodingId) -> Result<Vec<u8>, Signal> {
    let s = convert::to_rstr(v)?;
    if !s.lock().valid_encoding() {
        return Err(arg_error!(
            "replacement must be valid byte sequence '{}'",
            RubyValue::Str(s.clone()).inspect_string()
        ));
    }
    let s = s.lock();
    let fits = if s.ascii_only() {
        enc.min_char_len() == 1
    } else {
        s.encoding() == enc
    };
    if !fits {
        return Err(crate::dispatch::raise_error(
            "Encoding::CompatibilityError",
            format!(
                "incompatible character encodings: {} and {}",
                enc.inspect_name(),
                s.encoding().inspect_name()
            ),
        ));
    }
    Ok(s.bytes().to_vec())
}

/// The scrubbed string, `None` when there is nothing to replace. A block gets
/// each broken run in the string's own encoding and answers what replaces it.
pub(super) fn scrub(
    s: &RStr,
    arg: Option<&RubyValue>,
    block: Option<RubyValue>,
) -> Result<Option<StrBuf>, Signal> {
    let arg = arg.filter(|v| !v.is_nil());
    if arg.is_some() && block.is_some() {
        return Err(arg_error!("both of block and replacement given"));
    }
    let buf = s.lock().clone();
    if buf.valid_encoding() {
        return Ok(None);
    }
    let enc = buf.encoding();
    let fixed = match (arg, &block) {
        (Some(v), _) => replacement(v, enc)?,
        (None, Some(_)) => Vec::new(),
        (None, None) => default_replacement(enc),
    };
    if enc.is_dummy() {
        return Ok(None);
    }
    let bytes = buf.bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let c = enc.char_at(rest);
        if c.code.is_some() {
            out.extend_from_slice(&rest[..c.len]);
            at += c.len;
            continue;
        }
        let broken = &rest[..broken_len(enc, rest)];
        match &block {
            Some(RubyValue::Proc(p)) => {
                let answer = p.call(&[new_str(StrBuf::from_bytes(broken.to_vec(), enc))])?;
                out.extend_from_slice(&replacement(&answer, enc)?);
            }
            _ => out.extend_from_slice(&fixed),
        }
        at += broken.len();
    }
    Ok(Some(StrBuf::from_bytes(out, enc)))
}

/// How many bytes are replaced as one: all the string has left when it ends
/// within a character, and otherwise as many as would have begun one.
fn broken_len(enc: EncodingId, rest: &[u8]) -> usize {
    if enc.needs_more(rest) {
        return rest.len();
    }
    let longest = match enc.kind() {
        EncKind::Utf8 | EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => 4,
        EncKind::MultiByte(MbFamily::Gb18030) => 4,
        EncKind::MultiByte(MbFamily::EucJp) => 3,
        EncKind::MultiByte(_) => 2,
        _ => 1,
    };
    let least = enc.min_char_len();
    let most = longest.min(rest.len()) - least.min(rest.len());
    (least + 1..=most)
        .rev()
        .find(|len| len % least == 0 && enc.needs_more(&rest[..*len]))
        .unwrap_or(least)
        .min(rest.len())
}
