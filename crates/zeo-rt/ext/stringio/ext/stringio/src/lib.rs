//! `stringio`: an in-memory `IO` over a String. `require "stringio"`
//! activates it (a built-in feature; see `ext/mod.rs`).
//!
//! A reading of ruby/stringio's `stringio.c`, so the order in which a method
//! converts, checks and raises is CRuby's. Two facts of that file shape this
//! one:
//!
//! - A `StringIO` writes INTO the String it was given and never copies it.
//!   The program that kept a reference sees every write.
//! - `dup` shares the whole stream (position, line number, String, encoding),
//!   and only which directions are closed belongs to each object.
//!
//! No lock is held across a call into Ruby: a `to_str` or a block can come
//! back to this very stream, or replace it.

use crate::builtins::io::modeenc::{self, FMODE_APPEND, FMODE_READABLE, FMODE_READWRITE};
use crate::builtins::io::modeenc::{FMODE_SETENC_BY_BOM, FMODE_TRUNC, FMODE_WRITABLE};
use crate::builtins::{arg_error, check_arity, check_frozen, convert, eof_error, io_error};
use crate::builtins::{peel_keywords, range_error};
use crate::dispatch::{CallSite, FCALL, RObj, RubyObject, raise_error, send_value_cached};
use crate::encoding::{self, EncodingId, MbCodepointError, StrBuf};
use crate::value::collections::{RStr, string_from_bytes, string_wrap};
use crate::{RubyValue, Signal, Symbol};
use parking_lot::Mutex;
use std::borrow::Cow;
use std::ffi::c_int;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use zeo_abi::STRINGIO_CLASS;
use zeo_macros::{ruby_class, ruby_module};

/// The String a stream reads and writes.
#[derive(Clone)]
struct Backing {
    /// What the program passed, which is what `string` answers. It differs
    /// from `text` only for an instance of a String subclass.
    value: RubyValue,
    text: RStr,
}

impl Backing {
    fn of(v: &RubyValue) -> Result<Backing, Signal> {
        let text = convert::to_rstr(v)?;
        let value = match v {
            RubyValue::Object(o) if o.builtin_root() == Some(zeo_abi::STRING_CLASS) => v.clone(),
            _ => RubyValue::Str(text.clone()),
        };
        Ok(Backing { value, text })
    }

    fn is_frozen(&self) -> bool {
        self.value.is_frozen() || self.text.is_frozen()
    }

    fn len(&self) -> usize {
        self.text.lock().bytesize()
    }
}

/// `struct StringIO`: what a stream and its copies share.
struct Stream {
    /// `None` once `StringIO.open` has finished with the stream, and for
    /// `StringIO.new(nil)`.
    string: Option<Backing>,
    /// `None` follows the String's own encoding.
    enc: Option<EncodingId>,
    /// A byte offset. It may lie past the end.
    pos: usize,
    lineno: i64,
    /// `FMODE_*` bits.
    flags: c_int,
}

impl Stream {
    fn encoding(&self) -> Option<EncodingId> {
        let own = || Some(self.string.as_ref()?.text.lock().encoding());
        self.enc.or_else(own)
    }

    fn outside(&self, pos: usize) -> bool {
        self.string.as_ref().is_none_or(|s| pos >= s.len())
    }

    fn at_end(&self) -> bool {
        self.outside(self.pos)
    }

    /// `check_modifiable`.
    fn check_modifiable(&self) -> Result<(), Signal> {
        match self.string.as_ref().is_some_and(Backing::is_frozen) {
            true => Err(io_error!("not modifiable string")),
            false => Ok(()),
        }
    }
}

type Shared = Arc<Mutex<Stream>>;

pub struct RStringIO {
    /// `None` until `initialize` runs.
    stream: Mutex<Option<Shared>>,
    readable: AtomicBool,
    writable: AtomicBool,
    frozen: AtomicBool,
}

impl RStringIO {
    fn blank() -> RStringIO {
        RStringIO {
            stream: Mutex::new(None),
            readable: AtomicBool::new(false),
            writable: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
        }
    }

    fn stream(&self) -> Result<Shared, Signal> {
        let stream = self.stream.lock().clone();
        stream.ok_or_else(|| io_error!("uninitialized stream"))
    }

    fn open(&self, way: &AtomicBool, flag: c_int, stream: &Shared) -> bool {
        way.load(Ordering::Relaxed) && stream.lock().flags & flag != 0
    }

    fn is_readable(&self, stream: &Shared) -> bool {
        self.open(&self.readable, FMODE_READABLE, stream)
    }

    fn is_writable(&self, stream: &Shared) -> bool {
        self.open(&self.writable, FMODE_WRITABLE, stream)
    }

    fn is_closed(&self, stream: &Shared) -> bool {
        let either = self.readable.load(Ordering::Relaxed) || self.writable.load(Ordering::Relaxed);
        !either || stream.lock().flags & FMODE_READWRITE == 0
    }

    /// Follow `other`'s stream from now on.
    fn share(&self, other: &RStringIO) {
        let stream = other.stream.lock().clone();
        *self.stream.lock() = stream;
        for (mine, theirs) in [
            (&self.readable, &other.readable),
            (&self.writable, &other.writable),
        ] {
            mine.store(theirs.load(Ordering::Relaxed), Ordering::Relaxed);
        }
    }
}

