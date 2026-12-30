//! Starting a program: the one path behind `spawn`, `exec`, `system`,
//! backticks and `IO.popen` (`struct rb_execarg` and its users in process.c).
//!
//! [`Launch::parse`] reads the argument list and raises everything that can be
//! wrong with it, before anything has happened. [`Launch::start`] and
//! [`Launch::exec`] then build a [`Plan`] -- plain descriptors, numbers and
//! C strings, all allocated up front -- and carry it out. The split matters:
//! the plan runs in a child that shares the parent's memory, where nothing may
//! allocate, lock or raise.
//!
//! `std::process::Command` is not used because it has no place for most of
//! what Ruby's options say (`umask:`, `rlimit_*:`, arbitrary descriptors,
//! `:close`), and because it reports a failed `chdir` as a missing program.

use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, OwnedFd};

use super::*;

type Pairs = Vec<(RubyValue, RubyValue)>;

/// What to run, once the words are read.
enum Invoke {
    /// Through `/bin/sh -c`: a lone string with something in it only a shell
    /// understands.
    Shell(CString),
    /// Directly: the name as written, what `PATH` made of it, and the argv.
    Program {
        name: CString,
        path: Option<CString>,
        argv: Vec<CString>,
    },
}

/// A program to start and everything the options said about the process it
/// starts in.
pub(crate) struct Launch {
    invoke: Invoke,
    /// Changes over the inherited environment, in order. `None` unsets.
    env: Vec<(CString, Option<CString>)>,
    unsetenv_others: bool,
    pgroup: Option<libc::pid_t>,
    rlimits: Vec<(i64, libc::rlimit)>,
    umask: Option<libc::mode_t>,
    /// `child fd => parent fd`.
    dup2: Vec<(libc::c_int, libc::c_int)>,
    /// Descriptors the child starts without.
    close: Vec<libc::c_int>,
    /// `child fd => another of the child's fds`, after `dup2`.
    dup2_child: Vec<(libc::c_int, libc::c_int)>,
    /// Files to open for the child: the fds they land on and `open(2)`'s
    /// arguments.
    open: Vec<(Vec<libc::c_int>, CString, libc::c_int, libc::mode_t)>,
    /// Descriptors held open in the parent until the child has its copies.
    held: Vec<OwnedFd>,
    close_others: bool,
    chdir: Option<CString>,
    uid: Option<libc::uid_t>,
    gid: Option<libc::gid_t>,
    /// Lead a new session whose terminal is descriptor 0 -- a pty's child.
    terminal: bool,
    /// `system`'s `exception:`.
    pub(super) exception: bool,
}

/// How a launch failed: the errno, and the step before the `exec` it failed
/// in, if any. The child cannot raise, so this is what it hands back.
struct Failure {
    errno: libc::c_int,
    step: Option<&'static CStr>,
}

/// A string the kernel will be handed: `to_str`, and no null byte in it.
fn c_string(v: &RubyValue) -> Result<CString, Signal> {
    let s = crate::builtins::convert::to_rstr(v)?;
    let bytes = s.lock().bytes().to_vec();
    CString::new(bytes).map_err(|_| arg_error!("string contains null byte"))
}

/// A path the kernel will be handed (`rb_get_path`).
fn c_path(v: &RubyValue) -> Result<CString, Signal> {
    CString::new(crate::builtins::file::path_arg(v, "")?)
        .map_err(|_| arg_error!("path name contains null byte"))
}

/// `check_hash`: an argument in the env or options position is one when it is
/// a Hash or says it converts to one.
fn as_hash(v: Option<&RubyValue>) -> Result<Option<crate::collections::RHash>, Signal> {
    match v {
        None | Some(RubyValue::Str(_) | RubyValue::Array(_)) => Ok(None),
        Some(v) => Ok(match crate::builtins::convert::check_to_hash(v)? {
            Some(RubyValue::Hash(h)) => Some(h),
            _ => None,
        }),
    }
}

pub(super) fn flag(v: &RubyValue, name: &str) -> Result<bool, Signal> {
    match v {
        RubyValue::Nil => Ok(false),
        RubyValue::Bool(on) => Ok(*on),
        other => Err(arg_error!(
            "expected true or false as {name}: {}",
            other.inspect_string()
        )),
    }
}

