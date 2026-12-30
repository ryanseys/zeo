//! Where in a stream the next operation happens, and the arguments that say
//! how much and where: offsets, counts, and the buffer a read may fill.

use super::*;

/// An integer argument (`fcntl`/`chmod` operands) through the `to_int`
/// protocol -- unlike the offset sites, a nil here is the generic "of nil into
/// Integer".
pub(crate) fn int_of(v: &RubyValue) -> Result<i64, Signal> {
    match v {
        RubyValue::Nil => Err(type_error!("no implicit conversion of nil into Integer")),
        v => convert::to_index(v),
    }
}

/// A byte-offset argument (`seek`, `pos=`, `truncate`, `pread`'s offset):
/// CRuby's NUM2OFFT. That is `rb_num2long` where `off_t` is a `long`, and
/// `rb_num2ll`, which words its refusals its own way, on Darwin.
pub(crate) fn offset_of(v: &RubyValue) -> Result<i64, Signal> {
    if cfg!(target_vendor = "apple") {
        match v {
            RubyValue::Nil => return Err(type_error!("no implicit conversion from nil")),
            RubyValue::Str(_) => return Err(type_error!("no implicit conversion from string")),
            _ => {}
        }
    }
    convert::to_index(v)
}

/// `seek`/`sysseek`'s whence: the symbols map to their constants (CRuby's
/// `interpret_seek_whence`); anything else goes through NUM2INT.
pub(super) fn whence_of(v: &RubyValue) -> Result<libc::c_int, Signal> {
    if let RubyValue::Symbol(s) = v {
        match s.name().as_str() {
            "SET" => return Ok(libc::SEEK_SET),
            "CUR" => return Ok(libc::SEEK_CUR),
            "END" => return Ok(libc::SEEK_END),
            "DATA" => return Ok(libc::SEEK_DATA),
            "HOLE" => return Ok(libc::SEEK_HOLE),
            _ => {}
        }
    }
    convert::to_index(v).map(|n| n as libc::c_int)
}

/// `#lineno=`'s argument, a C `int`.
pub(crate) fn lineno_of(v: &RubyValue) -> Result<i64, Signal> {
    let n = convert::to_index(v)?;
    match i32::try_from(n) {
        Ok(_) => Ok(n),
        Err(_) => Err(crate::builtins::range_error!(
            "integer {n} too {} to convert to 'int'",
            if n < 0 { "small" } else { "big" }
        )),
    }
}

/// The current errno, as this stream's own failure.
pub(super) fn os_error_of(recv: &RubyValue, site: &str) -> Signal {
    let e = std::io::Error::last_os_error();
    match as_rio(recv) {
        Some(io) => io.os_error(&e, site),
        None => crate::builtins::file::raise_bare_errno(&e),
    }
}

/// Move the descriptor. Read-ahead has to be given back or dropped by now.
pub(super) fn move_to(
    recv: &RubyValue,
    offset: i64,
    whence: libc::c_int,
    site: &str,
) -> Result<i64, Signal> {
    // SAFETY: a plain call on an open descriptor.
    match unsafe { libc::lseek(raw_fd(recv)?, offset as libc::off_t, whence) } {
        at if at >= 0 => Ok(at),
        _ => Err(os_error_of(recv, site)),
    }
}

/// `#seek`, `#pos=` and `#rewind`, `site` being the C function of each.
/// Whatever was pushed back is lost.
pub(super) fn seek_io(
    recv: &RubyValue,
    offset: i64,
    whence: libc::c_int,
    site: &str,
) -> Result<(), Signal> {
    if let Some(io) = as_rio(recv) {
        io.settle(io.fd()?);
    }
    flush_std(recv);
    move_to(recv, offset, whence, site)?;
    if let Some(io) = as_rio(recv) {
        *io.input() = ReadBuf::default();
    }
    Ok(())
}

/// `#pos`: the descriptor's, less what was read ahead of the program and what
/// was pushed back.
pub(super) fn tell(recv: &RubyValue) -> Result<i64, Signal> {
    flush_std(recv);
    let at = move_to(recv, 0, libc::SEEK_CUR, "rb_io_tell")?;
    let held = as_rio(recv).map_or(0, |io| io.input().pending());
    Ok((at - held as i64).max(0))
}

/// A std stream's writes go through Rust's own buffer, which has to reach the
/// descriptor before anything asks where that is.
pub(super) fn flush_std(recv: &RubyValue) {
    if stream_of(recv).is_some() {
        // What this cannot write, the next write reports.
        let _ = std::io::stdout().flush();
    }
}

