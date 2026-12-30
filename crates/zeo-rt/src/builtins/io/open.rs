//! Opening and closing: what a mode string and an options Hash say, how a
//! descriptor becomes a handle, and what the two non-blocking answers are.

use super::*;

/// `klass.new`'s body for the whole open family: the RECEIVER decides what the
/// first argument means, because CRuby reaches `rb_file_initialize` for a File
/// and `rb_io_initialize` for an IO. Their parameter lists differ, so the arity
/// range does too -- one method reporting `1..3` to File and `1..2` to IO.
pub(super) fn new_handle(
    recv: &RubyValue,
    args: &[RubyValue],
    opts: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let RubyValue::Class(class) = recv else {
        return Err(type_error!("not a class"));
    };
    if !matches!(*class, IO_CLASS | zeo_abi::FILE_CLASS)
        || crate::dispatch::reopened_in_chain(*class, crate::symbol::wk::initialize())
    {
        let args = args.iter().chain(opts).cloned().collect::<Vec<_>>();
        return construct_subclass(*class, &args, None);
    }
    let io = uninit_io(*class);
    if let Some(rio) = as_rio(&io) {
        match *class == IO_CLASS {
            true => initialize_io(rio, args, opts)?,
            false => initialize_file(rio, args, opts)?,
        }
    }
    Ok(io)
}

/// `IO#initialize`: a descriptor, and how to use it. One that held another
/// already lets go of it rather than close it.
pub(super) fn initialize_io(
    io: &RIo,
    args: &[RubyValue],
    opts: Option<&RubyValue>,
) -> Result<(), Signal> {
    crate::builtins::check_arity(args.len(), 1, Some(2))?;
    let file = matches!(&*io.backend.lock(), IoBackend::File(_))
        || crate::dispatch::ancestors_of_value(io.class_id()).contains(&zeo_abi::FILE_CLASS);
    adopt(io, &args[0], args.get(1), opts, file)
}

/// `rb_file_initialize`: a path to open, or an Integer for a descriptor that
/// is open already.
pub(crate) fn initialize_file(
    io: &RIo,
    args: &[RubyValue],
    opts: Option<&RubyValue>,
) -> Result<(), Signal> {
    if !matches!(&*io.backend.lock(), IoBackend::Uninit) {
        return Err(crate::builtins::runtime_error!("reinitializing File"));
    }
    if (1..=3).contains(&args.len())
        && !matches!(args[0], RubyValue::Str(_))
        && let Some(fd) = convert::check_to_int(&args[0])?
    {
        crate::builtins::check_arity(args.len(), 1, Some(2))?;
        return adopt(io, &fd, args.get(1), opts, true);
    }
    crate::builtins::check_arity(args.len(), 1, Some(3))?;
    let path = crate::builtins::file::path_arg(&args[0], "open")?;
    let m = open_mode(args.get(1), args.get(2), opts)?;
    let file = open_file(&path, m.flags, m.perm)?;
    *io.backend.lock() = IoBackend::File(Some(file));
    *io.path.lock() = Some(path);
    m.apply(io)
}

/// `rb_file_open` for the runtime's own opens.
pub(crate) fn open_path(
    path: &RubyValue,
    mode: Option<&RubyValue>,
    perm: Option<&RubyValue>,
    opts: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let nil = RubyValue::Nil;
    let args = [path, mode.unwrap_or(&nil), perm.unwrap_or(&nil)].map(Clone::clone);
    let io = uninit_io(zeo_abi::FILE_CLASS);
    if let Some(rio) = as_rio(&io) {
        initialize_file(rio, &args[..if perm.is_some() { 3 } else { 2 }], opts)?;
    }
    Ok(io)
}

/// `rb_sysopen`: `open(2)`, tried again after whatever a signal had to say.
pub(super) fn open_file(
    path: &str,
    flags: libc::c_int,
    perm: Option<libc::mode_t>,
) -> Result<std::fs::File, Signal> {
    use crate::builtins::file::{raise_errno, try_open};
    let c = std::ffi::CString::new(path).map_err(|_| arg_error!("string contains null byte"))?;
    loop {
        // Without the GVL: `open(2)` blocks on a FIFO with no peer.
        match crate::gvl::without_gvl(|| try_open(&c, flags, perm.unwrap_or(0o666))) {
            Ok(file) => return Ok(file),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                crate::thread::check_interrupt()?;
            }
            Err(e) => return Err(raise_errno(&e, "rb_sysopen", path)),
        }
    }
}

