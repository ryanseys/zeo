//! Writing: what reaches the descriptor, and how `print`/`puts`/`p`
//! render their arguments before it does.

use std::sync::OnceLock;

use super::*;
use crate::Symbol;
use crate::encoding::{EncodingId, NewlineMode};

/// Write all of `bytes`, waiting for room in a full pipe.
///
/// Bytes, not text: a BINARY string's own bytes reach the descriptor
/// untouched (the display pipeline's `to_utf8_lossy` promotes `0xB4` to
/// `0xC2 0xB4`). Anything a stream's encoding asks for has been done by now --
/// see [`Conversion`].
pub(super) fn write_rio(io: &RIo, bytes: &[u8]) -> Result<(), Signal> {
    io.check_writable()?;
    io.settle(io.fd()?);
    let failed = |e| write_error(io, &e);
    let std = match &*io.backend.lock() {
        IoBackend::Std(s) => Some(*s),
        _ => None,
    };
    match std {
        // These two keep Rust's own handle: the runtime writes through it too,
        // and one buffer is what keeps the two in order.
        Some(StdStream::Stdout) => {
            crate::gvl::without_gvl(|| std::io::stdout().write_all(bytes)).map_err(failed)
        }
        Some(StdStream::Stderr) => {
            crate::gvl::without_gvl(|| std::io::stderr().write_all(bytes)).map_err(failed)
        }
        _ => write_all_fd(io, bytes),
    }
}

fn write_all_fd(io: &RIo, bytes: &[u8]) -> Result<(), Signal> {
    let mut rest = bytes;
    while !rest.is_empty() {
        match write_fd(io.fd()?, rest) {
            Ok(n) => rest = &rest[n..],
            Err(e) => match e.raw_os_error() {
                Some(libc::EINTR) => crate::thread::check_interrupt()?,
                Some(libc::EAGAIN) => wait_io(io, libc::POLLOUT)?,
                _ => return Err(write_error(io, &e)),
            },
        }
    }
    Ok(())
}

