//! `String` (CRuby string.c). This file has the class's rows and the smaller
//! bodies; the rest is split by what it does: `search.rs`, `edit.rs`,
//! `split.rs`, `lines.rs`, `charset.rs` (tr, delete, strip), `bits.rs`,
//! `subst.rs` (sub and gsub) and `encode.rs`.
//!
//! A string is bytes in an encoding, and the methods work on those bytes.
//! Going through decoded text would lose broken bytes and other encodings.

mod bits;
mod charset;
mod edit;
pub(crate) mod encode;
mod lines;
mod number;
mod scrub;
mod search;
mod split;
mod subst;
mod succ;
mod unicode;

use crate::builtins::{
    arg_error, arg_int, arg_str, block_or_enum, convert, index_error, inherited_row, pack,
    range_error, recv_str, regexp_error, type_error,
};
use crate::{RubyValue, Signal, StrBuf};
use zeo_macros::ruby_class;

use bits::*;
use charset::*;
use edit::*;
use encode::*;
use lines::*;
use number::*;
use scrub::*;
use search::*;
use split::*;
use subst::*;
use unicode::*;
pub(crate) use succ::{succ, upto_each};

pub(crate) use encode::reencode_strs;
pub use encode::str_value_in_enc;
pub(crate) use lines::split_lines;
pub(crate) use subst::match_haystack;

/// The largest string this runtime will attempt to allocate (1 GiB).
///
/// A request past this is answered with `ArgumentError: string size too big`
/// rather than being passed to the allocator, where an over-large request
/// ABORTS the process instead of raising something a program can rescue.
/// CRuby has no equivalent flat cap -- it guards only the length
/// multiplication and lets the allocator raise `NoMemoryError` -- so this is a
/// deliberate divergence toward a deterministic, catchable failure. See the
/// `String#*` guard for the full rationale.
const MAX_STRING_SIZE: usize = 1 << 30;

fn str_value(s: String) -> RubyValue {
    RubyValue::Str(crate::string_new(s))
}

/// Each character as its own String, in the receiver's encoding.
///
/// Goes through `char_ranges` rather than `chars()`, which decodes through
/// `to_utf8_lossy` and so hands back UTF-8 characters -- `"caf\xE9"` in
/// ISO-8859-1 yielded a UTF-8 `é` of two bytes instead of the one byte the
/// receiver holds. Slicing the raw bytes keeps every character exactly as it
/// is stored, including one that does not decode.
fn char_values(s: &crate::collections::RStr) -> Vec<RubyValue> {
    let buf = s.lock();
    let bytes = buf.bytes();
    let enc = buf.encoding();
    buf.char_ranges()
        .into_iter()
        .map(|r| RubyValue::Str(crate::string_from_bytes(bytes[r].to_vec(), enc)))
        .collect()
}

/// CRuby's `rb_str_modify` guard: a frozen receiver can't be mutated in place.
/// Shared by every mutator, so a `frozen_string_literal` literal raises
/// on every one.
fn guard_str_frozen(recv: &RubyValue) -> Result<(), Signal> {
    if recv_str!(recv).is_frozen() {
        return Err(crate::dispatch::raise_error_details(
            "FrozenError",
            format!("can't modify frozen String: {}", recv.inspect_string()),
            &[("receiver", recv.clone())],
        ));
    }
    Ok(())
}

/// What a method that copies answers: the changed string, or a plain copy when
/// nothing changed.
fn changed_or_copy(s: &crate::collections::RStr, changed: Option<StrBuf>) -> RubyValue {
    new_str(changed.unwrap_or_else(|| s.lock().clone()))
}

/// The shared body of the `!` methods that answer nil when nothing changed.
/// A frozen string is refused before anything else, changed or not.
fn change(
    recv: &RubyValue,
    f: impl FnOnce(&crate::collections::RStr) -> Result<Option<StrBuf>, Signal>,
) -> Result<RubyValue, Signal> {
    guard_str_frozen(recv)?;
    let s = recv_str!(recv);
    let Some(changed) = f(s)? else {
        return Ok(RubyValue::Nil);
    };
    // The arguments' conversions may have frozen it meanwhile.
    guard_str_frozen(recv)?;
    *s.lock() = changed;
    Ok(recv.clone())
}

/// [`change`] for the methods that look at an empty string no further, so that
/// not even a frozen one is refused.
fn change_unless_empty(
    recv: &RubyValue,
    f: impl FnOnce(&crate::collections::RStr) -> Result<Option<StrBuf>, Signal>,
) -> Result<RubyValue, Signal> {
    let s = recv_str!(recv);
    let empty = s.lock().is_empty();
    if empty {
        f(s)?;
        return Ok(RubyValue::Nil);
    }
    change(recv, f)
}

/// [`change`] for the methods that only take something off an end.
fn cut(
    recv: &RubyValue,
    f: impl FnOnce(&crate::collections::RStr) -> Result<Option<std::ops::Range<usize>>, Signal>,
) -> Result<RubyValue, Signal> {
    guard_str_frozen(recv)?;
    let s = recv_str!(recv);
    let Some(left) = f(s)? else {
        return Ok(RubyValue::Nil);
    };
    guard_str_frozen(recv)?;
    s.lock().keep(left);
    Ok(recv.clone())
}

/// The bang form of a method that is dispatched to for its result.
fn change_via(
    recv: &RubyValue,
    base: &str,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<Option<StrBuf>, Signal> {
    let made = crate::dispatch::send_value(recv, crate::Symbol::intern(base), args, block)?;
    let made = convert::to_rstr(&made)?.lock().clone();
    let same = {
        let before = recv_str!(recv).lock();
        before.bytes() == made.bytes() && before.encoding() == made.encoding()
    };
    Ok((!same).then_some(made))
}

/// `tr` in its two forms: a source and a replacement, or a Hash of pairs.
fn translated(
    s: &crate::collections::RStr,
    source: &RubyValue,
    replacement: Option<&RubyValue>,
    squeeze: bool,
) -> Result<Option<StrBuf>, Signal> {
    match replacement {
        Some(replacement) => tr(s, source, replacement, squeeze),
        None => tr_pairs(s, source),
    }
}

/// Every codepoint. A single-byte encoding has one for any byte, even one it
/// has no character for.
fn codepoints(s: &crate::collections::RStr) -> Result<Vec<i64>, Signal> {
    let buf = s.lock();
    let (bytes, enc) = (buf.bytes(), buf.encoding());
    if buf.byte_per_char() {
        return Ok(bytes.iter().map(|b| i64::from(*b)).collect());
    }
    let mut codes = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let (code, n) = code_at(enc, &bytes[at..])?;
        codes.push(i64::from(code));
        at += n;
    }
    Ok(codes)
}

/// `String#crypt` (CRuby `rb_str_crypt`): validates the receiver and salt,
/// then calls the host `crypt(3)`. The libc buffer is process-static, so the
/// call is serialized under a mutex.
fn crypt_impl(recv: &RubyValue, salt_arg: &RubyValue) -> Result<RubyValue, Signal> {
    use std::ffi::{CStr, CString};
    static CRYPT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    let key = recv_str!(recv).lock().bytes().to_vec();
    if key.contains(&0) {
        return Err(arg_error!("string contains null byte"));
    }
    let salt = &convert::to_rstr(salt_arg)?;
    let salt = salt.lock().bytes().to_vec();
    if salt.len() < 2 || salt[0] == 0 || salt[1] == 0 {
        return Err(arg_error!("salt too short (need >=2 bytes)"));
    }
    // `crypt` reads both arguments as C strings; the key has no NUL and the
    // salt is truncated at its first NUL (its leading two bytes are non-zero).
    let key_c = CString::new(key).expect("key has no interior NUL");
    let salt_trunc: Vec<u8> = salt.into_iter().take_while(|&b| b != 0).collect();
    let salt_c = CString::new(salt_trunc).expect("salt truncated at first NUL");

    // `crypt(3)` is an XSI extension the `libc` crate doesn't declare on every
    // target, so bind it directly. macOS resolves it from libSystem; glibc
    // ships it in the separate libcrypt.
    #[cfg_attr(target_os = "linux", link(name = "crypt"))]
    unsafe extern "C" {
        fn crypt(key: *const libc::c_char, salt: *const libc::c_char) -> *mut libc::c_char;
    }
    let _guard = CRYPT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let res = unsafe { crypt(key_c.as_ptr(), salt_c.as_ptr()) };
    if res.is_null() {
        return Err(crate::builtins::system_call_error!("crypt failed"));
    }
    let bytes = unsafe { CStr::from_ptr(res) }.to_bytes().to_vec();
    Ok(RubyValue::Str(crate::string_from_bytes(
        bytes,
        crate::encoding::ASCII_8BIT,
    )))
}

