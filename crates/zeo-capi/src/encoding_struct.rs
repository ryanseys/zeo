//! `rb_encoding *`: a real `OnigEncodingType`, one per zeo encoding.
//!
//! `ruby/encoding.h` reads the struct INLINE. `rb_enc_name`,
//! `rb_enc_mbminlen`, `rb_enc_asciicompat`, `rb_enc_isspace` and a dozen
//! more are `static inline` functions over its fields and function pointers,
//! so an extension that never spells `enc->` still dereferences it. An opaque
//! token there is a SIGSEGV: `ERB::Escape.html_escape` and `Date#strftime`
//! both died at `rb_enc_str_asciicompat_p`.
//!
//! The text functions answer from the same decoder the `rb_enc_*` entries
//! use, so the two spellings of one question cannot disagree. The members
//! that serve only Onigmo's own compiler (case folding, property names, code
//! ranges) are never called from a Ruby header; they answer onig's "not
//! supported" (0) rather than being null.

use super::encoding::{codepoint_bytes, first_char_len, first_codepoint, precise_len, span};
use super::misc::Encoding;
use std::ffi::{CString, c_char, c_int, c_uint, c_void};
use std::sync::LazyLock;
use zeo_rt::encoding::{EncKind, EncodingId, MbFamily};

type Bytes = *const c_char;

/// `OnigEncodingTypeST`, field for field from `ruby/onigmo.h`.
#[repr(C)]
struct OnigEncoding {
    precise_mbc_enc_len: extern "C" fn(Bytes, Bytes, Encoding) -> c_int,
    name: *const c_char,
    max_enc_len: c_int,
    min_enc_len: c_int,
    is_mbc_newline: extern "C" fn(Bytes, Bytes, Encoding) -> c_int,
    mbc_to_code: extern "C" fn(Bytes, Bytes, Encoding) -> c_uint,
    code_to_mbclen: extern "C" fn(c_uint, Encoding) -> c_int,
    code_to_mbc: extern "C" fn(c_uint, *mut u8, Encoding) -> c_int,
    mbc_case_fold: extern "C" fn() -> c_int,
    apply_all_case_fold: extern "C" fn() -> c_int,
    get_case_fold_codes_by_str: extern "C" fn() -> c_int,
    property_name_to_ctype: extern "C" fn() -> c_int,
    is_code_ctype: extern "C" fn(c_uint, c_uint, Encoding) -> c_int,
    get_ctype_code_range: extern "C" fn() -> c_int,
    left_adjust_char_head: extern "C" fn(Bytes, Bytes, Bytes, Encoding) -> Bytes,
    is_allowed_reverse_match: extern "C" fn() -> c_int,
    case_map: extern "C" fn() -> c_int,
    ruby_encoding_index: c_int,
    flags: c_uint,
}

// SAFETY: written once, and every pointer in it is to static or leaked data.
unsafe impl Send for OnigEncoding {}
// SAFETY: as above.
unsafe impl Sync for OnigEncoding {}

static TABLE: LazyLock<Vec<OnigEncoding>> =
    LazyLock::new(|| zeo_rt::encoding::all().map(describe).collect());

/// The struct for `id`. Never null, and the same address every time, so two
/// `rb_encoding *` compare as MRI's do.
pub(super) fn token(id: EncodingId) -> Encoding {
    let row: *const OnigEncoding = &raw const TABLE[id.0 as usize];
    row.cast::<c_void>()
}

/// The encoding a struct stands for. NULL is not an encoding, and binary is
/// the answer that loses nothing; neither is a pointer from anywhere else.
pub(super) fn encoding_of(e: Encoding) -> EncodingId {
    let offset = (e as usize).wrapping_sub(TABLE.as_ptr() as usize);
    let index = offset / size_of::<OnigEncoding>();
    if index < TABLE.len() {
        EncodingId(index as u8)
    } else {
        zeo_rt::encoding::ASCII_8BIT
    }
}

const ONIGENC_FLAG_UNICODE: c_uint = 1;

