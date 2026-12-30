//! What a mode string, a set of `O_*` flags and an options Hash say about the
//! stream they open -- `rb_io_extract_modeenc` and `rb_io_ext_int_to_encs`,
//! which every way of opening one goes through.

use super::*;
use crate::builtins::string::parse_encode_opts;
use crate::encoding::{self, EncodingId, NewlineMode, TranscodeOptions};

/// How a stream's bytes and a program's characters relate.
#[derive(Clone, Default)]
pub(crate) struct Encodings {
    /// What the bytes are. `None` is "nobody said", which reads as
    /// `Encoding.default_external` and leaves writes alone.
    pub(crate) ext: Option<EncodingId>,
    /// What a read converts them to. `None` converts nothing.
    pub(crate) int: Option<EncodingId>,
    /// The options `encode` would take, when any were given.
    pub(crate) opts: Option<Arc<ConvOpts>>,
}

#[derive(Default)]
pub(crate) struct ConvOpts {
    /// `invalid:`, `undef:`, `replace:` and `xml:`.
    pub(crate) encode: TranscodeOptions,
    /// What a written newline becomes.
    pub(crate) newline: Option<NewlineMode>,
    /// Whether a read turns CR and CRLF into LF.
    pub(crate) universal: bool,
}

impl Encodings {
    /// The encoding of the strings a read answers.
    pub(super) fn read(&self) -> EncodingId {
        self.int
            .or(self.ext)
            .unwrap_or_else(encoding::default_external)
    }

    /// Whether a character read goes through a converter.
    pub(super) fn converts_reads(&self) -> bool {
        self.int.is_some() || self.opts.as_ref().is_some_and(|o| o.universal)
    }

    pub(super) fn binary() -> Encodings {
        Encodings {
            ext: Some(encoding::ASCII_8BIT),
            ..Default::default()
        }
    }
}

/// The internal half of an encoding pair as a program can ask for it.
#[derive(Clone, Copy)]
enum Internal {
    /// Not named: `Encoding.default_internal` decides.
    Default,
    /// `nil` or `"-"`: convert nothing.
    Off,
    To(EncodingId),
}

/// `rb_io_ext_int_to_encs`.
fn pair(
    ext: Option<EncodingId>,
    int: Internal,
    by_bom: bool,
) -> (Option<EncodingId>, Option<EncodingId>) {
    let named = ext.is_some();
    let ext = ext.unwrap_or_else(encoding::default_external);
    let int = match int {
        _ if ext == encoding::ASCII_8BIT => None,
        Internal::Default => encoding::default_internal(),
        Internal::Off => None,
        Internal::To(id) => Some(id),
    };
    match int {
        Some(int) if by_bom || int != ext => (Some(ext), Some(int)),
        // An unnamed external encoding stays unnamed, so that a later change
        // of the default is seen -- unless a default internal encoding equal
        // to it pinned it.
        None if !named => (None, None),
        _ => (Some(ext), None),
    }
}

/// Everything one open asks for.
pub(crate) struct OpenMode {
    pub(crate) flags: libc::c_int,
    pub(crate) perm: Option<libc::mode_t>,
    /// Whether the caller named a mode or flags at all. When not, a handle over
    /// an open descriptor does what the descriptor allows.
    pub(crate) named: bool,
    pub(crate) binary: bool,
    /// The external encoding is whatever a byte-order mark says.
    pub(crate) by_bom: bool,
    pub(crate) encodings: Encodings,
}

impl OpenMode {
    pub(crate) fn readable(&self) -> bool {
        self.flags & libc::O_ACCMODE != libc::O_WRONLY
    }

    pub(crate) fn writable(&self) -> bool {
        self.flags & libc::O_ACCMODE != libc::O_RDONLY
    }
}

struct Parsed {
    flags: libc::c_int,
    binary: bool,
    text: bool,
    by_bom: bool,
    /// The mode string named an encoding.
    has_enc: bool,
    pair: (Option<EncodingId>, Option<EncodingId>),
}