impl OpenMode {
    /// Put this mode onto a handle that has just taken its descriptor.
    pub(super) fn apply(&self, io: &RIo) -> Result<(), Signal> {
        io.binmode.store(self.binary, Relaxed);
        *io.encodings.lock() = self.encodings.clone();
        if self.named {
            *io.flags.lock() = Some(self.flags);
            io.set_access(Some(self.flags));
        }
        if self.by_bom && self.readable() {
            claim_bom(io)?;
        }
        Ok(())
    }
}

/// `io_set_encoding_by_bom`: read past a byte-order mark and take the encoding
/// it names. A stream without one reads what it was told to, unconverted.
pub(super) fn claim_bom(io: &RIo) -> Result<Option<crate::encoding::EncodingId>, Signal> {
    let found = take_bom(io)?;
    let mut e = io.encodings.lock();
    match found {
        Some(enc) => {
            e.ext = Some(enc);
            e.int = e.int.filter(|int| *int != enc);
        }
        None => e.ext = e.int.take().or(e.ext),
    }
    Ok(found)
}

/// Give a freshly built handle the RECEIVER's class, so `Class.new(File).open`
/// answers an instance of itself and `File.for_fd` answers a File over a
/// descriptor the backend would otherwise call a plain IO. A receiver that
/// already matches what the backend implies is left alone.
pub(super) fn tag_receiver_class(io: &RubyValue, recv: &RubyValue) {
    let RubyValue::Class(cid) = recv else { return };
    if let RubyValue::Object(o) = io
        && let Some(h) = o.as_any().downcast_ref::<RIo>()
        && h.class_id() != *cid
    {
        h.class_override
            .store(cid.0, std::sync::atomic::Ordering::Relaxed);
    }
}

/// `rb_io_initialize`: a handle over a descriptor that is open already, as a
/// File or a plain IO.
///
/// The descriptor is ADOPTED (closing the handle closes it) unless
/// `autoclose: false` says otherwise.
pub(super) fn io_from_fd(
    fd: &RubyValue,
    mode: Option<&RubyValue>,
    opts: Option<&RubyValue>,
    file: bool,
) -> Result<RubyValue, Signal> {
    let io = RIo::new(IoBackend::Uninit, None);
    adopt(&io, fd, mode, opts, file)?;
    Ok(RubyValue::Object(Arc::new(io)))
}

/// Give `io` the descriptor `fd` in place of the one it had, which is let go
/// of rather than closed.
pub(super) fn adopt(
    io: &RIo,
    fd: &RubyValue,
    mode: Option<&RubyValue>,
    opts: Option<&RubyValue>,
    file: bool,
) -> Result<(), Signal> {
    use std::os::fd::FromRawFd;
    let bare =
        |errno| crate::builtins::file::raise_bare_errno(&std::io::Error::from_raw_os_error(errno));
    // Everything is read BEFORE the descriptor is adopted: a mode or an
    // encoding that is refused must not leave a handle owning it.
    let m = open_mode(mode, None, opts)?;
    let fd = libc::c_int::try_from(convert::to_index(fd)?).map_err(|_| bare(libc::EBADF))?;
    // SAFETY: a plain query; a number that names nothing answers -1.
    let have = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if have < 0 {
        return Err(bare(libc::EBADF));
    }
    // CRuby refuses a mode the descriptor cannot serve here, rather than
    // letting a later write fail.
    if m.named {
        let have = have & libc::O_ACCMODE;
        if (m.readable() && have == libc::O_WRONLY) || (m.writable() && have == libc::O_RDONLY) {
            return Err(bare(libc::EINVAL));
        }
    }
    let option = |name| match opts {
        Some(RubyValue::Hash(h)) => {
            crate::collections::hash_get(h, &RubyValue::Symbol(crate::Symbol::intern(name)))
        }
        _ => RubyValue::Nil,
    };
    let path = match option("path") {
        RubyValue::Nil => None,
        v => Some(convert::to_rstr(&v)?.lock().to_utf8_lossy().into_owned()),
    };
    let keep = matches!(option("autoclose"), RubyValue::Bool(false));
    {
        // SAFETY: the descriptor was just confirmed open, and the caller
        // vouches it is theirs to adopt.
        let f = Some(unsafe { std::fs::File::from_raw_fd(fd) });
        let mut backend = io.backend.lock();
        backend.release_file();
        *backend = match file {
            true => IoBackend::File(f),
            false => IoBackend::Pipe(f),
        };
    }
    io.reset();
    if path.is_some() {
        *io.path.lock() = path;
    }
    io.autoclose.store(!keep, Relaxed);
    m.apply(io)?;
    if fd == 2 {
        io.sync.store(true, Relaxed);
    }
    Ok(())
}

