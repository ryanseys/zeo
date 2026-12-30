//! Readiness: `IO#wait`, `IO.select`, and the poll both are built on.

use super::*;

/// The `IO#wait` event mask, CRuby's own values.
pub(super) const READABLE: i64 = 1;
pub(super) const PRIORITY: i64 = 2;
pub(super) const WRITABLE: i64 = 4;

/// `v` as an IO: itself, or what its `to_io` answers (`rb_io_check_io`).
pub(super) fn io_of(v: &RubyValue) -> Result<Option<RubyValue>, Signal> {
    if as_rio(v).is_some() {
        return Ok(Some(v.clone()));
    }
    let sym = crate::Symbol::intern("to_io");
    if !crate::dispatch::responds_to_value(v, sym, true) {
        return Ok(None);
    }
    let io = crate::dispatch::send_value(v, sym, &[], None)?;
    if as_rio(&io).is_some() {
        return Ok(Some(io));
    }
    if io.is_nil() {
        return Ok(None);
    }
    Err(type_error!(
        "can't convert {0} to IO ({0}#to_io gives {1})",
        crate::builtins::convert_name_of(v),
        crate::builtins::class_name_of(&io)
    ))
}

/// What one of `#wait`'s mode symbols asks for.
pub(super) fn wait_mode(name: &str) -> Result<i64, Signal> {
    Ok(match name {
        "r" | "read" | "readable" => READABLE,
        "w" | "write" | "writable" => WRITABLE,
        "rw" | "read_write" | "readable_writable" => READABLE | WRITABLE,
        other => return Err(arg_error!("unsupported mode: {other}")),
    })
}

/// A timeout in seconds (`rb_time_interval`). Absent or nil has no end.
pub(super) fn interval(v: Option<&RubyValue>) -> Result<Option<std::time::Duration>, Signal> {
    let Some(v) = v.filter(|v| !v.is_nil()) else {
        return Ok(None);
    };
    let secs = match v {
        RubyValue::Int(_) | RubyValue::Float(_) | RubyValue::BigInt(_) | RubyValue::Rational(_) => {
            crate::builtins::numeric::num_to_f64_unchecked(v)
        }
        other => {
            return Err(type_error!(
                "can't convert {} into time interval",
                crate::builtins::convert_name_of(other)
            ));
        }
    };
    if secs.is_nan() {
        return Err(crate::builtins::range_error!("NaN out of Time range"));
    }
    if secs < 0.0 {
        return Err(arg_error!("time interval must not be negative"));
    }
    // One too long to count has no end either.
    Ok(std::time::Duration::try_from_secs_f64(secs).ok())
}

fn poll_events(events: i64) -> libc::c_short {
    let bit = |mask, bit| if events & mask != 0 { bit } else { 0 };
    bit(READABLE, libc::POLLIN) | bit(WRITABLE, libc::POLLOUT) | bit(PRIORITY, libc::POLLPRI)
}

/// Which of `events` one `poll(2)` answer means. A hangup or an error makes a
/// stream readable (at its end) and writable (the write reports the error),
/// but never PRIORITY-readable: only out-of-band data is that.
fn came(revents: libc::c_short, events: i64) -> i64 {
    let ended = revents & (libc::POLLHUP | libc::POLLERR) != 0;
    let mut out = 0;
    for (mask, bit) in [(READABLE, libc::POLLIN), (WRITABLE, libc::POLLOUT)] {
        if revents & bit != 0 || ended {
            out |= mask;
        }
    }
    if revents & libc::POLLPRI != 0 {
        out |= PRIORITY;
    }
    out & events
}

/// `Fiber::Scheduler#io_wait`: the events that came, `None` when it gave up.
pub(super) fn through(
    scheduler: &RubyValue,
    io: RubyValue,
    events: i64,
    timeout: RubyValue,
) -> Result<Option<i64>, Signal> {
    let args = [io, RubyValue::Int(events), timeout];
    let hook = crate::Symbol::intern("io_wait");
    let came = crate::dispatch::send_value(scheduler, hook, &args, None)?;
    match came.truthy() {
        true => crate::builtins::convert::to_index(&came).map(Some),
        false => Ok(None),
    }
}

