//! What zeo reads off a prism location, in the types zeo keeps offsets in.
//!
//! prism's `Location` answers `u32` offsets; every table here indexes source
//! bytes with `usize`. One conversion, so no call site spells a cast.

/// Byte offsets of a [`ruby_prism::Location`] into the parsed source.
pub trait LocationExt {
    fn start_offset(&self) -> usize;
    fn end_offset(&self) -> usize;
}

impl LocationExt for ruby_prism::Location<'_> {
    fn start_offset(&self) -> usize {
        self.start() as usize
    }

    fn end_offset(&self) -> usize {
        self.end() as usize
    }
}

/// A diagnostic's message as text. prism answers bytes in the SOURCE's
/// encoding, because some messages quote the source; what zeo parses is
/// UTF-8, so the replacement here is only ever reached by a broken literal.
pub fn diagnostic_text(diagnostic: &ruby_prism::Diagnostic<'_>) -> String {
    String::from_utf8_lossy(diagnostic.message()).into_owned()
}