impl RubyObject for RStringIO {
    fn class_id(&self) -> crate::ClassId {
        STRINGIO_CLASS
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_rc(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
    fn is_frozen(&self) -> bool {
        self.frozen.load(Ordering::Relaxed)
    }
    fn set_frozen(&self) {
        self.frozen.store(true, Ordering::Relaxed)
    }
    fn ivar_values(&self) -> Vec<RubyValue> {
        Vec::new()
    }
    fn dup_object(&self, copy_frozen: bool) -> RObj {
        let io = RStringIO::blank();
        io.share(self);
        if copy_frozen && self.is_frozen() {
            io.set_frozen();
        }
        Arc::new(io)
    }
}

fn allocate() -> RubyValue {
    RubyValue::Object(Arc::new(RStringIO::blank()))
}

fn native(v: &RubyValue) -> Option<&RStringIO> {
    match v {
        RubyValue::Object(o) => o.as_any().downcast_ref(),
        _ => None,
    }
}

/// The stream object behind an instance of a subclass, or `v` itself.
fn payload(v: &RubyValue) -> RubyValue {
    match v {
        RubyValue::Object(o) => o.builtin_payload().unwrap_or_else(|| v.clone()),
        _ => v.clone(),
    }
}

fn io_of(recv: &RubyValue) -> &RStringIO {
    native(recv).expect("the StringIO table only dispatches on StringIO receivers")
}

/// `get_strio_for_read`: the stream of a call that changes nothing about it.
fn stream(recv: &RubyValue) -> Result<Shared, Signal> {
    io_of(recv).stream()
}

/// `get_strio`.
fn stream_mut(recv: &RubyValue) -> Result<Shared, Signal> {
    check_frozen(recv)?;
    stream(recv)
}

fn readable_for_query(recv: &RubyValue) -> Result<Shared, Signal> {
    let s = stream(recv)?;
    match io_of(recv).is_readable(&s) {
        true => Ok(s),
        false => Err(io_error!("not opened for reading")),
    }
}

fn readable(recv: &RubyValue) -> Result<Shared, Signal> {
    check_frozen(recv)?;
    readable_for_query(recv)
}

fn writable(recv: &RubyValue) -> Result<Shared, Signal> {
    let s = stream_mut(recv)?;
    match io_of(recv).is_writable(&s) {
        true => Ok(s),
        false => Err(io_error!("not opened for writing")),
    }
}

fn invalid_argument(detail: &str) -> Signal {
    let text = match detail {
        "" => "Invalid argument".to_string(),
        _ => format!("Invalid argument - {detail}"),
    };
    raise_error("Errno::EINVAL", text)
}

fn end_of_file() -> Signal {
    eof_error!("end of file reached")
}

fn text(bytes: &[u8], enc: EncodingId) -> RubyValue {
    RubyValue::Str(string_from_bytes(bytes.to_vec(), enc))
}

/// `enc_subseq`: a stretch of the String, tagged with the stream's encoding.
fn part(s: &StrBuf, range: Range<usize>, enc: EncodingId) -> RubyValue {
    let mut part = s.part(range);
    if part.encoding() != enc {
        part.set_encoding(enc);
    }
    RubyValue::Str(string_wrap(part))
}

/// `strio_substr`.
fn substr(s: &StrBuf, pos: usize, len: usize, enc: EncodingId) -> RubyValue {
    let end = pos.saturating_add(len).min(s.bytesize());
    part(s, pos.min(end)..end, enc)
}

/// Lengthen `s` with NULs to `len` bytes.
fn pad(s: &mut StrBuf, len: usize) -> Result<(), Signal> {
    let more = len.saturating_sub(s.bytesize());
    let mut nuls = Vec::new();
    nuls.try_reserve_exact(more)
        .map_err(|_| crate::builtins::no_memory_error!("failed to allocate memory"))?;
    nuls.resize(more, 0);
    s.push_bytes(&nuls);
    Ok(())
}

/// Put `data` at `pos`, growing the String as far as it needs and filling
/// any gap with NULs.
fn overwrite(s: &mut StrBuf, pos: usize, data: &[u8]) -> Result<(), Signal> {
    if i64::try_from(pos.saturating_add(data.len())).is_err() {
        return Err(arg_error!("string size too big"));
    }
    if pos > s.bytesize() {
        pad(s, pos)?;
    }
    let end = (pos + data.len()).min(s.bytesize());
    let enc = s.encoding();
    s.splice(pos..end, data, enc);
    Ok(())
}

/// How many bytes the next read of one character takes.
fn char_len(bytes: &[u8], enc: EncodingId) -> usize {
    let c = enc.char_at(bytes);
    match c.code {
        Some(_) => c.len,
        None if enc.needs_more(bytes) => bytes.len(),
        None => 1,
    }
}

/// `rb_enc_right_char_head`: `at`, or the end of the character it is inside.
fn right_char_head(bytes: &[u8], at: usize, enc: EncodingId) -> usize {
    let head = enc.char_head(bytes, at);
    match head < at {
        true => head + char_len(&bytes[head..], enc),
        false => head,
    }
}

/// `rb_str_conv_enc`: `None` when the text cannot be converted, or is what
/// it should be already.
fn converted(s: &StrBuf, to: EncodingId) -> Option<StrBuf> {
    let from = s.encoding();
    if from == to {
        return None;
    }
    if to == encoding::ASCII_8BIT || (to.ascii_compatible() && s.ascii_only()) {
        return Some(StrBuf::from_bytes(s.bytes().to_vec(), to));
    }
    let options = encoding::TranscodeOptions::default();
    let bytes = encoding::transcode(s.bytes(), from, to, &options, None).ok()?;
    Some(StrBuf::from_bytes(bytes, to))
}

/// `rb_obj_as_string`.
fn as_string(v: &RubyValue) -> Result<RStr, Signal> {
    match v {
        RubyValue::Str(s) => return Ok(s.clone()),
        RubyValue::Nil | RubyValue::Bool(_) | RubyValue::Int(_) | RubyValue::Float(_) => {}
        _ => {
            let answer = crate::dispatch::send_value(v, Symbol::intern("to_s"), &[], None)?;
            if let Ok(s) = convert::to_rstr(&answer) {
                return Ok(s);
            }
        }
    }
    Ok(crate::string_new(v.try_display_string()?))
}

// ---- opening ----

/// `strio_init`.
fn init(recv: &RubyValue, args: &[RubyValue]) -> Result<(), Signal> {
    let io = io_of(recv);
    let (opts, args) = peel_keywords(args, 0);
    check_arity(args.len(), 0, Some(2))?;
    let opts = match opts {
        Some(RubyValue::Hash(h)) => Some(h),
        _ => None,
    };
    let mode = args.get(1).unwrap_or(&RubyValue::Nil);
    let opened = modeenc::open_mode(mode, RubyValue::Nil, opts)?;
    let string = match args.first() {
        Some(RubyValue::Nil) => None,
        Some(v) => Some(Backing::of(v)?),
        None => Some(Backing::of(&text(b"", encoding::default_external()))?),
    };
    let shared = stream_mut(recv)?;
    let mut s = shared.lock();
    s.flags = opened.fmode;
    if string.as_ref().is_some_and(Backing::is_frozen) {
        if s.flags & FMODE_WRITABLE != 0 {
            drop(s);
            return Err(raise_error(
                "Errno::EACCES",
                "Permission denied".to_string(),
            ));
        }
    } else if opened.mode.is_nil() {
        s.flags |= FMODE_WRITABLE;
    }
    if let Some(string) = &string
        && s.flags & FMODE_TRUNC != 0
    {
        string.text.lock().keep(0..0);
    }
    s.enc = match &string {
        Some(string) if args.len() == 1 => Some(string.text.lock().encoding()),
        _ => opened.encs.enc,
    };
    s.string = string;
    s.pos = 0;
    s.lineno = 0;
    if s.flags & FMODE_SETENC_BY_BOM != 0 {
        encoding_by_bom(&mut s);
    }
    // Set and never cleared: a stream that `reopen` gives a narrower mode is
    // narrowed by its own flags.
    for (way, flag) in [
        (&io.readable, FMODE_READABLE),
        (&io.writable, FMODE_WRITABLE),
    ] {
        way.fetch_or(s.flags & flag != 0, Ordering::Relaxed);
    }
    Ok(())
}

/// The stream `StringIO.new` makes of no argument or of a String alone,
/// which is nearly every one and which nothing can refuse.
fn plain_stream(args: &[RubyValue]) -> Option<Stream> {
    let external = encoding::default_external();
    let (string, enc) = match args {
        [] => (Backing::of(&text(b"", external)).ok()?, None),
        [RubyValue::Str(given)] => {
            let enc = given.lock().encoding();
            (Backing::of(&args[0]).ok()?, Some(enc))
        }
        _ => return None,
    };
    let flags = match string.is_frozen() {
        true => FMODE_READABLE,
        false => FMODE_READWRITE,
    };
    external.ascii_compatible().then_some(Stream {
        string: Some(string),
        enc,
        pos: 0,
        lineno: 0,
        flags,
    })
}

/// `StringIO.new`, with the frame `initialize` has in a backtrace.
fn construct(args: &[RubyValue]) -> Result<RubyValue, Signal> {
    if let Some(stream) = plain_stream(args) {
        return Ok(RubyValue::Object(Arc::new(RStringIO {
            readable: AtomicBool::new(true),
            writable: AtomicBool::new(stream.flags & FMODE_WRITABLE != 0),
            stream: Mutex::new(Some(Arc::new(Mutex::new(stream)))),
            frozen: AtomicBool::new(false),
        })));
    }
    let io = allocate();
    let initialize = Symbol::intern("initialize");
    crate::dispatch::with_c_frame_ids(STRINGIO_CLASS, initialize, '#', || {
        initialize_with(&io, args).map(|()| RubyValue::Nil)
    })?;
    Ok(io)
}

fn initialize_with(recv: &RubyValue, args: &[RubyValue]) -> Result<(), Signal> {
    let fresh = Stream {
        string: None,
        enc: None,
        pos: 0,
        lineno: 0,
        flags: 0,
    };
    let fresh = || Arc::new(Mutex::new(fresh));
    io_of(recv).stream.lock().get_or_insert_with(fresh);
    init(recv, args)
}

/// `strio_copy`.
fn copy_from(recv: &RubyValue, orig: &RubyValue) -> Result<(), Signal> {
    let mut from = payload(orig);
    if native(&from).is_none() {
        let to_strio = Symbol::intern("to_strio");
        if !crate::dispatch::responds_to_value(orig, to_strio, true) {
            return Err(crate::builtins::no_implicit(orig, "StringIO"));
        }
        from = payload(&crate::dispatch::send_value(orig, to_strio, &[], None)?);
    }
    let Some(from) = native(&from) else {
        let class = crate::builtins::class_name_of(orig);
        return Err(crate::builtins::type_error!(
            "can't convert {class} to StringIO ({class}#to_strio gives {})",
            crate::builtins::class_name_of(&from)
        ));
    };
    if std::ptr::eq(io_of(recv), from) {
        return Ok(());
    }
    check_frozen(recv)?;
    from.stream()?;
    io_of(recv).share(from);
    Ok(())
}

/// `set_encoding_by_bom`: the encoding a byte order mark names, with the
/// position left after the mark. Without one the String's own is used.
fn encoding_by_bom(s: &mut Stream) {
    let found = s
        .string
        .as_ref()
        .and_then(|b| encoding::self_describing_bom(b.text.lock().bytes()));
    if let (Some((enc, len)), Some(string)) = (found, &s.string) {
        s.pos = len;
        if s.flags & FMODE_WRITABLE != 0 {
            string.text.lock().set_encoding(enc);
        }
    }
    s.enc = found.map(|(enc, _)| enc);
}

// ---- reading ----

/// `strio_getc`.
fn getc(recv: &RubyValue) -> Result<RubyValue, Signal> {
    let shared = readable(recv)?;
    let s = &mut *shared.lock();
    let Some(string) = s.string.as_ref().map(|string| string.text.lock()) else {
        return Ok(RubyValue::Nil);
    };
    let pos = s.pos;
    if pos >= string.bytesize() {
        return Ok(RubyValue::Nil);
    }
    let enc = s.enc.unwrap_or(string.encoding());
    let len = char_len(&string.bytes()[pos..], enc);
    s.pos += len;
    Ok(part(&string, pos..pos + len, enc))
}

fn getbyte(recv: &RubyValue) -> Result<Option<u8>, Signal> {
    let shared = readable(recv)?;
    let mut s = shared.lock();
    let byte = s
        .string
        .as_ref()
        .and_then(|string| string.text.lock().getbyte(s.pos));
    if byte.is_some() {
        s.pos += 1;
    }
    Ok(byte)
}

/// What `gets` and its kin were asked for.
struct Line {
    /// `None` reads to the end; an empty one reads a paragraph.
    sep: Option<Cow<'static, [u8]>>,
    limit: i64,
    chomp: bool,
}

impl Line {
    /// What no argument asks for, unless `$/` or the encoding of the stream
    /// makes it more than one newline byte.
    fn plain(shared: &Shared) -> Option<Line> {
        let narrow = |enc: EncodingId| enc.ascii_compatible();
        let plain = !crate::globals::record_separator_assigned()
            && shared.lock().encoding().is_none_or(narrow);
        plain.then_some(Line {
            sep: Some(Cow::Borrowed(b"\n")),
            limit: -1,
            chomp: false,
        })
    }

    /// `prepare_getline_args`.
    fn parse(recv: &RubyValue, args: &[RubyValue]) -> Result<Line, Signal> {
        if args.is_empty()
            && let Some(line) = Line::plain(&readable(recv)?)
        {
            return Ok(line);
        }
        let (opts, args) = peel_keywords(args, 0);
        check_arity(args.len(), 0, Some(2))?;
        let mut limit = -1;
        // `None` stands for `$/`, which is nearly always the plain newline.
        let mut sep = None;
        match args {
            [] => {}
            [one] => match convert::check_to_str(one)? {
                _ if one.is_nil() => sep = Some(RubyValue::Nil),
                Some(s) => sep = Some(s),
                None => limit = convert::to_index(one)?,
            },
            [rs, lim, ..] => {
                sep = Some(match rs {
                    RubyValue::Nil => RubyValue::Nil,
                    _ => convert::to_str(rs)?,
                });
                if !lim.is_nil() {
                    limit = convert::to_index(lim)?;
                }
            }
        }
        let respect_chomp = args.is_empty() || !args[0].is_nil();
        let is_default = sep.is_none();
        // An unassigned `$/` is a newline, and needs no lookup.
        let sep = sep.or_else(|| {
            crate::globals::record_separator_assigned().then(|| crate::globals::global_get(0, "$/"))
        });
        let shared = readable(recv)?;
        let sep = match &sep {
            None => {
                let wide = shared
                    .lock()
                    .encoding()
                    .filter(|enc| !enc.ascii_compatible());
                let newline = wide.and_then(|enc| enc.encode_code(u32::from('\n')));
                Some(newline.map_or(Cow::Borrowed(&b"\n"[..]), Cow::Owned))
            }
            Some(RubyValue::Str(rs)) => Some(Cow::Owned(separator(
                &shared.lock(),
                &rs.lock(),
                is_default,
            )?)),
            _ => None,
        };
        let mut chomp = false;
        if opts.is_some() {
            crate::builtins::kw_check_unknown(opts, &["chomp"])?;
            let asked = crate::builtins::kw_take(opts, "chomp");
            chomp = respect_chomp && asked.is_some_and(|v| v.truthy());
        }
        Ok(Line { sep, limit, chomp })
    }

    fn refuse_zero(&self, name: &str) -> Result<(), Signal> {
        match self.limit {
            0 => Err(arg_error!("invalid limit: 0 for {name}")),
            _ => Ok(()),
        }
    }

    /// `getline_limit_end`: where the limit ends `bytes`, never inside a
    /// character.
    fn limited(&self, bytes: &[u8], enc: EncodingId) -> usize {
        match usize::try_from(self.limit) {
            Ok(limit) if limit > 0 && limit < bytes.len() => {
                right_char_head(bytes, limit, enc).min(bytes.len())
            }
            _ => bytes.len(),
        }
    }

    /// The next line's bytes within `rest`, and how much of `rest` it used.
    /// `None` is a paragraph read that found only newlines.
    fn find(&self, rest: &[u8], enc: EncodingId) -> Option<(Range<usize>, usize)> {
        let mut end = self.limited(rest, enc);
        let mut width = 0;
        match self.sep.as_deref() {
            None => {
                if self.chomp {
                    width = newline_width(&rest[..end]);
                }
            }
            Some([]) => {
                let start = rest.iter().position(|b| *b != b'\n')?;
                let body = &rest[start..];
                let mut end = self.limited(body, enc);
                if let Some(at) = memchr::memmem::find(&body[..end], b"\n\n") {
                    end = at + 2;
                    width = if self.chomp { 2 } else { 0 };
                }
                let after = body[end..].iter().take_while(|b| **b == b'\n').count();
                return Some((start..start + end - width, start + end + after));
            }
            Some([byte]) => {
                let bytes = &rest[..end];
                let mut from = 0;
                while let Some(at) = memchr::memchr(*byte, &bytes[from..]).map(|i| from + i) {
                    from = right_char_head(bytes, at, enc);
                    if from == at {
                        end = at + 1;
                        if self.chomp {
                            width = 1 + usize::from(at > 0 && bytes[at - 1] == b'\r');
                        }
                        break;
                    }
                    if from >= end {
                        break;
                    }
                }
            }
            Some(sep) => {
                let bytes = &rest[..end];
                let at = memchr::memmem::find_iter(bytes, sep)
                    .find(|at| enc.char_head(bytes, *at) == *at);
                if let Some(at) = at {
                    end = at + sep.len();
                    width = if self.chomp { sep.len() } else { 0 };
                }
            }
        }
        Some((0..end - width, end))
    }

    /// `strio_getline`.
    fn next(&self, shared: &Shared) -> RubyValue {
        let s = &mut *shared.lock();
        let Some(string) = s.string.as_ref().map(|string| string.text.lock()) else {
            return RubyValue::Nil;
        };
        let pos = s.pos;
        if pos >= string.bytesize() {
            return RubyValue::Nil;
        }
        let enc = s.enc.unwrap_or(string.encoding());
        let Some((line, used)) = self.find(&string.bytes()[pos..], enc) else {
            s.pos = string.bytesize();
            return RubyValue::Nil;
        };
        s.pos += used;
        s.lineno += 1;
        part(&string, pos + line.start..pos + line.end, enc)
    }
}

/// The separator as the stream's encoding spells it.
fn separator(s: &Stream, rs: &StrBuf, is_default: bool) -> Result<Vec<u8>, Signal> {
    let plain = || Ok(rs.bytes().to_vec());
    if s.string.is_none() {
        return plain();
    }
    let Some(enc) = s.encoding().filter(|enc| *enc != rs.encoding()) else {
        return plain();
    };
    if rs.ascii_only() && (rs.is_empty() || enc.ascii_compatible()) {
        return plain();
    }
    if is_default {
        return Ok(enc.encode_code(u32::from('\n')).unwrap_or(b"\n".to_vec()));
    }
    Err(arg_error!(
        "encoding mismatch: {} IO with {} RS",
        enc.name(),
        rs.encoding().name()
    ))
}

/// `chomp_newline_width`.
fn newline_width(line: &[u8]) -> usize {
    match line {
        [.., b'\r', b'\n'] => 2,
        [.., b'\n'] => 1,
        _ => 0,
    }
}

fn each_line(
    recv: &RubyValue,
    name: &str,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let p = crate::builtins::block_or_enum!(recv, name, args, block);
    let line = Line::parse(recv, args)?;
    line.refuse_zero("each_line")?;
    loop {
        match line.next(&readable(recv)?) {
            RubyValue::Nil => return Ok(recv.clone()),
            text => p.call(&[text])?,
        };
    }
}

/// `strio_readbuf`: the String a read is to fill, if one was passed.
fn read_buffer(recv: &RubyValue, v: Option<&RubyValue>) -> Result<Option<Backing>, Signal> {
    let Some(v) = v.filter(|v| !v.is_nil()) else {
        return Ok(None);
    };
    let buffer = Backing::of(v)?;
    check_frozen(&buffer.value)?;
    let shared = stream(recv)?;
    let own = shared.lock().string.clone();
    match own.is_some_and(|own| Arc::ptr_eq(&own.text, &buffer.text)) {
        true => Err(arg_error!("cannot read into the underlying string")),
        false => Ok(Some(buffer)),
    }
}

/// `strio_read`.
fn read(recv: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    if args.is_empty() {
        let shared = readable(recv)?;
        let s = &mut *shared.lock();
        let Some(string) = s.string.as_ref().map(|string| string.text.lock()) else {
            return Ok(RubyValue::Nil);
        };
        let enc = s.enc.unwrap_or(string.encoding());
        let start = s.pos.min(string.bytesize());
        s.pos = s.pos.max(string.bytesize());
        return Ok(part(&string, start..string.bytesize(), enc));
    }
    check_arity(args.len(), 0, Some(2))?;
    let asked = match args.first().filter(|v| !v.is_nil()) {
        None => {
            readable(recv)?;
            None
        }
        Some(v) => match convert::to_index(v)? {
            n if n < 0 => return Err(arg_error!("negative length {n} given")),
            n => Some(n as usize),
        },
    };
    let buffer = read_buffer(recv, args.get(1))?;
    let shared = readable(recv)?;
    let s = &mut *shared.lock();
    let fill = |bytes: &[u8], enc: Option<EncodingId>| {
        let buffer = buffer.as_ref()?;
        let mut to = buffer.text.lock();
        let enc = enc.unwrap_or(to.encoding());
        to.replace_bytes(bytes.to_vec(), enc);
        Some(buffer.value.clone())
    };
    let Some(string) = &s.string else {
        // Only a read of a length looks at the buffer before it gives up.
        return Ok(match asked {
            None => RubyValue::Nil,
            Some(len) => {
                let empty = fill(b"", None);
                match len {
                    0 => empty.unwrap_or_else(|| text(b"", encoding::ASCII_8BIT)),
                    _ => RubyValue::Nil,
                }
            }
        });
    };
    let string = string.text.lock();
    let enc = s.enc.unwrap_or(string.encoding());
    let rest = string.bytesize().saturating_sub(s.pos);
    if rest == 0 {
        return Ok(match asked {
            None => fill(b"", Some(enc)).unwrap_or_else(|| text(b"", enc)),
            Some(len) => {
                let empty = fill(b"", None);
                match len {
                    0 => empty.unwrap_or_else(|| text(b"", encoding::ASCII_8BIT)),
                    _ => RubyValue::Nil,
                }
            }
        });
    }
    let len = asked.map_or(rest, |n| n.min(rest));
    let span = s.pos..s.pos + len;
    s.pos = span.end;
    // A length counts bytes, so it can end inside a character: what it reads
    // is binary, and a buffer keeps the encoding it had.
    let kept = asked.is_none().then(|| string.encoding());
    let filled = fill(&string.bytes()[span.clone()], kept);
    Ok(filled.unwrap_or_else(|| {
        let enc = if asked.is_some() {
            encoding::ASCII_8BIT
        } else {
            enc
        };
        part(&string, span, enc)
    }))
}

/// `strio_pread`: a read that leaves the position alone.
fn pread(recv: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    check_arity(args.len(), 2, Some(3))?;
    let len = convert::to_index(&args[0])?;
    let Ok(len) = usize::try_from(len) else {
        return Err(arg_error!(
            "negative string size (or size too big): {}",
            args[0].to_display_string()
        ));
    };
    let offset = convert::to_index(&args[1])?;
    let buffer = read_buffer(recv, args.get(2))?;
    let shared = readable_for_query(recv)?;
    let Ok(offset) = usize::try_from(offset) else {
        return Err(invalid_argument(&format!(
            "pread: Invalid offset argument: {}",
            args[1].to_display_string()
        )));
    };
    if len == 0 {
        return Ok(match buffer {
            None => text(b"", encoding::ASCII_8BIT),
            Some(buffer) => {
                buffer.text.lock().keep(0..0);
                buffer.value
            }
        });
    }
    let s = shared.lock();
    let Some(string) = s.string.as_ref().filter(|_| !s.outside(offset)) else {
        drop(s);
        return Err(end_of_file());
    };
    let string = string.text.lock();
    let out = substr(&string, offset, len, encoding::ASCII_8BIT);
    Ok(match (buffer, &out) {
        (Some(buffer), RubyValue::Str(read)) => {
            let read = read.lock().bytes().to_vec();
            buffer.text.lock().replace_bytes(read, encoding::ASCII_8BIT);
            buffer.value
        }
        _ => out,
    })
}

// ---- pushing back ----

/// `strio_unget_bytes`: put `data` in front of the position, over what was
/// there, and grow the String at the front when there is not enough room.
fn unget(s: &mut Stream, data: &[u8]) -> Result<(), Signal> {
    let Some(string) = &s.string else {
        return Ok(());
    };
    let mut string = string.text.lock();
    if data.len() > s.pos {
        let enc = string.encoding();
        let room = s.pos.min(string.bytesize());
        string.splice(0..room, data, enc);
        s.pos = 0;
    } else {
        let pos = s.pos - data.len();
        overwrite(&mut string, pos, data)?;
        s.pos = pos;
    }
    Ok(())
}

/// The stream of an `unget`, or `None` when it has no String to change.
fn ungettable(recv: &RubyValue) -> Result<Option<Shared>, Signal> {
    let shared = readable(recv)?;
    let s = shared.lock();
    s.check_modifiable()?;
    let usable = s.string.is_some();
    drop(s);
    Ok(usable.then_some(shared))
}

fn ungetc(recv: &RubyValue, c: &RubyValue) -> Result<(), Signal> {
    let Some(shared) = ungettable(recv)?.filter(|_| !c.is_nil()) else {
        return Ok(());
    };
    let string_encoding = |s: &Stream| s.string.as_ref().map(|b| b.text.lock().encoding());
    if matches!(c, RubyValue::Int(_) | RubyValue::BigInt(_)) {
        let code = i64::from(convert::to_c_int(c)?);
        let mut s = shared.lock();
        let Some(enc) = string_encoding(&s) else {
            return Ok(());
        };
        let bytes = encoding::encode_codepoint(code, enc).map_err(|e| match e {
            MbCodepointError::OutOfRange => range_error!("{} out of char range", code as u32),
            MbCodepointError::InvalidCodepoint => {
                range_error!("invalid codepoint 0x{code:X} in {}", enc.name())
            }
        })?;
        return unget(&mut s, &bytes);
    }
    let c = convert::to_rstr(c)?;
    let Some(shared) = ungettable(recv)? else {
        return Ok(());
    };
    let mut s = shared.lock();
    let Some(enc) = string_encoding(&s) else {
        return Ok(());
    };
    let given = c.lock().clone();
    let given = match enc {
        encoding::ASCII_8BIT => given,
        _ => converted(&given, enc).unwrap_or(given),
    };
    match given.is_empty() {
        true => Ok(()),
        false => unget(&mut s, given.bytes()),
    }
}

fn ungetbyte(recv: &RubyValue, c: &RubyValue) -> Result<(), Signal> {
    if ungettable(recv)?.is_none() || c.is_nil() {
        return Ok(());
    }
    let bytes = match c {
        RubyValue::Int(n) => vec![*n as u8],
        RubyValue::BigInt(_) => {
            let low = [RubyValue::Int(0xff)];
            let low = crate::dispatch::send_value(c, Symbol::intern("&"), &low, None)?;
            vec![convert::to_index(&low)? as u8]
        }
        _ => convert::to_rstr(c)?.lock().bytes().to_vec(),
    };
    if let Some(shared) = ungettable(recv)?.filter(|_| !bytes.is_empty()) {
        unget(&mut shared.lock(), &bytes)?;
    }
    Ok(())
}

// ---- writing ----

/// Whether `recv` is a StringIO whose `write` nobody replaced, so that a
/// call of it can be skipped.
fn writes_itself(recv: &RubyValue) -> bool {
    native(recv).is_some()
        && !crate::runtime_meta::class_maybe_patched(STRINGIO_CLASS)
        && !crate::runtime_meta::singletons_may_answer(crate::runtime_meta::is_live(), recv)
}

/// [`write`] for the common case: text in the stream's own ASCII-compatible
/// encoding, for the end of a String, and then `after`, which is ASCII.
/// `None` has written nothing and leaves the call, and its errors, to
/// [`write`].
fn append(recv: &RubyValue, given: &RStr, after: &'static str) -> Option<usize> {
    let io = native(recv).filter(|io| !io.is_frozen() && io.writable.load(Ordering::Relaxed))?;
    let shared = io.stream.lock().clone()?;
    let s = &mut *shared.lock();
    let string = s.string.as_ref()?;
    if s.flags & (FMODE_WRITABLE | FMODE_APPEND) != FMODE_WRITABLE
        || Arc::ptr_eq(given, &string.text)
        || string.is_frozen()
    {
        return None;
    }
    let given = given.lock();
    let mut to = string.text.lock();
    let enc = to.encoding();
    if s.pos != to.bytesize()
        || given.encoding() != enc
        || s.enc.is_some_and(|own| own != enc)
        || !enc.ascii_compatible()
    {
        return None;
    }
    to.push_buf(&given).ok()?;
    to.push_ascii(after);
    let len = given.bytesize() + after.len();
    s.pos += len;
    Some(len)
}

/// `strio_write`: one argument's worth, answering the bytes it became.
fn write(recv: &RubyValue, v: &RubyValue) -> Result<usize, Signal> {
    let given = as_string(v)?;
    if let Some(len) = append(recv, &given, "") {
        return Ok(len);
    }
    let shared = writable(recv)?;
    let mut s = shared.lock();
    let Some(string) = s.string.clone() else {
        return Ok(0);
    };
    // A stream can be written its own String, and one lock is not two.
    let own;
    let guard;
    let given: &StrBuf = if Arc::ptr_eq(&given, &string.text) {
        own = given.lock().clone();
        &own
    } else {
        guard = given.lock();
        &guard
    };
    let (binary, ascii) = (encoding::ASCII_8BIT, encoding::US_ASCII);
    let enc = s.enc.unwrap_or_else(|| string.text.lock().encoding());
    let from = given.encoding();
    let mut converted_text = None;
    if enc != from && enc != binary && enc != ascii {
        converted_text = converted(given, enc);
        if converted_text.is_none() && from != binary && from != ascii && !given.ascii_only() {
            let left = StrBuf::from_bytes(Vec::new(), enc);
            return Err(crate::builtins::string::encode::concat_incompat(
                &left, given,
            ));
        }
    }
    let data = converted_text.as_ref().unwrap_or(given);
    let len = data.bytesize();
    if len == 0 {
        return Ok(0);
    }
    s.check_modifiable()?;
    let mut to = string.text.lock();
    if s.flags & FMODE_APPEND != 0 {
        s.pos = to.bytesize();
    }
    if s.pos != to.bytesize() {
        overwrite(&mut to, s.pos, data.bytes())?;
    } else {
        let raw;
        let data = if enc == binary || from == binary {
            raw = StrBuf::from_bytes(data.bytes().to_vec(), enc);
            &raw
        } else {
            data
        };
        if to.push_buf(data).is_err() {
            return Err(crate::builtins::string::encode::concat_incompat(&to, data));
        }
    }
    s.pos += len;
    Ok(len)
}

/// A call of the receiver's own `write`, which is what every other way to
/// write goes through: a subclass that defines one sees them all.
fn send_write(recv: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    if let [RubyValue::Str(given)] = args
        && writes_itself(recv)
        && let Some(len) = append(recv, given, "")
    {
        return Ok(RubyValue::Int(len as i64));
    }
    static SITE: CallSite = CallSite::new(FCALL);
    send_value_cached(&SITE, 0, recv, crate::symbol::wk::write(), args, None)
}

/// `rb_io_writev`: one call with every piece, or one call each for a `write`
/// that takes a single argument.
fn send_write_all(recv: &RubyValue, pieces: &[RubyValue]) -> Result<(), Signal> {
    if native(recv).is_none() || crate::runtime_meta::class_maybe_patched(STRINGIO_CLASS) {
        let name = [RubyValue::Symbol(crate::symbol::wk::write())];
        let method = crate::dispatch::send_value(recv, Symbol::intern("method"), &name, None)?;
        let arity = crate::dispatch::send_value(&method, Symbol::intern("arity"), &[], None)?;
        if matches!(arity, RubyValue::Int(1)) {
            for piece in pieces {
                send_write(recv, std::slice::from_ref(piece))?;
            }
            return Ok(());
        }
    }
    send_write(recv, pieces).map(drop)
}

/// One `puts` argument: an Array one element a line, `[...]` for an Array
/// inside itself, anything else through `to_s`.
fn put(recv: &RubyValue, v: &RubyValue, open: &mut Vec<usize>) -> Result<(), Signal> {
    let array = match v {
        RubyValue::Str(_) | RubyValue::Int(_) | RubyValue::Symbol(_) => None,
        RubyValue::Array(a) => Some(a.clone()),
        _ => match convert::check_to_ary(v)? {
            Some(RubyValue::Array(a)) => Some(a),
            _ => None,
        },
    };
    let line = match array {
        None => as_string(v)?,
        Some(a) => {
            let id = Arc::as_ptr(&a) as usize;
            if open.contains(&id) {
                crate::string_new("[...]".to_string())
            } else {
                open.push(id);
                let items = crate::value::collections::array_snapshot(&a);
                let done = items.iter().try_for_each(|item| put(recv, item, open));
                open.pop();
                return done;
            }
        }
    };
    let last = line.lock().bytes().last().copied();
    let after = if last == Some(b'\n') { "" } else { "\n" };
    if writes_itself(recv) && append(recv, &line, after).is_some() {
        return Ok(());
    }
    let newline = || RubyValue::Str(crate::string_new("\n".to_string()));
    match last {
        None => send_write(recv, &[newline()]).map(drop),
        Some(b'\n') => send_write(recv, &[RubyValue::Str(line)]).map(drop),
        Some(_) => send_write_all(recv, &[RubyValue::Str(line), newline()]),
    }
}

ruby_class! {
    StringIO = zeo_abi::STRINGIO_CLASS < zeo_abi::OBJECT_CLASS;
    include zeo_abi::ENUMERABLE_CLASS;
    include zeo_abi::IO_GENERIC_READABLE_MODULE;
    include zeo_abi::IO_GENERIC_WRITABLE_MODULE;

    allocate allocate;

    const VERSION = RubyValue::Str(crate::string_new("3.2.0".to_string()));
    const MAX_LENGTH = RubyValue::Int(i64::MAX);

    def self."new" allocs cfunc (_recv, *args, &block) {
        if block.is_some() {
            crate::builtins::warning::rb_warn(
                "StringIO::new() does not take block; use StringIO::open() instead",
            );
        }
        construct(args)
    }

    // The stream a block was given has no String and no direction left once
    // the block is over, however it ended.
    def self."open" cfunc (recv, *args, &block) {
        let io = match recv {
            RubyValue::Class(STRINGIO_CLASS) => construct(args)?,
            _ => crate::dispatch::send_value(recv, Symbol::intern("new"), args, None)?,
        };
        let Some(RubyValue::Proc(p)) = block else {
            return Ok(io);
        };
        let out = p.call(std::slice::from_ref(&io));
        if let Some(Ok(shared)) = native(&payload(&io)).map(RStringIO::stream) {
            let mut s = shared.lock();
            s.string = None;
            s.flags &= !FMODE_READWRITE;
        }
        out
    }

    private def "initialize" cfunc (recv, *args) {
        initialize_with(recv, args)?;
        Ok(recv.clone())
    }

    private def "initialize_copy" (recv, orig) {
        copy_from(recv, orig)?;
        Ok(recv.clone())
    }

    def "reopen" cfunc (recv, *args) {
        check_frozen(recv)?;
        match args {
            [one] if !matches!(one, RubyValue::Str(_)) => copy_from(recv, one)?,
            _ => init(recv, args)?,
        }
        Ok(recv.clone())
    }

    def "string" (recv) {
        let s = stream(recv)?;
        let s = s.lock();
        Ok(s.string.as_ref().map_or(RubyValue::Nil, |b| b.value.clone()))
    }
    def "string=" (recv, arg) {
        check_frozen(recv)?;
        let string = Backing::of(arg)?;
        let shared = stream_mut(recv)?;
        let mut s = shared.lock();
        s.flags = if string.is_frozen() { FMODE_READABLE } else { FMODE_READWRITE };
        s.pos = 0;
        s.lineno = 0;
        let value = string.value.clone();
        s.string = Some(string);
        Ok(value)
    }

    def "lineno" (recv) {
        Ok(RubyValue::Int(stream(recv)?.lock().lineno))
    }
    def "lineno=" (recv, arg) {
        readable(recv)?;
        let n = convert::to_index(arg)?;
        readable(recv)?.lock().lineno = n;
        Ok((*arg).clone())
    }

    def "binmode" (recv) {
        let shared = stream_mut(recv)?;
        let can_write = io_of(recv).is_writable(&shared);
        let mut s = shared.lock();
        s.enc = Some(encoding::ASCII_8BIT);
        if let Some(string) = s.string.as_ref().filter(|_| can_write) {
            string.text.lock().set_encoding(encoding::ASCII_8BIT);
        }
        Ok(recv.clone())
    }

    def "close" (recv) {
        stream_mut(recv)?;
        let io = io_of(recv);
        io.readable.store(false, Ordering::Relaxed);
        io.writable.store(false, Ordering::Relaxed);
        Ok(RubyValue::Nil)
    }
    def "close_read" (recv) {
        if stream_mut(recv)?.lock().flags & FMODE_READABLE == 0 {
            return Err(io_error!("closing non-duplex IO for reading"));
        }
        io_of(recv).readable.store(false, Ordering::Relaxed);
        Ok(RubyValue::Nil)
    }
    def "close_write" (recv) {
        if stream_mut(recv)?.lock().flags & FMODE_WRITABLE == 0 {
            return Err(io_error!("closing non-duplex IO for writing"));
        }
        io_of(recv).writable.store(false, Ordering::Relaxed);
        Ok(RubyValue::Nil)
    }
    def "closed?" (recv) {
        Ok(RubyValue::Bool(io_of(recv).is_closed(&stream(recv)?)))
    }
    def "closed_read?" (recv) {
        Ok(RubyValue::Bool(!io_of(recv).is_readable(&stream(recv)?)))
    }
    def "closed_write?" (recv) {
        Ok(RubyValue::Bool(!io_of(recv).is_writable(&stream(recv)?)))
    }

    def "eof?" | "eof" (recv) {
        Ok(RubyValue::Bool(readable_for_query(recv)?.lock().at_end()))
    }

    // What an IO answers about its descriptor, from a stream with none.
    def "fcntl" cfunc (recv, *_args) {
        stream(recv)?;
        Err(crate::builtins::not_impl_error!(
            "fcntl() function is unimplemented on this machine"
        ))
    }
    def "flush" (recv) {
        stream(recv)?;
        Ok(recv.clone())
    }
    def "fsync" (recv) {
        stream(recv)?;
        Ok(RubyValue::Int(0))
    }
    def "fileno" (recv) {
        stream(recv)?;
        Ok(RubyValue::Nil)
    }
    def "pid" (recv) {
        stream(recv)?;
        Ok(RubyValue::Nil)
    }
    def "isatty" | "tty?" (recv) {
        stream(recv)?;
        Ok(RubyValue::Bool(false))
    }
    def "sync" (recv) {
        stream(recv)?;
        Ok(RubyValue::Bool(true))
    }
    def "sync=" (recv, arg) {
        stream(recv)?;
        Ok((*arg).clone())
    }

    def "pos" | "tell" (recv) {
        Ok(RubyValue::Int(stream(recv)?.lock().pos as i64))
    }
    def "pos=" (recv, arg) {
        let n = convert::to_index(arg)?;
        let shared = stream_mut(recv)?;
        shared.lock().pos = usize::try_from(n).map_err(|_| invalid_argument(""))?;
        Ok((*arg).clone())
    }
    def "rewind" (recv) {
        let shared = stream_mut(recv)?;
        let mut s = shared.lock();
        s.pos = 0;
        s.lineno = 0;
        Ok(RubyValue::Int(0))
    }
    def "seek" cfunc (recv, amount, whence?) {
        let amount = convert::to_index(amount)?;
        let whence = match whence {
            None | Some(RubyValue::Nil) => 0,
            Some(RubyValue::Symbol(s)) if s.name_str() == "SET" => 0,
            Some(RubyValue::Symbol(s)) if s.name_str() == "CUR" => 1,
            Some(RubyValue::Symbol(s)) if s.name_str() == "END" => 2,
            Some(v) => convert::to_index(v)?,
        };
        let shared = stream_mut(recv)?;
        if io_of(recv).is_closed(&shared) {
            return Err(io_error!("closed stream"));
        }
        let mut s = shared.lock();
        let from = match whence {
            0 => 0,
            1 => s.pos,
            2 => s.string.as_ref().map_or(0, Backing::len),
            _ => return Err(invalid_argument("invalid whence")),
        };
        let at = i64::try_from(from).ok().and_then(|from| from.checked_add(amount));
        s.pos = at
            .and_then(|at| usize::try_from(at).ok())
            .ok_or_else(|| invalid_argument(""))?;
        Ok(RubyValue::Int(0))
    }

    def "each" cfunc (recv, *args, &block) {
        each_line(recv, "each", args, block)
    }
    def "each_line" cfunc (recv, *args, &block) {
        each_line(recv, "each_line", args, block)
    }
    def "each_byte" (recv, &block) {
        let p = crate::builtins::block_or_enum!(recv, __args, block);
        while let Some(byte) = getbyte(recv)? {
            p.call(&[RubyValue::Int(i64::from(byte))])?;
        }
        Ok(recv.clone())
    }
    def "each_char" (recv, &block) {
        let p = crate::builtins::block_or_enum!(recv, __args, block);
        loop {
            match getc(recv)? {
                RubyValue::Nil => return Ok(recv.clone()),
                c => p.call(&[c])?,
            };
        }
    }
    def "each_codepoint" (recv, &block) {
        let p = crate::builtins::block_or_enum!(recv, __args, block);
        let enc = readable(recv)?.lock().encoding();
        loop {
            let shared = readable(recv)?;
            let mut s = shared.lock();
            let (Some(string), Some(enc)) = (s.string.clone().filter(|_| !s.at_end()), enc) else {
                return Ok(recv.clone());
            };
            let c = enc.char_at(&string.text.lock().bytes()[s.pos..]);
            let Some(code) = c.code else {
                return Err(arg_error!("invalid byte sequence in {}", enc.name()));
            };
            s.pos += c.len;
            drop(s);
            p.call(&[RubyValue::Int(i64::from(code))])?;
        }
    }

    def "getc" (recv) {
        getc(recv)
    }
    def "getbyte" (recv) {
        Ok(getbyte(recv)?.map_or(RubyValue::Nil, |b| RubyValue::Int(i64::from(b))))
    }
    def "ungetc" (recv, arg) {
        ungetc(recv, arg)?;
        Ok(RubyValue::Nil)
    }
    def "ungetbyte" (recv, arg) {
        ungetbyte(recv, arg)?;
        Ok(RubyValue::Nil)
    }

    def "gets" cfunc (recv, *args) {
        if args.is_empty() {
            let shared = readable(recv)?;
            if let Some(line) = Line::plain(&shared) {
                let line = line.next(&shared);
                crate::globals::set_last_line(&line);
                return Ok(line);
            }
        }
        let line = Line::parse(recv, args)?;
        let shared = readable(recv)?;
        if line.limit != 0 {
            let line = line.next(&shared);
            crate::globals::set_last_line(&line);
            return Ok(line);
        }
        let s = shared.lock();
        match (&s.string, s.encoding()) {
            (Some(_), Some(enc)) => Ok(text(b"", enc)),
            _ => Ok(RubyValue::Nil),
        }
    }
    def "readlines" cfunc (recv, *args) {
        let line = Line::parse(recv, args)?;
        line.refuse_zero("readlines")?;
        let shared = readable(recv)?;
        let lines = std::iter::from_fn(|| Some(line.next(&shared)).filter(|line| !line.is_nil()));
        Ok(RubyValue::Array(crate::array_new(lines.collect())))
    }
    def "read" cfunc (recv, *args) {
        read(recv, args)
    }
    def "pread" cfunc (recv, *args) {
        pread(recv, args)
    }

    def "write" cfunc (recv, *args) {
        let mut len = 0;
        for v in args {
            len += write(recv, v)?;
        }
        Ok(RubyValue::Int(len as i64))
    }
    def "putc" (recv, arg) {
        let c = match arg {
            RubyValue::Str(s) => s.lock().char_substr(0, 1),
            _ => {
                let byte = convert::to_index(arg)? as u8;
                Some(StrBuf::from_bytes(vec![byte], encoding::ASCII_8BIT))
            }
        };
        let shared = writable(recv)?;
        shared.lock().check_modifiable()?;
        if let Some(c) = c {
            write(recv, &RubyValue::Str(string_wrap(c)))?;
        }
        Ok((*arg).clone())
    }

    def "size" | "length" (recv) {
        let s = stream(recv)?;
        let len = s.lock().string.as_ref().map_or(0, Backing::len);
        Ok(RubyValue::Int(len as i64))
    }
    def "truncate" (recv, arg) {
        let len = convert::to_index(arg)?;
        let string = writable(recv)?.lock().string.clone();
        let len = usize::try_from(len).map_err(|_| invalid_argument("negative length"))?;
        // CRuby answers a bare C zero for a stream with no String, and that
        // is `false`.
        let Some(string) = string else {
            return Ok(RubyValue::Bool(false));
        };
        check_frozen(&string.value)?;
        let mut text = string.text.lock();
        match len > text.bytesize() {
            true => pad(&mut text, len)?,
            false => text.keep(0..len),
        }
        Ok(RubyValue::Int(0))
    }

    def "external_encoding" (recv) {
        let enc = stream(recv)?.lock().encoding();
        Ok(enc.map_or(RubyValue::Nil, crate::builtins::encoding::encoding_value))
    }
    def "internal_encoding" (_recv) {
        Ok(RubyValue::Nil)
    }
    def "set_encoding" cfunc (recv, *args) {
        let (_, args) = peel_keywords(args, 1);
        check_arity(args.len(), 1, Some(2))?;
        let refuse_closed = || match io_of(recv).is_closed(&stream_mut(recv)?) {
            true => Err(io_error!("closed stream")),
            false => Ok(()),
        };
        refuse_closed()?;
        let enc = match &args[0] {
            RubyValue::Nil => Some(encoding::default_external()),
            named => named_encoding(named)?,
        };
        refuse_closed()?;
        let shared = stream(recv)?;
        let can_write = io_of(recv).is_writable(&shared);
        let mut s = shared.lock();
        s.enc = enc;
        if let Some(string) = s.string.clone().filter(|_| can_write) {
            drop(s);
            check_frozen(&string.value)?;
            string.text.lock().set_encoding(enc.unwrap_or(encoding::ASCII_8BIT));
        }
        Ok(recv.clone())
    }
    def "set_encoding_by_bom" (recv) {
        let shared = stream_mut(recv)?;
        let mut s = shared.lock();
        encoding_by_bom(&mut s);
        Ok(s.enc.map_or(RubyValue::Nil, crate::builtins::encoding::encoding_value))
    }
}

/// An encoding, its name, or the `ext:int` a mode string would hold.
fn named_encoding(v: &RubyValue) -> Result<Option<EncodingId>, Signal> {
    let spec = match v {
        RubyValue::Object(_) if convert::check_to_str(v)?.is_none() => {
            return crate::builtins::encoding::arg_encoding(v).map(Some);
        }
        _ => convert::to_rstr(v)?.lock().to_utf8_lossy().into_owned(),
    };
    if let Some(enc) = encoding::find(&spec) {
        return Ok(Some(enc));
    }
    let mode = RubyValue::Str(crate::string_new(format!("r:{spec}")));
    Ok(modeenc::open_mode(&mode, RubyValue::Nil, None)?.encs.enc2)
}

/// `IO::generic_readable`: the reads that are made of other reads.
mod generic_readable {
    use super::*;

    fn or_end_of_file(v: RubyValue) -> Result<RubyValue, Signal> {
        match v {
            RubyValue::Nil => Err(end_of_file()),
            v => Ok(v),
        }
    }

    fn send(recv: &RubyValue, name: &str, args: &[RubyValue]) -> Result<RubyValue, Signal> {
        crate::dispatch::send_value(recv, Symbol::intern(name), args, None)
    }

    ruby_module! {
        generic_readable = zeo_abi::IO_GENERIC_READABLE_MODULE;

        def "readchar" (recv) {
            or_end_of_file(send(recv, "getc", &[])?)
        }
        def "readbyte" (recv) {
            or_end_of_file(send(recv, "getbyte", &[])?)
        }
        def "readline" cfunc (recv, *args) {
            or_end_of_file(send(recv, "gets", args)?)
        }
        def "sysread" cfunc (recv, *args) {
            or_end_of_file(send(recv, "read", args)?)
        }
        def "readpartial" cfunc (recv, *args) {
            or_end_of_file(send(recv, "read", args)?)
        }
        def "read_nonblock" cfunc (recv, *args) {
            let (opts, args) = peel_keywords(args, 1);
            check_arity(args.len(), 1, Some(2))?;
            let io = payload(recv);
            if native(&io).is_none() {
                return Err(crate::builtins::wrong_arg_type(recv, "strio"));
            }
            match read(&io, args)? {
                RubyValue::Nil => match crate::builtins::kw_take(opts, "exception") {
                    Some(RubyValue::Bool(false)) => Ok(RubyValue::Nil),
                    _ => Err(end_of_file()),
                },
                read => Ok(read),
            }
        }
    }
}

/// `IO::generic_writable`: the writes that end in `write`.
mod generic_writable {
    use super::*;

    ruby_module! {
        generic_writable = zeo_abi::IO_GENERIC_WRITABLE_MODULE;

        def "<<" (recv, arg) {
            send_write(recv, std::slice::from_ref(arg))?;
            Ok(recv.clone())
        }
        // The arguments with `$,` between them and `$\` after, or `$_` when
        // there are none.
        def "print" cfunc (recv, *args) {
            let global = |name| crate::globals::global_get(0, name);
            let last_line;
            let args = if args.is_empty() {
                last_line = [global("$_")];
                &last_line
            } else {
                args
            };
            for (i, v) in args.iter().enumerate() {
                let between = global("$,");
                if i > 0 && !between.is_nil() {
                    send_write(recv, &[between])?;
                }
                send_write(recv, std::slice::from_ref(v))?;
            }
            let after = global("$\\");
            if !after.is_nil() {
                send_write(recv, &[after])?;
            }
            Ok(RubyValue::Nil)
        }
        def "printf" cfunc (recv, *args) {
            crate::builtins::kernel::printf_to(recv, args)
        }
        def "puts" cfunc (recv, *args) {
            if args.is_empty() {
                send_write(recv, &[RubyValue::Str(crate::string_new("\n".to_string()))])?;
            }
            for v in args {
                put(recv, v, &mut Vec::new())?;
            }
            Ok(RubyValue::Nil)
        }
        def "syswrite" (recv, arg) {
            send_write(recv, std::slice::from_ref(arg))
        }
        def "write_nonblock" cfunc (recv, *args) {
            let (_, args) = peel_keywords(args, 1);
            check_arity(args.len(), 1, Some(1))?;
            send_write(recv, args)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::string_new;

    fn s(text: &str) -> RubyValue {
        RubyValue::Str(string_new(text.to_string()))
    }
    fn text(v: &RubyValue) -> String {
        match v {
            RubyValue::Str(s) => s.lock().to_utf8_lossy().into_owned(),
            other => panic!("expected Str, got {other:?}"),
        }
    }
    /// `StringIO`'s `ruby_class!`-generated methods have mangled Rust idents, so
    /// the tests reach them through the registered instance/class tables.
    fn tbl() -> &'static crate::builtins::BuiltinClassTable {
        crate::builtins::registered_table(zeo_abi::STRINGIO_CLASS)
            .expect("StringIO is a registered builtin table")
    }
    fn im(name: &str) -> crate::builtins::BuiltinMethodFn {
        let t = tbl()
            .instance
            .as_ref()
            .expect("StringIO has instance methods");
        (t.lookup)(name).unwrap_or_else(|| panic!("StringIO#{name} is defined"))
    }
    fn cm(name: &str) -> crate::builtins::BuiltinMethodFn {
        let t = tbl().class.as_ref().expect("StringIO has class methods");
        (t.lookup)(name).unwrap_or_else(|| panic!("StringIO.{name} is defined"))
    }

    #[test]
    fn writes_then_string_matches_ruby() {
        let io = cm("new")(&RubyValue::Nil, &[], None).unwrap();
        // `puts` and `<<` ask the object for its `write`, which needs the class
        // registry; the programs in `test/stdlib/stringio` cover them.
        im("write")(&io, &[s("a"), s("\n")], None).unwrap();
        im("write")(&io, &[s("b")], None).unwrap();
        assert_eq!(text(&im("string")(&io, &[], None).unwrap()), "a\nb");
    }

    #[test]
    fn read_and_rewind_track_position() {
        let io = cm("new")(&RubyValue::Nil, &[s("hello")], None).unwrap();
        assert_eq!(
            text(&im("read")(&io, &[RubyValue::Int(3)], None).unwrap()),
            "hel"
        );
        assert_eq!(text(&im("read")(&io, &[], None).unwrap()), "lo");
        assert!(matches!(
            im("eof?")(&io, &[], None).unwrap(),
            RubyValue::Bool(true)
        ));
        im("rewind")(&io, &[], None).unwrap();
        assert_eq!(text(&im("read")(&io, &[], None).unwrap()), "hello");
    }

    #[test]
    fn gets_returns_lines_then_nil() {
        let io = cm("new")(&RubyValue::Nil, &[s("a\nb")], None).unwrap();
        assert_eq!(text(&im("gets")(&io, &[], None).unwrap()), "a\n");
        assert_eq!(text(&im("gets")(&io, &[], None).unwrap()), "b");
        assert!(matches!(
            im("gets")(&io, &[], None).unwrap(),
            RubyValue::Nil
        ));
    }

    /// A StringIO over BINARY content must hand the same bytes back. Decoding
    /// them as UTF-8 to answer a read replaced every non-UTF-8 byte with
    /// U+FFFD -- silent corruption, and the reason a gzip member could not
    /// survive a `StringIO` round-trip. Byte 0x8b is a gzip header byte and
    /// is not valid UTF-8 on its own, which is what makes it the case to pin.
    #[test]
    fn binary_content_survives_a_round_trip() {
        let raw: Vec<u8> = vec![0x1f, 0x8b, 0x08, 0x00, 0xc8];
        let binary = RubyValue::Str(crate::string_from_bytes(
            raw.clone(),
            crate::encoding::ASCII_8BIT,
        ));
        let io = cm("new")(&RubyValue::Nil, &[binary], None).unwrap();

        for method in ["string", "read"] {
            let got = im(method)(&io, &[], None).unwrap();
            let RubyValue::Str(s) = &got else {
                panic!("{method} should answer a String, got {got:?}");
            };
            assert_eq!(s.lock().bytes(), &raw[..], "{method} corrupted the bytes");
            assert_eq!(s.lock().encoding(), crate::encoding::ASCII_8BIT);
            im("rewind")(&io, &[], None).unwrap();
        }

        // `read(len)` is the one read CRuby answers in binary regardless, and
        // a byte count may land mid-character -- so it must not re-encode.
        let head = im("read")(&io, &[RubyValue::Int(2)], None).unwrap();
        let RubyValue::Str(head) = head else {
            panic!("read(2) should answer a String")
        };
        assert_eq!(head.lock().bytes(), &raw[..2]);

        // In a binary buffer every byte is its own character.
        im("rewind")(&io, &[], None).unwrap();
        let ch = im("getc")(&io, &[], None).unwrap();
        let RubyValue::Str(ch) = ch else {
            panic!("getc should answer a String")
        };
        assert_eq!(ch.lock().bytes(), &[0x1f]);
    }

    /// The other half of the same rule: a UTF-8 buffer keeps ITS encoding, and
    /// `getc` there walks whole characters rather than bytes.
    #[test]
    fn utf8_content_keeps_its_encoding_and_char_boundaries() {
        let io = cm("new")(
            &RubyValue::Nil,
            &[RubyValue::Str(string_new("\u{e9}a".to_string()))],
            None,
        )
        .unwrap();
        let ch = im("getc")(&io, &[], None).unwrap();
        let RubyValue::Str(ch) = ch else {
            panic!("getc should answer a String")
        };
        assert_eq!(ch.lock().bytes(), "\u{e9}".as_bytes());
        assert_eq!(ch.lock().encoding(), crate::encoding::UTF_8);
    }

    #[test]
    fn getc_reads_one_char_then_nil() {
        let io = cm("new")(&RubyValue::Nil, &[s("hé")], None).unwrap();
        assert_eq!(text(&im("getc")(&io, &[], None).unwrap()), "h");
        assert_eq!(text(&im("getc")(&io, &[], None).unwrap()), "é");
        assert!(matches!(
            im("getc")(&io, &[], None).unwrap(),
            RubyValue::Nil
        ));
    }

    #[test]
    fn seek_repositions_by_whence() {
        let io = cm("new")(&RubyValue::Nil, &[s("abcdef")], None).unwrap();
        im("seek")(&io, &[RubyValue::Int(2)], None).unwrap();
        assert_eq!(
            text(&im("read")(&io, &[RubyValue::Int(2)], None).unwrap()),
            "cd"
        );
        im("seek")(&io, &[RubyValue::Int(-1), RubyValue::Int(2)], None).unwrap();
        assert_eq!(text(&im("read")(&io, &[], None).unwrap()), "f");
    }

    #[test]
    fn readlines_collects_every_line() {
        let io = cm("new")(&RubyValue::Nil, &[s("a\nb\nc")], None).unwrap();
        let RubyValue::Array(a) = im("readlines")(&io, &[], None).unwrap() else {
            panic!("expected an Array")
        };
        let lines: Vec<String> = a.lock().iter().map(text).collect();
        assert_eq!(lines, vec!["a\n", "b\n", "c"]);
    }

    #[test]
    fn truncate_resizes_the_buffer() {
        let io = cm("new")(&RubyValue::Nil, &[s("hello world")], None).unwrap();
        im("truncate")(&io, &[RubyValue::Int(5)], None).unwrap();
        assert_eq!(text(&im("string")(&io, &[], None).unwrap()), "hello");
    }
}
