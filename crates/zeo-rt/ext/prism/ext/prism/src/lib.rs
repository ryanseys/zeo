//! The native half of the vendored `prism` gem -- private class methods on
//! `Prism` itself, which is where CRuby's C extension puts its own.
//!
//! Upstream ships two backends over one C library: a C extension (CRuby) and
//! an FFI one (every other engine). Both reduce to the same thing -- a
//! handful of `pm_serialize_*` calls that write a serialized buffer, which
//! `Prism::Serialize` then decodes into the node tree in pure Ruby. That is
//! the whole native surface, so these rows are that surface and nothing
//! more. The node classes, visitors and deserializer are the gem's own Ruby,
//! compiled like any other vendored gem.
//!
//! The library is the SAME prism zeo's own front end parses with (the
//! `ruby-prism` crate's C half), so a program never carries two copies.
//! The options argument is the byte string the gem's `dump_options` packs,
//! passed through untouched -- keeping the option encoding in one place,
//! upstream's.

use std::ffi::{CStr, c_char, c_int};

use crate::{RubyValue, Signal};
use zeo_macros::ruby_module;

/// Raw bytes as a BINARY String -- what `Prism::Serialize` requires of the
/// buffer it reads (it asserts the encoding).
fn bin_str(bytes: Vec<u8>) -> RubyValue {
    RubyValue::Str(crate::string_from_bytes(bytes, crate::encoding::ASCII_8BIT))
}

/// prism's growable output buffer. prism allocates it and keeps its layout
/// private, so this holds the pointer and nothing more.
struct Buffer(std::ptr::NonNull<PmBuffer>);

/// `pm_buffer_t`, opaque in prism's public headers.
#[repr(C)]
struct PmBuffer {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    fn pm_buffer_new() -> *mut PmBuffer;
    fn pm_buffer_value(buffer: *const PmBuffer) -> *mut c_char;
    fn pm_buffer_length(buffer: *const PmBuffer) -> usize;
    fn pm_buffer_free(buffer: *mut PmBuffer);
    fn pm_version() -> *const c_char;
    fn pm_ast_version() -> u32;
    fn pm_options_version_supported_p(version: *const c_char, length: usize) -> bool;
    fn pm_serialize_parse(buffer: *mut PmBuffer, source: *const u8, size: usize, data: *const c_char);
    fn pm_serialize_lex(buffer: *mut PmBuffer, source: *const u8, size: usize, data: *const c_char);
    fn pm_serialize_parse_lex(buffer: *mut PmBuffer, source: *const u8, size: usize, data: *const c_char);
    fn pm_serialize_parse_comments(
        buffer: *mut PmBuffer,
        source: *const u8,
        size: usize,
        data: *const c_char,
    );
    fn pm_serialize_parse_success_p(source: *const u8, size: usize, data: *const c_char) -> bool;
    fn pm_serialize_parse_errors_format(
        buffer: *mut PmBuffer,
        source: *const u8,
        size: usize,
        data: *const c_char,
        format_type: c_int,
    ) -> i8;
    fn pm_string_query_local(
        source: *const u8,
        length: usize,
        encoding_name: *const c_char,
        encoding_length: usize,
        version: *const c_char,
        version_length: usize,
    ) -> c_int;
    fn pm_string_query_constant(
        source: *const u8,
        length: usize,
        encoding_name: *const c_char,
        encoding_length: usize,
        version: *const c_char,
        version_length: usize,
    ) -> c_int;
    fn pm_string_query_method_name(
        source: *const u8,
        length: usize,
        encoding_name: *const c_char,
        encoding_length: usize,
        version: *const c_char,
        version_length: usize,
    ) -> c_int;
    fn pm_string_query_keyword(
        source: *const u8,
        length: usize,
        encoding_name: *const c_char,
        encoding_length: usize,
        version: *const c_char,
        version_length: usize,
    ) -> c_int;
}

impl Buffer {
    fn new() -> Option<Buffer> {
        std::ptr::NonNull::new(unsafe { pm_buffer_new() }).map(Buffer)
    }

    fn as_ptr(&mut self) -> *mut PmBuffer {
        self.0.as_ptr()
    }

    /// The serialized bytes, copied out before the buffer is freed.
    fn take(&self) -> Vec<u8> {
        let ptr = unsafe { pm_buffer_value(self.0.as_ptr()) };
        let len = unsafe { pm_buffer_length(self.0.as_ptr()) };
        if ptr.is_null() {
            return Vec::new();
        }
        unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec()
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe { pm_buffer_free(self.0.as_ptr()) };
    }
}

fn string_bytes(value: &RubyValue) -> Result<Vec<u8>, Signal> {
    Ok(crate::builtins::convert::to_rstr(value)?
        .lock()
        .bytes()
        .to_vec())
}

fn new_buffer() -> Result<Buffer, Signal> {
    Buffer::new().ok_or_else(|| {
        crate::builtins::no_memory_error!("failed to allocate a prism buffer")
    })
}

/// The `(source, options)` argument pair every entry point takes. Both are
/// byte strings: the source as written, and the packed options the gem's
/// own `dump_options` produced.
fn args_bytes(args: &[RubyValue]) -> Result<(Vec<u8>, Vec<u8>), Signal> {
    let source = string_bytes(&args[0])?;
    let mut options = string_bytes(&args[1])?;
    // `data` is read as a C string by prism even though its content is
    // binary-packed, so it must be NUL-terminated. The packed options never
    // end in a NUL of their own.
    options.push(0);
    Ok((source, options))
}

