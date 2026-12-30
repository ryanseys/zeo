//! `IO.copy_stream`: from a stream or a file to another, or to and from any
//! object that reads or writes as one.

use super::*;
use crate::Symbol;

/// CRuby's own chunk, and so what a source object is asked for.
const CHUNK: usize = 16 * 1024;

/// One side of the copy.
enum Side {
    /// A stream with a descriptor, and whether the copy opened it.
    Stream { io: RubyValue, opened: bool },
    /// Anything else, spoken to through its methods.
    Object(RubyValue),
}

impl Side {
    /// `v` itself if it is an IO, or has a `to_io`; the file it names if it is
    /// a String or has a `to_path`; and an object to call otherwise.
    fn of(v: &RubyValue, flags: libc::c_int) -> Result<Side, Signal> {
        let named = matches!(v, RubyValue::Str(_))
            || crate::dispatch::responds_to_value(v, Symbol::intern("to_path"), false);
        if as_rio(v).is_none() && !named {
            return Ok(Side::Object(v.clone()));
        }
        if let Some(io) = io_of(v)? {
            return Ok(Side::Stream { io, opened: false });
        }
        let flags = RubyValue::Int(i64::from(flags | libc::O_NOCTTY));
        let io = open_path(v, Some(&flags), None, None)?;
        Ok(Side::Stream { io, opened: true })
    }

    fn stream(&self) -> Option<&RIo> {
        match self {
            Side::Stream { io, .. } => as_rio(io),
            Side::Object(_) => None,
        }
    }

    fn close(&self) {
        if let Side::Stream { io, opened: true } = self {
            let _ = close_io(io);
        }
    }
}

/// How much is still to copy, and how much has been.
struct Progress {
    left: Option<i64>,
    /// Where the next read is, for a copy that leaves the position alone.
    at: Option<i64>,
    total: i64,
}

impl Progress {
    /// The size of the next read, at most `most`. Zero ends the copy.
    fn want(&self, most: usize) -> usize {
        usize::try_from(self.ask(most)).unwrap_or(0)
    }

    /// What an object is asked for, below zero once it has given too much:
    /// CRuby stops at exactly nothing left.
    fn ask(&self, most: usize) -> i64 {
        self.left.map_or(most as i64, |left| left.min(most as i64))
    }

    fn copied(&mut self, n: i64) {
        self.total += n;
        self.left = self.left.map(|left| left - n);
    }
}

/// `rb_io_s_copy_stream`. A negative length or offset is no length or offset.
pub(super) fn copy_stream(
    src: &RubyValue,
    dst: &RubyValue,
    length: Option<&RubyValue>,
    offset: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let number = |v: Option<&RubyValue>| -> Result<Option<i64>, Signal> {
        match v.filter(|v| !v.is_nil()) {
            Some(v) => Ok(Some(offset_of(v)?).filter(|n| *n >= 0)),
            None => Ok(None),
        }
    };
    let mut done = Progress {
        left: number(length)?,
        at: number(offset)?,
        total: 0,
    };
    let from = Side::of(src, libc::O_RDONLY)?;
    let result = (|| {
        if from.stream().is_some_and(|io| !io.access().0) {
            return Err(io_error!("not opened for reading"));
        }
        let to = Side::of(dst, libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC)?;
        let result = copy_between(&from, &to, &mut done);
        to.close();
        result
    })();
    from.close();
    result?;
    Ok(RubyValue::Int(done.total))
}

fn copy_between(from: &Side, to: &Side, done: &mut Progress) -> Result<(), Signal> {
    if let Side::Stream { io, .. } = to {
        writable(io)?;
        set_binmode(io)?;
        flush_io(io)?;
    }
    if let Some(io) = from.stream() {
        io.fd()?;
        if done.at.is_none() {
            let ahead = take_ahead(io, done.want(isize::MAX as usize));
            if !ahead.is_empty() {
                let n = put(to, ahead)?;
                done.copied(n);
            }
        }
    }
    match (from.stream(), from) {
        (Some(src), _) => copy_from_stream(src, to, done),
        (None, Side::Object(src)) => {
            if done.at.is_some() {
                return Err(arg_error!("cannot specify src_offset for non-IO"));
            }
            copy_from_object(src, to, done)
        }
        (None, Side::Stream { .. }) => Ok(()),
    }
}

/// `o.write(text)`, which says how much of it was written.
fn hand_over(o: &RubyValue, text: &RubyValue) -> Result<i64, Signal> {
    let write = Symbol::intern("write");
    let n = crate::dispatch::send_value(o, write, std::slice::from_ref(text), None)?;
    offset_of(&n)
}

/// Write one chunk, all of it, and past any buffer: the reader may be waiting
/// for it.
fn put(to: &Side, bytes: Vec<u8>) -> Result<i64, Signal> {
    let n = bytes.len() as i64;
    match to {
        Side::Stream { io, .. } => {
            write_bytes(io, &bytes)?;
            flush_io(io)?;
            Ok(n)
        }
        Side::Object(o) => {
            let s = crate::string_from_bytes(bytes, crate::encoding::ASCII_8BIT);
            hand_over(o, &RubyValue::Str(s))
        }
    }
}