ruby_class! {
    String = zeo_abi::STRING_CLASS < zeo_abi::OBJECT_CLASS;
    receiver rstr = crate::RubyValue::Str;
    include zeo_abi::COMPARABLE_CLASS;

    // `String.try_convert(obj)`: `obj` if it's already a String, its `to_str`
    // if it defines one (which must yield a String), else nil. That IS the
    // `to_str` check-conversion protocol, so it delegates rather than
    // re-deriving it -- a present-but-lying `to_str` still raises TypeError.
    // The identity-preserving door: `try_convert` answers the object it was
    // handed, so a `class Name < String` survives as a `Name`.
    def self."try_convert" (_recv, arg) {
        Ok(convert::try_convert_value(arg, "String", "to_str")?.unwrap_or(RubyValue::Nil))
    }

    // `String.new` / `String.new(str)` / `String.new(str, encoding:, capacity:)`.
    // A no-arg new is an empty ASCII-8BIT string (CRuby's default for a
    // fresh buffer); a source string is copied, keeping its own encoding
    // unless `encoding:` overrides it. `capacity:` only hints allocation, so
    // it is accepted and ignored.
    def self."new" allocs (_recv, source?, **opts) {
        let enc_override = kw_encoding(opts)?;
        let (bytes, enc) = match source {
            None => (Vec::new(), crate::encoding::ASCII_8BIT),
            Some(v) => {
                let s = convert::to_rstr(v)?;
                let s = s.lock();
                (s.bytes().to_vec(), s.encoding())
            }
        };
        Ok(RubyValue::Str(crate::string_from_bytes(bytes, enc_override.unwrap_or(enc))))
    }

    def "length" | "size" (recv) {
        Ok(RubyValue::Int(crate::string_len(rstr)))
    }
    def "empty?" (recv) {
        Ok(RubyValue::Bool(crate::string_len(rstr) == 0))
    }
    // Byte-level accessors, honoring the string's real encoding (`bytes`
    // yields the raw bytes; `bytesize` counts them, distinct from the
    // char-counting `length`).
    def "bytesize" (recv) {
        Ok(RubyValue::Int(rstr.lock().bytesize() as i64))
    }
    // `String#-@` / `#dedup`: an already-frozen receiver is returned as-is
    // (CRuby #2630); otherwise the content is interned to its immortal
    // frozen twin, so two dedups of equal content are the same object.
    def "-@" | "dedup" (recv) {
        let s = rstr;
        if s.is_frozen() {
            return Ok(recv.clone());
        }
        let (bytes, enc) = {
            let buf = s.lock();
            (buf.bytes().to_vec(), buf.encoding())
        };
        Ok(RubyValue::Str(crate::intern_frozen(
            crate::encoding::StrBuf::from_bytes(bytes, enc),
        )))
    }
    def "bytes" (recv, &block) {
        let bytes: Vec<i64> = rstr.lock().bytes().iter().map(|b| *b as i64).collect();
        // With a block, `bytes` behaves like `each_byte`: yield each, return self.
        if let Some(RubyValue::Proc(p)) = &block {
            for b in bytes {
                p.call(&[RubyValue::Int(b)])?;
            }
            return Ok(recv.clone());
        }
        Ok(RubyValue::Array(crate::array_new(
            bytes.into_iter().map(RubyValue::Int).collect(),
        )))
    }
    def "each_byte" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        let bytes: Vec<u8> = rstr.lock().bytes().to_vec();
        for b in bytes {
            p.call(&[RubyValue::Int(b as i64)])?;
        }
        Ok(recv.clone())
    }
    def "getbyte" (recv, arg) {
        let i = arg_int!(arg);
        let s = rstr.lock();
        let idx = if i < 0 { i + s.bytesize() as i64 } else { i };
        Ok(if idx >= 0 && (idx as usize) < s.bytesize() {
            RubyValue::Int(s.getbyte(idx as usize).unwrap() as i64)
        } else {
            RubyValue::Nil
        })
    }
    def "setbyte" (recv, arg1, arg2) {
        let (i, b) = (arg_int!(arg1), arg_int!(arg2));
        let s = rstr;
        // ONE lock on the good path. The error paths drop the guard first:
        // the frozen raise renders the receiver with `inspect`, which locks
        // this same (non-reentrant) string.
        let mut g = s.lock();
        let len = g.bytesize() as i64;
        let idx = if i < 0 { i + len } else { i };
        if idx < 0 || idx >= len {
            drop(g);
            return Err(index_error!("index {i} out of string"));
        }
        // AFTER the index conversion and range check -- CRuby's
        // `rb_str_setbyte` order (a frozen receiver still reports
        // TypeError/IndexError for bad arguments first, oracle-verified).
        if s.is_frozen() {
            drop(g);
            guard_str_frozen(recv)?;
            unreachable!("a frozen receiver raises above");
        }
        g.setbyte(idx as usize, (b & 0xff) as u8);
        Ok((*arg2).clone())
    }
    def "byteslice" cfunc (recv, index, len?) { byteslice(rstr, index, len) }
    def "byteindex" cfunc (recv, pattern, start?) {
        index(rstr, pattern, start, Seek { bytes: true, backward: false })
    }
    def "byterindex" cfunc (recv, pattern, start?) {
        index(rstr, pattern, start, Seek { bytes: true, backward: true })
    }
    // --- Encoding surface -------------------------------------------------
    def "encoding" (recv) {
        Ok(crate::builtins::encoding::encoding_value(rstr.lock().encoding()))
    }
    // `force_encoding` re-TAGS the bytes without touching them; `b` COPIES
    // them under ASCII-8BIT. Both return a value the caller can chain.
    def "force_encoding" (recv, arg) {
        // Before the argument is even read: CRuby refuses a frozen receiver
        // even when the new encoding EQUALS the current one, so the guard
        // cannot sit behind a comparison.
        guard_str_frozen(recv)?;
        let id = crate::builtins::encoding::arg_encoding(arg)?;
        rstr.lock().set_encoding(id);
        Ok(recv.clone())
    }
    def "b" (recv) {
        let bytes = rstr.lock().bytes().to_vec();
        Ok(RubyValue::Str(crate::string_from_bytes(bytes, crate::encoding::ASCII_8BIT)))
    }
    // `append_as_bytes(*args)`: appends each argument's raw bytes to the
    // receiver in place -- an Integer contributes its low byte (`n & 0xFF`), a
    // String its bytes verbatim -- keeping the receiver's encoding. Answers
    // self.
    def "append_as_bytes"(recv, *args, &_block) {
        let handle = rstr;
        if handle.is_frozen() {
            return Err(crate::dispatch::raise_error_details(
                "FrozenError",
                format!("can't modify frozen String: {}", recv.inspect_string()),
                &[("receiver", recv.clone())],
            ));
        }
        let mut extra: Vec<u8> = Vec::new();
        for a in args {
            match a {
                RubyValue::Int(i) => extra.push((*i & 0xFF) as u8),
                RubyValue::BigInt(b) => {
                    use num_traits::ToPrimitive;
                    extra.push((&**b & num_bigint::BigInt::from(0xFF)).to_u8().unwrap_or(0));
                }
                RubyValue::Str(s) => extra.extend_from_slice(s.lock().bytes()),
                // A String SUBCLASS instance is a String here -- ruby checks
                // the class, not the exact type. `OpenSSL::Buffering::Buffer`
                // is the caller that found this.
                other
                    if crate::builtins::value_subclass::value_root_of(other.class_id())
                        == Some(zeo_abi::STRING_CLASS) =>
                {
                    extra.extend_from_slice(
                        crate::builtins::convert::to_rstr(other)?.lock().bytes(),
                    );
                }
                other => {
                    return Err(type_error!("wrong argument type {} (expected String or Integer)",
                            crate::builtins::check_type_name(other)))
                }
            }
        }
        let mut lock = handle.lock();
        let enc = lock.encoding();
        let mut bytes = lock.bytes().to_vec();
        bytes.extend_from_slice(&extra);
        lock.replace_bytes(bytes, enc);
        Ok(recv.clone())
    }
    // `crypt(salt)`: the platform `crypt(3)` one-way hash (DES/MD5/... per the
    // salt), delegated to libc so the output matches the host Ruby exactly.
    // The result is ASCII-8BIT.
    def "crypt" (recv, arg) {
        crate::builtins::warning::warn_removed_in(
            "String#crypt",
            "4.2",
            "the string-crypt gem",
        );
        crypt_impl(recv, arg)
    }
    def "ascii_only?" (recv) {
        Ok(RubyValue::Bool(rstr.lock().ascii_only()))
    }
    def "valid_encoding?" (recv) {
        Ok(RubyValue::Bool(rstr.lock().valid_encoding()))
    }
    def "encode"(recv, *args, &_block) {
        encode_impl(recv, args, false)
    }
    def "encode!"(recv, *args, &_block) {
        encode_impl(recv, args, true)
    }
    ruby def "unpack"(recv, fmt, offset:?, &block) {
        let fmt = crate::builtins::arg_str!(fmt);
        let mode = match block {
            Some(RubyValue::Proc(p)) => pack::Mode::Block(p),
            _ => pack::Mode::Array,
        };
        pack::unpack(recv, rstr, &fmt, offset.as_ref(), mode)
    }
    ruby def "unpack1"(recv, fmt, offset:?) {
        let fmt = crate::builtins::arg_str!(fmt);
        pack::unpack(recv, rstr, &fmt, offset.as_ref(), pack::Mode::First)
    }
    def "scrub"(recv, arg?, &block) {
        Ok(new_str(scrub(rstr, arg, block)?.unwrap_or_else(|| rstr.lock().clone())))
    }
    // `scrub!` scrubs in place and ALWAYS answers the receiver (unlike the
    // other bang mutators, which answer nil when nothing changed).
    def "scrub!"(recv, arg?, &block) {
        guard_str_frozen(recv)?;
        if let Some(sound) = scrub(rstr, arg, block)? {
            guard_str_frozen(recv)?;
            *rstr.lock() = sound;
        }
        Ok(recv.clone())
    }
    def "include?" (recv, other) {
        let other = str_arg(other)?;
        let at = with_both(rstr, &other, |buf, sub| find(buf, sub, 0))?;
        Ok(RubyValue::Bool(at.is_some()))
    }
    def "+" (recv, other) {
        let other = arg_str!(other);
        // BYTE concatenation under the encoding-compatibility rule
        // (`compat_concat_enc`) -- never through the lossy display text,
        // which promoted a BINARY `0xB5` to UTF-8 `0xC2 0xB5` (the bug that
        // corrupted digest/pack bytes and every `chr`-built binary string).
        //
        // Clone the receiver's buffer out and RELEASE its guard before
        // locking `other`. `s + s` hands the same `Arc<Mutex<..>>` in twice,
        // and parking_lot's Mutex is not reentrant, so taking both guards at
        // once deadlocks the process -- a hang, with no output and no error.
        let mut joined = rstr.lock().clone();
        let compatible = joined.push_buf(&other.lock());
        if compatible.is_err() {
            return Err(concat_incompat(&joined, &other.lock()));
        }
        Ok(RubyValue::Str(crate::collections::string_wrap(joined)))
    }
    def "<<" (recv, other) { concat(recv, std::slice::from_ref(other)) }
    def "concat"(recv, *others) { concat(recv, others) }
    def "*" (recv, other) {
        let n = arg_int!(other);
        if n < 0 {
            return Err(arg_error!("negative argument"));
        }
        // RAW bytes, keeping the receiver's encoding -- `180.chr * 3` is
        // three 0xB4 bytes, not three UTF-8 promotions (oracle-verified).
        let (src, enc) = {
            let g = rstr.lock();
            (g.bytes().to_vec(), g.encoding())
        };
        // Guard the RESULT size before allocating. Without this, `"x" * (1 <<
        // 60)` hands the allocator a 2^60-byte request and the process ABORTS
        // -- an uncatchable failure, strictly worse than any exception.
        //
        // Divergence from CRuby, deliberate: `rb_str_times` (string.c:2591)
        // only guards the multiplication itself (`LONG_MAX/len <
        // RSTRING_LEN(str)` -> ArgumentError "argument too big"), which does
        // NOT trip for a 1-byte string times 2^60 -- so real Ruby reaches the
        // allocator here and raises NoMemoryError, a memory-dependent outcome.
        // The corpus pins the deterministic ArgumentError instead (its
        // expectation is checked in rather than oracle-generated, and its
        // header cites the segfault this replaced), so cap on total size.
        match src.len().checked_mul(n as usize) {
            Some(total) if total <= MAX_STRING_SIZE => Ok(RubyValue::Str(
                crate::collections::string_from_bytes(src.repeat(n as usize), enc),
            )),
            // The LENGTH MULTIPLICATION overflowed, which is the one case
            // CRuby also guards -- same wording, `rb_str_times`'s
            // "argument too big".
            None => Err(arg_error!("argument too big")),
            // It fits in a `usize` but not in zeo's cap. CRuby has no guard
            // here: it reaches the allocator and raises NoMemoryError, a
            // memory-dependent outcome. zeo raises a deterministic, rescuable
            // ArgumentError instead, and keeps its OWN wording so the two
            // cases stay tellable apart -- a documented divergence.
            Some(_) => Err(arg_error!("string size too big")),
        }
    }
    def "to_s" | "to_str" (recv) {
        Ok(recv.clone())
    }
    def "<=>" (recv, other) {
        if let RubyValue::Str(other) = other {
            return Ok(RubyValue::Int(str_byte_cmp(rstr, other)));
        }
        compare_other(recv, rstr, other)
    }
    // An object that has a `to_str` decides for itself; it is not converted.
    def "==" (recv, other) {
        if matches!(other, RubyValue::Object(_))
            && as_text(other).is_none()
            && crate::dispatch::responds_to_value(other, crate::Symbol::intern("to_str"), true)
        {
            return crate::builtins::basic_object::rb_equal(other, recv).map(RubyValue::Bool);
        }
        Ok(RubyValue::Bool(recv.rb_eq(other)))
    }
    def "eql?" (recv, other) {
        let text = matches!(other, RubyValue::Str(_)) || as_text(other).is_some();
        Ok(RubyValue::Bool(text && recv.rb_eq(other)))
    }
    // Casing is encoding-aware; see `enc::case`.
    def "upcase" cfunc (recv, *_opts) {
        cased(recv, __args, crate::encoding::CaseMode::Up)
    }
    def "downcase" cfunc (recv, *_opts) {
        cased(recv, __args, crate::encoding::CaseMode::Down)
    }
    def "capitalize" cfunc (recv, *_opts) {
        cased(recv, __args, crate::encoding::CaseMode::Cap)
    }
    def "swapcase" cfunc (recv, *_opts) {
        cased(recv, __args, crate::encoding::CaseMode::Swap)
    }
    // The three strips take character selectors since 4.1, as `delete` does.
    def "strip"(recv, *selectors) {
        Ok(changed_or_copy(rstr, strip(rstr, selectors, Ends { left: true, right: true })?))
    }
    def "lstrip"(recv, *selectors) {
        Ok(changed_or_copy(rstr, strip(rstr, selectors, Ends { left: true, right: false })?))
    }
    def "rstrip"(recv, *selectors) {
        Ok(changed_or_copy(rstr, strip(rstr, selectors, Ends { left: false, right: true })?))
    }
    def "strip!"(recv, *selectors) {
        change(recv, |s| strip(s, selectors, Ends { left: true, right: true }))
    }
    def "lstrip!"(recv, *selectors) {
        change(recv, |s| strip(s, selectors, Ends { left: true, right: false }))
    }
    def "rstrip!"(recv, *selectors) {
        change(recv, |s| strip(s, selectors, Ends { left: false, right: true }))
    }
    def "chars" (recv, &block) {
        let chars = char_values(rstr);
        // With a block, `chars` behaves like `each_char`: yield each, return self.
        if let Some(RubyValue::Proc(p)) = &block {
            for c in chars {
                p.call(&[c])?;
            }
            return Ok(recv.clone());
        }
        Ok(RubyValue::Array(crate::array_new(chars)))
    }
    // With a block, `lines` is `each_line`.
    def "lines"(recv, sep?, **opts, &block) {
        let chomp = chomp_flag(opts);
        if let Some(RubyValue::Proc(p)) = &block {
            each_line(recv, rstr, sep, chomp, &mut |line| p.call(&[line]).map(drop))?;
            return Ok(recv.clone());
        }
        let mut lines = Vec::new();
        each_line(recv, rstr, sep, chomp, &mut |line| {
            lines.push(line);
            Ok(())
        })?;
        Ok(RubyValue::Array(crate::array_new(lines)))
    }
    def "each_char" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        for c in char_values(rstr) {
            p.call(&[c])?;
        }
        Ok(recv.clone())
    }
    // `grapheme_clusters`: the string split into extended grapheme clusters
    // (UAX #29) -- a base char plus its combining marks, a regional-indicator
    // flag pair, or a ZWJ emoji sequence each count as one.
    def "grapheme_clusters" (recv, &block) {
        let clusters = grapheme_clusters(rstr);
        if let Some(RubyValue::Proc(p)) = &block {
            for cluster in clusters {
                p.call(&[cluster])?;
            }
            return Ok(recv.clone());
        }
        Ok(RubyValue::Array(crate::array_new(clusters)))
    }
    def "each_grapheme_cluster" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        for cluster in grapheme_clusters(rstr) {
            p.call(&[cluster])?;
        }
        Ok(recv.clone())
    }
    def "unicode_normalize"(recv, form?) { normalized(recv, form) }
    // The `!` twin normalizes IN PLACE and answers the receiver.
    def "unicode_normalize!"(recv, form?) {
        change(recv, |_| {
            let form = normalized(recv, form)?;
            Ok(as_text(&form).map(|form| form.lock().clone()))
        })?;
        Ok(recv.clone())
    }
    def "unicode_normalized?"(recv, form?) {
        Ok(RubyValue::Bool(recv.rb_eq(&normalized(recv, form)?)))
    }
    // `each_line` / `each_line(sep)`: a custom separator keeps its trailing
    // occurrence on each piece, exactly like the default `"\n"`.
    def "each_line"(recv, sep?, **opts, &block) {
        let p = block_or_enum!(recv, __args, block);
        each_line(recv, rstr, sep, chomp_flag(opts), &mut |line| p.call(&[line]).map(drop))?;
        Ok(recv.clone())
    }
    def "split"(recv, sep?, limit?, &block) { split(recv, rstr, sep, limit, block.as_ref()) }
    def "chomp"(recv, sep?) {
        let len = chomped_len(rstr, sep)?;
        Ok(new_str(rstr.lock().part(0..len)))
    }
    def "chomp!"(recv, sep?) {
        cut(recv, |s| {
            let len = chomped_len(s, sep)?;
            Ok((len < s.lock().bytesize()).then_some(0..len))
        })
    }
    def "chop" (recv) {
        let buf = rstr.lock();
        Ok(new_str(buf.part(0..chopped_len(&buf))))
    }
    def "chop!" (recv) {
        cut(recv, |s| {
            let buf = s.lock();
            Ok((!buf.is_empty()).then(|| 0..chopped_len(&buf)))
        })
    }
    def "reverse" (recv) {
        Ok(RubyValue::Str(crate::string_wrap(rstr.lock().reversed())))
    }
    // The transform `!` mutators: each reuses its non-bang sibling and writes
    // the result back (nil when unchanged). Grouped here so the whole family
    // stays one delegation path.
    def "upcase!"(recv, *args, &block) { change(recv, |_| change_via(recv, "upcase", args, block)) }
    def "downcase!"(recv, *args, &block) { change(recv, |_| change_via(recv, "downcase", args, block)) }
    def "capitalize!"(recv, *args, &block) { change(recv, |_| change_via(recv, "capitalize", args, block)) }
    def "swapcase!"(recv, *args, &block) { change(recv, |_| change_via(recv, "swapcase", args, block)) }
    def "reverse!" arity 0 (recv, *args, &block) {
        change(recv, |_| change_via(recv, "reverse", args, block))?;
        Ok(recv.clone())
    }
    def "sub!"(recv, *args, &block) { change(recv, |_| change_via(recv, "sub", args, block)) }
    def "gsub!"(recv, *args, &block) { change(recv, |_| change_via(recv, "gsub", args, block)) }
    def "succ!" arity 0 | "next!" arity 0 (recv, *args, &block) {
        change(recv, |_| change_via(recv, "succ", args, block))?;
        Ok(recv.clone())
    }
    // The low `bits` bits of the sum of the bytes, all of it for 0 or less.
    def "sum"(recv, bits?) {
        let bits = bits.map_or(Ok(16), convert::to_c_int)?;
        let total: i64 = rstr.lock().bytes().iter().map(|b| i64::from(*b)).sum();
        Ok(RubyValue::Int(match bits {
            1..64 => total & ((1 << bits) - 1),
            _ => total,
        }))
    }
    def "chr" (recv) { Ok(str_or_nil(rstr.lock().char_substr(0, 1))) }
    def "clear" (recv) {
        guard_str_frozen(recv)?;
        rstr.lock().keep(0..0);
        Ok(recv.clone())
    }
    // With a block, `codepoints` is `each_codepoint`.
    def "codepoints" (recv, &block) {
        let codes = codepoints(rstr)?;
        if let Some(RubyValue::Proc(p)) = &block {
            for code in codes {
                p.call(&[RubyValue::Int(code)])?;
            }
            return Ok(recv.clone());
        }
        Ok(RubyValue::Array(crate::array_new(codes.into_iter().map(RubyValue::Int).collect())))
    }
    def "each_codepoint" (recv, &block) {
        let p = block_or_enum!(recv, &[], block);
        for code in codepoints(rstr)? {
            p.call(&[RubyValue::Int(code)])?;
        }
        Ok(recv.clone())
    }
    def "partition" (recv, sep) { partition(rstr, sep, false) }
    def "rpartition" (recv, sep) { partition(rstr, sep, true) }
    def "delete_prefix" (recv, affix) {
        let left = after_prefix(rstr, affix)?;
        let buf = rstr.lock();
        Ok(new_str(left.map_or_else(|| buf.clone(), |left| buf.part(left))))
    }
    def "delete_prefix!" (recv, affix) { cut(recv, |s| after_prefix(s, affix)) }
    def "delete_suffix" (recv, affix) {
        let left = before_suffix(rstr, affix)?;
        let buf = rstr.lock();
        Ok(new_str(left.map_or_else(|| buf.clone(), |left| buf.part(left))))
    }
    def "delete_suffix!" (recv, affix) { cut(recv, |s| before_suffix(s, affix)) }
    // `+@`: an unfrozen receiver is returned as-is; a frozen one yields a
    // fresh mutable copy (the mirror of `-@`'s "freeze/dedup").
    def "+@" (recv) {
        let s = rstr;
        if !s.is_frozen() {
            return Ok(recv.clone());
        }
        let (bytes, enc) = {
            let buf = s.lock();
            (buf.bytes().to_vec(), buf.encoding())
        };
        Ok(RubyValue::Str(crate::string_from_bytes(bytes, enc)))
    }
    def "bytesplice" cfunc (recv, _target, _value, _a?, _b?, _c?) { bytesplice(recv, __args) }
    def "index" cfunc (recv, pattern, start?) {
        index(rstr, pattern, start, Seek { bytes: false, backward: false })
    }
    def "rindex" cfunc (recv, pattern, start?) {
        index(rstr, pattern, start, Seek { bytes: false, backward: true })
    }
    def "[]" | "slice" cfunc (recv, index, len?) { aref(rstr, index, len) }
    def "[]=" cfunc (recv, index, second, third?) { aset(recv, index, second, third) }
    // `casecmp` folds ASCII letters only and orders; `casecmp?` folds as
    // Unicode does and only compares. Both answer nil for what is no String
    // or cannot be compared.
    def "casecmp" (recv, other) {
        let Some(other) = str_arg_if_any(other)? else {
            return Ok(RubyValue::Nil);
        };
        Ok(with_both(rstr, &other, |a, b| match crate::encoding::compat_concat_enc(a, b) {
            _ if a.ascii_only() && b.ascii_only() => {
                RubyValue::Int(ascii_casecmp(a.bytes(), b.bytes()) as i64)
            }
            Some(enc) => RubyValue::Int(casecmp(a, b, enc) as i64),
            None => RubyValue::Nil,
        }))
    }
    def "casecmp?" (recv, other) {
        let Some(RubyValue::Str(other)) = convert::check_to_str(other)? else {
            return Ok(RubyValue::Nil);
        };
        let plain = with_both(rstr, &other, |a, b| {
            if a.ascii_only() && b.ascii_only() {
                return Some(Some(a.bytes().eq_ignore_ascii_case(b.bytes())));
            }
            crate::encoding::compat_concat_enc(a, b).map(|_| None)
        });
        match plain {
            None => return Ok(RubyValue::Nil),
            Some(Some(same)) => return Ok(RubyValue::Bool(same)),
            Some(None) => {}
        }
        let fold = [RubyValue::Symbol(crate::Symbol::intern("fold"))];
        let folded = |v| cased(v, &fold, crate::encoding::CaseMode::Down);
        Ok(RubyValue::Bool(folded(recv)?.rb_eq(&folded(&RubyValue::Str(other))?)))
    }
    def "oct" (recv) { with_ascii(rstr, |text| leading_int(text, Radix::Hinted(8))) }
    def "hex" (recv) { with_ascii(rstr, |text| leading_int(text, Radix::Exactly(16))) }
    def "slice!" cfunc (recv, index, len?) { slice_bang(recv, index, len) }
    // `sub`/`gsub`: String or Regexp pattern; String replacement or block.
    def "sub"(recv, *args, &block) {
        guard_valid(recv)?;
        sub_gsub(recv, args, block, false)
    }
    def "gsub"(recv, *args, &block) {
        guard_valid(recv)?;
        sub_gsub(recv, args, block, true)
    }
    def "start_with?"(recv, *prefixes) { Ok(RubyValue::Bool(start_with(rstr, prefixes)?)) }
    def "end_with?"(recv, *suffixes) { Ok(RubyValue::Bool(end_with(rstr, suffixes)?)) }
    // `tr(from, to)`, or since 4.1 `tr(pairs)`.
    def "tr" cfunc (recv, source, replacement?) {
        Ok(changed_or_copy(rstr, translated(rstr, source, replacement, false)?))
    }
    def "tr!" cfunc (recv, source, replacement?) {
        change_unless_empty(recv, |s| translated(s, source, replacement, false))
    }
    def "tr_s" (recv, source, replacement) {
        Ok(changed_or_copy(rstr, tr(rstr, source, replacement, true)?))
    }
    def "tr_s!" (recv, source, replacement) {
        change_unless_empty(recv, |s| tr(s, source, replacement, true))
    }
    def "delete"(recv, *selectors) { Ok(changed_or_copy(rstr, delete(rstr, selectors)?)) }
    def "delete!"(recv, *selectors) { change_unless_empty(recv, |s| delete(s, selectors)) }
    def "squeeze"(recv, *selectors) { Ok(changed_or_copy(rstr, squeeze(rstr, selectors)?)) }
    def "squeeze!"(recv, *selectors) { change(recv, |s| squeeze(s, selectors)) }
    def "count"(recv, *selectors) {
        // A call without arguments is refused from inside ruby's C function,
        // which its backtrace shows.
        let _frame = crate::frames::synthetic_c_frame("String#count");
        count(rstr, selectors).map(RubyValue::Int)
    }
    def "to_i"(recv, arg?) {
        let base = arg.map_or(Ok(10), convert::to_index)?;
        let radix = match base {
            0 => Radix::Hinted(10),
            2..=36 => Radix::Exactly(base as u32),
            _ => return Err(arg_error!("invalid radix {base}")),
        };
        with_ascii(rstr, |text| leading_int(text, radix))
    }
    def "to_f" (recv) { with_ascii(rstr, leading_float).map(RubyValue::Float) }
    // `to_r` -- the leading rational (`"3/4"`, `"1.5"`, `"12"`); junk with no
    // leading digits is `(0/1)`. Shares the parser with the `Rational` code.
    def "to_r" (recv) {
        let text = with_ascii(rstr, |text| String::from_utf8_lossy(text).into_owned())?;
        let (num, den) = crate::builtins::rational::parse_str_to_r(&text);
        crate::builtins::rational::rational_new(num, den)
    }
    def "to_c" (recv) {
        let text = with_ascii(rstr, |text| String::from_utf8_lossy(text).into_owned())?;
        crate::builtins::complex::parse_str_to_c(&text)
    }
    def "dump" (recv) {
        Ok(RubyValue::Str(dump_str(&rstr.lock())))
    }
    def "undump" (recv) {
        with_ascii(rstr, |_| ())?;
        undump_str(&rstr.lock())
    }
    def "to_sym" | "intern" (recv) {
        // A symbol carries its bytes, so ruby refuses to mint one it could
        // not spell back. The message names the encoding and echoes the
        // would-be symbol in `:"..."` form.
        // The lock is DROPPED before the message is built: `inspect_string`
        // takes it again, and these are not reentrant.
        let broken = {
            let s = rstr.lock();
            // Only the encodings built on ASCII are asked, and ASCII itself
            // is not.
            let enc = s.encoding();
            let asked = enc.ascii_compatible() && enc != crate::encoding::US_ASCII;
            let refused = asked && !s.valid_encoding();
            refused.then(|| s.encoding().name())
        };
        if let Some(enc) = broken {
            return Err(crate::dispatch::raise_error(
                "EncodingError",
                format!("invalid symbol in encoding {enc} :{}", recv.inspect_string()),
            ));
        }
        // By BYTES plus encoding, ruby's interning key -- `to_s` then
        // restores the original string exactly (see `Symbol::intern_bytes`).
        let (bytes, enc) = {
            let s = rstr.lock();
            (s.bytes().to_vec(), s.encoding())
        };
        Ok(RubyValue::Symbol(crate::Symbol::intern_bytes(&bytes, enc)))
    }
    def "succ" | "next" (recv) { Ok(new_str(succ(&rstr.lock()))) }
    // `upto(other[, exclusive])` -- yields successive `succ` values from self
    // through `other` (excluding `other` when `exclusive`); a blockless call
    // answers an Enumerator. Stops once a value grows past `other`.
    def "upto" cfunc (recv, max, exclusive?, &block) {
        let exclusive = exclusive.is_some_and(|v| v.truthy());
        let p = block_or_enum!(recv, __args, block);
        let limit = convert::to_rstr(max)?.lock().clone();
        let start = rstr.lock().clone();
        upto_each(&start, &limit, exclusive, &mut |s| p.call(&[new_str(s)]).map(|_| ()))?;
        Ok(recv.clone())
    }
    def "center" cfunc (recv, width, pad?) { justify(rstr, width, pad, Pad::Both) }
    def "ljust" cfunc (recv, width, pad?) { justify(rstr, width, pad, Pad::Right) }
    def "rjust" cfunc (recv, width, pad?) { justify(rstr, width, pad, Pad::Left) }
    def "insert" (recv, index, other) { insert(recv, index, other) }
    def "prepend"(recv, *others) { prepend(recv, others) }
    // ruby's `rb_str_replace`: the receiver takes the source's bytes AND
    // encoding. A utf8 detour here transcoded binary data (found by the
    // zlib gzip layer's read-into-buffer road).
    def "replace" (recv, arg) {
        guard_str_frozen(recv)?;
        let s = arg_str!(arg);
        let (bytes, enc) = {
            let g = s.lock();
            (g.bytes().to_vec(), g.encoding())
        };
        *rstr.lock() = crate::StrBuf::from_bytes(bytes, enc);
        Ok(recv.clone())
    }
    // ruby's `rb_str_init` as the private row: a source replaces bytes AND
    // encoding; `capacity:` alone reallocates (contents discarded --
    // oracle-pinned to ""); `encoding:` alone just retags; bare re-init is
    // a no-op. Byte-faithful, unlike `replace`'s utf8 path.
    private def "initialize"(recv, source?, **opts) {
        guard_str_frozen(recv)?;
        let enc_override = kw_encoding(opts)?;
        let has_capacity = matches!(opts, Some(RubyValue::Hash(h))
            if !crate::collections::hash_get(h, &RubyValue::Symbol(crate::Symbol::intern("capacity"))).is_nil());
        if let Some(v) = source {
            let s = convert::to_rstr(v)?;
            let (bytes, enc) = {
                let g = s.lock();
                (g.bytes().to_vec(), g.encoding())
            };
            *rstr.lock() =
                crate::StrBuf::from_bytes(bytes, enc_override.unwrap_or(enc));
        } else if has_capacity {
            let enc = enc_override.unwrap_or_else(|| rstr.lock().encoding());
            *rstr.lock() = crate::StrBuf::from_bytes(Vec::new(), enc);
        } else if let Some(enc) = enc_override {
            rstr.lock().set_encoding(enc);
        }
        Ok(recv.clone())
    }
    private def "initialize_copy"(recv, other) {
        guard_str_frozen(recv)?;
        let s = convert::to_rstr(other)?;
        let copied = {
            let g = s.lock();
            crate::StrBuf::from_bytes(g.bytes().to_vec(), g.encoding())
        };
        *rstr.lock() = copied;
        Ok(recv.clone())
    }
    def "ord" (recv) {
        let buf = rstr.lock();
        if buf.is_empty() {
            return Err(arg_error!("empty string"));
        }
        code_at(buf.encoding(), buf.bytes()).map(|(code, _)| RubyValue::Int(i64::from(code)))
    }
    // `"%s..." % args` -- the shared sprintf engine (`builtins::format`).
    def "%" (recv, other) {
        let formatted = match convert::check_to_ary(other)? {
            Some(RubyValue::Array(a)) => {
                let args = a.lock().to_vec();
                crate::builtins::format::sprintf(rstr, &args, Some(&a))
            }
            _ => crate::builtins::format::sprintf(rstr, std::slice::from_ref(other), None),
        };
        formatted.map(RubyValue::Str)
    }
    def "=~" (recv, other) {
        let husk = crate::regexp::husk_payload(other);
        let other = husk.as_ref().unwrap_or(other);
        match other {
            RubyValue::Regexp(re) => {
                guard_valid(recv)?;
                let (text, enc) = {
                    let b = rstr.lock();
                    (b.to_utf8_lossy().into_owned(), b.encoding())
                };
                crate::regexp_search_index(re, &text, enc)
            }
            // Only a STRING operand is the TypeError. Ruby's `rb_str_match`
            // hands anything else back to the operand's own `=~`, so
            // `"s" =~ nil` is `nil.=~("s")` -> nil, and `"s" =~ 0` is a
            // NoMethodError -- `Object#=~` was removed in ruby 3.2, so an
            // Integer has none.
            RubyValue::Str(_) => Err(type_error!(
                "type mismatch: String given"
            )),
            other => crate::dispatch::send_value(
                other,
                crate::Symbol::intern("=~"),
                std::slice::from_ref(recv),
                None,
            ),
        }
    }
    // Both accept an optional start position (char offset, end-relative when
    // negative); a position outside the string means "no match" without even
    // running the engine.
    def "match" cfunc (recv, arg1, arg2?, &block) {
        guard_valid(recv)?;
        let re = to_regexp(arg1)?;
        let (text, enc) = {
            let s = rstr;
            let g = s.lock();
            (g.to_utf8_lossy().into_owned(), g.encoding())
        };
        let md = match match_haystack(&text, arg2)? {
            // The groups are slices of the receiver's own text, so they come
            // back in the receiver's encoding.
            Some(at) => crate::regexp::regexp_match_at(&re, &text, at, enc)?,
            None => RubyValue::Nil,
        };
        // The block form runs on a match, answering the block's value; a miss
        // answers nil without yielding (CRuby's rb_str_match_m).
        match (&block, &md) {
            (Some(blk), md) if !md.is_nil() => {
                crate::dispatch::send_value(blk, crate::Symbol::intern("call"), std::slice::from_ref(md), None)
            }
            _ => Ok(md),
        }
    }
    def "match?" cfunc (recv, arg1, arg2?) {
        guard_valid(recv)?;
        let re = to_regexp(arg1)?;
        let text = rstr.lock().to_utf8_lossy().into_owned();
        // `match?` sets no `$~`, so it asks the engine directly at the
        // offset rather than building a MatchData to throw away.
        Ok(RubyValue::Bool(match match_haystack(&text, arg2)? {
            Some(at) => crate::regexp::regexp_is_match_at(&re, &text, at, rstr.lock().encoding())?,
            None => false,
        }))
    }
    def "scan" (recv, arg, &block) {
        let husk = crate::regexp::husk_payload(arg);
        let arg = husk.as_ref().unwrap_or(arg);
        guard_valid(recv)?;
        let (text, enc) = {
            let s = rstr;
            let g = s.lock();
            (g.to_utf8_lossy().into_owned(), g.encoding())
        };
        // The matched substrings, in order. A Regexp defers to the engine; a
        // String pattern matches LITERALLY (its characters are never
        // metacharacters), non-overlapping and left to right -- and an empty
        // pattern matches at every character boundary, both ends included.
        let matches: Vec<RubyValue> = match arg {
            RubyValue::Regexp(re) => match crate::regexp_scan(re, &text, enc)? {
                RubyValue::Array(a) => a.lock().iter().cloned().collect(),
                _ => Vec::new(),
            },
            RubyValue::Str(pat) => {
                let pat = pat.lock().to_utf8_lossy().into_owned();
                let mut out = Vec::new();
                if pat.is_empty() {
                    for _ in 0..=text.chars().count() {
                        out.push(str_value(String::new()));
                    }
                } else {
                    let mut start = 0;
                    while let Some(pos) = text[start..].find(&pat) {
                        out.push(str_value(pat.clone()));
                        start += pos + pat.len();
                    }
                }
                out
            }
            other => {
                return Err(type_error!("wrong argument type {} (expected Regexp)",
                        crate::builtins::check_type_name(other)));
            }
        };
        // With a block, yield each match and return the receiver; without one,
        // return the array of matches (never an Enumerator -- CRuby's `scan`
        // has no block-less lazy form).
        // Every match is a slice of the receiver's own text, so it carries the
        // receiver's encoding; the engine works in decoded UTF-8.
        let matches: Vec<RubyValue> =
            matches.iter().map(|m| reencode_strs(m, enc)).collect();
        match (&block, arg) {
            // `$~` tracks the CURRENT match inside the block, as it does in
            // `sub`/`gsub`'s block form -- so the block form re-walks the
            // haystack rather than yielding the collected array.
            (Some(RubyValue::Proc(p)), RubyValue::Regexp(re)) => {
                crate::regexp::regexp_scan_block(re, &text, enc, p)?;
                Ok(recv.clone())
            }
            (Some(RubyValue::Proc(p)), _) => {
                for m in matches {
                    p.call(&[m])?;
                }
                Ok(recv.clone())
            }
            _ => Ok(RubyValue::Array(crate::array_new(matches))),
        }
    }

    // ---- bits, new in 4.1 -------------------------------------------------
    def "bit_get" cfunc (recv, target, length?, lsb_first:?) {
        bit_get(rstr, target, length, lsb_first_flag(lsb_first)?)
    }
    def "bit_set?" cfunc (recv, offset, lsb_first:?) {
        bit_set_p(rstr, offset, lsb_first_flag(lsb_first)?)
    }
    def "bit_set" cfunc (recv, target, length?, lsb_first:?) {
        bit_mutate(recv, target, length, lsb_first_flag(lsb_first)?, Mutation::Set)
    }
    def "bit_clear" cfunc (recv, target, length?, lsb_first:?) {
        bit_mutate(recv, target, length, lsb_first_flag(lsb_first)?, Mutation::Clear)
    }
    def "bit_flip" cfunc (recv, target, length?, lsb_first:?) {
        bit_mutate(recv, target, length, lsb_first_flag(lsb_first)?, Mutation::Flip)
    }
    def "bit_put" cfunc (recv, target, second, third?, lsb_first:?) {
        let (length, value) = match third {
            Some(value) => (Some(second), value),
            None => (None, second),
        };
        bit_put(recv, target, length, value, lsb_first_flag(lsb_first)?)
    }
    def "bit_count" cfunc (recv, target?, length?, lsb_first:?) {
        bit_count(rstr, target, length, lsb_first_flag(lsb_first)?)
    }
    def "bit_index" cfunc (recv, bit, target?, length?, lsb_first:?) {
        bit_index(rstr, bit, target, length, lsb_first_flag(lsb_first)?)
    }
    def "bitwise_and" (recv, other) { bitwise(rstr, other, |a, b| a & b) }
    def "bitwise_or" (recv, other) { bitwise(rstr, other, |a, b| a | b) }
    def "bitwise_xor" (recv, other) { bitwise(rstr, other, |a, b| a ^ b) }
    def "bitwise_and!" (recv, other) { bitwise_bang(recv, other, |a, b| a & b) }
    def "bitwise_or!" (recv, other) { bitwise_bang(recv, other, |a, b| a | b) }
    def "bitwise_xor!" (recv, other) { bitwise_bang(recv, other, |a, b| a ^ b) }
    def "bitwise_not" (recv) {
        let flipped = rstr.lock().bytes().iter().map(|b| !b).collect();
        Ok(RubyValue::Str(crate::string_from_bytes(flipped, crate::encoding::ASCII_8BIT)))
    }
    def "bitwise_not!" (recv) {
        guard_str_frozen(recv)?;
        for byte in rstr.lock().bytes_mut() {
            *byte = !*byte;
        }
        Ok(recv.clone())
    }

    // ---- rows ruby OWNS on this class while the body lives on an ancestor.
    // Each calls the very row it would otherwise have inherited, so `.owner`
    // and `instance_methods(false)` agree and there is still only one body.
    def "==="(recv, _other) { inherited_row!(kernel, "===", recv, __args, None) }
    def "dup"(recv) { inherited_row!(kernel, "dup", recv, __args, None) }
    def "freeze"(recv) { inherited_row!(kernel, "freeze", recv, __args, None) }
    def "hash"(recv) { inherited_row!(kernel, "hash", recv, __args, None) }
    def "inspect"(recv) { Ok(RubyValue::Str(crate::string_new(recv.structural_inspect()?))) }
}