/// A `Process.setrlimit`-style value: a number, or one of the names CRuby
/// takes for the special ones.
pub(super) fn rlimit_value(v: &RubyValue) -> Result<libc::rlim_t, Signal> {
    let name = match v {
        RubyValue::Symbol(s) => Some(s.name().to_string()),
        RubyValue::Int(_) | RubyValue::BigInt(_) => None,
        other => match crate::builtins::convert::check_to_str(other)? {
            Some(RubyValue::Str(s)) => Some(s.lock().to_utf8_lossy().into_owned()),
            _ => None,
        },
    };
    match name.as_deref() {
        Some("INFINITY" | "SAVED_MAX" | "SAVED_CUR") => Ok(libc::RLIM_INFINITY),
        Some(other) => Err(arg_error!("invalid resource value: {other}")),
        None => match crate::builtins::convert::to_int(v)? {
            RubyValue::Int(n) => Ok(n as libc::rlim_t),
            big => u64::try_from(crate::builtins::integer::to_bigint(&big))
                .map(|n| n as libc::rlim_t)
                .map_err(|_| {
                    crate::builtins::range_error!(
                        "bignum too big to convert into 'unsigned long long'"
                    )
                }),
        },
    }
}

/// `check_exec_redirect_fd`: a descriptor by number, by name, or behind an IO.
fn fd_of(v: &RubyValue) -> Result<libc::c_int, Signal> {
    let fd = match v {
        RubyValue::Int(n) => *n as libc::c_int,
        RubyValue::Symbol(s) => match std_fd(&s.name()) {
            Some(fd) => fd,
            None => return Err(arg_error!("wrong exec redirect")),
        },
        other => match io_fd(other)? {
            Some(fd) => fd,
            None => return Err(arg_error!("wrong exec redirect")),
        },
    };
    if fd < 0 {
        return Err(arg_error!("negative file descriptor"));
    }
    Ok(fd)
}

fn std_fd(name: &str) -> Option<libc::c_int> {
    match name {
        "in" => Some(0),
        "out" => Some(1),
        "err" => Some(2),
        _ => None,
    }
}

/// The descriptor behind an IO or anything whose `to_io` gives one.
fn io_fd(v: &RubyValue) -> Result<Option<libc::c_int>, Signal> {
    if crate::builtins::io::as_rio(v).is_some() {
        return crate::builtins::io::raw_fd(v).map(Some);
    }
    let to_io = crate::Symbol::intern("to_io");
    if !crate::dispatch::responds_to_or_missing(v, to_io, true)? {
        return Ok(None);
    }
    let io = crate::dispatch::send_value(v, to_io, &[], None)?;
    match crate::builtins::io::as_rio(&io) {
        Some(_) => crate::builtins::io::raw_fd(&io).map(Some),
        None if io.is_nil() => Ok(None),
        None => Err(type_error!(
            "can't convert {0} into IO ({0}#to_io gives {1})",
            crate::builtins::convert_name_of(v),
            crate::builtins::class_name_of(&io)
        )),
    }
}

/// The words a POSIX shell gives a meaning of its own, so a command that
/// starts with one needs the shell although it has no metacharacter.
const SHELL_WORDS: &[&[u8]] = &[
    b"!",
    b".",
    b":",
    b"break",
    b"case",
    b"continue",
    b"do",
    b"done",
    b"elif",
    b"else",
    b"esac",
    b"eval",
    b"exec",
    b"exit",
    b"export",
    b"fi",
    b"for",
    b"if",
    b"in",
    b"readonly",
    b"return",
    b"set",
    b"shift",
    b"then",
    b"times",
    b"trap",
    b"unset",
    b"until",
    b"while",
];

/// `rb_exec_fillarg`'s question: can this command line be split on blanks and
/// run directly, or does it need a shell? An `=` counts in the first word
/// only, where it is an assignment.
fn needs_shell(line: &[u8]) -> bool {
    if line.iter().any(|b| b"*?{}[]<>()~&|\\$;'`\"\n#".contains(b)) {
        return true;
    }
    let first = blank_words(line).next().unwrap_or_default();
    first.contains(&b'=') || SHELL_WORDS.contains(&first)
}

fn blank_words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|b| *b == b' ' || *b == b'\t')
        .filter(|w| !w.is_empty())
}

/// `dln_find_exe`: the file a command name means, or `None` for one no
/// directory of `path` has. A name with a slash in it is a path already.
fn find_program(name: &CStr, path: Option<&[u8]>) -> Option<CString> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = name.to_bytes();
    if bytes.contains(&b'/') {
        return Some(name.to_owned());
    }
    let inherited = std::env::var_os("PATH");
    let path = path
        .or(inherited.as_deref().map(|p| p.as_bytes()))
        .unwrap_or(b"/usr/local/bin:/usr/ucb:/usr/bin:/bin:.");
    for dir in path.split(|b| *b == b':') {
        let mut full = match dir {
            b"" => b".".to_vec(),
            dir => dir.to_vec(),
        };
        full.push(b'/');
        full.extend_from_slice(bytes);
        let is_file =
            std::fs::metadata(std::ffi::OsStr::from_bytes(&full)).is_ok_and(|m| m.is_file());
        let Ok(full) = CString::new(full) else {
            continue;
        };
        // SAFETY: a NUL-terminated path the kernel only reads.
        if is_file && unsafe { libc::access(full.as_ptr(), libc::X_OK) } == 0 {
            return Some(full);
        }
    }
    None
}