/// Mark a freshly created raw descriptor close-on-exec, as CRuby marks every
/// fd it creates (and as Rust's own `File` opens already are). A child must
/// receive only the stdio deliberately handed to it -- a pipe write end
/// leaking into an unrelated child holds the reader's EOF open forever, the
/// classic popen-family deadlock. `dup2` at exec time clears the flag on the
/// child's own stdio copies, so redirect targets still arrive open.
pub(crate) fn set_fd_cloexec(fd: libc::c_int) {
    // SAFETY: the caller just created `fd` and owns it.
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
}

/// Wrap an `IO.popen` handle: a pipe-backed IO carrying the child's pid, so
/// `#pid` answers it and `#close` reaps the child into `$?`.
pub(crate) fn popen_value(f: std::fs::File, pid: i64) -> RubyValue {
    let io = RIo::new(IoBackend::Pipe(Some(f)), None);
    io.child_pid
        .store(pid, std::sync::atomic::Ordering::Relaxed);
    // A popen handle is unbuffered, as CRuby's is.
    io.sync.store(true, std::sync::atomic::Ordering::Relaxed);
    RubyValue::Object(Arc::new(io))
}

/// Turns `O_NONBLOCK` on or off for `fd`.
pub(crate) fn set_fd_nonblock(fd: std::os::fd::RawFd, on: bool) -> Result<(), Signal> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io_error!("closed stream"));
    }
    let next = if on {
        flags | libc::O_NONBLOCK
    } else {
        flags & !libc::O_NONBLOCK
    };
    if unsafe { libc::fcntl(fd, libc::F_SETFL, next) } < 0 {
        return Err(crate::builtins::file::raise_errno(
            &std::io::Error::last_os_error(),
            "fcntl",
            "",
        ));
    }
    Ok(())
}

/// The `exception:` keyword of the non-blocking family. True (the default)
/// RAISES on a would-block or an EOF; false answers a `:wait_*` Symbol or nil
/// instead.
pub(crate) fn nonblock_raises(opts: Option<&RubyValue>) -> Result<bool, Signal> {
    let raises = match opts {
        Some(RubyValue::Hash(h)) => modes::lookup(h, "exception"),
        _ => None,
    };
    match raises {
        None => Ok(true),
        Some(RubyValue::Bool(raises)) => Ok(raises),
        Some(v) => Err(arg_error!(
            "expected true or false as exception: {}",
            v.try_inspect_string()?
        )),
    }
}

/// What a non-blocking operation answers when it would block: the matching
/// `IO::EAGAINWait*` exception, or the `:wait_readable`/`:wait_writable` Symbol
/// under `exception: false`. The exception INCLUDES `IO::WaitReadable`/
/// `IO::WaitWritable`, which is what a retry loop rescues.
pub(crate) fn would_block(write: bool, raises: bool, ctx: &str) -> Result<RubyValue, Signal> {
    let symbol = if write {
        "wait_writable"
    } else {
        "wait_readable"
    };
    if !raises {
        return Ok(RubyValue::Symbol(crate::Symbol::intern(symbol)));
    }
    let class = if write {
        "IO::EAGAINWaitWritable"
    } else {
        "IO::EAGAINWaitReadable"
    };
    Err(crate::dispatch::raise_error(
        class,
        format!("Resource temporarily unavailable - {ctx} would block"),
    ))
}

/// `io_close`, which ends the block form of an open: the stream's own `close`,
/// unless it is closed already.
pub(super) fn close_given(io: &RubyValue) -> Result<(), Signal> {
    use crate::Symbol;
    let closed = Symbol::intern("closed?");
    if crate::dispatch::responds_to_value(io, closed, true)
        && crate::dispatch::send_value(io, closed, &[], None)?.truthy()
    {
        return Ok(());
    }
    match crate::dispatch::send_value(io, Symbol::intern("close"), &[], None) {
        Err(Signal::Raise(exc))
            if crate::dispatch::is_a_value(&exc, zeo_abi::IO_ERROR_CLASS)
                && exc.to_display_string() == "closed stream" =>
        {
            Ok(())
        }
        done => done.map(|_| ()),
    }
}