pub(super) fn pread(recv: &RubyValue, n: usize, offset: i64) -> Result<Vec<u8>, Signal> {
    let fd = raw_fd(recv)?;
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(n).map_err(|_| no_memory())?;
    let room = out.spare_capacity_mut();
    // SAFETY: the kernel writes at most `n` bytes into the `n` reserved.
    let got = crate::gvl::without_gvl(|| unsafe {
        libc::pread(fd, room.as_mut_ptr().cast(), n, offset as libc::off_t)
    });
    if got < 0 {
        return Err(os_error_of(recv, "rb_io_pread"));
    }
    // SAFETY: `pread(2)` filled `got` bytes from the start.
    unsafe { out.set_len(got as usize) };
    Ok(out)
}

/// An `fstat(2)` snapshot of the open descriptor, as a `File::Stat` --
/// what `#stat`, `#mtime` and `#size` all read.
pub(crate) fn stat_value(recv: &RubyValue) -> Result<RubyValue, Signal> {
    flush_std(recv);
    crate::builtins::stat::stat_from_fd(raw_fd(recv)?)
}

/// The hints `#advise` knows.
pub(super) const ADVICE: [&str; 6] = [
    "normal",
    "sequential",
    "random",
    "willneed",
    "dontneed",
    "noreuse",
];

#[cfg(target_os = "linux")]
pub(super) fn advise(fd: libc::c_int, kind: &str, offset: i64, len: i64) -> std::io::Result<()> {
    let advice = match kind {
        "sequential" => libc::POSIX_FADV_SEQUENTIAL,
        "random" => libc::POSIX_FADV_RANDOM,
        "willneed" => libc::POSIX_FADV_WILLNEED,
        "dontneed" => libc::POSIX_FADV_DONTNEED,
        "noreuse" => libc::POSIX_FADV_NOREUSE,
        _ => libc::POSIX_FADV_NORMAL,
    };
    // SAFETY: a plain call; it answers its errno instead of setting it.
    match crate::gvl::without_gvl(|| unsafe { libc::posix_fadvise(fd, offset, len, advice) }) {
        0 => Ok(()),
        errno => Err(std::io::Error::from_raw_os_error(errno)),
    }
}

/// A system without `posix_fadvise` takes no hints, and says so to nobody.
#[cfg(not(target_os = "linux"))]
pub(super) fn advise(_: libc::c_int, _: &str, _: i64, _: i64) -> std::io::Result<()> {
    Ok(())
}

// ---------------------------------------------------------------------------
// Counted reads
// ---------------------------------------------------------------------------

/// How many bytes a counted read is asked for.
pub(super) fn count_of(v: &RubyValue) -> Result<usize, Signal> {
    let n = convert::to_index(v)?;
    usize::try_from(n).map_err(|_| arg_error!("negative length {n} given"))
}

/// The String a read is asked to fill (`io_setstrbuf`).
pub(super) fn out_buffer(v: Option<&RubyValue>) -> Result<Option<crate::RStr>, Signal> {
    let Some(v) = v.filter(|v| !v.is_nil()) else {
        return Ok(None);
    };
    let s = convert::to_rstr(v)?;
    crate::builtins::check_frozen(&RubyValue::Str(s.clone()))?;
    Ok(Some(s))
}

/// Fill it. Only the bytes change: the String keeps its own encoding.
pub(super) fn fill_buffer(buffer: &crate::RStr, bytes: Vec<u8>) {
    let mut s = buffer.lock();
    let enc = s.encoding();
    s.replace_bytes(bytes, enc);
}

/// `#readpartial` and `#sysread` around the read that sets them apart: an end
/// of file is an `EOFError`, and leaves the caller's buffer empty.
pub(super) fn counted(
    recv: &RubyValue,
    maxlen: &RubyValue,
    outbuf: Option<&RubyValue>,
    read: impl FnOnce(usize) -> Result<Vec<u8>, Signal>,
) -> Result<RubyValue, Signal> {
    let n = count_of(maxlen)?;
    let buffer = out_buffer(outbuf)?;
    check_readable(recv)?;
    let bytes = read(n)?;
    let ended = bytes.is_empty() && n > 0;
    let read = match buffer {
        Some(buffer) => {
            fill_buffer(&buffer, bytes);
            RubyValue::Str(buffer)
        }
        None => binary(bytes),
    };
    match ended {
        true => Err(eof_error!("end of file reached")),
        false => Ok(read),
    }
}

/// Optional positionals as the list the caller wrote.
pub(crate) fn given<const N: usize>(args: [Option<&RubyValue>; N]) -> Vec<RubyValue> {
    args.into_iter().flatten().cloned().collect()
}

/// `#gets`: the next line, which `$_` holds afterwards.
pub(super) fn gets(
    recv: &RubyValue,
    sep: Option<&RubyValue>,
    limit: Option<&RubyValue>,
    opts: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let how = lines_of(recv, &given([sep, limit]), opts)?;
    let line = next_line(recv, &how)?.unwrap_or(RubyValue::Nil);
    crate::globals::set_last_line(line.clone());
    Ok(line)
}