/// The shared body of `upcase`/`downcase`/`capitalize`/`swapcase` and their
/// `!` twins: ruby's case-mapping OPTIONS, then the encoding-aware map.
fn cased(
    recv: &RubyValue,
    args: &[RubyValue],
    mode: crate::encoding::CaseMode,
) -> Result<RubyValue, Signal> {
    let opts =
        crate::encoding::check_case_options(args, matches!(mode, crate::encoding::CaseMode::Down))?;
    let RubyValue::Str(rstr) = recv else {
        unreachable!("a String row's receiver is a String")
    };
    let mapped = crate::encoding::cased(&rstr.lock(), mode, opts);
    mapped.map(new_str).map_err(|error| match error {
        crate::encoding::CaseError::Broken => arg_error!("input string invalid"),
        crate::encoding::CaseError::Dummy => crate::dispatch::raise_error(
            "Encoding::CompatibilityError",
            format!(
                "incompatible encoding with this operation: {}",
                rstr.lock().encoding().name()
            ),
        ),
    })
}

thread_local! {
    /// The objects a `<=>` here is asking to compare themselves.
    static ASKING: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `<=>` with what is no String outright: its `to_str` if it has one, or else
/// the opposite of its own answer about this string. It may ask the string
/// right back, and that has no answer.
fn compare_other(
    recv: &RubyValue,
    s: &crate::collections::RStr,
    other: &RubyValue,
) -> Result<RubyValue, Signal> {
    if let Some(RubyValue::Str(other)) = convert::check_to_str(other)? {
        return Ok(RubyValue::Int(str_byte_cmp(s, &other)));
    }
    let RubyValue::Object(object) = other else {
        return Ok(RubyValue::Nil);
    };
    let id = std::sync::Arc::as_ptr(object).cast::<()>() as usize;
    if ASKING.with_borrow(|asking| asking.contains(&id)) {
        return Ok(RubyValue::Nil);
    }
    ASKING.with_borrow_mut(|asking| asking.push(id));
    let answer = crate::dispatch::send_value(
        other,
        crate::symbol::wk::cmp(),
        std::slice::from_ref(recv),
        None,
    );
    ASKING.with_borrow_mut(Vec::pop);
    Ok(match crate::value::cmp_int(&answer?)? {
        Some(order) => RubyValue::Int(-order.signum()),
        None => RubyValue::Nil,
    })
}

/// `casecmp`: ASCII letters compare without their case and every other
/// character by its bytes.
fn casecmp(a: &StrBuf, b: &StrBuf, enc: crate::enc::EncodingId) -> std::cmp::Ordering {
    let folds_by_byte = !matches!(enc.kind(), crate::enc::EncKind::MultiByte(_));
    if enc.ascii_compatible() && (folds_by_byte || a.ascii_only() && b.ascii_only()) {
        return ascii_casecmp(a.bytes(), b.bytes());
    }
    let (mut a, mut b) = (a.bytes(), b.bytes());
    while !a.is_empty() && !b.is_empty() {
        let (x, y) = (enc.char_at(a).len, enc.char_at(b).len);
        let order = match (enc.ascii_at(a), enc.ascii_at(b)) {
            (Some((x, _)), Some((y, _))) => x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase()),
            _ => {
                let both = x.min(y);
                a[..both].cmp(&b[..both]).then(x.cmp(&y))
            }
        };
        if order.is_ne() {
            return order;
        }
        (a, b) = (&a[x..], &b[y..]);
    }
    a.len().cmp(&b.len())
}

