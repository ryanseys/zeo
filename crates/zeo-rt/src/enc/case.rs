//! Case mapping: Unicode's own for the Unicode encodings, what an encoding
//! can show of it for the single-byte ones, and the ASCII letters alone for
//! the rest.

use crate::enc::case_tables::{self as tables, Run};
use crate::enc::{EncKind, StrBuf, wide};

#[derive(Clone, Copy)]
pub(crate) enum CaseMode {
    Up,
    Down,
    Swap,
    Cap,
}

/// The `:ascii` / `:turkic` / `:lithuanian` / `:fold` options ruby's
/// case-mapping rows take (CRuby's `check_case_options`).
///
/// `lithuanian` is accepted and carried but changes nothing here, exactly as
/// in CRuby: Onigmo's code implements the Turkish/Azeri rules and leave the
/// Lithuanian accent rules to the ordinary map, so `"i".upcase(:lithuanian)`
/// is `"I"`. It stays a field so the combination `(:turkic, :lithuanian)` is
/// still the one ruby accepts.
#[derive(Clone, Copy, Default)]
pub(crate) struct CaseOptions {
    pub ascii: bool,
    pub turkic: bool,
    pub lithuanian: bool,
    pub fold: bool,
}

/// Why a string cannot be mapped.
#[derive(Debug)]
pub(crate) enum CaseError {
    /// Its characters are not all sound.
    Broken,
    /// Its encoding is a dummy, whose characters nobody knows.
    Dummy,
}

const DOTTED_CAPITAL_I: char = '\u{130}';
const DOTLESS_SMALL_I: char = '\u{131}';

/// What one character becomes.
enum Cased {
    One(char),
    Many(&'static str),
}

use Cased::{Many, One};

/// `c` mapped through the run that holds it, if one does.
fn in_runs(runs: &[Run], c: char) -> Option<char> {
    let code = c as u32;
    // Nothing between the Latin, Greek and Georgian letters and the Lisu ones
    // has a case, and most text that is not in the first is in between.
    if (0x2e80..0xa640).contains(&code) {
        return None;
    }
    let run = &runs[..runs.partition_point(|run| run.first <= code)].last()?;
    (code <= run.last && (code - run.first).is_multiple_of(run.step))
        .then(|| char::from_u32(code.wrapping_add_signed(run.delta)))
        .flatten()
}

fn listed(table: &'static [(char, &'static str)], c: char) -> Option<Cased> {
    let at = table.binary_search_by_key(&c, |(k, _)| *k).ok()?;
    Some(Many(table[at].1))
}

fn upper(c: char) -> Option<Cased> {
    in_runs(tables::UP, c)
        .map(One)
        .or_else(|| listed(tables::UP_MORE, c))
}

fn lower(c: char) -> Option<Cased> {
    in_runs(tables::DOWN, c).map(One)
}

/// One character, ASCII or not, mapped under `opts` but for `:ascii`.
///
/// `:turkic` is about the dotted and the dotless I, the one place a language
/// changes the map: `i` pairs with `İ` there and `ı` with `I`.
fn map_char(c: char, mode: CaseMode, opts: CaseOptions) -> Cased {
    let (up, down) = (
        !matches!(mode, CaseMode::Down),
        matches!(mode, CaseMode::Down | CaseMode::Swap),
    );
    match c {
        'i' if up && opts.turkic => return One(DOTTED_CAPITAL_I),
        'I' if down && opts.turkic => return One(DOTLESS_SMALL_I),
        DOTTED_CAPITAL_I if down && opts.turkic => return One('i'),
        DOTTED_CAPITAL_I if down => return Many("i\u{307}"),
        _ if c.is_ascii() => return One(map_ascii(c as u8, mode) as char),
        _ => {}
    }
    let mapped = match mode {
        CaseMode::Up => upper(c),
        CaseMode::Down if opts.fold => listed(tables::FOLD, c).or_else(|| lower(c)),
        CaseMode::Down => lower(c),
        CaseMode::Swap => listed(tables::SWAP, c)
            .or_else(|| lower(c))
            .or_else(|| upper(c)),
        CaseMode::Cap => listed(tables::TITLE, c).or_else(|| upper(c)),
    };
    mapped.unwrap_or(One(c))
}

fn map_ascii(b: u8, mode: CaseMode) -> u8 {
    match mode {
        CaseMode::Up | CaseMode::Cap => b.to_ascii_uppercase(),
        CaseMode::Down => b.to_ascii_lowercase(),
        CaseMode::Swap if b.is_ascii_alphabetic() => b ^ 0x20,
        CaseMode::Swap => b,
    }
}