/// `#close`'s work, also run when `IO.pipe`/`IO.popen` close a handle they
/// own after a block.
pub(super) fn close_io(recv: &RubyValue) -> Result<RubyValue, Signal> {
    let Some(io) = as_rio(recv) else {
        return Ok(RubyValue::Nil);
    };
    if matches!(&*io.backend.lock(), IoBackend::Uninit) {
        return Err(io_error!("uninitialized stream"));
    }
    // A close(2) that fails is ruby's to report: closing a descriptor a second
    // IO over the same fd already closed raises `Errno::EBADF`.
    let closed = io.shut();
    let pid = io.child_pid.swap(0, Relaxed);
    if pid != 0
        && let Ok(Some((reaped, raw))) = crate::builtins::process::raw_waitpid(pid, 0)
    {
        crate::builtins::process::set_last_child_status(crate::builtins::process::new_status(
            reaped, raw,
        ));
    }
    closed.map(|()| RubyValue::Nil)
}

/// `#binmode`: bytes in and bytes out.
pub(super) fn set_binmode(recv: &RubyValue) -> Result<(), Signal> {
    if let Some(io) = as_rio(recv) {
        io.fd()?;
        io.binmode.store(true, Relaxed);
        *io.encodings.lock() = Encodings::binary();
    }
    Ok(())
}

/// `#autoclose=`'s store, also applied by `IO.new(fd, autoclose: false)`.
pub(super) fn set_autoclose(recv: &RubyValue, on: &RubyValue) {
    if let Some(io) = as_rio(recv) {
        io.autoclose.store(on.truthy(), Relaxed);
    }
}

/// `new` for a program's own subclass of `IO` or `File`: allocate, then
/// `initialize`, which is the subclass's or the row it inherits.
pub(crate) fn construct_subclass(
    class: ClassId,
    args: &[RubyValue],
    block: Option<RubyValue>,
) -> Result<RubyValue, Signal> {
    let io = io_allocate();
    tag_receiver_class(&io, &RubyValue::Class(class));
    crate::dispatch::send_value(&io, crate::symbol::wk::initialize(), args, block)?;
    Ok(io)
}

/// Whether `klass` makes Files.
///
/// `ancestors_of_value`, not the frozen chain: a class born at run time
/// (`Class.new(File)`) has no compile-time entry at all, and asking the frozen
/// registry answers "not a File" for one.
pub(super) fn tags_file(klass: &RubyValue) -> bool {
    matches!(klass, RubyValue::Class(c)
        if crate::dispatch::ancestors_of_value(*c).contains(&zeo_abi::FILE_CLASS))
}

/// `#close_read` / `#close_write`.
pub(super) fn close_half(recv: &RubyValue, how: libc::c_int) -> Result<RubyValue, Signal> {
    let Some(io) = as_rio(recv) else {
        return Ok(RubyValue::Nil);
    };
    let Some(fd) = io.raw_fd() else {
        return Ok(RubyValue::Nil);
    };
    let (reads, writes) = io.access();
    // SAFETY: a plain call; on anything but a socket it answers ENOTSOCK.
    if unsafe { libc::shutdown(fd, how) } == 0 {
        let left = match how {
            libc::SHUT_RD => writes.then_some(libc::O_WRONLY),
            _ => reads.then_some(libc::O_RDONLY),
        };
        if left.is_none() {
            return close_io(recv);
        }
        io.set_access(left);
        return Ok(RubyValue::Nil);
    }
    match how {
        libc::SHUT_RD if writes => Err(io_error!("closing non-duplex IO for reading")),
        libc::SHUT_WR if reads => Err(io_error!("closing non-duplex IO for writing")),
        _ => close_io(recv),
    }
}

/// How `#inspect` names a std stream, `#reopen`ed or not.
pub(super) fn io_label(recv: &RubyValue, s: StdStream) -> String {
    as_rio(recv)
        .and_then(RIo::label)
        .unwrap_or_else(|| s.label().to_string())
}

/// A mode as `rb_io_fmode_modestr` spells it.
fn mode_name((reads, writes): (bool, bool)) -> &'static str {
    match (reads, writes) {
        (true, true) => "r+",
        (_, true) => "w",
        _ => "r",
    }
}

