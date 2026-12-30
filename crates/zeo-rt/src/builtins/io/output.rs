//! The write buffer: what a program has written to a stream and its
//! descriptor has not been given yet.
//!
//! A stream holds its writes back unless it is `#sync` or a terminal, until
//! the buffer is full, something else is about to use the descriptor, or the
//! stream or the process ends. An `exit!`, an `exec` or a fatal signal loses
//! what is held, as in CRuby.

use super::*;
use parking_lot::{Condvar, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

/// `IO_WBUF_CAPA_MIN`.
const CAPACITY: usize = 8192;

/// One stream's write buffer.
#[derive(Default)]
pub(super) struct Output {
    held: Mutex<Held>,
    /// Told when a flush ends.
    flushed: Condvar,
    /// This stream is in [`HOLDING`]. Until it is, it has never held anything.
    listed: AtomicBool,
    /// Whether the descriptor is a terminal: unknown, no or yes.
    terminal: AtomicU8,
}

#[derive(Default)]
struct Held {
    bytes: Vec<u8>,
    /// The thread that is writing out what was held, which has it.
    flusher: Option<usize>,
}

/// Streams that have held something, for the end of the process to write out.
/// Each is here from its first held byte until it is dropped.
static HOLDING: Mutex<Vec<Listed>> = Mutex::new(Vec::new());

/// A stream's address. It leaves [`HOLDING`] before the stream is freed.
#[derive(Clone, Copy, PartialEq)]
struct Listed(*const RIo);

// SAFETY: only read under `HOLDING`'s lock, which the stream's own drop needs
// before it can go; and an `RIo` is `Sync`.
unsafe impl Send for Listed {}

/// A number for the running thread.
fn this_thread() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    thread_local!(static ME: usize = NEXT.fetch_add(1, Ordering::Relaxed));
    ME.with(|me| *me)
}

impl RIo {
    /// Does a write wait in the buffer?
    fn holds_writes(&self, fd: libc::c_int) -> bool {
        const NO: u8 = 1;
        const YES: u8 = 2;
        if self.sync.load(Relaxed) {
            return false;
        }
        let mut terminal = self.output.terminal.load(Relaxed);
        if terminal == 0 {
            // SAFETY: a plain query on a descriptor this handle owns.
            terminal = match unsafe { libc::isatty(fd) } {
                1 => YES,
                _ => NO,
            };
            self.output.terminal.store(terminal, Relaxed);
        }
        terminal == NO
    }

    /// The descriptor names something else now.
    pub(super) fn ask_terminal_again(&self) {
        self.output.terminal.store(0, Relaxed);
    }

    /// `io_binwrite`: hold `bytes`, or write them after what is held.
    pub(super) fn put(&self, fd: libc::c_int, bytes: &[u8]) -> Result<(), Signal> {
        if !self.holds_writes(fd) {
            self.flush()?;
            return write_all_fd(self, bytes, &mut 0, WRITE_SITE);
        }
        if !self.output.listed.swap(true, Relaxed) {
            HOLDING.lock().push(Listed(self));
        }
        loop {
            {
                let mut held = self.output.held.lock();
                // A thread that is already flushing writes this out too: it
                // got here from a trap or another fiber, and cannot wait for
                // itself.
                let mine = held.flusher == Some(this_thread());
                if mine || held.bytes.len() + bytes.len() < CAPACITY {
                    if held.bytes.capacity() == 0 {
                        held.bytes.reserve(CAPACITY);
                    }
                    held.bytes.extend_from_slice(bytes);
                    return Ok(());
                }
                if held.flusher.is_none() {
                    held.flusher = Some(this_thread());
                    let mut all = std::mem::take(&mut held.bytes);
                    drop(held);
                    return self.write_with(&mut all, bytes);
                }
            }
            self.wait_for_flusher();
            crate::thread::check_interrupt()?;
        }
    }

    /// Write `all`, which was held, and `bytes` after it. Of a write that
    /// fails, only what was held before stays so.
    fn write_with(&self, all: &mut Vec<u8>, bytes: &[u8]) -> Result<(), Signal> {
        let held = all.len();
        let mut written = 0;
        let done = if held == 0 {
            write_all_fd(self, bytes, &mut written, WRITE_SITE)
        } else {
            all.extend_from_slice(bytes);
            let done = write_all_fd(self, all, &mut written, WRITE_SITE);
            all.truncate(held);
            all.drain(..written.min(held));
            done
        };
        self.end_flush(std::mem::take(all));
        done?;
        // What a trap added meanwhile.
        self.flush()
    }

    /// Write out what is held. What a failed write leaves stays held.
    pub(super) fn flush(&self) -> Result<(), Signal> {
        self.flush_for(WRITE_SITE)
    }