/// A mode argument on its own: nothing, flags, or a string.
fn parse_mode(mode: Option<&RubyValue>) -> Result<Parsed, Signal> {
    let mut m = Parsed {
        flags: libc::O_RDONLY,
        binary: false,
        text: false,
        by_bom: false,
        has_enc: false,
        pair: pair(None, Internal::Default, false),
    };
    let Some(mode) = mode.filter(|v| !v.is_nil()) else {
        return Ok(m);
    };
    if !matches!(mode, RubyValue::Str(_))
        && let Some(flags) = convert::check_to_int(mode)?
    {
        m.flags = int_flags(&flags)?;
        return Ok(m);
    }
    let text = convert::to_rstr(mode)?.lock().to_utf8_lossy().into_owned();
    let access = crate::builtins::file::split_mode(&text).0;
    if text.contains('\0') {
        return Err(arg_error!("string contains null byte"));
    }
    m.flags = crate::builtins::file::mode_oflags(&text)?;
    m.binary = access.contains('b');
    m.text = access.contains('t');
    if m.binary && m.text {
        return Err(arg_error!("invalid access mode {text}"));
    }
    match text.split_once(':') {
        Some((_, spec)) => {
            m.has_enc = true;
            m.pair = parse_spec(spec, &mut m.by_bom);
        }
        None => {
            let ext = m.binary.then_some(encoding::ASCII_8BIT);
            m.pair = pair(ext, Internal::Default, false);
        }
    }
    Ok(m)
}

fn int_flags(v: &RubyValue) -> Result<libc::c_int, Signal> {
    let n = convert::to_index(v)?;
    libc::c_int::try_from(n).map_err(|_| {
        crate::builtins::range_error!(
            "integer {n} too {} to convert to 'int'",
            if n < 0 { "small" } else { "big" }
        )
    })
}

/// `parse_mode_enc`: `ext`, `ext:int`, `BOM|utf-8`. A name nobody knows is
/// warned about and skipped, where an `external_encoding:` raises.
fn parse_spec(spec: &str, by_bom: &mut bool) -> (Option<EncodingId>, Option<EncodingId>) {
    let (mut ext, int) = match spec.rsplit_once(':') {
        Some((e, i)) => (e, Some(i)),
        None => (spec, None),
    };
    let bom = ext
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("bom|"));
    if *by_bom || bom {
        if bom {
            ext = &ext[4..];
        }
        *by_bom = ext
            .get(..4)
            .is_some_and(|head| head.eq_ignore_ascii_case("utf-"));
        if !*by_bom {
            crate::builtins::warning::rb_warn(&format!(
                "BOM with non-UTF encoding {ext} is nonsense"
            ));
        }
    }
    let known = |name: &str| {
        let id = encoding::find(name);
        if id.is_none() {
            crate::builtins::warning::rb_warn(&format!("Unsupported encoding {name} ignored"));
        }
        id
    };
    let ext = known(ext);
    let int = match int {
        None => Internal::Default,
        Some("-") => Internal::Off,
        Some(name) => match known(name) {
            None => Internal::Default,
            id if !*by_bom && id == ext => Internal::Off,
            Some(id) => Internal::To(id),
        },
    };
    pair(ext, int, *by_bom)
}

/// The value under `name`, with an absent key told apart from a nil one.
pub(super) fn lookup(opts: &crate::RHash, name: &str) -> Option<RubyValue> {
    crate::collections::hash_lookup(opts, &RubyValue::Symbol(crate::Symbol::intern(name)))
}

pub(super) fn named_option(opts: &crate::RHash, name: &str) -> Option<RubyValue> {
    lookup(opts, name).filter(|v| !v.is_nil())
}

/// An external encoding and an internal one.
type EncodingPair = (Option<EncodingId>, Option<EncodingId>);