impl Launch {
    /// Read `([env,] command... [, options])`. `system` alone takes an
    /// `exception:` option.
    pub(crate) fn parse(args: &[RubyValue], for_system: bool) -> Result<Launch, Signal> {
        let mut words = args;
        let options = as_hash(words.last())?;
        if options.is_some() {
            words = &words[..words.len() - 1];
        }
        let env = as_hash(words.first())?;
        if env.is_some() {
            words = &words[1..];
        }
        crate::builtins::check_arity(words.len(), 1, None)?;

        // `[name, argv0]` runs one name and tells the program another. It is
        // also how a caller says "never a shell".
        let pair = match crate::builtins::convert::check_to_ary(&words[0])? {
            Some(RubyValue::Array(pair)) => match &pair.lock()[..] {
                [name, argv0] => Some((c_string(name)?, c_string(argv0)?)),
                _ => return Err(arg_error!("wrong first argument")),
            },
            _ => None,
        };
        let (name, mut argv) = match pair {
            Some((name, argv0)) => (Some(name), vec![argv0]),
            None => (None, vec![c_string(&words[0])?]),
        };
        for word in &words[1..] {
            argv.push(c_string(word)?);
        }

        let mut launch = Launch {
            invoke: Invoke::Shell(CString::default()),
            env: Vec::new(),
            unsetenv_others: false,
            pgroup: None,
            rlimits: Vec::new(),
            umask: None,
            dup2: Vec::new(),
            close: Vec::new(),
            dup2_child: Vec::new(),
            open: Vec::new(),
            held: Vec::new(),
            close_others: false,
            chdir: None,
            uid: None,
            gid: None,
            terminal: false,
            exception: false,
        };
        if let Some(options) = options {
            launch.read_options(crate::collections::hash_pairs(&options))?;
            let exception = RubyValue::Symbol(crate::Symbol::intern("exception"));
            if !for_system && crate::value::collections::hash_lookup(&options, &exception).is_some()
            {
                return Err(arg_error!("exception option is not allowed"));
            }
        }
        if let Some(env) = env {
            launch.read_env(crate::collections::hash_pairs(&env))?;
        }

        let lone = name.is_none() && argv.len() == 1;
        if lone && needs_shell(argv[0].to_bytes()) {
            launch.invoke = Invoke::Shell(argv.remove(0));
            return Ok(launch);
        }
        if lone {
            // The words of a C string hold no null byte.
            argv = blank_words(argv[0].to_bytes())
                .map(|w| CString::new(w).unwrap_or_default())
                .collect();
            if argv.is_empty() {
                argv.push(CString::default());
            }
        }
        let name = name.unwrap_or_else(|| argv[0].clone());
        let path = launch
            .env
            .iter()
            .rev()
            .find(|(k, _)| k.to_bytes() == b"PATH")
            .and_then(|(_, v)| v.as_deref());
        launch.invoke = Invoke::Program {
            path: find_program(&name, path.map(CStr::to_bytes)),
            name,
            argv,
        };
        Ok(launch)
    }

    fn read_env(&mut self, pairs: Pairs) -> Result<(), Signal> {
        for (k, v) in pairs {
            let key = c_string(&k)?;
            if key.to_bytes().contains(&b'=') {
                return Err(arg_error!(
                    "environment name contains a equal : {}",
                    key.to_string_lossy()
                ));
            }
            let value = match v {
                RubyValue::Nil => None,
                v => Some(c_string(&v)?),
            };
            self.env.push((key, value));
        }
        Ok(())
    }

