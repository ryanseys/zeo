//! The handle itself: what an `IO` object holds, how it reads its own
//! descriptor back, and the questions every other file here asks of it.

use super::*;
use std::sync::atomic::AtomicU8;

#[derive(Clone, Copy, PartialEq)]
pub enum StdStream {
    Stdout,
    Stderr,
    Stdin,
}

/// What an IO actually reads/writes. The std streams are process-global
/// handles (nothing to own); a File owns its open descriptor.
pub enum IoBackend {
    Std(StdStream),
    /// `IO.allocate` -- a handle that has never been opened. Distinct from a
    /// CLOSED one: ruby says `uninitialized stream` here and `closed stream`
    /// there, and names an uninitialized handle by address rather than by the
    /// path it has not got.
    Uninit,
    /// An open file. `None` after `close` -- a closed IO is not a dangling
    /// one: every operation on it raises IOError, which is what real Ruby
    /// does and what a plain `Option::take` gives us for free.
    File(Option<std::fs::File>),
    /// One end of an `IO.pipe`. Backed by a real fd (wrapped in a `File` for
    /// its `Read`/`Write`), but reports `IO` rather than `File` for `#class`
    /// and has no path -- a pipe is a plain IO, not a File.
    Pipe(Option<std::fs::File>),
}

impl IoBackend {
    /// Close the underlying descriptor (a no-op for the std streams), leaving a
    /// closed handle -- what `#close`/`#close_read`/`#close_write` need.
    ///
    /// The descriptor leaves through `close(2)` rather than through dropping
    /// the `File`, because the same fd may be under a SECOND IO (`IO.new(
    /// f.fileno)`, which autocloses too). Ruby's second close simply fails
    /// EBADF; Rust's `File` drop ABORTS the process on a failed close
    /// ("IO Safety violation: owned file descriptor already closed"), which
    /// killed the program at exit after it had run to completion. The result
    /// is handed back so `#close` can raise where ruby raises and teardown can
    /// stay quiet, which is the difference ruby itself draws.
    pub(super) fn close_file(&mut self) -> std::io::Result<()> {
        use std::os::fd::IntoRawFd;
        match self {
            IoBackend::File(slot) | IoBackend::Pipe(slot) => {
                let Some(f) = slot.take() else {
                    return Ok(());
                };
                // SAFETY: the fd was owned by the `File` just taken apart, and
                // `into_raw_fd` gives up that ownership -- so this is the one
                // and only close of it from here.
                match unsafe { libc::close(f.into_raw_fd()) } {
                    0 => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                }
            }
            IoBackend::Std(_) | IoBackend::Uninit => Ok(()),
        }
    }

    /// Give the descriptor up WITHOUT closing it -- what `autoclose = false`
    /// promises, since the number belongs to whoever handed it over.
    pub(super) fn release_file(&mut self) {
        use std::os::fd::IntoRawFd;
        match self {
            IoBackend::File(slot) | IoBackend::Pipe(slot) => {
                if let Some(f) = slot.take() {
                    // Deliberately unclosed: the descriptor outlives us.
                    let _ = f.into_raw_fd();
                }
            }
            IoBackend::Std(_) | IoBackend::Uninit => {}
        }
    }
}

impl Drop for RIo {
    fn drop(&mut self) {
        self.end_output();
        let mut backend = self.backend.lock();
        use std::os::fd::AsRawFd;
        let fd = match &*backend {
            IoBackend::File(Some(f)) | IoBackend::Pipe(Some(f)) => f.as_raw_fd(),
            _ => return,
        };
        if self.autoclose.load(Relaxed) && fd > 2 {
            // Ruby closes at teardown and says nothing about a descriptor a
            // second IO already closed -- see `close_file`, which is also why
            // the `File` must not be left to drop itself.
            let _ = backend.close_file();
        } else {
            backend.release_file();
        }
    }
}

