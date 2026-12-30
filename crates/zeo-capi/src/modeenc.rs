//! `rb_io_extract_modeenc` and its two halves: what `open`'s mode and
//! keywords say about access flags and encodings.
//!
//! A line-for-line reading of `io.c` and `transcode.c`, over C's own
//! out-parameters. stringio calls it for every `StringIO.new`, and the answer
//! it takes back is a filled `struct rb_io_encoding`, not a Ruby object -- so
//! no Ruby method can stand in for it.
//!
//! The flags here are the POSIX ones: `DEFAULT_TEXTMODE`, `O_BINARY` and the
//! default newline decorator are all zero away from Windows.

use super::convert::{to_value, value_of};
use super::encoding::enc_arg;
use super::encoding_struct::token;
use super::io::{FMODE_BINMODE, FMODE_READABLE, FMODE_SETENC_BY_BOM, FMODE_TEXTMODE};
use super::io::{fmode_to_oflags, modestr_fmode, oflags_fmode};
use super::misc::Encoding;
use super::value::{Q_NIL, Value};
use std::ffi::c_int;
use zeo_rt::builtins::{arg_error, convert, wrong_arg_type};
use zeo_rt::encoding::{self, EncodingId};
use zeo_rt::{RHash, RubyValue, Signal, Symbol};

/// `ruby_econv_flag_type`, from `ruby/internal/encoding/transcode.h`.
mod econv {
    use std::ffi::c_int;
    pub const INVALID_REPLACE: c_int = 0x02;
    pub const UNDEF_REPLACE: c_int = 0x20;
    pub const UNDEF_HEX_CHARREF: c_int = 0x30;
    pub const NEWLINE_MASK: c_int = 0x7f00;
    pub const UNIVERSAL_NEWLINE: c_int = 0x0100;
    pub const CRLF_NEWLINE: c_int = 0x1000;
    pub const CR_NEWLINE: c_int = 0x2000;
    pub const LF_NEWLINE: c_int = 0x4000;
    pub const XML_TEXT: c_int = 0x8000;
    pub const XML_ATTR_CONTENT: c_int = 0x0001_0000;
    pub const XML_ATTR_QUOTE: c_int = 0x0010_0000;
}

/// `struct rb_io_encoding`, which the caller owns and this fills.
#[repr(C)]
pub struct IoEncoding {
    enc: Encoding,
    enc2: Encoding,
    ecflags: c_int,
    ecopts: Value,
}

/// The internal encoding a caller named. MRI spells `Off` as
/// `(rb_encoding *)Qnil` and `Default` as NULL.
#[derive(Clone, Copy, PartialEq)]
enum Internal {
    /// Nothing was said, so `Encoding.default_internal` decides.
    Default,
    /// `-` or nil: no transcoding.
    Off,
    Is(EncodingId),
}

/// `enc` and `enc2`: what the bytes are tagged with, and what they are
/// converted from. `None` is NULL.
#[derive(Clone, Copy)]
struct Encs {
    enc: Option<EncodingId>,
    enc2: Option<EncodingId>,
}

/// `rb_io_ext_int_to_encs`.
fn encs(ext: Option<EncodingId>, int: Internal, fmode: c_int) -> Encs {
    let external = ext.unwrap_or_else(encoding::default_external);
    let internal = match int {
        _ if external == encoding::ASCII_8BIT => None,
        Internal::Default => encoding::default_internal(),
        Internal::Off => None,
        Internal::Is(id) => Some(id),
    };
    match internal {
        Some(id) if fmode & FMODE_SETENC_BY_BOM != 0 || id != external => Encs {
            enc: Some(id),
            enc2: Some(external),
        },
        // The default external encoding stays NULL, so it follows a later
        // `Encoding.default_external=` -- unless the internal one named it.
        Some(id) => Encs {
            enc: Some(id),
            enc2: None,
        },
        None => Encs {
            enc: ext,
            enc2: None,
        },
    }
}

