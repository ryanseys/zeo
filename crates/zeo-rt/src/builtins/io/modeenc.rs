//! What `open`'s mode argument and keywords say: access flags, encodings and
//! newline conversion.
//!
//! A line-for-line reading of `io.c` and `transcode.c`. `StringIO.new` asks
//! here, and so does `rb_io_extract_modeenc`, which C extensions call.
//!
//! The flags here are the POSIX ones: `DEFAULT_TEXTMODE`, `O_BINARY` and the
//! default newline decorator are all zero away from Windows.

use crate::builtins::encoding::arg_encoding;
use crate::builtins::{arg_error, convert, range_error, wrong_arg_type};
use crate::encoding::{self, EncodingId};
use crate::value::collections::RHash;
use crate::{RubyValue, Signal, Symbol};
use std::ffi::c_int;

/// The `FMODE_*` bits, as `ruby/io.h` spells them. `fmode_bits` on the
/// builtins side answers the same numbers for an IO's own mode word.
pub const FMODE_READABLE: c_int = 0x0001;
pub const FMODE_WRITABLE: c_int = 0x0002;
pub const FMODE_READWRITE: c_int = FMODE_READABLE | FMODE_WRITABLE;
pub const FMODE_BINMODE: c_int = 0x0004;
pub const FMODE_SYNC: c_int = 0x0008;
pub const FMODE_APPEND: c_int = 0x0040;
const FMODE_CREATE: c_int = 0x0080;
const FMODE_EXCL: c_int = 0x0400;
pub const FMODE_TRUNC: c_int = 0x0800;
pub const FMODE_TEXTMODE: c_int = 0x1000;
pub const FMODE_SETENC_BY_BOM: c_int = 0x0010_0000;

/// `rb_io_modestr_fmode`'s parse, shared with the oflags spelling.
pub fn modestr_fmode(text: &str) -> Result<c_int, Signal> {
    let bad = || arg_error!("invalid access mode {text}");
    let mut chars = text.chars();
    let mut fmode = match chars.next() {
        Some('r') => FMODE_READABLE,
        Some('w') => FMODE_WRITABLE | FMODE_TRUNC | FMODE_CREATE,
        Some('a') => FMODE_WRITABLE | FMODE_APPEND | FMODE_CREATE,
        _ => return Err(bad()),
    };
    let rest = chars.as_str();
    for (i, c) in rest.char_indices() {
        match c {
            'b' => fmode |= FMODE_BINMODE,
            't' => fmode |= FMODE_TEXTMODE,
            '+' => fmode |= FMODE_READWRITE,
            'x' => {
                if !text.starts_with('w') {
                    return Err(bad());
                }
                fmode |= FMODE_EXCL;
            }
            ':' => {
                let name = rest[i + 1..].split(':').next().unwrap_or("");
                if name.len() > 4 && name[..4].eq_ignore_ascii_case("bom|") {
                    fmode |= FMODE_SETENC_BY_BOM;
                }
                break;
            }
            _ => return Err(bad()),
        }
    }
    if fmode & FMODE_BINMODE != 0 && fmode & FMODE_TEXTMODE != 0 {
        return Err(bad());
    }
    Ok(fmode)
}

pub fn fmode_to_oflags(fmode: c_int) -> c_int {
    let mut o = match fmode & FMODE_READWRITE {
        FMODE_READABLE => libc::O_RDONLY,
        FMODE_WRITABLE => libc::O_WRONLY,
        FMODE_READWRITE => libc::O_RDWR,
        _ => 0,
    };
    if fmode & FMODE_APPEND != 0 {
        o |= libc::O_APPEND;
    }
    if fmode & FMODE_TRUNC != 0 {
        o |= libc::O_TRUNC;
    }
    if fmode & FMODE_CREATE != 0 {
        o |= libc::O_CREAT;
    }
    if fmode & FMODE_EXCL != 0 {
        o |= libc::O_EXCL;
    }
    o
}