pub struct RIo {
    /// `Mutex` because reading MOVES the file position -- an IO is mutable
    /// shared state even behind an `Arc`, unlike the stateless std-stream
    /// singletons this started as.
    pub(super) backend: parking_lot::Mutex<IoBackend>,
    /// The path this was opened from, for error messages and `#path`. `None`
    /// when there is no associated file (a pipe, a std stream, or a
    /// `File.new(fd)` given no `path:`) -- distinct from `Some("")`, which
    /// `File.new(fd, path: "")` produces and `#path` must answer as `""`.
    /// Behind a `Mutex` because `#reopen` REPLACES it: the receiver keeps its
    /// descriptor number and takes on the target file.
    pub(super) path: parking_lot::Mutex<Option<String>>,
    /// The `open(2)` flags this handle was opened with, when the caller named
    /// any. `#reopen(path)` with no mode of its own opens the target with them.
    pub(super) flags: parking_lot::Mutex<Option<libc::c_int>>,
    /// Which directions it may be used in -- see [`RIo::access`].
    access: AtomicU8,
    /// The threads waiting for this descriptor, for `#close` to end.
    pub(super) waiting: Waiters,
    /// `#lineno` -- the count of lines read via `gets`/`readline`/`each_line`,
    /// which CRuby tracks per-IO and lets a program set with `lineno=`.
    pub(super) lineno: std::sync::atomic::AtomicI64,
    /// `#binmode?` -- on Unix binary vs text mode has no behavioural effect
    /// (no CRLF translation), so this only records what `#binmode` was told,
    /// exactly what `#binmode?` reports.
    pub(super) binmode: std::sync::atomic::AtomicBool,
    /// `#autoclose?` -- whether closing this IO closes its fd. Defaults to
    /// true; a program may clear it (`autoclose = false`) to keep the fd open.
    pub(super) autoclose: std::sync::atomic::AtomicBool,
    /// `#sync` -- whether a write reaches the descriptor at once: true for
    /// STDERR, a socket, a popen handle, and a pipe's write end; false for a
    /// file, STDOUT, STDIN, and a pipe's read end.
    pub(super) sync: std::sync::atomic::AtomicBool,
    /// `Kernel#freeze`'s own flag. It gates nothing -- what a handle holds
    /// is a descriptor, not a Ruby-visible field -- but `frozen?` answers
    /// what was written, which a hardcoded `false` did not.
    pub(super) frozen: std::sync::atomic::AtomicBool,
    /// Bytes read AHEAD of what Ruby has consumed -- see [`ReadBuf`].
    /// Reached through [`RIo::input`], never locked directly.
    rbuf: parking_lot::Mutex<ReadBuf>,
    /// What was written and the descriptor has not been given yet.
    pub(super) output: Output,
    /// A socket reports `TCPSocket`/`TCPServer` (not `IO`) for `#class`, while
    /// still using a `Pipe`-shaped fd for read/write, and a handle built by a
    /// SUBCLASS receiver (`Class.new(File).open`) reports that subclass. `0`
    /// for ordinary files, pipes, and std streams, whose class comes from the
    /// backend. Atomic because the receiver's class is known one step after
    /// the handle is built, once it is already behind an `Arc`.
    pub(super) class_override: std::sync::atomic::AtomicU32,
    /// The child this IO is connected to, for an `IO.popen` handle (0 = none).
    /// `#pid` answers it, and `#close` reaps the child and sets `$?`.
    pub(super) child_pid: std::sync::atomic::AtomicI64,
    /// What the bytes are and what a program sees them as.
    pub(super) encodings: parking_lot::Mutex<Encodings>,
    /// `#timeout`: how long one wait for this descriptor may take.
    pub(super) timeout: parking_lot::Mutex<RubyValue>,
}

/// The threads waiting for one descriptor.
#[derive(Default)]
pub(super) struct Waiters {
    threads: parking_lot::Mutex<Vec<Arc<crate::gvl::ThreadCtx>>>,
    left: parking_lot::Condvar,
}

/// One thread's place in [`Waiters`].
pub(super) struct Waiting<'a>(&'a Waiters, Arc<crate::gvl::ThreadCtx>);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut threads = self.0.threads.lock();
        if let Some(at) = threads.iter().position(|t| Arc::ptr_eq(t, &self.1)) {
            threads.swap_remove(at);
        }
        self.0.left.notify_all();
    }
}

