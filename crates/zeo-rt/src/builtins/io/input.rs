//! Reading. One buffer per stream, filled by one function, and every read
//! drawn from it -- files, pipes, sockets and standard input alike.
//!
//! The descriptor sits AHEAD of the position Ruby believes in by what the
//! buffer holds. [`super::with_file`] gives that back (a seek) before anything
//! else touches the descriptor; a pipe cannot take it back and keeps it.
//!
//! A stream that converts what it reads has a second buffer behind the first,
//! of converted characters ([`Converted`]). [`Source`] is the view the line
//! and character readers use, over whichever of the two applies.
//!
//! Waiting happens in one place, [`wait_io`], with no lock held: a signal, a
//! `Thread#kill`, `IO#timeout` and a `close` in another thread all end it.

use super::chars::{CharAt, char_at, codepoint, ends_partial, min_len, starts_char};
use super::*;
use crate::encoding::{EncodingId, TranscodeError, TranscodeOptions, TranscodeState};
use parking_lot::MutexGuard;

/// How much one refill asks for, CRuby's `IO_RBUF_CAPA_MIN`.
const READ_BUF: usize = 8192;

#[derive(Default)]
pub(super) struct ReadBuf {
    pub(super) data: Vec<u8>,
    /// How much of `data` has been handed out.
    pub(super) pos: usize,
    /// How many of the bytes at `pos` were pushed back by `#ungetbyte` rather
    /// than read. The descriptor never moved past them, so nothing may seek
    /// back over them.
    pub(super) unget: usize,
    /// Whether the descriptor is a regular file, which never blocks. Asked
    /// once.
    regular: Option<bool>,
    conv: Option<Box<Converted>>,
}

impl ReadBuf {
    /// Bytes held but not handed out.
    pub(super) fn pending(&self) -> usize {
        self.data.len() - self.pos
    }

    /// Whether converted characters are waiting, which a byte read would skip.
    pub(super) fn chars_pending(&self) -> bool {
        self.conv.as_ref().is_some_and(|c| c.data.len() > c.pos)
    }

    fn rest(&self) -> &[u8] {
        &self.data[self.pos..]
    }

    fn consume(&mut self, n: usize) {
        self.pos += n;
        self.unget = self.unget.saturating_sub(n);
        if self.pos == self.data.len() {
            self.data.clear();
            self.pos = 0;
        }
    }

    pub(super) fn push_back(&mut self, bytes: &[u8]) {
        let at = self.pos;
        self.unget += bytes.len();
        self.data.splice(at..at, bytes.iter().copied());
    }

    fn is_regular(&mut self, fd: libc::c_int) -> bool {
        *self.regular.get_or_insert_with(|| {
            // SAFETY: a zeroed `stat` for `fstat` to fill.
            unsafe {
                let mut st: libc::stat = std::mem::zeroed();
                libc::fstat(fd, &mut st) == 0
                    && matches!(st.st_mode & libc::S_IFMT, libc::S_IFREG | libc::S_IFDIR)
            }
        })
    }

    /// Give the read-ahead back to the descriptor. A pushed-back byte has no
    /// descriptor to go to and stays; so does everything a pipe holds.
    pub(super) fn unread(&mut self, fd: libc::c_int) {
        let ahead = self.pending() - self.unget;
        // SAFETY: a plain seek on an open descriptor.
        if ahead > 0 && unsafe { libc::lseek(fd, -(ahead as libc::off_t), libc::SEEK_CUR) } < 0 {
            return;
        }
        self.data.truncate(self.pos + self.unget);
        self.data.drain(..self.pos);
        self.pos = 0;
        self.conv = None;
    }
}

/// A stream's read buffer, held by one reader, who lets go of it to wait.
struct Input<'a> {
    io: &'a RIo,
    held: Option<MutexGuard<'a, ReadBuf>>,
}

impl<'a> Input<'a> {
    fn of(io: &'a RIo) -> Input<'a> {
        Input {
            io,
            held: Some(io.input()),
        }
    }

    fn unlocked<R>(&mut self, f: impl FnOnce() -> R) -> R {
        self.held = None;
        let answer = f();
        self.held = Some(self.io.input());
        answer
    }
}

impl std::ops::Deref for Input<'_> {
    type Target = ReadBuf;
    fn deref(&self) -> &ReadBuf {
        self.held.as_ref().expect("held outside `unlocked`")
    }
}

impl std::ops::DerefMut for Input<'_> {
    fn deref_mut(&mut self) -> &mut ReadBuf {
        self.held.as_mut().expect("held outside `unlocked`")
    }
}