/// `parse_mode_enc`: the `ext`, `ext:int` or `ext:-` after a mode's first
/// colon, with an optional `BOM|` in front.
fn mode_encs(spec: &str, fmode: &mut c_int) -> Encs {
    let warn = zeo_rt::builtins::warning::rb_warn;
    let (mut ext, int) = match spec.rsplit_once(':') {
        Some((ext, int)) => (ext, Some(int)),
        None => (spec, None),
    };
    let has_bom = ext.len() > 4 && ext.as_bytes()[..4].eq_ignore_ascii_case(b"bom|");
    if has_bom {
        ext = &ext[4..];
        if ext.len() >= 3 && ext.as_bytes()[..3].eq_ignore_ascii_case(b"utf") {
            *fmode |= FMODE_SETENC_BY_BOM;
        } else {
            warn(&format!("BOM with non-UTF encoding {ext} is nonsense"));
            *fmode &= !FMODE_SETENC_BY_BOM;
        }
    }
    let find = |name: &str| {
        let found = encoding::find(name);
        if found.is_none() {
            warn(&format!("Unsupported encoding {name} ignored"));
        }
        found
    };
    let external = find(ext);
    let internal = match int {
        None => Internal::Default,
        Some("-") => Internal::Off,
        Some(name) => match find(name) {
            None => Internal::Default,
            same if same == external && *fmode & FMODE_SETENC_BY_BOM == 0 => Internal::Off,
            Some(id) => Internal::Is(id),
        },
    };
    encs(external, internal, *fmode)
}

/// The keyword's value, with an absent key and a nil both answering `None`.
fn option(opts: &RHash, name: &str) -> Option<RubyValue> {
    key(opts, name).filter(|v| !v.is_nil())
}

fn key(opts: &RHash, name: &str) -> Option<RubyValue> {
    zeo_rt::value::collections::hash_lookup(opts, &RubyValue::Symbol(Symbol::intern(name)))
}

/// The keywords, or `None` for nil.
///
/// # Safety
///
/// `v` must be a live `VALUE`.
unsafe fn options(v: Value) -> Result<Option<RHash>, Signal> {
    // SAFETY: the caller's contract.
    match unsafe { value_of(v) } {
        RubyValue::Nil => Ok(None),
        RubyValue::Hash(h) => Ok(Some(h)),
        other => Err(wrong_arg_type(&other, "Hash")),
    }
}

/// A named encoding, an `Encoding` or a String.
fn encoding_named(v: &RubyValue) -> Result<EncodingId, Signal> {
    // SAFETY: `to_value` just made the handle, and this scope keeps it.
    unsafe { enc_arg(to_value(v)?) }
}

fn text(v: &RubyValue) -> Result<String, Signal> {
    match convert::to_str(v)? {
        RubyValue::Str(s) => {
            let s = s.lock();
            if s.bytes().contains(&0) {
                return Err(arg_error!("string contains null byte"));
            }
            Ok(s.to_utf8_lossy().into_owned())
        }
        other => Err(wrong_arg_type(&other, "String")),
    }
}

/// `rb_io_extract_encoding_option`: `encoding:`, `external_encoding:` and
/// `internal_encoding:`. `None` when none of them was given.
fn encoding_option(opts: &RHash, fmode: &mut c_int) -> Result<Option<Encs>, Signal> {
    // A nil `external_encoding:` counts as absent; a nil `internal_encoding:`
    // turns transcoding off.
    let ext = option(opts, "external_encoding");
    let int = key(opts, "internal_encoding");
    let mut both = option(opts, "encoding");
    if ext.is_some() || int.is_some() {
        if let Some(e) = both.take() {
            let which = if ext.is_some() {
                "external"
            } else {
                "internal"
            };
            zeo_rt::builtins::warning::rb_warn(&format!(
                "Ignoring encoding parameter '{}': {which}_encoding is used",
                e.to_display_string()
            ));
        }
        let ext = ext.as_ref().map(encoding_named).transpose()?;
        let int = match int {
            None => Internal::Default,
            Some(RubyValue::Nil) => Internal::Off,
            Some(RubyValue::Str(s)) if s.lock().bytes() == b"-" => Internal::Off,
            Some(v) => Internal::Is(encoding_named(&v)?),
        };
        let int = match (ext, int) {
            (Some(e), Internal::Is(i)) if e == i => Internal::Off,
            _ => int,
        };
        return Ok(Some(encs(ext, int, 0)));
    }
    Ok(match both {
        None => None,
        Some(v @ RubyValue::Str(_)) => Some(mode_encs(&text(&v)?, fmode)),
        Some(v) => Some(encs(Some(encoding_named(&v)?), Internal::Default, 0)),
    })
}

