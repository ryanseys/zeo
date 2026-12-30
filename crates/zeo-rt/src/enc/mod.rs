//! The multi-encoding string engine.
//!
//! A Ruby `String` is *bytes plus an interpretation*: the same three bytes
//! `[0xE2, 0x82, 0xAC]` are the single character `€` under UTF-8 but three
//! separate bytes under ASCII-8BIT. So a [`StrBuf`] stores the raw `bytes`
//! and an [`EncodingId`] naming how to read them -- exactly CRuby's own
//! `RString` + `rb_encoding` split.
//!
//! Everything an encoding needs to know lives in one [`EncodingSpec`] row of
//! the static [`ENCODINGS`] table; adding a new encoding (Windows-1252,
//! Shift_JIS, ...) is a new row, never a structural change.
//!
//! This module is a LEAF: it knows nothing of the runtime's value model or
//! exception machinery. Refusals come back as plain error values
//! ([`IncompatibleEncodings`], [`TranscodeError`]) and the runtime maps them
//! to the exact CRuby exception classes at its boundary.

mod case;
mod case_tables;
mod coderange;
mod ctype;
mod defaults;
mod inspect;
mod printable;

pub(crate) mod iso2022jp;
mod mb;
mod registry;
mod single_byte;
mod strbuf;
mod table;
mod transcode;
mod walk;
mod wide;

#[cfg(test)]
pub(crate) use case::CaseOptions;
pub(crate) use case::{CaseError, CaseMode, cased, check_case_options};
pub use coderange::CodeRange;
pub(crate) use ctype::Alnum;
pub use defaults::{
    default_external, default_internal, set_default_external, set_default_internal,
};
pub use inspect::inspect;
pub(crate) use inspect::quote_unprintable;
pub use mb::{MbCodepointError, MbFamily, mb_codepoint_bytes};
pub(crate) use printable::escapes as escapes_in_inspect;
pub use single_byte::SingleByteTable;
pub use strbuf::{IncompatibleEncodings, StrBuf, compat_concat_enc};
// Every encoding's id constant, straight from the generated registry -- one
// per `Encoding.list` row, whether or not this runtime maps its characters.
pub use registry::*;
pub use table::{ENCODINGS, EncKind, EncodingId, EncodingSpec, all, find};
pub use transcode::{
    NewlineMode, Stop, TranscodeDetail, TranscodeError, TranscodeFallback, TranscodeOptions,
    TranscodeRun, TranscodeState, XmlMode, converter_not_found, encode_scalar, self_describing_bom,
    transcode, transcode_run,
};
pub(crate) use walk::{char_iter, encode_codepoint};
pub(crate) mod mb_encode_delta;
pub(crate) use transcode::{Unit, decode, transcoder_name};

#[cfg(test)]
mod tests;