/// One `write(2)`.
pub(super) fn write_fd(fd: libc::c_int, bytes: &[u8]) -> std::io::Result<usize> {
    // SAFETY: the kernel reads at most `bytes.len()` bytes of `bytes`.
    match crate::gvl::without_gvl(|| unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) })
    {
        n if n >= 0 => Ok(n as usize),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// `rb_sys_fail_on_write`.
pub(super) fn write_error(io: &RIo, e: &std::io::Error) -> Signal {
    let sig = io.os_error(e, "rb_sys_fail_on_write");
    // A program whose reader went away (`| head`) ends as SIGPIPE would have
    // ended it, unless it rescues this.
    if e.raw_os_error() == Some(libc::EPIPE)
        && matches!(&*io.backend.lock(), IoBackend::Std(StdStream::Stdout))
        && let Signal::Raise(exc) = &sig
    {
        crate::builtins::exception::end_by_signal(exc, libc::SIGPIPE);
    }
    sig
}

/// `do_writeconv`: what a stream that names an encoding or a newline makes of
/// the text written to it.
pub struct Conversion {
    to: Option<EncodingId>,
    opts: Option<Arc<ConvOpts>>,
}

impl Conversion {
    /// The conversion `target` does, or `None` for one that writes bytes as
    /// they are -- which is nearly all of them.
    pub fn of(target: &RubyValue) -> Option<Conversion> {
        let e = as_rio(target)?.encodings.lock();
        let to = e.ext.filter(|x| *x != crate::encoding::ASCII_8BIT);
        if to.is_none() && e.opts.is_none() {
            return None;
        }
        Some(Conversion {
            to,
            opts: e.opts.clone(),
        })
    }

    fn apply(&self, bytes: &[u8], from: EncodingId) -> Result<Vec<u8>, Signal> {
        static PLAIN: LazyLock<crate::encoding::TranscodeOptions> =
            LazyLock::new(crate::encoding::TranscodeOptions::default);
        let options = self.opts.as_ref().map_or(&*PLAIN, |o| &o.encode);
        let plain = |to: EncodingId| {
            to == from || (to.ascii_compatible() && from.ascii_compatible() && bytes.is_ascii())
        };
        let mut out = match self.to {
            Some(to) if !plain(to) || options.xml.is_some() => {
                crate::encoding::transcode(bytes, from, to, options, None)
                    .map_err(crate::encoding::transcode_signal)?
            }
            None if !from.ascii_compatible() && self.opts.is_some() => {
                return Err(arg_error!(
                    "ASCII incompatible string write for text mode IO without encoding conversion: {}",
                    from.name()
                ));
            }
            _ => bytes.to_vec(),
        };
        let newline: &[u8] = match self.opts.as_ref().and_then(|o| o.newline) {
            Some(NewlineMode::Crlf) => b"\r\n",
            Some(NewlineMode::Cr) => b"\r",
            _ => return Ok(out),
        };
        if out.contains(&b'\n') {
            let lines: Vec<&[u8]> = out.split(|b| *b == b'\n').collect();
            out = lines.join(newline);
        }
        Ok(out)
    }
}

/// Where the `print` family collects what it renders: bytes as `target` will
/// hold them.
pub struct Rendering {
    conversion: Option<Conversion>,
    /// The stream to write to before a program's own `to_s` runs, which may
    /// write there itself.
    stream: Option<RubyValue>,
    /// How many bytes went there already.
    sent: usize,
    pub bytes: Vec<u8>,
}

impl Rendering {
    pub fn for_target(target: &RubyValue) -> Rendering {
        Rendering {
            conversion: Conversion::of(target),
            stream: None,
            sent: 0,
            bytes: Vec::new(),
        }
    }

    fn streaming(target: &RubyValue) -> Rendering {
        Rendering {
            stream: Some(target.clone()),
            ..Rendering::for_target(target)
        }
    }

    /// `v.to_s`, for anything but a String.
    fn text_of(&mut self, v: &RubyValue) -> Result<String, Signal> {
        if matches!(v, RubyValue::Object(_))
            && !self.bytes.is_empty()
            && let Some(stream) = &self.stream
        {
            self.sent += self.bytes.len();
            write_bytes(stream, &std::mem::take(&mut self.bytes))?;
        }
        v.try_display_string()
    }

    pub fn push(&mut self, bytes: &[u8], from: EncodingId) -> Result<(), Signal> {
        match &self.conversion {
            None => self.bytes.extend_from_slice(bytes),
            Some(c) => self.bytes.extend(c.apply(bytes, from)?),
        }
        Ok(())
    }

    /// [`Rendering::push`] for the runtime's own text.
    pub fn push_str(&mut self, s: &str) -> Result<(), Signal> {
        self.push(s.as_bytes(), crate::encoding::UTF_8)
    }

    /// `v`'s printed form: a String's own bytes, anything else's `to_s`. A
    /// `to_s` that raises comes out of the `print`/`puts` call.
    pub fn display(&mut self, v: &RubyValue) -> Result<(), Signal> {
        match v {
            RubyValue::Str(s) => {
                let s = s.lock();
                self.push(s.bytes(), s.encoding())
            }
            other => {
                let s = self.text_of(other)?;
                self.push_str(&s)
            }
        }
    }

    /// `print`'s arguments, joined by `$,` and closed by `$\`.
    pub fn print(&mut self, args: &[RubyValue]) -> Result<(), Signal> {
        use crate::builtins::kernel::output_separator;
        let field_sep = output_separator("$,");
        for (i, a) in args.iter().enumerate() {
            if i > 0
                && let Some(s) = &field_sep
            {
                self.push(s.bytes(), s.encoding())?;
            }
            self.display(a)?;
        }
        match output_separator("$\\") {
            Some(s) => self.push(s.bytes(), s.encoding()),
            None => Ok(()),
        }
    }

    /// Every arg on its own line, arrays flattened recursively, `[...]` for a
    /// self-referential array, a bare newline for no args -- CRuby's exact
    /// shapes.
    pub fn puts(&mut self, args: &[RubyValue]) -> Result<(), Signal> {
        if args.is_empty() {
            return self.push_str("\n");
        }
        // One reusable cycle-guard: it is empty between top-level args by
        // construction (push/pop pairs), so sharing it never links siblings.
        let mut seen = Vec::new();
        args.iter().try_for_each(|a| self.puts_one(a, &mut seen))
    }

    fn puts_one(&mut self, v: &RubyValue, seen: &mut Vec<usize>) -> Result<(), Signal> {
        let ary = match v {
            RubyValue::Array(a) => a.clone(),
            RubyValue::Object(_) => match convert::check_to_ary(v)? {
                Some(RubyValue::Array(a)) => a,
                _ => return self.line(v),
            },
            _ => return self.line(v),
        };
        let id = Arc::as_ptr(&ary) as usize;
        if seen.contains(&id) {
            return self.push_str("[...]\n");
        }
        seen.push(id);
        // An empty array contributes nothing (CRuby's `io_puts_ary` loops zero
        // times); only zero-arg `puts` writes a bare newline.
        let items = ary.lock().clone();
        for e in &items {
            self.puts_one(e, seen)?;
        }
        seen.pop();
        Ok(())
    }

    fn line(&mut self, v: &RubyValue) -> Result<(), Signal> {
        let ended = |bytes: &[u8]| bytes.last() == Some(&b'\n');
        let done = match v {
            RubyValue::Str(s) => ended(s.lock().bytes()),
            other => {
                let s = self.text_of(other)?;
                self.push_str(&s)?;
                return match ended(s.as_bytes()) {
                    true => Ok(()),
                    false => self.push_str("\n"),
                };
            }
        };
        self.display(v)?;
        match done {
            true => Ok(()),
            false => self.push_str("\n"),
        }
    }
}

/// Has the program its own `name` in front of `IO`'s, for this stream?
fn redefined(stream: &RubyValue, name: Symbol, compiled: &OnceLock<bool>) -> bool {
    use crate::runtime_meta::{class_maybe_patched, is_live};
    let ours = [zeo_abi::IO_CLASS, zeo_abi::FILE_CLASS];
    let id = stream.class_id();
    if is_live() && crate::dispatch::object_singleton_visibility(stream, name).is_some() {
        return true;
    }
    let reopened = *compiled.get_or_init(|| {
        ours.iter()
            .any(|&c| crate::dispatch::value_method(c, 0, name).is_some())
    });
    if ours.contains(&id) && !reopened && !ours.iter().any(|&c| class_maybe_patched(c)) {
        return false;
    }
    crate::dispatch::registry_lookup_cloned(id, name).is_some()
        || crate::dispatch::reopened_in_chain(id, name)
}

/// `target` as a stream whose `write` is ours, so that text can go straight
/// to it. Anything else is written to by calling its `write`.
fn direct(target: &RubyValue) -> Option<&RIo> {
    static COMPILED: OnceLock<bool> = OnceLock::new();
    as_rio(target).filter(|_| !redefined(target, crate::symbol::wk::write(), &COMPILED))
}

/// Does `Kernel#puts` print to `target` itself, or call its `puts`? It asks
/// everything but a stream of ours, and an object whose `puts` is Kernel's.
pub(crate) fn has_own_puts(target: &RubyValue) -> bool {
    static COMPILED: OnceLock<bool> = OnceLock::new();
    let puts = Symbol::intern("puts");
    if as_rio(target).is_some() {
        return redefined(target, puts, &COMPILED);
    }
    crate::dispatch::object_singleton_visibility(target, puts).is_some()
        || crate::dispatch::method_owner(target.class_id(), puts)
            .is_some_and(|owner| owner != zeo_abi::KERNEL_CLASS)
}

fn new_str(s: &str) -> RubyValue {
    RubyValue::Str(crate::string_new(s.to_string()))
}

/// `rb_io_writev`: one `write` with every part, or one for each where the
/// program's `write` takes a single argument.
fn call_write(target: &RubyValue, parts: &[RubyValue]) -> Result<(), Signal> {
    let write = crate::symbol::wk::write();
    let send = |args: &[RubyValue]| crate::dispatch::send_value(target, write, args, None);
    if parts.len() > 1 {
        let arity = crate::method_meta::arity(
            None,
            Some(target),
            target.class_id(),
            crate::method_meta::MethodKind::Instance,
            write,
        );
        if arity == Some(1) {
            return parts
                .iter()
                .try_for_each(|p| send(std::slice::from_ref(p)).map(|_| ()));
        }
    }
    send(parts).map(|_| ())
}

/// `IO#puts` on `target`, whatever it is.
pub fn io_puts(target: &RubyValue, args: &[RubyValue]) -> Result<(), Signal> {
    if direct(target).is_some() {
        let mut out = Rendering::streaming(target);
        let rendered = out.puts(args);
        // CRuby writes line by line, so `puts [1, raiser]` prints "1" and then
        // raises: what rendered before a raising `to_s` is still written.
        write_bytes(target, &out.bytes)?;
        return rendered;
    }
    if args.is_empty() {
        return call_write(target, &[new_str("\n")]);
    }
    let mut seen = Vec::new();
    args.iter()
        .try_for_each(|a| call_puts(target, a, &mut seen))
}

fn call_puts(target: &RubyValue, v: &RubyValue, seen: &mut Vec<usize>) -> Result<(), Signal> {
    let line = match v {
        RubyValue::Str(_) => v.clone(),
        _ => match convert::check_to_ary(v)? {
            Some(RubyValue::Array(a)) => {
                let id = Arc::as_ptr(&a) as usize;
                if seen.contains(&id) {
                    return call_write(target, &[new_str("[...]"), new_str("\n")]);
                }
                seen.push(id);
                let items = a.lock().clone();
                let done = items.iter().try_for_each(|e| call_puts(target, e, seen));
                seen.pop();
                return done;
            }
            _ => new_str(&v.try_display_string()?),
        },
    };
    let last = match &line {
        RubyValue::Str(s) => s.lock().bytes().last().copied(),
        _ => None,
    };
    match last {
        None => call_write(target, &[new_str("\n")]),
        Some(b'\n') => call_write(target, &[line]),
        Some(_) => call_write(target, &[line, new_str("\n")]),
    }
}

/// `IO#print` on `target`: the arguments joined by `$,` and closed by `$\`,
/// both nil unless the program sets them. With none it prints `$_`.
pub fn io_print(target: &RubyValue, args: &[RubyValue]) -> Result<(), Signal> {
    let last_line;
    let args = match args.is_empty() {
        true => {
            last_line = [crate::globals::last_line()];
            &last_line[..]
        }
        false => args,
    };
    if direct(target).is_some() {
        let mut out = Rendering::streaming(target);
        let rendered = out.print(args);
        write_bytes(target, &out.bytes)?;
        return rendered;
    }
    let global = |name| Some(crate::globals::global_get(0, name)).filter(|v| !v.is_nil());
    let field_sep = global("$,");
    for (i, a) in args.iter().enumerate() {
        if i > 0
            && let Some(sep) = &field_sep
        {
            call_write(target, std::slice::from_ref(sep))?;
        }
        call_write(target, std::slice::from_ref(a))?;
    }
    match global("$\\") {
        Some(sep) => call_write(target, &[sep]),
        None => Ok(()),
    }
}

/// One line of `p`'s: its text and the newline, in one `write`.
pub fn io_p(target: &RubyValue, text: String) -> Result<(), Signal> {
    if direct(target).is_some() {
        return write_str(target, &(text + "\n"));
    }
    call_write(target, &[new_str(&text), new_str("\n")])
}

/// Writes `s` to `target`.
pub fn write_str(target: &RubyValue, s: &str) -> Result<(), Signal> {
    if direct(target).is_none() {
        return call_write(target, &[new_str(s)]);
    }
    let mut out = Rendering::for_target(target);
    out.push_str(s)?;
    write_bytes(target, &out.bytes)
}

/// Bytes ready for `target` -- what a [`Rendering`] collected.
pub fn write_bytes(target: &RubyValue, bytes: &[u8]) -> Result<(), Signal> {
    if let Some(io) = as_rio(target) {
        return write_rio(io, bytes);
    }
    let enc = match std::str::from_utf8(bytes) {
        Ok(_) => crate::encoding::UTF_8,
        Err(_) => crate::encoding::ASCII_8BIT,
    };
    let text = crate::string_from_bytes(bytes.to_vec(), enc);
    call_write(target, &[RubyValue::Str(text)])
}

/// `rb_io_write`: `v` as `IO#write` writes it. A `write` of the program's own
/// gets the very same object.
pub fn write_value(target: &RubyValue, v: &RubyValue) -> Result<(), Signal> {
    match direct(target) {
        Some(_) => write_args(target, std::slice::from_ref(v)).map(|_| ()),
        None => call_write(target, std::slice::from_ref(v)),
    }
}

/// `IO#write` itself: how many bytes the arguments came to.
pub(super) fn write_args(stream: &RubyValue, args: &[RubyValue]) -> Result<i64, Signal> {
    // Rendered, then checked, then written: a `to_s` runs before the stream is
    // looked at.
    let mut out = Rendering::streaming(stream);
    for a in args {
        out.display(a)?;
    }
    // One empty String answers before the stream is looked at.
    if args.len() == 1 && out.bytes.is_empty() {
        return Ok(0);
    }
    write_bytes(stream, &out.bytes)?;
    Ok((out.sent + out.bytes.len()) as i64)
}

/// `IO#putc` on `target`.
pub(crate) fn io_putc(target: &RubyValue, char: &RubyValue) -> Result<(), Signal> {
    let enc = match char {
        RubyValue::Str(s) => s.lock().encoding(),
        _ => crate::encoding::ASCII_8BIT,
    };
    let text = crate::string_from_bytes(putc_bytes(char)?, enc);
    write_value(target, &RubyValue::Str(text))
}

/// The bytes `putc` writes for its argument: a String's FIRST CHARACTER in
/// the string's own encoding (one raw byte for the byte encodings -- never
/// the display pipeline's Latin-1 -> UTF-8 promotion), an Integer's low
/// byte. NUM2CHR for everything else (`putc 2.5` truncates; a `to_str`
/// duck does NOT apply here -- oracle-verified).
fn putc_bytes(arg: &RubyValue) -> Result<Vec<u8>, Signal> {
    Ok(match arg {
        RubyValue::Str(s) => {
            let b = s.lock();
            match b.encoding().kind() {
                crate::encoding::EncKind::Latin1
                | crate::encoding::EncKind::Binary
                | crate::encoding::EncKind::Registered
                | crate::encoding::EncKind::SingleByte => {
                    b.bytes().first().map(|&x| vec![x]).unwrap_or_default()
                }
                // First CHARACTER in the string's own encoding -- a
                // multibyte sequence stays its raw bytes.
                crate::encoding::EncKind::MultiByte(_)
                | crate::encoding::EncKind::Utf16 { .. }
                | crate::encoding::EncKind::Utf32 { .. } => {
                    b.char_at(0).map(|c| c.bytes().to_vec()).unwrap_or_default()
                }
                crate::encoding::EncKind::Utf8 | crate::encoding::EncKind::Ascii => b
                    .to_utf8_lossy()
                    .chars()
                    .next()
                    .map(|c| c.to_string().into_bytes())
                    .unwrap_or_default(),
            }
        }
        other => vec![(convert::to_index(other)? & 0xff) as u8],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::str_value;

    fn display_bytes(v: &RubyValue, buf: &mut Vec<u8>) -> Result<(), Signal> {
        let mut out = Rendering::for_target(&RubyValue::Nil);
        out.display(v)?;
        buf.extend(out.bytes);
        Ok(())
    }

    fn render_puts(args: &[RubyValue], buf: &mut Vec<u8>) -> Result<(), Signal> {
        let mut out = Rendering::for_target(&RubyValue::Nil);
        out.puts(args)?;
        buf.extend(out.bytes);
        Ok(())
    }

    /// A BINARY-tagged string holding raw bytes -- what `Integer#chr`
    /// (128..=255), `String#b`, and binary IO reads produce.
    fn bin(bytes: &[u8]) -> RubyValue {
        RubyValue::Str(crate::collections::string_from_bytes(
            bytes.to_vec(),
            crate::encoding::ASCII_8BIT,
        ))
    }

    // --- display_bytes: the print-family accumulator ------------------

    #[test]
    fn display_bytes_keeps_a_binary_strings_raw_bytes() {
        // THE regression this seam exists for: `0xB4` must stay one byte,
        // not the Latin-1 -> UTF-8 promotion `0xC2 0xB4` that corrupted
        // bm_ao_render/bm_so_mandelbrot's image output.
        let mut buf = Vec::new();
        display_bytes(&bin(&[0xb4]), &mut buf).unwrap();
        assert_eq!(buf, [0xb4]);
    }

    #[test]
    fn display_bytes_renders_utf8_strings_and_non_strings_as_display_text() {
        let mut buf = Vec::new();
        display_bytes(&str_value("héllo"), &mut buf).unwrap();
        display_bytes(&RubyValue::Int(42), &mut buf).unwrap();
        display_bytes(&RubyValue::Nil, &mut buf).unwrap(); // `print nil` -> ""
        assert_eq!(buf, "héllo42".as_bytes());
    }

    #[test]
    fn display_bytes_keeps_every_byte_of_a_longer_binary_string() {
        let mut buf = Vec::new();
        display_bytes(&bin(&[0x00, 0x7f, 0x80, 0xff]), &mut buf).unwrap();
        assert_eq!(buf, [0x00, 0x7f, 0x80, 0xff]);
    }

    // --- render_puts: CRuby's exact line shapes, now byte-faithful ----

    #[test]
    fn render_puts_writes_a_bare_newline_for_no_args_but_nothing_for_empty_arrays() {
        let mut buf = Vec::new();
        render_puts(&[], &mut buf).unwrap();
        assert_eq!(buf, b"\n");
        buf.clear();
        render_puts(&[RubyValue::Array(crate::array_new(Vec::new()))], &mut buf).unwrap();
        assert_eq!(buf, b"");
    }

    #[test]
    fn render_puts_adds_one_newline_and_never_doubles_a_trailing_one() {
        let mut buf = Vec::new();
        render_puts(&[str_value("a"), str_value("b\n")], &mut buf).unwrap();
        assert_eq!(buf, b"a\nb\n");
    }

    #[test]
    fn render_puts_flattens_nested_arrays_recursively() {
        let inner = RubyValue::Array(crate::array_new(vec![str_value("b"), str_value("c")]));
        let outer = RubyValue::Array(crate::array_new(vec![str_value("a"), inner]));
        let mut buf = Vec::new();
        render_puts(&[outer], &mut buf).unwrap();
        assert_eq!(buf, b"a\nb\nc\n");
    }

    #[test]
    fn render_puts_preserves_binary_bytes_and_still_terminates_the_line() {
        let mut buf = Vec::new();
        render_puts(&[bin(&[0xb4])], &mut buf).unwrap();
        assert_eq!(buf, [0xb4, b'\n']);
        // A binary string ENDING in 0x0A already has its line ending.
        buf.clear();
        render_puts(&[bin(&[0xb4, b'\n'])], &mut buf).unwrap();
        assert_eq!(buf, [0xb4, b'\n']);
    }

    #[test]
    fn render_puts_marks_a_self_referential_array_instead_of_recursing() {
        let arr = crate::array_new(vec![str_value("a")]);
        arr.lock().push(RubyValue::Array(arr.clone()));
        let mut buf = Vec::new();
        render_puts(&[RubyValue::Array(arr)], &mut buf).unwrap();
        assert_eq!(buf, b"a\n[...]\n");
    }

    // --- putc_bytes: one character, in the argument's own encoding ----

    #[test]
    fn putc_bytes_takes_an_integers_low_byte() {
        assert_eq!(putc_bytes(&RubyValue::Int(0xb4)).unwrap(), [0xb4]);
        assert_eq!(putc_bytes(&RubyValue::Int(0x1234)).unwrap(), [0x34]);
        // NUM2CHR truncates a Float (oracle-verified).
        assert_eq!(putc_bytes(&RubyValue::Float(65.9)).unwrap(), [65]);
    }

    #[test]
    fn putc_bytes_takes_a_strings_first_character_in_its_own_encoding() {
        // UTF-8: the first CHARACTER (multibyte stays whole).
        assert_eq!(putc_bytes(&str_value("ab")).unwrap(), b"a");
        assert_eq!(putc_bytes(&str_value("éx")).unwrap(), "é".as_bytes());
        // BINARY: exactly one raw byte, no UTF-8 promotion.
        assert_eq!(putc_bytes(&bin(&[0xb4, 0x01])).unwrap(), [0xb4]);
        assert_eq!(putc_bytes(&str_value("")).unwrap(), Vec::<u8>::new());
    }

    #[test]
    #[should_panic(expected = "no implicit conversion from nil to integer")]
    fn putc_bytes_rejects_a_non_character_argument() {
        // NUM2CHR raises CRuby's TypeError; with no registry installed the
        // unit context surfaces it through `raise_error`'s panic fallback,
        // message intact.
        let _ = putc_bytes(&RubyValue::Nil);
    }

    // --- write_value / write_bytes: the fd-facing seam ----------------

    /// A File-backed `RIo` over a fresh temp file, plus its path for
    /// reading the bytes back.
    fn temp_file_io(tag: &str) -> (RubyValue, std::path::PathBuf) {
        let path =
            std::env::temp_dir().join(format!("zeo_rt_io_test_{tag}_{}", std::process::id()));
        let f = std::fs::File::create(&path).expect("temp file");
        (file_value(f, Some(path.display().to_string())), path)
    }

    #[test]
    fn write_sends_a_binary_strings_raw_bytes_and_counts_them() {
        let (io, path) = temp_file_io("binary");
        let n = write_args(&io, &[bin(&[0x00, 0xb4, 0xff])]).unwrap();
        assert_eq!(n, 3);
        assert_eq!(std::fs::read(&path).unwrap(), [0x00, 0xb4, 0xff]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn write_counts_a_utf8_strings_bytes_and_renders_non_strings() {
        let (io, path) = temp_file_io("mixed");
        assert_eq!(write_args(&io, &[str_value("é")]).unwrap(), 2);
        assert_eq!(write_args(&io, &[RubyValue::Int(42)]).unwrap(), 2);
        assert_eq!(std::fs::read(&path).unwrap(), "é42".as_bytes());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn write_bytes_reaches_the_backend_untouched() {
        let (io, path) = temp_file_io("bytes");
        write_bytes(&io, &[0xc2, 0xb4, 0x00]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), [0xc2, 0xb4, 0x00]);
        let _ = std::fs::remove_file(path);
    }
}