fn mode_refused(io: &RIo, to: (bool, bool)) -> Signal {
    arg_error!(
        "{} can't change access mode from \"{}\" to \"{}\"",
        io.label().unwrap_or_default(),
        mode_name(io.access()),
        mode_name(to)
    )
}

/// `io_reopen`: become a second handle on what `other` has open.
pub(super) fn reopen_io(recv: &RubyValue, other: &RubyValue) -> Result<(), Signal> {
    let (Some(io), Some(orig)) = (as_rio(recv), as_rio(other)) else {
        return Ok(());
    };
    if std::ptr::eq(io, orig) {
        return Ok(());
    }
    let (_, from) = (io.fd()?, orig.fd()?);
    let access = orig.access();
    let refused = match stream_of(recv) {
        Some(StdStream::Stdin) => !access.0,
        Some(_) => !access.1,
        None => false,
    };
    if refused {
        return Err(mode_refused(io, access));
    }
    io.flush()?;
    orig.settle(from)?;
    io.dup2_from(from)?;
    let path = orig.path.lock().clone();
    if path.is_some() || !io.is_std() {
        *io.path.lock() = path;
    }
    let flags = *orig.flags.lock();
    *io.flags.lock() = flags;
    io.set_access(Some(match access {
        (true, true) => libc::O_RDWR,
        (_, true) => libc::O_WRONLY,
        _ => libc::O_RDONLY,
    }));
    let encodings = orig.encodings.lock().clone();
    *io.encodings.lock() = encodings;
    io.lineno.store(orig.lineno.load(Relaxed), Relaxed);
    io.binmode.store(orig.binmode.load(Relaxed), Relaxed);
    tag_receiver_class(recv, &RubyValue::Class(orig.class_id()));
    Ok(())
}

/// `#reopen(path)`: open the target as `mode` says, or as this handle was
/// opened when it says nothing.
pub(super) fn reopen_path(
    recv: &RubyValue,
    target: &RubyValue,
    mode: Option<&RubyValue>,
    opts: Option<&RubyValue>,
) -> Result<(), Signal> {
    use std::os::fd::AsRawFd;
    let Some(io) = as_rio(recv) else {
        return Ok(());
    };
    let path = crate::builtins::file::path_arg(target, "reopen")?;
    let asked = mode.is_some_and(|v| !v.is_nil()) || opts.is_some();
    let had = io.access();
    let flags = if asked {
        let m = open_mode(mode, None, opts)?;
        if io.is_std() && ((had.0 && !m.readable()) || (had.1 && !m.writable())) {
            return Err(mode_refused(io, (m.readable(), m.writable())));
        }
        m.apply(io)?;
        io.set_access(Some(m.flags));
        *io.flags.lock() = Some(m.flags);
        m.flags
    } else {
        let named = *io.flags.lock();
        named.unwrap_or(match had {
            // `freopen` with "w": the target is made, or emptied.
            (false, true) if io.is_std() => libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
            (false, true) => libc::O_WRONLY,
            (true, true) => libc::O_RDWR,
            _ => libc::O_RDONLY,
        })
    };
    let file = open_file(&path, flags, None)?;
    if io.raw_fd().is_none() {
        *io.backend.lock() = IoBackend::File(Some(file));
        *io.path.lock() = Some(path);
        io.ask_terminal_again();
        return Ok(());
    }
    io.flush()?;
    io.dup2_from(file.as_raw_fd())?;
    *io.path.lock() = Some(path);
    Ok(())
}