    fn read_options(&mut self, pairs: Pairs) -> Result<(), Signal> {
        for (key, v) in pairs {
            let RubyValue::Symbol(sym) = &key else {
                let is_fd = matches!(key, RubyValue::Int(_) | RubyValue::Array(_))
                    || crate::builtins::io::as_rio(&key).is_some();
                if !is_fd {
                    return Err(arg_error!(
                        "wrong exec option: {}",
                        crate::builtins::class_name_of(&key)
                    ));
                }
                self.redirect_option(&key, &v)?;
                continue;
            };
            let name = sym.name();
            if let Some(resource) = name.strip_prefix("rlimit_").and_then(|n| {
                (n == n.to_lowercase())
                    .then(|| rlimit_resource(&n.to_uppercase()))
                    .flatten()
            }) {
                self.rlimits.push((resource, rlimit_option(&v)?));
                continue;
            }
            match name.as_str() {
                "in" | "out" | "err" => self.redirect_option(&key, &v)?,
                "pgroup" => {
                    self.pgroup = match &v {
                        RubyValue::Nil | RubyValue::Bool(false) => None,
                        RubyValue::Bool(true) => Some(0),
                        v => match crate::builtins::convert::to_index(v)? {
                            n if n < 0 => {
                                return Err(arg_error!("negative process group ID : {n}"));
                            }
                            n => Some(n as libc::pid_t),
                        },
                    }
                }
                "unsetenv_others" => self.unsetenv_others = flag(&v, "unsetenv_others")?,
                "close_others" => self.close_others = flag(&v, "close_others")?,
                "exception" => self.exception = flag(&v, "exception")?,
                "chdir" => self.chdir = Some(c_path(&v)?),
                "umask" => self.umask = Some(mode_arg(&v)?),
                "uid" => self.uid = Some(user_id(&v)?),
                "gid" => self.gid = Some(group_id(&v)?),
                _ => {
                    return Err(arg_error!("wrong exec option symbol: {}", name.as_str()));
                }
            }
        }
        Ok(())
    }

    /// `check_exec_redirect`: one `fd => where it goes` option.
    fn redirect_option(&mut self, key: &RubyValue, target: &RubyValue) -> Result<(), Signal> {
        let fds = match key {
            RubyValue::Array(a) => {
                let keys = a.lock().clone();
                keys.iter().map(fd_of).collect::<Result<Vec<_>, _>>()?
            }
            key => vec![fd_of(key)?],
        };
        match target {
            RubyValue::Symbol(s) if s.name() == "close" => self.close.extend(fds),
            RubyValue::Symbol(s) => {
                let Some(from) = std_fd(&s.name()) else {
                    return Err(arg_error!(
                        "wrong exec redirect symbol: {}",
                        s.name().as_str()
                    ));
                };
                self.dup2.extend(fds.into_iter().map(|fd| (fd, from)));
            }
            RubyValue::Int(_) => {
                let from = fd_of(target)?;
                self.dup2.extend(fds.into_iter().map(|fd| (fd, from)));
            }
            RubyValue::Array(a) => {
                let spec = a.lock().clone();
                if let [RubyValue::Symbol(s), fd] = &spec[..]
                    && s.name() == "child"
                {
                    let from = fd_of(fd)?;
                    self.dup2_child.extend(fds.into_iter().map(|fd| (fd, from)));
                    return Ok(());
                }
                let path = c_path(spec.first().unwrap_or(&RubyValue::Nil))?;
                let flags = match spec.get(1) {
                    None | Some(RubyValue::Nil) => libc::O_RDONLY,
                    Some(RubyValue::Str(m)) => {
                        crate::builtins::file::mode_oflags(&m.lock().to_utf8_lossy())?
                    }
                    Some(v) => crate::builtins::convert::to_index(v)? as libc::c_int,
                };
                let perm = match spec.get(2) {
                    None | Some(RubyValue::Nil) => 0o644,
                    Some(v) => crate::builtins::convert::to_index(v)? as libc::mode_t,
                };
                self.open.push((fds, path, flags, perm));
            }
            RubyValue::Str(_) => {
                // Output goes TO a file that need not exist; anything else
                // reads one that must.
                let writes = fds.iter().all(|fd| *fd == 1 || *fd == 2);
                let flags = match writes {
                    true => libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                    false => libc::O_RDONLY,
                };
                self.open.push((fds, c_path(target)?, flags, 0o644));
            }
            other => {
                let Some(from) = io_fd(other)? else {
                    return Err(arg_error!("wrong exec redirect action"));
                };
                self.dup2.extend(fds.into_iter().map(|fd| (fd, from)));
            }
        }
        Ok(())
    }

    /// Give the child `file` as its descriptor `fd` -- a pipe end this
    /// runtime made, for `popen` and backticks.
    pub(crate) fn give(&mut self, fd: libc::c_int, file: OwnedFd) {
        self.dup2.push((fd, file.as_raw_fd()));
        self.held.push(file);
    }

    /// Run the program on the terminal `tty`: its standard streams, and the
    /// controlling terminal of a session of its own.
    pub(crate) fn on_terminal(&mut self, tty: OwnedFd) -> std::io::Result<()> {
        self.give(0, tty.try_clone()?);
        self.give(1, tty.try_clone()?);
        self.give(2, tty);
        self.terminal = true;
        Ok(())
    }