/// `capitalize` maps the characters after its first one down.
fn after_first(mode: CaseMode) -> CaseMode {
    match mode {
        CaseMode::Cap => CaseMode::Down,
        mode => mode,
    }
}

/// `buf` with each character mapped, and nothing else taken into account: as
/// in ruby, a sigma at the end of a word is lowercased like any other.
pub(crate) fn cased(buf: &StrBuf, mode: CaseMode, opts: CaseOptions) -> Result<StrBuf, CaseError> {
    let (bytes, enc) = (buf.bytes(), buf.encoding());
    if enc.is_dummy() {
        return Err(CaseError::Dummy);
    }
    let one_byte_each = enc.is_single_byte();
    let ascii_bytes = if opts.ascii {
        one_byte_each || enc == crate::enc::UTF_8
    } else {
        !opts.turkic && (buf.ascii_only() || enc == crate::enc::ASCII_8BIT)
    };
    // `swapcase(:ascii)` alone walks the characters of these encodings too.
    let walks = opts.ascii && matches!(mode, CaseMode::Swap);
    if (walks || !ascii_bytes && !one_byte_each) && !buf.valid_encoding() {
        return Err(CaseError::Broken);
    }
    let out = match enc.kind() {
        _ if ascii_bytes => by_ascii_byte(bytes, mode),
        EncKind::Utf8 => utf8(bytes, mode, opts),
        EncKind::Latin1 => {
            let encode = |c| u8::try_from(c as u32).ok();
            single_byte(bytes, mode, opts, &|b| Some(b as char), &encode)
        }
        EncKind::SingleByte if enc.single_byte_table().unicode_case => {
            let table = enc.single_byte_table();
            if enc == crate::enc::WINDOWS_1257 && opts.turkic {
                windows_1257_turkic(bytes, mode)
            } else {
                single_byte(bytes, mode, opts, &|b| table.decode(b), &|c| {
                    table.encode(c)
                })
            }
        }
        EncKind::Utf16 { .. } | EncKind::Utf32 { .. } => wide(enc.kind(), bytes, mode, opts),
        _ if one_byte_each => by_ascii_byte(bytes, mode),
        _ => multibyte(buf, mode),
    };
    Ok(StrBuf::from_bytes(out, enc))
}

fn by_ascii_byte(bytes: &[u8], mode: CaseMode) -> Vec<u8> {
    let mut out: Vec<u8> = match after_first(mode) {
        CaseMode::Up => bytes.to_ascii_uppercase(),
        CaseMode::Down => bytes.to_ascii_lowercase(),
        rest => bytes.iter().map(|b| map_ascii(*b, rest)).collect(),
    };
    if let (Some(first), Some(byte)) = (out.first_mut(), bytes.first()) {
        *first = map_ascii(*byte, mode);
    }
    out
}

/// Only the ASCII letters of a multibyte encoding map; the bytes of a longer
/// character can look like them.
fn multibyte(buf: &StrBuf, mode: CaseMode) -> Vec<u8> {
    let bytes = buf.bytes();
    let mut out = bytes.to_vec();
    let (mut at, mut mode) = (0, mode);
    while at < bytes.len() {
        if let Some((byte, _)) = buf.encoding().ascii_at(&bytes[at..]) {
            out[at] = map_ascii(byte, mode);
        }
        at += buf.encoding().char_at(&bytes[at..]).len;
        mode = after_first(mode);
    }
    out
}

fn utf8(bytes: &[u8], mode: CaseMode, opts: CaseOptions) -> Vec<u8> {
    let text = std::str::from_utf8(bytes).expect("a sound UTF-8 string");
    let mut out = String::with_capacity(bytes.len());
    let mut mode = mode;
    for c in text.chars() {
        match map_char(c, mode, opts) {
            One(c) => out.push(c),
            Many(s) => out.push_str(s),
        }
        mode = after_first(mode);
    }
    out.into_bytes()
}

