//! `IO` (CRuby io.c): the `STDIN`/`STDOUT`/`STDERR` singletons and the
//! `$stdin`/`$stdout`/`$stderr` globals the Kernel print family routes
//! through, plus the descriptor-backed instance surface -- reads, writes,
//! read-ahead buffering, sync modes, encodings, pipes, `popen`, `select`.
//!
//! The `ruby_class!` block below is the whole IO surface and stays in one
//! piece; the files beside it hold what its rows call.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, LazyLock};

use crate::builtins::{arg_error, convert, eof_error, io_error, not_impl_error, type_error};
use crate::dispatch::{RObj, RubyObject};
use crate::signal::Signal;
use crate::value::RubyValue;
use zeo_abi::{ClassId, IO_CLASS};
use zeo_macros::ruby_class;

mod chars;
mod copy;
mod handle;
mod input;
mod modes;
mod open;
mod output;
mod position;
mod stdio;
mod wait;
mod whole;
mod write;

use copy::copy_stream;
use handle::*;
use input::*;
use modes::*;
use open::*;
use output::*;
use position::*;
use wait::*;
use whole::*;
use write::*;

pub use handle::{IoBackend, RIo, StdStream, as_rio, fmode_bits};
pub use input::has_buffered_bytes;
pub use stdio::{
    current_stderr, current_stdout, seed_stdio, stderr_value, stdin_value, stdout_value,
};
pub use write::{Rendering, io_p, io_print, io_puts, write_bytes, write_str, write_value};

pub(crate) use handle::{
    check_writable, file_value, flush_io, io_is_closed, pipe_value, raw_fd, stream_of, uninit_io, with_file,
};
pub(crate) use input::check_readable;
pub(crate) use output::{after_fork_in_child, flush_all, flush_before_fork, flush_stream};
pub(crate) use open::{
    construct_subclass, initialize_file, nonblock_raises, open_path, set_fd_cloexec,
    set_fd_nonblock, would_block,
};
pub(crate) use position::{int_of, lineno_of, offset_of, stat_value};

// The only callers are extensions, so a build with the ext features off
// reaches none of these.
#[allow(unused_imports, reason = "each name is reached from an ext crate only")]
pub(crate) use handle::{pipe_value_named, socket_from_raw_fd, socket_raw_fd, stream_label};
#[allow(unused_imports, reason = "each name is reached from an ext crate only")]
pub(crate) use input::{chomp_line, line_opts};
use write::write_args;
pub(crate) use write::{has_own_puts, io_putc};

/// `fcntl`'s answer, or the errno it failed with.
fn fcntl_ok(answer: libc::c_int) -> Result<libc::c_int, Signal> {
    if answer < 0 {
        let e = std::io::Error::last_os_error();
        return Err(crate::builtins::file::raise_errno(&e, "", ""));
    }
    Ok(answer)
}

