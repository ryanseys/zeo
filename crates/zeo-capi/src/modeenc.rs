//! `rb_io_extract_modeenc` and its two halves: what `open`'s mode and
//! keywords say about access flags and encodings.
//!
//! The reading itself is `zeo_rt`'s, which its own `StringIO` shares; what is
//! here is C's out-parameters. stringio takes back a filled
//! `struct rb_io_encoding`, not a Ruby object, so no Ruby method can stand in.

use super::convert::{to_value, value_of};
use super::encoding_struct::token;
use super::misc::Encoding;
use super::value::Value;
use std::ffi::c_int;
use zeo_rt::builtins::io::modeenc;
use zeo_rt::builtins::wrong_arg_type;
use zeo_rt::encoding::EncodingId;
use zeo_rt::{RHash, RubyValue, Signal};

/// `struct rb_io_encoding`, which the caller owns and this fills.
#[repr(C)]
pub struct IoEncoding {
    enc: Encoding,
    enc2: Encoding,
    ecflags: c_int,
    ecopts: Value,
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

fn pointer(id: Option<EncodingId>) -> Encoding {
    id.map_or(std::ptr::null(), token)
}

crate::cext_fn! {
    /// `rb_econv_prepare_options(opthash, &ecopts, ecflags)`.
    fn rb_econv_prepare_options(opthash: Value, ecopts: *mut Value, ecflags: c_int) -> c_int {
        // SAFETY: the caller's live `VALUE`.
        let (flags, kept) = match unsafe { options(opthash)? } {
            None => (ecflags, RubyValue::Nil),
            Some(h) => modeenc::econv_options(&h, ecflags)?,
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
        let Some(encs) = modeenc::encoding_option(&opts, &mut fmode)? else {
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
        // SAFETY: the caller's own slot, holding a live `VALUE`; a caller may
        // pass no `perm` slot, and one it passes is the same.
        let (mode, perm) = unsafe {
            let perm = vperm_p.as_ref().map_or(RubyValue::Nil, |p| value_of(*p));
            (value_of(vmode_p.read()), perm)
        };
        // SAFETY: the caller's live `VALUE`.
        let opts = unsafe { options(opthash)? };
        let opened = modeenc::open_mode(&mode, perm, opts.as_ref())?;
        let vmode = to_value(&opened.mode)?;
        let perm = to_value(&opened.perm)?;
        let ecopts = to_value(&opened.ecopts)?;
        // SAFETY: the caller's own out-parameters.
        unsafe {
            vmode_p.write(vmode);
            if let Some(slot) = vperm_p.as_mut() {
                *slot = perm;
            }
            oflags_p.write(opened.oflags);
            fmode_p.write(opened.fmode);
            convconfig_p.write(IoEncoding {
                enc: pointer(opened.encs.enc),
                enc2: pointer(opened.encs.enc2),
                ecflags: opened.ecflags,
                ecopts,
            });
        }
        Ok(())
    }
}