/// Where `b` first is in `bytes`. The C library's own search, which reads
/// many bytes at a time.
fn memchr(b: u8, bytes: &[u8]) -> Option<usize> {
    // SAFETY: reads at most `bytes.len()` bytes of `bytes`.
    let hit = unsafe { libc::memchr(bytes.as_ptr().cast(), b.into(), bytes.len()) };
    (!hit.is_null()).then(|| hit as usize - bytes.as_ptr() as usize)
}

/// The converting half of a stream's input.
struct Converted {
    data: Vec<u8>,
    pos: usize,
    from: EncodingId,
    to: EncodingId,
    state: TranscodeState,
    /// A refusal met after some output: raised once that has been read.
    refused: Option<Signal>,
    /// A CR that ended the last chunk, which may be half of a CRLF.
    held_cr: bool,
    finished: bool,
}

impl Converted {
    fn new(e: &Encodings) -> Converted {
        let from = e.ext.unwrap_or_else(crate::encoding::default_external);
        let to = e.read();
        Converted {
            data: Vec::new(),
            pos: 0,
            from,
            to,
            state: TranscodeState::new(to),
            refused: None,
            held_cr: false,
            finished: false,
        }
    }

    /// Append `out`, with CR and CRLF folded to LF when asked.
    fn take_in(&mut self, out: Vec<u8>, universal: bool) {
        if self.pos == self.data.len() {
            self.data.clear();
            self.pos = 0;
        }
        if !universal || !self.to.ascii_compatible() {
            self.data.extend(out);
            return;
        }
        for b in out {
            let after_cr = std::mem::take(&mut self.held_cr);
            match b {
                b'\r' => {
                    if after_cr {
                        self.data.push(b'\n');
                    }
                    self.held_cr = true;
                }
                b'\n' => self.data.push(b'\n'),
                _ => {
                    if after_cr {
                        self.data.push(b'\n');
                    }
                    self.data.push(b);
                }
            }
        }
    }
}

/// `#timeout`, as the point in time an operation starting now ends at.
fn io_deadline(io: &RIo) -> Option<std::time::Instant> {
    let timeout = io.timeout.lock().clone();
    if timeout.is_nil() {
        return None;
    }
    let secs = crate::builtins::numeric::num_to_f64_unchecked(&timeout);
    crate::concurrency::poll::deadline(std::time::Duration::try_from_secs_f64(secs).ok())
}

/// Wait until `io` is ready for `events`. No lock may be held.
///
/// A fiber scheduler does the waiting when there is one. It is not told this
/// stream's `#timeout`; answering nothing is how it says the time is up.
pub(super) fn wait_io(io: &RIo, events: libc::c_short) -> Result<(), Signal> {
    let fd = io.fd()?;
    if let Some(scheduler) = crate::concurrency::scheduler::current_scheduler() {
        if super::wait::is_ready(fd, events) {
            return Ok(());
        }
        let events = super::wait::ruby_events(events);
        return match super::wait::through(&scheduler, io.value(), events, RubyValue::Nil)? {
            Some(_) => Ok(()),
            None => Err(timed_out()),
        };
    }
    let mut fds = [libc::pollfd {
        fd,
        events,
        revents: 0,
    }];
    let _listed = io.waiting.enter();
    let ready = crate::concurrency::poll::wait(&mut fds, io_deadline(io), || match io.raw_fd() {
        Some(now) if now == fd => Ok(()),
        _ => Err(io_error!("stream closed in another thread")),
    })
    .map_err(|e| io.os_error(&e, "poll"))??;
    match ready {
        true => Ok(()),
        false => Err(timed_out()),
    }
}

fn timed_out() -> Signal {
    crate::dispatch::raise_error(
        "IO::TimeoutError",
        "Blocking operation timed out!".to_string(),
    )
}