impl Waiters {
    pub(super) fn enter(&self) -> Waiting<'_> {
        let me = crate::gvl::install_ctx();
        self.threads.lock().push(me.clone());
        Waiting(self, me)
    }

    /// Wake every OTHER thread waiting here and return once they have left:
    /// the number they poll is about to name something else, or nothing. The
    /// caller has already made the handle say so.
    fn evict(&self) {
        let me = crate::gvl::install_ctx();
        let others = |threads: &[Arc<crate::gvl::ThreadCtx>]| {
            let others = threads.iter().filter(|t| !Arc::ptr_eq(t, &me));
            others.map(|t| t.wake()).count() > 0
        };
        if !others(&self.threads.lock()) {
            return;
        }
        crate::gvl::without_gvl(|| {
            let mut threads = self.threads.lock();
            while others(&threads) {
                self.left
                    .wait_for(&mut threads, std::time::Duration::from_millis(10));
            }
        });
    }
}

impl RubyObject for RIo {
    // A File instance carries FILE_CLASS so its own MRO (`File < IO`) finds
    // File's rows before IO's; the std streams are plain IOs.
    fn class_id(&self) -> ClassId {
        match self
            .class_override
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            0 => {}
            c => return ClassId(c),
        }
        match &*self.backend.lock() {
            IoBackend::File(_) => zeo_abi::FILE_CLASS,
            IoBackend::Std(_) | IoBackend::Pipe(_) | IoBackend::Uninit => IO_CLASS,
        }
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_rc(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
    // Freezing an IO gates nothing -- what a handle holds is a descriptor,
    // not a Ruby-visible field -- but `frozen?` answers what was written,
    // the std streams included.
    fn is_frozen(&self) -> bool {
        self.frozen.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn set_frozen(&self) {
        self.frozen
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    fn ivar_values(&self) -> Vec<RubyValue> {
        Vec::new()
    }
    /// A blank of the same class: `initialize_copy`, which runs on it next,
    /// is what duplicates the descriptor.
    fn dup_object(&self, _copy_frozen: bool) -> RObj {
        let io = RIo::new(IoBackend::Uninit, None);
        io.class_override.store(self.class_id().0, Relaxed);
        Arc::new(io)
    }
}

impl RIo {
    /// This stream as a Ruby value, for a hook that is handed the stream.
    pub(super) fn value(&self) -> RubyValue {
        // SAFETY: every stream lives in the `Arc` its constructor put it in,
        // and the caller's borrow keeps that alive.
        let me = unsafe {
            Arc::increment_strong_count(self);
            Arc::from_raw(self)
        };
        RubyValue::Object(me)
    }

    /// This handle's live descriptor, or `None` once it is closed. A std
    /// stream's is its well-known number.
    pub(super) fn raw_fd(&self) -> Option<libc::c_int> {
        use std::os::fd::AsRawFd;
        match &*self.backend.lock() {
            IoBackend::File(Some(f)) | IoBackend::Pipe(Some(f)) => Some(f.as_raw_fd()),
            IoBackend::File(None) | IoBackend::Pipe(None) | IoBackend::Uninit => None,
            IoBackend::Std(StdStream::Stdin) => Some(0),
            IoBackend::Std(StdStream::Stdout) => Some(1),
            IoBackend::Std(StdStream::Stderr) => Some(2),
        }
    }

    /// The live descriptor, or the `IOError` a handle without one deserves.
    pub(super) fn fd(&self) -> Result<libc::c_int, Signal> {
        match self.raw_fd() {
            Some(fd) => Ok(fd),
            None if matches!(&*self.backend.lock(), IoBackend::Uninit) => {
                Err(io_error!("uninitialized stream"))
            }
            None => Err(io_error!("closed stream")),
        }
    }

    /// Which directions this handle may be used in, as `(read, write)`: what
    /// its mode named, or what the descriptor says when nobody named one.
    /// Asked on every read and write, so the answer is kept.
    pub(super) fn access(&self) -> (bool, bool) {
        const KNOWN: u8 = 4;
        let mut bits = self.access.load(Relaxed);
        if bits == 0 {
            let mode = match self.raw_fd() {
                Some(0) if self.is_std() => libc::O_RDONLY,
                Some(_) if self.is_std() => libc::O_WRONLY,
                // SAFETY: a plain query on a descriptor this handle owns.
                Some(fd) => match unsafe { libc::fcntl(fd, libc::F_GETFL) } {
                    -1 => libc::O_RDWR,
                    flags => flags & libc::O_ACCMODE,
                },
                None => return (true, true),
            };
            bits = KNOWN | access_bits(mode);
            self.access.store(bits, Relaxed);
        }
        (bits & 1 != 0, bits & 2 != 0)
    }

    /// Hold this handle to the directions of these `open(2)` flags, or (`None`)
    /// ask the descriptor again.
    pub(super) fn set_access(&self, flags: Option<libc::c_int>) {
        let bits = flags.map_or(0, |f| 4 | access_bits(f & libc::O_ACCMODE));
        self.access.store(bits, Relaxed);
    }

    pub(super) fn is_std(&self) -> bool {
        matches!(&*self.backend.lock(), IoBackend::Std(_))
    }

    /// The read buffer. Whoever holds it may be waiting for the GVL, so a
    /// contended lock is waited for without it.
    pub(super) fn input(&self) -> parking_lot::MutexGuard<'_, ReadBuf> {
        match self.rbuf.try_lock() {
            Some(rb) => rb,
            None => crate::gvl::without_gvl(|| self.rbuf.lock()),
        }
    }

    /// The read buffer, if nobody has it.
    pub(super) fn rbuf_now(&self) -> Option<parking_lot::MutexGuard<'_, ReadBuf>> {
        self.rbuf.try_lock()
    }

    /// Leave the descriptor as the program believes it to be, before something
    /// else uses it: what is held for it written, and read-ahead given back.
    pub(super) fn settle(&self, fd: libc::c_int) -> Result<(), Signal> {
        self.flush()?;
        self.unread(fd);
        Ok(())
    }

    /// Give read-ahead back to the descriptor.
    pub(super) fn unread(&self, fd: libc::c_int) {
        let mut rb = self.input();
        if rb.pending() > 0 {
            rb.unread(fd);
        }
    }

    /// The name an error message gives this stream, if it has one.
    pub(super) fn label(&self) -> Option<String> {
        if let Some(path) = &*self.path.lock() {
            return Some(path.clone());
        }
        match &*self.backend.lock() {
            IoBackend::Std(s) => Some(s.label().to_string()),
            _ => None,
        }
    }

    /// `rb_sys_fail_path`: the errno, with the C function and the path when
    /// the stream has one.
    pub(super) fn os_error(&self, e: &std::io::Error, site: &str) -> Signal {
        match self.label() {
            Some(path) => crate::builtins::file::raise_errno(e, site, &path),
            None => crate::builtins::file::raise_bare_errno(e),
        }
    }

    /// `rb_io_reopen`'s core: point THIS handle's descriptor at whatever `src`
    /// refers to, keeping the descriptor NUMBER. That number is the reason
    /// reopen exists -- `$stderr.reopen(path)` has to redirect fd 2 itself, so
    /// a child process and every C-level write follow it.
    pub(super) fn dup2_from(&self, src: libc::c_int) -> Result<(), Signal> {
        let dst = self.fd()?;
        if src == dst {
            return Ok(());
        }
        self.waiting.evict();
        // SAFETY: both are live descriptors this process owns; `dup2` closes
        // `dst` first, which is exactly reopen's contract.
        let done = unsafe {
            match dst {
                0..=2 => libc::dup2(src, dst),
                _ => {
                    let done = libc::dup2(src, dst);
                    libc::fcntl(dst, libc::F_SETFD, libc::FD_CLOEXEC);
                    done
                }
            }
        };
        if done < 0 {
            return Err(self.os_error(&std::io::Error::last_os_error(), "rb_io_reopen"));
        }
        *self.input() = ReadBuf::default();
        self.ask_terminal_again();
        Ok(())
    }

    /// The one place RIo's default per-handle state (unset binmode, autoclose
    /// on, no pushed-back bytes, lineno 0) is established, so every constructor
    /// agrees.
    pub(super) fn new(backend: IoBackend, path: Option<String>) -> RIo {
        let sync = matches!(backend, IoBackend::Std(StdStream::Stderr));
        RIo {
            sync: std::sync::atomic::AtomicBool::new(sync),
            backend: parking_lot::Mutex::new(backend),
            path: parking_lot::Mutex::new(path),
            flags: parking_lot::Mutex::new(None),
            access: AtomicU8::new(0),
            waiting: Waiters::default(),
            lineno: std::sync::atomic::AtomicI64::new(0),
            binmode: std::sync::atomic::AtomicBool::new(false),
            autoclose: std::sync::atomic::AtomicBool::new(true),
            frozen: std::sync::atomic::AtomicBool::new(false),
            rbuf: parking_lot::Mutex::new(ReadBuf::default()),
            output: Output::default(),
            class_override: std::sync::atomic::AtomicU32::new(0),
            child_pid: std::sync::atomic::AtomicI64::new(0),
            encodings: parking_lot::Mutex::new(Encodings::default()),
            timeout: parking_lot::Mutex::new(RubyValue::Nil),
        }
    }

    /// Close the descriptor, or hand it back when `autoclose` is off. The
    /// standard three are never closed: a program that closed `$stdout` still
    /// starts children with one.
    ///
    /// What is held is written first, and the descriptor is closed whether or
    /// not that worked. Another thread that is stuck writing it is stopped.
    pub(super) fn shut(&self) -> Result<(), Signal> {
        let Some(fd) = self.raw_fd() else {
            return Ok(());
        };
        let flushed = match self.flushed_elsewhere() {
            true => Ok(()),
            false => self.flush_for("fptr_finalize_flush"),
        };
        self.drop_output();
        self.unread(fd);
        let old = {
            let mut backend = self.backend.lock();
            let closed = match &*backend {
                IoBackend::File(_) => IoBackend::File(None),
                IoBackend::Pipe(_) => IoBackend::Pipe(None),
                IoBackend::Std(s) => {
                    self.path
                        .lock()
                        .get_or_insert_with(|| s.label().to_string());
                    IoBackend::Pipe(None)
                }
                IoBackend::Uninit => return Ok(()),
            };
            std::mem::replace(&mut *backend, closed)
        };
        self.waiting.evict();
        *self.input() = ReadBuf::default();
        let mut old = old;
        let closed = match self.autoclose.load(Relaxed) && fd > 2 {
            true => old.close_file(),
            false => {
                old.release_file();
                Ok(())
            }
        };
        flushed?;
        closed.map_err(|e| crate::builtins::file::raise_bare_errno(&e))
    }

    /// Everything back to [`RIo::new`]'s defaults, after a re-init swapped the
    /// descriptor.
    pub(super) fn reset(&self) {
        self.lineno.store(0, Relaxed);
        self.binmode.store(false, Relaxed);
        self.autoclose.store(true, Relaxed);
        self.sync.store(false, Relaxed);
        self.set_access(None);
        self.ask_terminal_again();
        *self.flags.lock() = None;
        *self.input() = ReadBuf::default();
        self.child_pid.store(0, Relaxed);
        *self.encodings.lock() = Encodings::default();
        *self.timeout.lock() = RubyValue::Nil;
    }
}

fn access_bits(accmode: libc::c_int) -> u8 {
    match accmode {
        libc::O_RDONLY => 1,
        libc::O_WRONLY => 2,
        _ => 3,
    }
}

impl StdStream {
    pub(super) fn label(self) -> &'static str {
        match self {
            StdStream::Stdin => "<STDIN>",
            StdStream::Stdout => "<STDOUT>",
            StdStream::Stderr => "<STDERR>",
        }
    }
}