/// `extract_binmode`: the `textmode:` and `binmode:` keywords.
fn binmode_options(opts: &RHash, fmode: &mut c_int) -> Result<(), Signal> {
    let both = || arg_error!("both textmode and binmode specified");
    for (name, own, other) in [
        ("textmode", FMODE_TEXTMODE, FMODE_BINMODE),
        ("binmode", FMODE_BINMODE, FMODE_TEXTMODE),
    ] {
        let Some(v) = option(opts, name) else {
            continue;
        };
        if *fmode & own != 0 {
            return Err(arg_error!("{name} specified twice"));
        }
        if *fmode & other != 0 {
            return Err(both());
        }
        if v.truthy() {
            *fmode |= own;
        }
    }
    Ok(())
}

/// `econv_opts`: the conversion keywords as `ECONV_*` bits.
fn econv_flags(opts: &RHash, mut flags: c_int) -> Result<c_int, Signal> {
    let symbol = |v: &RubyValue| match v {
        RubyValue::Symbol(s) => Some(s.to_string()),
        _ => None,
    };
    for (name, bit, what) in [
        ("invalid", econv::INVALID_REPLACE, "invalid"),
        ("undef", econv::UNDEF_REPLACE, "undefined"),
    ] {
        match option(opts, name) {
            None => {}
            Some(v) if symbol(&v).as_deref() == Some("replace") => flags |= bit,
            Some(_) => return Err(arg_error!("unknown value for {what} character option")),
        }
    }
    if option(opts, "replace").is_some() && flags & econv::INVALID_REPLACE == 0 {
        flags |= econv::UNDEF_REPLACE;
    }
    let unexpected = |v: &RubyValue, name: &str| match symbol(v) {
        Some(s) => arg_error!("unexpected value for {name} option: {s}"),
        None => arg_error!("unexpected value for {name} option"),
    };
    if let Some(v) = option(opts, "xml") {
        flags |= econv::UNDEF_HEX_CHARREF
            | match symbol(&v).as_deref() {
                Some("text") => econv::XML_TEXT,
                Some("attr") => econv::XML_ATTR_CONTENT | econv::XML_ATTR_QUOTE,
                _ => return Err(unexpected(&v, "xml")),
            };
    }
    let newline = option(opts, "newline");
    if let Some(v) = &newline {
        flags &= !econv::NEWLINE_MASK;
        flags |= match symbol(v).as_deref() {
            Some("universal") => econv::UNIVERSAL_NEWLINE,
            Some("crlf") => econv::CRLF_NEWLINE,
            Some("cr") => econv::CR_NEWLINE,
            Some("lf") => econv::LF_NEWLINE,
            _ => return Err(unexpected(v, "newline")),
        };
        // Everything below is the older spelling, and `newline:` wins.
        return Ok(flags);
    }
    let older: Vec<(RubyValue, c_int)> = [
        ("universal_newline", econv::UNIVERSAL_NEWLINE),
        ("crlf_newline", econv::CRLF_NEWLINE),
        ("cr_newline", econv::CR_NEWLINE),
        ("lf_newline", econv::LF_NEWLINE),
    ]
    .into_iter()
    .filter_map(|(name, bit)| Some((option(opts, name)?, bit)))
    .collect();
    if !older.is_empty() {
        flags &= !econv::NEWLINE_MASK;
        for (v, bit) in older {
            if v.truthy() {
                flags |= bit;
            }
        }
    }
    Ok(flags)
}

/// `rb_econv_prepare_options`: the `ECONV_*` bits, and the frozen Hash of
/// what no bit can say (`replace:` and `fallback:`), or nil.
fn econv_options(opts: &RHash, flags: c_int) -> Result<(c_int, RubyValue), Signal> {
    let flags = econv_flags(opts, flags)?;
    let mut kept = Vec::new();
    if let Some(v) = option(opts, "replace") {
        let RubyValue::Str(s) = convert::to_str(&v)? else {
            return Err(wrong_arg_type(&v, "String"));
        };
        let v = RubyValue::Str(s.clone());
        let send = |name| super::object::send(&v, name, &[]);
        if !send("valid_encoding?")?.truthy() {
            return Err(arg_error!(
                "replacement string is broken: {} as {}",
                send("dump")?.to_display_string(),
                s.lock().encoding().name()
            ));
        }
        let frozen = send("dup")?;
        frozen.freeze_value()?;
        kept.push((RubyValue::Symbol(Symbol::intern("replace")), frozen));
    }
    if let Some(v) = option(opts, "fallback") {
        let responds = |name| zeo_rt::dispatch::responds_to_value(&v, Symbol::intern(name), true);
        let usable = match &v {
            RubyValue::Hash(_) => Some(v.clone()),
            _ if responds("to_hash") => Some(super::object::send(&v, "to_hash", &[])?),
            _ if responds("[]") => Some(v.clone()),
            _ => None,
        };
        if let Some(v) = usable {
            kept.push((RubyValue::Symbol(Symbol::intern("fallback")), v));
        }
    }
    if kept.is_empty() {
        return Ok((flags, RubyValue::Nil));
    }
    let kept = RubyValue::Hash(zeo_rt::value::collections::hash_new(kept));
    kept.freeze_value()?;
    Ok((flags, kept))
}