/// `readpartial(n, buffer)` until it raises EOFError, or for an object without
/// one, `read(n, buffer)` until it has nothing.
fn copy_from_object(src: &RubyValue, to: &Side, done: &mut Progress) -> Result<(), Signal> {
    let partial = Symbol::intern("readpartial");
    let whole = !crate::dispatch::responds_to_value(src, partial, false);
    let method = match whole {
        true => Symbol::intern("read"),
        false => partial,
    };
    let buffer = crate::string_from_bytes(Vec::new(), crate::encoding::ASCII_8BIT);
    loop {
        let want = done.ask(CHUNK);
        if want == 0 {
            return Ok(());
        }
        let args = [RubyValue::Int(want), RubyValue::Str(buffer.clone())];
        match crate::dispatch::send_value(src, method, &args, None) {
            Ok(v) if whole && v.is_nil() => return Ok(()),
            Ok(_) => {}
            Err(Signal::Raise(e)) if crate::dispatch::is_a_value(&e, zeo_abi::EOF_ERROR_CLASS) => {
                return Ok(());
            }
            Err(e) => return Err(e),
        }
        // What was read is what the buffer holds now, whatever was answered.
        let text = RubyValue::Str(buffer.clone());
        match to {
            Side::Stream { .. } => {
                let bytes = buffer.lock().bytes().to_vec();
                done.copied(put(to, bytes)?);
            }
            Side::Object(o) => done.copied(hand_over(o, &text)?),
        }
        if whole && buffer.lock().bytes().is_empty() {
            return Ok(());
        }
    }
}

fn copy_from_stream(src: &RIo, to: &Side, done: &mut Progress) -> Result<(), Signal> {
    #[cfg(target_os = "linux")]
    if let Some(dst) = to.stream()
        && !dst.is_std()
        && copy_in_kernel(src.fd()?, dst.fd()?, done)?
    {
        return Ok(());
    }
    // An object is handed what one read of CRuby's would be.
    let most = match to {
        Side::Stream { .. } => 8 * CHUNK,
        Side::Object(_) => CHUNK,
    };
    loop {
        let want = done.want(most);
        if want == 0 {
            return Ok(());
        }
        let bytes = read_chunk(src, want, done.at)?;
        let n = bytes.len();
        if n == 0 {
            return Ok(());
        }
        done.at = done.at.map(|at| at + n as i64);
        done.copied(put(to, bytes)?);
    }
}

/// One `read(2)`, or `pread(2)` for a copy with an offset, waiting for the
/// first byte.
fn read_chunk(src: &RIo, want: usize, at: Option<i64>) -> Result<Vec<u8>, Signal> {
    let mut out: Vec<u8> = Vec::with_capacity(want);
    loop {
        let fd = src.fd()?;
        let room = out.spare_capacity_mut().as_mut_ptr().cast();
        // SAFETY: the kernel writes at most `want` bytes into the `want`
        // reserved.
        let got = crate::gvl::without_gvl(|| unsafe {
            match at {
                Some(at) => libc::pread(fd, room, want, at as libc::off_t),
                None => libc::read(fd, room, want),
            }
        });
        if got >= 0 {
            // SAFETY: that many bytes were just written, from the start.
            unsafe { out.set_len(got as usize) };
            return Ok(out);
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => crate::thread::check_interrupt()?,
            Some(libc::EAGAIN) => wait_io(src, libc::POLLIN)?,
            _ => {
                let site = if at.is_some() { "pread" } else { "read" };
                return Err(crate::builtins::file::raise_bare_errno_named(&e, site));
            }
        }
    }
}

/// File to file without the bytes passing through this process. `false` when
/// the kernel will not, for these two or from here on, and the rest is to be
/// read and written.
#[cfg(target_os = "linux")]
fn copy_in_kernel(src: libc::c_int, dst: libc::c_int, done: &mut Progress) -> Result<bool, Signal> {
    loop {
        // A signal is looked at between two of these.
        let want = done.want(64 << 20);
        if want == 0 {
            return Ok(true);
        }
        let mut at = done.at.unwrap_or(0);
        let from = match done.at {
            Some(_) => &raw mut at,
            None => std::ptr::null_mut(),
        };
        // SAFETY: `from` is null or points at `at`, which outlives the call.
        let n = crate::gvl::without_gvl(|| unsafe {
            libc::copy_file_range(src, from, dst, std::ptr::null_mut(), want, 0)
        });
        match n {
            // Files of /proc say zero here and still have something to read.
            0 => return Ok(done.total > 0),
            n if n > 0 => {
                done.at = done.at.map(|_| at);
                done.copied(n as i64);
                crate::thread::check_interrupt()?;
            }
            _ => return Ok(false),
        }
    }
}