/// Wrap a connected socket fd (from a `TcpStream`/`TcpListener::accept`) as a
/// value that reports `class_id` for `#class` but reads/writes like a `Pipe`.
/// Shared by `TCPSocket.new` and `TCPServer#accept` (see `builtins::socket`).
pub(crate) fn socket_value(f: std::fs::File, class_id: ClassId) -> RubyValue {
    let mut io = RIo::new(IoBackend::Pipe(Some(f)), None);
    io.class_override
        .store(class_id.0, std::sync::atomic::Ordering::Relaxed);
    // A socket is unbuffered in CRuby, so it reports `sync` true.
    io.sync = std::sync::atomic::AtomicBool::new(true);
    RubyValue::Object(Arc::new(io))
}

/// Wrap an owning raw socket descriptor (from `libc::socket`/`accept`/
/// `socketpair`) as a Ruby socket value of `class_id`, reading/writing over the
/// fd like a pipe. The fd's ownership transfers to the value (closed on GC or
/// `#close`).
///
/// # Safety
/// `fd` must be a valid, open descriptor that nothing else owns.
pub(crate) unsafe fn socket_from_raw_fd(fd: std::os::fd::RawFd, class_id: ClassId) -> RubyValue {
    use std::os::fd::FromRawFd;
    socket_value(unsafe { std::fs::File::from_raw_fd(fd) }, class_id)
}