    /// [`RIo::flush`], for the C function `site`.
    pub(super) fn flush_for(&self, site: &str) -> Result<(), Signal> {
        if !self.output.listed.load(Relaxed) {
            return Ok(());
        }
        let me = this_thread();
        loop {
            let mut bytes = {
                let mut held = self.output.held.lock();
                match held.flusher {
                    Some(thread) if thread == me => return Ok(()),
                    Some(_) => {
                        drop(held);
                        self.wait_for_flusher();
                        crate::thread::check_interrupt()?;
                        continue;
                    }
                    None if held.bytes.is_empty() => return Ok(()),
                    None => {
                        held.flusher = Some(me);
                        std::mem::take(&mut held.bytes)
                    }
                }
            };
            let mut written = 0;
            let done = write_all_fd(self, &bytes, &mut written, site);
            bytes.drain(..written);
            self.end_flush(bytes);
            done?;
        }
    }

    fn wait_for_flusher(&self) {
        crate::gvl::without_gvl(|| {
            let mut held = self.output.held.lock();
            if held.flusher.is_some() {
                let moment = std::time::Duration::from_millis(10);
                self.output.flushed.wait_for(&mut held, moment);
            }
        });
    }

    /// `left` was not written, and goes before anything held since.
    fn end_flush(&self, mut left: Vec<u8>) {
        let mut held = self.output.held.lock();
        left.append(&mut held.bytes);
        held.bytes = left;
        held.flusher = None;
        self.output.flushed.notify_all();
    }

    /// Is anything held?
    pub(super) fn holds_output(&self) -> bool {
        self.output.listed.load(Relaxed) && !self.output.held.lock().bytes.is_empty()
    }

    /// Is another thread writing out what was held?
    pub(super) fn flushed_elsewhere(&self) -> bool {
        self.output.listed.load(Relaxed)
            && (self.output.held.lock().flusher).is_some_and(|thread| thread != this_thread())
    }

    /// Forget what is held.
    pub(super) fn drop_output(&self) {
        if self.output.listed.load(Relaxed) {
            self.output.held.lock().bytes.clear();
        }
    }

    /// Write out what is held with no Ruby thread to answer to: nothing
    /// interrupts it, and a failure is nobody's.
    fn flush_at_end(&self) {
        let bytes = std::mem::take(&mut self.output.held.lock().bytes);
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            let Some(fd) = self.raw_fd() else { return };
            // SAFETY: the kernel reads at most `rest.len()` bytes of `rest`.
            let n = unsafe { libc::write(fd, rest.as_ptr().cast(), rest.len()) };
            if n >= 0 {
                rest = &rest[n as usize..];
                continue;
            }
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => {}
                Some(libc::EAGAIN) => {
                    let mut room = libc::pollfd {
                        fd,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    // SAFETY: one live `pollfd`.
                    unsafe { libc::poll(&raw mut room, 1, -1) };
                }
                _ => return,
            }
        }
    }

    /// The stream is about to be freed.
    pub(super) fn end_output(&self) {
        if !self.output.listed.load(Relaxed) {
            return;
        }
        {
            let mut holding = HOLDING.lock();
            if let Some(at) = holding.iter().rposition(|l| *l == Listed(self)) {
                holding.swap_remove(at);
            }
        }
        if self.holds_output() {
            crate::gvl::without_gvl(|| self.flush_at_end());
        }
    }
}

/// Write out what every stream holds, at the end of the process.
pub(crate) fn flush_all() {
    crate::gvl::without_gvl(|| {
        for stream in &*HOLDING.lock() {
            // SAFETY: a stream leaves the list before it is freed, and the
            // list is locked.
            unsafe { &*stream.0 }.flush_at_end();
        }
    });
}

/// `rb_io_flush` of a real stream; anything else keeps what it holds.
pub(crate) fn flush_stream(stream: &RubyValue) -> Result<(), Signal> {
    match as_rio(stream) {
        Some(io) => io.flush(),
        None => Ok(()),
    }
}

/// `prefork`: what `$stdout` and `$stderr` hold is written before a child
/// could write it as well.
pub(crate) fn flush_before_fork() {
    for stream in [current_stdout(), current_stderr()] {
        if let Some(io) = as_rio(&stream) {
            // What this cannot write, the next write reports.
            let _ = io.flush();
        }
    }
}

/// The child of a fork has one thread, and a flush another was doing is
/// that one's to finish, in the parent.
pub(crate) fn after_fork_in_child() {
    // SAFETY: no other thread is left to hold either lock, or to find it open.
    unsafe {
        if HOLDING.is_locked() {
            HOLDING.force_unlock();
        }
        for stream in &*HOLDING.lock() {
            let held = &(*stream.0).output.held;
            if held.is_locked() {
                held.force_unlock();
            }
            held.lock().flusher = None;
        }
    }
}