    /// What an error about this launch names: the shell line, or the program.
    pub(super) fn command_name(&self) -> String {
        match &self.invoke {
            Invoke::Shell(line) => line,
            Invoke::Program { name, .. } => name,
        }
        .to_string_lossy()
        .into_owned()
    }

    /// `rb_execarg_parent_start1`: open the files, settle the descriptors, and
    /// lay everything out for the child.
    fn plan(&mut self) -> Result<Plan, Signal> {
        for (fds, path, flags, perm) in std::mem::take(&mut self.open) {
            let file =
                crate::gvl::without_gvl(|| crate::builtins::file::sys_open(&path, flags, perm))
                    .map_err(|e| spawn_error_for(&e, &path.to_string_lossy()))?;
            let file = OwnedFd::from(file);
            for fd in fds {
                self.dup2.push((fd, file.as_raw_fd()));
            }
            self.held.push(file);
        }
        self.settle_fds()?;

        let mut strings: Vec<CString> = Vec::new();
        let mut envp: Vec<CString> = match self.unsetenv_others {
            true => Vec::new(),
            false => {
                use std::os::unix::ffi::OsStringExt;
                std::env::vars_os()
                    .filter_map(|(k, v)| {
                        let mut pair = k.into_vec();
                        pair.push(b'=');
                        pair.extend(v.into_vec());
                        CString::new(pair).ok()
                    })
                    .collect()
            }
        };
        for (k, v) in &self.env {
            let mut pair = k.to_bytes().to_vec();
            pair.push(b'=');
            let at = envp.iter().position(|e| e.to_bytes().starts_with(&pair));
            let Some(v) = v else {
                if let Some(at) = at {
                    envp.remove(at);
                }
                continue;
            };
            pair.extend_from_slice(v.to_bytes());
            let pair = CString::new(pair).unwrap_or_default();
            match at {
                Some(at) => envp[at] = pair,
                None => envp.push(pair),
            }
        }

        // argv[0] is a spare slot: a file the kernel calls no program is run
        // again as `/bin/sh file args...`, which needs one word more.
        strings.push(c"sh".to_owned());
        let program = match &self.invoke {
            Invoke::Shell(line) => {
                strings.extend([c"sh".to_owned(), c"-c".to_owned(), line.clone()]);
                Some(c"/bin/sh".to_owned())
            }
            Invoke::Program { path, argv, .. } => {
                strings.extend(argv.iter().cloned());
                path.clone()
            }
        };
        let pointers = |of: &[CString]| {
            of.iter()
                .map(|s| s.as_ptr())
                .chain([std::ptr::null()])
                .collect::<Vec<_>>()
        };
        let top = self
            .dup2
            .iter()
            .chain(&self.dup2_child)
            .map(|(to, _)| *to)
            .max()
            .unwrap_or(2)
            .max(2);
        Ok(Plan {
            argv: pointers(&strings),
            envp: pointers(&envp),
            _strings: (strings, envp),
            program,
            chdir: self.chdir.clone(),
            pgroup: self.pgroup,
            rlimits: std::mem::take(&mut self.rlimits),
            umask: self.umask,
            staged: vec![-1; self.dup2.len()],
            dup2: std::mem::take(&mut self.dup2),
            stage_floor: top + 1,
            close_others: match self.close_others {
                true => other_fds(&self.dup2_child, top),
                false => Vec::new(),
            },
            close: std::mem::take(&mut self.close),
            dup2_child: std::mem::take(&mut self.dup2_child),
            terminal: self.terminal,
            uid: self.uid,
            gid: self.gid,
        })
    }

    /// `check_exec_fds`: every child descriptor is said once, and a
    /// `[:child, fd]` names one the child will have.
    fn settle_fds(&mut self) -> Result<(), Signal> {
        let mut seen: Vec<libc::c_int> = Vec::new();
        let given = self.dup2.iter().map(|(to, _)| *to);
        let closed = self.close.iter().copied();
        let child = self.dup2_child.iter().map(|(to, _)| *to);
        for fd in given.chain(closed).chain(child) {
            if seen.contains(&fd) {
                return Err(arg_error!("fd {fd} specified twice"));
            }
            seen.push(fd);
        }
        let links = self.dup2_child.clone();
        for (_, from) in &mut self.dup2_child {
            let first = *from;
            let mut hops = 0;
            while let Some((_, next)) = links.iter().find(|(to, _)| to == from) {
                *from = *next;
                hops += 1;
                if hops > links.len() {
                    return Err(arg_error!("cyclic child fd redirection from {first}"));
                }
            }
            if !self.dup2.iter().any(|(to, _)| to == from) {
                return Err(arg_error!("child fd {first} is not redirected"));
            }
        }
        Ok(())
    }