/// `poll(2)`'s events as `IO::READABLE` and `IO::WRITABLE`.
pub(super) fn ruby_events(events: libc::c_short) -> i64 {
    let mut out = 0;
    if events & libc::POLLIN != 0 {
        out |= READABLE;
    }
    if events & libc::POLLOUT != 0 {
        out |= WRITABLE;
    }
    out
}

/// Is `fd` ready for one of `events` already?
pub(super) fn is_ready(fd: libc::c_int, events: libc::c_short) -> bool {
    let mut one = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // SAFETY: one live `pollfd`.
    unsafe { libc::poll(&raw mut one, 1, 0) > 0 }
}

/// Wait for `events` on this stream, and answer the ones that came -- 0 when
/// the timeout did first. Input already buffered is input.
pub(super) fn wait_events(
    recv: &RubyValue,
    events: i64,
    timeout: Option<&RubyValue>,
) -> Result<i64, Signal> {
    let fd = raw_fd(recv)?;
    if events & READABLE != 0 && has_buffered_bytes(recv) {
        return Ok(READABLE);
    }
    if let Some(scheduler) = crate::concurrency::scheduler::current_scheduler() {
        let timeout = timeout.cloned().unwrap_or(RubyValue::Nil);
        let came = through(&scheduler, recv.clone(), events, timeout)?;
        return Ok(came.unwrap_or(0) & events);
    }
    let timeout = interval(timeout)?;
    if events == PRIORITY {
        let (_, _, e) = select_ready(&[], &[], &[fd], timeout)?;
        return Ok(if e.first() == Some(&true) {
            PRIORITY
        } else {
            0
        });
    }
    let mut fds = [libc::pollfd {
        fd,
        events: poll_events(events),
        revents: 0,
    }];
    poll_until(&mut fds, timeout)?;
    Ok(came(fds[0].revents, events))
}

/// [`wait_events`] for the methods that answer the stream itself.
pub(super) fn wait_self(
    recv: &RubyValue,
    events: i64,
    timeout: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    if events & READABLE != 0 && has_buffered_bytes(recv) {
        raw_fd(recv)?;
        return Ok(RubyValue::Bool(true));
    }
    Ok(match wait_events(recv, events, timeout)? {
        0 => RubyValue::Nil,
        _ => recv.clone(),
    })
}

fn poll_until(
    fds: &mut [libc::pollfd],
    timeout: Option<std::time::Duration>,
) -> Result<bool, Signal> {
    use crate::concurrency::poll;
    let bare = |e: std::io::Error| crate::builtins::file::raise_bare_errno(&e);
    let ready = poll::wait(fds, poll::deadline(timeout), || Ok(())).map_err(bare)??;
    match fds.iter().any(|p| p.revents & libc::POLLNVAL != 0) {
        true => Err(bare(std::io::Error::from_raw_os_error(libc::EBADF))),
        false => Ok(ready),
    }
}