/// `rb_io_extract_encoding_option`. `None` when no encoding option is there.
pub(super) fn encoding_options(
    opts: &crate::RHash,
    by_bom: &mut bool,
) -> Result<Option<EncodingPair>, Signal> {
    let ext = lookup(opts, "external_encoding");
    let int = lookup(opts, "internal_encoding");
    let mut both = named_option(opts, "encoding");
    if let Some(v) = &both
        && (ext.is_some() || int.is_some())
    {
        let used = if ext.is_none() {
            "internal"
        } else {
            "external"
        };
        crate::builtins::warning::rb_warn(&format!(
            "Ignoring encoding parameter '{}': {used}_encoding is used",
            v.to_display_string()
        ));
        both = None;
    }
    if let Some(v) = both {
        return Ok(Some(match convert::check_to_str(&v)? {
            Some(RubyValue::Str(s)) => {
                let spec = s.lock().to_utf8_lossy().into_owned();
                parse_spec(&spec, by_bom)
            }
            _ => pair(
                Some(crate::builtins::encoding::arg_encoding(&v)?),
                Internal::Default,
                *by_bom,
            ),
        }));
    }
    if ext.is_none() && int.is_none() {
        return Ok(None);
    }
    let ext = match ext {
        None | Some(RubyValue::Nil) => None,
        Some(v) => Some(crate::builtins::encoding::arg_encoding(&v)?),
    };
    let int = match int {
        None => Internal::Default,
        Some(RubyValue::Nil) => Internal::Off,
        Some(v) if is_dash(&v)? => Internal::Off,
        Some(v) => match crate::builtins::encoding::arg_encoding(&v)? {
            id if Some(id) == ext => Internal::Off,
            id => Internal::To(id),
        },
    };
    Ok(Some(pair(ext, int, *by_bom)))
}

/// `"-"`, the internal encoding that asks for no conversion.
fn is_dash(v: &RubyValue) -> Result<bool, Signal> {
    Ok(match convert::check_to_str(v)? {
        Some(RubyValue::Str(s)) => s.lock().bytes() == b"-",
        _ => false,
    })
}

/// `extract_binmode`: `textmode:` and `binmode:`.
pub(super) fn binmode_options(
    opts: &crate::RHash,
    binary: &mut bool,
    text: &mut bool,
) -> Result<(), Signal> {
    let both = || arg_error!("both textmode and binmode specified");
    if let Some(v) = named_option(opts, "textmode") {
        if *text {
            return Err(arg_error!("textmode specified twice"));
        }
        if *binary {
            return Err(both());
        }
        *text = v.truthy();
    }
    if let Some(v) = named_option(opts, "binmode") {
        if *binary {
            return Err(arg_error!("binmode specified twice"));
        }
        if *text {
            return Err(both());
        }
        *binary = v.truthy();
    }
    match *binary && *text {
        true => Err(both()),
        false => Ok(()),
    }
}

/// `rb_econv_prepare_options` over the options an open can carry.
fn conversion(opts: Option<&crate::RHash>, text: bool) -> Result<Option<Arc<ConvOpts>>, Signal> {
    let mut encode = parse_encode_opts(opts)?;
    let newline = encode.newline.take();
    let universal = text || newline == Some(NewlineMode::Universal);
    let newline = newline.filter(|n| *n != NewlineMode::Universal);
    let plain = !encode.invalid_replace
        && !encode.undef_replace
        && encode.replace.is_none()
        && encode.xml.is_none();
    Ok((universal || newline.is_some() || !plain).then(|| {
        Arc::new(ConvOpts {
            encode,
            newline,
            universal,
        })
    }))
}

/// `validate_enc_binmode`.
fn validate(readable: bool, binary: bool, e: &Encodings) -> Result<(), Signal> {
    let ext = e.ext.unwrap_or_else(encoding::default_external);
    if readable && e.int.is_none() && !binary && !ext.ascii_compatible() {
        return Err(arg_error!("ASCII incompatible encoding needs binmode"));
    }
    let newline = e
        .opts
        .as_ref()
        .is_some_and(|o| o.universal || o.newline.is_some());
    if binary && newline {
        return Err(arg_error!("newline decorator with binary mode"));
    }
    Ok(())
}