ruby_class! {
    IO = zeo_abi::IO_CLASS < zeo_abi::OBJECT_CLASS;

    allocate io_allocate;
    include zeo_abi::ENUMERABLE_CLASS;

    seed seed_io_constants;
    seed seed_stdio;
    // The open/lock flags, shared with `File` -- see `file.rs`. Listed after
    // Enumerable, so the resulting `IO.ancestors` is CRuby's
    // `[IO, File::Constants, Enumerable, ...]`.
    include zeo_abi::FILE_CONSTANTS_MODULE;

    def "puts" (recv, *args, &_blk) {
        io_puts(recv, args)?;
        Ok(RubyValue::Nil)
    }

    def "print" (recv, *args, &_blk) {
        io_print(recv, args)?;
        Ok(RubyValue::Nil)
    }

    def "write" (recv, *args, &_blk) {
        write_args(recv, args).map(RubyValue::Int)
    }

    def "<<" (recv, value, &_blk) {
        write_value(recv, value)?;
        Ok(recv.clone())
    }

    // `#syswrite(str)` -- one `write(2)`, answering how much of it went.
    def "syswrite" (recv, value, &_blk) {
        let mut out = Rendering::for_target(&RubyValue::Nil);
        out.display(value)?;
        let io = writable(recv)?;
        let fd = io.fd()?;
        if io.holds_output() {
            crate::builtins::warning::rb_warn("syswrite for buffered IO");
        }
        io.unread(fd);
        loop {
            match write_fd(fd, &out.bytes) {
                Ok(n) => return Ok(RubyValue::Int(n as i64)),
                Err(e) => match e.raw_os_error() {
                    Some(libc::EINTR) => crate::thread::check_interrupt()?,
                    Some(libc::EAGAIN) => wait_io(io, libc::POLLOUT)?,
                    _ => return Err(io.os_error(&e, "rb_io_syswrite")),
                },
            }
        }
    }

    // `#ioctl(cmd, arg = 0)` -- the raw `ioctl(2)`. An Integer `arg` passes by
    // value; a String passes its buffer, which the call may WRITE THROUGH (the
    // whole point of the String form: the answer comes back in the buffer).
    def "ioctl" cfunc (recv, cmd, arg?) {
        let request = crate::builtins::convert::to_index(cmd)? as libc::c_ulong;
        let fd = raw_fd(recv)?;
        let rc = match arg {
            Some(RubyValue::Str(s)) => {
                // The buffer must be at least as big as the REQUEST NUMBER
                // says, not as big as the String happens to be: the kernel
                // writes `IOCPARM_LEN(request)` bytes whatever the caller
                // passed, so `$stdout.ioctl(TIOCGWINSZ, "")` wrote eight
                // bytes through a zero-capacity allocation. CRuby's
                // `setup_narg` grows the String first, and so does this.
                let want = ioctl_param_len(request);
                let mut buf = s.lock().bytes().to_vec();
                let given = buf.len();
                buf.resize(given.max(want), 0);
                // SAFETY: `buf` now holds at least the byte count the request
                // number encodes, so the call cannot write past it.
                let rc = unsafe { libc::ioctl(fd, request, buf.as_mut_ptr()) };
                if rc >= 0 {
                    // The String keeps the length the caller gave it, as
                    // CRuby's does when the request asked for no more.
                    buf.truncate(given.max(want));
                    let mut g = s.lock();
                    let enc = g.encoding();
                    g.replace_bytes(buf, enc);
                }
                rc
            }
            Some(v) if !v.is_nil() => {
                let n = crate::builtins::convert::to_index(v)? as libc::c_int;
                // SAFETY: the by-value form passes an integer, not a pointer.
                unsafe { libc::ioctl(fd, request, n) }
            }
            // SAFETY: as above, with CRuby's default argument.
            _ => unsafe { libc::ioctl(fd, request, 0 as libc::c_int) },
        };
        if rc < 0 {
            return Err(os_error_of(recv, "ioctl"));
        }
        Ok(RubyValue::Int(rc as i64))
    }

    // `#timeout`/`#timeout=` -- how long one blocking operation may wait before
    // it raises `IO::TimeoutError`. nil, the default, waits for ever.
    def "timeout" (recv, &_blk) {
        Ok(match as_rio(recv) {
            Some(io) => io.timeout.lock().clone(),
            None => RubyValue::Nil,
        })
    }
    def "timeout=" (recv, seconds, &_blk) {
        interval(Some(seconds))?;
        if let Some(io) = as_rio(recv) {
            *io.timeout.lock() = seconds.clone();
        }
        Ok(seconds.clone())
    }

    // `#set_encoding_by_bom` -- if the stream STARTS with a byte-order mark,
    // consume it, make that the external encoding and answer it; otherwise
    // answer nil.
    def "set_encoding_by_bom" (recv, &_blk) {
        let Some(io) = as_rio(recv) else {
            return Ok(RubyValue::Nil);
        };
        io.fd()?;
        if !io.binmode.load(Relaxed) {
            return Err(arg_error!("ASCII incompatible encoding needs binmode"));
        }
        if !io.access().0 {
            return Ok(RubyValue::Nil);
        }
        let now = io.encodings.lock().clone();
        if now.int.is_some() {
            return Err(arg_error!("encoding conversion is set"));
        }
        // ASCII-8BIT is no conflict: it is what binmode itself sets.
        if let Some(e) = now.ext.filter(|e| *e != crate::encoding::ASCII_8BIT) {
            return Err(arg_error!("encoding is set to {} already", e.name()));
        }
        Ok(match claim_bom(io)? {
            Some(id) => crate::builtins::encoding::encoding_value(id),
            None => RubyValue::Nil,
        })
    }

    def "flush" (recv, &_blk) {
        let fd = raw_fd(recv)?;
        if let Some(io) = as_rio(recv) {
            io.settle(fd)?;
        }
        Ok(recv.clone())
    }

    def "fileno" | "to_i" (recv, &_blk) {
        raw_fd(recv).map(|fd| RubyValue::Int(i64::from(fd)))
    }

    def "tty?" | "isatty" (recv, &_blk) {
        // `rb_io_isatty` asks the descriptor, so a pty a gem opened answers
        // true -- reading the std streams alone called every other terminal
        // a file, and `io/console` reads this word before it goes raw.
        let fd = raw_fd(recv)?;
        // SAFETY: a plain query on a descriptor this handle owns.
        Ok(RubyValue::Bool(unsafe { libc::isatty(fd) } == 1))
    }

    // `IO#winsize` (from `require "io/console"`) -- `[rows, columns]`, or
    // `Errno::ENOTTY` when the stream isn't a terminal, as CRuby answers. The
    // rest of the console surface is in `io_console.rs`; this row predates it.
    #[cfg(feature = "ext-io-console")]
    def "winsize" gated "io/console" (recv, &_blk) {
        let fd = raw_fd(recv)?;
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } != 0 {
            return Err(crate::ext::io_console::not_a_terminal(recv, "IO#winsize"));
        }
        Ok(RubyValue::Array(crate::collections::array_new(vec![
            RubyValue::Int(ws.ws_row as i64),
            RubyValue::Int(ws.ws_col as i64),
        ])))
    }

    // `IO#nonblock?` -- the descriptor's own `O_NONBLOCK`, from
    // `require "io/nonblock"`.
    def "nonblock?" gated "io/nonblock" (recv, &_blk) {
        let fd = raw_fd(recv)?;
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(io_error!("closed stream"));
        }
        Ok(RubyValue::Bool(flags & libc::O_NONBLOCK != 0))
    }

    // `IO#nonblock(flag = true) { ... }` -- sets the flag for the block only and
    // restores it after, answering the block's value. CRuby REQUIRES the block
    // here (`#nonblock?` is the reader), so a blockless call is a LocalJumpError.
    def "nonblock" gated "io/nonblock" (recv, mode?, &blk) {
        let Some(RubyValue::Proc(p)) = blk else {
            return Err(crate::builtins::local_jump_error!("no block given"));
        };
        let on = mode.is_none_or(|v| v.truthy());
        let fd = raw_fd(recv)?;
        let was = unsafe { libc::fcntl(fd, libc::F_GETFL) } & libc::O_NONBLOCK != 0;
        set_fd_nonblock(fd, on)?;
        let out = p.call(&[]);
        set_fd_nonblock(fd, was)?;
        out
    }

    // `IO#nonblock = flag` -- the plain setter, answering the flag it set.
    def "nonblock=" gated "io/nonblock" (recv, nonblock, &_blk) {
        let on = nonblock.truthy();
        let fd = raw_fd(recv)?;
        set_fd_nonblock(fd, on)?;
        Ok(RubyValue::Bool(on))
    }

    def "wait_readable" cfunc (recv, timeout?, &_blk) {
        check_readable(recv)?;
        wait_self(recv, READABLE, timeout)
    }

    def "wait_writable" cfunc (recv, timeout?, &_blk) {
        check_writable(recv)?;
        wait_self(recv, WRITABLE, timeout)
    }

    // `wait_priority(timeout = nil)` -- out-of-band data only, which is why a
    // pipe carrying ordinary bytes answers nil.
    def "wait_priority" cfunc (recv, timeout?, &_blk) {
        check_readable(recv)?;
        wait_self(recv, PRIORITY, timeout)
    }

    // `wait(events, timeout)` answers the events that came. Every other
    // argument list is the older form, sorted by TYPE and not by position:
    // each Symbol is a mode and anything else is the timeout, so
    // `io.wait(:read, 0.1)` and `io.wait(0.1, :read)` are the same call.
    def "wait" (recv, *args, &_blk) {
        if let [events, timeout] = args
            && !matches!(events, RubyValue::Symbol(_))
            && !matches!(timeout, RubyValue::Symbol(_))
        {
            let events = convert::to_index(events)?;
            if events <= 0 {
                return Err(arg_error!("Events must be positive integer!"));
            }
            return Ok(match wait_events(recv, events, Some(timeout))? {
                0 => RubyValue::Nil,
                came => RubyValue::Int(came),
            });
        }
        let mut events = 0;
        let mut timeout: Option<&RubyValue> = None;
        for a in args {
            match a {
                RubyValue::Symbol(s) => events |= wait_mode(s.name().as_str())?,
                _ if timeout.is_some() => {
                    return Err(arg_error!("timeout given more than once"));
                }
                other => timeout = Some(other),
            }
        }
        interval(timeout)?;
        wait_self(recv, if events == 0 { READABLE } else { events }, timeout)
    }

    // `IO#to_s` is NOT `#inspect`: CRuby leaves `to_s` as `Object`'s address
    // form (`#<IO:0x...>`, `#<File:0x...>`) even for `STDIN`, and only
    // `inspect` describes the stream. Interpolating an IO shows the address.
    def "inspect" (recv, &_blk) {
        let name = match stream_of(recv) {
            Some(s) => format!("#<IO:{}>", io_label(recv, s)),
            None => match as_rio(recv) {
                // A handle names its path when it has one, its descriptor when it
                // does not (a pipe end, a socket), and neither once it is closed.
                // A handle that was never opened has no path and no
                // descriptor to name, so ruby falls back to the address.
                Some(io) if matches!(&*io.backend.lock(), IoBackend::Uninit) => {
                    let class = crate::builtins::class_name_of(recv);
                    match recv {
                        RubyValue::Object(o) => format!(
                            "#<{class}:0x{:016x}>",
                            Arc::as_ptr(o) as *const () as usize
                        ),
                        _ => format!("#<{class}>"),
                    }
                }
                Some(io) => {
                    let class = crate::builtins::class_name_of(recv);
                    let closed = matches!(
                        &*io.backend.lock(),
                        IoBackend::File(None) | IoBackend::Pipe(None)
                    );
                    // The path is COPIED out before the descriptor is asked
                    // for. Reading it inside the `match` held the path lock
                    // across `raw_fd`, which takes the backend lock -- while
                    // `#path` takes them the other way round, so one thread
                    // in `pipe.inspect` and one in `pipe.path` deadlocked.
                    let path = io.path.lock().clone();
                    match (path.as_deref(), closed) {
                        (Some(p), false) => format!("#<{class}:{p}>"),
                        (Some(p), true) => format!("#<{class}:{p} (closed)>"),
                        (None, false) => format!("#<{class}:fd {}>", raw_fd(recv)?),
                        (None, true) => format!("#<{class}:(closed)>"),
                    }
                }
                None => "#<IO>".to_string(),
            },
        };
        Ok(RubyValue::Str(crate::collections::string_new(name)))
    }

    def "sync" (recv, &_blk) {
        raw_fd(recv)?;
        Ok(RubyValue::Bool(as_rio(recv).is_some_and(|io| io.sync.load(Relaxed))))
    }

    def "sync=" (recv, sync, &_blk) {
        raw_fd(recv)?;
        if let Some(io) = as_rio(recv) {
            io.sync.store(sync.truthy(), Relaxed);
        }
        Ok(sync.clone())
    }

    // `path`/`to_path` -- the name this IO was opened from.
    def "path" | "to_path" (recv, &_blk) {
        // A std stream reports its bracketed name -- unless a `#reopen` gave
        // it a real path. nil is a pipe, or `File.new(fd)` with no `path:`.
        Ok(match as_rio(recv).and_then(RIo::label) {
            Some(p) => RubyValue::Str(crate::string_new(p)),
            None => RubyValue::Nil,
        })
    }

    // `read` / `read(n)` / `read(n, buf)` -- the whole rest, or `n` bytes,
    // optionally read INTO an existing String `buf` (returned in place of a fresh
    // one). At EOF, a LENGTHED read answers nil while a whole-rest read answers
    // `""` (real Ruby's asymmetry, and the thing a read loop tests).
    def "read" cfunc (recv, length?, outbuf?, &_blk) {
        let buffer = out_buffer(outbuf)?;
        check_readable(recv)?;
        let result = read_value(recv, length)?;
        let Some(buffer) = buffer else {
            return Ok(result);
        };
        match &result {
            RubyValue::Str(s) => {
                let (bytes, enc) = {
                    let s = s.lock();
                    (s.bytes().to_vec(), s.encoding())
                };
                // A read to the end is text, and tagged as the stream's.
                match length.is_none_or(RubyValue::is_nil) {
                    true => buffer.lock().replace_bytes(bytes, enc),
                    false => fill_buffer(&buffer, bytes),
                }
                Ok(RubyValue::Str(buffer))
            }
            _ => {
                fill_buffer(&buffer, Vec::new());
                Ok(RubyValue::Nil)
            }
        }
    }

    // `gets([sep][, limit][, chomp:])` -- one line, or nil at EOF; bumps
    // `lineno`, and sets `$_` and `$.`.
    def "gets" cfunc (recv, sep?, limit?, **opts!, &_blk) {
        gets(recv, sep, limit, opts)
    }

    // `readline` -- `gets`, but raises `EOFError` instead of answering nil.
    def "readline" params "sep = nil, limit = nil, chomp: nil" cfunc (recv, sep?, limit?, **opts!, &_blk) {
        match gets(recv, sep, limit, opts)? {
            RubyValue::Nil => Err(eof_error!("end of file reached")),
            line => Ok(line),
        }
    }

    def "lineno" (recv, &_blk) {
        check_readable(recv)?;
        Ok(RubyValue::Int(as_rio(recv).map_or(0, |io| io.lineno.load(Relaxed))))
    }

    def "lineno=" (recv, lineno, &_blk) {
        check_readable(recv)?;
        let n = lineno_of(lineno)?;
        if let Some(io) = as_rio(recv) {
            io.lineno.store(n, Relaxed);
        }
        Ok(lineno.clone())
    }

    def "getc" (recv, &_blk) {
        Ok(getc(recv)?.unwrap_or(RubyValue::Nil))
    }

    def "readchar" (recv, &_blk) {
        getc(recv)?.ok_or_else(|| eof_error!("end of file reached"))
    }

    def "getbyte" (recv, &_blk) {
        Ok(getbyte(recv)?.map_or(RubyValue::Nil, |b| RubyValue::Int(i64::from(b))))
    }

    def "readbyte" (recv, &_blk) {
        match getbyte(recv)? {
            Some(b) => Ok(RubyValue::Int(i64::from(b))),
            None => Err(eof_error!("end of file reached")),
        }
    }

    // `readlines([sep][, limit][, chomp:])` -- every remaining line as an Array.
    def "readlines" cfunc (recv, sep?, limit?, **opts!, &_blk) {
        let how = lines_of(recv, &given([sep, limit]), opts)?;
        refuse_zero_limit(&how, "readlines")?;
        all_lines(recv, &how)
    }

    // `each_line`/`each([sep][, limit][, chomp:])` -- yield each line; bumps
    // lineno.
    def "each_line" | "each" cfunc (recv, sep?, limit?, **opts!, &blk) {
        let p = crate::builtins::block_or_enum!(recv, __args, blk);
        let how = lines_of(recv, &given([sep, limit]), opts)?;
        refuse_zero_limit(&how, "each_line")?;
        while let Some(line) = next_line(recv, &how)? {
            p.call(&[line])?;
        }
        Ok(recv.clone())
    }

    def "each_char" (recv, &blk) {
        let p = crate::builtins::block_or_enum!(recv, __args, blk);
        while let Some(ch) = getc(recv)? {
            p.call(&[ch])?;
        }
        Ok(recv.clone())
    }

    def "each_byte" (recv, &blk) {
        let p = crate::builtins::block_or_enum!(recv, __args, blk);
        let io = as_rio(recv);
        loop {
            let b = match io.and_then(byte_ahead) {
                Some(b) => b,
                None => match getbyte(recv)? {
                    Some(b) => b,
                    None => break,
                },
            };
            p.call(&[RubyValue::Int(i64::from(b))])?;
        }
        Ok(recv.clone())
    }

    // `#each_codepoint { |cp| ... }` -- each remaining character's code point,
    // as the stream's encoding numbers it.
    def "each_codepoint" (recv, &blk) {
        let p = crate::builtins::block_or_enum!(recv, __args, blk);
        while let Some(cp) = get_codepoint(recv)? {
            p.call(&[RubyValue::Int(cp)])?;
        }
        Ok(recv.clone())
    }

    // `printf(fmt, *args)` -- format and write, answering nil.
    def "printf" cfunc (recv, *_args, &_blk) {
        crate::builtins::kernel::printf_to(recv, __args)
    }

    // `putc(int | str)` -- write one character (an Integer's low byte, or a
    // String's first character), answering the argument unchanged.
    def "putc" (recv, char, &_blk) {
        io_putc(recv, char)?;
        Ok(char.clone())
    }

    // `readpartial(maxlen)` -- up to `maxlen` bytes, waiting only when there
    // are none; `EOFError` at EOF (unlike `read(n)`'s nil).
    def "readpartial" cfunc (recv, maxlen, outbuf?, &_blk) {
        counted(recv, maxlen, outbuf, |n| read_partial(recv, n))
    }

    // `sysread(maxlen)` -- one `read(2)` around the buffer.
    def "sysread" cfunc (recv, maxlen, outbuf?, &_blk) {
        counted(recv, maxlen, outbuf, |n| read_sys(recv, n))
    }

    // `read_nonblock(maxlen, outbuf = nil, exception: true)` -- one `read(2)` that
    // never waits. The descriptor is marked `O_NONBLOCK` first and LEFT that way,
    // as CRuby leaves it; every blocking row here already parks in `poll(2)` on
    // `EAGAIN`, so an ordinary `#gets` on the same handle still blocks.
    def "read_nonblock" params "len, buf = nil, exception: nil" (recv, maxlen, buffer?, **opts, &_blk) {
        let raises = nonblock_raises(opts)?;
        let n = count_of(maxlen)?;
        let buffer = out_buffer(buffer)?;
        let read = read_now(recv, n)?;
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                return would_block(false, raises, "read");
            }
            Err(e) => {
                return Err(match as_rio(recv) {
                    Some(io) => io.os_error(&e, "io_getpartial"),
                    None => crate::builtins::file::raise_bare_errno(&e),
                });
            }
        };
        let ended = bytes.is_empty() && n > 0;
        let read = match buffer {
            Some(buffer) => {
                fill_buffer(&buffer, bytes);
                RubyValue::Str(buffer)
            }
            None => binary(bytes),
        };
        match (ended, raises) {
            (false, _) => Ok(read),
            (true, true) => Err(eof_error!("end of file reached")),
            (true, false) => Ok(RubyValue::Nil),
        }
    }

    // `write_nonblock(string, exception: true)` -- one `write(2)` that never
    // waits, answering the count it managed. A partial write is the caller's to
    // resume, which is the whole point of the method.
    def "write_nonblock" params "buf, exception: nil" (recv, buffer, **opts, &_blk) {
        let raises = nonblock_raises(opts)?;
        // Every write path renders its argument with `to_s`
        // (`rb_obj_as_string`), not the `to_str` protocol.
        let mut out = Rendering::for_target(&RubyValue::Nil);
        out.display(buffer)?;
        let io = writable(recv)?;
        let fd = io.fd()?;
        io.settle(fd)?;
        set_fd_nonblock(fd, true)?;
        loop {
            match write_fd(fd, &out.bytes) {
                Ok(n) => return Ok(RubyValue::Int(n as i64)),
                Err(e) => match e.raw_os_error() {
                    Some(libc::EINTR) => crate::thread::check_interrupt()?,
                    Some(libc::EAGAIN) => return would_block(true, raises, "write"),
                    _ => return Err(write_error(io, &e, WRITE_SITE)),
                },
            }
        }
    }

    // `seek(offset, whence = IO::SEEK_SET)` -- answers 0, like real Ruby.
    def "seek" cfunc (recv, offset, whence?, &_blk) {
        let whence = whence.map_or(Ok(libc::SEEK_SET), whence_of)?;
        seek_io(recv, offset_of(offset)?, whence, "rb_io_seek")?;
        Ok(RubyValue::Int(0))
    }

    // `sysseek(offset, whence = SEEK_SET)` -- seek, answering the new absolute
    // position (unlike `seek`, which answers 0).
    def "sysseek" cfunc (recv, offset, whence?, &_blk) {
        let whence = whence.map_or(Ok(libc::SEEK_SET), whence_of)?;
        let offset = offset_of(offset)?;
        raw_fd(recv)?;
        if has_buffered_bytes(recv) {
            return Err(io_error!("sysseek for buffered IO"));
        }
        if as_rio(recv).is_some_and(RIo::holds_output) {
            crate::builtins::warning::rb_warn("sysseek for buffered IO");
        }
        move_to(recv, offset, whence, "rb_io_sysseek").map(RubyValue::Int)
    }

    def "tell" | "pos" (recv, &_blk) {
        tell(recv).map(RubyValue::Int)
    }

    // `pos=` -- seek to an absolute byte offset.
    def "pos=" (recv, pos, &_blk) {
        let n = offset_of(pos)?;
        seek_io(recv, n, libc::SEEK_SET, "rb_io_set_pos")?;
        Ok(RubyValue::Int(n))
    }

    def "rewind" (recv, &_blk) {
        seek_io(recv, 0, libc::SEEK_SET, "rb_io_rewind")?;
        if let Some(io) = as_rio(recv) {
            io.lineno.store(0, Relaxed);
        }
        Ok(RubyValue::Int(0))
    }

    def "eof?" | "eof" (recv, &_blk) {
        at_eof(recv).map(RubyValue::Bool)
    }

    // `#stat` -- an `fstat(2)` snapshot of the open descriptor as a `File::Stat`.
    def "stat" (recv, &_blk) {
        stat_value(recv)
    }

    // `#fcntl(cmd[, arg])` -- the raw `fcntl(2)`; answers its integer result
    // (e.g. `fcntl(F_GETFD)` reads the close-on-exec flag). `arg` defaults to 0.
    def "fcntl" cfunc (recv, cmd, arg?, &_blk) {
        let cmd = int_of(cmd)? as libc::c_int;
        let arg = match arg {
            None | Some(RubyValue::Nil | RubyValue::Bool(false)) => 0,
            Some(RubyValue::Bool(true)) => 1,
            Some(v) => int_of(v)? as libc::c_int,
        };
        // SAFETY: the integer form passes no pointer.
        match unsafe { libc::fcntl(raw_fd(recv)?, cmd, arg) } {
            -1 => Err(os_error_of(recv, "rb_fcntl")),
            answer => Ok(RubyValue::Int(i64::from(answer))),
        }
    }

    // `pid` -- the child an `IO.popen` handle is connected to, `nil` for every
    // other IO (CRuby's split exactly).
    def "pid" (recv, &_blk) {
        raw_fd(recv)?;
        match as_rio(recv).map(|io| io.child_pid.load(std::sync::atomic::Ordering::Relaxed)) {
            Some(pid) if pid != 0 => Ok(RubyValue::Int(pid)),
            _ => Ok(RubyValue::Nil),
        }
    }

    // `#fsync`/`#fdatasync` -- flush to disk; answers 0.
    def "fsync" | "fdatasync" (recv, &_blk) {
        raw_fd(recv)?;
        let Some(io) = as_rio(recv) else {
            return Err(io_error!("not a file"));
        };
        if io.access().1 {
            io.check_writable()?;
        }
        io.flush()?;
        with_file(recv, |f, _| Ok(f.sync_all()))?.map_err(|e| io.os_error(&e, "rb_io_fsync"))?;
        Ok(RubyValue::Int(0))
    }

    // `close` -- idempotent (a second close is a no-op, as in Ruby), and it
    // DROPS the descriptor, so every later operation raises IOError. Closing an
    // `IO.popen` handle also waits for the child and sets `$?`, CRuby's contract
    // (the fd must drop FIRST -- a `w`-mode child only exits on stdin's EOF).
    def "close" (recv, &_blk) {
        close_io(recv)
    }

    // `#close_read` and `#close_write` -- close one direction. A duplex stream
    // (a socket, an `IO.popen("r+")`) shuts that half down and stays open for
    // the other; a stream with only that direction is closed.
    def "close_read" (recv, &_blk) {
        close_half(recv, libc::SHUT_RD)
    }

    def "close_write" (recv, &_blk) {
        close_half(recv, libc::SHUT_WR)
    }

    def "closed?" (recv, &_blk) {
        // A handle that was never opened is neither open nor closed, and ruby
        // refuses the question rather than guessing an answer.
        if let Some(io) = as_rio(recv)
            && matches!(&*io.backend.lock(), IoBackend::Uninit)
        {
            return Err(io_error!("uninitialized stream"));
        }
        let closed = match as_rio(recv) {
            Some(io) => matches!(
                &*io.backend.lock(),
                IoBackend::File(None) | IoBackend::Pipe(None)
            ),
            None => false,
        };
        Ok(RubyValue::Bool(closed))
    }

    // `#binmode` -- binary mode. The newline half is a no-op on Unix, but the
    // ENCODING half is not: CRuby's `rb_io_binmode` sets the external
    // encoding to ASCII-8BIT, so everything the stream hands back is bytes.
    def "binmode" (recv, &_blk) {
        set_binmode(recv)?;
        Ok(recv.clone())
    }

    def "binmode?" (recv, &_blk) {
        raw_fd(recv)?;
        Ok(RubyValue::Bool(
            as_rio(recv).is_some_and(|io| io.binmode.load(Relaxed)),
        ))
    }

    // `#external_encoding` -- the encoding this stream's bytes are read as.
    // Unset, a stream that can be WRITTEN answers nil, `"w+"` included: nothing
    // has said what its bytes are.
    def "external_encoding" (recv, &_blk) {
        let Some(io) = as_rio(recv) else {
            return Ok(RubyValue::Nil);
        };
        let ext = io.encodings.lock().ext;
        Ok(match ext {
            Some(id) => crate::builtins::encoding::encoding_value(id),
            None if io.access().1 => RubyValue::Nil,
            None => crate::builtins::encoding::encoding_value(crate::encoding::default_external()),
        })
    }

    // `#internal_encoding` -- what reads are transcoded TO. nil unless asked for,
    // which is the default for every stream.
    def "internal_encoding" (recv, &_blk) {
        Ok(match as_rio(recv).and_then(|io| io.encodings.lock().int) {
            Some(id) => crate::builtins::encoding::encoding_value(id),
            None => RubyValue::Nil,
        })
    }

    // `#set_encoding(ext[, int])` -- what the bytes are, and what a read turns
    // them into. A single `"EXT:INT"` string names both.
    def "set_encoding" cfunc (recv, external, internal?, **opts!, &_blk) {
        if let Some(io) = as_rio(recv) {
            io.fd()?;
            let now = io.encodings.lock().clone();
            let e = set_encoding(
                &now,
                io.access().0,
                io.binmode.load(Relaxed),
                external,
                internal.unwrap_or(&RubyValue::Nil),
                opts,
            )?;
            *io.encodings.lock() = e;
        }
        Ok(recv.clone())
    }

    // `#autoclose = flag` -- answers the assigned value (Ruby setter convention).
    def "autoclose=" (recv, autoclose, &_blk) {
        raw_fd(recv)?;
        set_autoclose(recv, autoclose);
        Ok(autoclose.clone())
    }

    def "autoclose?" (recv, &_blk) {
        raw_fd(recv)?;
        Ok(RubyValue::Bool(
            as_rio(recv).is_none_or(|io| io.autoclose.load(Relaxed)),
        ))
    }

    // `#to_io` -- an IO answers itself.
    def "to_io" (recv, &_blk) {
        Ok(recv.clone())
    }

    // `#close_on_exec?` -- whether a program this one execs starts without the
    // descriptor. Every one ruby opens is marked so, but the standard three.
    def "close_on_exec?" (recv, &_blk) {
        // SAFETY: `fcntl` takes any integer and answers EBADF for a bad one.
        let flags = fcntl_ok(unsafe { libc::fcntl(raw_fd(recv)?, libc::F_GETFD) })?;
        Ok(RubyValue::Bool(flags & libc::FD_CLOEXEC != 0))
    }

    def "close_on_exec=" (recv, close_on_exec, &_blk) {
        let fd = raw_fd(recv)?;
        // SAFETY: `fcntl` takes any integer and answers EBADF for a bad one.
        let flags = fcntl_ok(unsafe { libc::fcntl(fd, libc::F_GETFD) })?;
        let wanted = match close_on_exec {
            RubyValue::Nil | RubyValue::Bool(false) => flags & !libc::FD_CLOEXEC,
            _ => flags | libc::FD_CLOEXEC,
        };
        if wanted != flags {
            // SAFETY: as above; `F_SETFD` reads one integer argument.
            fcntl_ok(unsafe { libc::fcntl(fd, libc::F_SETFD, wanted) })?;
        }
        Ok(close_on_exec.clone())
    }

    // `#advise(kind[, offset, len])` -- a hint to the kernel about access
    // patterns.
    def "advise" cfunc (recv, advice, offset?, len?, &_blk) {
        // Not a conversion site: CRuby's io_advise requires a bare Symbol.
        let RubyValue::Symbol(kind) = advice else {
            return Err(type_error!("advice must be a Symbol"));
        };
        let number = |v: Option<&RubyValue>| v.filter(|v| !v.is_nil()).map_or(Ok(0), offset_of);
        let (offset, len) = (number(offset)?, number(len)?);
        let kind = kind.name().to_string();
        if !ADVICE.contains(&kind.as_str()) {
            return Err(not_impl_error!("Unsupported advice: :{kind}"));
        }
        advise(raw_fd(recv)?, &kind, offset, len).map_err(|e| {
            crate::builtins::file::raise_bare_errno_named(
                &e,
                &format!("{} ({offset}, {len}, {kind})", stream_label(recv)),
            )
        })?;
        Ok(RubyValue::Nil)
    }

    // `#ungetbyte(int_or_str)` -- push bytes back so the next read returns them
    // first. An Integer is taken modulo 256.
    def "ungetbyte" (recv, byte, &_blk) {
        check_readable(recv)?;
        let bytes = match byte {
            RubyValue::Nil => return Ok(RubyValue::Nil),
            RubyValue::Int(n) => vec![(n & 0xff) as u8],
            RubyValue::BigInt(_) => {
                let low = crate::dispatch::send_value(
                    byte,
                    crate::Symbol::intern("&"),
                    &[RubyValue::Int(0xff)],
                    None,
                )?;
                vec![convert::to_index(&low)? as u8]
            }
            other => convert::to_rstr(other)?.lock().bytes().to_vec(),
        };
        unget_bytes(recv, &bytes)?;
        Ok(RubyValue::Nil)
    }

    // `#ungetc(str_or_codepoint)` -- the same for a character, which an Integer
    // names in the stream's own encoding.
    def "ungetc" (recv, char, &_blk) {
        check_readable(recv)?;
        let bytes = match char {
            RubyValue::Int(_) | RubyValue::BigInt(_) => {
                if matches!(char, RubyValue::BigInt(_)) {
                    return Err(crate::builtins::range_error!(
                        "bignum too big to convert into 'unsigned long'"
                    ));
                }
                let enc = crate::builtins::encoding::encoding_value(read_encoding(recv));
                let ch = crate::dispatch::send_value(
                    char,
                    crate::Symbol::intern("chr"),
                    &[enc],
                    None,
                )?;
                convert::to_rstr(&ch)?.lock().bytes().to_vec()
            }
            other => convert::to_rstr(other)?.lock().bytes().to_vec(),
        };
        unget_chars(recv, &bytes)?;
        Ok(RubyValue::Nil)
    }

    // `#pread(maxlen, offset[, buffer])` -- read at a fixed offset WITHOUT moving
    // the position (`pread(2)`).
    def "pread" cfunc (recv, maxlen, offset, buffer?, &_blk) {
        let n = count_of(maxlen)?;
        let offset = offset_of(offset)?;
        let buffer = out_buffer(buffer)?;
        check_readable(recv)?;
        let bytes = match n {
            0 => Vec::new(),
            _ => pread(recv, n, offset)?,
        };
        if bytes.is_empty() && n > 0 {
            if let Some(buffer) = &buffer {
                fill_buffer(buffer, bytes);
            }
            return Err(eof_error!("end of file reached"));
        }
        Ok(match buffer {
            Some(buffer) => {
                fill_buffer(&buffer, bytes);
                RubyValue::Str(buffer)
            }
            None => binary(bytes),
        })
    }

    // `#pwrite(string, offset)` -- write at a fixed offset WITHOUT moving the
    // position; answers the number of bytes written.
    def "pwrite" (recv, buffer, offset, &_blk) {
        let mut out = Rendering::for_target(&RubyValue::Nil);
        out.display(buffer)?;
        let offset = offset_of(offset)?;
        let io = writable(recv)?;
        let fd = io.fd()?;
        // SAFETY: the kernel reads at most `len` bytes of the rendering.
        match crate::gvl::without_gvl(|| unsafe {
            libc::pwrite(fd, out.bytes.as_ptr().cast(), out.bytes.len(), offset)
        }) {
            n if n >= 0 => Ok(RubyValue::Int(n as i64)),
            _ => Err(io.os_error(&std::io::Error::last_os_error(), "rb_io_pwrite")),
        }
    }

    // `#reopen(other_io)` / `#reopen(path[, mode][, opts])` -- `rb_io_reopen`:
    // the receiver KEEPS its descriptor NUMBER and starts referring to the
    // target, which is the whole point (`$stderr.reopen(path)` redirects fd 2,
    // so a child process and a C-level write follow it too).
    def "reopen" cfunc (recv, target, mode?, **opts!, &_blk) {
        if mode.is_none()
            && opts.is_none()
            && let Some(other) = io_of(target)?
        {
            reopen_io(recv, &other)?;
        } else {
            reopen_path(recv, target, mode, opts)?;
        }
        Ok(recv.clone())
    }

    // `IO.pipe` -- a `[reader, writer]` pair over a `pipe(2)`; each end is a plain
    // `IO`. With a block, yields the pair and closes both ends afterward.
    def self."pipe" cfunc (recv, external?, internal?, **opts!, &block) {
        let (r, w) = pipe(recv, external, internal, opts)?;
        let pair = RubyValue::Array(crate::collections::array_new(vec![r.clone(), w.clone()]));
        let Some(RubyValue::Proc(p)) = block else {
            return Ok(pair);
        };
        let out = p.call(&[pair]);
        close_given(&r)?;
        close_given(&w)?;
        out
    }

    // `IO.popen([env,] cmd, mode = "r" [, opts])` -- spawn `cmd` with the far end
    // of a pipe as its stdout (`"r"`), its stdin (`"w"`), or both (`"r+"`/`"w+"`),
    // answering the near end as an IO that knows its child: `#pid` answers the
    // child's, and `#close` reaps it into `$?`. `cmd` is a shell String or a
    // direct argv Array; env and options hashes ride through the spawn builder.
    // A duplex mode uses a `socketpair(2)` so ONE descriptor serves both
    // directions (the historical popen trick), keeping the handle on the
    // ordinary pipe backend. With a block, yields the IO and closes it after.
    def self."popen" cfunc (recv, *args, **opts!, &block) {
        let io = popen(recv, args, opts)?;
        let Some(RubyValue::Proc(p)) = block else {
            return Ok(io);
        };
        let out = p.call(std::slice::from_ref(&io));
        if io.is_nil() {
            // The child of `popen("-")`, whose program this block was.
            out?;
            flush_before_fork();
            // SAFETY: ends the child without running the parent's handlers.
            unsafe { libc::_exit(0) };
        }
        // The close both drops the fd and reaps the child into `$?`, so the block
        // form leaves `$?` set even when the block never read to EOF.
        let _ = close_io(&io);
        out
    }

    // `IO.copy_stream(src, dst, copy_length = nil, src_offset = nil)` -- copy
    // `src` to `dst`, answering the byte count.
    //
    // Each end is either an IO-like object (read from / written to at its
    // current position, via `read`/`write`) or a filename (String/`to_path`).
    //
    // `copy_length` is what rubygems unpacks every `.gem` with
    // (`copy_stream(tar.io, out, entry.size)`); ignoring it would append
    // the rest of the archive to every extracted file.
    def self."copy_stream" cfunc (_recv, src, dst, copy_length?, src_offset?, &_blk) {
        copy_stream(src, dst, copy_length, src_offset)
    }

    // `IO.sysopen(path, mode = "r", perm = 0o666)` -- open and answer the raw fd
    // Integer (the caller owns closing it). Same flag rules as `File.open`,
    // through the same helper, so an `IO.new(fd, "w")` over the result can
    // write.
    def self."sysopen" cfunc (_recv, path, mode?, perm?, &_blk) {
        use std::os::fd::IntoRawFd;
        let path = crate::builtins::file::path_arg(path, "sysopen")?;
        let m = open_mode(mode, perm, None)?;
        let f = open_file(&path, m.flags, m.perm)?;
        Ok(RubyValue::Int(i64::from(f.into_raw_fd())))
    }

    // `IO.select(read, write, except, timeout = nil)` -- which of the given
    // handles are ready, as `[readable, writable, exceptional]`, or nil if the
    // timeout expires first. One `poll(2)` over every listed descriptor; a handle
    // may appear in more than one list and is polled once per appearance, so the
    // answer keeps each list's own order.
    def self."select" (_recv, read?, write?, error?, timeout?, &_blk) {
        select(read, write, error, timeout)
    }

    // `IO.try_convert(obj)`: `obj` if it is already an IO, its `to_io` if it
    // defines one, else nil.
    def self."try_convert" (_recv, object, &_blk) {
        if as_rio(object).is_some() {
            return Ok(object.clone());
        }
        let sym = crate::Symbol::intern("to_io");
        if !crate::dispatch::responds_to_value(object, sym, true) {
            return Ok(RubyValue::Nil);
        }
        let answer = crate::dispatch::send_value(object, sym, &[], None)?;
        if answer.is_nil() || as_rio(&answer).is_some() {
            return Ok(answer);
        }
        Err(crate::builtins::type_error!(
            "can't convert {0} to IO ({0}#to_io gives {1})",
            crate::builtins::convert_name_of(object),
            crate::builtins::class_name_of(&answer)
        ))
    }

    // `IO.new` -- and, through the singleton class File inherits, `File.new`.
    //
    // CRuby defines this trio on IO ALONE (`io.c`'s `Init_IO`; the
    // `rb_define_singleton_method(rb_cFile, "open", ...)` beside it sits inside
    // an `#if 0` that exists only to make RDoc document `File::open`). The
    // RECEIVER then decides what the first argument means, because
    // `rb_io_s_new` calls `klass.new`, which reaches `rb_file_initialize` for a
    // File and `rb_io_initialize` for an IO. That one indirection is why
    // `File.method(:new).owner` answers `#<Class:IO>`, why the same method
    // reports `1..3` to File and `1..2` to IO, and why `Class.new(File).new`
    // answers an instance of the subclass.
    //
    // A block here is a mistake -- `new` never yields -- so CRuby warns and
    // hands back the handle anyway.
    def self."new" cfunc allocs (recv, *args, **opts!, &block) {
        if block.is_some() {
            // The RECEIVER's own name, not its class's -- CRuby's
            // `rb_obj_as_string(klass)`.
            let name = recv.to_display_string();
            crate::builtins::warning::rb_warn(&format!(
                "{name}::new() does not take block; use {name}::open() instead"
            ));
        }
        new_handle(recv, args, opts)
    }

    // `IO.open` / `File.open` -- `new`, plus the block form: the handle is
    // yielded and CLOSED afterwards no matter how the block leaves (return,
    // raise, break), answering the block's value. Without a block the caller
    // gets the open handle to close.
    def self."open" cfunc allocs (recv, *args, **opts!, &block) {
        let io = new_handle(recv, args, opts)?;
        let Some(RubyValue::Proc(p)) = block else {
            return Ok(io);
        };
        // The close must happen on EVERY exit path, which is what makes this
        // the idiom it is -- run the block, stash its outcome, close, and only
        // then propagate.
        let out = p.call(std::slice::from_ref(&io));
        close_given(&io)?;
        out
    }

    // `IO.for_fd` is `IO.new`'s DESCRIPTOR form on any receiver: CRuby's
    // `rb_io_s_for_fd` allocates the receiver and then calls `rb_io_initialize`
    // by name rather than dispatching, so `File.for_fd(fd)` reads a descriptor
    // where `File.new(fd)` would still be asking File what its argument means.
    def self."for_fd" cfunc allocs (recv, *args, **opts!, &_block) {
        crate::builtins::check_arity(args.len(), 1, Some(2))?;
        let io = io_from_fd(&args[0], args.get(1), opts, tags_file(recv))?;
        tag_receiver_class(&io, recv);
        Ok(io)
    }

    private def "initialize" cfunc (recv, *args, **opts!, &_block) {
        let Some(io) = as_rio(recv) else {
            return Err(crate::builtins::type_error!("not an IO"));
        };
        initialize_io(io, args, opts)?;
        Ok(recv.clone())
    }

    // `#initialize_copy` -- adopt a `dup(2)` of the other handle's descriptor
    // (the two share a file position, as CRuby's `IO#dup` pair does). A copy of
    // a std stream is a plain IO on a descriptor of its own, which is what lets
    // `saved = $stdout.dup; $stdout.reopen(log); $stdout.reopen(saved)` get the
    // first stream back.
    private def "initialize_copy"(recv, other) {
        let (Some(io), Some(src)) = (as_rio(recv), as_rio(other)) else {
            return Err(crate::builtins::type_error!(
                "initialize_copy should take same class object"
            ));
        };
        copy_handle(io, src)?;
        Ok(recv.clone())
    }

    // `io/console`'s additions to IO. The rows are declared here, with the rest
    // of IO's surface, because one class owns one table; the termios work they
    // stand on earns its own file.
    //
    // The `require` is ceremony -- the rows stand whether or not a program
    // writes one, which is what `gated` says. The `cfg` is a different
    // question: it asks whether the ext was COMPILED IN, and without it
    // `crate::ext::io_console` does not exist to call.

    #[cfg(feature = "ext-io-console")]
    def "winsize=" gated "io/console" (recv, _size) {
        crate::ext::io_console::winsize_set(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "raw" gated "io/console" (recv, *_args) {
        crate::ext::io_console::raw(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "raw!" gated "io/console" (recv, *_args) {
        crate::ext::io_console::raw_bang(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "cooked" gated "io/console" (recv) {
        crate::ext::io_console::cooked(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "cooked!" gated "io/console" (recv) {
        crate::ext::io_console::cooked_bang(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "echo?" gated "io/console" (recv) {
        crate::ext::io_console::echo_p(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "echo=" gated "io/console" (recv, _echo) {
        crate::ext::io_console::echo_set(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "noecho" gated "io/console" (recv) {
        crate::ext::io_console::noecho(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "getch" gated "io/console" (recv, *_args) {
        crate::ext::io_console::getch(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "getpass" gated "io/console" (recv, *_args) {
        crate::ext::io_console::getpass(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "input_pending?" gated "io/console" (recv) {
        crate::ext::io_console::input_pending_p(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "iflush" gated "io/console" (recv) {
        crate::ext::io_console::iflush(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "oflush" gated "io/console" (recv) {
        crate::ext::io_console::oflush(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "ioflush" gated "io/console" (recv) {
        crate::ext::io_console::ioflush(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "ttyname" gated "io/console" (recv) {
        crate::ext::io_console::ttyname(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "console_mode" gated "io/console" (recv) {
        crate::ext::io_console::console_mode(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "console_mode=" gated "io/console" (recv, _mode) {
        crate::ext::io_console::console_mode_set(recv, __args, __block)
    }

    // `rb_f_notimplement` raises before any arity check, so BOTH of these
    // take whatever they are given and always refuse. Measured: `pressed?`
    // with 0, 1 and 2 arguments is NotImplementedError every time, and
    // `respond_to?` answers false for both (see `reflect::responds_to_value`).
    #[cfg(feature = "ext-io-console")]
    def "pressed?" gated "io/console" (recv, *_args) {
        crate::ext::io_console::pressed_p(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "check_winsize_changed" gated "io/console" (recv, *_args) {
        crate::ext::io_console::check_winsize_changed(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "beep" gated "io/console" (recv) {
        crate::ext::io_console::beep(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "clear_screen" gated "io/console" (recv) {
        crate::ext::io_console::clear_screen(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "erase_line" gated "io/console" (recv, _mode) {
        crate::ext::io_console::erase_line(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "erase_screen" gated "io/console" (recv, _mode) {
        crate::ext::io_console::erase_screen(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "goto" gated "io/console" (recv, _line, _column) {
        crate::ext::io_console::goto(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "goto_column" gated "io/console" (recv, _column) {
        crate::ext::io_console::goto_column(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "cursor" gated "io/console" (recv) {
        crate::ext::io_console::cursor(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "cursor=" gated "io/console" (recv, _position) {
        crate::ext::io_console::cursor_set(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "cursor_up" gated "io/console" (recv, _n) {
        crate::ext::io_console::cursor_up(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "cursor_down" gated "io/console" (recv, _n) {
        crate::ext::io_console::cursor_down(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "cursor_left" gated "io/console" (recv, _n) {
        crate::ext::io_console::cursor_left(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "cursor_right" gated "io/console" (recv, _n) {
        crate::ext::io_console::cursor_right(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "scroll_forward" gated "io/console" (recv, _n) {
        crate::ext::io_console::scroll_forward(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def "scroll_backward" gated "io/console" (recv, _n) {
        crate::ext::io_console::scroll_backward(recv, __args, __block)
    }

    // `IO.console` -- the controlling terminal, from `io/console`. Variadic:
    // `IO.console(:close)` and `IO.console(meth, *args)` are both real forms.
    #[cfg(feature = "ext-io-console")]
    def self."console" cfunc gated "io/console" (recv, *_args) {
        crate::ext::io_console::io_class_console(recv, __args, __block)
    }

    // `io/console/size`'s two rows -- a separate require in ruby, so a
    // separate gate here. irb, debug and power_assert all reach for them.
    #[cfg(feature = "ext-io-console")]
    def self."console_size" cfunc gated "io/console/size" (recv) {
        crate::ext::io_console::io_class_console_size(recv, __args, __block)
    }

    #[cfg(feature = "ext-io-console")]
    def self."default_console_size" cfunc gated "io/console/size" (recv) {
        crate::ext::io_console::io_class_default_console_size(recv, __args, __block)
    }

    // The whole-file family. `File` inherits it.

    def self."read" cfunc (_recv, path, length?, offset?, more?, **opts!, &_blk) {
        // `rb_scan_args` counts the options among the three it takes.
        if more.is_some() && !matches!(more, Some(RubyValue::Nil)) {
            return Err(crate::builtins::arity_err(4, 1, Some(3)));
        }
        read_file(path, length, offset, opts)
    }

    def self."write" cfunc (_recv, path, data, offset?, **opts!, &_blk) {
        write_file(path, data, offset, opts, false)
    }

    // `binread` always answers ASCII-8BIT bytes, no transcoding.
    def self."binread" cfunc (_recv, path, length?, offset?, &_blk) {
        binread_file(path, length, offset)
    }

    def self."binwrite" cfunc (_recv, path, data, offset?, **opts!, &_blk) {
        write_file(path, data, offset, opts, true)
    }

    def self."readlines" cfunc (_recv, path, sep?, limit?, **opts!, &_blk) {
        let how = line_args(&given([sep, limit]), opts)?;
        readlines_of_file(path, &how, opts)
    }

    // `IO.foreach(path)` -- yield each line; without a block, an Enumerator.
    def self."foreach" cfunc (recv, path, sep?, limit?, **opts!, &block) {
        let p = crate::builtins::block_or_enum!(recv, __args, block);
        let how = line_args(&given([sep, limit]), opts)?;
        foreach_of_file(path, &how, opts, &p)
    }
}

/// The `IO::SEEK_*` and `IO::READABLE`/`WRITABLE`/`PRIORITY` constants --
/// seeded from generated `main()` beside the stdio ones. The open/lock flags
/// are NOT here: those are `File::Constants`, which `IO` includes.
pub fn seed_io_constants() {
    let io = zeo_abi::IO_CLASS.0;
    crate::constants::const_set(io, "SEEK_SET", RubyValue::Int(0));
    crate::constants::const_set(io, "SEEK_CUR", RubyValue::Int(1));
    crate::constants::const_set(io, "SEEK_END", RubyValue::Int(2));
    // Sparse-file seeks. Darwin has no `SEEK_HOLE`/`SEEK_DATA` in libc, so the
    // values are CRuby's own (`io.c` defines them unconditionally).
    crate::constants::const_set(io, "SEEK_HOLE", RubyValue::Int(3));
    crate::constants::const_set(io, "SEEK_DATA", RubyValue::Int(4));
    // The `IO#wait` event mask.
    crate::constants::const_set(io, "READABLE", RubyValue::Int(READABLE));
    crate::constants::const_set(io, "PRIORITY", RubyValue::Int(PRIORITY));
    crate::constants::const_set(io, "WRITABLE", RubyValue::Int(WRITABLE));
}