    /// Start the child and answer its pid. One that could not run the program
    /// is reaped here, leaving exit status 127 in `$?` as CRuby does.
    pub(crate) fn start(mut self) -> Result<i64, Signal> {
        let mut plan = self.plan()?;
        // A child writes to the same streams, after whatever is already
        // buffered for them.
        flush_std_streams();
        let started = crate::gvl::without_gvl(|| plan.start());
        self.held.clear();
        match started {
            Ok(pid) => Ok(i64::from(pid)),
            Err((pid, failure)) => {
                if let Some(pid) = pid {
                    let mut raw = 0;
                    // SAFETY: `raw` is a live out-param; the child has exited.
                    unsafe { libc::waitpid(pid, &mut raw, 0) };
                    set_last_child_status(new_status(i64::from(pid), 127 << 8));
                }
                Err(self.failed(&failure))
            }
        }
    }

    /// Become the program. Answers only when that failed.
    pub(crate) fn exec(mut self) -> Signal {
        let mut plan = match self.plan() {
            Ok(plan) => plan,
            Err(sig) => return sig,
        };
        flush_std_streams();
        // SAFETY: this is the calling process itself, so the plan's
        // restrictions on a memory-sharing child hold trivially.
        let failure = unsafe { plan.run() };
        self.failed(&failure)
    }

    /// `rb_exec_fail`: a step before the exec names itself, `chdir` names its
    /// directory, and the exec names the program.
    fn failed(&self, failure: &Failure) -> Signal {
        let e = std::io::Error::from_raw_os_error(failure.errno);
        match (failure.step, &self.chdir) {
            // `pty.c` names no program and no directory.
            (step, _) if self.terminal => {
                spawn_error_for(&e, &step.unwrap_or(c"fork failed").to_string_lossy())
            }
            (Some(step), Some(dir)) if step == c"chdir" => {
                spawn_error_for(&e, &dir.to_string_lossy())
            }
            (Some(step), _) => spawn_error_for(&e, &step.to_string_lossy()),
            (None, _) => spawn_error_for(&e, &self.command_name()),
        }
    }
}

fn flush_std_streams() {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
}

/// `rb_execarg_addopt_rlimit`: one number, or a `[soft, hard]` pair.
fn rlimit_option(v: &RubyValue) -> Result<libc::rlimit, Signal> {
    let (soft, hard) = match crate::builtins::convert::check_to_ary(v)? {
        Some(RubyValue::Array(a)) => match &a.lock()[..] {
            [one] => (rlimit_value(one)?, rlimit_value(one)?),
            [soft, hard] => (rlimit_value(soft)?, rlimit_value(hard)?),
            _ => return Err(arg_error!("wrong exec rlimit option")),
        },
        _ => (rlimit_value(v)?, rlimit_value(v)?),
    };
    Ok(libc::rlimit {
        rlim_cur: soft,
        rlim_max: hard,
    })
}

/// `NUM2MODET`: any 32-bit number, signed or not; `-1` is every bit.
fn mode_arg(v: &RubyValue) -> Result<libc::mode_t, Signal> {
    match crate::builtins::convert::to_index(v)? {
        n if (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&n) => Ok(n as libc::mode_t),
        n => Err(crate::builtins::range_error!(
            "integer {n} too {} to convert to 'unsigned int'",
            if n < 0 { "small" } else { "big" }
        )),
    }
}