/// `IO.pipe`: both ends, close-on-exec and non-blocking, as CRuby makes them.
pub(super) fn pipe(
    klass: &RubyValue,
    external: Option<&RubyValue>,
    internal: Option<&RubyValue>,
    opts: Option<&RubyValue>,
) -> Result<(RubyValue, RubyValue), Signal> {
    let nil = RubyValue::Nil;
    let mut ext = external.unwrap_or(&nil).clone();
    let mut int = internal.unwrap_or(&nil).clone();
    let (mut binary, mut text) = (false, false);
    if let Some(RubyValue::Hash(h)) = opts {
        if let Some((e, i)) = encoding_options(h, &mut false)? {
            if !ext.is_nil() {
                return Err(arg_error!("encoding specified twice"));
            }
            let value = crate::builtins::encoding::encoding_value;
            ext = value(e.unwrap_or_else(crate::encoding::default_external));
            int = i.map_or_else(|| ext.clone(), value);
        }
        binmode_options(h, &mut binary, &mut text)?;
    }
    let (r, w) = std::io::pipe().map_err(|e| crate::builtins::file::raise_bare_errno(&e))?;
    let end = |fd: std::os::fd::OwnedFd, flags: libc::c_int| -> Result<RubyValue, Signal> {
        use std::os::fd::AsRawFd;
        set_fd_nonblock(fd.as_raw_fd(), true)?;
        if let RubyValue::Class(id) = klass
            && *id != IO_CLASS
        {
            use std::os::fd::IntoRawFd;
            let args = [
                RubyValue::Int(i64::from(fd.into_raw_fd())),
                RubyValue::Int(i64::from(flags)),
            ];
            return construct_subclass(*id, &args, None);
        }
        Ok(pipe_value(fd.into()))
    };
    let (r, w) = (
        end(r.into(), libc::O_RDONLY)?,
        end(w.into(), libc::O_WRONLY)?,
    );
    if let Some(io) = as_rio(&r) {
        let e = set_encoding(&Encodings::default(), true, false, &ext, &int, opts)?;
        *io.encodings.lock() = e;
    }
    if let Some(io) = as_rio(&w) {
        // Only the write end is unbuffered.
        io.sync.store(true, Relaxed);
    }
    if binary && ext.is_nil() {
        set_binmode(&r)?;
        set_binmode(&w)?;
    }
    Ok((r, w))
}

/// The options of `IO.popen` that are about the child rather than the stream.
fn child_options(opts: &crate::RHash) -> RubyValue {
    const CHILD: [&str; 10] = [
        "unsetenv_others",
        "pgroup",
        "new_pgroup",
        "umask",
        "chdir",
        "close_others",
        "in",
        "out",
        "err",
        "exception",
    ];
    // Anything that is not the child's is the stream's, or nobody's.
    let pairs = crate::hash_pairs(opts)
        .into_iter()
        .filter(|(k, _)| match k {
            RubyValue::Symbol(s) => {
                let name = s.name();
                CHILD.contains(&name.as_str()) || name.as_str().starts_with("rlimit_")
            }
            _ => true,
        });
    RubyValue::Hash(crate::hash_new(pairs.collect()))
}