fn wide(kind: EncKind, bytes: &[u8], mode: CaseMode, opts: CaseOptions) -> Vec<u8> {
    let layout = wide::wide_of(kind).expect("wide kind");
    let mut out = Vec::with_capacity(bytes.len());
    let (mut at, mut mode) = (0, mode);
    while at < bytes.len() {
        let unit = wide::wide_unit(layout, &bytes[at..]);
        let c = unit.scalar.expect("a sound wide string");
        let mut one = [0; 4];
        let text = if opts.ascii {
            let c = if c.is_ascii() {
                map_ascii(c as u8, mode) as char
            } else {
                c
            };
            c.encode_utf8(&mut one)
        } else {
            match map_char(c, mode, opts) {
                One(c) => c.encode_utf8(&mut one),
                Many(s) => s,
            }
        };
        for c in text.chars() {
            out.extend(wide::wide_encode_char(layout, c));
        }
        at += unit.len;
        mode = after_first(mode);
    }
    out
}

/// The encodings with a letter to each byte map as Unicode does, and a letter
/// whose other case they do not have stays as it is.
fn single_byte(
    bytes: &[u8],
    mode: CaseMode,
    opts: CaseOptions,
    decode: &dyn Fn(u8) -> Option<char>,
    encode: &dyn Fn(char) -> Option<u8>,
) -> Vec<u8> {
    // Where the encoding has no `İ`, a language that wants it is ignored.
    let turkic = opts.turkic && encode(DOTTED_CAPITAL_I).is_some();
    let opts = CaseOptions { turkic, ..opts };
    let mut out = Vec::with_capacity(bytes.len());
    let mut mode = mode;
    for &b in bytes {
        match decode(b).map(|c| map_char(c, mode, opts)) {
            None => out.push(b),
            // There is no combining dot to spell this one out with.
            Some(Many("i\u{307}")) => out.push(b'i'),
            Some(One(c)) => out.push(encode(c).unwrap_or(b)),
            Some(Many(s)) => match s.chars().map(encode).collect::<Option<Vec<u8>>>() {
                Some(mapped) => out.extend(mapped),
                None => out.push(b),
            },
        }
        mode = after_first(mode);
    }
    out
}

/// Windows-1257 has neither Turkish letter, but ruby maps to the bytes that
/// hold them elsewhere all the same, which are `©` and `¹` here.
fn windows_1257_turkic(bytes: &[u8], mode: CaseMode) -> Vec<u8> {
    let table = crate::enc::WINDOWS_1257.single_byte_table();
    let mut out = Vec::with_capacity(bytes.len());
    let mut mode = mode;
    for b in bytes {
        match (b, mode) {
            (b'i', CaseMode::Up | CaseMode::Cap | CaseMode::Swap) => out.push(0xa9),
            (b'I', CaseMode::Down | CaseMode::Swap) => out.push(0xb9),
            _ => out.extend(single_byte(
                std::slice::from_ref(b),
                mode,
                CaseOptions::default(),
                &|b| table.decode(b),
                &|c| table.encode(c),
            )),
        }
        mode = after_first(mode);
    }
    out
}

/// CRuby's `check_case_options`, term for term -- the acceptance set is not
/// derivable from the option names: `:turkic` and `:lithuanian` may be given
/// TOGETHER (in either order) and nothing else may be given twice, `:fold`
/// is downcase-only, and each refusal has its own message.
pub(crate) fn check_case_options(
    args: &[crate::RubyValue],
    down: bool,
) -> Result<CaseOptions, crate::Signal> {
    let mut opts = CaseOptions::default();
    if args.is_empty() {
        return Ok(opts);
    }
    if args.len() > 2 {
        return Err(crate::builtins::arg_error!("too many options"));
    }
    let name = |v: &crate::RubyValue| match v {
        crate::RubyValue::Symbol(s) => Some(s.name().to_string()),
        _ => None,
    };
    let first = name(&args[0]);
    match first.as_deref() {
        Some("turkic" | "lithuanian") => {
            opts.turkic = first.as_deref() == Some("turkic");
            opts.lithuanian = !opts.turkic;
            if let Some(second) = args.get(1) {
                match (name(second).as_deref(), opts.turkic) {
                    (Some("lithuanian"), true) => opts.lithuanian = true,
                    (Some("turkic"), false) => opts.turkic = true,
                    _ => return Err(crate::builtins::arg_error!("invalid second option")),
                }
            }
        }
        _ if args.len() > 1 => return Err(crate::builtins::arg_error!("too many options")),
        Some("ascii") => opts.ascii = true,
        Some("fold") if down => opts.fold = true,
        Some("fold") => {
            return Err(crate::builtins::arg_error!(
                "option :fold only allowed for downcasing"
            ));
        }
        _ => return Err(crate::builtins::arg_error!("invalid option")),
    }
    Ok(opts)
}