/// The open descriptors above the standard three that no option mentions.
fn other_fds(linked: &[(libc::c_int, libc::c_int)], top: libc::c_int) -> Vec<libc::c_int> {
    let dir = match cfg!(target_os = "linux") {
        true => "/proc/self/fd",
        false => "/dev/fd",
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .filter(|fd| *fd > 2 && *fd > top && !linked.iter().any(|(to, _)| to == fd))
        .collect()
}

/// The child's half: what to do between being born and becoming the program.
struct Plan {
    /// `argv[0]` is the spare word [`Launch::plan`] leaves; the program's own
    /// argv starts at `argv[1]`.
    argv: Vec<*const libc::c_char>,
    envp: Vec<*const libc::c_char>,
    /// What `argv` and `envp` point into.
    _strings: (Vec<CString>, Vec<CString>),
    program: Option<CString>,
    chdir: Option<CString>,
    pgroup: Option<libc::pid_t>,
    rlimits: Vec<(i64, libc::rlimit)>,
    umask: Option<libc::mode_t>,
    dup2: Vec<(libc::c_int, libc::c_int)>,
    /// Scratch for [`Plan::run`], one slot for each `dup2` pair.
    staged: Vec<libc::c_int>,
    /// Above every descriptor the child is given.
    stage_floor: libc::c_int,
    close: Vec<libc::c_int>,
    close_others: Vec<libc::c_int>,
    dup2_child: Vec<(libc::c_int, libc::c_int)>,
    terminal: bool,
    uid: Option<libc::uid_t>,
    gid: Option<libc::gid_t>,
}

impl Plan {
    /// Carry the plan out and exec. Returns only on failure.
    ///
    /// # Safety
    /// May run in a child that shares this process's memory: system calls on
    /// memory allocated beforehand, and nothing else.
    unsafe fn run(&mut self) -> Failure {
        let fail = |step: Option<&'static CStr>| Failure {
            // SAFETY: this thread's own errno.
            errno: unsafe { *crate::errno_ptr() },
            step,
        };
        // SAFETY, for the whole block: plain system calls over descriptors,
        // numbers and NUL-terminated strings `self` owns.
        unsafe {
            if let Some(pgroup) = self.pgroup
                && libc::setpgid(0, pgroup) < 0
            {
                return fail(Some(c"setpgid()"));
            }
            for (resource, limit) in &self.rlimits {
                if libc::setrlimit(*resource as _, limit) < 0 {
                    return fail(Some(c"setrlimit"));
                }
            }
            if let Some(mask) = self.umask {
                libc::umask(mask);
            }
            // Every source is first copied out of the way, so `1 => 2, 2 => 1`
            // swaps and no copy lands on a source still to be read. The final
            // dup2 also clears close-on-exec, even for `3 => 3`.
            for (slot, (_, from)) in self.staged.iter_mut().zip(&self.dup2) {
                *slot = libc::fcntl(*from, libc::F_DUPFD_CLOEXEC, self.stage_floor);
                if *slot < 0 {
                    return fail(Some(c"dup"));
                }
            }
            for (slot, (to, _)) in self.staged.iter().zip(&self.dup2) {
                if libc::dup2(*slot, *to) < 0 {
                    return fail(Some(c"dup2"));
                }
                libc::close(*slot);
            }
            for fd in &self.close {
                if libc::close(*fd) < 0 {
                    return fail(Some(c"close"));
                }
            }
            for fd in &self.close_others {
                libc::fcntl(*fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            for (to, from) in &self.dup2_child {
                if libc::dup2(*from, *to) < 0 {
                    return fail(Some(c"dup2"));
                }
            }
            if let Some(dir) = &self.chdir
                && libc::chdir(dir.as_ptr()) < 0
            {
                return fail(Some(c"chdir"));
            }
            if self.terminal && (libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0)
            {
                return fail(Some(c"ioctl(TIOCSCTTY)"));
            }
            if let Some(gid) = self.gid
                && libc::setgid(gid) < 0
            {
                return fail(Some(c"setgid"));
            }
            if let Some(uid) = self.uid
                && libc::setuid(uid) < 0
            {
                return fail(Some(c"setuid"));
            }
            // `IO.pipe` ends do not block, which few programs expect of their
            // standard streams.
            for fd in 0..3 {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                if flags >= 0 && flags & libc::O_NONBLOCK != 0 {
                    libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
                }
            }
            let Some(program) = &self.program else {
                return Failure {
                    errno: libc::ENOENT,
                    step: None,
                };
            };
            libc::execve(
                program.as_ptr(),
                self.argv[1..].as_ptr(),
                self.envp.as_ptr(),
            );
            // A script with no `#!` line is a shell script, as `execvp` has it.
            if *crate::errno_ptr() == libc::ENOEXEC {
                self.argv[1] = program.as_ptr();
                libc::execve(c"/bin/sh".as_ptr(), self.argv.as_ptr(), self.envp.as_ptr());
                *crate::errno_ptr() = libc::ENOEXEC;
            }
            fail(None)
        }
    }

    /// Create the child. An error carries the pid of a child that was born
    /// but could not become the program; it has exited and is to be reaped.
    ///
    /// The child runs in this process's memory while this thread stands still
    /// (`vfork`, given a stack of its own), so a launch costs the same however
    /// large the heap is, and [`Failure`] comes back as an ordinary write.
    #[cfg(target_os = "linux")]
    fn start(&mut self) -> Result<libc::pid_t, (Option<libc::pid_t>, Failure)> {
        struct Child<'a> {
            plan: &'a mut Plan,
            mask: libc::sigset_t,
            failure: Option<Failure>,
        }
        extern "C" fn child(arg: *mut libc::c_void) -> libc::c_int {
            // SAFETY: the parent passes its `Child` and waits for us.
            let child = unsafe { &mut *arg.cast::<Child>() };
            reset_signals(&child.mask);
            // SAFETY: allocated by the parent, and nothing here allocates.
            child.failure = Some(unsafe { child.plan.run() });
            // SAFETY: ends this child only, running no handlers.
            unsafe { libc::_exit(127) }
        }

        const STACK: usize = 64 * 1024;
        let mut stack: Vec<u128> = Vec::with_capacity(STACK / size_of::<u128>());
        // SAFETY: a zeroed `sigset_t` is a valid out-param.
        let mut me = Child {
            plan: self,
            mask: unsafe { std::mem::zeroed() },
            failure: None,
        };
        // SAFETY: the masks are live locals; the stack is `STACK` bytes that
        // outlive the child, because CLONE_VFORK suspends this thread until it
        // has exec'd or exited. Signals are held off throughout, so no handler
        // runs in the child on this memory.
        let pid = unsafe {
            let mut all: libc::sigset_t = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut me.mask);
            let top = stack.as_mut_ptr().add(stack.capacity());
            let pid = libc::clone(
                child,
                top.cast(),
                libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD,
                (&raw mut me).cast(),
            );
            let errno = *crate::errno_ptr();
            libc::pthread_sigmask(libc::SIG_SETMASK, &me.mask, std::ptr::null_mut());
            if pid < 0 {
                return Err((
                    None,
                    Failure {
                        errno,
                        step: Some(c"fork(2)"),
                    },
                ));
            }
            pid
        };
        match me.failure {
            None => Ok(pid),
            Some(failure) => Err((Some(pid), failure)),
        }
    }

    /// The portable shape: `fork`, with the failure sent back over a pipe that
    /// a successful exec closes.
    #[cfg(not(target_os = "linux"))]
    fn start(&mut self) -> Result<libc::pid_t, (Option<libc::pid_t>, Failure)> {
        use std::io::{Read, Write};
        let refused = |e: std::io::Error| {
            (
                None,
                Failure {
                    errno: e.raw_os_error().unwrap_or(libc::EAGAIN),
                    step: Some(c"fork(2)"),
                },
            )
        };
        let (mut reader, mut writer) = std::io::pipe().map_err(refused)?;
        const STEPS: [&CStr; 9] = [
            c"setpgid()",
            c"setrlimit",
            c"dup",
            c"dup2",
            c"close",
            c"chdir",
            c"setgid",
            c"setuid",
            c"ioctl(TIOCSCTTY)",
        ];
        // SAFETY: the masks are live locals, and the child makes system calls
        // only until it execs or exits.
        let pid = unsafe {
            let mut all: libc::sigset_t = std::mem::zeroed();
            let mut mask: libc::sigset_t = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut mask);
            let pid = libc::fork();
            if pid == 0 {
                reset_signals(&mask);
                let failure = self.run();
                let step = failure
                    .step
                    .and_then(|s| STEPS.iter().position(|t| *t == s))
                    .map_or(255, |i| i as u8);
                let mut word = [step; 5];
                word[..4].copy_from_slice(&failure.errno.to_ne_bytes());
                let _ = writer.write_all(&word);
                libc::_exit(127);
            }
            let error = std::io::Error::last_os_error();
            libc::pthread_sigmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut());
            if pid < 0 {
                return Err(refused(error));
            }
            pid
        };
        drop(writer);
        let mut word = [0u8; 5];
        match reader.read_exact(&mut word) {
            Err(_) => Ok(pid),
            Ok(()) => Err((
                Some(pid),
                Failure {
                    errno: i32::from_ne_bytes([word[0], word[1], word[2], word[3]]),
                    step: STEPS.get(word[4] as usize).copied(),
                },
            )),
        }
    }
}

/// Before a child unblocks signals: anything this runtime handles goes back
/// to its default, because the handlers belong to the parent. An ignored
/// signal stays ignored, across the exec too.
fn reset_signals(mask: &libc::sigset_t) {
    for sig in 1..crate::builtins::signal::NSIG as libc::c_int {
        // SAFETY: a zeroed `sigaction` is a valid out-param and, with the
        // handler set, a valid default action.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(sig, std::ptr::null(), &mut action) == 0
                && action.sa_sigaction != libc::SIG_DFL
                && action.sa_sigaction != libc::SIG_IGN
            {
                action.sa_sigaction = libc::SIG_DFL;
                action.sa_flags = 0;
                libc::sigaction(sig, &action, std::ptr::null_mut());
            }
        }
    }
    // SAFETY: restores the mask the parent had.
    unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, mask, std::ptr::null_mut()) };
}