/// A handle that was never opened, tagged as `class_id` -- what `allocate`
/// answers for `IO`, `File` and every socket class. `class_id` is carried
/// explicitly because [`IoBackend::Uninit`] names no descriptor to derive it
/// from, and a blank `File` must still report `File`.
pub(crate) fn uninit_io(class_id: ClassId) -> RubyValue {
    let io = RIo::new(IoBackend::Uninit, None);
    io.class_override
        .store(class_id.0, std::sync::atomic::Ordering::Relaxed);
    RubyValue::Object(Arc::new(io))
}

pub(super) fn io_allocate() -> RubyValue {
    uninit_io(IO_CLASS)
}

/// The raw descriptor behind a socket-backed IO value (a `TCPSocket`/`Socket`/
/// ... created via [`socket_value`]), or `None` if the receiver is not an open
/// fd-backed IO. The fd stays owned by the value -- callers borrow it for
/// `libc` calls (`getsockname`, `setsockopt`, `send`, ...) and must not close
/// it. A closed socket answers `None`, so callers raise `IOError` on it.
pub(crate) fn socket_raw_fd(recv: &RubyValue) -> Option<std::os::fd::RawFd> {
    use std::os::fd::AsRawFd;
    let io = as_rio(recv)?;
    match &*io.backend.lock() {
        IoBackend::Pipe(Some(f)) | IoBackend::File(Some(f)) => Some(f.as_raw_fd()),
        _ => None,
    }
}