/// `IO.select`: which of the given handles are ready, as `[readable, writable,
/// exceptional]`, each in the order it was given in; nil if the timeout ends
/// first.
pub(super) fn select(
    read: Option<&RubyValue>,
    write: Option<&RubyValue>,
    error: Option<&RubyValue>,
    timeout: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    let timeout = interval(timeout)?;
    let mut sets: [Vec<(RubyValue, libc::c_int)>; 3] = Default::default();
    // Input a stream has read ahead makes it ready, whatever its descriptor
    // says.
    let mut buffered = Vec::new();
    for (i, list) in [read, write, error].into_iter().enumerate() {
        let Some(list) = list.filter(|v| !v.is_nil()) else {
            continue;
        };
        for v in convert::to_rary(list)?.lock().to_vec() {
            let Some(io) = io_of(&v)? else {
                return Err(type_error!(
                    "no implicit conversion of {} into IO",
                    crate::builtins::convert_name_of(&v)
                ));
            };
            if i == 0 {
                buffered.push(has_buffered_bytes(&io));
            }
            sets[i].push((v, raw_fd(&io)?));
        }
    }
    let timeout = match buffered.contains(&true) {
        true => Some(std::time::Duration::ZERO),
        false => timeout,
    };
    let numbers = |set: &[(RubyValue, libc::c_int)]| set.iter().map(|s| s.1).collect::<Vec<_>>();
    // `poll(2)` on macOS reports POLLPRI for any readable pipe, so out-of-band
    // data is asked for through `select(2)` there.
    let flags = if cfg!(target_vendor = "apple") && !sets[2].is_empty() {
        let (r, w, e) = select_ready(
            &numbers(&sets[0]),
            &numbers(&sets[1]),
            &numbers(&sets[2]),
            timeout,
        )?;
        [r, w, e]
    } else {
        let wanted = [READABLE, WRITABLE, PRIORITY];
        let mut fds: Vec<libc::pollfd> = Vec::new();
        for (set, events) in sets.iter().zip(wanted) {
            fds.extend(set.iter().map(|&(_, fd)| libc::pollfd {
                fd,
                events: poll_events(events),
                revents: 0,
            }));
        }
        poll_until(&mut fds, timeout)?;
        let mut left = &fds[..];
        [0, 1, 2].map(|i| {
            let (mine, rest) = left.split_at(sets[i].len());
            left = rest;
            mine.iter()
                .map(|p| came(p.revents, wanted[i]) != 0)
                .collect()
        })
    };
    let mut any = false;
    let mut out = Vec::new();
    for (i, (set, flags)) in sets.into_iter().zip(flags).enumerate() {
        let ready: Vec<RubyValue> = set
            .into_iter()
            .zip(flags)
            .enumerate()
            .filter(|(at, (_, ok))| *ok || (i == 0 && buffered[*at]))
            .map(|(_, ((v, _), _))| v)
            .collect();
        any |= !ready.is_empty();
        out.push(RubyValue::Array(crate::array_new(ready)));
    }
    Ok(match any {
        true => RubyValue::Array(crate::array_new(out)),
        false => RubyValue::Nil,
    })
}

/// One `select(2)` answer: a ready flag per descriptor, per set, in the order
/// the sets were given.
pub(super) type Readiness = (Vec<bool>, Vec<bool>, Vec<bool>);

/// Which of `fds` are ready, one `select(2)` per set. `poll(2)` cannot answer
/// this: on macOS it reports `POLLPRI` for any readable pipe, so an
/// exception-set query there would claim ordinary bytes are out-of-band data.
/// `select` is also what CRuby's own `IO.select` calls.
///
/// A descriptor at or past `FD_SETSIZE` cannot be named in an `fd_set` and is
/// reported not-ready rather than corrupting the set.
pub(super) fn select_ready(
    read: &[libc::c_int],
    write: &[libc::c_int],
    except: &[libc::c_int],
    timeout: Option<std::time::Duration>,
) -> Result<Readiness, Signal> {
    const LIMIT: libc::c_int = libc::FD_SETSIZE as libc::c_int;
    // SAFETY: `fd_set` is a plain bitmap; zeroed is the empty set, which is
    // exactly what `FD_ZERO` writes.
    let mut sets: [libc::fd_set; 3] = unsafe { std::mem::zeroed() };
    let mut nfds = 0;
    for (set, fds) in sets.iter_mut().zip([read, write, except]) {
        for &fd in fds {
            if (0..LIMIT).contains(&fd) {
                unsafe { libc::FD_SET(fd, set) };
                nfds = nfds.max(fd + 1);
            }
        }
    }
    let mut tv = timeout.map(|t| libc::timeval {
        tv_sec: t.as_secs().min(i32::MAX as u64) as libc::time_t,
        tv_usec: t.subsec_micros() as libc::suseconds_t,
    });
    let deadline = tv.as_mut().map_or(std::ptr::null_mut(), |tv| tv as *mut _);
    let [r, w, e] = &mut sets;
    // SAFETY: three sets and a deadline that outlive the call.
    let n = crate::gvl::without_gvl(|| unsafe { libc::select(nfds, r, w, e, deadline) });
    if n < 0 {
        return Err(crate::builtins::file::raise_bare_errno(
            &std::io::Error::last_os_error(),
        ));
    }
    let mut out = Vec::new();
    for (set, fds) in sets.iter().zip([read, write, except]) {
        out.push(
            fds.iter()
                .map(|&fd| (0..LIMIT).contains(&fd) && unsafe { libc::FD_ISSET(fd, set) })
                .collect::<Vec<bool>>(),
        );
    }
    let mut it = out.into_iter();
    Ok((
        it.next().unwrap_or_default(),
        it.next().unwrap_or_default(),
        it.next().unwrap_or_default(),
    ))
}