/// A `read(2)` that reached the kernel.
fn read_fd(fd: libc::c_int, into: &mut [std::mem::MaybeUninit<u8>]) -> std::io::Result<usize> {
    // SAFETY: the kernel writes at most `into.len()` bytes into `into`.
    let n =
        crate::gvl::without_gvl(|| unsafe { libc::read(fd, into.as_mut_ptr().cast(), into.len()) });
    match n {
        n if n >= 0 => Ok(n as usize),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Read once from the descriptor onto the end of `out`, at most `want` bytes,
/// waiting for the first. `false` at the end of the file.
///
/// `rb` is released while waiting. A socket whose peer reset it ends here,
/// with what had arrived already delivered.
fn read_more(
    io: &RIo,
    rb: &mut Input<'_>,
    out: Option<&mut Vec<u8>>,
    want: usize,
    site: &str,
) -> Result<bool, Signal> {
    let fd = io.fd()?;
    let mut own = std::mem::take(&mut rb.data);
    let into_own = out.is_none();
    let out = out.unwrap_or(&mut own);
    if out.try_reserve(want).is_err() {
        if into_own {
            rb.data = own;
        }
        return Err(no_memory());
    }
    let mut wait_first = !rb.is_regular(fd);
    let got = loop {
        if wait_first {
            // Another reader may use the buffer meanwhile, so it goes back.
            if into_own {
                rb.data = std::mem::take(out);
            }
            let before = rb.pending();
            rb.unlocked(|| wait_io(io, libc::POLLIN))?;
            if into_own {
                if rb.pending() > before {
                    return Ok(true);
                }
                *out = std::mem::take(&mut rb.data);
                out.reserve(want);
            }
        }
        let room = &mut out.spare_capacity_mut()[..want];
        match read_fd(fd, room) {
            Ok(n) => break Ok(n),
            Err(e) => match e.raw_os_error() {
                Some(libc::EINTR | libc::EAGAIN) => wait_first = true,
                Some(libc::ECONNRESET) => break Ok(0),
                _ => break Err(e),
            },
        }
    };
    let answer = match got {
        Ok(n) => {
            // SAFETY: `read(2)` filled `n` bytes past the old length.
            unsafe { out.set_len(out.len() + n) };
            Ok(n > 0)
        }
        Err(e) => Err(match site {
            "io_fillbuf" => {
                let path = format!("fd:{fd} {}", io.label().unwrap_or_default());
                crate::builtins::file::raise_errno(&e, site, &path)
            }
            _ => io.os_error(&e, site),
        }),
    };
    if into_own {
        rb.data = own;
    }
    answer
}

pub(super) fn no_memory() -> Signal {
    crate::dispatch::raise_error("NoMemoryError", "failed to allocate memory".to_string())
}

/// Refill the byte buffer. `false` at the end of the file.
fn fill(io: &RIo, rb: &mut Input<'_>) -> Result<bool, Signal> {
    fill_for(io, rb, "io_fillbuf")
}

/// [`fill`], with the C function a failure is reported as.
fn fill_for(io: &RIo, rb: &mut Input<'_>, site: &str) -> Result<bool, Signal> {
    if rb.pos > 0 {
        let pos = std::mem::take(&mut rb.pos);
        rb.data.drain(..pos);
    }
    read_more(io, rb, None, READ_BUF, site)
}

/// `more_char`: convert another chunk. `false` when there is nothing left.
fn convert_more(io: &RIo, rb: &mut Input<'_>, e: &Encodings) -> Result<bool, Signal> {
    static PLAIN: LazyLock<TranscodeOptions> = LazyLock::new(TranscodeOptions::default);
    let universal = e.opts.as_ref().is_some_and(|o| o.universal);
    let options = e.opts.as_ref().map_or(&*PLAIN, |o| &o.encode);
    let mut need = false;
    loop {
        if (need || rb.pending() == 0) && !fill(io, rb)? {
            return finish_conversion(rb, options, universal);
        }
        let mut conv = rb
            .conv
            .take()
            .unwrap_or_else(|| Box::new(Converted::new(e)));
        if let Some(sig) = conv.refused.take() {
            rb.conv = Some(conv);
            return Err(sig);
        }
        let before = conv.data.len() - conv.pos;
        let (consumed, refused, partial) = if e.int.is_none() {
            conv.take_in(rb.rest().to_vec(), universal);
            (rb.pending(), None, false)
        } else {
            let run = crate::encoding::transcode_run(
                rb.rest(),
                conv.from,
                options,
                None,
                &mut conv.state,
                None,
            );
            conv.take_in(run.out, universal);
            use crate::encoding::Stop;
            let (refused, partial) = match run.stop {
                Stop::Finished | Stop::DestinationFull => (None, false),
                Stop::Incomplete { .. } => (None, true),
                Stop::Invalid { msg, detail } => (
                    Some(TranscodeError::InvalidByteSequence(msg, detail)),
                    false,
                ),
                Stop::Undefined { msg, detail } => (
                    Some(TranscodeError::UndefinedConversion(msg, detail)),
                    false,
                ),
                Stop::NoConverter(msg) => (Some(TranscodeError::NoConverter(msg)), false),
            };
            (run.consumed, refused, partial)
        };
        let grew = conv.data.len() - conv.pos > before;
        rb.consume(consumed);
        need = partial;
        let refused = refused.map(crate::encoding::transcode_signal);
        match refused {
            Some(sig) if !grew => {
                rb.conv = Some(conv);
                return Err(sig);
            }
            other => conv.refused = other,
        }
        rb.conv = Some(conv);
        if grew {
            return Ok(true);
        }
    }
}

/// The stream ended: what a cut-short character or a last CR amounts to.
fn finish_conversion(
    rb: &mut Input<'_>,
    options: &TranscodeOptions,
    universal: bool,
) -> Result<bool, Signal> {
    let tail = rb.rest().to_vec();
    rb.consume(tail.len());
    let Some(conv) = &mut rb.conv else {
        return Ok(false);
    };
    if let Some(sig) = conv.refused.take() {
        return Err(sig);
    }
    let before = conv.data.len() - conv.pos;
    if !tail.is_empty() {
        // Whole at last, so `encode`'s own rules for a truncated string hold.
        let out = crate::encoding::transcode(&tail, conv.from, conv.to, options, None)
            .map_err(crate::encoding::transcode_signal)?;
        conv.take_in(out, universal);
    }
    if !std::mem::replace(&mut conv.finished, true) {
        let mut out = Vec::new();
        conv.state.finish(&mut out);
        conv.take_in(out, universal);
    }
    if std::mem::take(&mut conv.held_cr) {
        conv.data.push(b'\n');
    }
    Ok(conv.data.len() - conv.pos > before)
}

/// A stream's input as the character readers see it: bytes in the encoding
/// their answers carry.
struct Source<'a> {
    io: &'a RIo,
    rb: Input<'a>,
    encodings: Encodings,
    converts: bool,
}

impl<'a> Source<'a> {
    fn open(recv: &'a RubyValue) -> Result<Source<'a>, Signal> {
        let io = readable(recv)?;
        let encodings = io.encodings.lock().clone();
        Ok(Source {
            io,
            rb: Input::of(io),
            converts: encodings.converts_reads(),
            encodings,
        })
    }

    fn enc(&self) -> EncodingId {
        self.encodings.read()
    }

    fn peek(&self) -> &[u8] {
        match (&self.rb.conv, self.converts) {
            (Some(c), true) => &c.data[c.pos..],
            (None, true) => &[],
            (_, false) => self.rb.rest(),
        }
    }

    fn consume(&mut self, n: usize) {
        match (&mut self.rb.conv, self.converts) {
            (Some(c), true) => c.pos += n,
            _ => self.rb.consume(n),
        }
    }

    /// Append to what [`Source::peek`] answers. `false` at the end.
    fn more(&mut self) -> Result<bool, Signal> {
        match self.converts {
            true => convert_more(self.io, &mut self.rb, &self.encodings),
            false => fill(self.io, &mut self.rb),
        }
    }

    fn has_some(&mut self) -> Result<bool, Signal> {
        Ok(!self.peek().is_empty() || self.more()?)
    }

    fn string(&self, bytes: Vec<u8>) -> RubyValue {
        RubyValue::Str(crate::string_from_bytes(bytes, self.enc()))
    }

    /// Skip a run of newlines -- the gap between two paragraphs.
    fn swallow_newlines(&mut self) -> Result<(), Signal> {
        let step = min_len(self.enc());
        let newline = encoded_newlines(1, self.enc());
        loop {
            while self.peek().len() < step {
                if !self.more()? {
                    return Ok(());
                }
            }
            if self.peek()[..step] != newline[..] {
                return Ok(());
            }
            self.consume(step);
        }
    }

    fn all(&mut self) -> Result<Vec<u8>, Signal> {
        if !self.converts {
            return read_rest(self.io, &mut self.rb);
        }
        let mut out = self.peek().to_vec();
        loop {
            self.consume(self.peek().len());
            if !self.more()? {
                return Ok(out);
            }
            out.extend_from_slice(self.peek());
        }
    }

    /// `rb_io_getline_0`: the next line, and whether it ended for a better
    /// reason than its limit (only those count in `#lineno`).
    fn line(&mut self, how: &LineOpts) -> Result<Option<(RubyValue, bool)>, Signal> {
        let enc = self.enc();
        let line = match (&how.sep, how.limit) {
            (_, Some(0)) => return Ok(Some((self.string(Vec::new()), false))),
            (None, None) => {
                let all = self.all()?;
                (!all.is_empty()).then_some((all, true))
            }
            (Some(sep), None) if sep == b"\n" && min_len(enc) == 1 => {
                self.plain_line(how.chomp)?.map(|l| (l, true))
            }
            _ => self.any_line(how)?,
        };
        Ok(line.map(|(bytes, whole)| (self.string(bytes), whole)))
    }

    /// Lines ended by a newline and nothing else, which is nearly all of them.
    fn plain_line(&mut self, chomp: bool) -> Result<Option<Vec<u8>>, Signal> {
        let mut line = Vec::new();
        loop {
            let rest = self.peek();
            if let Some(at) = memchr(b'\n', rest) {
                line.extend_from_slice(&rest[..=at]);
                self.consume(at + 1);
                if chomp {
                    line.pop();
                    if line.last() == Some(&b'\r') {
                        line.pop();
                    }
                }
                return Ok(Some(line));
            }
            line.extend_from_slice(rest);
            let n = rest.len();
            self.consume(n);
            if !self.more()? {
                return Ok((!line.is_empty()).then_some(line));
            }
        }
    }

    fn any_line(&mut self, how: &LineOpts) -> Result<Option<(Vec<u8>, bool)>, Signal> {
        let enc = self.enc();
        let paragraph = how.sep.as_ref().is_some_and(Vec::is_empty);
        let sep = match &how.sep {
            Some(_) if paragraph => {
                self.swallow_newlines()?;
                encoded_newlines(2, enc)
            }
            // The default separator, in a stream whose newline is wider.
            Some(s) if s == b"\n" => encoded_newlines(1, enc),
            Some(s) => s.clone(),
            None => Vec::new(),
        };
        let chomp_cr = how.chomp && !paragraph && sep.last() == Some(&b'\n') && sep.len() == 1;
        let mut left = how.limit;
        // How far past its limit a line may run to finish a character.
        let mut grace = 16;
        let mut line: Vec<u8> = Vec::new();
        let mut started = false;
        loop {
            if !self.has_some()? {
                return Ok(started.then_some((line, true)));
            }
            started = true;
            let rest = self.peek();
            let within = &rest[..left.unwrap_or(rest.len()).min(rest.len())];
            let hit = sep.last().and_then(|&b| memchr(b, within));
            let n = hit.map_or(within.len(), |at| at + 1);
            line.extend_from_slice(&within[..n]);
            self.consume(n);
            if let Some(left) = &mut left {
                *left -= n;
            }
            if hit.is_some()
                && line.ends_with(&sep)
                && starts_char(&line, line.len() - sep.len(), enc)
            {
                if how.chomp {
                    line.truncate(line.len() - sep.len());
                    if chomp_cr && line.last() == Some(&b'\r') {
                        line.pop();
                    }
                }
                break;
            }
            if left == Some(0) {
                if grace == 0 || !ends_partial(&line, enc) {
                    if paragraph {
                        self.swallow_newlines()?;
                    }
                    return Ok(Some((line, false)));
                }
                grace -= 1;
                left = Some(1);
            }
        }
        if paragraph {
            self.swallow_newlines()?;
        }
        Ok(Some((line, true)))
    }

    /// `io_getc`: the next character, or the bytes of a broken one.
    fn char(&mut self) -> Result<Option<Vec<u8>>, Signal> {
        let enc = self.enc();
        loop {
            if !self.has_some()? {
                return Ok(None);
            }
            let n = match char_at(self.peek(), enc) {
                CharAt::Found(n) | CharAt::Broken(n) => n.min(self.peek().len()),
                CharAt::Partial if self.more()? => continue,
                // The end of the stream cut it short.
                CharAt::Partial if self.converts => 1,
                CharAt::Partial => self.peek().len(),
            };
            let ch = self.peek()[..n].to_vec();
            self.consume(n);
            return Ok(Some(ch));
        }
    }
}

/// `n` newlines as `enc` writes them.
fn encoded_newlines(n: usize, enc: EncodingId) -> Vec<u8> {
    match enc.ascii_compatible() {
        true => vec![b'\n'; n],
        false => crate::encoding::encode_scalar(enc, '\n')
            .unwrap_or_else(|| b"\n".to_vec())
            .repeat(n),
    }
}

/// What is left of a stream, as bytes. A regular file says how much that is.
fn read_rest(io: &RIo, rb: &mut Input<'_>) -> Result<Vec<u8>, Signal> {
    let mut out = rb.rest().to_vec();
    rb.consume(out.len());
    let fd = io.fd()?;
    let mut step = READ_BUF;
    if rb.is_regular(fd) {
        // SAFETY: plain queries on an open descriptor.
        let left = unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            let at = libc::lseek(fd, 0, libc::SEEK_CUR);
            match libc::fstat(fd, &mut st) == 0 && at >= 0 {
                true => (st.st_size - at).max(0) as usize,
                false => 0,
            }
        };
        // One byte more, so the read that finds the end needs no new room.
        step = left + 1;
        out.try_reserve_exact(step).map_err(|_| no_memory())?;
    }
    while read_more(io, rb, Some(&mut out), step, "io_fread")? {
        // Whatever room is left first: the next read mostly finds the end.
        step = match out.capacity() - out.len() {
            0 => step.clamp(READ_BUF, 1 << 20),
            room => room.min(1 << 20),
        };
    }
    Ok(out)
}

/// A stream that may be read from: open, and in a mode that allows it.
fn readable(recv: &RubyValue) -> Result<&RIo, Signal> {
    let Some(io) = as_rio(recv) else {
        return Err(io_error!("not a file"));
    };
    io.fd()?;
    match io.access().0 {
        true => io.flush().map(|()| io),
        false => Err(io_error!("not opened for reading")),
    }
}

/// [`readable`] for a read that counts bytes, which would skip characters
/// already converted.
fn byte_readable<'a>(recv: &'a RubyValue, what: &str) -> Result<&'a RIo, Signal> {
    let io = readable(recv)?;
    match io.input().chars_pending() {
        true => Err(io_error!("byte oriented {what} for character buffered IO")),
        false => Ok(io),
    }
}