pub(crate) fn ascii_casecmp(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    let fold = |c: u8| c.to_ascii_lowercase();
    for (x, y) in a.iter().zip(b) {
        let ord = fold(*x).cmp(&fold(*y));
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::str_value;

    fn imethod(name: &str) -> crate::builtins::BuiltinMethodFn {
        (crate::builtins::registered_table(zeo_abi::STRING_CLASS)
            .unwrap()
            .instance
            .as_ref()
            .unwrap()
            .lookup)(name)
        .unwrap()
    }

    fn show(r: Result<RubyValue, Signal>) -> String {
        r.unwrap().inspect_string()
    }

    #[test]
    fn oct_and_hex_honor_prefixes_and_stop_at_garbage() {
        assert_eq!(show(imethod("oct")(&str_value("777"), &[], None)), "511");
        assert_eq!(show(imethod("oct")(&str_value("0x1f"), &[], None)), "31"); // 0x prefix overrides base 8
        assert_eq!(show(imethod("hex")(&str_value("ff"), &[], None)), "255");
        assert_eq!(show(imethod("hex")(&str_value("0xff"), &[], None)), "255");
        assert_eq!(show(imethod("oct")(&str_value("12 z9"), &[], None)), "10"); // stops at 'z'
        assert_eq!(show(imethod("hex")(&str_value(""), &[], None)), "0");
    }

    #[test]
    fn casecmp_families() {
        assert_eq!(
            show(imethod("casecmp")(
                &str_value("Hello"),
                &[str_value("hello")],
                None
            )),
            "0"
        );
        assert_eq!(
            show(imethod("casecmp")(&str_value("A"), &[str_value("b")], None)),
            "-1"
        );
        assert_eq!(
            show(imethod("casecmp?")(
                &str_value("Hello"),
                &[str_value("HELLO")],
                None
            )),
            "true"
        );
        assert_eq!(
            show(imethod("casecmp?")(
                &str_value("a"),
                &[str_value("b")],
                None
            )),
            "false"
        );
    }

    #[test]
    fn slice_bang_removes_in_place_and_returns_the_slice() {
        let str = str_value("hello");
        assert_eq!(
            show(imethod("slice!")(
                &str,
                &[RubyValue::Int(1), RubyValue::Int(2)],
                None
            )),
            "\"el\""
        );
        assert_eq!(str.to_display_string(), "hlo");
        let str2 = str_value("hello");
        assert_eq!(
            show(imethod("slice!")(&str2, &[str_value("ll")], None)),
            "\"ll\""
        );
        assert_eq!(str2.to_display_string(), "heo");
    }

    #[test]
    fn split_empty_separator_yields_characters() {
        assert_eq!(
            show(imethod("split")(
                &str_value("hello"),
                &[str_value("")],
                None
            )),
            "[\"h\", \"e\", \"l\", \"l\", \"o\"]"
        );
        assert_eq!(
            show(imethod("split")(
                &str_value("hello"),
                &[str_value(""), RubyValue::Int(2)],
                None
            )),
            "[\"h\", \"ello\"]"
        );
    }

    #[test]
    fn index_with_regexp_and_group() {
        let re =
            RubyValue::Regexp(crate::regexp_new("(\\w+) (\\w+)", false, false, false).unwrap());
        assert_eq!(
            show(imethod("[]")(
                &str_value("hello world foo"),
                std::slice::from_ref(&re),
                None
            )),
            "\"hello world\""
        );
        assert_eq!(
            show(imethod("[]")(
                &str_value("hello world"),
                &[re, RubyValue::Int(2)],
                None
            )),
            "\"world\""
        );
    }

    #[test]
    fn case_and_strip_families_match_the_oracle() {
        assert_eq!(
            show(imethod("capitalize")(&str_value("hello world"), &[], None)),
            "\"Hello world\""
        );
        assert_eq!(
            show(imethod("swapcase")(&str_value("HeLLo"), &[], None)),
            "\"hEllO\""
        );
        assert_eq!(
            show(imethod("strip")(&str_value("  hi  "), &[], None)),
            "\"hi\""
        );
        assert_eq!(
            show(imethod("lstrip")(&str_value("  hi"), &[], None)),
            "\"hi\""
        );
    }

    #[test]
    fn split_covers_the_three_separator_shapes() {
        assert_eq!(
            show(imethod("split")(&str_value("a b  c"), &[], None)),
            "[\"a\", \"b\", \"c\"]"
        );
        assert_eq!(
            show(imethod("split")(
                &str_value("a,b,,c"),
                &[str_value(",")],
                None
            )),
            "[\"a\", \"b\", \"\", \"c\"]"
        );
        assert_eq!(
            show(imethod("split")(
                &str_value("hello"),
                &[str_value("l")],
                None
            )),
            "[\"he\", \"\", \"o\"]"
        );
    }

    #[test]
    fn tr_expands_ranges_and_repeats_the_last_target() {
        assert_eq!(
            show(imethod("tr")(
                &str_value("hello"),
                &[str_value("el"), str_value("ip")],
                None
            )),
            "\"hippo\""
        );
        assert_eq!(
            show(imethod("tr")(
                &str_value("hello"),
                &[str_value("a-y"), str_value("b-z")],
                None
            )),
            "\"ifmmp\""
        );
        assert_eq!(
            show(imethod("tr")(
                &str_value("a-b_c"),
                &[str_value("-_"), str_value(" ")],
                None
            )),
            "\"a b c\""
        );
    }

    #[test]
    fn tr_duplicate_from_char_uses_the_last_mapping() {
        // CRuby: a char repeated in `from` takes its LAST corresponding `to`.
        assert_eq!(
            show(imethod("tr")(
                &str_value("a___b"),
                &[str_value("___"), str_value(".+-")],
                None
            )),
            "\"a---b\""
        );
        assert_eq!(
            show(imethod("tr")(
                &str_value("abcaa"),
                &[str_value("aa"), str_value("xy")],
                None
            )),
            "\"ybcyy\""
        );
    }

    #[test]
    fn lenient_conversions_match_the_oracle() {
        assert!(matches!(
            imethod("to_i")(&str_value("42abc"), &[], None).unwrap(),
            RubyValue::Int(42)
        ));
        assert!(matches!(
            imethod("to_i")(&str_value("abc"), &[], None).unwrap(),
            RubyValue::Int(0)
        ));
        assert!(matches!(
            imethod("to_i")(&str_value("0x1A"), &[], None).unwrap(),
            RubyValue::Int(0)
        ));
        assert!(matches!(
            imethod("to_i")(&str_value("ff"), &[RubyValue::Int(16)], None).unwrap(),
            RubyValue::Int(255)
        ));
        assert!(
            matches!(imethod("to_f")(&str_value("42.5xyz"), &[], None).unwrap(), RubyValue::Float(f) if f == 42.5)
        );
    }

    #[test]
    fn indexing_forms_match_the_oracle() {
        assert_eq!(
            show(imethod("[]")(
                &str_value("hello"),
                &[RubyValue::Int(1)],
                None
            )),
            "\"e\""
        );
        assert_eq!(
            show(imethod("[]")(
                &str_value("hello"),
                &[RubyValue::Int(1), RubyValue::Int(3)],
                None
            )),
            "\"ell\""
        );
        let range = crate::builtins::range::range_value(
            Some(RubyValue::Int(1)),
            Some(RubyValue::Int(3)),
            false,
        );
        assert_eq!(
            show(imethod("[]")(&str_value("hello"), &[range], None)),
            "\"ell\""
        );
        assert_eq!(
            show(imethod("[]")(
                &str_value("hello"),
                &[RubyValue::Int(99)],
                None
            )),
            "nil"
        );
    }

    #[test]
    fn padding_and_charset_rows_match_the_oracle() {
        assert_eq!(
            show(imethod("center")(
                &str_value("hi"),
                &[RubyValue::Int(7), str_value("*")],
                None
            )),
            "\"**hi***\""
        );
        assert_eq!(
            show(imethod("ljust")(
                &str_value("hi"),
                &[RubyValue::Int(5), str_value(".")],
                None
            )),
            "\"hi...\""
        );
        assert_eq!(
            show(imethod("delete")(
                &str_value("hello"),
                &[str_value("l")],
                None
            )),
            "\"heo\""
        );
        assert_eq!(
            show(imethod("squeeze")(&str_value("aabbcc"), &[], None)),
            "\"abc\""
        );
        assert_eq!(
            show(imethod("squeeze")(
                &str_value("aabbcc"),
                &[str_value("a")],
                None
            )),
            "\"abbcc\""
        );
        assert_eq!(
            show(imethod("count")(
                &str_value("hello world"),
                &[str_value("lo")],
                None
            )),
            "5"
        );
    }

    #[test]
    fn mutating_rows_write_through_the_shared_payload() {
        let orig = str_value("orig");
        imethod("replace")(&orig, &[str_value("xyz")], None).unwrap();
        assert_eq!(orig.to_display_string(), "xyz");
        imethod("<<")(&orig, &[str_value("!")], None).unwrap();
        assert_eq!(orig.to_display_string(), "xyz!");
        imethod("prepend")(&orig, &[str_value("ab")], None).unwrap();
        assert_eq!(orig.to_display_string(), "abxyz!");
    }
}