/// `IO.popen([env,] cmd, mode = "r" [, opts])`: start `cmd` with the far end
/// of a pipe as its stdout (`"r"`), its stdin (`"w"`), or both (`"r+"`), and
/// answer the near end. `#pid` is the child's, and `#close` reaps it into `$?`.
///
/// `cmd` is a shell String, an argv Array, or `"-"`, which forks this program;
/// the child then gets nil. A duplex mode uses a `socketpair(2)`, so ONE
/// descriptor serves both directions.
pub(super) fn popen(
    klass: &RubyValue,
    args: &[RubyValue],
    opts: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    use std::os::fd::{AsRawFd, OwnedFd};
    let failed = |e: std::io::Error| crate::builtins::file::raise_bare_errno(&e);
    let mut spawn_args: Vec<RubyValue> = Vec::new();
    let mut rest = args;
    // Options may also come as a plain Hash, as `rb_io_s_popen` takes them.
    let mut last = None;
    if opts.is_none()
        && let [_, .., end] = rest
    {
        last = convert::check_to_hash(end)?;
        if last.is_some() {
            rest = &rest[..rest.len() - 1];
        }
    }
    let opts = opts.or(last.as_ref());
    if rest.len() > 1
        && !matches!(rest[0], RubyValue::Str(_) | RubyValue::Array(_))
        && let Some(env) = convert::check_to_hash(&rest[0])?
    {
        spawn_args.push(env);
        rest = &rest[1..];
    }
    crate::builtins::check_arity(rest.len(), 1, Some(2))?;
    let m = open_mode(rest.get(1), None, opts)?;
    let mut forks = false;
    let mut child: Option<RubyValue> = None;
    match convert::check_to_ary(&rest[0])? {
        Some(RubyValue::Array(a)) => {
            let mut a = a.lock().to_vec();
            // The child's own options may stand at the end of its argv.
            if a.len() > 1
                && let Some(own) = convert::check_to_hash(&a[a.len() - 1])?
                && !matches!(a[a.len() - 1], RubyValue::Str(_))
            {
                a.pop();
                child = Some(own);
            }
            if a.is_empty() {
                return Err(arg_error!(
                    "wrong number of arguments (given 0, expected 1+)"
                ));
            }
            // A one-element argv is still an argv, never a shell line.
            match &a[..] {
                [RubyValue::Str(s)] => {
                    let s = RubyValue::Str(s.clone());
                    spawn_args.push(RubyValue::Array(crate::array_new(vec![s.clone(), s])));
                }
                _ => spawn_args.extend(a),
            }
        }
        _ => {
            let cmd = convert::to_rstr(&rest[0])?;
            forks = cmd.lock().bytes() == b"-";
            spawn_args.push(RubyValue::Str(cmd));
        }
    }
    let own = match opts {
        Some(RubyValue::Hash(h)) => Some(child_options(h)),
        _ => None,
    };
    spawn_args.extend(match (child, own) {
        (Some(RubyValue::Hash(a)), Some(RubyValue::Hash(b))) => {
            let both = [crate::hash_pairs(&a), crate::hash_pairs(&b)].concat();
            Some(RubyValue::Hash(crate::hash_new(both)))
        }
        (a, b) => a.or(b),
    });
    let duplex = m.readable() && m.writable();
    let (near, far) = if duplex {
        let (a, b) = std::os::unix::net::UnixStream::pair().map_err(failed)?;
        (OwnedFd::from(a), OwnedFd::from(b))
    } else {
        let (r, w) = std::io::pipe().map_err(failed)?;
        match m.writable() {
            true => (OwnedFd::from(w), OwnedFd::from(r)),
            false => (OwnedFd::from(r), OwnedFd::from(w)),
        }
    };
    let pid = if forks {
        match crate::builtins::process::fork(None)? {
            RubyValue::Int(pid) => pid,
            _ => {
                let fd = far.as_raw_fd();
                // SAFETY: `far` is open, and the child owns its own 0 and 1.
                unsafe {
                    if m.writable() {
                        libc::dup2(fd, 0);
                    }
                    if m.readable() {
                        libc::dup2(fd, 1);
                    }
                }
                // Even `exit!` leaves nothing of what the child wrote behind.
                if let Some(out) = as_rio(&current_stdout()) {
                    out.sync.store(true, Relaxed);
                }
                return Ok(RubyValue::Nil);
            }
        }
    } else {
        let mut launch = crate::builtins::process::Launch::parse(&spawn_args, false)?;
        if duplex {
            launch.give(0, far.try_clone().map_err(failed)?);
        }
        launch.give(if m.readable() { 1 } else { 0 }, far);
        launch.start()?
    };
    set_fd_nonblock(near.as_raw_fd(), true)?;
    let io = popen_value(near.into(), pid);
    tag_receiver_class(&io, klass);
    if let Some(rio) = as_rio(&io) {
        m.apply(rio)?;
    }
    Ok(io)
}

/// `rb_io_init_copy`: a `dup(2)` of another handle's descriptor, at the
/// position the program has reached in it.
pub(super) fn copy_handle(io: &RIo, src: &RIo) -> Result<(), Signal> {
    use std::os::fd::FromRawFd;
    let fd = src.fd()?;
    src.settle(fd)?;
    // SAFETY: a plain call on an open descriptor.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if copy < 0 {
        return Err(src.os_error(&std::io::Error::last_os_error(), "rb_io_init_copy"));
    }
    // SAFETY: the kernel just handed us this descriptor to own.
    let f = Some(unsafe { std::fs::File::from_raw_fd(copy) });
    let backend = match &*src.backend.lock() {
        IoBackend::File(_) => IoBackend::File(f),
        _ => IoBackend::Pipe(f),
    };
    {
        let mut mine = io.backend.lock();
        mine.release_file();
        *mine = backend;
    }
    io.reset();
    *io.path.lock() = src.label();
    let flags = *src.flags.lock();
    *io.flags.lock() = flags;
    let access = src.access();
    io.set_access(Some(match access {
        (true, true) => libc::O_RDWR,
        (_, true) => libc::O_WRONLY,
        _ => libc::O_RDONLY,
    }));
    io.lineno.store(src.lineno.load(Relaxed), Relaxed);
    io.binmode.store(src.binmode.load(Relaxed), Relaxed);
    io.sync.store(src.sync.load(Relaxed), Relaxed);
    let encodings = src.encodings.lock().clone();
    *io.encodings.lock() = encodings;
    Ok(())
}