pub(crate) fn check_readable(recv: &RubyValue) -> Result<(), Signal> {
    readable(recv).map(|_| ())
}

/// Whether this IO holds input the descriptor no longer has. A read that goes
/// around the buffer (`BasicSocket#recv`) has to refuse rather than skip it.
pub fn has_buffered_bytes(recv: &RubyValue) -> bool {
    as_rio(recv).is_some_and(|io| {
        let rb = io.input();
        rb.pending() > 0 || rb.chars_pending()
    })
}

/// `#read()`: the rest of the stream.
pub(super) fn read_all(recv: &RubyValue) -> Result<RubyValue, Signal> {
    let mut src = Source::open(recv)?;
    let all = src.all()?;
    Ok(src.string(all))
}

/// `#read(n)`: `n` bytes, or as many as there are.
pub(super) fn read_bytes(recv: &RubyValue, n: usize) -> Result<Vec<u8>, Signal> {
    let io = byte_readable(recv, "read")?;
    let mut rb = Input::of(io);
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| no_memory())?;
    // `io_bufread`: with nothing read ahead the descriptor is read straight
    // into the answer, and not a byte further.
    if rb.pending() == 0 {
        while out.len() < n {
            let left = n - out.len();
            if !read_more(io, &mut rb, Some(&mut out), left, "io_fread")? {
                break;
            }
        }
        return Ok(out);
    }
    loop {
        let take = rb.pending().min(n - out.len());
        out.extend_from_slice(&rb.rest()[..take]);
        rb.consume(take);
        if out.len() == n || !fill_for(io, &mut rb, "io_fread")? {
            return Ok(out);
        }
    }
}

