//! The process title: the text `ps` and `/proc/self/cmdline` show, which on
//! Linux is the memory `argv` was passed in (`compat_setproctitle`).

use std::ffi::{CStr, c_char};
use std::sync::OnceLock;

unsafe extern "C" {
    static mut environ: *mut *mut c_char;
}

/// The memory the kernel put the arguments and the environment in, as an
/// address and a length. `None` where `/proc` does not say.
fn area() -> Option<(usize, usize)> {
    static AREA: OnceLock<Option<(usize, usize)>> = OnceLock::new();
    *AREA.get_or_init(|| {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        // Counted from the state, field 3: the command name before it may hold
        // blanks. `arg_start`, `arg_end`, `env_start` and `env_end` are 48-51.
        let mut fields = stat
            .rsplit_once(')')?
            .1
            .split_ascii_whitespace()
            .skip(45)
            .map(|f| f.parse::<usize>().ok());
        let (start, arg_end) = (fields.next()??, fields.next()??);
        let (env_start, env_end) = (fields.next()??, fields.next()??);
        // The two normally adjoin; a title can run on over the environment
        // only if they do.
        let end = if arg_end == env_start {
            env_end
        } else {
            arg_end
        };
        if start == 0 || end <= start {
            return None;
        }
        move_environment(start..end);
        Some((start, end - start))
    })
}

/// Give every environment entry inside `area` memory of its own, before a
/// title is written over it.
fn move_environment(area: std::ops::Range<usize>) {
    // SAFETY: `environ` is a NULL-terminated array of NUL-terminated strings.
    // This runs once, and entries only ever change from one valid string to an
    // equal one that is never freed.
    unsafe {
        let mut entry = environ;
        while !entry.is_null() && !(*entry).is_null() {
            if area.contains(&(*entry as usize)) {
                *entry = CStr::from_ptr(*entry).to_owned().into_raw();
            }
            entry = entry.add(1);
        }
    }
}

pub(super) fn set(title: &[u8]) {
    let Some((start, len)) = area() else {
        return;
    };
    let shown = title.len().min(len - 1);
    // SAFETY: `start..start + len` is this process's own stack memory, mapped
    // and writable for its whole life; nothing reads it as Rust data, since
    // the arguments were copied at startup and the environment moved above.
    unsafe {
        let area = start as *mut u8;
        std::ptr::write_bytes(area, 0, len);
        std::ptr::copy_nonoverlapping(title.as_ptr(), area, shown);
    }
}