fn describe(id: EncodingId) -> OnigEncoding {
    let (min_enc_len, max_enc_len) = widths(id);
    OnigEncoding {
        precise_mbc_enc_len,
        name: CString::new(id.name()).unwrap_or_default().into_raw(),
        max_enc_len,
        min_enc_len,
        is_mbc_newline,
        mbc_to_code,
        code_to_mbclen,
        code_to_mbc,
        mbc_case_fold: unsupported,
        apply_all_case_fold: unsupported,
        get_case_fold_codes_by_str: unsupported,
        property_name_to_ctype: unsupported,
        is_code_ctype,
        get_ctype_code_range: unsupported,
        left_adjust_char_head,
        is_allowed_reverse_match: unsupported,
        case_map: unsupported,
        ruby_encoding_index: c_int::from(id.0),
        flags: if is_unicode(id) {
            ONIGENC_FLAG_UNICODE
        } else {
            0
        },
    }
}

/// `(min_enc_len, max_enc_len)`. The minimum is what `rb_enc_asciicompat`
/// reads, beside the dummy bit.
fn widths(id: EncodingId) -> (c_int, c_int) {
    match id.kind() {
        EncKind::Utf8 => (1, 4),
        EncKind::Utf16 { .. } => (2, 4),
        EncKind::Utf32 { .. } => (4, 4),
        EncKind::MultiByte(MbFamily::EucJp) => (1, 3),
        EncKind::MultiByte(MbFamily::Gb18030) => (1, 4),
        EncKind::MultiByte(_) => (1, 2),
        // The BOM-carrying dummies replicate the wide encodings, and
        // `ascii_compatible` is false for exactly those and the stateful ones.
        EncKind::Binary if id.name() == "UTF-16" => (2, 4),
        EncKind::Binary if id.name() == "UTF-32" => (4, 4),
        EncKind::Ascii
        | EncKind::Latin1
        | EncKind::Binary
        | EncKind::SingleByte
        | EncKind::Registered => (1, 1),
    }
}

fn is_unicode(id: EncodingId) -> bool {
    id.name().starts_with("UTF-") || id.name().starts_with("UTF8-")
}

extern "C" fn unsupported() -> c_int {
    0
}

extern "C" fn precise_mbc_enc_len(p: Bytes, e: Bytes, enc: Encoding) -> c_int {
    // SAFETY: the header's contract -- `p..e` is the caller's readable run.
    precise_len(unsafe { span(p, e) }, encoding_of(enc))
}

extern "C" fn is_mbc_newline(p: Bytes, e: Bytes, enc: Encoding) -> c_int {
    // SAFETY: as above.
    let at = first_codepoint(unsafe { span(p, e) }, encoding_of(enc));
    c_int::from(at.is_some_and(|(code, _)| code == 0x0a))
}

extern "C" fn mbc_to_code(p: Bytes, e: Bytes, enc: Encoding) -> c_uint {
    // SAFETY: as above.
    first_codepoint(unsafe { span(p, e) }, encoding_of(enc)).map_or(0, |(code, _)| code)
}

/// `ONIGERR_INVALID_CODE_POINT_VALUE`.
const INVALID_CODE_POINT: c_int = -400;

extern "C" fn code_to_mbclen(code: c_uint, enc: Encoding) -> c_int {
    codepoint_bytes(code as c_int, encoding_of(enc))
        .map_or(INVALID_CODE_POINT, |bytes| bytes.len() as c_int)
}

extern "C" fn code_to_mbc(code: c_uint, buf: *mut u8, enc: Encoding) -> c_int {
    let Some(bytes) = codepoint_bytes(code as c_int, encoding_of(enc)) else {
        return INVALID_CODE_POINT;
    };
    // SAFETY: the header asks for room for `rb_enc_codelen(code)` bytes.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len()) };
    bytes.len() as c_int
}

extern "C" fn left_adjust_char_head(start: Bytes, s: Bytes, end: Bytes, enc: Encoding) -> Bytes {
    // SAFETY: `start <= s <= end` bracket one readable run.
    let (all, at) = unsafe { (span(start, end), s.offset_from(start)) };
    let (id, at) = (encoding_of(enc), at.max(0) as usize);
    let mut head = 0;
    while head < at {
        let next = head + first_char_len(&all[head..], id).unwrap_or(1);
        if next > at {
            break;
        }
        head = next;
    }
    // SAFETY: `head <= at`, so this stays inside the run.
    unsafe { start.add(head) }
}