/// `rb_io_extract_modeenc`: the mode, the permission and the options of one
/// open, with everything that contradicts itself refused.
pub(crate) fn open_mode(
    mode: Option<&RubyValue>,
    perm: Option<&RubyValue>,
    opts: Option<&RubyValue>,
) -> Result<OpenMode, Signal> {
    let mut m = parse_mode(mode)?;
    let mut named = mode.is_some_and(|v| !v.is_nil());
    let opts = match opts {
        Some(RubyValue::Hash(h)) => Some(h),
        _ => None,
    };
    let mut perm = perm.filter(|v| !v.is_nil()).cloned();
    if let Some(h) = opts {
        if let Some(v) = named_option(h, "mode") {
            if std::mem::replace(&mut named, true) {
                return Err(arg_error!("mode specified twice"));
            }
            m = parse_mode(Some(&v))?;
        }
        if let Some(v) = named_option(h, "flags") {
            named = true;
            m.flags |= int_flags(&convert::to_int(&v)?)?;
        }
        binmode_options(h, &mut m.binary, &mut m.text)?;
        if m.binary && !m.has_enc {
            m.pair = pair(Some(encoding::ASCII_8BIT), Internal::Default, m.by_bom);
        }
        if let Some(v) = named_option(h, "perm") {
            if perm.is_some() {
                return Err(arg_error!("perm specified twice"));
            }
            perm = Some(v);
        }
        if let Some(named) = encoding_options(h, &mut m.by_bom)? {
            if m.has_enc {
                return Err(arg_error!("encoding specified twice"));
            }
            m.pair = named;
        }
    }
    let readable = m.flags & libc::O_ACCMODE != libc::O_WRONLY;
    let encodings = Encodings {
        ext: m.pair.0,
        int: m.pair.1,
        opts: conversion(opts, m.text && readable)?,
    };
    validate(readable, m.binary, &encodings)?;
    Ok(OpenMode {
        flags: m.flags,
        perm: match perm {
            Some(v) => Some(convert::to_index(&v)? as libc::mode_t),
            None => None,
        },
        named,
        binary: m.binary,
        by_bom: m.by_bom,
        encodings,
    })
}

/// The name of an encoding, as a String gives it.
fn encoding_name(s: &crate::RStr) -> Result<String, Signal> {
    let s = s.lock();
    if !s.encoding().ascii_compatible() {
        return Err(arg_error!("invalid encoding name (non ASCII)"));
    }
    if s.bytes().contains(&0) {
        return Err(arg_error!("string contains null byte"));
    }
    Ok(s.to_utf8_lossy().into_owned())
}

/// `io_encoding_set`, for `IO#set_encoding` and `IO.pipe`.
pub(super) fn set_encoding(
    now: &Encodings,
    readable: bool,
    binary: bool,
    ext: &RubyValue,
    int: &RubyValue,
    opts: Option<&RubyValue>,
) -> Result<Encodings, Signal> {
    use crate::builtins::encoding::arg_encoding;
    let opts = match opts {
        Some(RubyValue::Hash(h)) => Some(h),
        _ => None,
    };
    // `find_encoding`: a name nobody knows is warned about and skipped.
    let known = |v: &RubyValue| -> Result<Option<EncodingId>, Signal> {
        match convert::check_to_str(v)? {
            Some(RubyValue::Str(s)) => {
                let name = encoding_name(&s)?;
                let id = encoding::find(&name);
                if id.is_none() {
                    crate::builtins::warning::rb_warn(&format!(
                        "Unsupported encoding {name} ignored"
                    ));
                }
                Ok(id)
            }
            _ => arg_encoding(v).map(Some),
        }
    };
    let named = if !int.is_nil() {
        let ext = known(ext)?;
        let int = match is_dash(int)? {
            true => None,
            false => known(int)?,
        };
        let same = int == ext || ext == Some(encoding::ASCII_8BIT);
        (ext, int.filter(|_| !same))
    } else if ext.is_nil() {
        pair(None, Internal::Default, false)
    } else {
        match convert::check_to_str(ext)? {
            Some(RubyValue::Str(s)) => {
                let spec = encoding_name(&s)?;
                parse_spec(&spec, &mut false)
            }
            _ => pair(Some(arg_encoding(ext)?), Internal::Default, false),
        }
    };
    let kept = now.opts.as_ref().is_some_and(|o| o.universal);
    let e = Encodings {
        ext: named.0,
        int: named.1,
        opts: conversion(opts, kept)?,
    };
    // `newline: :lf` changes nothing, so nothing above remembers it.
    if binary && opts.and_then(|h| named_option(h, "newline")).is_some() {
        return Err(arg_error!("newline decorator with binary mode"));
    }
    validate(readable, binary, &e)?;
    Ok(e)
}