/// What a mode argument says: the String or Integer kept for the caller, the
/// two flag words, and the encodings with whether the mode named them.
struct Mode {
    value: RubyValue,
    oflags: c_int,
    fmode: c_int,
    encs: Encs,
    named: bool,
}

fn read_mode(mode: &RubyValue) -> Result<Mode, Signal> {
    let plain = encs(None, Internal::Default, 0);
    if mode.is_nil() {
        return Ok(Mode {
            value: RubyValue::Nil,
            oflags: libc::O_RDONLY,
            fmode: FMODE_READABLE,
            encs: plain,
            named: false,
        });
    }
    let responds = |name| zeo_rt::dispatch::responds_to_value(mode, Symbol::intern(name), true);
    if matches!(mode, RubyValue::Int(_))
        || (!matches!(mode, RubyValue::Str(_)) && responds("to_int"))
    {
        let value = convert::to_int(mode)?;
        let oflags = int_flags(&value)?;
        return Ok(Mode {
            value,
            oflags,
            fmode: oflags_fmode(oflags),
            encs: plain,
            named: false,
        });
    }
    let value = convert::to_str(mode)?;
    let spelled = text(&value)?;
    let mut fmode = modestr_fmode(&spelled)?;
    let oflags = fmode_to_oflags(fmode);
    let (encs, named) = match spelled.split_once(':') {
        Some((_, spec)) => (mode_encs(spec, &mut fmode), true),
        None => {
            let ext = (fmode & FMODE_BINMODE != 0).then_some(encoding::ASCII_8BIT);
            (encs(ext, Internal::Default, fmode), false)
        }
    };
    Ok(Mode {
        value,
        oflags,
        fmode,
        encs,
        named,
    })
}

fn int_flags(v: &RubyValue) -> Result<c_int, Signal> {
    match convert::to_int(v)? {
        RubyValue::Int(n) => c_int::try_from(n)
            .map_err(|_| zeo_rt::builtins::range_error!("integer {n} too big to convert to 'int'")),
        other => Err(wrong_arg_type(&other, "Integer")),
    }
}

/// `validate_enc_binmode`, with the text flag it settles.
fn validate(fmode: c_int, ecflags: c_int, encs: Encs) -> Result<c_int, Signal> {
    let external = encs.enc.unwrap_or_else(encoding::default_external);
    let binary = fmode & FMODE_BINMODE != 0;
    let newline = ecflags & econv::NEWLINE_MASK != 0;
    if fmode & FMODE_READABLE != 0 && encs.enc2.is_none() && !binary && !external.ascii_compatible()
    {
        return Err(arg_error!("ASCII incompatible encoding needs binmode"));
    }
    match (binary, newline) {
        (true, true) => Err(arg_error!("newline decorator with binary mode")),
        (false, true) => Ok(fmode | FMODE_TEXTMODE),
        (_, false) => Ok(fmode & !FMODE_TEXTMODE),
    }
}

fn pointer(id: Option<EncodingId>) -> Encoding {
    id.map_or(std::ptr::null(), token)
}