/// `rb_io_oflags_fmode`: the `FMODE_*` bits an `open(2)` flag word means.
pub fn oflags_fmode(oflags: c_int) -> c_int {
    let mut fmode = match oflags & libc::O_ACCMODE {
        libc::O_WRONLY => FMODE_WRITABLE,
        libc::O_RDWR => FMODE_READWRITE,
        _ => FMODE_READABLE,
    };
    if oflags & libc::O_APPEND != 0 {
        fmode |= FMODE_APPEND;
    }
    if oflags & libc::O_TRUNC != 0 {
        fmode |= FMODE_TRUNC;
    }
    if oflags & libc::O_CREAT != 0 {
        fmode |= FMODE_CREATE;
    }
    if oflags & libc::O_EXCL != 0 {
        fmode |= FMODE_EXCL;
    }
    fmode
}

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
pub struct Encs {
    pub enc: Option<EncodingId>,
    pub enc2: Option<EncodingId>,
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
    let warn = crate::builtins::warning::rb_warn;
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
    crate::value::collections::hash_lookup(opts, &RubyValue::Symbol(Symbol::intern(name)))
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
pub fn encoding_option(opts: &RHash, fmode: &mut c_int) -> Result<Option<Encs>, Signal> {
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
            crate::builtins::warning::rb_warn(&format!(
                "Ignoring encoding parameter '{}': {which}_encoding is used",
                e.to_display_string()
            ));
        }
        let ext = ext.as_ref().map(arg_encoding).transpose()?;
        let int = match int {
            None => Internal::Default,
            Some(RubyValue::Nil) => Internal::Off,
            Some(RubyValue::Str(s)) if s.lock().bytes() == b"-" => Internal::Off,
            Some(v) => Internal::Is(arg_encoding(&v)?),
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
        Some(v) => Some(encs(Some(arg_encoding(&v)?), Internal::Default, 0)),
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
pub fn econv_options(opts: &RHash, flags: c_int) -> Result<(c_int, RubyValue), Signal> {
    let flags = econv_flags(opts, flags)?;
    let mut kept = Vec::new();
    if let Some(v) = option(opts, "replace") {
        let RubyValue::Str(s) = convert::to_str(&v)? else {
            return Err(wrong_arg_type(&v, "String"));
        };
        let v = RubyValue::Str(s.clone());
        let send = |name| send(&v, name);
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
        let responds = |name| crate::dispatch::responds_to_value(&v, Symbol::intern(name), true);
        let usable = match &v {
            RubyValue::Hash(_) => Some(v.clone()),
            _ if responds("to_hash") => Some(send(&v, "to_hash")?),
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
    let kept = RubyValue::Hash(crate::value::collections::hash_new(kept));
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
    let responds = |name| crate::dispatch::responds_to_value(mode, Symbol::intern(name), true);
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
        RubyValue::Int(n) => {
            c_int::try_from(n).map_err(|_| range_error!("integer {n} too big to convert to 'int'"))
        }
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

/// Everything the arguments of an `open` say about access and encoding.
pub struct Opened {
    /// The mode as given, a String or Integer, or nil.
    pub mode: RubyValue,
    pub perm: RubyValue,
    pub oflags: c_int,
    pub fmode: c_int,
    pub encs: Encs,
    pub ecflags: c_int,
    pub ecopts: RubyValue,
}

fn send(v: &RubyValue, name: &str) -> Result<RubyValue, Signal> {
    crate::dispatch::send_value(v, Symbol::intern(name), &[], None)
}

/// `rb_io_extract_modeenc`. `perm` is nil for a caller that was given none.
pub fn open_mode(
    mode: &RubyValue,
    mut perm: RubyValue,
    opts: Option<&RHash>,
) -> Result<Opened, Signal> {
    let mut mode = read_mode(mode)?;
    let mut ecflags = 0;
    let mut ecopts = RubyValue::Nil;
    if let Some(opts) = opts {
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
    if let Some(opts) = opts {
        if let Some(v) = option(opts, "perm") {
            if !perm.is_nil() {
                return Err(arg_error!("perm specified twice"));
            }
            perm = v;
        }
        if let Some(encs) = encoding_option(opts, &mut mode.fmode)? {
            if mode.named {
                return Err(arg_error!("encoding specified twice"));
            }
            mode.encs = encs;
        }
        (ecflags, ecopts) = econv_options(opts, ecflags)?;
    }
    Ok(Opened {
        fmode: validate(mode.fmode, ecflags, mode.encs)?,
        mode: mode.value,
        perm,
        oflags: mode.oflags,
        encs: mode.encs,
        ecflags,
        ecopts,
    })
}