pub(super) fn std_io(stream: StdStream) -> RubyValue {
    RubyValue::Object(Arc::new(RIo::new(IoBackend::Std(stream), None)))
}

/// Wrap an already-open file as a Ruby `File` value.
pub(crate) fn file_value(f: std::fs::File, path: Option<String>) -> RubyValue {
    RubyValue::Object(Arc::new(RIo::new(IoBackend::File(Some(f)), path)))
}

/// How many bytes an `ioctl` request number says its argument buffer holds.
///
/// The request encodes the size in bits 16..29 on every platform zeo builds
/// for -- BSD's `IOCPARM_LEN` and Linux's `_IOC_SIZE` are the same field. A
/// request that encodes nothing answers 0, and the caller's own String length
/// stands.
pub(super) fn ioctl_param_len(request: libc::c_ulong) -> usize {
    // Linux requests older than the encoding say nothing of a size, and one
    // that does may still write more than it says.
    match cfg!(target_os = "linux") {
        true => (((request >> 16) & 0x3fff) as usize).max(256),
        false => ((request >> 16) & 0x1fff) as usize,
    }
}

/// Wrap one end of an `IO.pipe` (from an owned fd) as a Ruby `IO` value.
pub(crate) fn pipe_value(f: std::fs::File) -> RubyValue {
    RubyValue::Object(Arc::new(RIo::new(IoBackend::Pipe(Some(f)), None)))
}

/// [`pipe_value`] with a `#path` -- a pty master, whose name is the slave's
/// device under CRuby's `masterpty:` prefix rather than a node of its own.
pub(crate) fn pipe_value_named(f: std::fs::File, path: String) -> RubyValue {
    RubyValue::Object(Arc::new(RIo::new(IoBackend::Pipe(Some(f)), Some(path))))
}

/// Whether this IO has been `#close`d -- the `IO::Buffer` entry points
/// raise IOError "closed stream" before touching the fd.
pub(crate) fn io_is_closed(recv: &RubyValue) -> bool {
    as_rio(recv).is_some_and(|io| {
        matches!(
            &*io.backend.lock(),
            IoBackend::File(None) | IoBackend::Pipe(None)
        )
    })
}

pub fn as_rio(recv: &RubyValue) -> Option<&RIo> {
    match recv {
        RubyValue::Object(o) => o.as_any().downcast_ref::<RIo>(),
        _ => None,
    }
}