crate::cext_fn! {
    /// `rb_econv_prepare_options(opthash, &ecopts, ecflags)`.
    fn rb_econv_prepare_options(opthash: Value, ecopts: *mut Value, ecflags: c_int) -> c_int {
        // SAFETY: the caller's live `VALUE`.
        let (flags, kept) = match unsafe { options(opthash)? } {
            None => (ecflags, RubyValue::Nil),
            Some(h) => econv_options(&h, ecflags)?,
        };
        let kept = to_value(&kept)?;
        // SAFETY: the caller's own out-parameter.
        unsafe { ecopts.write(kept) };
        Ok(flags)
    }

    fn rb_econv_prepare_opts(opthash: Value, ecopts: *mut Value) -> c_int {
        // SAFETY: the same arguments under the same contract.
        Ok(unsafe { rb_econv_prepare_options(opthash, ecopts, 0) })
    }

    /// `rb_io_extract_encoding_option`: 1 when a keyword named an encoding,
    /// and the two pointers are written only then.
    fn rb_io_extract_encoding_option(
        opt: Value,
        enc_p: *mut Encoding,
        enc2_p: *mut Encoding,
        fmode_p: *mut c_int,
    ) -> c_int {
        // SAFETY: the caller's live `VALUE`.
        let Some(opts) = (unsafe { options(opt)? }) else {
            return Ok(0);
        };
        // SAFETY: a caller may pass no mode word; one it passes is its own.
        let mut fmode = unsafe { fmode_p.as_ref() }.copied().unwrap_or(0);
        let Some(encs) = encoding_option(&opts, &mut fmode)? else {
            return Ok(0);
        };
        // SAFETY: the caller's own out-parameters.
        unsafe {
            enc_p.write(pointer(encs.enc));
            enc2_p.write(pointer(encs.enc2));
            if let Some(p) = fmode_p.as_mut() {
                *p = fmode;
            }
        }
        Ok(1)
    }

    /// `rb_io_extract_modeenc(&mode, &perm, opthash, &oflags, &fmode, &conv)`:
    /// everything `open`'s mode argument and keywords say.
    fn rb_io_extract_modeenc(
        vmode_p: *mut Value,
        vperm_p: *mut Value,
        opthash: Value,
        oflags_p: *mut c_int,
        fmode_p: *mut c_int,
        convconfig_p: *mut IoEncoding,
    ) -> () {
        // SAFETY: the caller's own slot, holding a live `VALUE`.
        let given = unsafe { value_of(vmode_p.read()) };
        let mut mode = read_mode(&given)?;
        let mut ecflags = 0;
        let mut ecopts = Q_NIL;
        // SAFETY: the caller's live `VALUE`.
        let opts = unsafe { options(opthash)? };
        if let Some(opts) = &opts {
            if let Some(v) = option(opts, "mode") {
                if !mode.value.is_nil() {
                    return Err(arg_error!("mode specified twice"));
                }
                mode = read_mode(&v)?;
            }
            if let Some(v) = option(opts, "flags") {
                mode.oflags |= int_flags(&v)?;
                mode.value = RubyValue::Int(i64::from(mode.oflags));
                mode.fmode = oflags_fmode(mode.oflags);
            }
            binmode_options(opts, &mut mode.fmode)?;
        }
        if mode.fmode & FMODE_BINMODE != 0 && !mode.named {
            mode.encs = encs(Some(encoding::ASCII_8BIT), Internal::Default, mode.fmode);
        }
        let text_read = FMODE_READABLE | FMODE_TEXTMODE;
        if mode.fmode & text_read == text_read && mode.fmode & FMODE_BINMODE == 0 {
            ecflags = econv::UNIVERSAL_NEWLINE;
        }
        if let Some(opts) = &opts {
            // SAFETY: a caller may pass no slot; one it passes is its own.
            if let (Some(v), Some(slot)) = (option(opts, "perm"), unsafe { vperm_p.as_mut() }) {
                if *slot != Q_NIL {
                    return Err(arg_error!("perm specified twice"));
                }
                *slot = to_value(&v)?;
            }
            if let Some(encs) = encoding_option(opts, &mut mode.fmode)? {
                if mode.named {
                    return Err(arg_error!("encoding specified twice"));
                }
                mode.encs = encs;
            }
            let (flags, kept) = econv_options(opts, ecflags)?;
            ecflags = flags;
            ecopts = to_value(&kept)?;
        }
        let fmode = validate(mode.fmode, ecflags, mode.encs)?;
        let vmode = to_value(&mode.value)?;
        // SAFETY: the caller's own out-parameters.
        unsafe {
            vmode_p.write(vmode);
            oflags_p.write(mode.oflags);
            fmode_p.write(fmode);
            convconfig_p.write(IoEncoding {
                enc: pointer(mode.encs.enc),
                enc2: pointer(mode.encs.enc2),
                ecflags,
                ecopts,
            });
        }
        Ok(())
    }
}
