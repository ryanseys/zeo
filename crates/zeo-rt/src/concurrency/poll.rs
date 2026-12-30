//! Waiting for descriptors in a way another thread can end.
//!
//! A `read(2)` on a quiet pipe cannot be interrupted by a condvar, so a
//! blocking operation here waits in `poll(2)` first, with one more descriptor
//! beside its own: the thread's [`Bell`], a pipe that
//! [`super::gvl::ThreadCtx::wake`] writes to. A `Thread#kill`, a
//! `Thread#raise`, a trapped signal, a collector's stop request and another
//! thread's `IO#close` all reach a thread waiting for input through it.

use crate::Signal;
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

/// The pipe behind one thread's wake while it polls. Made the first time the
/// thread waits for a descriptor.
#[derive(Default)]
pub(super) struct Bell {
    pipe: Option<Ends>,
    armed: bool,
}

struct Ends {
    read: RawFd,
    write: RawFd,
    /// A forked child shares the parent's pipe, and must not ring it.
    pid: u32,
}

impl Ends {
    fn open() -> std::io::Result<Ends> {
        let mut fds = [0; 2];
        // SAFETY: `fds` is the two-element array `pipe(2)` fills.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Ends {
            read: out_of_the_way(fds[0]),
            write: out_of_the_way(fds[1]),
            pid: std::process::id(),
        })
    }
}

impl Drop for Ends {
    fn drop(&mut self) {
        // SAFETY: both descriptors are this value's own.
        unsafe {
            libc::close(self.read);
            libc::close(self.write);
        }
    }
}

/// Move a descriptor above the small numbers a program sees in `#fileno`, and
/// make it close-on-exec and non-blocking.
fn out_of_the_way(fd: RawFd) -> RawFd {
    // SAFETY: plain calls on a descriptor just opened and owned here.
    unsafe {
        let moved = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 100);
        let fd = if moved < 0 {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            fd
        } else {
            libc::close(fd);
            moved
        };
        libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
        fd
    }
}

impl Bell {
    /// The descriptor to poll beside one's own, from now until
    /// [`Bell::disarm`].
    pub(super) fn arm(&mut self) -> std::io::Result<RawFd> {
        let mine = std::process::id();
        let read = match &self.pipe {
            Some(p) if p.pid == mine => p.read,
            _ => {
                let p = Ends::open()?;
                self.pipe.insert(p).read
            }
        };
        self.armed = true;
        Ok(read)
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
        if let Some(p) = &self.pipe {
            let mut sink = [0u8; 16];
            // SAFETY: a non-blocking read into a local buffer.
            while unsafe { libc::read(p.read, sink.as_mut_ptr().cast(), sink.len()) } > 0 {}
        }
    }

    pub(super) fn ring(&self) {
        if self.armed
            && let Some(p) = &self.pipe
        {
            // SAFETY: a non-blocking write of one local byte.
            unsafe { libc::write(p.write, [1u8].as_ptr().cast(), 1) };
        }
    }
}

/// How one `poll(2)` ended.
pub(super) enum Polled {
    Ready,
    TimedOut,
    Woken,
}

pub(super) fn poll_with(
    fds: &mut [libc::pollfd],
    bell: RawFd,
    deadline: Option<Instant>,
) -> std::io::Result<Polled> {
    let ms = match deadline {
        None => -1,
        // Rounded up, so a wait of under a millisecond does not spin.
        Some(d) => d
            .saturating_duration_since(Instant::now())
            .as_nanos()
            .div_ceil(1_000_000)
            .min(libc::c_int::MAX as u128) as libc::c_int,
    };
    let ring = libc::pollfd {
        fd: bell,
        events: libc::POLLIN,
        revents: 0,
    };
    // The two-descriptor case is every plain read; it needs no allocation.
    let mut two = [ring; 2];
    let mut many = Vec::new();
    let all: &mut [libc::pollfd] = match &*fds {
        [one] => {
            two[0] = *one;
            &mut two
        }
        _ => {
            many.extend_from_slice(fds);
            many.push(ring);
            &mut many
        }
    };
    // SAFETY: `all` is an initialized array of its own length.
    let n = unsafe { libc::poll(all.as_mut_ptr(), all.len() as libc::nfds_t, ms) };
    if n < 0 {
        let e = std::io::Error::last_os_error();
        return match e.kind() {
            std::io::ErrorKind::Interrupted => Ok(Polled::Woken),
            _ => Err(e),
        };
    }
    fds.copy_from_slice(&all[..fds.len()]);
    Ok(if fds.iter().any(|p| p.revents != 0) {
        Polled::Ready
    } else if n > 0 {
        Polled::Woken
    } else {
        Polled::TimedOut
    })
}

/// Wait until one of `fds` has something to report (`true`) or `deadline`
/// passes (`false`). Whatever is queued for this thread is delivered from
/// here; `still` runs after every wake, for the caller's own reasons to stop.
pub(crate) fn wait(
    fds: &mut [libc::pollfd],
    deadline: Option<Instant>,
    mut still: impl FnMut() -> Result<(), Signal>,
) -> std::io::Result<Result<bool, Signal>> {
    let ctx = super::gvl::install_ctx();
    loop {
        if super::gvl::interrupts_pending_anywhere() {
            crate::service_interrupts();
        }
        if let Err(sig) = crate::thread::check_interrupt().and_then(|()| still()) {
            return Ok(Err(sig));
        }
        match super::gvl::without_gvl(|| ctx.poll_once(fds, deadline))? {
            Polled::Ready => return Ok(Ok(true)),
            Polled::TimedOut if deadline.is_some_and(|d| Instant::now() >= d) => {
                return Ok(Ok(false));
            }
            Polled::TimedOut | Polled::Woken => {}
        }
    }
}

/// A timeout as the point in time it ends at.
pub(crate) fn deadline(timeout: Option<Duration>) -> Option<Instant> {
    timeout.and_then(|t| Instant::now().checked_add(t))
}