/// `#readpartial(n)`: what is there, waiting only when nothing is.
pub(super) fn read_partial(recv: &RubyValue, n: usize) -> Result<Vec<u8>, Signal> {
    let io = byte_readable(recv, "read")?;
    let mut rb = Input::of(io);
    if n == 0 {
        return Ok(Vec::new());
    }
    let take = rb.pending().min(n);
    let mut out = rb.rest()[..take].to_vec();
    rb.consume(take);
    if out.is_empty() {
        read_more(io, &mut rb, Some(&mut out), n, "io_getpartial")?;
    }
    Ok(out)
}

/// `#sysread(n)`: one read around the buffer, which must be empty.
pub(super) fn read_sys(recv: &RubyValue, n: usize) -> Result<Vec<u8>, Signal> {
    let io = byte_readable(recv, "read")?;
    let mut rb = Input::of(io);
    if rb.pending() > 0 {
        return Err(io_error!("sysread for buffered IO"));
    }
    let mut out = Vec::new();
    if n > 0 {
        read_more(io, &mut rb, Some(&mut out), n, "rb_io_sysread")?;
    }
    Ok(out)
}

/// `#read_nonblock(n)`: what is there, or the errno that says nothing is.
pub(super) fn read_now(recv: &RubyValue, n: usize) -> Result<std::io::Result<Vec<u8>>, Signal> {
    let io = byte_readable(recv, "read")?;
    let mut rb = Input::of(io);
    if n == 0 {
        return Ok(Ok(Vec::new()));
    }
    let take = rb.pending().min(n);
    let mut out = rb.rest()[..take].to_vec();
    rb.consume(take);
    if !out.is_empty() {
        return Ok(Ok(out));
    }
    let fd = io.fd()?;
    set_fd_nonblock(fd, true)?;
    out.try_reserve_exact(n).map_err(|_| no_memory())?;
    Ok(loop {
        match read_fd(fd, &mut out.spare_capacity_mut()[..n]) {
            Ok(got) => {
                // SAFETY: `read(2)` filled `got` bytes from the start.
                unsafe { out.set_len(got) };
                break Ok(out);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                rb.unlocked(crate::thread::check_interrupt)?;
            }
            Err(e) => break Err(e),
        }
    })
}