unsafe extern "C" {
    /// Oniguruma's Unicode property tables, linked with zeo's regexp engine.
    /// Its `ONIGENC_CTYPE_*` numbering is the header's.
    fn onigenc_unicode_is_code_ctype(code: c_uint, ctype: c_uint) -> c_int;
}

const CTYPE_GRAPH: c_uint = 5;
const CTYPE_PRINT: c_uint = 7;
const CTYPE_WORD: c_uint = 12;

extern "C" fn is_code_ctype(code: c_uint, ctype: c_uint, enc: Encoding) -> c_int {
    // SAFETY: a table lookup over two integers.
    let unicode = |code| unsafe { onigenc_unicode_is_code_ctype(code, ctype) };
    let id = encoding_of(enc);
    if code < 0x80 || is_unicode(id) {
        return unicode(code);
    }
    match id.kind() {
        EncKind::Latin1 | EncKind::SingleByte => u8::try_from(code)
            .ok()
            .and_then(|b| {
                zeo_rt::encoding::StrBuf::from_bytes(vec![b], id)
                    .char_vec()
                    .first()
                    .copied()
            })
            .map_or(0, |c| unicode(c as c_uint)),
        // Onigmo's own answer for a multibyte character: it is a word.
        EncKind::MultiByte(_) => {
            c_int::from(matches!(ctype, CTYPE_GRAPH | CTYPE_PRINT | CTYPE_WORD))
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeo_rt::encoding::{ASCII_8BIT, UTF_8, all, find};

    fn row(id: EncodingId) -> &'static OnigEncoding {
        &TABLE[id.0 as usize]
    }

    #[test]
    fn every_encoding_round_trips_through_its_struct() {
        for id in all() {
            let e = token(id);
            assert!(!e.is_null() && encoding_of(e) == id, "{}", id.name());
            // SAFETY: a leaked NUL-terminated name.
            let name = unsafe { std::ffi::CStr::from_ptr(row(id).name) };
            assert_eq!(name.to_str(), Ok(id.name()));
        }
        assert_eq!(encoding_of(std::ptr::null()), ASCII_8BIT);
    }

    /// `rb_enc_asciicompat` is `min_enc_len == 1 && !dummy`.
    #[test]
    fn the_minimum_width_and_the_dummy_bit_answer_asciicompat() {
        for id in all().filter(|id| !id.is_dummy()) {
            assert_eq!(
                row(id).min_enc_len == 1,
                id.ascii_compatible(),
                "{}",
                id.name()
            );
        }
    }

    #[test]
    fn a_character_class_reads_the_encoding() {
        const ALPHA: c_uint = 1;
        const SPACE: c_uint = 9;
        let latin = token(find("ISO-8859-1").expect("registered"));
        for (code, ctype, enc, want) in [
            (0x41, ALPHA, token(UTF_8), true),
            (0x20, SPACE, token(UTF_8), true),
            (0x3042, ALPHA, token(UTF_8), true),
            (0x3000, SPACE, token(UTF_8), true),
            (0xe9, ALPHA, latin, true),
            (0xe9, ALPHA, token(ASCII_8BIT), false),
            (0x31, ALPHA, token(UTF_8), false),
        ] {
            assert_eq!(
                is_code_ctype(code, ctype, enc) != 0,
                want,
                "{code:#x} {ctype}"
            );
        }
    }

    #[test]
    fn a_pointer_inside_a_character_moves_to_its_head() {
        let s = "a\u{20ac}b".as_bytes().as_ptr().cast::<c_char>();
        for (at, want) in [(0, 0), (1, 1), (2, 1), (3, 1), (4, 4)] {
            // SAFETY: five bytes, and `at` is inside them.
            let head = unsafe { left_adjust_char_head(s, s.add(at), s.add(5), token(UTF_8)) };
            assert_eq!(unsafe { head.offset_from(s) }, want, "{at}");
        }
    }
}