/// Runs one `pm_serialize_*` entry point over `args` and answers its buffer
/// as a binary string -- what `Prism::Serialize.load_*` reads.
fn serialize(
    args: &[RubyValue],
    f: unsafe extern "C" fn(*mut PmBuffer, *const u8, usize, *const c_char),
) -> Result<RubyValue, Signal> {
    let (source, options) = args_bytes(args)?;
    let mut buffer = new_buffer()?;
    unsafe {
        f(
            buffer.as_ptr(),
            source.as_ptr(),
            source.len(),
            options.as_ptr().cast::<c_char>(),
        );
    }
    Ok(bin_str(buffer.take()))
}

ruby_module! {
    // The native entry points live on `Prism` ITSELF, as private class
    // methods. CRuby's prism puts its native half on `Prism` too (the C
    // extension defines `Prism.dump`/`lex`/... directly), so an extra
    // namespace would be a constant `Prism.constants` has and ruby's does
    // not. Private, because these are the backend's own seam -- the gem's
    // Ruby calls them with implicit self, and nothing outside should.
    Prism = zeo_abi::PRISM_MODULE;

    // The version of the linked prism, which the gem reports as
    // `Prism::VERSION`.
    private def self."version"(_recv) {
        let raw = unsafe { CStr::from_ptr(pm_version()) };
        Ok(RubyValue::Str(crate::string_new(raw.to_string_lossy().into_owned())))
    }

    // `Prism.dump`'s buffer: the serialized AST.
    private def self."serialize_parse"(_recv, _source, _options) {
        serialize(__args, pm_serialize_parse)
    }

    // `Prism.lex`'s buffer: the token stream with its lex states.
    private def self."serialize_lex"(_recv, _source, _options) {
        serialize(__args, pm_serialize_lex)
    }

    // `Prism.parse_lex`'s buffer: the AST and the token stream together.
    private def self."serialize_parse_lex"(_recv, _source, _options) {
        serialize(__args, pm_serialize_parse_lex)
    }

    // `Prism.parse_comments`' buffer.
    private def self."serialize_parse_comments"(_recv, _source, _options) {
        serialize(__args, pm_serialize_parse_comments)
    }

    // Whether the source parses with no errors -- answered without building or
    // serializing a tree. `native_` prefixed because this is the ONE native row
    // whose bare name collides with the public `Prism.parse_success?` the shim
    // defines over it; the `serialize_*` rows need no such guard.
    private def self."native_parse_success?"(_recv, _source, _options) {
        let (source, options) = args_bytes(__args)?;
        let ok = unsafe {
            pm_serialize_parse_success_p(
                source.as_ptr(),
                source.len(),
                options.as_ptr().cast::<c_char>(),
            )
        };
        Ok(RubyValue::Bool(ok))
    }

    // `Prism::AST_VERSION`: bumped when the tree's shape or node ids move.
    private def self."ast_version"(_recv) {
        // SAFETY: it takes nothing and answers a constant.
        Ok(RubyValue::Int(i64::from(unsafe { pm_ast_version() })))
    }

    // Whether the linked prism knows how to parse as this ruby version.
    private def self."version_supported?"(_recv, _version) {
        let version = string_bytes(&__args[0])?;
        // SAFETY: the pointer and the length are one live Vec's.
        Ok(RubyValue::Bool(unsafe {
            pm_options_version_supported_p(version.as_ptr().cast::<c_char>(), version.len())
        }))
    }

    // `[level, buffer]` for a source that fails to parse: the encoding's name,
    // a NUL, and the message CRuby would raise. The level says which class.
    private def self."serialize_parse_errors_format"(_recv, _source, _options, _format) {
        let (source, options) = args_bytes(__args)?;
        let format = crate::builtins::convert::to_index(&__args[2])?;
        let mut buffer = new_buffer()?;
        // SAFETY: every pointer is into a buffer that outlives the call, and
        // `options` is the NUL-terminated form prism reads.
        let level = unsafe {
            pm_serialize_parse_errors_format(
                buffer.as_ptr(),
                source.as_ptr(),
                source.len(),
                options.as_ptr().cast::<c_char>(),
                format as c_int,
            )
        };
        Ok(RubyValue::Array(crate::array_new(vec![
            RubyValue::Int(i64::from(level)),
            bin_str(buffer.take()),
        ])))
    }

    // One of the four `StringQuery` questions, answered as the C enum:
    // -2 unknown version, -1 unusable encoding, 0 no, 1 yes.
    private def self."string_query"(_recv, _kind, _source, _encoding, _version) {
        let source = string_bytes(&__args[1])?;
        let encoding = string_bytes(&__args[2])?;
        let version = match &__args[3] {
            RubyValue::Nil => None,
            given => Some(string_bytes(given)?),
        };
        let ask = match &__args[0] {
            RubyValue::Symbol(kind) => match kind.name_str() {
                "local" => pm_string_query_local,
                "constant" => pm_string_query_constant,
                "method_name" => pm_string_query_method_name,
                _ => pm_string_query_keyword,
            },
            _ => pm_string_query_keyword,
        };
        let (version_ptr, version_len) = version
            .as_ref()
            .map_or((std::ptr::null(), 0), |v| (v.as_ptr().cast::<c_char>(), v.len()));
        // SAFETY: each pointer travels with the length of the live Vec it
        // points into, and a missing version is the null prism documents.
        Ok(RubyValue::Int(i64::from(unsafe {
            ask(
                source.as_ptr(),
                source.len(),
                encoding.as_ptr().cast::<c_char>(),
                encoding.len(),
                version_ptr,
                version_len,
            )
        })))
    }
}