/// A byte that was read ahead. Nothing else need be asked for one: only an
/// open, readable stream holds any.
#[inline]
pub(super) fn byte_ahead(io: &RIo) -> Option<u8> {
    let mut rb = io.rbuf_now()?;
    if rb.conv.is_some() {
        return None;
    }
    let b = *rb.data.get(rb.pos)?;
    rb.consume(1);
    Some(b)
}

pub(super) fn getbyte(recv: &RubyValue) -> Result<Option<u8>, Signal> {
    if let Some(b) = as_rio(recv).and_then(byte_ahead) {
        return Ok(Some(b));
    }
    let io = readable(recv)?;
    let mut rb = Input::of(io);
    if rb.chars_pending() {
        return Err(io_error!("byte oriented operation for character buffered IO"));
    }
    if rb.pending() == 0 && !fill(io, &mut rb)? {
        return Ok(None);
    }
    let b = rb.rest()[0];
    rb.consume(1);
    Ok(Some(b))
}

pub(super) fn getc(recv: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    let mut src = Source::open(recv)?;
    let ch = src.char()?;
    Ok(ch.map(|ch| src.string(ch)))
}

/// The next character's code point. A broken one is an error here.
pub(super) fn get_codepoint(recv: &RubyValue) -> Result<Option<i64>, Signal> {
    let mut src = Source::open(recv)?;
    let enc = src.enc();
    let Some(ch) = src.char()? else {
        return Ok(None);
    };
    match char_at(&ch, enc) {
        CharAt::Found(_) => Ok(Some(codepoint(&ch, enc))),
        _ => Err(arg_error!("invalid byte sequence in {}", enc.name())),
    }
}