/// The `FMODE_*` word `rb_io_mode` answers a C extension, from what this
/// handle was opened with. The numbers are `ruby/io.h`'s own.
///
/// CRuby keeps this word in `fptr->mode`; zeo keeps what an open named and
/// builds the word on demand. The three bits it cannot report: `DUPLEX` (zeo
/// has no tied write half -- see `rb_io_set_write_io`), `TEXTMODE` (nothing on
/// a Unix stream distinguishes it from binary), and `SETENC_BY_BOM` (a
/// transient of the open, not kept).
pub fn fmode_bits(recv: &RubyValue) -> i32 {
    const READABLE: i32 = 0x0000_0001;
    const WRITABLE: i32 = 0x0000_0002;
    const BINMODE: i32 = 0x0000_0004;
    const SYNC: i32 = 0x0000_0008;
    const TTY: i32 = 0x0000_0010;
    const APPEND: i32 = 0x0000_0040;
    const CREATE: i32 = 0x0000_0080;
    const EXCL: i32 = 0x0000_0400;
    const TRUNC: i32 = 0x0000_0800;

    let Some(io) = as_rio(recv) else {
        return 0;
    };
    let (reads, writes) = io.access();
    let flags = io.flags.lock().unwrap_or(0);
    let mut bits = 0;
    for (on, bit) in [
        (reads, READABLE),
        (writes, WRITABLE),
        (flags & libc::O_APPEND != 0, APPEND),
        (flags & libc::O_CREAT != 0, CREATE),
        (flags & libc::O_EXCL != 0, EXCL),
        (flags & libc::O_TRUNC != 0, TRUNC),
    ] {
        if on {
            bits |= bit;
        }
    }
    if io.binmode.load(std::sync::atomic::Ordering::Relaxed) {
        bits |= BINMODE;
    }
    if io.sync.load(std::sync::atomic::Ordering::Relaxed) {
        bits |= SYNC;
    }
    // Asked of the descriptor rather than of `#tty?`, which answers false for
    // anything that is not a std stream -- a pty a gem opened is a tty, and
    // this word is what a gem checks before turning on line buffering.
    if let Ok(fd) = raw_fd(recv)
        // SAFETY: a plain query on a descriptor this handle owns.
        && unsafe { libc::isatty(fd) } == 1
    {
        bits |= TTY;
    }
    bits
}

/// The receiver's descriptor.
pub(crate) fn raw_fd(recv: &RubyValue) -> Result<libc::c_int, Signal> {
    match as_rio(recv) {
        Some(io) => io.fd(),
        None => Err(io_error!("not a file")),
    }
}

/// How CRuby names a stream in an `Errno` message: `<STDIN>` and friends for a
/// std stream, the path for a file, empty for anything else.
pub(crate) fn stream_label(recv: &RubyValue) -> String {
    as_rio(recv).and_then(RIo::label).unwrap_or_default()
}

pub(crate) fn stream_of(recv: &RubyValue) -> Option<StdStream> {
    match &*as_rio(recv)?.backend.lock() {
        IoBackend::Std(s) => Some(*s),
        IoBackend::File(_) | IoBackend::Pipe(_) | IoBackend::Uninit => None,
    }
}

/// Run `f` over the receiver's descriptor, or raise the `IOError` a closed
/// receiver deserves. Runs without the
/// GVL: some of what callers do here (`flock`) can block.
///
/// `f` is handed the path for its error messages.
pub(crate) fn with_file<T>(
    recv: &RubyValue,
    f: impl FnOnce(&mut std::fs::File, &str) -> Result<T, Signal>,
) -> Result<T, Signal> {
    use std::os::fd::FromRawFd;
    let Some(io) = as_rio(recv) else {
        return Err(io_error!("not a file"));
    };
    let fd = io.fd()?;
    let path = io.label().unwrap_or_default();
    // SAFETY: the descriptor is the handle's; `ManuallyDrop` keeps this second
    // owner from closing it.
    let mut file = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
    crate::gvl::without_gvl(|| f(&mut file, &path))
}

/// `rb_io_flush_raw(io, 0)`: what the receiver holds is written, before the
/// file behind it is asked about.
pub(crate) fn flush_io(recv: &RubyValue) -> Result<(), Signal> {
    as_rio(recv).map_or(Ok(()), RIo::flush)
}

/// CRuby checks the mode BEFORE touching the descriptor, so a write to a
/// read-only handle is an `IOError`, not the kernel's `EBADF`.
pub(super) fn writable(recv: &RubyValue) -> Result<&RIo, Signal> {
    let Some(io) = as_rio(recv) else {
        return Err(io_error!("not a file"));
    };
    io.check_writable().map(|()| io)
}

impl RIo {
    pub(super) fn check_writable(&self) -> Result<(), Signal> {
        self.fd()?;
        match self.access().1 {
            true => Ok(()),
            false => Err(io_error!("not opened for writing")),
        }
    }
}

pub(crate) fn check_writable(recv: &RubyValue) -> Result<(), Signal> {
    writable(recv).map(|_| ())
}