/// `#eof?`: waits for input, or for the end of it.
pub(super) fn at_eof(recv: &RubyValue) -> Result<bool, Signal> {
    let io = readable(recv)?;
    let mut rb = Input::of(io);
    Ok(!rb.chars_pending() && rb.pending() == 0 && !fill(io, &mut rb)?)
}

/// Take the byte-order mark a stream opens with, if it opens with one, and
/// answer the encoding it names.
pub(super) fn take_bom(io: &RIo) -> Result<Option<EncodingId>, Signal> {
    let mut rb = Input::of(io);
    while rb.pending() < 4 && fill(io, &mut rb)? {}
    Ok(
        crate::encoding::self_describing_bom(rb.rest()).map(|(enc, len)| {
            rb.consume(len);
            enc
        }),
    )
}

/// `#ungetbyte`.
pub(super) fn unget_bytes(recv: &RubyValue, bytes: &[u8]) -> Result<(), Signal> {
    byte_readable(recv, "operation")?.input().push_back(bytes);
    Ok(())
}

/// `#ungetc`: into the converted characters when the stream converts.
pub(super) fn unget_chars(recv: &RubyValue, bytes: &[u8]) -> Result<(), Signal> {
    let mut src = Source::open(recv)?;
    if !src.converts {
        src.rb.push_back(bytes);
        return Ok(());
    }
    let fresh = Converted::new(&src.encodings);
    let conv = src.rb.conv.get_or_insert_with(|| Box::new(fresh));
    let at = conv.pos;
    conv.data.splice(at..at, bytes.iter().copied());
    Ok(())
}

pub(super) fn read_encoding(recv: &RubyValue) -> EncodingId {
    as_rio(recv).map_or(crate::encoding::UTF_8, |io| io.encodings.lock().read())
}

// ---------------------------------------------------------------------------
// Lines
// ---------------------------------------------------------------------------

/// How `gets` and its family split their input.
#[derive(Clone)]
pub(crate) struct LineOpts {
    /// `None` reads to the end; empty is paragraph mode.
    pub sep: Option<Vec<u8>>,
    pub limit: Option<usize>,
    pub chomp: bool,
}

/// A line method's `(sep = $/, limit = nil, chomp: false)`, converted but not
/// yet held against a stream's encoding.
pub(crate) struct LineArgs {
    sep: Option<crate::RStr>,
    /// The separator is `$/`, so its encoding is no mismatch.
    default_sep: bool,
    limit: Option<usize>,
    chomp: bool,
}

/// `extract_getline_args`: one argument is a separator when it converts to a
/// String and a limit otherwise.
pub(crate) fn line_args(args: &[RubyValue], opts: Option<&RubyValue>) -> Result<LineArgs, Signal> {
    crate::builtins::check_arity(args.len(), 0, Some(2))?;
    let default = || match crate::globals::global_get(0, "$/") {
        RubyValue::Str(s) => Some(s),
        _ => None,
    };
    let (sep, default_sep, limit) = match args {
        [] => (default(), true, None),
        [RubyValue::Nil] => (None, false, None),
        [one] => match convert::check_to_str(one)? {
            Some(RubyValue::Str(s)) => (Some(s), false, None),
            _ => (default(), true, Some(one)),
        },
        [sep, limit, ..] => {
            let sep = match sep {
                RubyValue::Nil => None,
                v => Some(convert::to_rstr(v)?),
            };
            (sep, false, Some(limit))
        }
    };
    let limit = match limit {
        None | Some(RubyValue::Nil) => None,
        Some(v) => usize::try_from(convert::to_index(v)?).ok(),
    };
    let chomp = match opts {
        Some(RubyValue::Hash(h)) => {
            crate::collections::hash_get(h, &RubyValue::Symbol(crate::symbol::wk::chomp())).truthy()
        }
        _ => false,
    };
    Ok(LineArgs {
        sep,
        default_sep,
        limit,
        chomp,
    })
}

impl LineArgs {
    /// `check_getline_args`: the separator has to be text the stream can hold.
    pub(crate) fn for_encoding(&self, enc: EncodingId) -> Result<LineOpts, Signal> {
        let sep = match &self.sep {
            None => None,
            Some(s) => {
                let s = s.lock();
                let foreign = s.encoding() != enc
                    && (!s.ascii_only() || (!s.is_empty() && !enc.ascii_compatible()));
                if foreign && !(self.default_sep && s.bytes() == b"\n") {
                    return Err(arg_error!(
                        "encoding mismatch: {} IO with {} RS",
                        enc.name(),
                        s.encoding().name()
                    ));
                }
                Some(s.bytes().to_vec())
            }
        };
        Ok(LineOpts {
            sep,
            limit: self.limit,
            chomp: self.chomp,
        })
    }
}

/// [`line_args`] over a raw argument list whose last Hash is the keywords,
/// for a caller that keeps its own bytes (`StringIO`).
pub(crate) fn line_opts(args: &[RubyValue]) -> LineOpts {
    let (args, opts) = match args.split_last() {
        Some((h @ RubyValue::Hash(_), rest)) => (rest, Some(h)),
        _ => (args, None),
    };
    line_args(args, opts)
        .and_then(|a| a.for_encoding(crate::encoding::UTF_8))
        .unwrap_or(LineOpts {
            sep: Some(b"\n".to_vec()),
            limit: None,
            chomp: false,
        })
}

/// `chomp:`'s rule for a caller that split the line itself.
pub(crate) fn chomp_line(bytes: &mut Vec<u8>, opts: &LineOpts) {
    let Some(sep) = opts.sep.as_ref().filter(|_| opts.chomp) else {
        return;
    };
    let sep: &[u8] = if sep.is_empty() { b"\n\n" } else { sep };
    if bytes.ends_with(sep) {
        bytes.truncate(bytes.len() - sep.len());
        if sep == b"\n" && bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
}

/// One line, counted. `None` at the end of the stream.
pub(super) fn next_line(recv: &RubyValue, how: &LineOpts) -> Result<Option<RubyValue>, Signal> {
    count_line(&mut Source::open(recv)?, how)
}

/// Every line that is left. No Ruby code runs between two of them, so the
/// buffer is taken once.
pub(super) fn all_lines(recv: &RubyValue, how: &LineOpts) -> Result<RubyValue, Signal> {
    let mut src = Source::open(recv)?;
    let mut lines = Vec::new();
    while let Some(line) = count_line(&mut src, how)? {
        lines.push(line);
    }
    Ok(RubyValue::Array(crate::array_new(lines)))
}

fn count_line(src: &mut Source<'_>, how: &LineOpts) -> Result<Option<RubyValue>, Signal> {
    let Some((line, whole)) = src.line(how)? else {
        return Ok(None);
    };
    let io = src.io;
    let n = io.lineno.fetch_add(i64::from(whole), Relaxed) + i64::from(whole);
    crate::globals::set_last_lineno(n);
    Ok(Some(line))
}

/// The arguments of a line method, held against `recv`'s encoding.
pub(super) fn lines_of(
    recv: &RubyValue,
    args: &[RubyValue],
    opts: Option<&RubyValue>,
) -> Result<LineOpts, Signal> {
    let how = line_args(args, opts)?;
    readable(recv)?;
    how.for_encoding(read_encoding(recv))
}

/// A line loop has no end when every line is empty.
pub(super) fn refuse_zero_limit(how: &LineOpts, method: &str) -> Result<(), Signal> {
    match how.limit {
        Some(0) => Err(arg_error!("invalid limit: 0 for {method}")),
        _ => Ok(()),
    }
}

/// Take up to `n` of the bytes read ahead already.
pub(super) fn take_ahead(io: &RIo, n: usize) -> Vec<u8> {
    let mut rb = Input::of(io);
    let take = rb.pending().min(n);
    let out = rb.rest()[..take].to_vec();
    rb.consume(take);
    out
}
